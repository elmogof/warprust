//! Flujos de trabajo: comandos guardados con parámetros `{{nombre}}`.
//!
//! Se leen de `~/.config/warprust/workflows.toml` y del `warprust.toml` del
//! proyecto (sección `[[workflow]]`) cada vez que se abre la lista.
//!
//! ```toml
//! [[workflow]]
//! name = "Logs de un contenedor"
//! command = "docker logs -f --tail {{líneas}} {{contenedor}}"
//! ```

use std::path::Path;

use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Default, Deserialize)]
struct File {
    #[serde(default)]
    workflow: Vec<Workflow>,
}

pub fn user_file() -> std::path::PathBuf {
    crate::config::config_dir().join("workflows.toml")
}

/// Flujos de un archivo (vacío si no existe). Un error de formato se devuelve.
pub fn load(file: &Path) -> Result<Vec<Workflow>, String> {
    match std::fs::read_to_string(file) {
        Ok(t) => toml::from_str::<File>(&t)
            .map(|f| f.workflow)
            .map_err(|e| format!("{}: {}", file.display(), e.message().trim())),
        Err(_) => Ok(Vec::new()),
    }
}

/// Nombres de los parámetros, en orden y sin repetir.
pub fn params(command: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = command;
    while let Some(a) = rest.find("{{") {
        let Some(b) = rest[a + 2..].find("}}") else {
            break;
        };
        let name = rest[a + 2..a + 2 + b].trim().to_string();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
        rest = &rest[a + 2 + b + 2..];
    }
    out
}

pub fn fill(command: &str, values: &[(String, String)]) -> String {
    let mut s = command.to_string();
    for (k, v) in values {
        // Admite `{{k}}` y `{{ k }}`.
        s = s.replace(&format!("{{{{{k}}}}}"), v);
        s = s.replace(&format!("{{{{ {k} }}}}"), v);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_are_found_and_filled() {
        let c = "docker logs -f --tail {{n}} {{ contenedor }} && echo {{n}}";
        assert_eq!(params(c), vec!["n", "contenedor"]);
        let v = vec![
            ("n".to_string(), "50".to_string()),
            ("contenedor".to_string(), "web".to_string()),
        ];
        assert_eq!(fill(c, &v), "docker logs -f --tail 50 web && echo 50");
    }
}
