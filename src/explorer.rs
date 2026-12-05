//! Explorador de directorios del proyecto: un árbol perezoso (solo se leen
//! las carpetas abiertas) y aplanado en filas para dibujarlo y recorrerlo
//! con el teclado.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Máximo de entradas que se muestran por carpeta (node_modules...).
const MAX_ENTRIES: usize = 2_000;

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    is_dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
    /// Fila «… N más» al final de una carpeta enorme.
    pub more: usize,
}

#[derive(Default)]
pub struct Explorer {
    pub root: PathBuf,
    expanded: HashSet<PathBuf>,
    listings: HashMap<PathBuf, (Vec<Entry>, usize)>,
    pub rows: Vec<Row>,
    pub selected: usize,
    /// Primera fila visible.
    pub scroll: usize,
    pub show_hidden: bool,
}

impl Explorer {
    /// Cambia la raíz; si es la misma no hace nada. Devuelve si cambió.
    pub fn set_root(&mut self, root: PathBuf) -> bool {
        if root == self.root {
            return false;
        }
        self.root = root;
        self.expanded.clear();
        self.listings.clear();
        self.selected = 0;
        self.scroll = 0;
        self.rebuild();
        true
    }

    /// Carpetas que hay que vigilar: la raíz y las abiertas.
    pub fn watched(&self) -> Vec<PathBuf> {
        std::iter::once(self.root.clone())
            .chain(self.expanded.iter().cloned())
            .collect()
    }

    /// Vuelve a leer las carpetas afectadas por un cambio en disco.
    pub fn invalidate(&mut self, changed: &[PathBuf]) -> bool {
        let mut any = false;
        for p in changed {
            for dir in [Some(p.as_path()), p.parent()].into_iter().flatten() {
                if self.listings.remove(dir).is_some() {
                    any = true;
                }
            }
        }
        if any {
            self.rebuild();
        }
        any
    }

    pub fn reload(&mut self) {
        self.listings.clear();
        self.rebuild();
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.reload();
    }

    pub fn selected_row(&self) -> Option<&Row> {
        self.rows.get(self.selected)
    }

    /// Abre o cierra la carpeta de la fila `i`.
    pub fn toggle(&mut self, i: usize) {
        let Some(row) = self.rows.get(i) else { return };
        if !row.is_dir {
            return;
        }
        let path = row.path.clone();
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        } else {
            // Cerrar también olvida el listado: menos memoria.
            self.listings.retain(|p, _| !p.starts_with(&path));
            self.expanded.retain(|p| !p.starts_with(&path));
        }
        self.rebuild();
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let n = self.rows.len() as isize;
        self.selected = (self.selected as isize + delta).clamp(0, n - 1) as usize;
    }

    /// Flecha derecha: abre la carpeta o baja a su primer hijo.
    pub fn right(&mut self) {
        let Some(row) = self.selected_row() else {
            return;
        };
        if !row.is_dir {
            return;
        }
        if row.expanded {
            self.move_selection(1);
        } else {
            self.toggle(self.selected);
        }
    }

    /// Flecha izquierda: cierra la carpeta o sube a la carpeta padre.
    pub fn left(&mut self) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.is_dir && row.expanded {
            self.toggle(self.selected);
            return;
        }
        if let Some(parent) = row.path.parent()
            && let Some(i) = self.rows.iter().position(|r| r.path == parent)
        {
            self.selected = i;
        }
    }

    /// Ajusta `scroll` para que la selección quepa en `visible` filas.
    pub fn ensure_visible(&mut self, visible: usize) {
        if visible == 0 {
            return;
        }
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(visible));
    }

    pub fn scroll_by(&mut self, delta: isize, visible: usize) {
        let max = self.rows.len().saturating_sub(visible) as isize;
        self.scroll = (self.scroll as isize + delta).clamp(0, max.max(0)) as usize;
    }

    /// Ruta relativa a la raíz con `/` (para cruzarla con el estado de git).
    pub fn relative(&self, path: &Path) -> Option<String> {
        let rel = path.strip_prefix(&self.root).ok()?;
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        Some(parts.join("/"))
    }

    fn rebuild(&mut self) {
        let keep = self.selected_row().map(|r| r.path.clone());
        let mut rows = Vec::new();
        let root = self.root.clone();
        self.push_children(&root, 0, &mut rows);
        self.rows = rows;
        if let Some(path) = keep
            && let Some(i) = self.rows.iter().position(|r| r.path == path)
        {
            self.selected = i;
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
    }

    fn push_children(&mut self, dir: &Path, depth: usize, rows: &mut Vec<Row>) {
        if !self.listings.contains_key(dir) {
            let listing = list_dir(dir, self.show_hidden);
            self.listings.insert(dir.to_path_buf(), listing);
        }
        let (entries, more) = self.listings[dir].clone();
        for e in entries {
            let path = dir.join(&e.name);
            let expanded = e.is_dir && self.expanded.contains(&path);
            rows.push(Row {
                path: path.clone(),
                name: e.name,
                depth,
                is_dir: e.is_dir,
                expanded,
                more: 0,
            });
            if expanded {
                self.push_children(&path, depth + 1, rows);
            }
        }
        if more > 0 {
            rows.push(Row {
                path: dir.join("…"),
                name: format!("… {more} más"),
                depth,
                is_dir: false,
                expanded: false,
                more,
            });
        }
    }
}

