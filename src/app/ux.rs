//! Comodidades de uso: selección con el ratón, Ctrl+clic en enlaces y rutas,
//! arrastrar pestañas y grupos, avisos (toasts) y tooltips, ajustes sin
//! editar TOML, recarga en vivo de config.toml, reabrir pestañas cerradas,
//! zoom por panel y aviso de comandos largos terminados en segundo plano.
//!
//! Nada de esto gasta en reposo: los temporizadores (toast, tooltip) solo
//! existen mientras hay algo que mostrar.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use notify::Watcher;
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::window::UserAttentionType;

use super::{App, UserEvent};
use crate::blocks::VRow;
use crate::commands::{Command, Item, Overlay, PromptPurpose};
use crate::config::{self, Action};
use crate::context;
use crate::layout::{Axis, PaneId};
use crate::theme::Theme;
use crate::ui::Hit;
use crate::workspace::PaneSpec;

pub(super) const TOAST: Duration = Duration::from_secs(4);
pub(super) const TOOLTIP: Duration = Duration::from_millis(550);
const MAX_CLOSED: usize = 20;

/// Borde entre celdas `(línea, columna)` como punto de selección: el borde
/// `col` es el lado izquierdo de la celda `col`; `columns` es el final de la
/// línea (lado derecho de la última celda).
fn edge_side((line, col): (i32, usize), cols: usize) -> (Point, Side) {
    if col >= cols {
        (Point::new(Line(line), Column(cols - 1)), Side::Right)
    } else {
        (Point::new(Line(line), Column(col)), Side::Left)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragItem {
    Tab(usize, usize),
    Group(usize),
}

pub struct TabDrag {
    pub item: DragItem,
    pub start: (f64, f64),
    pub active: bool,
}

/// Lo necesario para reabrir una pestaña cerrada.
pub struct ClosedTab {
    group: String,
    name: Option<String>,
    panes: Vec<PaneSpec>,
}

impl App {
    // -------------------------------------------------------------------
    // Selección de texto
    // -------------------------------------------------------------------

    /// Celda del panel bajo `(x, y)` (limitada al área visible).
    fn pane_point(&self, id: PaneId, (x, y): (f64, f64)) -> Option<(Point, Side)> {
        let p = self.panes.get(&id)?;
        let (cw, ch) = (p.view.cell.0.max(1) as f64, p.view.cell.1.max(1) as f64);
        let (ox, oy) = (p.view.origin.0 as f64, p.view.origin.1 as f64);
        let rows = &p.view.rows;
        if rows.is_empty() {
            return None;
        }
        let r = ((y - oy) / ch).floor().clamp(0.0, (rows.len() - 1) as f64) as usize;
        let term = p.session.term.lock();
        let cols = term.columns();
        let fx = ((x - ox) / cw).max(0.0);
        let col = (fx.floor() as usize).min(cols - 1);
        let side = if fx.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        match rows[r] {
            VRow::Line(l) => Some((Point::new(Line(l), Column(col)), side)),
            VRow::Folded { .. } => None,
        }
    }

    pub(super) fn start_selection(&mut self, id: PaneId, clicks: u8) {
        let Some((point, side)) = self.pane_point(id, self.mouse) else {
            return;
        };
        let kind = match clicks {
            1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        if let Some(p) = self.panes.get(&id) {
            let mut term = p.session.term.lock();
            // Las aplicaciones a pantalla completa (vim, htop) también se
            // pueden seleccionar: el ratón no se les reenvía.
            term.selection = Some(Selection::new(kind, point, side));
        }
        self.selecting = Some(id);
        self.kbd_sel = None;
    }

    /// Retroceso o Supr con texto marcado dentro del comando que se está
    /// escribiendo: lo borra. Se mueve el cursor del shell al final de lo
    /// marcado con flechas y se envían tantos retrocesos como caracteres, así
    /// funciona con cualquier editor de línea (bash, zsh, PowerShell, cmd).
    pub(super) fn delete_selection(&mut self, event: &winit::event::KeyEvent) -> bool {
        use alacritty_terminal::term::cell::Flags;
        use winit::keyboard::{Key, NamedKey};
        if !matches!(
            event.logical_key,
            Key::Named(NamedKey::Backspace | NamedKey::Delete)
        ) {
            return false;
        }
        let m = self.modifiers;
        if m.control_key() || m.alt_key() || m.super_key() {
            return false;
        }
        let Some(id) = self.ws.focused() else {
            return false;
        };
        let Some(p) = self.panes.get(&id) else {
            return false;
        };
        let report = p.session.report();
        if report.busy {
            return false;
        }
        let Some((sline, scol, hist)) = report.input_start else {
            return false;
        };
        let mut term = p.session.term.lock();
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return false;
        }
        let Some(range) = term.selection.as_ref().and_then(|s| s.to_range(&term)) else {
            return false;
        };
        let grid = term.grid();
        let now = grid.history_size();
        let sline = sline - (now - hist.min(now)) as i32;
        let cols = grid.columns();
        let bottom = grid.screen_lines() as i32 - 1;
        let cur = grid.cursor.point;
        if sline < -(now as i32) || sline > cur.line.0 {
            return false;
        }
        // Última línea de la entrada: la del cursor y las que continúan.
        let mut last = cur.line.0;
        while last < bottom && grid[Line(last)][Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
            last += 1;
        }
        // Celdas de cada carácter de la entrada, en orden.
        let mut chars: Vec<Point> = Vec::new();
        for line in sline..=last {
            let from = if line == sline { scol } else { 0 };
            for c in from..cols {
                let cell = &grid[Line(line)][Column(c)];
                if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    chars.push(Point::new(Line(line), Column(c)));
                }
            }
        }
        // Sin los espacios finales (que no son texto), salvo hasta el cursor.
        while let Some(pt) = chars.last() {
            if *pt >= cur && grid[pt.line][pt.column].c == ' ' {
                chars.pop();
            } else {
                break;
            }
        }
        let inside = |pt: &Point| {
            if range.is_block {
                pt.line >= range.start.line
                    && pt.line <= range.end.line
                    && pt.column >= range.start.column.min(range.end.column)
                    && pt.column <= range.start.column.max(range.end.column)
            } else {
                *pt >= range.start && *pt <= range.end
            }
        };
        let Some(a) = chars.iter().position(inside) else {
            return false;
        };
        let b = chars.iter().rposition(inside).map_or(a, |i| i + 1);
        let at = chars.iter().take_while(|pt| **pt < cur).count();
        let app = term.mode().contains(TermMode::APP_CURSOR);
        let (right, left) = if app {
            ("\x1bOC", "\x1bOD")
        } else {
            ("\x1b[C", "\x1b[D")
        };
        let mut bytes = String::new();
        if b > at {
            bytes.push_str(&right.repeat(b - at));
        } else {
            bytes.push_str(&left.repeat(at - b));
        }
        bytes.push_str(&"\x7f".repeat(b - a));
        term.selection = None;
        term.scroll_display(alacritty_terminal::grid::Scroll::Bottom);
        drop(term);
        p.session.write(bytes.into_bytes());
        self.kbd_sel = None;
        self.request_redraw();
        true
    }

    /// Ctrl+Shift+flechas marca texto desde el cursor del shell:
    /// izquierda/derecha de carácter en carácter, arriba/abajo de línea en
    /// línea. Luego Ctrl+C o Ctrl+Shift+C copian.
    pub(super) fn keyboard_select(&mut self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key, NamedKey};
        let m = self.modifiers;
        if !(m.control_key() && m.shift_key()) || m.alt_key() || m.super_key() {
            return false;
        }
        let (dl, dc): (i32, i32) = match event.logical_key {
            Key::Named(NamedKey::ArrowLeft) => (0, -1),
            Key::Named(NamedKey::ArrowRight) => (0, 1),
            Key::Named(NamedKey::ArrowUp) => (-1, 0),
            Key::Named(NamedKey::ArrowDown) => (1, 0),
            _ => return false,
        };
        let Some(id) = self.ws.focused() else {
            return false;
        };
        let Some(p) = self.panes.get(&id) else {
            return false;
        };
        let mut term = p.session.term.lock();
        let cols = term.columns();
        let top = -(term.grid().history_size() as i32);
        let bottom = term.screen_lines() as i32 - 1;
        // Sin selección (o si la hizo el ratón) se empieza en el cursor.
        let head = match self.kbd_sel {
            Some((pane, line, col)) if pane == id && term.selection.is_some() => (line, col),
            _ => {
                let cur = term.grid().cursor.point;
                let anchor = (cur.line.0, cur.column.0.min(cols));
                let (point, side) = edge_side(anchor, cols);
                term.selection = Some(Selection::new(SelectionType::Simple, point, side));
                anchor
            }
        };
        let (mut line, mut col) = head;
        if dc < 0 {
            if col > 0 {
                col -= 1;
            } else if line > top {
                line -= 1;
                col = cols - 1;
            }
        } else if dc > 0 {
            if col < cols {
                col += 1;
            } else if line < bottom {
                line += 1;
                col = 1.min(cols);
            }
        }
        line = (line + dl).clamp(top, bottom);
        let (point, side) = edge_side((line, col), cols);
        if let Some(sel) = term.selection.as_mut() {
            sel.update(point, side);
        }
        // Que el extremo quede a la vista.
        let lines = term.screen_lines() as i32;
        let off = term.grid().display_offset() as i32;
        let row = line + off;
        if row < 0 {
            term.scroll_display(alacritty_terminal::grid::Scroll::Delta(-row));
        } else if row >= lines {
            term.scroll_display(alacritty_terminal::grid::Scroll::Delta(lines - 1 - row));
        }
        drop(term);
        self.kbd_sel = Some((id, line, col));
        self.request_redraw();
        true
    }

    pub(super) fn update_selection(&mut self) {
        let Some(id) = self.selecting else { return };
        let Some((point, side)) = self.pane_point(id, self.mouse) else {
            return;
        };
        if let Some(p) = self.panes.get(&id)
            && let Some(sel) = p.session.term.lock().selection.as_mut()
        {
            sel.update(point, side);
        }
        self.request_redraw();
    }

    pub(super) fn end_selection(&mut self) {
        let Some(id) = self.selecting.take() else {
            return;
        };
        let text = self.selection_text(id);
        if text.is_none()
            && let Some(p) = self.panes.get(&id)
        {
            p.session.term.lock().selection = None;
        }
        if self.config.copy_on_select
            && let Some(text) = text
            && let Some(c) = self.clipboard()
        {
            let _ = c.set_text(text);
        }
    }

    pub(super) fn selection_text(&self, id: PaneId) -> Option<String> {
        let p = self.panes.get(&id)?;
        let term = p.session.term.lock();
        term.selection.as_ref()?.to_range(&term)?;
        // Las marcas de bloque viven como caracteres invisibles en la
        // columna 0: no deben llegar al portapapeles.
        let text: String = term
            .selection_to_string()?
            .chars()
            .filter(|c| !crate::blocks::is_mark_char(*c))
            .collect();
        (!text.is_empty()).then_some(text)
    }

    /// Copia la selección del panel con foco. `false` si no hay selección.
    /// Ctrl+C con texto seleccionado copia en vez de interrumpir, como en
    /// Windows Terminal. Sin selección, Ctrl+C llega al shell como siempre.
    pub(super) fn ctrl_c_copies(&mut self, event: &winit::event::KeyEvent) -> bool {
        let m = self.modifiers;
        if !m.control_key() || m.shift_key() || m.alt_key() || m.super_key() {
            return false;
        }
        let is_c = match &event.logical_key {
            winit::keyboard::Key::Character(c) => c.eq_ignore_ascii_case("c"),
            _ => false,
        };
        if !is_c || !self.copy_selection() {
            return false;
        }
        if let Some(p) = self.ws.focused().and_then(|id| self.panes.get(&id)) {
            p.session.term.lock().selection = None;
        }
        self.request_redraw();
        true
    }

    pub(super) fn copy_selection(&mut self) -> bool {
        let Some(text) = self.ws.focused().and_then(|id| self.selection_text(id)) else {
            return false;
        };
        if let Some(c) = self.clipboard() {
            match c.set_text(text) {
                Ok(()) => self.notice = Some("Selección copiada".into()),
                Err(e) => self.notice = Some(format!("No se pudo copiar: {e}")),
            }
        }
        true
    }

    // -------------------------------------------------------------------
    // Ctrl+clic: URLs y rutas archivo:línea
    // -------------------------------------------------------------------

    /// Abre el enlace o la ruta bajo el ratón. `false` si no hay nada.
    pub(super) fn ctrl_click(&mut self, id: PaneId) -> bool {
        let Some((point, _)) = self.pane_point(id, self.mouse) else {
            return false;
        };
        let Some(p) = self.panes.get(&id) else {
            return false;
        };
        let (line, hyperlink) = {
            let term = p.session.term.lock();
            let row = &term.grid()[point.line];
            let link = row[point.column].hyperlink().map(|h| h.uri().to_string());
            let text: String = (0..term.columns()).map(|c| row[Column(c)].c).collect();
            (text, link)
        };
        let cwd = p.session.current_dir();
        let target = hyperlink.or_else(|| token_at(&line, point.column.0));
        let Some(target) = target else {
            return false;
        };
        if is_url(&target) {
            let url = if target.starts_with("www.") {
                format!("https://{target}")
            } else {
                target
            };
            if let Err(e) = context::open_url(&url) {
                self.notice = Some(format!("No se pudo abrir el navegador: {e}"));
            }
            return true;
        }
        let Some((path, line, col)) = parse_location(&target, cwd.as_deref()) else {
            return false;
        };
        if path.is_dir() {
            self.open_dir(path, false);
        } else {
            self.open_in_editor(&path, line, col);
        }
        true
    }

    fn open_in_editor(&mut self, path: &Path, line: u32, col: u32) {
        let template = self
            .config
            .editor
            .clone()
            .filter(|e| !e.trim().is_empty())
            .unwrap_or_else(|| "code -g {file}:{line}:{col}".into());
        let file = path.display().to_string();
        let args: Vec<String> = template
            .split_whitespace()
            .map(|a| {
                a.replace("{file}", &file)
                    .replace("{line}", &line.to_string())
                    .replace("{col}", &col.to_string())
            })
            .collect();
        if args.is_empty() {
            return;
        }
        let mut cmd = if cfg!(windows) {
            // `code` es un .cmd: hay que pasar por cmd.exe para encontrarlo.
            let mut c = std::process::Command::new("cmd");
            c.arg("/C").args(&args);
            c
        } else {
            let mut c = std::process::Command::new(&args[0]);
            c.args(&args[1..]);
            c
        };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let fallback = file.clone();
        match cmd.spawn() {
            // Si el editor no existe, se abre con el programa del sistema.
            Ok(mut child) => {
                std::thread::spawn(move || {
                    if !child.wait().is_ok_and(|s| s.success()) {
                        let _ = context::open_url(&fallback);
                    }
                });
            }
            Err(_) => {
                let _ = context::open_url(&fallback);
            }
        }
    }

    // -------------------------------------------------------------------
    // Arrastrar pestañas, grupos y bordes de paneles
    // -------------------------------------------------------------------

    pub(super) fn drag_move(&mut self) {
        if let Some(k) = self.panel_drag {
            let Some(r) = &self.running else { return };
            let cw = r.ui.cell_width.max(1) as f64;
            let left = if k == 0 {
                0.0
            } else if self.sidebar {
                let m = crate::ui::Metrics::new(&r.ui, r.window.scale_factor())
                    .panels(self.panel_cells);
                m.sidebar_w as f64
            } else {
                0.0
            };
            let cells = ((self.mouse.0 - left) / cw).round().max(0.0) as u32;
            let i = k as usize;
            let cells = if i == 0 {
                cells.clamp(12, 80)
            } else {
                cells.clamp(16, 100)
            };
            if self.panel_cells[i] != cells {
                self.panel_cells[i] = cells;
                self.request_redraw();
            }
            return;
        }
        if let Some(d) = self.tab_drag.as_mut() {
            let (dx, dy) = (self.mouse.0 - d.start.0, self.mouse.1 - d.start.1);
            if !d.active && dx * dx + dy * dy > 64.0 {
                d.active = true;
            }
            if d.active {
                self.request_redraw();
            }
        }
    }

    /// Suelta lo que se arrastraba. `true` si había algo.
    pub(super) fn drag_end(&mut self) -> bool {
        if self.panel_drag.take().is_some() {
            self.dirty = true;
            return true;
        }
        let Some(d) = self.tab_drag.take() else {
            return false;
        };
        if !d.active {
            return false;
        }
        let hit = self.hits.at(self.mouse.0, self.mouse.1);
        match (d.item, hit) {
            (DragItem::Tab(gi, ti), Some(Hit::Tab(g2, t2) | Hit::CloseTab(g2, t2))) => {
                if (gi, ti) != (g2, t2) {
                    self.ws.move_tab(gi, ti, g2, Some(t2));
                }
            }
            (
                DragItem::Tab(gi, ti),
                Some(Hit::Group(g2) | Hit::GroupToggle(g2) | Hit::CloseGroup(g2)),
            ) => {
                if gi != g2 {
                    self.ws.move_tab(gi, ti, g2, None);
                }
            }
            (DragItem::Tab(gi, ti), Some(Hit::NewGroup)) => {
                self.ws.select(gi, ti);
                let name = self.ws.next_group_name();
                self.ws.move_tab_to_new_group(name);
            }
            (DragItem::Tab(gi, ti), Some(Hit::Pane(id))) => {
                let same = self
                    .ws
                    .groups
                    .get(gi)
                    .and_then(|g| g.tabs.get(ti))
                    .is_some_and(|t| t.layout.panes().contains(&id));
                if !same && !self.ws.merge_tab_into(gi, ti, id, Axis::Row) {
                    self.notice =
                        Some("Solo se pueden unir a un panel las pestañas de un panel".into());
                }
            }
            (
                DragItem::Group(gi),
                Some(Hit::Group(g2) | Hit::GroupToggle(g2) | Hit::Tab(g2, _)),
            ) => {
                self.ws.move_group_to(gi, g2);
            }
            _ => {}
        }
        self.dirty = true;
        self.update_title();
        self.request_redraw();
        true
    }

    /// Texto que acompaña al ratón mientras se arrastra.
    pub(super) fn drag_label(&self) -> Option<String> {
        let d = self.tab_drag.as_ref().filter(|d| d.active)?;
        Some(match d.item {
            DragItem::Tab(gi, ti) => {
                if gi < self.ws.groups.len() && ti < self.ws.groups[gi].tabs.len() {
                    format!("⇄ {}", self.tab_title(gi, ti))
                } else {
                    return None;
                }
            }
            DragItem::Group(gi) => format!("⇅ {}", self.ws.groups.get(gi)?.name),
        })
    }

    // -------------------------------------------------------------------
    // Toasts, tooltips y temporizadores
    // -------------------------------------------------------------------

    /// Programa el próximo despertar solo si hay un toast o un tooltip
    /// pendiente; si no, la aplicación duerme hasta el siguiente evento.
    pub(super) fn schedule(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        match (&self.notice, &self.toast) {
            (Some(n), Some((t, s))) if s == n => {
                if now >= *t + TOAST {
                    self.notice = None;
                    self.toast = None;
                    self.request_redraw();
                } else {
                    next = Some(*t + TOAST);
                }
            }
            (Some(n), _) => {
                self.toast = Some((now, n.clone()));
                next = Some(now + TOAST);
            }
            (None, _) => self.toast = None,
        }
        if let Some((hit, t)) = self.hover
            && (hit.tooltip().is_some() || matches!(hit, Hit::Tab(..)))
            && !self.tooltip_shown
        {
            let due = t + TOOLTIP;
            if now >= due {
                self.tooltip_shown = true;
                self.request_redraw();
            } else {
                next = Some(next.map_or(due, |n| n.min(due)));
            }
        }
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    /// Lleva la cuenta de lo que hay bajo el ratón para los tooltips.
    pub(super) fn track_hover(&mut self) {
        let hit = self.hits.at(self.mouse.0, self.mouse.1);
        if self.hover.map(|(h, _)| h) != hit {
            if self.tooltip_shown {
                self.request_redraw();
            }
            self.tooltip_shown = false;
            self.hover = hit.map(|h| (h, Instant::now()));
        }
        // Barra de desplazamiento: se ve con el ratón encima del panel.
        let (pane, block) = match hit {
            Some(Hit::Pane(id)) => (Some(id), self.block_at(id)),
            Some(Hit::BlockFilter(id, b) | Hit::BlockMenu(id, b)) => (Some(id), Some((id, b))),
            _ => (None, None),
        };
        if pane != self.hover_pane || block != self.hover_block {
            self.hover_pane = pane;
            self.hover_block = block;
            self.request_redraw();
        }
    }

    /// Bloque de la fila bajo el ratón.
    fn block_at(&self, id: PaneId) -> Option<(PaneId, u32)> {
        let p = self.panes.get(&id)?;
        let dy = self.mouse.1 as i32 - p.view.origin.1;
        if dy < 0 || p.view.cell.1 == 0 {
            return None;
        }
        let row = dy as usize / p.view.cell.1 as usize;
        p.view
            .row_blocks
            .get(row)
            .copied()
            .flatten()
            .map(|b| (id, b))
    }

    /// Texto del tooltip si toca mostrarlo.
    pub(super) fn tooltip_text(&self) -> Option<String> {
        if !self.tooltip_shown || self.overlay.is_some() || self.tab_drag.is_some() {
            return None;
        }
        let (hit, _) = self.hover?;
        if let Hit::Tab(gi, ti) = hit {
            return self.tab_tooltip(gi, ti);
        }
        let (text, action) = hit.tooltip()?;
        Some(match action.and_then(|a| self.keymap.hint(a)) {
            Some(k) => format!("{text}  ({k})"),
            None => text.to_string(),
        })
    }

    // -------------------------------------------------------------------
    // Comandos terminados en segundo plano
    // -------------------------------------------------------------------

    pub(super) fn check_finished(&mut self, id: PaneId) {
        let visible = self.is_visible(id) && self.window_focused;
        let hidden_tab = !self.is_visible(id);
        let Some(p) = self.panes.get_mut(&id) else {
            return;
        };
        let report = p.session.report();
        if report.commands == p.view.seen_commands {
            return;
        }
        p.view.seen_commands = report.commands;
        if visible {
            return;
        }
        let code = report.last_exit.unwrap_or(0);
        let last = p.session.blocks.lock().ok().and_then(|l| {
            l.blocks
                .back()
                .map(|b| (b.command.clone(), b.duration.unwrap_or_default()))
        });
        if code != 0 && hidden_tab {
            self.errors.insert(id);
        }
        let Some((cmd, dur)) = last else { return };
        let limit = self.config.notify_after;
        if limit == 0 || dur < Duration::from_secs(limit) {
            return;
        }
        let cmd: String = cmd.chars().take(40).collect();
        let place = match self.ws.find(id) {
            Some((g, t)) => format!(" en «{}»", self.tab_title(g, t)),
            None => String::new(),
        };
        let took = crate::renderer::format_duration(dur);
        self.notice = Some(if code == 0 {
            format!("✓ «{cmd}» terminó{place} · {took}")
        } else {
            format!("✗ «{cmd}» falló (código {code}){place} · {took}")
        });
        if !self.window_focused
            && let Some(r) = &self.running
        {
            r.window
                .request_user_attention(Some(UserAttentionType::Informational));
        }
        self.request_redraw();
    }

    // -------------------------------------------------------------------
    // RAM por pestaña
    // -------------------------------------------------------------------

    /// Pasa al hilo de medición los shells vivos y devuelve la etiqueta de
    /// RAM de cada pestaña (`[grupo][pestaña]`, vacía si aún no hay cifra).
    pub(super) fn sync_memory(&mut self) -> Vec<Vec<String>> {
        let on = self.config.show_memory;
        self.mem.set_active(on);
        if on {
            let mut roots: Vec<(PaneId, u32)> = self
                .panes
                .iter()
                .map(|(id, p)| (*id, p.session.pid()))
                .filter(|(_, pid)| *pid != 0)
                .collect();
            roots.sort_unstable();
            self.mem.set_roots(roots);
        }
        self.ws
            .groups
            .iter()
            .map(|g| {
                g.tabs
                    .iter()
                    .map(|t| match self.tab_usage(t) {
                        Some(u) if on => crate::procmem::format_bytes(u.total),
                        _ => String::new(),
                    })
                    .collect()
            })
            .collect()
    }

    /// RAM de una pestaña: la suma de sus paneles, con el desglose unido por nombre.
    fn tab_usage(&self, tab: &crate::workspace::Tab) -> Option<crate::procmem::Usage> {
        let mut found = false;
        let mut total = 0;
        let mut procs: Vec<(String, u32, u64)> = Vec::new();
        for id in tab.layout.panes() {
            let Some(u) = self.mem_snap.panes.get(&id) else {
                continue;
            };
            found = true;
            total += u.total;
            for (name, n, b) in &u.procs {
                match procs.iter_mut().find(|p| &p.0 == name) {
                    Some(p) => {
                        p.1 += n;
                        p.2 += b;
                    }
                    None => procs.push((name.clone(), *n, *b)),
                }
            }
        }
        procs.sort_by_key(|p| std::cmp::Reverse(p.2));
        procs.truncate(4);
        found.then_some(crate::procmem::Usage { total, procs })
    }

    /// Chips de RAM de la barra de estado: pestaña con foco y warprust.
    pub(super) fn status_memory(&self) -> Option<crate::ui::MemStatus> {
        if !self.config.show_memory || !self.mem.supported() || self.mem_snap.own == 0 {
            return None;
        }
        use crate::procmem::format_bytes;
        let tab = self.ws.tab().and_then(|t| self.tab_usage(t)).map(|u| {
            let top: Vec<_> = u.procs.into_iter().take(3).collect();
            let detail = crate::procmem::Usage {
                total: 0,
                procs: top,
            }
            .breakdown();
            (format_bytes(u.total), detail)
        });
        Some(crate::ui::MemStatus {
            tab,
            own: format_bytes(self.mem_snap.own),
            all: format_bytes(self.mem_snap.all),
        })
    }

    /// Tooltip de una pestaña: su RAM con el desglose por proceso.
    fn tab_tooltip(&self, gi: usize, ti: usize) -> Option<String> {
        if !self.config.show_memory {
            return None;
        }
        let tab = self.ws.groups.get(gi)?.tabs.get(ti)?;
        let u = self.tab_usage(tab)?;
        Some(format!(
            "RAM {}: {}",
            crate::procmem::format_bytes(u.total),
            u.breakdown()
        ))
    }

    /// Segunda línea de la tarjeta de una pestaña: la rama git (como Warp)
    /// o, fuera de un repositorio, la carpeta.
    pub(super) fn tab_subtitle(&mut self, gi: usize, ti: usize) -> String {
        let Some(id) = self
            .ws
            .groups
            .get(gi)
            .and_then(|g| g.tabs.get(ti))
            .map(|t| t.focus)
        else {
            return String::new();
        };
        let Some(dir) = self.panes.get(&id).and_then(|p| p.session.current_dir()) else {
            return String::new();
        };
        if let Some(root) = crate::git::find_root(&dir) {
            let fresh = self
                .branch_cache
                .get(&root)
                .is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(3));
            if !fresh {
                let b = read_branch(&root);
                self.branch_cache.insert(root.clone(), (Instant::now(), b));
            }
            if let Some((_, Some(b))) = self.branch_cache.get(&root) {
                return format!("⎇ {b}");
            }
        }
        crate::context::display_path(&dir)
    }

    // -------------------------------------------------------------------
    // Búsqueda de pestañas (barra lateral)
    // -------------------------------------------------------------------

    /// Teclas mientras se escribe en la búsqueda de pestañas.
    pub(super) fn tab_search_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key, NamedKey};
        let Some(q) = self.tab_search.as_mut() else {
            return false;
        };
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.tab_search = None,
            Key::Named(NamedKey::Backspace) => {
                q.pop();
            }
            Key::Named(NamedKey::Enter) => {
                let q = q.clone();
                self.tab_search = None;
                if let Some((gi, ti)) = self.first_tab_match(&q) {
                    self.ws.select(gi, ti);
                    self.update_title();
                    self.sync_context(false);
                }
            }
            _ => {
                if let Some(t) = &event.text
                    && !self.modifiers.control_key()
                {
                    q.extend(t.chars().filter(|c| !c.is_control()));
                }
            }
        }
        self.request_redraw();
        true
    }

    fn first_tab_match(&self, q: &str) -> Option<(usize, usize)> {
        let q = q.trim();
        let mut best: Option<(i32, usize, usize)> = None;
        for (gi, g) in self.ws.groups.iter().enumerate() {
            let gs = crate::commands::fuzzy_score(q, &g.name);
            for ti in 0..g.tabs.len() {
                let score = crate::commands::fuzzy_score(q, &self.tab_title(gi, ti)).or(gs);
                if let Some(sc) = score
                    && best.is_none_or(|(b, ..)| sc > b)
                {
                    best = Some((sc, gi, ti));
                }
            }
        }
        best.map(|(_, g, t)| (g, t))
    }

    // -------------------------------------------------------------------
    // Ajustes y recarga en vivo
    // -------------------------------------------------------------------

    pub(super) fn open_settings(&mut self, selected: usize) {
        let c = &self.config;
        let check = |b: bool| if b { "[x]" } else { "[ ]" };
        let toggle = |label: &str, key: &str, v: bool| Item {
            label: format!("{} {label}", check(v)),
            hint: String::new(),
            command: Command::Setting(key.into(), (!v).to_string()),
        };
        let size = c.font_size.round() as i32;
        let next_notify = match c.notify_after {
            0 => 5,
            1..=5 => 10,
            6..=10 => 30,
            11..=30 => 60,
            _ => 0,
        };
        let notify = if c.notify_after == 0 {
            "nunca".to_string()
        } else {
            format!("{} s", c.notify_after)
        };
        let items = vec![
            Item {
                label: format!("Tema: {}…", self.theme.name),
                hint: String::new(),
                command: Command::ThemeMenu,
            },
            Item {
                label: format!("Tamaño de letra: {size} → {}", size + 1),
                hint: "más grande".into(),
                command: Command::Setting("font_size".into(), format!("{}.0", size + 1)),
            },
            Item {
                label: format!("Tamaño de letra: {size} → {}", (size - 1).max(6)),
                hint: "más pequeña".into(),
                command: Command::Setting("font_size".into(), format!("{}.0", (size - 1).max(6))),
            },
            Item {
                label: format!(
                    "Fuente: {}…",
                    c.font_family.as_deref().unwrap_or("automática")
                ),
                hint: String::new(),
                command: Command::FontPrompt,
            },
            toggle("Barra lateral de grupos", "sidebar", self.sidebar),
            toggle("Barra de estado", "status_bar", c.status_bar),
            toggle("RAM por pestaña", "show_memory", c.show_memory),
            toggle(
                "Confirmar antes de cerrar",
                "confirm_close",
                c.confirm_close,
            ),
            toggle("Copiar al seleccionar", "copy_on_select", c.copy_on_select),
            toggle(
                "Selector al escribir cd, code, git switch, npm run",
                "picker",
                c.picker,
            ),
            toggle(
                "Clic derecho pega (sin menú)",
                "right_click_paste",
                c.right_click_paste,
            ),
            toggle(
                "Avisar al pegar varias líneas",
                "warn_multiline_paste",
                c.warn_multiline_paste,
            ),
            toggle(
                "Restaurar la sesión al abrir",
                "restore_session",
                c.restore_session,
            ),
            Item {
                label: format!("Avisar de comandos largos: {notify}"),
                hint: "cambiar".into(),
                command: Command::Setting("notify_after".into(), next_notify.to_string()),
            },
            Item {
                label: "Abrir config.toml".into(),
                hint: "atajos, shell, extras".into(),
                command: Command::OpenPath(config::config_path()),
            },
        ];
        let mut ov = Overlay::list(items, "Ajustes · Enter cambia, Esc cierra");
        ov.select_index(selected);
        self.overlay = Some(ov);
    }

    pub(super) fn run_setting(&mut self, key: String, value: String) {
        let selected = match &self.overlay {
            Some(Overlay::Palette { selected, .. }) => *selected,
            _ => 0,
        };
        if key == "sidebar" {
            self.sidebar = value == "true";
            self.dirty = true;
        }
        self.config_written = Some(Instant::now());
        match config::save_key(&key, &value) {
            Ok(()) => {
                self.reload_config();
                self.notice = Some("Ajuste guardado en config.toml".into());
            }
            Err(e) => self.notice = Some(format!("No se pudo guardar: {e}")),
        }
        self.open_settings(selected);
    }

    pub(super) fn theme_menu(&mut self) {
        let items = Theme::available(&config::themes_dir())
            .into_iter()
            .map(|name| Item {
                hint: if name == self.theme.name {
                    "actual".into()
                } else {
                    String::new()
                },
                label: name.clone(),
                command: Command::Theme(name),
            })
            .collect();
        self.overlay = Some(Overlay::list(items, "Elige un tema"));
    }

    pub(super) fn font_prompt(&mut self) {
        self.overlay = Some(Overlay::prompt(
            "Fuente (p. ej. CaskaydiaCove Nerd Font Mono; vacío = automática)",
            self.config.font_family.clone().unwrap_or_default(),
            PromptPurpose::FontFamily,
        ));
    }

    pub(super) fn save_font(&mut self, name: String) {
        self.config_written = Some(Instant::now());
        let value = format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""));
        match config::save_key("font_family", &value) {
            Ok(()) => self.reload_config(),
            Err(e) => self.notice = Some(format!("No se pudo guardar: {e}")),
        }
    }

    /// Vigila config.toml y los temas para aplicar los cambios al guardar.
    pub(super) fn watch_config(&mut self) {
        let proxy = self.proxy.clone();
        let mut w = match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(ev) = res else { return };
            if !(ev.kind.is_modify() || ev.kind.is_create()) {
                return;
            }
            let relevant = ev.paths.iter().any(|p| {
                p.file_name().is_some_and(|n| n == "config.toml")
                    || p.parent()
                        .and_then(|d| d.file_name())
                        .is_some_and(|d| d == "themes")
            });
            if relevant {
                let _ = proxy.send_event(UserEvent::ConfigChanged);
            }
        }) {
            Ok(w) => w,
            Err(_) => return,
        };
        let dir = config::config_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = w.watch(&dir, notify::RecursiveMode::NonRecursive);
        let themes = config::themes_dir();
        if themes.is_dir() {
            let _ = w.watch(&themes, notify::RecursiveMode::NonRecursive);
        }
        self.config_watch = Some(w);
    }

    pub(super) fn on_config_changed(&mut self) {
        // Lo que acabamos de guardar nosotros ya está aplicado.
        if self
            .config_written
            .is_some_and(|t| t.elapsed() < Duration::from_millis(1500))
        {
            return;
        }
        self.config_written = Some(Instant::now());
        self.reload_config();
        self.request_redraw();
    }

    // -------------------------------------------------------------------
    // Reabrir pestañas cerradas
    // -------------------------------------------------------------------

    pub(super) fn remember_tab(&mut self, gi: usize, ti: usize) {
        let Some(g) = self.ws.groups.get(gi) else {
            return;
        };
        let Some(tab) = g.tabs.get(ti) else { return };
        let panes = tab
            .layout
            .panes()
            .iter()
            .filter_map(|id| self.panes.get(id))
            .map(|p| PaneSpec {
                cwd: p.session.current_dir().or_else(|| p.spec.cwd.clone()),
                ..p.spec.clone()
            })
            .collect::<Vec<_>>();
        if panes.is_empty() {
            return;
        }
        self.closed_tabs.push(ClosedTab {
            group: g.name.clone(),
            name: tab.name.clone(),
            panes,
        });
        if self.closed_tabs.len() > MAX_CLOSED {
            self.closed_tabs.remove(0);
        }
    }

    pub(super) fn reopen_tab(&mut self) {
        let Some(c) = self.closed_tabs.pop() else {
            self.notice = Some("No hay pestañas cerradas que reabrir".into());
            return;
        };
        let mut specs = c.panes.into_iter();
        let Some(first) = specs.next().and_then(|s| self.spawn_pane(s)) else {
            return;
        };
        match self.ws.groups.iter().position(|g| g.name == c.group) {
            Some(gi) => {
                let ti = self.ws.groups[gi].active_tab;
                self.ws.select(gi, ti);
                self.ws.add_tab(first);
            }
            None => {
                self.ws.add_group(c.group, first);
            }
        }
        if let Some(t) = self.ws.tab_mut() {
            t.name = c.name;
        }
        for spec in specs {
            if let Some(id) = self.spawn_pane(spec) {
                self.ws.split(id, Axis::Row);
            }
        }
        self.dirty = true;
        self.update_title();
    }

    // -------------------------------------------------------------------
    // Zoom por panel
    // -------------------------------------------------------------------

    pub(super) fn pane_zoom(&mut self, action: Action) {
        let Some(p) = self.ws.focused().and_then(|id| self.panes.get_mut(&id)) else {
            return;
        };
        p.view.zoom = match action {
            Action::PaneZoomIn => (p.view.zoom + 1).min(15),
            Action::PaneZoomOut => (p.view.zoom - 1).max(-6),
            _ => 0,
        };
        self.notice = Some(format!("Zoom del panel: {} %", 100 + p.view.zoom * 10));
    }

    /// ¿El panel está en pantalla completa (vim, htop...)?
    pub(super) fn pane_is_alt(&self, id: PaneId) -> bool {
        self.panes
            .get(&id)
            .is_some_and(|p| p.session.term.lock().mode().contains(TermMode::ALT_SCREEN))
    }
}

