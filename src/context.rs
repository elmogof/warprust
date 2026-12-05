//! Contexto de una sesión para la barra inferior: carpeta y versión de Node
//! que pide el proyecto (`.nvmrc`, `.node-version` o `package.json`).

use std::path::{Path, PathBuf};

/// Versión de Node que pide el proyecto, buscando desde `dir` hacia arriba
/// (como mucho hasta `stop`, normalmente la raíz del repositorio).
pub fn node_version(dir: &Path, stop: Option<&Path>) -> Option<String> {
    let mut chain = Vec::new();
    let mut cur = Some(dir);
    while let Some(d) = cur {
        chain.push(d);
        if Some(d) == stop || chain.len() > 12 {
            break;
        }
        cur = d.parent();
    }
    // Como nvm/fnm: manda el `.nvmrc` más cercano aunque esté más arriba
    // que un package.json; `engines` solo si no hay ninguno.
    for d in &chain {
        for file in [".nvmrc", ".node-version"] {
            if let Ok(text) = std::fs::read_to_string(d.join(file)) {
                let v = text.lines().next().unwrap_or("").trim();
                if !v.is_empty() {
                    return Some(v.trim_start_matches('v').to_string());
                }
            }
        }
    }
    chain
        .iter()
        .find_map(|d| package_json_node(&d.join("package.json")))
}

/// `volta.node` o `engines.node` de un package.json.
fn package_json_node(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    // Evita parsear package.json enormes (los de monorepos suelen ser pequeños).
    if text.len() > 512 * 1024 {
        return None;
    }
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let pick = |a: &str, b: &str| json.get(a)?.get(b)?.as_str().map(str::to_string);
    pick("volta", "node").or_else(|| pick("engines", "node"))
}

/// Ruta corta para mostrar: `~` en lugar del directorio personal.
pub fn display_path(path: &Path) -> String {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    if let Some(home) = home
        && let Ok(rest) = path.strip_prefix(&home)
    {
        if rest.as_os_str().is_empty() {
            return "~".into();
        }
        let sep = std::path::MAIN_SEPARATOR;
        return format!("~{sep}{}", rest.display());
    }
    path.display().to_string()
}

/// Muestra un archivo o carpeta en el explorador de archivos del sistema.
pub fn reveal(path: &std::path::Path) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("explorer");
        c.raw_arg(format!("/select,\"{}\"", path.display()));
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg("-R").arg(path);
        c
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(path.parent().unwrap_or(path));
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|mut child| {
            std::thread::spawn(move || child.wait());
        })
}

/// Abre una URL en el navegador del sistema.
pub fn open_url(url: &str) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let mut cmd = if cfg!(windows) {
        // `rundll32` acepta cualquier carácter en la URL (`cmd /c start` no).
        let mut c = Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|mut child| {
            // Recoger el proceso al terminar (sin dejar zombis en Unix).
            std::thread::spawn(move || child.wait());
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_node_version_upwards() {
        let base = std::env::temp_dir().join(format!("warprust-ctx-{}", std::process::id()));
        let app = base.join("apps/web");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            base.join("package.json"),
            r#"{"name":"mono","engines":{"node":">=20"}}"#,
        )
        .unwrap();
        assert_eq!(node_version(&app, Some(&base)).as_deref(), Some(">=20"));
        std::fs::write(app.join(".nvmrc"), "v18.19.0\n").unwrap();
        assert_eq!(node_version(&app, Some(&base)).as_deref(), Some("18.19.0"));
        std::fs::remove_file(app.join(".nvmrc")).unwrap();
        std::fs::write(app.join("package.json"), r#"{"engines":{"node":"22"}}"#).unwrap();
        std::fs::write(base.join(".nvmrc"), "20\n").unwrap();
        assert_eq!(node_version(&app, Some(&base)).as_deref(), Some("20"));
        assert_eq!(
            node_version(&base.join("apps"), Some(&base.join("apps"))),
            None
        );
        let _ = std::fs::remove_dir_all(base);
    }
}
