//! Una sesión de terminal: PTY + emulador VT (`alacritty_terminal`).
//!
//! El PTY se lee en un hilo propio (el `EventLoop` de alacritty_terminal), que
//! actualiza el `Term` protegido por un `FairMutex` y avisa a la UI mediante
//! un `EventListener`. La UI solo bloquea el mutex para dibujar.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty;

/// Líneas de historial por sesión. Cada celda ocupa ~24 bytes, así que es el
/// principal factor de RAM: 5 000 líneas x 120 columnas ≈ 14 MB en el peor caso
/// (el grid crece bajo demanda, una sesión vacía ocupa mucho menos).
pub const SCROLLBACK_LINES: usize = 5_000;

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
}

pub struct Session<L: EventListener> {
    pub term: Arc<FairMutex<Term<L>>>,
    sender: EventLoopSender,
    size: GridSize,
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
            scrolling_history: SCROLLBACK_LINES,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener.clone())));

        let pty_opts = tty::Options {
            shell: opts.shell.map(|(prog, args)| tty::Shell::new(prog, args)),
            working_directory: opts.working_directory,
            drain_on_exit: true,
            env: Default::default(),
            #[cfg(windows)]
            escape_args: true,
        };
        let pty = tty::new(&pty_opts, window_size(size, cell), id)?;

        let event_loop = EventLoop::new(Arc::clone(&term), listener, pty, true, false)?;
        let sender = event_loop.channel();
        event_loop.spawn();

        Ok(Self { term, sender, size })
    }
}

impl<L: EventListener> Session<L> {
    /// Envía bytes (teclado, pegado, respuestas) al proceso hijo.
    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let _ = self.sender.send(Msg::Input(bytes.into()));
    }

    /// Redimensiona el emulador y notifica al PTY (SIGWINCH / ResizePseudoConsole).
    pub fn resize(&mut self, size: GridSize, cell: (u16, u16)) {
        if size == self.size || size.columns == 0 || size.lines == 0 {
            return;
        }
        self.size = size;
        self.term.lock().resize(size);
        let _ = self.sender.send(Msg::Resize(window_size(size, cell)));
    }
}

impl<L: EventListener> Drop for Session<L> {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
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
}