/// Carpetas primero, luego archivos, sin distinguir mayúsculas.
fn list_dir(dir: &Path, show_hidden: bool) -> (Vec<Entry>, usize) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return (Vec::new(), 0);
    };
    let mut entries: Vec<Entry> = read
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == ".git" || (!show_hidden && name.starts_with('.')) {
                return None;
            }
            // `file_type` no sigue enlaces; `metadata` sí (carpetas enlazadas).
            let is_dir = e.path().is_dir();
            Some(Entry { name, is_dir })
        })
        .collect();
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let more = entries.len().saturating_sub(MAX_ENTRIES);
    entries.truncate(MAX_ENTRIES);
    entries.shrink_to_fit();
    (entries, more)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> PathBuf {
        let base = std::env::temp_dir().join(format!("warprust-exp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src/ui")).unwrap();
        std::fs::create_dir_all(base.join(".git")).unwrap();
        std::fs::write(base.join("src/main.rs"), "").unwrap();
        std::fs::write(base.join("Cargo.toml"), "").unwrap();
        std::fs::write(base.join(".env"), "").unwrap();
        base
    }

    #[test]
    fn lists_dirs_first_and_expands_lazily() {
        let root = tree();
        let mut e = Explorer::default();
        e.set_root(root.clone());
        let names: Vec<&str> = e.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["src", "Cargo.toml"]);
        e.right();
        let names: Vec<&str> = e.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["src", "ui", "main.rs", "Cargo.toml"]);
        e.move_selection(2);
        assert_eq!(e.selected_row().unwrap().name, "main.rs");
        assert_eq!(
            e.relative(&e.selected_row().unwrap().path).unwrap(),
            "src/main.rs"
        );
        e.left();
        assert_eq!(e.selected_row().unwrap().name, "src");
        e.left();
        assert_eq!(e.rows.len(), 2);
        e.toggle_hidden();
        assert!(e.rows.iter().any(|r| r.name == ".env"));
        assert!(!e.rows.iter().any(|r| r.name == ".git"));

        std::fs::write(root.join("nuevo.txt"), "").unwrap();
        assert!(e.invalidate(&[root.join("nuevo.txt")]));
        assert!(e.rows.iter().any(|r| r.name == "nuevo.txt"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn scroll_follows_selection() {
        let mut e = Explorer {
            rows: Vec::new(),
            ..Explorer::default()
        };
        e.rows = (0..50)
            .map(|i| Row {
                path: PathBuf::from(i.to_string()),
                name: i.to_string(),
                depth: 0,
                is_dir: false,
                expanded: false,
                more: 0,
            })
            .collect();
        e.selected = 30;
        e.ensure_visible(10);
        assert_eq!(e.scroll, 21);
        e.selected = 5;
        e.ensure_visible(10);
        assert_eq!(e.scroll, 5);
    }
}
