//! IA mediante un proveedor externo por HTTP: de lenguaje natural a comando
//! y explicar un error. Nunca un modelo dentro del proceso.
//!
//! La petición la hace el programa `curl` (viene con Windows 10+, macOS y
//! Linux): así warprust no enlaza un cliente HTTP ni TLS. La clave se lee de
//! una variable de entorno y se pasa a curl por su entrada estándar, de modo
//! que no aparece en la lista de procesos.

use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AiConfig {
    pub enabled: bool,
    /// "anthropic" (Claude) u "openai" (o cualquier API compatible con `url`).
    pub provider: String,
    pub model: String,
    /// Variable de entorno con la clave.
    pub api_key_env: String,
    /// Dirección del servicio; vacío = la del proveedor.
    pub url: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            api_key_env: "ANTHROPIC_API_KEY".into(),
            url: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Describe lo que quieres hacer → comando.
    Command {
        request: String,
        shell: String,
        cwd: String,
    },
    /// Explica por qué falló un comando.
    Explain {
        command: String,
        exit: i32,
        output: String,
    },
}

const ANTHROPIC_URL: &str = "https://api.anthropic.com/v1/messages";
const ANTHROPIC_VERSION: &str = "2026-10-21";
const OPENAI_URL: &str = "https://api.openai.com/v1/chat/completions";
/// Salida enviada como mucho (las últimas líneas son las que explican el error).
const MAX_OUTPUT: usize = 12_000;

fn system(ask: &Ask) -> String {
    match ask {
        Ask::Command { shell, .. } => format!(
            "Eres el asistente de una terminal ({os}, shell {shell}). Convierte la petición del usuario \
             en un único comando para ese shell. Responde solo con el comando, en una línea, sin \
             explicaciones ni bloques de código. Si hace falta más de un paso, encadénalos en una línea.",
            os = std::env::consts::OS
        ),
        Ask::Explain { .. } => "Eres el asistente de una terminal. Explica en español, en pocas frases, \
             por qué falló el comando y cómo arreglarlo. Si propones un comando, ponlo en su propia línea."
            .into(),
    }
}

fn user(ask: &Ask) -> String {
    match ask {
        Ask::Command { request, cwd, .. } => format!("Carpeta actual: {cwd}\nPetición: {request}"),
        Ask::Explain {
            command,
            exit,
            output,
        } => {
            let start = output.len().saturating_sub(MAX_OUTPUT);
            let start = (start..output.len())
                .find(|i| output.is_char_boundary(*i))
                .unwrap_or(0);
            format!(
                "Comando: {command}\nCódigo de salida: {exit}\nSalida:\n{}",
                &output[start..]
            )
        }
    }
}

/// Cuerpo JSON y cabeceras de la petición.
pub fn request(cfg: &AiConfig, key: &str, ask: &Ask) -> (String, Value, Vec<String>) {
    let max_tokens = match ask {
        Ask::Command { .. } => 2_000,
        Ask::Explain { .. } => 8_000,
    };
    if cfg.provider == "openai" {
        let url = if cfg.url.is_empty() {
            OPENAI_URL
        } else {
            &cfg.url
        }
        .to_string();
        let body = json!({
            "model": cfg.model,
            "max_tokens": max_tokens,
            "messages": [
                {"role": "system", "content": system(ask)},
                {"role": "user", "content": user(ask)},
            ],
        });
        return (url, body, vec![format!("Authorization: Bearer {key}")]);
    }
    let url = if cfg.url.is_empty() {
        ANTHROPIC_URL
    } else {
        &cfg.url
    }
    .to_string();
    let mut body = json!({
        "model": cfg.model,
        "max_tokens": max_tokens,
        "system": system(ask),
        "messages": [{"role": "user", "content": user(ask)}],
        // Respuestas cortas: poco esfuerzo basta y tarda menos.
        "output_config": {"effort": "low"},
    });
    let mut headers = vec![
        format!("x-api-key: {key}"),
        format!("anthropic-version: {ANTHROPIC_VERSION}"),
    ];
    // Si el modelo rechaza la petición, el servidor prueba con otro adecuado.
    if ["claude-opus-5", "claude-fable-5", "claude-sonnet-5-5"]
        .iter()
        .any(|m| cfg.model.starts_with(m))
    {
        body["fallbacks"] = json!("default");
        headers.push("anthropic-beta: server-side-fallback-2026-07-01".into());
    }
    (url, body, headers)
}

