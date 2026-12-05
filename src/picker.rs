//! Selector en línea, como el de Warp: al escribir `cd ` aparece una lista de
//! carpetas que se filtra mientras se escribe; con `code `, `vim `, `cat `…
//! la lista es de archivos; con `git checkout `/`git switch `, de ramas; y
//! con `npm run `, de scripts.
//!
//! Esta parte no sabe nada de ventanas: dada la línea escrita y la carpeta
//! del panel, decide qué mostrar y qué escribir al elegir.

use std::path::{Path, PathBuf};

use crate::commands::fuzzy_score;
use crate::extras::complete::{npm_scripts, words};

const MAX_ITEMS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dirs,
    Paths,
    Branches,
    Scripts,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::Dirs => "carpetas",
            Kind::Paths => "archivos",
            Kind::Branches => "ramas",
            Kind::Scripts => "scripts",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Lo que se ve en la lista.
    pub label: String,
    /// Texto que sustituye a la palabra que se está escribiendo.
    pub replace: String,
    pub is_dir: bool,
    pub hint: &'static str,
}

pub struct Picker {
    pub kind: Kind,
    /// Palabra escrita hasta el cursor (se borra al elegir).
    pub typed: String,
    /// Carpeta que se está listando, para el título.
    pub base: String,
    pub entries: Vec<Entry>,
    pub selected: usize,
}

const DIR_CMDS: &[&str] = &[
    "cd",
    "pushd",
    "z",
    "zi",
    "sl",
    "set-location",
    "chdir",
    "rmdir",
];
const PATH_CMDS: &[&str] = &[
    "code",
    "cursor",
    "vim",
    "nvim",
    "vi",
    "nano",
    "micro",
    "hx",
    "cat",
    "bat",
    "less",
    "more",
    "head",
    "tail",
    "rm",
    "cp",
    "mv",
    "ls",
    "dir",
    "ll",
    "open",
    "start",
    "explorer",
    "xdg-open",
    "node",
    "python",
    "python3",
    "py",
    "deno",
    "bun",
    "source",
    ".",
    "type",
    "get-content",
    "gc",
    "notepad",
    "del",
    "copy",
    "move",
    "tar",
    "unzip",
    "chmod",
    "touch",
    "stat",
    "wc",
    "du",
];

/// ¿Qué selector toca para esta línea? Devuelve el tipo y la palabra actual.
pub fn detect(line: &str) -> Option<(Kind, String)> {
    // El cursor debe estar al final de una palabra (o tras un espacio).
    let w = words(line);
    if w.len() < 2 {
        return None;
    }
    let (current, before) = w.split_last()?;
    let mut cmd: Vec<String> = before
        .iter()
        .filter(|s| !s.starts_with('-'))
        .map(|s| s.to_lowercase())
        .collect();
    if cmd.first().is_some_and(|c| c == "sudo") {
        cmd.remove(0);
    }
    let first = cmd.first()?.as_str();
    let raw_tail = raw_word(line);
    let kind = match (first, cmd.get(1).map(String::as_str)) {
        (c, _) if DIR_CMDS.contains(&c) && cmd.len() == 1 => Kind::Dirs,
        ("mkdir", _) => return None,
        ("git", Some("checkout" | "switch" | "merge" | "rebase")) if cmd.len() == 2 => {
            Kind::Branches
        }
        ("git", Some("branch")) if before.iter().any(|f| f == "-d" || f == "-D") => Kind::Branches,
        ("git", Some("add" | "restore" | "diff" | "rm" | "mv" | "checkout")) => Kind::Paths,
        ("npm" | "pnpm" | "bun", Some("run")) if cmd.len() == 2 => Kind::Scripts,
        ("yarn", None) | ("yarn", Some("run")) if cmd.len() <= 2 => Kind::Scripts,
        (c, _) if PATH_CMDS.contains(&c) => Kind::Paths,
        _ => return None,
    };
    if current.starts_with('-') {
        return None;
    }
    Some((kind, raw_tail.to_string()))
}

/// Última palabra tal como está escrita (con comillas si las tiene).
fn raw_word(line: &str) -> &str {
    let mut quote = None;
    let mut start = 0;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, c) if c.is_whitespace() => start = i + c.len_utf8(),
            _ => {}
        }
    }
    &line[start..]
}

/// Construye la lista. `branches` se pide solo si hace falta (es un proceso).
pub fn build(
    kind: Kind,
    typed: &str,
    cwd: &Path,
    recent: &[PathBuf],
    branches: impl FnOnce() -> Vec<String>,
) -> Picker {
    let unquoted: String = typed.chars().filter(|c| *c != '"' && *c != '\'').collect();
    let (mut entries, base) = match kind {
        Kind::Dirs | Kind::Paths => paths(kind, &unquoted, cwd, recent),
        Kind::Branches => (named(branches(), &unquoted, "rama"), String::new()),
        Kind::Scripts => (named(npm_scripts(cwd), &unquoted, "script"), String::new()),
    };
    entries.truncate(MAX_ITEMS);
    Picker {
        kind,
        typed: typed.to_string(),
        base,
        entries,
        selected: 0,
    }
}