/// Rama actual leyendo `.git/HEAD` (sin lanzar git).
pub(super) fn read_branch(root: &Path) -> Option<String> {
    let git = root.join(".git");
    let head_file = if git.is_file() {
        // Worktree: «gitdir: <ruta>».
        let text = std::fs::read_to_string(&git).ok()?;
        PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim()).join("HEAD")
    } else {
        git.join("HEAD")
    };
    let head = std::fs::read_to_string(head_file).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: refs/heads/") {
        Some(b) => Some(b.to_string()),
        None => Some(head.chars().take(7).collect()),
    }
}

fn is_url(s: &str) -> bool {
    [
        "http://", "https://", "file://", "ftp://", "mailto:", "www.",
    ]
    .iter()
    .any(|p| s.starts_with(p))
}

/// Palabra «enlazable» alrededor de la columna `col`.
fn token_at(line: &str, col: usize) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    if col >= chars.len() {
        return None;
    }
    let stop = |c: char| c.is_whitespace() || "\"'`<>|()[]{}".contains(c);
    if stop(chars[col]) {
        return None;
    }
    let mut a = col;
    while a > 0 && !stop(chars[a - 1]) {
        a -= 1;
    }
    let mut b = col;
    while b + 1 < chars.len() && !stop(chars[b + 1]) {
        b += 1;
    }
    let t: String = chars[a..=b].iter().collect();
    let t = t.trim_end_matches(['.', ',', ';', ':', '!', '?']);
    (!t.is_empty()).then(|| t.to_string())
}

