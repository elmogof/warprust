//! Fase 4: extras opcionales, todos desactivados por defecto.
//!
//! Con un extra desactivado no se crea nada: ni hilos, ni procesos, ni
//! memoria. Activados, solo trabajan cuando se abren (Docker, puertos, IA)
//! o se piden (autocompletado, flujos de trabajo). Se apoyan en programas
//! que ya existen en el sistema (`docker`, `netstat`/`lsof`, `curl`) en
//! lugar de enlazar clientes HTTP o runtimes asíncronos: el binario no crece.

pub mod ai;
pub mod complete;
pub mod docker;
pub mod ports;
pub mod workflows;

use std::process::{Command, Stdio};

use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Extras {
    /// Contenedores de Docker (usa el programa `docker`).
    pub docker: bool,
    /// Puertos en escucha y su proceso.
    pub ports: bool,
    /// Autocompletado de comandos, flags, rutas y scripts de npm (Ctrl+Espacio).
    pub completion: bool,
    /// Comandos guardados con parámetros (`workflows.toml` y `warprust.toml`).
    pub workflows: bool,
    /// IA mediante un proveedor externo (ver `[extras.ai]`).
    pub ai: ai::AiConfig,
}

/// Lo que termina en un hilo de fondo y vuelve a la interfaz.
#[derive(Debug)]
pub enum Done {
    Ports(Result<Vec<ports::Port>, String>),
    Docker(Result<Vec<docker::Container>, String>),
    /// Resultado de una orden (parar, reiniciar, terminar un proceso…).
    Message(String),
    Ai(ai::Ask, Result<String, String>),
}

/// Ejecuta un programa y devuelve su salida estándar. En Windows sin abrir
/// una ventana de consola.
pub fn output(program: &str, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar «{program}»: {e}"))?;
    if let Some(input) = stdin
        && let Some(mut w) = child.stdin.take()
    {
        use std::io::Write;
        w.write_all(input.as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("«{program}» terminó con {}", out.status)
        } else {
            err.lines().next().unwrap_or_default().to_string()
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Lanza `job` en un hilo corto con pila pequeña y entrega el resultado.
pub fn background(
    job: impl FnOnce() -> Done + Send + 'static,
    deliver: impl FnOnce(Done) + Send + 'static,
) {
    let _ = std::thread::Builder::new()
        .name("warprust-extra".into())
        .stack_size(256 * 1024)
        .spawn(move || deliver(job()));
}