/// Configuración para `curl --config -`: todo por la entrada estándar.
pub fn curl_config(url: &str, body: &Value, headers: &[String]) -> String {
    let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let mut c = format!(
        "url = {}\nrequest = \"POST\"\nheader = \"content-type: application/json\"\n",
        q(url)
    );
    for h in headers {
        c.push_str(&format!("header = {}\n", q(h)));
    }
    c.push_str(&format!("data-binary = {}\n", q(&body.to_string())));
    c
}

/// Texto de la respuesta (o el error del servicio).
pub fn parse(provider: &str, text: &str) -> Result<String, String> {
    let v: Value =
        serde_json::from_str(text).map_err(|_| "respuesta no válida del servicio".to_string())?;
    if let Some(e) = v.get("error") {
        let msg = e
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("error desconocido");
        return Err(msg.to_string());
    }
    if provider == "openai" {
        return v["choices"][0]["message"]["content"]
            .as_str()
            .map(|s| s.trim().to_string())
            .ok_or_else(|| "respuesta sin texto".into());
    }
    if v["stop_reason"] == "refusal" {
        return Err("el modelo no quiso responder a esta petición".into());
    }
    let text: String = v["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect();
    if text.trim().is_empty() {
        return Err("respuesta sin texto".into());
    }
    Ok(text.trim().to_string())
}

/// Hace la petición (bloquea: llamar desde un hilo de fondo).
pub fn ask(cfg: &AiConfig, ask: &Ask) -> Result<String, String> {
    let key = std::env::var(&cfg.api_key_env)
        .ok()
        .filter(|k| !k.is_empty())
        .ok_or_else(|| format!("falta la variable de entorno {}", cfg.api_key_env))?;
    let (url, body, headers) = request(cfg, &key, ask);
    let config = curl_config(&url, &body, &headers);
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    // Sin --fail: los errores del servicio llegan como JSON y se muestran.
    let out = super::output(
        curl,
        &["-sS", "--max-time", "120", "--config", "-"],
        Some(&config),
    )?;
    let reply = parse(&cfg.provider, &out)?;
    Ok(match ask {
        Ask::Command { .. } => clean_command(&reply),
        Ask::Explain { .. } => reply,
    })
}

/// Quita comillas invertidas o un bloque ``` si el modelo los puso igualmente.
pub fn clean_command(s: &str) -> String {
    let s = s.trim();
    let s = s
        .strip_prefix("```")
        .map_or(s, |r| r.split_once('\n').map_or(r, |(_, b)| b));
    let s = s.strip_suffix("```").unwrap_or(s).trim();
    s.trim_matches('`')
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_anthropic_request_and_curl_config() {
        let cfg = AiConfig::default();
        let ask = Ask::Command {
            request: "lista \"todo\"".into(),
            shell: "bash".into(),
            cwd: "/tmp".into(),
        };
        let (url, body, headers) = request(&cfg, "k", &ask);
        assert_eq!(url, ANTHROPIC_URL);
        assert_eq!(body["model"], "claude-opus-5-5");
        assert_eq!(body["fallbacks"], "default");
        assert!(headers.iter().any(|h| h == "anthropic-version: 2026-10-21"));
        let c = curl_config(&url, &body, &headers);
        assert!(
            c.contains(r#"\\\"todo\\\""#),
            "comillas escapadas dos veces: {c}"
        );
        assert!(c.starts_with("url = \"https://api.anthropic.com/v1/messages\""));
    }

    #[test]
    fn parses_responses_and_errors() {
        let ok = r#"{"content":[{"type":"thinking","thinking":""},{"type":"text","text":" ls -la \n"}],"stop_reason":"end_turn"}"#;
        assert_eq!(parse("anthropic", ok).unwrap(), "ls -la");
        let err = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
        assert_eq!(parse("anthropic", err).unwrap_err(), "invalid x-api-key");
        let oa = r#"{"choices":[{"message":{"content":"git status"}}]}"#;
        assert_eq!(parse("openai", oa).unwrap(), "git status");
        assert_eq!(
            clean_command("```bash\nfind . -name '*.rs'\n```"),
            "find . -name '*.rs'"
        );
    }
}
