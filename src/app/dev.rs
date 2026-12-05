//! Fase 2 dentro de la app: contexto del panel con foco (carpeta, repo,
//! Node), git en segundo plano, explorador y vigilancia de carpetas.
//!
//! Regla: nada trabaja si no se ve. Sin explorador abierto no se vigila
//! ninguna carpeta del proyecto, y sin explorador ni barra de contexto no se
//! calcula git.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use winit::event::KeyEvent;
use winit::event_loop::EventLoopProxy;
use winit::keyboard::{Key, NamedKey};

use super::{App, UserEvent};
use crate::context;
use crate::explorer::Explorer;
use crate::git::{self, GitInfo, GitWorker};
use crate::layout::{Axis, PaneId, Rect};
use crate::workspace::PaneSpec;

/// Repositorios cuyo estado se recuerda a la vez.
const MAX_REPOS: usize = 8;

pub(super) struct Dev {
    git: GitWorker,
    pub infos: HashMap<PathBuf, GitInfo>,
    proxy: EventLoopProxy<UserEvent>,
    watcher: Option<RecommendedWatcher>,
    watched: HashSet<PathBuf>,
    watched_git: Option<PathBuf>,

    pub explorer: Explorer,
    pub open: bool,
    pub focus: bool,
    pub favorites: BTreeMap<String, Vec<String>>,
    /// Rectángulo y filas visibles del explorador en el último fotograma.
    pub rect: Option<Rect>,
    pub tree_rows: usize,

    pub ctx_dir: Option<PathBuf>,
    pub ctx_repo: Option<PathBuf>,
    pub ctx_node: Option<String>,
    commands_seen: HashMap<PaneId, u64>,
}

impl Dev {
    pub fn new(
        proxy: EventLoopProxy<UserEvent>,
        open: bool,
        favorites: BTreeMap<String, Vec<String>>,
    ) -> Self {
        let git_proxy = proxy.clone();
        Self {
            git: GitWorker::spawn(move |info| {
                let _ = git_proxy.send_event(UserEvent::Git(Box::new(info)));
            }),
            infos: HashMap::new(),
            proxy,
            watcher: None,
            watched: HashSet::new(),
            watched_git: None,
            explorer: Explorer::default(),
            open,
            focus: false,
            favorites,
            rect: None,
            tree_rows: 0,
            ctx_dir: None,
            ctx_repo: None,
            ctx_node: None,
            commands_seen: HashMap::new(),
        }
    }

    pub fn ctx_git(&self) -> Option<&GitInfo> {
        self.infos.get(self.ctx_repo.as_ref()?)
    }

    /// Git del proyecto que muestra el explorador.
    pub fn explorer_git(&self) -> Option<&GitInfo> {
        self.infos.get(&self.explorer.root)
    }

    pub fn favorites_here(&self) -> Vec<String> {
        self.favorites
            .get(&root_key(&self.explorer.root))
            .cloned()
            .unwrap_or_default()
    }

    fn watch(&mut self, path: &Path, mode: RecursiveMode) {
        if self.watcher.is_none() {
            let proxy = self.proxy.clone();
            self.watcher =
                notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                    let Ok(ev) = res else { return };
                    // Leer no cambia nada: así un `git status` ajeno no provoca bucles.
                    if matches!(ev.kind, EventKind::Access(_)) {
                        return;
                    }
                    let paths: Vec<PathBuf> = ev
                        .paths
                        .into_iter()
                        .filter(|p| p.extension().is_none_or(|e| e != "lock"))
                        .collect();
                    if !paths.is_empty() {
                        let _ = proxy.send_event(UserEvent::Fs(paths));
                    }
                })
                .ok();
        }
        if let Some(w) = self.watcher.as_mut() {
            let _ = w.watch(path, mode);
        }
    }

    fn unwatch(&mut self, path: &Path) {
        if let Some(w) = self.watcher.as_mut() {
            let _ = w.unwatch(path);
        }
    }
}

