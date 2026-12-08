//! Fase 3 en la aplicación: bloques (seleccionar, plegar, copiar, repetir),
//! búsqueda con filtro, pegar, historial por proyecto y lanzadores.

use std::collections::HashSet;
use std::path::PathBuf;

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::TermMode;
use winit::event::KeyEvent;
use winit::keyboard::{Key, NamedKey};

use super::App;
use crate::blocks::{self, Mark, VRow, ViewFilter};
use crate::commands::{BlockOp, Command, Item, Overlay};
use crate::config::Action;
use crate::history;
use crate::launch;
use crate::layout::{Axis, PaneId, Rect};
use crate::workspace::PaneSpec;

/// Estado de la vista de un panel.
#[derive(Default)]
pub struct PaneState {
    pub folded: HashSet<u32>,
    pub selected: Option<u32>,
    /// Desplazamiento de la vista virtual (con plegados o filtro).
    pub scroll: usize,
    /// Filas dibujadas en el último fotograma (para el ratón).
    pub rows: Vec<VRow>,
    /// Tamaño de celda y esquina del texto en el último fotograma.
    pub cell: (u32, u32),
    pub origin: (i32, i32),
    /// Zoom propio del panel, en pasos del 10 %.
    pub zoom: i32,
    /// Comandos terminados ya vistos (para avisar de los nuevos).
    pub seen_commands: u64,
    /// Bloque de cada fila dibujada y fila de la cabecera de cada bloque.
    pub row_blocks: Vec<Option<u32>>,
}

/// Búsqueda activa en un panel.
pub struct Search {
    pub pane: PaneId,
    pub query: String,
    /// Filtro de un solo bloque (desplegable junto al bloque, como Warp).
    pub block: Option<u32>,
    /// Líneas que coinciden (se recalcula al escribir).
    pub matches: usize,
}

impl Search {
    pub fn needle(&self) -> Option<String> {
        (!self.query.is_empty()).then(|| self.query.to_lowercase())
    }
}

/// Acciones que solo tienen sentido con el prompt a la vista: en vim, less
/// o htop la tecla se envía al programa.
pub fn is_block_action(a: Action) -> bool {
    matches!(
        a,
        Action::Find
            | Action::CopyOutput
            | Action::PrevBlock
            | Action::NextBlock
            | Action::ToggleFold
            | Action::RerunBlock
    )
}

impl App {
    fn focused_alt(&self) -> bool {
        self.ws
            .focused()
            .and_then(|id| self.panes.get(&id))
            .is_some_and(|p| p.session.term.lock().mode().contains(TermMode::ALT_SCREEN))
    }

    /// ¿Se debe dejar pasar la tecla al programa en vez de ejecutar la acción?
    pub(super) fn pass_through(&self, a: Action) -> bool {
        is_block_action(a) && self.focused_alt()
    }

    pub(super) fn perform_block(&mut self, action: Action) {
        let Some(id) = self.ws.focused() else { return };
        match action {
            Action::Find => self.open_search(id),
            Action::Paste => self.paste(id),
            Action::CopyOutput => self.copy_block(id, true),
            Action::CopyCommand => self.copy_block(id, false),
            Action::PrevBlock => self.step_block(id, 1),
            Action::NextBlock => self.step_block(id, -1),
            Action::ToggleFold => {
                if let Some(b) = self.target_block(id) {
                    self.toggle_fold(id, b);
                }
            }
            Action::FoldAll => {
                if let Some(p) = self.panes.get_mut(&id) {
                    let ids = blocks::block_ids(&*p.session.term.lock());
                    p.view.folded.extend(ids);
                    p.view.scroll = 0;
                }
            }
            Action::UnfoldAll => {
                if let Some(p) = self.panes.get_mut(&id) {
                    p.view.folded.clear();
                    p.view.scroll = 0;
                }
            }
            Action::RerunBlock => self.rerun(id),
            Action::History => self.open_history(),
            Action::Launch => self.open_launch(),
            _ => {}
        }
    }

    /// Bloque seleccionado o, si no hay, el último.
    fn target_block(&self, id: PaneId) -> Option<u32> {
        let p = self.panes.get(&id)?;
        if p.view.selected.is_some() {
            return p.view.selected;
        }
        let term = p.session.term.lock();
        blocks::block_ids(&*term).first().copied()
    }

