//! warprust: terminal ligera inspirada en Warp.
//!
//! Uso: `warprust [--cwd <dir>] [-e <programa> [args...]]`

// En Windows, no abrir una consola extra al lanzar la app en release.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod font;
mod input;
mod palette;
mod renderer;
mod terminal;

use std::path::PathBuf;

use terminal::SessionOptions;

fn main() {
    let options = match parse_args(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(msg) => {
            eprintln!("{msg}\n\nUso: warprust [--cwd <dir>] [-e <programa> [args...]]");
            std::process::exit(2);
        }
    };

    alacritty_terminal::tty::setup_env();

    if let Err(err) = app::App::run(options) {
        eprintln!("warprust: {err}");
        std::process::exit(1);
    }
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<SessionOptions, String> {
    let mut opts = SessionOptions::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--cwd" | "-d" => {
                let dir = args.next().ok_or("falta el directorio tras --cwd")?;
                opts.working_directory = Some(PathBuf::from(dir));
            }
            "-e" | "--command" => {
                let prog = args.next().ok_or("falta el programa tras -e")?;
                opts.shell = Some((prog, args.by_ref().collect()));
            }
            "-h" | "--help" => return Err("warprust — terminal ligera".into()),
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    Ok(opts)
}