fn root_key(root: &Path) -> String {
    root.to_string_lossy().into_owned()
}

impl App {
    fn git_wanted(&self) -> bool {
        self.dev.open || self.config.status_bar
    }

    /// Recalcula el contexto si cambió la carpeta del panel con foco
    /// (o siempre, con `force`).
    pub(super) fn sync_context(&mut self, force: bool) {
        let dir = self.focused_dir();
        if !force && dir == self.dev.ctx_dir {
            return;
        }
        let repo = dir.as_deref().and_then(git::find_root);
        self.dev.ctx_node = dir
            .as_deref()
            .and_then(|d| context::node_version(d, repo.as_deref()));
        if self.git_wanted()
            && let Some(r) = &repo
            && (force || Some(r) != self.dev.ctx_repo.as_ref() || !self.dev.infos.contains_key(r))
        {
            self.dev.git.refresh(r.clone());
        }
        self.dev.ctx_dir = dir.clone();
        self.dev.ctx_repo = repo.clone();
        if self.dev.open
            && let Some(root) = repo.or(dir)
        {
            self.dev.explorer.set_root(root);
        }
        self.sync_watches();
        self.request_redraw();
    }

    /// Ajusta qué carpetas se vigilan a lo que está visible.
    pub(super) fn sync_watches(&mut self) {
        let wanted: HashSet<PathBuf> = if self.dev.open {
            self.dev.explorer.watched().into_iter().collect()
        } else {
            HashSet::new()
        };
        let stale: Vec<PathBuf> = self.dev.watched.difference(&wanted).cloned().collect();
        for p in stale {
            self.dev.unwatch(&p);
            self.dev.watched.remove(&p);
        }
        let fresh: Vec<PathBuf> = wanted.difference(&self.dev.watched).cloned().collect();
        for p in fresh {
            self.dev.watch(&p, RecursiveMode::NonRecursive);
            self.dev.watched.insert(p);
        }

        // `.git` del repositorio en contexto: HEAD, index y refs.
        let git_wanted = self
            .dev
            .ctx_repo
            .clone()
            .filter(|r| self.git_wanted() && r.join(".git").is_dir());
        if git_wanted != self.dev.watched_git {
            if let Some(old) = self.dev.watched_git.take() {
                self.dev.unwatch(&old.join(".git"));
                self.dev.unwatch(&old.join(".git").join("refs"));
            }
            if let Some(new) = &git_wanted {
                self.dev
                    .watch(&new.join(".git"), RecursiveMode::NonRecursive);
                self.dev
                    .watch(&new.join(".git").join("refs"), RecursiveMode::Recursive);
            }
            self.dev.watched_git = git_wanted;
        }
    }

    pub(super) fn on_git(&mut self, info: GitInfo) {
        let relevant =
            Some(&info.root) == self.dev.ctx_repo.as_ref() || info.root == self.dev.explorer.root;
        if self.dev.infos.len() >= MAX_REPOS && !self.dev.infos.contains_key(&info.root) {
            let keep = [
                self.dev.ctx_repo.clone(),
                Some(self.dev.explorer.root.clone()),
            ];
            self.dev
                .infos
                .retain(|k, _| keep.iter().flatten().any(|r| r == k));
        }
        self.dev.infos.insert(info.root.clone(), info);
        if relevant {
            self.request_redraw();
        }
    }

    pub(super) fn on_fs(&mut self, paths: Vec<PathBuf>) {
        // Cambios en un repo conocido: refrescar su estado (el hilo agrupa).
        if self.git_wanted() {
            let roots: HashSet<PathBuf> = paths
                .iter()
                .filter_map(|p| self.dev.infos.keys().find(|r| p.starts_with(r)).cloned())
                .collect();
            for r in roots {
                self.dev.git.refresh(r);
            }
        }
        if self.dev.open && self.dev.explorer.invalidate(&paths) {
            self.sync_watches();
            self.request_redraw();
        }
    }

