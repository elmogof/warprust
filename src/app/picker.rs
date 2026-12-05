//! El selector en línea dentro de la app: se actualiza al escribir (tras el
//! eco del shell) y captura flechas, Tab, Enter y Esc mientras se ve.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use winit::event::KeyEvent;
use winit::keyboard::{Key, NamedKey};

use super::App;
use crate::layout::PaneId;
use crate::picker::{self, Kind};

/// Tras una tecla, cuánto tiempo se mira el eco del shell para actualizar.
const POLL: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct PickerState {
    pub open: Option<picker::Picker>,
    pub pane: PaneId,
    pub poll: Option<Instant>,
    /// Ramas del repositorio (se piden una vez por selector).
    branches: Option<(PathBuf, Vec<String>)>,
    recent: Option<(PathBuf, Vec<PathBuf>)>,
}

impl App {
    /// Una tecla se envió al shell: mirar si toca abrir o actualizar.
    pub(super) fn picker_typed(&mut self, id: PaneId) {
        if self.config.picker {
            self.pk.poll = Some(Instant::now());
            self.pk.pane = id;
        }
    }

    /// Salida nueva en un panel: si es el eco de lo que se escribe, actualizar.
    pub(super) fn picker_wakeup(&mut self, id: PaneId) {
        if self.pk.pane == id && self.pk.poll.is_some_and(|t| t.elapsed() < POLL) {
            self.picker_refresh(id);
        }
    }

    pub(super) fn picker_close(&mut self) {
        if self.pk.open.take().is_some() {
            self.request_redraw();
        }
        self.pk.poll = None;
        self.pk.branches = None;
        self.pk.recent = None;
    }

    fn picker_refresh(&mut self, id: PaneId) {
        let Some((line, cwd)) = self.input_line(id) else {
            return self.picker_close();
        };
        let Some((kind, typed)) = picker::detect(&line) else {
            return self.picker_close();
        };
        let cwd = cwd.unwrap_or_else(|| PathBuf::from("."));
        // Nada cambió (p. ej. salida de otro proceso): no rehacer la lista.
        if let Some(p) = &self.pk.open
            && p.kind == kind
            && p.typed == typed
        {
            return;
        }
        if kind == Kind::Dirs
            && typed.is_empty()
            && self.pk.recent.as_ref().is_none_or(|(d, _)| *d != cwd)
        {
            let project = crate::history::project_of(&cwd);
            let mut dirs: Vec<PathBuf> = Vec::new();
            for e in crate::history::load(&crate::history::path(), &project, 300) {
                let d = PathBuf::from(&e.cwd);
                if !e.cwd.is_empty() && !dirs.contains(&d) && d.is_dir() {
                    dirs.push(d);
                }
            }
            self.pk.recent = Some((cwd.clone(), dirs));
        }
        let recent = self
            .pk
            .recent
            .as_ref()
            .map(|(_, r)| r.clone())
            .unwrap_or_default();
        let cached = self
            .pk
            .branches
            .as_ref()
            .filter(|(d, _)| *d == cwd)
            .map(|(_, b)| b.clone());
        let mut fetched = None;
        let p = picker::build(kind, &typed, &cwd, &recent, || {
            let list = cached.unwrap_or_else(|| {
                let dir = cwd.to_string_lossy().into_owned();
                crate::extras::output(
                    "git",
                    &["-C", &dir, "branch", "--all", "--format=%(refname:short)"],
                    None,
                )
                .map(|out| {
                    let mut v: Vec<String> = out
                        .lines()
                        .map(|l| l.trim().trim_start_matches("origin/").to_string())
                        .filter(|l| !l.is_empty() && l != "HEAD" && l != "origin")
                        .collect();
                    v.dedup();
                    v
                })
                .unwrap_or_default()
            });
            fetched = Some(list.clone());
            list
        });
        if let Some(b) = fetched {
            self.pk.branches = Some((cwd, b));
        }
        self.pk.open = Some(p);
        self.request_redraw();
    }

    /// Teclas mientras se ve el selector. `true` si la consumió.
    pub(super) fn picker_key(&mut self, event: &KeyEvent) -> bool {
        if self.pk.open.is_none() || self.ws.focused() != Some(self.pk.pane) {
            return false;
        }
        let mods = self.modifiers;
        let Some(p) = self.pk.open.as_mut() else {
            return false;
        };
        let n = p.entries.len();
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.picker_close();
                true
            }
            Key::Named(NamedKey::ArrowDown) if n > 0 => {
                p.selected = (p.selected + 1) % n;
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::ArrowUp) if n > 0 => {
                p.selected = (p.selected + n - 1) % n;
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Tab) if n > 0 && !mods.shift_key() => {
                self.picker_accept(false);
                true
            }
            Key::Named(NamedKey::Enter) if n > 0 && !mods.shift_key() => {
                self.picker_accept(true);
                true
            }
            _ => false,
        }
    }

    /// Escribe la opción elegida. Con Enter en `cd`, además entra.
    pub(super) fn picker_accept(&mut self, enter: bool) {
        let id = self.pk.pane;
        let Some(p) = self.pk.open.take() else { return };
        let Some(entry) = p.entries.get(p.selected) else {
            return;
        };
        let mut bytes = picker::replacement(&p.typed, entry);
        let go = enter && p.kind == Kind::Dirs;
        if go {
            bytes.push(b'\r');
        } else if !entry.is_dir {
            bytes.push(b' ');
        }
        if let Some(pane) = self.panes.get(&id) {
            pane.session.write(bytes);
        }
        if go || !entry.is_dir {
            self.picker_close();
        } else {
            // En una carpeta: seguir mostrando su contenido.
            self.picker_typed(id);
        }
        self.request_redraw();
    }

    /// Clic: completa (en una carpeta, muestra su contenido, como Tab).
    pub(super) fn picker_click(&mut self, i: usize) {
        if let Some(p) = self.pk.open.as_mut() {
            p.selected = i;
        }
        self.picker_accept(false);
    }

    /// Rueda sobre el selector: mover la selección.
    pub(super) fn picker_scroll(&mut self, lines: i32) -> bool {
        let Some(p) = self.pk.open.as_mut() else {
            return false;
        };
        let n = p.entries.len();
        if n == 0 {
            return true;
        }
        let step = if lines > 0 { n - 1 } else { 1 };
        p.selected = (p.selected + step) % n;
        self.request_redraw();
        true
    }
}