/// `ruta[:línea[:columna]]` → ruta absoluta existente y posición.
fn parse_location(s: &str, cwd: Option<&Path>) -> Option<(PathBuf, u32, u32)> {
    let mut rest = s;
    let mut nums = Vec::new();
    while nums.len() < 2 {
        match rest.rsplit_once(':') {
            Some((head, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
                nums.push(n.parse::<u32>().ok()?);
                rest = head;
            }
            _ => break,
        }
    }
    nums.reverse();
    let (line, col) = (
        nums.first().copied().unwrap_or(1),
        nums.get(1).copied().unwrap_or(1),
    );
    let rest = rest.strip_prefix("file://").unwrap_or(rest);
    let path = if let Some(home) = rest.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?)
            .join(home)
    } else {
        let p = PathBuf::from(rest);
        if p.is_absolute() { p } else { cwd?.join(p) }
    };
    path.exists().then_some((path, line, col))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_links_and_locations() {
        let l = "error en src/main.rs:42:7, ver https://x.dev/a.";
        assert_eq!(token_at(l, 12).as_deref(), Some("src/main.rs:42:7"));
        assert_eq!(token_at(l, 35).as_deref(), Some("https://x.dev/a"));
        assert_eq!(token_at(l, 5), None);
        let dir = std::env::current_dir().unwrap();
        let (p, line, col) = parse_location("Cargo.toml:3:2", Some(&dir)).unwrap();
        assert!(p.ends_with("Cargo.toml"));
        assert_eq!((line, col), (3, 2));
        assert!(parse_location("no-existe.rs:1", Some(&dir)).is_none());
    }
}
