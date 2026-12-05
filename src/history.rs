//! Historial de comandos por proyecto.
//!
//! Cada bloque terminado se añade a `~/.config/warprust/history.tsv` (una
//! línea por comando: fecha, proyecto, carpeta, código, comando). El
//! proyecto es la raíz del repositorio git o, si no hay, la carpeta. El
//! archivo solo se lee al abrir el historial, así que no ocupa memoria el
//! resto del tiempo, y se compacta solo cuando crece demasiado.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Al pasar de este tamaño se conservan las últimas `KEEP_LINES` líneas.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const KEEP_LINES: usize = 20_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Segundos desde 1970.
    pub when: u64,
    pub project: String,
    pub cwd: String,
    pub exit: i32,
    pub command: String,
}

pub fn path() -> PathBuf {
    crate::config::config_dir().join("history.tsv")
}

/// Proyecto al que pertenece una carpeta.
pub fn project_of(dir: &Path) -> String {
    crate::git::find_root(dir)
        .unwrap_or_else(|| dir.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub fn entry(command: &str, cwd: Option<&Path>, exit: i32, at: SystemTime) -> Entry {
    Entry {
        when: at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        project: cwd.map(project_of).unwrap_or_default(),
        cwd: cwd
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default(),
        exit,
        command: command.to_string(),
    }
}

pub fn append(file: &Path, entries: &[Entry]) -> io::Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = String::new();
    for e in entries {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            e.when,
            escape(&e.project),
            escape(&e.cwd),
            e.exit,
            escape(&e.command)
        ));
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?;
    f.write_all(out.as_bytes())?;
    drop(f);
    if std::fs::metadata(file).map(|m| m.len()).unwrap_or(0) > MAX_BYTES {
        compact(file)?;
    }
    Ok(())
}

fn compact(file: &Path) -> io::Result<()> {
    let text = std::fs::read_to_string(file)?;
    let lines: Vec<&str> = text.lines().collect();
    let keep = &lines[lines.len().saturating_sub(KEEP_LINES)..];
    let tmp = file.with_extension("tsv.tmp");
    std::fs::write(&tmp, keep.join("\n") + "\n")?;
    std::fs::rename(tmp, file)
}

/// Comandos del proyecto, del más reciente al más antiguo y sin repetir.
pub fn load(file: &Path, project: &str, limit: usize) -> Vec<Entry> {
    let Ok(text) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for line in text.lines().rev() {
        let Some(e) = parse(line) else { continue };
        if e.project != project || !seen.insert(e.command.clone()) {
            continue;
        }
        out.push(e);
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn parse(line: &str) -> Option<Entry> {
    let mut f = line.splitn(5, '\t');
    Some(Entry {
        when: f.next()?.parse().ok()?,
        project: unescape(f.next()?),
        cwd: unescape(f.next()?),
        exit: f.next()?.parse().ok()?,
        command: unescape(f.next()?),
    })
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// «hace 5 min», para la lista.
pub fn ago(when: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let s = now.saturating_sub(when);
    match s {
        0..60 => "ahora".into(),
        60..3600 => format!("hace {} min", s / 60),
        3600..86400 => format!("hace {} h", s / 3600),
        _ => format!("hace {} d", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_filters_by_project_and_dedupes() {
        let dir = std::env::temp_dir().join(format!("warprust-hist-{}", std::process::id()));
        let file = dir.join("history.tsv");
        let _ = std::fs::remove_file(&file);
        let mk = |p: &str, c: &str, when| Entry {
            when,
            project: p.into(),
            cwd: p.into(),
            exit: 0,
            command: c.into(),
        };
        append(
            &file,
            &[
                mk("/a", "cargo build", 1),
                mk("/b", "npm test", 2),
                mk("/a", "echo 'a\tb'\\n", 3),
                mk("/a", "cargo build", 4),
            ],
        )
        .unwrap();
        let got = load(&file, "/a", 10);
        assert_eq!(
            got.iter().map(|e| e.command.as_str()).collect::<Vec<_>>(),
            vec!["cargo build", "echo 'a\tb'\\n"]
        );
        assert_eq!(got[0].when, 4);
        let _ = std::fs::remove_dir_all(dir);
    }
}
