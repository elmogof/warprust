//! Menús contextuales (clic derecho) y confirmaciones antes de cerrar.

use std::path::Path;

use winit::event_loop::ActiveEventLoop;

use super::App;
use crate::commands::{BlockOp, Command, Extra, Item, Overlay};
use crate::config::Action;
use crate::context;
use crate::layout::PaneId;
use crate::theme::GROUP_COLORS;

#[cfg(windows)]
const REVEAL: &str = "Mostrar en el Explorador de Windows";
#[cfg(target_os = "macos")]
const REVEAL: &str = "Mostrar en Finder";
#[cfg(not(any(windows, target_os = "macos")))]
const REVEAL: &str = "Abrir la carpeta contenedora";

impl App {
    fn item(&self, label: impl Into<String>, action: Option<Action>, command: Command) -> Item {
        Item {
            label: label.into(),
            hint: action.and_then(|a| self.keymap.hint(a)).unwrap_or_default(),
            command,
        }
    }

    fn open_menu(&mut self, items: Vec<Item>) {
        let (x, y) = self.mouse;
        self.overlay = Some(Overlay::menu(items, x as i32, y as i32));
    }

    /// Envuelve `cmd` en una confirmación si `confirm_close` está activo.
    pub(super) fn ask(&self, message: String, cmd: Command) -> Command {
        if self.config.confirm_close {
            Command::Ask(message, Box::new(cmd))
        } else {
            cmd
        }
    }

    pub(super) fn ask_close_group(&self, gi: usize) -> Command {
        let g = &self.ws.groups[gi];
        let n = g.tabs.len();
        let tabs = if n == 1 {
            "su pestaña".to_string()
        } else {
            format!("sus {n} pestañas")
        };
        self.ask(
            format!("¿Cerrar el grupo «{}» y {tabs}?", g.name),
            Command::CloseGroupAt(gi),
        )
    }

    pub(super) fn ask_close_tab(&self, gi: usize, ti: usize) -> Command {
        let title = self.tab_title(gi, ti);
        self.ask(
            format!("¿Cerrar la pestaña «{title}»?"),
            Command::CloseTabAt(gi, ti),
        )
    }

    pub(super) fn ask_close_pane(&self, id: PaneId) -> Command {
        let label = self.pane_label(id);
        self.ask(
            format!("¿Cerrar el panel «{label}»?"),
            Command::ClosePaneId(id),
        )
    }

    pub(super) fn group_menu(&mut self, gi: usize) {
        let Some(g) = self.ws.groups.get(gi) else {
            return;
        };
        let n = self.ws.groups.len();
        let at = Command::GoTo(gi, g.active_tab);
        let fold = if g.collapsed { "Desplegar" } else { "Plegar" };
        let sep = || Item {
            label: "-".into(),
            hint: String::new(),
            command: Command::Extra(crate::commands::Extra::Noop),
        };
        let (pinned, ntabs, color) = (g.pinned, g.tabs.len(), g.color);
        let mut items = vec![
            self.item(
                if pinned {
                    "Soltar grupo"
                } else {
                    "Fijar grupo"
                },
                None,
                Command::PinGroup(gi),
            ),
            sep(),
        ];
        if ntabs > 1 {
            items.push(self.item("Desagrupar pestañas", None, Command::Ungroup(gi)));
        }
        items.push(self.item(
            "Nueva pestaña en el grupo",
            Some(Action::NewTab),
            Command::Seq(vec![at.clone(), Command::Run(Action::NewTab)]),
        ));
        items.push(sep());
        if gi > 0 {
            items.push(self.item(
                "Subir grupo",
                None,
                Command::Seq(vec![at.clone(), Command::MoveGroup(-1)]),
            ));
        }
        if gi + 1 < n {
            items.push(self.item(
                "Bajar grupo",
                None,
                Command::Seq(vec![at.clone(), Command::MoveGroup(1)]),
            ));
        }
        items.push(self.item(
            "Renombrar…",
            Some(Action::RenameGroup),
            Command::RenameGroupAt(gi),
        ));
        items.push(self.item(
            fold,
            Some(Action::ToggleGroup),
            Command::Seq(vec![at, Command::Run(Action::ToggleGroup)]),
        ));
        items.push(sep());
        items.push(self.item(
            "Cerrar todas las pestañas del grupo",
            None,
            self.ask_close_group(gi),
        ));
        if n > 1 {
            items.push(self.item(
                "Cerrar los demás grupos",
                None,
                self.ask(
                    format!("¿Cerrar los otros {} grupos?", n - 1),
                    Command::CloseOtherGroups(gi),
                ),
            ));
        }
        if gi + 1 < n {
            items.push(self.item(
                "Cerrar los grupos de abajo",
                None,
                self.ask(
                    format!("¿Cerrar los {} grupos de abajo?", n - gi - 1),
                    Command::CloseGroupsBelow(gi),
                ),
            ));
        }
        for (ci, (name, _)) in GROUP_COLORS.iter().enumerate() {
            let mut it = self.item(*name, None, Command::SetGroupColor(gi, ci));
            if ci == color {
                it.hint = "actual".into();
            }
            items.push(it);
        }
        self.open_menu(items);
    }

