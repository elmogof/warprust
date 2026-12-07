//! warprust: terminal ligera inspirada en Warp.
//!
//! Uso: `warprust [--cwd <dir>] [--no-restore] [-e <programa> [args...]]`

// En Windows, no abrir una consola extra al lanzar la app en release.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod blocks;
mod commands;
mod config;
mod context;
mod explorer;
mod extras;
mod font;
mod git;
mod history;
mod icons;
mod input;
mod launch;
mod layout;
mod palette;
mod picker;
mod procmem;
mod pty;
mod renderer;
mod shell;
mod terminal;
mod theme;
mod ui;
mod workspace;

use std::path::PathBuf;

use app::Cli;

const USAGE: &str = "Uso: warprust [--cwd <dir>] [--no-restore] [-e <programa> [args...]]

  --cwd, -d <dir>   abre una pestaña en ese directorio
  -e <programa>     abre una pestaña con ese programa en lugar del shell
  --no-restore      no restaura ni guarda la sesión (grupos, pestañas, paneles)";

fn main() {
    let cli = match parse_args(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(msg) => {
            eprintln!("{msg}\n\n{USAGE}");
            std::process::exit(2);
        }
    };

    alacritty_terminal::tty::setup_env();

    if let Err(err) = app::App::run(cli) {
        eprintln!("warprust: {err}");
        std::process::exit(1);
    }
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Cli, String> {
    let mut cli = Cli::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--cwd" | "-d" => {
                let dir = args.next().ok_or("falta el directorio tras --cwd")?;
                cli.cwd = Some(PathBuf::from(dir));
            }
            "-e" | "--command" => {
                let prog = args.next().ok_or("falta el programa tras -e")?;
                cli.program = std::iter::once(prog).chain(args.by_ref()).collect();
            }
            "--no-restore" => cli.no_restore = true,
            "-h" | "--help" => return Err("warprust — terminal ligera".into()),
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    Ok(cli)
}
