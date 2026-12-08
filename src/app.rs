//! Bucle de la aplicación: ventana winit + workspace (grupos, pestañas,
//! paneles) + sesiones + renderer.
//!
//! El bucle usa `ControlFlow::Wait`: sin eventos, la aplicación duerme y no
//! consume CPU. Solo se redibuja cuando un panel visible produce salida, al
//! redimensionar, al hacer scroll o al interactuar con la interfaz. Las
//! sesiones de pestañas ocultas siguen leyendo su PTY pero no se dibujan;
//! solo se marca que tienen salida nueva.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon, Window, WindowId};

use crate::commands::{self, Command, Item, Outcome, Overlay, PromptPurpose};
use crate::config::{self, Action, Config, Keymap};
use crate::font::FontCache;
use crate::input;
use crate::layout::{self, Axis, Direction, Divider, PaneId, Rect};
use crate::palette::Palette;
use crate::renderer::{self, Frame};
use crate::terminal::{self, GridSize, Session, SessionOptions};
use crate::theme::{GROUP_COLORS, Theme};
use crate::ui::{self, Hit, Hits, Metrics, View};
use crate::workspace::{self, PaneSpec, State, Workspace};

mod blockui;
pub use blockui::Search;
mod dev;
mod extras;
mod menus;
mod picker;
mod ux;

const APP_NAME: &str = "warprust";
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// Eventos que llegan desde los hilos de los PTY al hilo de la UI.
#[derive(Debug)]
pub enum UserEvent {
    Wakeup(PaneId),
    Title(PaneId, String),
    PtyWrite(PaneId, String),
    Exit(PaneId),
    /// Resultado del hilo de git.
    Git(Box<crate::git::GitInfo>),
    /// Cambios en carpetas vigiladas.
    Fs(Vec<PathBuf>),
    /// Fase 4: resultado de un extra (puertos, Docker, IA…).
    Extra(Box<crate::extras::Done>),
    /// config.toml o un tema cambiaron en disco.
    ConfigChanged,
    /// Nueva medición de RAM por pestaña.
    Mem(Box<crate::procmem::Snapshot>),
}

/// Puente `alacritty_terminal` → winit. Es `Clone + Send` para usarse en el hilo del PTY.
#[derive(Clone)]
pub struct Listener {
    proxy: EventLoopProxy<UserEvent>,
    pane: PaneId,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let id = self.pane;
        let ev = match event {
            TermEvent::Wakeup => UserEvent::Wakeup(id),
            TermEvent::Title(t) => UserEvent::Title(id, t),
            TermEvent::ResetTitle => UserEvent::Title(id, String::new()),
            TermEvent::Exit | TermEvent::ChildExit(_) => UserEvent::Exit(id),
            other => match terminal::pty_reply(&other) {
                Some(s) => UserEvent::PtyWrite(id, s),
                None => return,
            },
        };
        let _ = self.proxy.send_event(ev);
    }
}

/// Argumentos de línea de comandos.
#[derive(Clone, Debug, Default)]
pub struct Cli {
    pub cwd: Option<PathBuf>,
    pub program: Vec<String>,
    /// No leer ni escribir `state.toml`.
    pub no_restore: bool,
}

struct Pane {
    session: Session<Listener>,
    spec: PaneSpec,
    title: String,
    view: blockui::PaneState,
    /// Comando de inicio que espera al primer prompt del shell.
    pending_run: Option<(String, Instant)>,
}

/// Lo que existe mientras la ventana está abierta.
struct Running {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    font: FontCache,
    /// Letra de la interfaz (comparte el tipo de letra con `font`).
    ui: FontCache,
    /// Cachés de glifos de los paneles con zoom propio, por tamaño en px.
    pane_fonts: HashMap<u32, FontCache>,
}

pub struct App {
    proxy: EventLoopProxy<UserEvent>,
    cli: Cli,
    config: Config,
    keymap: Keymap,
    theme: Theme,
    colors: Palette,
    modifiers: ModifiersState,
    running: Option<Running>,
    next_id: PaneId,

    ws: Workspace,
    panes: HashMap<PaneId, Pane>,
    /// Paneles ocultos con salida nueva.
    activity: HashSet<PaneId>,
    overlay: Option<Overlay>,
    sidebar: bool,
    notice: Option<String>,
    saved: Option<State>,
    dirty: bool,
    dev: dev::Dev,
    search: Option<blockui::Search>,
    /// Se crea al copiar o pegar por primera vez.
    clipboard: Option<arboard::Clipboard>,
    /// Lanzadores de la lista abierta (raíz del proyecto, entradas).
    launches: Option<(PathBuf, Vec<crate::launch::Launch>)>,
    x: extras::ExtraState,

    // Geometría del último fotograma, para el ratón.
    hits: Hits,
    pane_rects: Vec<(PaneId, Rect)>,
    dividers: Vec<Divider>,
    mouse: (f64, f64),
    drag: Option<Divider>,
    last_click: Option<(Instant, Hit)>,
    /// Clics seguidos en el mismo sitio (1, 2 o 3).
    clicks: u8,

    /// Ancho de la barra lateral y del explorador, en columnas.
    panel_cells: [u32; 2],
    /// Panel en el que se está seleccionando texto con el ratón.
    selecting: Option<PaneId>,
    /// Selección con Ctrl+Shift+flechas: panel y extremo móvil (línea y
    /// borde de columna, de 0 a `columns`).
    kbd_sel: Option<(PaneId, i32, usize)>,
    tab_drag: Option<ux::TabDrag>,
    panel_drag: Option<u8>,
    /// Paneles ocultos cuyo último comando falló.
    errors: HashSet<PaneId>,
    /// Aviso en pantalla y desde cuándo.
    toast: Option<(Instant, String)>,
    hover: Option<(Hit, Instant)>,
    tooltip_shown: bool,
    hover_pane: Option<PaneId>,
    /// Bloque bajo el ratón (muestra sus botones de filtro y menú).
    hover_block: Option<(PaneId, u32)>,
    /// La fuente tiene iconos de Material Design (se calcula una vez).
    nerd: Option<bool>,
    window_focused: bool,
    closed_tabs: Vec<ux::ClosedTab>,
    config_watch: Option<notify::RecommendedWatcher>,
    config_written: Option<Instant>,
    /// Selector en línea (cd, archivos, ramas, scripts).
    pk: picker::PickerState,
    /// Búsqueda de pestañas de la barra lateral (`Some` mientras se escribe).
    tab_search: Option<String>,
    /// Rama de cada repositorio (para las tarjetas de pestaña), refrescada cada pocos segundos.
    branch_cache: HashMap<PathBuf, (Instant, Option<String>)>,
    /// Hilo que mide la RAM de cada shell y sus hijos, y su última medición.
    mem: crate::procmem::Monitor,
    mem_snap: crate::procmem::Snapshot,
}

impl App {
    pub fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
        let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
        event_loop.set_control_flow(ControlFlow::Wait);

        let (config, problems) = Config::load();
        let (keymap, key_errors) = Keymap::new(&config.keys);
        let mut problems = problems.or(key_errors.into_iter().next());
        let theme = Theme::load(&config.theme, &config::themes_dir()).unwrap_or_else(|e| {
            problems.get_or_insert(e);
            Theme::dark()
        });

        let saved = if cli.no_restore || !config.restore_session {
            None
        } else {
            State::load(&state_path()).unwrap_or_else(|e| {
                problems.get_or_insert(e);
                None
            })
        };

