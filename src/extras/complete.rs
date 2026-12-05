//! Autocompletado bajo demanda (Ctrl+Espacio): subcomandos y flags de las
//! especificaciones de `specs.toml`, scripts de `package.json` para
//! `npm run`/`yarn`/`pnpm`, rutas y comandos del historial.
//!
//! Nada se carga hasta que se pide una sugerencia, y se suelta al cerrar la lista.

use std::collections::BTreeMap;
use std::path::Path;

const SPECS: &str = include_str!("specs.toml");
const MAX: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// Texto completo de la palabra.
    pub word: String,
    /// Lo que falta por escribir.
    pub insert: String,
    pub kind: &'static str,
}

/// Divide la línea en palabras (respeta comillas simples y dobles).
pub fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote = None;
    for c in line.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            (_, c) => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// Candidatos para la última palabra de `line` (lo escrito hasta el cursor).
pub fn candidates(line: &str, cwd: &Path, history: &[String]) -> Vec<Candidate> {
    let w = words(line);
    let (current, before) = w.split_last().expect("words siempre devuelve una palabra");
    let current = current.as_str();
    let mut found: Vec<(String, &'static str)> = Vec::new();

    if before.is_empty() {
        let specs = specs();
        for k in specs.keys().filter(|k| !k.contains(' ')) {
            found.push((k.clone(), "comando"));
        }
        for h in history {
            if let Some(first) = words(h).first() {
                found.push((first.clone(), "historial"));
            }
        }
    } else {
        // Especificación más larga que encaje con las palabras anteriores (sin flags).
        let plain: Vec<&str> = before
            .iter()
            .map(String::as_str)
            .filter(|w| !w.starts_with('-'))
            .collect();
        // Una especificación más corta solo vale si la palabra siguiente no
        // es uno de sus subcomandos (sería un nivel sin especificación, como
        // «npm run»).
        let specs = specs();
        for n in (1..=plain.len()).rev() {
            if let Some(list) = specs.get(&plain[..n].join(" ")) {
                if n == plain.len() || !list.iter().any(|w| w == plain[n]) {
                    found.extend(list.iter().map(|s| (s.clone(), "opción")));
                }
                break;
            }
        }
        let is_run = matches!(
            plain.as_slice(),
            ["npm", "run"]
                | ["pnpm", "run"]
                | ["yarn"]
                | ["yarn", "run"]
                | ["pnpm"]
                | ["bun", "run"]
        );
        if is_run {
            for s in npm_scripts(cwd) {
                found.push((s, "script"));
            }
        }
        // Historial: comandos que empiezan igual.
        let typed = line.trim_start();
        for h in history {
            if h.len() > typed.len()
                && h.starts_with(typed)
                && typed.ends_with(current)
                && let Some(tail) = h.get(typed.len() - current.len()..)
                && let Some(rest) = words(tail).first()
            {
                found.push((rest.clone(), "historial"));
            }
        }
    }
    if !current.starts_with('-') {
        found.extend(paths(current, cwd).into_iter().map(|p| (p, "ruta")));
    }

    let lower = current.to_lowercase();
    let mut out: Vec<Candidate> = Vec::new();
    for (word, kind) in found {
        if word.len() <= current.len() || !word.to_lowercase().starts_with(&lower) {
            continue;
        }
        if out.iter().any(|c| c.word == word) {
            continue;
        }
        let insert = word[current.len()..].to_string();
        out.push(Candidate { word, insert, kind });
        if out.len() >= MAX {
            break;
        }
    }
    out
}

fn specs() -> BTreeMap<String, Vec<String>> {
    toml::from_str(SPECS).unwrap_or_default()
}

/// Scripts del `package.json` más cercano.
pub fn npm_scripts(cwd: &Path) -> Vec<String> {
    let stop = crate::git::find_root(cwd);
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        if let Ok(text) = std::fs::read_to_string(d.join("package.json")) {
            let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            return v
                .get("scripts")
                .and_then(|s| s.as_object())
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
        }
        if Some(d) == stop.as_deref() {
            break;
        }
        dir = d.parent();
    }
    Vec::new()
}

/// Entradas de la carpeta de `word` que empiezan por su último trozo.
fn paths(word: &str, cwd: &Path) -> Vec<String> {
    let (dir_part, _) = match word.rfind(['/', '\\']) {
        Some(i) => word.split_at(i + 1),
        None => ("", word),
    };
    let expanded = match dir_part.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|h| Path::new(&h).join(rest))
            .unwrap_or_default(),
        None => cwd.join(dir_part),
    };
    let Ok(rd) = std::fs::read_dir(&expanded) else {
        return Vec::new();
    };
    let mut v: Vec<String> = rd
        .flatten()
        .take(2000)
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let slash = if e.path().is_dir() { "/" } else { "" };
            format!("{dir_part}{name}{slash}")
        })
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_subcommands_scripts_and_paths() {
        let dir = std::env::temp_dir().join(format!("warprust-comp-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"dev":"vite","deploy":"x","test":"jest"}}"#,
        )
        .unwrap();
        let ins = |line: &str| -> Vec<String> {
            candidates(line, &dir, &["git commit -m 'arreglo'".to_string()])
                .into_iter()
                .map(|c| c.insert)
                .collect()
        };
        assert!(ins("git sta").contains(&"tus".to_string()));
        assert!(ins("git sta").contains(&"sh".to_string()));
        assert_eq!(ins("npm run de"), vec!["ploy", "v"]);
        assert!(!ins("npm run ").contains(&"install".to_string()));
        assert!(ins("git commit -m x --am").contains(&"end".to_string()));
        assert!(ins("git commit --am").contains(&"end".to_string()));
        assert!(ins("cat sr").contains(&"c/".to_string()));
        assert!(ins("np").contains(&"m".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn words_respect_quotes() {
        assert_eq!(
            words("git commit -m 'a b' "),
            vec!["git", "commit", "-m", "a b", ""]
        );
    }
}
