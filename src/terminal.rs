//! Una sesión de terminal: PTY + emulador VT (`alacritty_terminal`).
//!
//! El PTY se lee en un hilo propio (el `EventLoop` de alacritty_terminal), que
//! actualiza el `Term` protegido por un `FairMutex` y avisa a la UI mediante
//! un `EventListener`. La UI solo bloquea el mutex para dibujar.
//!
//! El bucle del PTY ([`crate::pty`]) mira de pasada los bytes que llegan del
//! shell para detectar el directorio actual (OSC 7 y OSC 9;9) y el ciclo de
//! cada comando (OSC 133), con el que se construyen los bloques.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty;

pub use crate::pty::ShellReport;
use crate::pty::{Hooks, Msg, PtyLoop, PtySender, SharedBlocks, SharedReport};

/// Tamaño de la rejilla en celdas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub columns: usize,
    pub lines: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

/// Opciones para lanzar una sesión.
#[derive(Clone, Debug, Default)]
pub struct SessionOptions {
    /// Programa y argumentos. `None` usa el shell por defecto del sistema
    /// (`$SHELL` en Unix, PowerShell en Windows).
    pub shell: Option<(String, Vec<String>)>,
    /// Directorio inicial.
    pub working_directory: Option<PathBuf>,
    /// Líneas de historial. Cada celda ocupa ~24 bytes, así que es el
    /// principal factor de RAM por sesión (el grid crece bajo demanda).
    pub scrollback: usize,
    /// Enseñar a PowerShell a informar de su directorio (OSC 9;9).
    pub shell_integration: bool,
}

pub struct Session<L: EventListener> {
    pub term: Arc<FairMutex<Term<L>>>,
    sender: PtySender,
    size: GridSize,
    report: SharedReport,
    /// Bloques de la sesión. Orden de bloqueo: siempre `term` antes que
    /// `blocks` (el hilo del PTY los toma así).
    pub blocks: SharedBlocks,
    integrated: bool,
    start_dir: Option<PathBuf>,
    /// PID del shell (0 si no se pudo saber).
    pid: u32,
}

impl<L: EventListener + Clone + Send + 'static> Session<L> {
    pub fn spawn(
        opts: SessionOptions,
        size: GridSize,
        cell: (u16, u16),
        listener: L,
        id: u64,
    ) -> std::io::Result<Self> {
        let config = Config {
            scrolling_history: opts.scrollback,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener.clone())));

        let start_dir = opts.working_directory.clone().filter(|d| d.is_dir());
        let launch = crate::shell::launch(opts.shell.as_ref(), opts.shell_integration);
        let integrated = launch.integrated;
        let pty_opts = tty::Options {
            shell: launch.shell,
            working_directory: start_dir.clone(),
            drain_on_exit: true,
            env: launch.env.into_iter().collect(),
            #[cfg(windows)]
            escape_args: true,
        };
        let pty = tty::new(&pty_opts, window_size(size, cell), id)?;
        #[cfg(unix)]
        let pid = pty.child().id();
        #[cfg(windows)]
        let pid = pty.child_watcher().pid().map_or(0, |p| p.get());

        let report = SharedReport::default();
        let blocks = SharedBlocks::default();
        #[allow(unused_mut)]
        let mut hooks = Hooks::new(Arc::clone(&report), Arc::clone(&blocks), start_dir.clone());
        #[cfg(target_os = "linux")]
        {
            hooks.pid = pid;
        }

        let event_loop = PtyLoop::new(Arc::clone(&term), listener, pty, hooks)?;
        let sender = event_loop.channel();
        event_loop.spawn()?;

        Ok(Self {
            term,
            sender,
            size,
            report,
            blocks,
            integrated,
            start_dir,
            pid,
        })
    }
}

impl<L: EventListener> Session<L> {
    /// Envía bytes (teclado, pegado, respuestas) al proceso hijo.
    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.sender.send(Msg::Input(bytes.into()));
    }

    /// Redimensiona el emulador y notifica al PTY (SIGWINCH / ResizePseudoConsole).
    pub fn resize(&mut self, size: GridSize, cell: (u16, u16)) {
        if size == self.size || size.columns == 0 || size.lines == 0 {
            return;
        }
        self.size = size;
        self.term.lock().resize(size);
        self.sender.send(Msg::Resize(window_size(size, cell)));
    }

    /// Directorio actual del shell, lo mejor que se puede saber:
    /// `/proc` en Linux, si no lo último que el shell anunció (OSC 7 / 9;9),
    /// y si no el directorio con el que se lanzó.
    pub fn current_dir(&self) -> Option<PathBuf> {
        #[cfg(target_os = "linux")]
        if let Ok(p) = std::fs::read_link(format!("/proc/{}/cwd", self.pid)) {
            return Some(p);
        }
        if let Some(d) = self.report.lock().ok().and_then(|r| r.dir.clone()) {
            return Some(d);
        }
        self.start_dir.clone()
    }

    /// PID del shell, para medir la RAM de su árbol de procesos.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// ¿El shell avisará cuando esté listo (OSC 133)?
    pub fn integrated(&self) -> bool {
        self.integrated
    }

    /// Último código de salida y número de comandos terminados.
    pub fn report(&self) -> ShellReport {
        self.report.lock().map(|r| r.clone()).unwrap_or_default()
    }
}