    pub(super) fn tab_menu(&mut self, gi: usize, ti: usize) {
        let at = Command::GoTo(gi, ti);
        let seq = |c: Command| Command::Seq(vec![at.clone(), c]);
        let mut items = vec![
            self.item(
                "Renombrar…",
                Some(Action::RenameTab),
                Command::RenameTabAt(gi, ti),
            ),
            self.item(
                "Dividir a la derecha",
                Some(Action::SplitRight),
                seq(Command::Run(Action::SplitRight)),
            ),
            self.item(
                "Dividir abajo",
                Some(Action::SplitDown),
                seq(Command::Run(Action::SplitDown)),
            ),
            self.item("Comando al abrir…", None, seq(Command::EditStartup)),
        ];
        for (g2, g) in self.ws.groups.iter().enumerate() {
            if g2 != gi {
                items.push(self.item(
                    format!("Mover a «{}»", g.name),
                    None,
                    seq(Command::MoveTabToGroup(g2)),
                ));
            }
        }
        items.push(self.item(
            "Reabrir la última pestaña cerrada",
            Some(Action::ReopenTab),
            Command::Run(Action::ReopenTab),
        ));
        items.push(self.item(
            "Mover a un grupo nuevo",
            None,
            seq(Command::MoveTabToNewGroup),
        ));
        items.push(self.item(
            "Cerrar pestaña",
            Some(Action::CloseTab),
            self.ask_close_tab(gi, ti),
        ));
        // Color propio de la pestaña (como en Warp).
        let current = self.ws.groups[gi].tabs[ti].color;
        for (ci, (name, _)) in GROUP_COLORS.iter().enumerate() {
            let mut it = self.item(*name, None, Command::SetTabColor(gi, ti, ci));
            if current == Some(ci) {
                it.hint = "actual".into();
            }
            items.push(it);
        }
        self.open_menu(items);
    }