    pub(super) fn toggle_fold(&mut self, pane: PaneId, block: u32) {
        if let Some(p) = self.panes.get_mut(&pane)
            && !p.view.folded.remove(&block)
        {
            p.view.folded.insert(block);
        }
        self.reveal(pane, block);
    }

    /// Mueve la selección `delta` bloques hacia arriba (+) o abajo (-).
    fn step_block(&mut self, pane: PaneId, delta: i32) {
        let Some(p) = self.panes.get_mut(&pane) else {
            return;
        };
        let ids = blocks::block_ids(&*p.session.term.lock());
        if ids.is_empty() {
            self.notice = Some("Aún no hay bloques: ejecuta un comando".into());
            return;
        }
        let pos = p
            .view
            .selected
            .and_then(|s| ids.iter().position(|i| *i == s));
        let next = match pos {
            None if delta > 0 => Some(0),
            None => None,
            Some(i) => {
                let j = i as i32 + delta;
                (0..ids.len() as i32).contains(&j).then_some(j as usize)
            }
        };
        p.view.selected = next.map(|i| ids[i]);
        match p.view.selected {
            Some(b) => self.reveal(pane, b),
            None => {
                p.view.scroll = 0;
                p.session.term.lock().scroll_display(Scroll::Bottom);
            }
        }
    }

    /// Desplaza la vista para que se vea la línea del comando del bloque.
    pub(super) fn reveal(&mut self, pane: PaneId, block: u32) {
        let fblock = self.search_block(pane);
        let Some(p) = self.panes.get_mut(&pane) else {
            return;
        };
        let mut term = p.session.term.lock();
        let Some(line) = blocks::find_block(&*term, block).0 else {
            return;
        };
        let lines = term.screen_lines();
        let needle = self
            .search
            .as_ref()
            .filter(|s| s.pane == pane)
            .and_then(Search::needle);
        let filter = ViewFilter {
            folded: &p.view.folded,
            only: needle.as_deref(),
            block: fblock,
        };
        if filter.is_plain() {
            let off = term.grid().display_offset() as i32;
            let row = line + off;
            if row < 0 || row >= lines as i32 {
                let want = (1 - line).clamp(0, term.grid().history_size() as i32);
                term.scroll_display(Scroll::Delta(want - off));
            }
        } else {
            let all = blocks::rows_from_bottom(&*term, &filter, usize::MAX);
            if let Some(i) = all.iter().position(|r| *r == VRow::Line(line)) {
                let shown = p.view.scroll..p.view.scroll + lines;
                if !shown.contains(&i) {
                    p.view.scroll = (i + 2).saturating_sub(lines);
                }
            }
        }
    }

    fn copy_block(&mut self, pane: PaneId, output: bool) {
        let Some(b) = self.target_block(pane) else {
            self.notice = Some("No hay ningún bloque que copiar".into());
            return;
        };
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let text = if output {
            blocks::block_output(&*p.session.term.lock(), b)
        } else {
            p.session
                .blocks
                .lock()
                .ok()
                .and_then(|l| l.get(b).map(|x| x.command.clone()))
        };
        let Some(text) = text else { return };
        let lines = text.lines().count().max(1);
        match self.clipboard().map(|c| c.set_text(text)) {
            Some(Ok(())) => {
                self.notice = Some(if output {
                    match lines {
                        1 => "Salida copiada (1 línea)".to_string(),
                        n => format!("Salida copiada ({n} líneas)"),
                    }
                } else {
                    "Comando copiado".into()
                })
            }
            Some(Err(e)) => self.notice = Some(format!("No se pudo copiar: {e}")),
            None => {}
        }
    }