    /// Un panel produjo salida: si terminó un comando, refrescar su repo.
    pub(super) fn on_pane_output(&mut self, id: PaneId) {
        let Some(p) = self.panes.get_mut(&id) else {
            return;
        };
        let report = p.session.report();
        if let Some((cmd, since)) = &p.pending_run
            && (report.ready || since.elapsed() > std::time::Duration::from_secs(3))
        {
            p.session.write(format!("{cmd}\r").into_bytes());
            p.pending_run = None;
        }
        let seen = self.dev.commands_seen.entry(id).or_insert(0);
        if report.commands != *seen {
            *seen = report.commands;
            self.archive_blocks(id);
            let Some(p) = self.panes.get(&id) else { return };
            if self.git_wanted()
                && let Some(root) = p.session.current_dir().as_deref().and_then(git::find_root)
            {
                self.dev.git.refresh(root);
            }
            self.request_redraw();
        }
        if self.ws.focused() == Some(id) {
            self.sync_context(false);
        }
    }

    pub(super) fn toggle_explorer(&mut self) {
        match (self.dev.open, self.dev.focus) {
            (true, true) => {
                self.dev.open = false;
                self.dev.focus = false;
            }
            (true, false) => self.dev.focus = true,
            (false, _) => {
                self.dev.open = true;
                self.dev.focus = true;
            }
        }
        self.dirty = true;
        self.sync_context(true);
    }

    pub(super) fn refresh_git(&mut self) {
        if let Some(r) = self.dev.ctx_repo.clone() {
            self.dev.git.refresh(r);
        }
        if self.dev.explorer.root != PathBuf::new()
            && self.dev.ctx_repo.as_ref() != Some(&self.dev.explorer.root)
        {
            self.dev.git.refresh(self.dev.explorer.root.clone());
        }
    }

    pub(super) fn open_remote(&mut self, review: bool) {
        let Some(g) = self.dev.ctx_git().or(self.dev.explorer_git()) else {
            self.notice = Some("Esta carpeta no está en un repositorio git".into());
            return;
        };
        let (Some(remote), Some(branch)) = (&g.remote, &g.branch) else {
            self.notice = Some("El repositorio no tiene remoto o la rama está desacoplada".into());
            return;
        };
        let url = if review {
            remote.review_url(branch)
        } else {
            Some(remote.branch_url(branch))
        };
        match url {
            Some(url) => {
                if let Err(e) = context::open_url(&url) {
                    self.notice = Some(format!("No se pudo abrir el navegador: {e}"));
                }
            }
            None => self.notice = Some("Solo se reconocen GitHub y GitLab para PR/MR".into()),
        }
    }

    /// Abre una pestaña (o divide) en `dir`.
    pub(super) fn open_dir(&mut self, dir: PathBuf, split: bool) {
        let spec = PaneSpec {
            cwd: Some(dir),
            ..PaneSpec::default()
        };
        if let Some(id) = self.spawn_pane(spec) {
            if split {
                self.ws.split(id, Axis::Row);
            } else {
                self.ws.add_tab(id);
            }
            self.dirty = true;
            self.dev.focus = false;
            self.update_title();
            self.sync_context(false);
        }
    }

    /// Carpeta de la fila seleccionada (la del archivo, si es un archivo).
    fn selected_dir(&self) -> Option<PathBuf> {
        let row = self.dev.explorer.selected_row()?;
        if row.more > 0 {
            return None;
        }
        if row.is_dir {
            Some(row.path.clone())
        } else {
            row.path.parent().map(Path::to_path_buf)
        }
    }

    /// Activa la fila `i`: abre/cierra una carpeta.
    pub(super) fn explorer_activate(&mut self, i: usize) {
        self.dev.explorer.selected = i;
        self.dev.focus = true;
        if self.dev.explorer.rows.get(i).is_some_and(|r| r.is_dir) {
            self.dev.explorer.toggle(i);
            self.sync_watches();
        }
    }

