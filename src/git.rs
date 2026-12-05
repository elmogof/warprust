//! Información de git con `gix` (gitoxide): sin lanzar procesos `git`.
//!
//! Todo el trabajo pesado (estado del árbol, ahead/behind) ocurre en un único
//! hilo de fondo que recibe peticiones por canal, las agrupa durante un
//! instante (varias señales seguidas = un solo cálculo) y devuelve el
//! resultado a la UI. El repositorio se abre y se suelta en cada cálculo: no
//! se quedan cachés ni mapas de packs ocupando RAM entre refrescos.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Estado de un archivo para colorearlo en el explorador.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    Modified,
    Staged,
    Untracked,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Forge {
    GitHub,
    GitLab,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub forge: Forge,
    /// Página web del repositorio: `https://github.com/dueño/repo`.
    pub web: String,
    /// Texto corto: `github.com/dueño/repo`.
    pub label: String,
}

impl Remote {
    pub fn branch_url(&self, branch: &str) -> String {
        match self.forge {
            Forge::GitLab => format!("{}/-/tree/{branch}", self.web),
            _ => format!("{}/tree/{branch}", self.web),
        }
    }

    /// Página para abrir un PR (GitHub) o MR (GitLab) desde `branch`.
    pub fn review_url(&self, branch: &str) -> Option<String> {
        match self.forge {
            Forge::GitHub => Some(format!("{}/compare/{branch}?expand=1", self.web)),
            Forge::GitLab => Some(format!(
                "{}/-/merge_requests/new?merge_request%5Bsource_branch%5D={branch}",
                self.web
            )),
            Forge::Other => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GitInfo {
    pub root: PathBuf,
    /// `None` con HEAD desacoplado.
    pub branch: Option<String>,
    pub head_short: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    pub stash: usize,
    /// (id corto, resumen, autor, segundos desde epoch)
    pub last_commit: Option<(String, String, String, i64)>,
    pub remote: Option<Remote>,
    /// Ruta relativa (con `/`) → estado. Acotado a `MAX_FILES`.
    pub files: HashMap<String, FileState>,
    pub error: Option<String>,
}

impl GitInfo {
    pub fn is_dirty(&self) -> bool {
        self.staged + self.modified + self.untracked > 0
    }

    /// Estado de una ruta relativa del explorador. Una carpeta hereda el de
    /// cualquier archivo cambiado dentro.
    pub fn state_of(&self, rela: &str, is_dir: bool) -> Option<FileState> {
        if let Some(s) = self.files.get(rela) {
            return Some(*s);
        }
        if is_dir {
            let prefix = format!("{rela}/");
            return self
                .files
                .iter()
                .find(|(p, _)| p.starts_with(&prefix))
                .map(|_| FileState::Modified);
        }
        // Dentro de una carpeta nueva sin seguimiento (que git muestra plegada).
        let mut parent = rela;
        while let Some(i) = parent.rfind('/') {
            parent = &parent[..i];
            if self.files.get(parent) == Some(&FileState::Untracked) {
                return Some(FileState::Untracked);
            }
        }
        None
    }
}

const MAX_FILES: usize = 5_000;
const MAX_WALK: usize = 2_000;

/// Busca la raíz del repositorio subiendo desde `dir` (comprobando `.git`).
pub fn find_root(dir: &Path) -> Option<PathBuf> {
    let mut cur = Some(dir);
    while let Some(d) = cur {
        if d.join(".git").exists() {
            return Some(d.to_path_buf());
        }
        cur = d.parent();
    }
    None
}

/// Calcula toda la información de un repositorio.
pub fn read(root: &Path) -> GitInfo {
    let mut info = GitInfo {
        root: root.to_path_buf(),
        ..GitInfo::default()
    };
    if let Err(e) = fill(root, &mut info) {
        info.error = Some(e);
    }
    info
}

fn fill(root: &Path, info: &mut GitInfo) -> Result<(), String> {
    let repo = gix::open(root).map_err(|e| e.to_string())?;

    // Rama y último commit.
    let head = repo.head().map_err(|e| e.to_string())?;
    let head_name = head.referent_name().map(|n| n.to_owned());
    info.branch = head_name.as_ref().map(|n| n.shorten().to_string());
    if let Ok(commit) = repo.head_commit() {
        let short = commit.short_id().map(|p| p.to_string()).unwrap_or_default();
        let summary = commit
            .message()
            .map(|m| m.summary().to_string())
            .unwrap_or_default();
        let author = commit
            .author()
            .map(|a| a.name.to_string())
            .unwrap_or_default();
        let time = commit.time().map(|t| t.seconds).unwrap_or(0);
        info.head_short = Some(short.clone());
        info.last_commit = Some((short, summary, author, time));
    }

    // Rama remota y ahead/behind.
    if let Some(name) = &head_name
        && let Some(Ok(upstream)) =
            repo.branch_remote_tracking_ref_name(name.as_ref(), gix::remote::Direction::Fetch)
    {
        info.upstream = Some(upstream.shorten().to_string());
        let local = repo.head_id().ok().map(|id| id.detach());
        let remote = repo
            .find_reference(upstream.as_ref())
            .ok()
            .and_then(|mut r| r.peel_to_id().ok())
            .map(|id| id.detach());
        if let (Some(l), Some(r)) = (local, remote)
            && l != r
        {
            info.ahead = count_walk(&repo, l, r);
            info.behind = count_walk(&repo, r, l);
        }
    }

    // Stash: entradas del reflog de refs/stash.
    if let Ok(Some(stash)) = repo.try_find_reference("refs/stash") {
        let mut platform = stash.log_iter();
        if let Ok(Some(iter)) = platform.all() {
            info.stash = iter.count();
        }
    }

    // Remoto (origin u otro por defecto).
    if let Some(Ok(remote)) = repo.find_default_remote(gix::remote::Direction::Fetch)
        && let Some(url) = remote.url(gix::remote::Direction::Fetch)
    {
        info.remote = web_remote(url.host(), &url.path.to_string());
    }

    // Estado del árbol de trabajo y del índice.
    let iter = repo
        .status(gix::progress::Discard)
        .map_err(|e| e.to_string())?
        .untracked_files(gix::status::UntrackedFiles::Collapsed)
        .index_worktree_rewrites(None)
        .tree_index_track_renames(gix::status::tree_index::TrackRenames::Disabled)
        .into_iter(Vec::new())
        .map_err(|e| e.to_string())?;
    for item in iter {
        let Ok(item) = item else { continue };
        let path = item.location().to_string();
        let path = path.trim_end_matches('/').to_string();
        let state = match &item {
            gix::status::Item::TreeIndex(_) => {
                info.staged += 1;
                FileState::Staged
            }
            gix::status::Item::IndexWorktree(change) => {
                use gix::status::index_worktree::iter::Summary;
                match change.summary() {
                    Some(Summary::Added) => {
                        info.untracked += 1;
                        FileState::Untracked
                    }
                    Some(Summary::Removed) => {
                        info.modified += 1;
                        FileState::Deleted
                    }
                    Some(_) => {
                        info.modified += 1;
                        FileState::Modified
                    }
                    None => continue,
                }
            }
        };
        if info.files.len() < MAX_FILES {
            // Lo modificado en el árbol manda sobre lo preparado.
            let entry = info.files.entry(path).or_insert(state);
            if state != FileState::Staged {
                *entry = state;
            }
        }
    }
    Ok(())
}

/// Commits alcanzables desde `from` que no lo son desde `hidden` (acotado).
fn count_walk(repo: &gix::Repository, from: gix::ObjectId, hidden: gix::ObjectId) -> usize {
    match repo.rev_walk([from]).with_hidden([hidden]).all() {
        Ok(walk) => walk.take(MAX_WALK).filter(|c| c.is_ok()).count(),
        Err(_) => 0,
    }
}

/// `git@github.com:dueño/repo.git` o `https://gitlab.com/g/sub/repo` → página web.
pub fn web_remote(host: Option<&str>, path: &str) -> Option<Remote> {
    let host = host?.trim().to_ascii_lowercase();
    let path = path
        .trim_start_matches('/')
        .trim_end_matches('/')
        .trim_end_matches(".git");
    if path.is_empty() {
        return None;
    }
    let forge = if host.contains("github") {
        Forge::GitHub
    } else if host.contains("gitlab") {
        Forge::GitLab
    } else {
        Forge::Other
    };
    let host = host.strip_prefix("ssh.").unwrap_or(&host).to_string();
    Some(Remote {
        forge,
        web: format!("https://{host}/{path}"),
        label: format!("{host}/{path}"),
    })
}

/// «hace 5 min», «hace 3 h», «hace 2 d».
pub fn ago(seconds: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(seconds);
    let d = (now - seconds).max(0);
    match d {
        0..60 => "ahora".into(),
        60..3600 => format!("hace {} min", d / 60),
        3600..86_400 => format!("hace {} h", d / 3600),
        86_400..2_592_000 => format!("hace {} d", d / 86_400),
        _ => format!("hace {} meses", d / 2_592_000),
    }
}

// ---------------------------------------------------------------------------
// Hilo de fondo
// ---------------------------------------------------------------------------

/// Peticiones de refresco agrupadas por repositorio.
pub struct GitWorker {
    tx: Sender<PathBuf>,
}

/// Tiempo de espera para agrupar señales seguidas (guardar, `git add`, ...).
const DEBOUNCE: Duration = Duration::from_millis(150);

impl GitWorker {
    /// `deliver` se llama desde el hilo de fondo con cada resultado.
    pub fn spawn(deliver: impl Fn(GitInfo) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel::<PathBuf>();
        std::thread::Builder::new()
            .name("warprust-git".into())
            // Pila pequeña: el trabajo usa el heap.
            .stack_size(1024 * 1024)
            .spawn(move || worker(rx, deliver))
            .expect("no se pudo crear el hilo de git");
        Self { tx }
    }

    pub fn refresh(&self, root: PathBuf) {
        let _ = self.tx.send(root);
    }
}

fn worker(rx: Receiver<PathBuf>, deliver: impl Fn(GitInfo)) {
    while let Ok(first) = rx.recv() {
        let mut pending = vec![first];
        let deadline = Instant::now() + DEBOUNCE;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(root) => {
                    if !pending.contains(&root) {
                        pending.push(root);
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        for root in pending {
            deliver(read(&root));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_links_for_github_and_gitlab() {
        let r = web_remote(Some("github.com"), "/elmogof/warprust.git").unwrap();
        assert_eq!(r.web, "https://github.com/elmogof/warprust");
        assert_eq!(
            r.review_url("fase-2").unwrap(),
            "https://github.com/elmogof/warprust/compare/fase-2?expand=1"
        );
        let g = web_remote(Some("gitlab.com"), "grupo/sub/app").unwrap();
        assert_eq!(g.forge, Forge::GitLab);
        assert_eq!(
            g.branch_url("main"),
            "https://gitlab.com/grupo/sub/app/-/tree/main"
        );
        assert!(web_remote(None, "/x").is_none());
    }

    #[test]
    fn state_of_dirs_and_files_inside_untracked_dirs() {
        let mut info = GitInfo::default();
        info.files.insert("src/app.rs".into(), FileState::Modified);
        info.files.insert("nuevo".into(), FileState::Untracked);
        assert_eq!(info.state_of("src", true), Some(FileState::Modified));
        assert_eq!(
            info.state_of("src/app.rs", false),
            Some(FileState::Modified)
        );
        assert_eq!(
            info.state_of("nuevo/a/b.txt", false),
            Some(FileState::Untracked)
        );
        assert_eq!(info.state_of("README.md", false), None);
    }

    /// Repositorio real: este mismo proyecto (si se ejecuta dentro de su checkout).
    #[test]
    fn reads_this_repository() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let Some(root) = find_root(here) else {
            return;
        };
        let info = read(&root);
        assert!(info.error.is_none(), "{:?}", info.error);
        assert!(info.head_short.is_some());
    }
}