    pub(super) fn clipboard(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            match arboard::Clipboard::new() {
                Ok(c) => self.clipboard = Some(c),
                Err(e) => {
                    self.notice = Some(format!("Portapapeles no disponible: {e}"));
                    return None;
                }
            }
        }
        self.clipboard.as_mut()
    }

    pub(super) fn paste(&mut self, pane: PaneId) {
        let Some(text) = self.clipboard().and_then(|c| c.get_text().ok()) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let lines = text.trim_end().lines().count();
        if lines > 1 && self.config.warn_multiline_paste {
            self.overlay = Some(crate::commands::Overlay::confirm(
                format!("¿Pegar {lines} líneas? Algunas podrían ejecutarse al pegarlas."),
                crate::commands::Command::PasteText(pane, text),
            ));
            return;
        }
        self.paste_text(pane, text);
    }

    pub(super) fn paste_text(&mut self, pane: PaneId, text: String) {
        let Some(p) = self.panes.get_mut(&pane) else {
            return;
        };
        let bracketed = p
            .session
            .term
            .lock()
            .mode()
            .contains(TermMode::BRACKETED_PASTE);
        p.view.scroll = 0;
        p.view.selected = None;
        p.session.term.lock().scroll_display(Scroll::Bottom);
        p.session.write(paste_bytes(&text, bracketed));
    }

    fn rerun(&mut self, pane: PaneId) {
        let Some(b) = self.target_block(pane) else {
            return;
        };
        let Some(p) = self.panes.get_mut(&pane) else {
            return;
        };
        let cmd = p
            .session
            .blocks
            .lock()
            .ok()
            .and_then(|l| l.get(b).map(|x| x.command.clone()));
        if let Some(cmd) = cmd {
            p.view.selected = None;
            p.view.scroll = 0;
            p.session.term.lock().scroll_display(Scroll::Bottom);
            p.session.write(format!("{cmd}\r").into_bytes());
        }
    }

    /// Acciones del menú «⋮» de un bloque.
    pub(super) fn block_op(&mut self, pane: PaneId, block: u32, op: BlockOp) {
        let Some(p) = self.panes.get_mut(&pane) else {
            return;
        };
        let info = p
            .session
            .blocks
            .lock()
            .ok()
            .and_then(|l| l.get(block).map(|b| (b.command.clone(), b.cwd.clone())));
        let (command, cwd) = info.unwrap_or_default();
        let output = || blocks::block_output(&*p.session.term.lock(), block).unwrap_or_default();
        let text = match op {
            BlockOp::Copy => Some(format!("{command}\n{}", output())),
            BlockOp::CopyOutput => Some(output()),
            BlockOp::CopyFiltered => {
                let needle = self
                    .search
                    .as_ref()
                    .and_then(Search::needle)
                    .unwrap_or_default();
                Some(
                    output()
                        .lines()
                        .filter(|l| l.to_lowercase().contains(&needle))
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            }
            BlockOp::CopyCommand => Some(command),
            BlockOp::CopyCwd => cwd.map(|c| c.display().to_string()),
            BlockOp::CopyBranch => cwd.as_deref().and_then(|c| {
                c.ancestors()
                    .find(|a| a.join(".git").exists())
                    .and_then(super::ux::read_branch)
            }),
            _ => None,
        };
        match op {
            BlockOp::Filter => self.open_block_filter(pane, block),
            BlockOp::Fold => self.toggle_fold(pane, block),
            BlockOp::Rerun => {
                p.view.selected = Some(block);
                self.rerun(pane);
            }
            BlockOp::Top => {
                p.view.selected = Some(block);
                self.reveal(pane, block);
            }
            BlockOp::Bottom => self.reveal_end(pane, block),
            _ => match text {
                Some(t) if !t.is_empty() => {
                    let lines = t.lines().count().max(1);
                    self.notice = Some(match self.clipboard().map(|c| c.set_text(t)) {
                        Some(Ok(())) if lines == 1 => "Copiado".into(),
                        Some(Ok(())) => format!("Copiado ({lines} líneas)"),
                        Some(Err(e)) => format!("No se pudo copiar: {e}"),
                        None => "Portapapeles no disponible".into(),
                    });
                }
                _ => self.notice = Some("No hay nada que copiar".into()),
            },
        }
    }

    /// Desplaza la vista para que se vea la última línea del bloque.
    fn reveal_end(&mut self, pane: PaneId, block: u32) {
        let filter_on = self.search.as_ref().is_some_and(|s| s.pane == pane);
        let Some(p) = self.panes.get_mut(&pane) else {
            return;
        };
        let mut term = p.session.term.lock();
        let (_, end) = blocks::find_block(&*term, block);
        let line = end.unwrap_or(term.grid().cursor.point.line.0);
        if filter_on || !p.view.folded.is_empty() {
            // Con vista filtrada, ir al pie es lo más fiable.
            drop(term);
            return self.reveal(pane, block);
        }
        p.view.scroll = 0;
        let lines = term.screen_lines() as i32;
        let off = term.grid().display_offset() as i32;
        let row = line + off;
        if row < 0 || row >= lines {
            let want = (lines - 2 - line).clamp(0, term.grid().history_size() as i32);
            term.scroll_display(Scroll::Delta(want - off));
        }
    }

    /// Lo escrito en el teclado vuelve al final y quita la selección.
    pub(super) fn on_typed(&mut self, pane: PaneId) {
        if let Some(p) = self.panes.get_mut(&pane) {
            p.view.scroll = 0;
            p.view.selected = None;
            p.session.term.lock().selection = None;
        }
    }

    /// Esc con un bloque o texto seleccionado solo quita la selección.
    pub(super) fn escape_selection(&mut self, event: &KeyEvent) -> bool {
        if !matches!(event.logical_key, Key::Named(NamedKey::Escape)) {
            return false;
        }
        let Some(p) = self.ws.focused().and_then(|id| self.panes.get_mut(&id)) else {
            return false;
        };
        if p.view.selected.take().is_some() {
            self.request_redraw();
            return true;
        }
        // Esc también quita la selección de texto.
        if p.session.term.lock().selection.take().is_some() {
            self.request_redraw();
            return true;
        }
        false
    }

    // -------------------------------------------------------------------
    // Búsqueda
    // -------------------------------------------------------------------

    fn open_search(&mut self, pane: PaneId) {
        if self.search.as_ref().is_some_and(|s| s.pane == pane) {
            return self.close_search();
        }
        self.search = Some(Search {
            pane,
            query: String::new(),
            block: None,
            matches: 0,
        });
    }

    /// Abre (o cierra) el filtro de un bloque.
    pub(super) fn open_block_filter(&mut self, pane: PaneId, block: u32) {
        if self
            .search
            .as_ref()
            .is_some_and(|s| s.pane == pane && s.block == Some(block))
        {
            return self.close_search();
        }
        self.close_search();
        self.ws.focus_pane(pane);
        self.search = Some(Search {
            pane,
            query: String::new(),
            block: Some(block),
            matches: 0,
        });
    }

    fn search_block(&self, pane: PaneId) -> Option<u32> {
        self.search
            .as_ref()
            .filter(|s| s.pane == pane)
            .and_then(|s| s.block)
    }

    pub(super) fn close_search(&mut self) {
        if let Some(s) = self.search.take()
            && let Some(p) = self.panes.get_mut(&s.pane)
        {
            p.view.scroll = 0;
        }
    }

    /// Teclas mientras la búsqueda está abierta. Devuelve si las consumió.
    pub(super) fn search_key(&mut self, event: &KeyEvent) -> bool {
        let Some(s) = self.search.as_mut() else {
            return false;
        };
        if self.ws.focused() != Some(s.pane) {
            return false;
        }
        let pane = s.pane;
        match &event.logical_key {
            Key::Named(NamedKey::Escape | NamedKey::Enter) => {
                self.close_search();
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::Backspace) => {
                s.query.pop();
            }
            Key::Named(NamedKey::ArrowUp) => return self.scroll_view(pane, 1),
            Key::Named(NamedKey::ArrowDown) => return self.scroll_view(pane, -1),
            Key::Named(NamedKey::PageUp) => return self.scroll_view(pane, 10),
            Key::Named(NamedKey::PageDown) => return self.scroll_view(pane, -10),
            _ => match &event.text {
                Some(t) if !self.modifiers.control_key() && !self.modifiers.alt_key() => {
                    s.query.extend(t.chars().filter(|c| !c.is_control()));
                }
                // Otras combinaciones siguen su camino (atajos, Ctrl+C...).
                _ => return false,
            },
        }
        self.recount();
        if let Some(p) = self.panes.get_mut(&pane) {
            p.view.scroll = 0;
        }
        self.request_redraw();
        true
    }

    fn recount(&mut self) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        let Some(p) = self.panes.get(&s.pane) else {
            return;
        };
        s.matches = match s.needle() {
            Some(q) => {
                let term = p.session.term.lock();
                let none = HashSet::new();
                match s.block {
                    // Filtro de un bloque: líneas de su salida que coinciden.
                    Some(b) => blocks::block_output(&*term, b).map_or(0, |out| {
                        out.lines()
                            .filter(|l| l.to_lowercase().contains(&q))
                            .count()
                    }),
                    None => {
                        let f = ViewFilter {
                            folded: &none,
                            only: Some(&q),
                            block: None,
                        };
                        blocks::rows_from_bottom(&*term, &f, usize::MAX).len()
                    }
                }
            }
            None => 0,
        };
    }

    /// Rueda o flechas sobre una vista virtual. `false` si la vista es la normal.
    pub(super) fn scroll_view(&mut self, pane: PaneId, lines: i32) -> bool {
        let needle = self
            .search
            .as_ref()
            .filter(|s| s.pane == pane)
            .and_then(Search::needle);
        let fblock = self.search_block(pane);
        let Some(p) = self.panes.get_mut(&pane) else {
            return false;
        };
        let term = p.session.term.lock();
        let filter = ViewFilter {
            folded: &p.view.folded,
            only: needle.as_deref(),
            block: fblock,
        };
        if filter.is_plain() || term.mode().contains(TermMode::ALT_SCREEN) {
            return false;
        }
        let rows = term.screen_lines();
        let want = (p.view.scroll as i64 + lines as i64).max(0) as usize;
        let have = blocks::rows_from_bottom(&*term, &filter, want + rows).len();
        drop(term);
        p.view.scroll = want.min(have.saturating_sub(rows));
        self.request_redraw();
        true
    }

    // -------------------------------------------------------------------
    // Ratón sobre un panel
    // -------------------------------------------------------------------

    /// Clic en un panel: seleccionar el bloque, plegar con doble clic o sobre
    /// la insignia, desplegar un resumen.
    pub(super) fn click_pane(&mut self, pane: PaneId, rect: Rect, double: bool) {
        let (mx, my) = self.mouse;
        let Some(p) = self.panes.get_mut(&pane) else {
            return;
        };
        let (cw, ch) = (p.view.cell.0.max(1) as f64, p.view.cell.1.max(1) as f64);
        let pad = (p.view.origin.1 - rect.y) as f64;
        let row = ((my - rect.y as f64 - pad) / ch).floor();
        if row < 0.0 {
            return;
        }
        let Some(&vrow) = p.view.rows.get(row as usize) else {
            return;
        };
        let header = match vrow {
            VRow::Folded { id, .. } => {
                p.view.folded.remove(&id);
                p.view.selected = Some(id);
                return;
            }
            VRow::Line(l) => {
                let term = p.session.term.lock();
                if term.mode().contains(TermMode::ALT_SCREEN) {
                    return;
                }
                blocks::marks_of(&term.grid()[Line(l)][Column(0)]).find_map(|m| match m {
                    Mark::Command(id) => Some(id),
                    _ => None,
                })
            }
        };
        match header {
            Some(b) => {
                let on_badge = mx > rect.right() as f64 - pad - 18.0 * cw;
                if double || on_badge {
                    self.toggle_fold(pane, b);
                } else if let Some(p) = self.panes.get_mut(&pane) {
                    p.view.selected = if p.view.selected == Some(b) {
                        None
                    } else {
                        Some(b)
                    };
                }
            }
            None => p.view.selected = None,
        }
    }

    // -------------------------------------------------------------------
    // Historial y lanzadores
    // -------------------------------------------------------------------

    /// Pasa los bloques terminados al historial del proyecto.
    pub(super) fn archive_blocks(&mut self, pane: PaneId) {
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let done = match p.session.blocks.lock() {
            Ok(mut l) => l.take_finished(),
            Err(_) => return,
        };
        let entries: Vec<_> = done
            .iter()
            .map(|b| {
                history::entry(
                    &b.command,
                    b.cwd.as_deref(),
                    b.exit.unwrap_or(0),
                    b.started_at,
                )
            })
            .collect();
        if let Err(e) = history::append(&history::path(), &entries) {
            self.notice = Some(format!("No se pudo guardar el historial: {e}"));
        }
    }

    fn open_history(&mut self) {
        let Some(dir) = self.focused_dir() else {
            return;
        };
        let project = history::project_of(&dir);
        let entries = history::load(&history::path(), &project, 500);
        if entries.is_empty() {
            self.notice = Some("Aún no hay comandos en el historial de este proyecto".into());
            return;
        }
        let items = entries
            .into_iter()
            .map(|e| Item {
                hint: if e.exit == 0 {
                    history::ago(e.when)
                } else {
                    format!("{} · código {}", history::ago(e.when), e.exit)
                },
                label: e.command.clone(),
                command: Command::History(e.command),
            })
            .collect();
        let name = crate::context::display_path(std::path::Path::new(&project));
        self.overlay = Some(Overlay::list(
            items,
            format!("Historial de {name} · Enter escribe, Mayús+Enter ejecuta"),
        ));
    }

    pub(super) fn use_history(&mut self, text: String) {
        let run = self.modifiers.shift_key();
        let Some(id) = self.ws.focused() else { return };
        self.on_typed(id);
        if let Some(p) = self.panes.get(&id) {
            p.session.term.lock().scroll_display(Scroll::Bottom);
            let mut bytes = text.replace('\n', "\r");
            if run {
                bytes.push('\r');
            }
            p.session.write(bytes.into_bytes());
        }
    }

    fn open_launch(&mut self) {
        let Some(dir) = self.focused_dir().or_else(|| {
            (self.dev.explorer.root != PathBuf::new()).then(|| self.dev.explorer.root.clone())
        }) else {
            return;
        };
        self.open_launch_in(dir);
    }

    pub(super) fn open_launch_in(&mut self, dir: PathBuf) {
        let Some(file) = launch::find(&dir) else {
            self.notice = Some(format!(
                "No hay {} en este proyecto (mira el README para crear uno)",
                launch::FILE
            ));
            return;
        };
        match launch::load(&file) {
            Ok((root, list)) if !list.is_empty() => {
                let mut items: Vec<Item> = list
                    .iter()
                    .enumerate()
                    .map(|(i, l)| Item {
                        label: l.name.clone(),
                        hint: l.command.clone(),
                        command: Command::Launch(i),
                    })
                    .collect();
                if list.len() > 1 {
                    items.insert(
                        0,
                        Item {
                            label: "Todo el entorno".into(),
                            hint: format!("{} sesiones", list.len()),
                            command: Command::Launch(ALL),
                        },
                    );
                }
                self.launches = Some((root, list));
                self.overlay = Some(Overlay::list(items, "Lanzar… (warprust.toml)"));
            }
            Ok(_) => self.notice = Some(format!("{} no tiene ningún [[launch]]", launch::FILE)),
            Err(e) => self.notice = Some(format!("Error en {}: {e}", launch::FILE)),
        }
    }

    /// Lanza la entrada `i`, o todas con `ALL` (cada una en su pestaña,
    /// salvo las de `split = true`, que dividen la anterior).
    pub(super) fn run_launch(&mut self, i: usize) {
        let Some((root, list)) = self.launches.take() else {
            return;
        };
        let chosen: Vec<_> = if i == ALL {
            list.iter().collect()
        } else {
            list.get(i).into_iter().collect()
        };
        for (n, l) in chosen.into_iter().enumerate() {
            let spec = PaneSpec {
                cwd: Some(l.dir(&root)),
                program: Vec::new(),
                run: Some(l.command.clone()),
            };
            let Some(id) = self.spawn_pane(spec) else {
                return;
            };
            // La primera de «todo» siempre abre pestaña nueva.
            if l.split && !(i == ALL && n == 0) {
                self.ws.split(id, Axis::Column);
            } else {
                self.ws.add_tab(id);
                if let Some(t) = self.ws.tab_mut() {
                    t.name = Some(l.name.clone());
                }
            }
        }
        self.dirty = true;
    }
}

/// «Lanzar todo» en la lista de lanzadores.
pub const ALL: usize = usize::MAX;

/// Bytes de un pegado. Con «bracketed paste» el shell sabe que es texto
/// pegado y no lo ejecuta línea a línea; se quitan los ESC para que el texto
/// no pueda cerrar el corchete por su cuenta.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let clean: String = text.chars().filter(|c| *c != '\x1b').collect();
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_is_bracketed_and_sanitised() {
        assert_eq!(
            paste_bytes("ls\x1b[201~\nrm", true),
            b"\x1b[200~ls[201~\nrm\x1b[201~".to_vec()
        );
        assert_eq!(paste_bytes("a\r\nb\nc", false), b"a\rb\rc".to_vec());
    }
}