    pub(super) fn explorer_open_selected(&mut self, split: bool) {
        if let Some(dir) = self.selected_dir() {
            self.open_dir(dir, split);
        }
    }

    pub(super) fn toggle_favorite(&mut self) {
        let root = if self.dev.open {
            self.dev.explorer.root.clone()
        } else {
            match self.dev.ctx_repo.clone().or(self.dev.ctx_dir.clone()) {
                Some(r) => r,
                None => return,
            }
        };
        let dir = if self.dev.open && self.dev.focus {
            self.selected_dir()
        } else {
            self.dev.ctx_dir.clone()
        };
        let Some(dir) = dir else { return };
        let Ok(rel) = dir.strip_prefix(&root) else {
            self.notice = Some("La carpeta está fuera del proyecto".into());
            return;
        };
        let rel = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let list = self.dev.favorites.entry(root_key(&root)).or_default();
        if let Some(i) = list.iter().position(|f| *f == rel) {
            list.remove(i);
            self.notice = Some("Quitado de favoritos".into());
        } else {
            list.push(rel);
            list.sort();
            self.notice = Some("Añadido a favoritos".into());
        }
        if list.is_empty() {
            self.dev.favorites.remove(&root_key(&root));
        }
        self.dirty = true;
        self.request_redraw();
    }

    pub(super) fn open_favorite(&mut self, i: usize) {
        if let Some(rel) = self.dev.favorites_here().get(i) {
            let dir = rel
                .split('/')
                .filter(|s| !s.is_empty())
                .fold(self.dev.explorer.root.clone(), |acc, part| acc.join(part));
            self.open_dir(dir, false);
        }
    }

    /// Teclas con el explorador enfocado. Devuelve `true` si las consumió.
    pub(super) fn explorer_key(&mut self, event: &KeyEvent) -> bool {
        if !(self.dev.open && self.dev.focus) {
            return false;
        }
        let page = self.dev.tree_rows.max(1) as isize;
        let shift = self.modifiers.shift_key();
        match event.logical_key.as_ref() {
            Key::Named(NamedKey::Escape) => self.dev.focus = false,
            Key::Named(NamedKey::ArrowUp) => self.dev.explorer.move_selection(-1),
            Key::Named(NamedKey::ArrowDown) => self.dev.explorer.move_selection(1),
            Key::Named(NamedKey::PageUp) => self.dev.explorer.move_selection(-page),
            Key::Named(NamedKey::PageDown) => self.dev.explorer.move_selection(page),
            Key::Named(NamedKey::Home) => self.dev.explorer.selected = 0,
            Key::Named(NamedKey::End) => self.dev.explorer.move_selection(isize::MAX / 2),
            Key::Named(NamedKey::ArrowRight) => {
                self.dev.explorer.right();
                self.sync_watches();
            }
            Key::Named(NamedKey::ArrowLeft) => {
                self.dev.explorer.left();
                self.sync_watches();
            }
            Key::Named(NamedKey::Space) => {
                let i = self.dev.explorer.selected;
                self.explorer_activate(i);
            }
            Key::Named(NamedKey::Enter) => self.explorer_open_selected(shift),
            Key::Character("f") => self.toggle_favorite(),
            Key::Character("h") => {
                self.dev.explorer.toggle_hidden();
                self.sync_watches();
            }
            Key::Character("r") => {
                self.dev.explorer.reload();
                self.refresh_git();
            }
            _ => return true,
        }
        let rows = self.dev.tree_rows;
        self.dev.explorer.ensure_visible(rows);
        self.request_redraw();
        true
    }

    pub(super) fn explorer_scroll(&mut self, lines: i32) {
        let rows = self.dev.tree_rows;
        self.dev.explorer.scroll_by(-lines as isize, rows);
        self.request_redraw();
    }
}