    pub(super) fn pane_menu(&mut self, id: PaneId) {
        let seq = |a: Action| Command::Seq(vec![Command::FocusPane(id), Command::Run(a)]);
        let mut items = Vec::new();
        if self.selection_text(id).is_some() {
            items.push(self.item(
                "Copiar selección",
                Some(Action::CopySelection),
                seq(Action::CopySelection),
            ));
        }
        items.extend([
            self.item(
                "Copiar salida del bloque",
                Some(Action::CopyOutput),
                seq(Action::CopyOutput),
            ),
            self.item(
                "Copiar comando del bloque",
                Some(Action::CopyCommand),
                seq(Action::CopyCommand),
            ),
            self.item("Pegar", Some(Action::Paste), seq(Action::Paste)),
            self.item("Buscar…", Some(Action::Find), seq(Action::Find)),
            self.item(
                "Volver a ejecutar",
                Some(Action::RerunBlock),
                seq(Action::RerunBlock),
            ),
            self.item(
                "Dividir a la derecha",
                Some(Action::SplitRight),
                seq(Action::SplitRight),
            ),
            self.item(
                "Dividir abajo",
                Some(Action::SplitDown),
                seq(Action::SplitDown),
            ),
            self.item(
                "Aumentar fuente de este panel",
                Some(Action::PaneZoomIn),
                seq(Action::PaneZoomIn),
            ),
            self.item(
                "Reducir fuente de este panel",
                Some(Action::PaneZoomOut),
                seq(Action::PaneZoomOut),
            ),
        ]);
        if self.extra_enabled(Action::AiExplain) {
            items.push(self.item(
                "Explicar el error (IA)",
                Some(Action::AiExplain),
                seq(Action::AiExplain),
            ));
        }
        items.push(self.item(
            "Cerrar panel",
            Some(Action::ClosePane),
            self.ask_close_pane(id),
        ));
        self.open_menu(items);
    }

    /// Menú «⋮» de un bloque, como en Warp.
    pub(super) fn block_menu(&mut self, pane: PaneId, block: u32) {
        let op = |o: BlockOp| Command::BlockOp(pane, block, o);
        let filtered = self
            .search
            .as_ref()
            .is_some_and(|s| s.pane == pane && s.block == Some(block) && !s.query.is_empty());
        let folded = self
            .panes
            .get(&pane)
            .is_some_and(|p| p.view.folded.contains(&block));
        let sep = || Item {
            label: "-".into(),
            hint: String::new(),
            command: Command::Extra(Extra::Noop),
        };
        let mut items = vec![
            self.item("Copiar", None, op(BlockOp::Copy)),
            self.item(
                "Copiar salida",
                Some(Action::CopyOutput),
                op(BlockOp::CopyOutput),
            ),
        ];
        if filtered {
            items.push(self.item("Copiar salida filtrada", None, op(BlockOp::CopyFiltered)));
        }
        items.extend([
            self.item(
                "Copiar comando",
                Some(Action::CopyCommand),
                op(BlockOp::CopyCommand),
            ),
            self.item("Copiar directorio de trabajo", None, op(BlockOp::CopyCwd)),
            self.item("Copiar rama git", None, op(BlockOp::CopyBranch)),
            sep(),
            self.item("Filtrar la salida", None, op(BlockOp::Filter)),
            self.item(
                if folded { "Desplegar" } else { "Plegar" },
                Some(Action::ToggleFold),
                op(BlockOp::Fold),
            ),
            self.item(
                "Volver a ejecutar",
                Some(Action::RerunBlock),
                op(BlockOp::Rerun),
            ),
            sep(),
            self.item("Ir al inicio del bloque", None, op(BlockOp::Top)),
            self.item("Ir al final del bloque", None, op(BlockOp::Bottom)),
        ]);
        self.open_menu(items);
    }