impl<L: EventListener> Drop for Session<L> {
    fn drop(&mut self) {
        self.sender.send(Msg::Shutdown);
    }
}

fn window_size(size: GridSize, (cell_width, cell_height): (u16, u16)) -> WindowSize {
    WindowSize {
        num_lines: size.lines as u16,
        num_cols: size.columns as u16,
        cell_width,
        cell_height,
    }
}

/// Reenvía los eventos que el emulador produce y que la UI no necesita ver
/// (p. ej. respuestas a consultas del terminal) de vuelta al PTY.
pub fn pty_reply(event: &Event) -> Option<String> {
    match event {
        Event::PtyWrite(s) => Some(s.clone()),
        _ => None,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    #[derive(Clone)]
    struct Tx(mpsc::Sender<()>);
    impl EventListener for Tx {
        fn send_event(&self, event: Event) {
            if matches!(event, Event::Wakeup | Event::ChildExit(_) | Event::Exit) {
                let _ = self.0.send(());
            }
        }
    }

    fn screen_text<L: EventListener>(term: &Term<L>) -> String {
        let mut out = String::new();
        let mut last_line = None;
        for cell in term.renderable_content().display_iter {
            if last_line.is_some_and(|l| l != cell.point.line) {
                out.push('\n');
            }
            last_line = Some(cell.point.line);
            out.push(cell.c);
        }
        out
    }

    #[test]
    fn pty_runs_a_command_and_term_shows_output() {
        let (tx, rx) = mpsc::channel();
        let session = Session::spawn(
            SessionOptions {
                shell: Some((
                    "/bin/sh".into(),
                    vec!["-c".into(), "echo hola-warprust".into()],
                )),
                working_directory: None,
                scrollback: 1000,
                shell_integration: false,
            },
            GridSize {
                columns: 80,
                lines: 24,
            },
            (8, 16),
            Tx(tx),
            1,
        )
        .expect("spawn");

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let _ = rx.recv_timeout(Duration::from_millis(100));
            if screen_text(&session.term.lock()).contains("hola-warprust") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "la salida del comando no llegó al grid"
            );
        }
    }

    fn wait_for(rx: &mpsc::Receiver<()>, what: &str, mut ok: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ok() {
            let _ = rx.recv_timeout(Duration::from_millis(100));
            assert!(Instant::now() < deadline, "no llegó: {what}");
        }
    }

    /// Lanza un shell interactivo con la integración y comprueba los bloques.
    fn check_shell(path: &str) {
        if !std::path::Path::new(path).exists() {
            eprintln!("{path} no está instalado: se omite");
            return;
        }
        let (tx, rx) = mpsc::channel();
        let session = Session::spawn(
            SessionOptions {
                shell: Some((path.into(), vec![])),
                working_directory: Some(std::env::temp_dir()),
                scrollback: 1000,
                shell_integration: true,
            },
            GridSize {
                columns: 80,
                lines: 24,
            },
            (8, 16),
            Tx(tx),
            2,
        )
        .expect("spawn");
        let finished = |n: u64| session.report().commands >= n;
        session.write(b"echo hola-bloque\r".as_slice());
        wait_for(&rx, "echo", || finished(1));
        session.write(b"false\r".as_slice());
        wait_for(&rx, "false", || finished(2));

        // Mismo orden de bloqueo que el hilo del PTY: primero el terminal.
        let term = session.term.lock();
        let log = session.blocks.lock().unwrap();
        let cmds: Vec<_> = log
            .blocks
            .iter()
            .map(|b| (b.command.clone(), b.exit))
            .collect();
        assert_eq!(
            cmds,
            vec![
                ("echo hola-bloque".to_string(), Some(0)),
                ("false".to_string(), Some(1))
            ],
            "{path}"
        );
        assert_eq!(
            crate::blocks::block_output(&*term, log.blocks[0].id).as_deref(),
            Some("hola-bloque"),
            "{path}"
        );
        drop(log);
        drop(term);
        assert_eq!(session.report().last_exit, Some(1));
        assert_eq!(
            session.report().dir.map(|d| d.canonicalize().unwrap()),
            Some(std::env::temp_dir().canonicalize().unwrap()),
            "{path}: OSC 7"
        );
    }

    #[test]
    fn bash_integration_builds_blocks() {
        check_shell("/bin/bash");
    }

    #[test]
    fn zsh_integration_builds_blocks() {
        check_shell("/usr/bin/zsh");
    }

    #[test]
    fn fish_integration_builds_blocks() {
        check_shell("/usr/bin/fish");
    }
}
