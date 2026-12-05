//! Configuraciones de lanzamiento por proyecto (`warprust.toml`).
//!
//! ```toml
//! [[launch]]
//! name = "Servidor"
//! command = "npm run dev"
//! cwd = "web"        # opcional, relativo al proyecto
//! split = true       # opcional: dividir el panel en vez de abrir pestaña
//! ```
//!
//! El archivo se lee al abrir la lista (Ctrl+Shift+L): nada se queda en memoria.

use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const FILE: &str = "warprust.toml";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Launch {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub split: bool,
}

#[derive(Debug, Default, Deserialize)]
struct File {
    #[serde(default)]
    launch: Vec<Launch>,
}

/// Busca `warprust.toml` desde `dir` hacia arriba (sin pasar de la raíz del repo).
pub fn find(dir: &Path) -> Option<PathBuf> {
    let stop = crate::git::find_root(dir);
    let mut cur = Some(dir);
    while let Some(d) = cur {
        let f = d.join(FILE);
        if f.is_file() {
            return Some(f);
        }
        if Some(d) == stop.as_deref() {
            break;
        }
        cur = d.parent();
    }
    None
}

/// Lee las configuraciones. Devuelve también la carpeta del proyecto.
pub fn load(file: &Path) -> Result<(PathBuf, Vec<Launch>), String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let parsed: File = toml::from_str(&text).map_err(|e| e.to_string())?;
    let root = file.parent().unwrap_or(Path::new(".")).to_path_buf();
    Ok((root, parsed.launch))
}

impl Launch {
    pub fn dir(&self, root: &Path) -> PathBuf {
        match &self.cwd {
            Some(c) if !c.is_empty() => root.join(c),
            _ => root.to_path_buf(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_finds_upwards() {
        let dir = std::env::temp_dir().join(format!("warprust-launch-{}", std::process::id()));
        let sub = dir.join("web/src");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(
            dir.join(FILE),
            "[[launch]]\nname = \"dev\"\ncommand = \"npm run dev\"\ncwd = \"web\"\nsplit = true\n\n[[launch]]\nname = \"tests\"\ncommand = \"cargo test\"\n",
        )
        .unwrap();
        let f = find(&sub).expect("encontrado");
        let (root, l) = load(&f).unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].dir(&root), dir.join("web"));
        assert!(l[0].split && !l[1].split);
        let _ = std::fs::remove_dir_all(dir);
    }
}