    pub(super) fn explorer_menu(&mut self, i: usize) {
        let Some(row) = self.dev.explorer.rows.get(i) else {
            return;
        };
        if row.more > 0 {
            return;
        }
        let (path, is_dir) = (row.path.clone(), row.is_dir);
        self.dev.explorer.selected = i;
        self.dev.focus = true;
        let rel = self
            .dev
            .explorer
            .relative(&path)
            .unwrap_or_else(|| path.display().to_string());
        let dir = if is_dir {
            path.clone()
        } else {
            path.parent().map(Path::to_path_buf).unwrap_or_default()
        };
        let mut items = Vec::new();
        if is_dir {
            items.push(self.item(
                "Abrir en pestaña nueva",
                None,
                Command::OpenDir(dir.clone(), false),
            ));
            items.push(self.item(
                "Abrir en panel dividido",
                None,
                Command::OpenDir(dir.clone(), true),
            ));
            items.push(self.item("cd a esta carpeta", None, Command::CdTo(dir.clone())));
            items.push(self.item(
                "Añadir o quitar de favoritos",
                Some(Action::ToggleFavorite),
                Command::Seq(vec![
                    Command::ExplorerSelect(i),
                    Command::Run(Action::ToggleFavorite),
                ]),
            ));
        } else {
            items.push(self.item(
                "Abrir con el programa predeterminado",
                None,
                Command::OpenPath(path.clone()),
            ));
            items.push(self.item(
                "Abrir su carpeta en pestaña nueva",
                None,
                Command::OpenDir(dir.clone(), false),
            ));
        }
        items.push(self.item(REVEAL, None, Command::Reveal(path.clone())));
        items.push(self.item(
            "Copiar ruta",
            None,
            Command::CopyText(path.display().to_string()),
        ));
        items.push(self.item("Copiar ruta relativa", None, Command::CopyText(rel)));
        items.push(self.item(
            "Insertar ruta en la terminal",
            None,
            Command::Extra(Extra::Insert(quote(&path))),
        ));
        self.open_menu(items);
    }