fn named(list: Vec<String>, typed: &str, hint: &'static str) -> Vec<Entry> {
    let mut scored: Vec<(i32, String)> = list
        .into_iter()
        .filter_map(|s| fuzzy_score(typed, &s).map(|sc| (sc, s)))
        .collect();
    scored.sort_by_key(|(sc, s)| (-sc, s.clone()));
    scored
        .into_iter()
        .map(|(_, s)| Entry {
            label: s.clone(),
            replace: quote(&s),
            is_dir: false,
            hint,
        })
        .collect()
}

fn paths(kind: Kind, typed: &str, cwd: &Path, recent: &[PathBuf]) -> (Vec<Entry>, String) {
    let sep_at = typed.rfind(['/', '\\']);
    let (dir_part, prefix) = match sep_at {
        Some(i) => (&typed[..=i], &typed[i + 1..]),
        None => ("", typed),
    };
    let sep = if typed.contains('\\') { '\\' } else { '/' };
    let dir = if dir_part.is_empty() {
        cwd.to_path_buf()
    } else if let Some(rest) = dir_part.strip_prefix('~') {
        home().map_or_else(
            || PathBuf::from(dir_part),
            |h| h.join(rest.trim_start_matches(['/', '\\'])),
        )
    } else {
        let p = PathBuf::from(dir_part);
        if p.is_absolute() { p } else { cwd.join(p) }
    };
    let show_hidden = prefix.starts_with('.');
    let mut found: Vec<(i32, bool, String)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') && !show_hidden {
                continue;
            }
            let is_dir = e
                .file_type()
                .is_ok_and(|t| t.is_dir() || (t.is_symlink() && e.path().is_dir()));
            if kind == Kind::Dirs && !is_dir {
                continue;
            }
            if let Some(sc) = fuzzy_score(prefix, &name) {
                found.push((sc, is_dir, name));
            }
            if found.len() > 5000 {
                break;
            }
        }
    }
    // Carpetas primero, luego por parecido y por nombre.
    found.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then(b.0.cmp(&a.0))
            .then_with(|| a.2.to_lowercase().cmp(&b.2.to_lowercase()))
    });
    let mut entries: Vec<Entry> = Vec::new();
    if kind == Kind::Dirs && prefix.is_empty() {
        entries.push(Entry {
            label: "..".into(),
            replace: format!("{dir_part}..{sep}"),
            is_dir: true,
            hint: "subir",
        });
    }
    for (_, is_dir, name) in found {
        let mut text = format!("{dir_part}{name}");
        if is_dir {
            text.push(sep);
        }
        entries.push(Entry {
            label: if is_dir { format!("{name}{sep}") } else { name },
            replace: quote(&text),
            is_dir,
            hint: if is_dir { "carpeta" } else { "archivo" },
        });
    }
    // `cd ` sin nada escrito: también las carpetas usadas hace poco.
    if kind == Kind::Dirs && typed.is_empty() {
        for r in recent.iter().filter(|r| r.as_path() != cwd).take(8) {
            let shown = match r.strip_prefix(cwd) {
                Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
                _ => r.display().to_string(),
            };
            if entries
                .iter()
                .any(|e| e.label.trim_end_matches(sep) == shown)
            {
                continue;
            }
            entries.push(Entry {
                replace: quote(&shown),
                label: shown,
                is_dir: true,
                hint: "reciente",
            });
        }
    }
    let base = if dir_part.is_empty() {
        cwd.file_name().map_or_else(
            || cwd.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    } else {
        dir_part.to_string()
    };
    (entries, base)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Comillas si la palabra tiene espacios o caracteres especiales del shell.
fn quote(s: &str) -> String {
    if !s.contains([' ', '\'', '"', '$', '&', '(', ')', ';', '`']) {
        return s.to_string();
    }
    if cfg!(windows) {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Bytes que borran la palabra escrita y escriben la elegida.
pub fn replacement(typed: &str, entry: &Entry) -> Vec<u8> {
    let mut out = vec![0x7f; typed.chars().count()];
    out.extend_from_slice(entry.replace.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_what_to_show() {
        assert_eq!(detect("cd "), Some((Kind::Dirs, String::new())));
        assert_eq!(detect("cd sr"), Some((Kind::Dirs, "sr".into())));
        assert_eq!(detect("vim src/ma"), Some((Kind::Paths, "src/ma".into())));
        assert_eq!(detect("git switch ma"), Some((Kind::Branches, "ma".into())));
        assert_eq!(detect("npm run "), Some((Kind::Scripts, String::new())));
        assert_eq!(detect("cd"), None);
        assert_eq!(detect("echo hola"), None);
        assert_eq!(detect("ls -"), None);
    }

    #[test]
    fn lists_dirs_first_and_replaces_the_word() {
        let root = std::env::temp_dir().join(format!("warprust-picker-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src/app")).unwrap();
        std::fs::create_dir_all(root.join("mi carpeta")).unwrap();
        std::fs::write(root.join("src/main.rs"), "").unwrap();
        let p = build(Kind::Dirs, "", &root, &[], Vec::new);
        assert_eq!(p.entries[0].label, "..");
        assert!(p.entries.iter().any(|e| e.label == "src/"));
        assert!(p.entries.iter().any(|e| e.replace.contains("mi carpeta")));
        let p = build(Kind::Paths, "src/", &root, &[], Vec::new);
        assert_eq!(p.entries[0].label, "app/");
        assert_eq!(p.entries[1].replace, "src/main.rs");
        assert_eq!(
            replacement("src/", &p.entries[1]),
            b"\x7f\x7f\x7f\x7fsrc/main.rs"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