        let dev = dev::Dev::new(
            event_loop.create_proxy(),
            saved.as_ref().is_some_and(|s| s.explorer),
            saved
                .as_ref()
                .map(|s| s.favorites.clone())
                .unwrap_or_default(),
        );
        let panel_cells = saved
            .as_ref()
            .and_then(|s| s.panel_cells)
            .unwrap_or(ui::PANEL_CELLS);
        let mut app = App {
            dev,
            proxy: event_loop.create_proxy(),
            cli,
            colors: Palette::new(&theme),
            theme,
            keymap,
            sidebar: saved.as_ref().map_or(config.sidebar, |s| s.sidebar),
            config,
            modifiers: ModifiersState::empty(),
            running: None,
            next_id: 1,
            ws: Workspace::default(),
            panes: HashMap::new(),
            activity: HashSet::new(),
            overlay: None,
            notice: problems,
            saved,
            dirty: false,
            hits: Hits::default(),
            pane_rects: Vec::new(),
            dividers: Vec::new(),
            mouse: (0.0, 0.0),
            drag: None,
            last_click: None,
            clicks: 0,
            panel_cells,
            selecting: None,
            kbd_sel: None,
            tab_drag: None,
            panel_drag: None,
            errors: HashSet::new(),
            toast: None,
            hover: None,
            tooltip_shown: false,
            hover_pane: None,
            hover_block: None,
            nerd: None,
            window_focused: true,
            closed_tabs: Vec::new(),
            config_watch: None,
            config_written: None,
            pk: Default::default(),
            tab_search: None,
            branch_cache: HashMap::new(),
            mem: {
                let proxy = event_loop.create_proxy();
                crate::procmem::Monitor::spawn(move |s| {
                    proxy.send_event(UserEvent::Mem(Box::new(s))).is_ok()
                })
            },
            mem_snap: Default::default(),
            search: None,
            clipboard: None,
            launches: None,
            x: Default::default(),
        };
        event_loop.run_app(&mut app)?;
        Ok(())
    }

    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn std::error::Error>> {
        let [w, h] = self
            .saved
            .as_ref()
            .and_then(|s| s.window)
            .unwrap_or([1180, 680]);
        let attrs = Window::default_attributes()
            .with_title(APP_NAME)
            .with_inner_size(LogicalSize::new(w.max(320) as f64, h.max(200) as f64))
            .with_window_icon(window_icon());
        let attrs = match self.saved.as_ref() {
            Some(s) => {
                let attrs = attrs.with_maximized(s.maximized);
                match s.window_pos {
                    Some([x, y]) => attrs.with_position(winit::dpi::PhysicalPosition::new(x, y)),
                    None => attrs,
                }
            }
            None => attrs,
        };
        let window = Rc::new(event_loop.create_window(attrs)?);

        let context = softbuffer::Context::new(Rc::clone(&window))?;
        let surface = softbuffer::Surface::new(&context, Rc::clone(&window))?;
        let ui = FontCache::load(
            self.base_font_px(&window),
            self.config.font_family.as_deref(),
        )?;
        let mut font = ui.sized(ui.size());
        font.set_line_height(self.config.line_height);
        let ui = ui.sized(self.ui_px(&window));
        self.running = Some(Running {
            window,
            surface,
            font,
            ui,
            pane_fonts: HashMap::new(),
        });
        self.watch_config();

        // Restaurar la sesión anterior.
        if let Some(state) = self.saved.take() {
            let ws = workspace::restore(&state.groups, state.active_group, &mut |spec| {
                self.spawn_pane(spec.clone())
            });
            self.ws = ws;
        }
        let cli_spec = PaneSpec {
            cwd: self.cli.cwd.clone(),
            program: self.cli.program.clone(),
            run: None,
        };
        if self.ws.is_empty() {
            let id = self
                .spawn_pane(cli_spec)
                .ok_or("no se pudo abrir el shell")?;
            self.ws.add_group("General".into(), id);
        } else if cli_spec != PaneSpec::default() {
            if let Some(id) = self.spawn_pane(cli_spec) {
                self.ws.add_tab(id);
            }
        }
        self.dirty = true;
        self.update_title();
        self.sync_context(true);
        Ok(())
    }

    fn base_font_px(&self, window: &Window) -> f32 {
        self.config.font_size * window.scale_factor() as f32
    }

    fn ui_px(&self, window: &Window) -> f32 {
        self.config.ui_font_size.unwrap_or(self.config.font_size) * window.scale_factor() as f32
    }

    // -----------------------------------------------------------------------
    // Sesiones
    // -----------------------------------------------------------------------

    /// Lanza un shell para un panel nuevo. El tamaño definitivo se fija al dibujar.
    fn spawn_pane(&mut self, spec: PaneSpec) -> Option<PaneId> {
        let r = self.running.as_ref()?;
        let m = Metrics::new(&r.ui, r.window.scale_factor()).panels(self.panel_cells);
        let size = r.window.inner_size();
        let chrome = ui::chrome(size.width, size.height, &m, self.panels());
        let grid = grid_size(
            chrome.content,
            m.term_pad,
            r.font.cell_width,
            r.font.cell_height,
        );

        let id = self.next_id;
        self.next_id += 1;
        let shell = match spec.program.split_first() {
            Some((p, args)) => Some((p.clone(), args.to_vec())),
            None => self.config.shell(),
        };
        let opts = SessionOptions {
            shell,
            working_directory: spec.cwd.clone(),
            scrollback: self.config.scrollback,
            shell_integration: self.config.shell_integration,
        };
        let listener = Listener {
            proxy: self.proxy.clone(),
            pane: id,
        };
        match Session::spawn(opts, grid, (m.cw as u16, m.ch as u16), listener, id) {
            Ok(session) => {
                // Con integración se espera al primer prompt: así el comando
                // no aparece escrito antes de que el shell termine de arrancar.
                let mut pending_run = None;
                if let Some(cmd) = spec.run.as_deref().filter(|c| !c.trim().is_empty()) {
                    if session.integrated() {
                        pending_run = Some((cmd.to_string(), Instant::now()));
                    } else {
                        session.write(format!("{cmd}\r").into_bytes());
                    }
                }
                self.panes.insert(
                    id,
                    Pane {
                        session,
                        spec,
                        title: String::new(),
                        view: Default::default(),
                        pending_run,
                    },
                );
                Some(id)
            }
            Err(e) => {
                self.notice = Some(format!("No se pudo abrir el shell: {e}"));
                None
            }
        }
    }

    /// Directorio actual del panel con foco (para heredarlo en pestañas nuevas).
    fn focused_dir(&self) -> Option<PathBuf> {
        let id = self.ws.focused()?;
        self.panes.get(&id)?.session.current_dir()
    }

    fn new_pane_spec(&self) -> PaneSpec {
        PaneSpec {
            cwd: self.focused_dir(),
            ..PaneSpec::default()
        }
    }

    fn close_pane(&mut self, event_loop: &ActiveEventLoop, id: PaneId) {
        if let Some((gi, ti)) = self.ws.find(id)
            && self.ws.groups[gi].tabs[ti].layout.panes().len() == 1
        {
            self.remember_tab(gi, ti);
        }
        self.errors.remove(&id);
        if self.ws.remove_pane(id).is_some() {
            self.panes.remove(&id);
            self.activity.remove(&id);
            self.after_close(event_loop);
        } else {
            self.panes.remove(&id);
        }
    }

    fn close_tab(&mut self, event_loop: &ActiveEventLoop, gi: usize, ti: usize) {
        if self
            .ws
            .groups
            .get(gi)
            .and_then(|g| g.tabs.get(ti))
            .is_none()
        {
            return;
        }
        self.remember_tab(gi, ti);
        let tab = &self.ws.groups[gi].tabs[ti];
        for id in tab.layout.panes() {
            self.panes.remove(&id);
        }
        self.ws.remove_tab(gi, ti);
        self.after_close(event_loop);
    }

    fn close_group(&mut self, event_loop: &ActiveEventLoop, gi: usize) {
        if gi < self.ws.groups.len() {
            for ti in 0..self.ws.groups[gi].tabs.len() {
                self.remember_tab(gi, ti);
            }
            for id in self.ws.remove_group(gi) {
                self.panes.remove(&id);
            }
            self.after_close(event_loop);
        }
    }

    fn after_close(&mut self, event_loop: &ActiveEventLoop) {
        self.dirty = true;
        if self.ws.is_empty() {
            self.save_state();
            event_loop.exit();
            return;
        }
        self.overlay = None;
        self.update_title();
        self.request_redraw();
    }

    // -----------------------------------------------------------------------
    // Estado
    // -----------------------------------------------------------------------

    fn save_state(&mut self) {
        self.dirty = false;
        if self.cli.no_restore {
            return;
        }
        let panes = &self.panes;
        let groups = workspace::snapshot(&self.ws, &mut |id| {
            panes.get(&id).map_or_else(PaneSpec::default, |p| PaneSpec {
                cwd: p.session.current_dir().or_else(|| p.spec.cwd.clone()),
                ..p.spec.clone()
            })
        });
        let window = self.running.as_ref().map(|r| {
            let s = r
                .window
                .inner_size()
                .to_logical::<f64>(r.window.scale_factor());
            [s.width.round() as u32, s.height.round() as u32]
        });
        let (window_pos, maximized) = match self.running.as_ref() {
            Some(r) if r.window.is_maximized() => (None, true),
            Some(r) => (r.window.outer_position().ok().map(|p| [p.x, p.y]), false),
            None => (None, false),
        };
        let state = State {
            active_group: self.ws.active,
            sidebar: self.sidebar,
            window,
            window_pos,
            maximized,
            panel_cells: (self.panel_cells != ui::PANEL_CELLS).then_some(self.panel_cells),
            groups,
            explorer: self.dev.open,
            favorites: self.dev.favorites.clone(),
        };
        if let Err(e) = state.save(&state_path()) {
            self.notice = Some(format!("No se pudo guardar la sesión: {e}"));
        }
    }

    fn tab_title(&self, gi: usize, ti: usize) -> String {
        let tab = &self.ws.groups[gi].tabs[ti];
        if let Some(name) = &tab.name {
            return name.clone();
        }
        let mut title = self.pane_label(tab.focus);
        let n = tab.layout.panes().len();
        if n > 1 {
            title.push_str(&format!(" ({n})"));
        }
        title
    }

    /// Nombre corto de un panel: su carpeta, o el título que puso el programa.
    fn pane_label(&self, id: PaneId) -> String {
        let Some(p) = self.panes.get(&id) else {
            return "shell".into();
        };
        // Con un comando en marcha, su nombre (npm run dev, vim, ssh...).
        if p.session.report().busy
            && let Some(cmd) = p.session.blocks.lock().ok().and_then(|l| {
                l.blocks
                    .back()
                    .filter(|b| b.exit.is_none())
                    .map(|b| b.command.clone())
            })
            && !cmd.trim().is_empty()
        {
            let short: String = cmd.trim().chars().take(24).collect();
            return if cmd.trim().chars().count() > 24 {
                format!("{short}…")
            } else {
                short
            };
        }
        p.session
            .current_dir()
            .and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
            .filter(|s| !s.is_empty())
            .or_else(|| (!p.title.is_empty()).then(|| p.title.clone()))
            .unwrap_or_else(|| "shell".into())
    }

    fn update_title(&self) {
        let Some(r) = self.running.as_ref() else {
            return;
        };
        let title = match self.ws.group() {
            Some(g) => format!(
                "{} › {} — {APP_NAME}",
                g.name,
                self.tab_title(self.ws.active, g.active_tab)
            ),
            None => APP_NAME.into(),
        };
        r.window.set_title(&title);
    }

    fn panels(&self) -> ui::Panels {
        ui::Panels {
            sidebar: self.sidebar,
            explorer: self.dev.open,
            status: self.config.status_bar,
        }
    }

    fn request_redraw(&self) {
        if let Some(r) = &self.running {
            r.window.request_redraw();
        }
    }

    fn is_visible(&self, id: PaneId) -> bool {
        self.ws.tab().is_some_and(|t| t.layout.contains(id))
    }

    // -----------------------------------------------------------------------
    // Acciones
    // -----------------------------------------------------------------------

    fn perform(&mut self, event_loop: &ActiveEventLoop, action: Action) {
        // Con texto seleccionado, «copiar» copia la selección.
        if matches!(action, Action::CopyOutput | Action::CopySelection) && self.copy_selection() {
            self.request_redraw();
            return;
        }
        match action {
            Action::CopySelection => {}
            Action::Shortcuts => {
                let items = commands::action_items(|a| self.keymap.hint(a));
                self.overlay = Some(Overlay::list(
                    items,
                    "Atajos de teclado · busca una acción y pulsa Enter para usarla",
                ));
            }
            Action::Settings => self.open_settings(0),
            Action::ReopenTab => self.reopen_tab(),
            Action::PaneZoomIn | Action::PaneZoomOut | Action::PaneZoomReset => {
                self.pane_zoom(action)
            }
            Action::CommandPalette => self.open_palette(),
            Action::NewTab => {
                if let Some(id) = self.spawn_pane(self.new_pane_spec()) {
                    self.ws.add_tab(id);
                    self.dirty = true;
                }
            }
            Action::NewGroup => {
                if let Some(id) = self.spawn_pane(self.new_pane_spec()) {
                    let name = self.ws.next_group_name();
                    let gi = self.ws.add_group(name.clone(), id);
                    self.dirty = true;
                    self.overlay = Some(Overlay::prompt(
                        format!("Nombre del grupo nuevo (Enter deja «{name}»)"),
                        "",
                        PromptPurpose::RenameGroup(gi),
                    ));
                }
            }
            Action::ClosePane => {
                if let Some(id) = self.ws.focused() {
                    let ask = self.ask_close_pane(id);
                    self.run_command(event_loop, ask);
                }
            }
            Action::CloseTab => {
                if let Some(g) = self.ws.group() {
                    let (gi, ti) = (self.ws.active, g.active_tab);
                    let ask = self.ask_close_tab(gi, ti);
                    self.run_command(event_loop, ask);
                }
            }
            Action::SplitRight | Action::SplitDown => {
                let axis = if action == Action::SplitRight {
                    Axis::Row
                } else {
                    Axis::Column
                };
                if let Some(id) = self.spawn_pane(self.new_pane_spec()) {
                    self.ws.split(id, axis);
                    self.dirty = true;
                }
            }
            Action::NextTab => self.ws.cycle_tab(1),
            Action::PrevTab => self.ws.cycle_tab(-1),
            Action::NextGroup => self.ws.cycle_group(1),
            Action::PrevGroup => self.ws.cycle_group(-1),
            Action::FocusLeft => self.move_focus(Direction::Left),
            Action::FocusRight => self.move_focus(Direction::Right),
            Action::FocusUp => self.move_focus(Direction::Up),
            Action::FocusDown => self.move_focus(Direction::Down),
            Action::ResizeLeft => self.resize_focused(Axis::Row, -0.05),
            Action::ResizeRight => self.resize_focused(Axis::Row, 0.05),
            Action::ResizeUp => self.resize_focused(Axis::Column, -0.05),
            Action::ResizeDown => self.resize_focused(Axis::Column, 0.05),
            Action::ToggleSidebar => {
                self.sidebar = !self.sidebar;
                self.dirty = true;
            }
            Action::RenameTab => {
                if let Some(g) = self.ws.group() {
                    let (gi, ti) = (self.ws.active, g.active_tab);
                    self.rename_tab_prompt(gi, ti);
                }
            }
            Action::RenameGroup => self.rename_group_prompt(self.ws.active),
            Action::ToggleGroup => {
                if let Some(g) = self.ws.group_mut() {
                    g.collapsed = !g.collapsed;
                    self.dirty = true;
                }
            }
            Action::NextGroupColor => self.cycle_group_color(self.ws.active),
            Action::ZoomIn | Action::ZoomOut | Action::ZoomReset => {
                if let Some(r) = self.running.as_mut() {
                    let px = match action {
                        Action::ZoomIn => r.font.size() + 2.0,
                        Action::ZoomOut => r.font.size() - 2.0,
                        _ => self.config.font_size * r.window.scale_factor() as f32,
                    };
                    r.font.set_size(px);
                }
            }
            Action::ScrollPageUp | Action::ScrollPageDown => {
                if let Some(p) = self.ws.focused().and_then(|id| self.panes.get(&id)) {
                    let s = if action == Action::ScrollPageUp {
                        Scroll::PageUp
                    } else {
                        Scroll::PageDown
                    };
                    p.session.term.lock().scroll_display(s);
                }
            }
            Action::ToggleExplorer => self.toggle_explorer(),
            Action::ToggleStatusBar => {
                self.config.status_bar = !self.config.status_bar;
                self.sync_context(true);
            }
            Action::RefreshGit => {
                self.dev.explorer.reload();
                self.refresh_git();
            }
            Action::OpenRemote => self.open_remote(false),
            Action::OpenReview => self.open_remote(true),
            Action::ToggleFavorite => self.toggle_favorite(),
            Action::Find
            | Action::Paste
            | Action::CopyOutput
            | Action::CopyCommand
            | Action::PrevBlock
            | Action::NextBlock
            | Action::ToggleFold
            | Action::FoldAll
            | Action::UnfoldAll
            | Action::RerunBlock
            | Action::History
            | Action::Launch => self.perform_block(action),
            Action::Workflows
            | Action::Ports
            | Action::Docker
            | Action::Complete
            | Action::AiCommand
            | Action::AiExplain => self.perform_extra(action),
            Action::GoToTab(n) => {
                if let Some(g) = self.ws.group() {
                    let ti = if n == 9 {
                        g.tabs.len() - 1
                    } else {
                        n as usize - 1
                    };
                    if ti < g.tabs.len() {
                        self.ws.select(self.ws.active, ti);
                    }
                }
            }
        }
        self.update_title();
        self.sync_context(false);
        self.request_redraw();
    }

    fn move_focus(&mut self, dir: Direction) {
        let Some(from) = self.ws.focused() else {
            return;
        };
        if let Some(to) = layout::neighbor(&self.pane_rects, from, dir) {
            self.ws.focus_pane(to);
        }
    }

    fn resize_focused(&mut self, axis: Axis, delta: f32) {
        if let Some(tab) = self.ws.tab_mut() {
            let focus = tab.focus;
            if tab.layout.resize(focus, axis, delta) {
                self.dirty = true;
            }
        }
    }

    fn cycle_group_color(&mut self, gi: usize) {
        if let Some(g) = self.ws.groups.get_mut(gi) {
            g.color = (g.color + 1) % GROUP_COLORS.len();
            self.dirty = true;
        }
    }

    fn rename_tab_prompt(&mut self, gi: usize, ti: usize) {
        let current = self.ws.groups[gi].tabs[ti].name.clone().unwrap_or_default();
        self.overlay = Some(Overlay::prompt(
            "Nombre de la pestaña (vacío = automático)",
            current,
            PromptPurpose::RenameTab(gi, ti),
        ));
    }

    fn rename_group_prompt(&mut self, gi: usize) {
        if let Some(g) = self.ws.groups.get(gi) {
            self.overlay = Some(Overlay::prompt(
                "Nombre del grupo",
                g.name.clone(),
                PromptPurpose::RenameGroup(gi),
            ));
        }
    }

    fn open_palette(&mut self) {
        let mut items = Vec::new();
        for (gi, g) in self.ws.groups.iter().enumerate() {
            for ti in 0..g.tabs.len() {
                items.push(Item {
                    label: format!("{} › {}", g.name, self.tab_title(gi, ti)),
                    hint: if gi == self.ws.active && ti == g.active_tab {
                        "actual".into()
                    } else {
                        "pestaña".into()
                    },
                    command: Command::GoTo(gi, ti),
                });
                // En pestañas divididas, cada panel también es un destino.
                let tab = &g.tabs[ti];
                let panes = tab.layout.panes();
                if panes.len() > 1 {
                    for id in panes {
                        items.push(Item {
                            label: format!(
                                "{} › {} › {}",
                                g.name,
                                self.tab_title(gi, ti),
                                self.pane_label(id)
                            ),
                            hint: "panel".into(),
                            command: Command::FocusPane(id),
                        });
                    }
                }
            }
        }
        items.extend(
            commands::action_items(|a| self.keymap.hint(a))
                .into_iter()
                .filter(|it| !matches!(it.command, Command::Run(a) if !self.extra_enabled(a))),
        );
        if let Some(g) = self.ws.group() {
            let current = &g.name;
            for (gi, other) in self.ws.groups.iter().enumerate() {
                if gi != self.ws.active {
                    items.push(Item {
                        label: format!("Mover pestaña al grupo «{}»", other.name),
                        hint: String::new(),
                        command: Command::MoveTabToGroup(gi),
                    });
                }
            }
            items.push(Item {
                label: "Mover pestaña a un grupo nuevo".into(),
                hint: String::new(),
                command: Command::MoveTabToNewGroup,
            });
            for (ci, (name, _)) in GROUP_COLORS.iter().enumerate() {
                items.push(Item {
                    label: format!("Color del grupo: {name}"),
                    hint: if ci == g.color {
                        "actual".into()
                    } else {
                        String::new()
                    },
                    command: Command::GroupColor(ci),
                });
            }
            items.push(Item {
                label: "Subir grupo en la lista".into(),
                hint: String::new(),
                command: Command::MoveGroup(-1),
            });
            items.push(Item {
                label: "Bajar grupo en la lista".into(),
                hint: String::new(),
                command: Command::MoveGroup(1),
            });
            items.push(Item {
                label: format!("Cerrar el grupo «{current}» y sus terminales"),
                hint: String::new(),
                command: Command::CloseGroup,
            });
            items.push(Item {
                label: "Comando de inicio del panel (al restaurar)".into(),
                hint: String::new(),
                command: Command::EditStartup,
            });
        }
        if self.dev.open {
            for (i, fav) in self.dev.favorites_here().iter().enumerate() {
                items.push(Item {
                    label: format!("Abrir favorito: {}", if fav.is_empty() { "." } else { fav }),
                    hint: "favorito".into(),
                    command: Command::Favorite(i),
                });
            }
        }
        for name in Theme::available(&config::themes_dir()) {
            items.push(Item {
                hint: if name == self.theme.name {
                    "actual".into()
                } else {
                    String::new()
                },
                label: format!("Tema: {name}"),
                command: Command::Theme(name),
            });
        }
        items.push(Item {
            label: "Recargar configuración".into(),
            hint: String::new(),
            command: Command::ReloadConfig,
        });
        items.push(Item {
            label: "Guardar sesión ahora".into(),
            hint: String::new(),
            command: Command::SaveSession,
        });
        self.overlay = Some(Overlay::palette(items));
    }

    fn run_command(&mut self, event_loop: &ActiveEventLoop, cmd: Command) {
        self.overlay = None;
        match cmd {
            Command::GoTo(gi, ti) => self.ws.select(gi, ti),
            Command::FocusPane(id) => self.ws.focus_pane(id),
            Command::Favorite(i) => return self.open_favorite(i),
            Command::History(text) => self.use_history(text),
            Command::Launch(i) => self.run_launch(i),
            Command::Extra(e) => self.run_extra(e),
            Command::Run(action) => return self.perform(event_loop, action),
            Command::GroupColor(ci) => {
                if let Some(g) = self.ws.group_mut() {
                    g.color = ci;
                    self.dirty = true;
                }
            }
            Command::MoveTabToGroup(gi) => {
                self.ws.move_tab_to(gi);
                self.dirty = true;
            }
            Command::MoveTabToNewGroup => {
                let name = self.ws.next_group_name();
                self.ws.move_tab_to_new_group(name.clone());
                self.dirty = true;
                let gi = self.ws.active;
                self.overlay = Some(Overlay::prompt(
                    format!("Nombre del grupo nuevo (Enter deja «{name}»)"),
                    "",
                    PromptPurpose::RenameGroup(gi),
                ));
            }
            Command::MoveGroup(delta) => {
                self.ws.move_group(delta);
                self.dirty = true;
            }
            Command::CloseGroup => {
                let gi = self.ws.active;
                if gi < self.ws.groups.len() {
                    let ask = self.ask_close_group(gi);
                    return self.run_command(event_loop, ask);
                }
            }
            Command::EditStartup => {
                if let Some(id) = self.ws.focused() {
                    let current = self
                        .panes
                        .get(&id)
                        .and_then(|p| p.spec.run.clone())
                        .unwrap_or_default();
                    self.overlay = Some(Overlay::prompt(
                        "Comando que se lanzará en este panel al restaurar (p. ej. npm run dev)",
                        current,
                        PromptPurpose::StartupCommand(id),
                    ));
                }
            }
            Command::Theme(name) => match Theme::load(&name, &config::themes_dir()) {
                Ok(theme) => {
                    self.colors = Palette::new(&theme);
                    self.theme = theme;
                    self.config.theme = name;
                    if let Err(e) = config::save_theme(&self.config.theme) {
                        self.notice = Some(format!("No se pudo guardar el tema: {e}"));
                    }
                }
                Err(e) => self.notice = Some(e),
            },
            Command::ReloadConfig => self.reload_config(),
            Command::SaveSession => {
                self.save_state();
                self.notice.get_or_insert_with(|| "Sesión guardada".into());
            }
            other => return self.run_ui_command(event_loop, other),
        }
        self.update_title();
        self.sync_context(false);
        self.request_redraw();
    }

    fn submit_prompt(&mut self, purpose: PromptPurpose, text: String) {
        self.overlay = None;
        match purpose {
            PromptPurpose::RenameGroup(gi) => {
                if let Some(g) = self.ws.groups.get_mut(gi)
                    && !text.is_empty()
                {
                    g.name = text;
                }
            }
            PromptPurpose::RenameTab(gi, ti) => {
                if let Some(t) = self.ws.groups.get_mut(gi).and_then(|g| g.tabs.get_mut(ti)) {
                    t.name = (!text.is_empty()).then_some(text);
                }
            }
            PromptPurpose::StartupCommand(id) => {
                if let Some(p) = self.panes.get_mut(&id) {
                    p.spec.run = (!text.is_empty()).then_some(text);
                    self.notice = Some("Se lanzará al volver a abrir warprust".into());
                }
            }
            PromptPurpose::FontFamily => {
                self.save_font(text);
                self.request_redraw();
                return;
            }
            PromptPurpose::WorkflowParam | PromptPurpose::AiRequest => {
                self.submit_extra(purpose, text);
                self.request_redraw();
                return;
            }
        }
        self.dirty = true;
        self.update_title();
        self.request_redraw();
    }

    fn reload_config(&mut self) {
        let (config, mut problem) = Config::load();
        let (keymap, errors) = Keymap::new(&config.keys);
        problem = problem.or(errors.into_iter().next());
        match Theme::load(&config.theme, &config::themes_dir()) {
            Ok(t) => {
                self.colors = Palette::new(&t);
                self.theme = t;
            }
            Err(e) => problem = problem.or(Some(e)),
        }
        if let Some(r) = self.running.as_mut() {
            let px = config.font_size * r.window.scale_factor() as f32;
            match FontCache::load(px, config.font_family.as_deref()) {
                Ok(f) => {
                    let scale = r.window.scale_factor() as f32;
                    r.ui = f.sized(config.ui_font_size.unwrap_or(config.font_size) * scale);
                    let mut f = f;
                    f.set_line_height(config.line_height);
                    r.font = f;
                    r.pane_fonts.clear();
                }
                Err(e) => problem = problem.or(Some(e)),
            }
        }
        self.keymap = keymap;
        self.config = config;
        self.notice = Some(problem.unwrap_or_else(|| "Configuración recargada".into()));
    }

    // -----------------------------------------------------------------------
    // Entrada
    // -----------------------------------------------------------------------

    fn overlay_key(&mut self, event_loop: &ActiveEventLoop, event: &winit::event::KeyEvent) {
        let Some(ov) = self.overlay.as_mut() else {
            return;
        };
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.overlay = None,
            Key::Named(NamedKey::Enter) => match ov.accept() {
                Outcome::Command(c) => return self.run_command(event_loop, c),
                Outcome::Submit(p, text) => return self.submit_prompt(p, text),
                Outcome::Keep => {}
            },
            Key::Named(NamedKey::ArrowUp) => ov.move_selection(-1),
            Key::Named(NamedKey::ArrowDown) | Key::Named(NamedKey::Tab) => ov.move_selection(1),
            Key::Named(NamedKey::Backspace) => ov.backspace(),
            _ => {
                if let Some(text) = &event.text
                    && !self.modifiers.control_key()
                {
                    ov.type_text(text);
                }
            }
        }
        self.request_redraw();
    }

    fn on_click(&mut self, event_loop: &ActiveEventLoop, button: MouseButton) {
        let (x, y) = self.mouse;
        let hit = self.hits.at(x, y);

        if self.overlay.is_some() {
            match hit {
                Some(Hit::PaletteItem(i)) if button == MouseButton::Left => {
                    if let Some(ov) = self.overlay.as_mut() {
                        ov.select_index(i);
                        if let Outcome::Command(c) = ov.accept() {
                            self.run_command(event_loop, c);
                        }
                    }
                }
                Some(Hit::Overlay | Hit::PaletteItem(_)) => {}
                _ => self.overlay = None,
            }
            self.request_redraw();
            return;
        }
        if !matches!(hit, Some(Hit::PickerItem(_))) {
            self.picker_close();
        }
        if !matches!(hit, Some(Hit::TabSearch)) && self.tab_search.take().is_some() {
            self.request_redraw();
        }
        let Some(hit) = hit else {
            return;
        };

        let now = Instant::now();
        let double = button == MouseButton::Left
            && self
                .last_click
                .is_some_and(|(t, h)| h == hit && now.duration_since(t) < DOUBLE_CLICK);
        self.last_click = (button == MouseButton::Left).then_some((now, hit));
        self.clicks = if double { (self.clicks + 1).min(3) } else { 1 };
        self.tooltip_shown = false;

        // Pestañas y grupos se pueden arrastrar (empieza tras moverse un poco).
        if button == MouseButton::Left {
            let item = match hit {
                Hit::Tab(gi, ti) => Some(ux::DragItem::Tab(gi, ti)),
                Hit::Group(gi) => Some(ux::DragItem::Group(gi)),
                _ => None,
            };
            self.tab_drag = item.map(|item| ux::TabDrag {
                item,
                start: self.mouse,
                active: false,
            });
        }

        match (button, hit) {
            (MouseButton::Left, Hit::PickerItem(i)) => {
                self.picker_click(i);
                return;
            }
            (MouseButton::Left, Hit::TabSearch) => {
                self.tab_search.get_or_insert_with(String::new);
            }
            (MouseButton::Left, Hit::PlusMenu) => self.plus_menu(),
            (MouseButton::Left, Hit::SettingsButton) => self.open_settings(0),
            (MouseButton::Left, Hit::PanelEdge(k)) => {
                self.panel_drag = Some(k);
                return;
            }
            (MouseButton::Left, Hit::GroupToggle(gi)) => {
                if let Some(g) = self.ws.groups.get_mut(gi) {
                    g.collapsed = !g.collapsed;
                    self.dirty = true;
                }
            }
            (MouseButton::Left, Hit::Group(gi)) => {
                if double {
                    self.rename_group_prompt(gi);
                } else {
                    let ti = self.ws.groups[gi].active_tab;
                    self.ws.select(gi, ti);
                }
            }
            (MouseButton::Right, Hit::Group(gi) | Hit::GroupToggle(gi) | Hit::CloseGroup(gi)) => {
                self.group_menu(gi)
            }
            (MouseButton::Right, Hit::Tab(gi, ti) | Hit::CloseTab(gi, ti)) => self.tab_menu(gi, ti),
            (MouseButton::Left | MouseButton::Right, Hit::BlockFilter(id, b)) => {
                self.open_block_filter(id, b);
            }
            (MouseButton::Left | MouseButton::Right, Hit::BlockMenu(id, b)) => {
                self.ws.focus_pane(id);
                self.block_menu(id, b);
            }
            (MouseButton::Right, Hit::Pane(id)) => {
                self.ws.focus_pane(id);
                self.dev.focus = false;
                if self.config.right_click_paste {
                    self.paste(id);
                } else {
                    self.pane_menu(id);
                }
            }
            (MouseButton::Right, Hit::ExplorerRow(i) | Hit::ExplorerToggle(i)) => {
                self.explorer_menu(i)
            }
            (MouseButton::Left, Hit::CloseGroup(gi)) => {
                let ask = self.ask_close_group(gi);
                return self.run_command(event_loop, ask);
            }
            (MouseButton::Left, Hit::SidebarButton) => {
                return self.perform(event_loop, Action::ToggleSidebar);
            }
            (MouseButton::Left, Hit::ExplorerButton) => self.explorer_button(),
            (MouseButton::Left, Hit::Tab(gi, ti)) => {
                self.ws.select(gi, ti);
                if double {
                    self.rename_tab_prompt(gi, ti);
                }
            }
            (MouseButton::Left, Hit::CloseTab(gi, ti)) => {
                let ask = self.ask_close_tab(gi, ti);
                return self.run_command(event_loop, ask);
            }
            (MouseButton::Middle, Hit::Tab(gi, ti)) => {
                return self.close_tab(event_loop, gi, ti);
            }
            (MouseButton::Left, Hit::NewTab) => return self.perform(event_loop, Action::NewTab),
            (MouseButton::Left, Hit::NewGroup) => {
                return self.perform(event_loop, Action::NewGroup);
            }
            (MouseButton::Left, Hit::Pane(id)) => {
                self.ws.focus_pane(id);
                self.dev.focus = false;
                if self.modifiers.control_key() && self.ctrl_click(id) {
                    self.request_redraw();
                    return;
                }
                // Clic: bloque (como antes). Doble clic: palabra. Triple: línea.
                // En pantalla completa (vim, htop) no hay bloques.
                if self.clicks == 1
                    && !self.pane_is_alt(id)
                    && let Some((_, rect)) = self.pane_rects.iter().find(|(p, _)| *p == id)
                {
                    let rect = *rect;
                    self.click_pane(id, rect, false);
                }
                self.start_selection(id, self.clicks);
            }
            (MouseButton::Left, Hit::ExplorerToggle(i)) => self.explorer_activate(i),
            (MouseButton::Left, Hit::ExplorerRow(i)) => {
                if double {
                    self.dev.explorer.selected = i;
                    self.explorer_open_selected(false);
                } else {
                    self.explorer_activate(i);
                }
            }
            (MouseButton::Left, Hit::Favorite(i)) => self.open_favorite(i),
            (MouseButton::Left, Hit::GitLink) => self.open_remote(false),
            (MouseButton::Left, Hit::ReviewLink) => self.open_remote(true),
            (MouseButton::Left, Hit::LaunchLink) => {
                self.open_launch_in(self.dev.explorer.root.clone());
                self.request_redraw();
                return;
            }
            (MouseButton::Left, Hit::Explorer) => self.dev.focus = true,
            (MouseButton::Left, Hit::Divider(i)) => self.drag = self.dividers.get(i).cloned(),
            _ => return,
        }
        self.update_title();
        self.sync_context(false);
        self.request_redraw();
    }

    fn on_drag(&mut self) {
        let Some(d) = &self.drag else {
            return;
        };
        let (x, y) = self.mouse;
        let ratio = match d.axis {
            Axis::Row => (x - d.area.x as f64) / d.area.w.max(1) as f64,
            Axis::Column => (y - d.area.y as f64) / d.area.h.max(1) as f64,
        };
        let path = d.path.clone();
        if let Some(tab) = self.ws.tab_mut() {
            tab.layout.set_ratio(&path, ratio as f32);
        }
        self.request_redraw();
    }

    fn hover_cursor(&self) {
        let Some(r) = &self.running else {
            return;
        };
        let hit = self.hits.at(self.mouse.0, self.mouse.1);
        let icon = match self.drag.as_ref().map(|d| d.axis).or_else(|| match hit {
            Some(Hit::Divider(i)) => self.dividers.get(i).map(|d| d.axis),
            Some(Hit::PanelEdge(_)) => Some(Axis::Row),
            _ => None,
        }) {
            Some(Axis::Row) => CursorIcon::ColResize,
            Some(Axis::Column) => CursorIcon::RowResize,
            None if self.panel_drag.is_some() => CursorIcon::ColResize,
            None if self.tab_drag.as_ref().is_some_and(|d| d.active) => CursorIcon::Grabbing,
            None => match hit {
                Some(Hit::Pane(_)) if self.modifiers.control_key() => CursorIcon::Pointer,
                Some(Hit::Pane(_)) => CursorIcon::Text,
                _ => CursorIcon::Default,
            },
        };
        r.window.set_cursor(icon);
    }

    // -----------------------------------------------------------------------
    // Dibujo
    // -----------------------------------------------------------------------

    fn redraw(&mut self) {
        let titles: Vec<Vec<String>> = (0..self.ws.groups.len())
            .map(|gi| {
                (0..self.ws.groups[gi].tabs.len())
                    .map(|ti| self.tab_title(gi, ti))
                    .collect()
            })
            .collect();
        // Lo visible deja de estar «pendiente».
        if let Some(tab) = self.ws.tab() {
            for id in tab.layout.panes() {
                self.activity.remove(&id);
                self.errors.remove(&id);
            }
        }
        let errors: Vec<Vec<bool>> = self
            .ws
            .groups
            .iter()
            .map(|g| {
                g.tabs
                    .iter()
                    .map(|t| t.layout.panes().iter().any(|p| self.errors.contains(p)))
                    .collect()
            })
            .collect();
        let subtitles: Vec<Vec<String>> = (0..self.ws.groups.len())
            .map(|gi| {
                (0..self.ws.groups[gi].tabs.len())
                    .map(|ti| self.tab_subtitle(gi, ti))
                    .collect()
            })
            .collect();
        let mem_labels = self.sync_memory();
        let mem_status = self.status_memory();
        // ¿Hay iconos de Material Design? Se mira una sola vez y solo con el
        // explorador abierto (buscarlos puede cargar una fuente de respaldo).
        if self.nerd.is_none() && self.dev.open {
            self.nerd = self.running.as_mut().map(|r| r.ui.has('\u{F024B}'));
        }
        let nerd = self.nerd.unwrap_or(false);
        let drag_label = self.drag_label();
        let tooltip = self.tooltip_text();
        let hover_pane = self.hover_pane;
        let hover_block = self.hover_block;
        let panel_cells = self.panel_cells;
        let mouse = (self.mouse.0 as i32, self.mouse.1 as i32);
        let activity: Vec<Vec<bool>> = self
            .ws
            .groups
            .iter()
            .map(|g| {
                g.tabs
                    .iter()
                    .map(|t| t.layout.panes().iter().any(|p| self.activity.contains(p)))
                    .collect()
            })
            .collect();
        let palette_hint = self.keymap.hint(Action::CommandPalette);

        let App {
            running,
            ws,
            panes,
            theme,
            colors,
            overlay,
            hits,
            pane_rects,
            dividers,
            sidebar,
            notice,
            dev,
            config,
            search,
            pk,
            tab_search,
            ..
        } = self;
        let Some(r) = running.as_mut() else {
            return;
        };
        let size = r.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };
        if r.surface.resize(w, h).is_err() {
            return;
        }
        let Ok(mut buffer) = r.surface.buffer_mut() else {
            return;
        };
        let m = Metrics::new(&r.ui, r.window.scale_factor()).panels(panel_cells);
        let mut frame = Frame::new(&mut buffer, w.get(), h.get());
        let panels = ui::Panels {
            sidebar: *sidebar,
            explorer: dev.open,
            status: config.status_bar,
        };
        let chrome = ui::chrome(w.get(), h.get(), &m, panels);
        hits.clear();

        // Fondo (se ve en los divisores entre paneles).
        frame.fill(chrome.content, theme.border);

        let accent = theme.group_color(ws.group().map_or(0, |g| g.color));
        let block_style = renderer::BlockStyle {
            ok: theme.ansi[2],
            err: theme.ansi[1],
            running: accent,
            muted: theme.muted,
            accent,
            find: theme.ansi[3],
            separator: crate::theme::mix(theme.background, theme.border, 200),
        };
        let mut pk_draw = None;
        if let Some(tab) = ws.tab() {
            let (rects, divs) = tab.layout.compute(chrome.content, m.gap);
            let multi = rects.len() > 1;
            let mut used_sizes = HashSet::new();
            let mut picker_at = None;
            for (id, rect) in &rects {
                let Some(p) = panes.get_mut(id) else {
                    continue;
                };
                // Zoom propio del panel: otra caché de glifos del mismo tipo de letra.
                let font = if p.view.zoom == 0 {
                    &mut r.font
                } else {
                    let px = (r.font.size() * (1.0 + 0.1 * p.view.zoom as f32))
                        .round()
                        .max(6.0);
                    used_sizes.insert(px as u32);
                    let base = &r.font;
                    r.pane_fonts
                        .entry(px as u32)
                        .or_insert_with(|| base.sized(px))
                };
                let (cw, ch) = (font.cell_width, font.cell_height);
                p.view.cell = (cw, ch);
                p.view.origin = (rect.x + m.term_pad as i32, rect.y + m.term_pad as i32);
                p.session
                    .resize(grid_size(*rect, m.term_pad, cw, ch), (cw as u16, ch as u16));
                let focused = *id == tab.focus;
                let needle = search
                    .as_ref()
                    .filter(|s| s.pane == *id)
                    .and_then(blockui::Search::needle);
                let filter_block = search
                    .as_ref()
                    .filter(|s| s.pane == *id)
                    .and_then(|s| s.block);
                let term = p.session.term.lock();
                let log = p.session.blocks.lock().ok();
                let pv = renderer::PaneView {
                    folded: &p.view.folded,
                    query: needle.as_deref(),
                    selected: p.view.selected,
                    scroll: p.view.scroll,
                    log: log.as_deref(),
                    style: &block_style,
                    selection: term.selection.as_ref().and_then(|s| s.to_range(&term)),
                    filter_block,
                };
                let (rows, row_blocks) = renderer::draw(
                    &mut frame, *rect, m.term_pad, &term, font, colors, focused, &pv,
                );
                // Punto bajo el cursor para el selector en línea.
                if pk.open.is_some() && pk.pane == *id {
                    let cur = term.grid().cursor.point;
                    if let Some(row) = rows
                        .iter()
                        .position(|r| *r == crate::blocks::VRow::Line(cur.line.0))
                    {
                        picker_at = Some((
                            (
                                p.view.origin.0 + (cur.column.0 as u32 * cw) as i32,
                                p.view.origin.1 + ((row as u32 + 1) * ch) as i32,
                            ),
                            *rect,
                        ));
                    }
                }
                // Barra de desplazamiento fina, solo con el ratón encima.
                if hover_pane == Some(*id) && !term.mode().contains(TermMode::ALT_SCREEN) {
                    use alacritty_terminal::grid::Dimensions;
                    let shown = term.screen_lines();
                    let total = term.grid().total_lines();
                    let offset = term.grid().display_offset();
                    ui::draw_scrollbar(&mut frame, *rect, total, shown, offset, theme.muted);
                }
                let alt = term.mode().contains(TermMode::ALT_SCREEN);
                drop(log);
                drop(term);
                p.view.rows = rows;
                // Botones del bloque bajo el ratón (o del que se filtra), en
                // su primera fila visible, como en Warp.
                let tools = filter_block
                    .or(hover_block.filter(|(h, _)| h == id).map(|(_, b)| b))
                    .filter(|_| !alt);
                let mut tools_y = None;
                if let Some(b) = tools
                    && let Some(row) = row_blocks.iter().position(|x| *x == Some(b))
                {
                    let y = p.view.origin.1 + (row as u32 * ch) as i32;
                    let ids = (*id, b);
                    ui::draw_block_tools(
                        &mut frame,
                        &m,
                        *rect,
                        y,
                        ch,
                        ids,
                        filter_block == Some(b),
                        theme,
                        hits,
                    );
                    tools_y = Some(y + ch as i32 + 2);
                }
                p.view.row_blocks = row_blocks;
                if let Some(s) = search.as_ref().filter(|s| s.pane == *id) {
                    if s.block.is_some() {
                        let y = tools_y.unwrap_or(rect.y + m.term_pad as i32);
                        ui::draw_block_filter(&mut frame, &mut r.ui, &m, *rect, y, s, theme);
                    } else {
                        ui::draw_search(&mut frame, &mut r.ui, &m, *rect, s, theme, accent);
                    }
                }
                if multi && focused {
                    frame.outline(*rect, 1, accent);
                }
                hits.insert_under(*rect, Hit::Pane(*id));
            }
            // Los divisores reciben el ratón con un margen extra para que
            // sea fácil atinarles.
            let grab = (m.term_pad / 2) as i32;
            for (i, d) in divs.iter().enumerate() {
                let r = d.rect;
                let zone = match d.axis {
                    Axis::Row => Rect::new(r.x - grab, r.y, r.w + 2 * grab as u32, r.h),
                    Axis::Column => Rect::new(r.x, r.y - grab, r.w, r.h + 2 * grab as u32),
                };
                hits.push(zone, Hit::Divider(i));
            }
            *pane_rects = rects;
            *dividers = divs;
            r.pane_fonts.retain(|k, _| used_sizes.contains(k));
            pk_draw = picker_at;
        }

        let view = View {
            ws,
            titles: &titles,
            activity: &activity,
            errors: &errors,
            theme,
            palette_hint,
            sidebar_open: *sidebar,
            explorer_open: dev.open,
            tab_query: tab_search.as_deref(),
            subtitles: &subtitles,
            mem: &mem_labels,
        };
        ui::draw_topbar(&mut frame, &m, chrome.topbar, &view, hits);
        if let Some(area) = chrome.sidebar {
            ui::draw_sidebar(&mut frame, &mut r.ui, &m, area, &view, hits);
        }
        ui::draw_tabbar(&mut frame, &mut r.ui, &m, chrome.tabbar, &view, hits);

        dev.rect = chrome.explorer;
        if let Some(area) = chrome.explorer {
            let favorites = dev.favorites_here();
            let ev = ui::ExplorerView {
                explorer: &dev.explorer,
                git: dev.explorer_git(),
                favorites: &favorites,
                focused: dev.focus,
                theme,
                accent,
                nerd,
            };
            dev.tree_rows = ui::draw_explorer(&mut frame, &mut r.ui, &m, area, &ev, hits);
        }
        if let Some(area) = chrome.status {
            let last_exit = ws
                .focused()
                .and_then(|id| panes.get(&id))
                .and_then(|p| p.session.report().last_exit);
            let sv = ui::StatusView {
                dir: dev.ctx_dir.as_deref().map(crate::context::display_path),
                git: dev.ctx_git(),
                node: dev.ctx_node.as_deref(),
                last_exit,
                mem: mem_status.as_ref(),
                theme,
                accent,
            };
            ui::draw_status(&mut frame, &mut r.ui, &m, area, &sv);
        }
        // Bordes arrastrables de los paneles laterales.
        let edge = |a: Rect| Rect::new(a.right() - 3, a.y, 6, a.h);
        if let Some(a) = chrome.sidebar {
            hits.push(edge(a), Hit::PanelEdge(0));
        }
        if let Some(a) = chrome.explorer {
            hits.push(edge(a), Hit::PanelEdge(1));
        }
        if let (Some((at, rect)), Some(p)) = (pk_draw, pk.open.as_ref()) {
            ui::draw_picker(&mut frame, &mut r.ui, &m, at, rect, p, theme, hits);
        }
        if let Some(n) = notice.as_deref() {
            ui::draw_toast(&mut frame, &mut r.ui, &m, chrome.content, n, theme);
        }

        if let Some(ov) = overlay.as_ref() {
            let top = chrome.tabbar.bottom() + m.row_h as i32;
            ui::draw_overlay(&mut frame, &mut r.ui, &m, top, ov, theme, hits);
        }
        if let Some(text) = drag_label.or(tooltip) {
            ui::draw_label(&mut frame, &mut r.ui, &m, mouse, &text, theme);
        }
        let _ = buffer.present();
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        if let Err(err) = self.start(event_loop) {
            eprintln!("{APP_NAME}: no se pudo iniciar: {err}");
            event_loop.exit();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wakeup(id) => {
                // Un panel oculto solo provoca un redibujado la primera vez,
                // para mostrar el punto de «salida nueva».
                if self.is_visible(id) || (self.panes.contains_key(&id) && self.activity.insert(id))
                {
                    self.request_redraw();
                }
                self.on_pane_output(id);
                self.check_finished(id);
                self.picker_wakeup(id);
            }
            UserEvent::ConfigChanged => self.on_config_changed(),
            UserEvent::Title(id, t) => {
                if let Some(p) = self.panes.get_mut(&id) {
                    p.title = t;
                    self.update_title();
                    self.request_redraw();
                }
            }
            UserEvent::PtyWrite(id, s) => {
                if let Some(p) = self.panes.get(&id) {
                    p.session.write(s.into_bytes());
                }
            }
            UserEvent::Exit(id) => {
                if self.panes.contains_key(&id) {
                    self.close_pane(event_loop, id);
                    self.sync_context(false);
                }
            }
            UserEvent::Git(info) => self.on_git(*info),
            UserEvent::Fs(paths) => self.on_fs(paths),
            UserEvent::Extra(done) => self.on_extra(*done),
            UserEvent::Mem(snap) => {
                self.mem_snap = *snap;
                if self.config.show_memory {
                    self.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Guardar tras cambios de estructura (pestañas, grupos, nombres...),
        // no en cada fotograma: así un cierre inesperado pierde poco.
        if self.dirty && self.drag.is_none() && self.panel_drag.is_none() {
            self.save_state();
        }
        self.schedule(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if self.running.is_none() {
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                self.save_state();
                event_loop.exit();
            }

            WindowEvent::Resized(_) => self.request_redraw(),

            // Al cambiar a otra ventana se guarda la sesión: así los
            // directorios quedan al día aunque el equipo se apague sin cerrar.
            WindowEvent::Focused(false) => {
                self.window_focused = false;
                self.save_state();
            }
            // Al volver (p. ej. tras guardar en el editor) git puede haber cambiado.
            WindowEvent::Focused(true) => {
                self.window_focused = true;
                if self.dev.open || self.config.status_bar {
                    self.refresh_git();
                }
            }

            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let px = self.config.font_size * scale_factor as f32;
                let ui_px =
                    self.config.ui_font_size.unwrap_or(self.config.font_size) * scale_factor as f32;
                if let Some(r) = self.running.as_mut() {
                    r.font.set_size(px);
                    r.ui.set_size(ui_px);
                    r.pane_fonts.clear();
                }
                self.request_redraw();
            }

            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),

            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let mods = self.modifiers;
                let action = self.keymap.lookup(&event.key_without_modifiers(), mods);

                if self.overlay.is_some() {
                    if action == Some(Action::CommandPalette) {
                        self.overlay = None;
                        self.request_redraw();
                    } else {
                        self.overlay_key(event_loop, &event);
                    }
                    return;
                }
                if self.tab_search_key(&event) {
                    return;
                }
                // Un aviso se descarta con la siguiente tecla.
                if self.notice.take().is_some() {
                    self.request_redraw();
                }
                if self.search_key(&event) {
                    return;
                }
                if self.picker_key(&event) {
                    return;
                }
                if let Some(action) = action
                    && !self.pass_through(action)
                {
                    return self.perform(event_loop, action);
                }
                if self.explorer_key(&event)
                    || self.escape_selection(&event)
                    || self.ctrl_c_copies(&event)
                    || self.keyboard_select(&event)
                    || self.delete_selection(&event)
                {
                    return;
                }

                let Some(id) = self.ws.focused() else {
                    return;
                };
                let Some(p) = self.panes.get(&id) else {
                    return;
                };
                let mode = *p.session.term.lock().mode();
                if let Some(bytes) = input::key_to_bytes(&event, mods, mode) {
                    // Escribir vuelve al final del historial, como en cualquier terminal.
                    p.session.term.lock().scroll_display(Scroll::Bottom);
                    p.session.write(bytes);
                    let redraw = p.view.selected.is_some() || p.view.scroll > 0;
                    self.on_typed(id);
                    self.picker_typed(id);
                    if redraw {
                        self.request_redraw();
                    }
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = (position.x, position.y);
                // Los menús contextuales resaltan la opción bajo el ratón.
                if let Some(ov @ Overlay::Palette { at: Some(_), .. }) = self.overlay.as_mut()
                    && let Some(Hit::PaletteItem(i)) = self.hits.at(position.x, position.y)
                {
                    ov.select_index(i);
                    self.request_redraw();
                }
                if self.drag.is_some() {
                    self.on_drag();
                }
                if let Some(Hit::PickerItem(i)) = self.hits.at(position.x, position.y)
                    && let Some(p) = self.pk.open.as_mut()
                    && p.selected != i
                {
                    p.selected = i;
                    self.request_redraw();
                }
                self.update_selection();
                self.drag_move();
                self.track_hover();
                self.hover_cursor();
            }

            WindowEvent::MouseInput { state, button, .. } => match state {
                ElementState::Pressed => self.on_click(event_loop, button),
                ElementState::Released => {
                    if self.drag.take().is_some() {
                        self.dirty = true;
                        self.hover_cursor();
                    }
                    self.end_selection();
                    if self.drag_end() {
                        self.hover_cursor();
                    }
                }
            },

            WindowEvent::MouseWheel { delta, .. } => {
                let Some(r) = self.running.as_ref() else {
                    return;
                };
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => (y * 3.0) as i32,
                    MouseScrollDelta::PixelDelta(p) => (p.y / r.font.cell_height as f64) as i32,
                };
                let (mx, my) = self.mouse;
                if matches!(self.hits.at(mx, my), Some(Hit::PickerItem(_))) {
                    let up = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y > 0.0,
                        MouseScrollDelta::PixelDelta(p) => p.y > 0.0,
                    };
                    self.picker_scroll(if up { 1 } else { -1 });
                    return;
                }
                // Ctrl+rueda: zoom (con Alt, solo del panel con foco).
                if self.modifiers.control_key() {
                    let up = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y > 0.0,
                        MouseScrollDelta::PixelDelta(p) => p.y > 0.0,
                    };
                    let action = match (self.modifiers.alt_key(), up) {
                        (false, true) => Action::ZoomIn,
                        (false, false) => Action::ZoomOut,
                        (true, true) => Action::PaneZoomIn,
                        (true, false) => Action::PaneZoomOut,
                    };
                    return self.perform(event_loop, action);
                }
                if self.dev.rect.is_some_and(|r| r.contains(mx, my)) {
                    if lines != 0 {
                        self.explorer_scroll(lines);
                    }
                    return;
                }
                // El panel bajo el ratón, aunque no tenga el foco.
                let target = self
                    .pane_rects
                    .iter()
                    .find(|(_, rect)| rect.contains(mx, my))
                    .map(|(id, _)| *id);
                if let Some(id) = target
                    && lines != 0
                    && self.scroll_view(id, lines)
                {
                    return;
                }
                let Some(p) = target.and_then(|id| self.panes.get(&id)) else {
                    return;
                };
                if lines != 0 {
                    let mut term = p.session.term.lock();
                    if term.mode().contains(TermMode::ALT_SCREEN) {
                        // En programas a pantalla completa (vim, less, htop) se
                        // envían flechas en lugar de mover el historial.
                        let seq: &[u8] = if lines > 0 { b"\x1b[A" } else { b"\x1b[B" };
                        drop(term);
                        for _ in 0..lines.unsigned_abs() {
                            p.session.write(seq);
                        }
                    } else {
                        term.scroll_display(Scroll::Delta(lines));
                        drop(term);
                        self.request_redraw();
                    }
                }
            }

            WindowEvent::RedrawRequested => self.redraw(),

            _ => {}
        }
    }
}

fn state_path() -> PathBuf {
    config::config_dir().join("state.toml")
}

/// Celdas que caben en un panel.
fn grid_size(rect: Rect, pad: u32, cw: u32, ch: u32) -> GridSize {
    let w = rect.w.saturating_sub(2 * pad);
    let h = rect.h.saturating_sub(2 * pad);
    GridSize {
        columns: (w / cw.max(1)).max(2) as usize,
        lines: (h / ch.max(1)).max(1) as usize,
    }
}

/// Icono de la ventana. En Windows se usa el del .exe (varios tamaños, el
/// mismo que se ve en el Explorador y la barra de tareas).
fn window_icon() -> Option<winit::window::Icon> {
    #[cfg(windows)]
    {
        use winit::platform::windows::IconExtWindows;
        if let Ok(icon) = winit::window::Icon::from_resource(1, None) {
            return Some(icon);
        }
    }
    winit::window::Icon::from_rgba(include_bytes!("resources/icon-64.rgba").to_vec(), 64, 64).ok()
}