    /// Comandos de los menús y de las confirmaciones.
    pub(super) fn run_ui_command(&mut self, event_loop: &ActiveEventLoop, cmd: Command) {
        match cmd {
            Command::Seq(list) => {
                for c in list {
                    self.run_command(event_loop, c);
                }
                return;
            }
            Command::Ask(message, cmd) => self.overlay = Some(Overlay::confirm(message, *cmd)),
            Command::CloseGroupAt(gi) => return self.close_group(event_loop, gi),
            Command::CloseTabAt(gi, ti) => return self.close_tab(event_loop, gi, ti),
            Command::ClosePaneId(id) => return self.close_pane(event_loop, id),
            Command::RenameGroupAt(gi) => self.rename_group_prompt(gi),
            Command::RenameTabAt(gi, ti) => {
                if self.ws.groups.get(gi).is_some_and(|g| ti < g.tabs.len()) {
                    self.rename_tab_prompt(gi, ti);
                }
            }
            Command::SetGroupColor(gi, ci) => {
                if let Some(g) = self.ws.groups.get_mut(gi) {
                    g.color = ci;
                    self.dirty = true;
                }
            }
            Command::ExplorerSelect(i) => {
                self.dev.explorer.selected = i;
                self.dev.focus = true;
            }
            Command::OpenDir(dir, split) => self.open_dir(dir, split),
            Command::CdTo(dir) => {
                if let Some(id) = self.ws.focused() {
                    self.on_typed(id);
                    if let Some(p) = self.panes.get(&id) {
                        p.session
                            .write(format!("cd {}\r", quote(&dir)).into_bytes());
                    }
                }
                self.dev.focus = false;
            }
            Command::Reveal(path) => {
                if let Err(e) = context::reveal(&path) {
                    self.notice = Some(format!("No se pudo abrir: {e}"));
                }
            }
            Command::OpenPath(path) => {
                if let Err(e) = context::open_url(&path.display().to_string()) {
                    self.notice = Some(format!("No se pudo abrir: {e}"));
                }
            }
            Command::CopyText(text) => {
                if let Some(c) = self.clipboard() {
                    match c.set_text(text) {
                        Ok(()) => self.notice = Some("Copiado".into()),
                        Err(e) => self.notice = Some(format!("No se pudo copiar: {e}")),
                    }
                }
            }
            Command::PasteText(pane, text) => self.paste_text(pane, text),
            Command::SetTabColor(gi, ti, ci) => {
                if let Some(t) = self.ws.groups.get_mut(gi).and_then(|g| g.tabs.get_mut(ti)) {
                    // Elegir el color actual otra vez lo quita (vuelve al del grupo).
                    t.color = if t.color == Some(ci) { None } else { Some(ci) };
                    self.dirty = true;
                }
            }
            Command::PinGroup(gi) => {
                self.ws.toggle_pin(gi);
                self.dirty = true;
            }
            Command::Ungroup(gi) => {
                if let Some(g) = self.ws.groups.get(gi) {
                    let names = (0..g.tabs.len()).map(|ti| self.tab_title(gi, ti)).collect();
                    self.ws.ungroup(gi, names);
                    self.dirty = true;
                }
            }
            Command::CloseOtherGroups(gi) => {
                let n = self.ws.groups.len();
                for g in (0..n).rev().filter(|&g| g != gi) {
                    self.close_group(event_loop, g);
                }
                return;
            }
            Command::CloseGroupsBelow(gi) => {
                let n = self.ws.groups.len();
                for g in (gi + 1..n).rev() {
                    self.close_group(event_loop, g);
                }
                return;
            }
            Command::NewShell(program) => {
                let spec = crate::workspace::PaneSpec {
                    program,
                    ..self.new_pane_spec()
                };
                if let Some(id) = self.spawn_pane(spec) {
                    self.ws.add_tab(id);
                    self.dirty = true;
                    self.update_title();
                }
            }
            Command::DefaultShellMenu => self.default_shell_menu(),
            Command::BlockOp(pane, block, op) => self.block_op(pane, block, op),
            Command::SetDefaultShell(program) => {
                let value = format!(
                    "[{}]",
                    program
                        .iter()
                        .map(|a| format!("{:?}", a))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                self.config_written = Some(std::time::Instant::now());
                match crate::config::save_key("shell", &value) {
                    Ok(()) => {
                        self.reload_config();
                        self.notice = Some("Terminal predeterminada guardada".into());
                    }
                    Err(e) => self.notice = Some(format!("No se pudo guardar: {e}")),
                }
            }
            Command::Setting(key, value) => self.run_setting(key, value),
            Command::ThemeMenu => self.theme_menu(),
            Command::FontPrompt => self.font_prompt(),
            _ => {}
        }
        self.request_redraw();
    }

    /// Menú del botón «+»: terminales disponibles, grupo nuevo, reabrir.
    pub(super) fn plus_menu(&mut self) {
        let shells = crate::shell::available();
        let mut items = vec![self.item(
            "Terminal (predeterminada)",
            Some(Action::NewTab),
            Command::Run(Action::NewTab),
        )];
        for (label, program) in &shells {
            items.push(self.item(label.clone(), None, Command::NewShell(program.clone())));
        }
        let sep = || Item {
            label: "-".into(),
            hint: String::new(),
            command: Command::Extra(crate::commands::Extra::Noop),
        };
        items.push(sep());
        if !shells.is_empty() {
            items.push(self.item("Terminal predeterminada…", None, Command::DefaultShellMenu));
        }
        items.push(self.item(
            "Nuevo grupo",
            Some(Action::NewGroup),
            Command::Run(Action::NewGroup),
        ));
        items.push(sep());
        items.push(self.item(
            "Reabrir pestaña cerrada",
            Some(Action::ReopenTab),
            Command::Run(Action::ReopenTab),
        ));
        self.open_menu(items);
    }

    fn default_shell_menu(&mut self) {
        let current = self.config.shell.clone();
        let items = crate::shell::available()
            .into_iter()
            .map(|(label, program)| {
                let mut it = self.item(label, None, Command::SetDefaultShell(program.clone()));
                if program == current {
                    it.hint = "actual".into();
                }
                it
            })
            .collect();
        self.open_menu(items);
    }

    /// Muestra u oculta el explorador desde su botón (sin el paso de foco
    /// del atajo de teclado).
    pub(super) fn explorer_button(&mut self) {
        self.dev.open = !self.dev.open;
        self.dev.focus = self.dev.open;
        self.dirty = true;
        self.sync_context(true);
    }
}

/// Ruta entre comillas para escribirla en el shell.
fn quote(path: &Path) -> String {
    let s = path.display().to_string();
    if !s.contains([' ', '\'', '"', '$', '&', '(', ')', ';']) {
        return s;
    }
    if cfg!(windows) {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}
