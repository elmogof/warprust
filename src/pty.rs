//! Bucle de E/S del PTY.
//!
//! Adaptado de `alacritty_terminal::event_loop` (alacritty_terminal 0.26,
//! Apache-2.0, © The Alacritty Project). Cambios respecto al original:
//!
//! * Antes de pasar los bytes al parser se buscan las secuencias OSC que nos
//!   interesan (directorio, OSC 133). El trozo se parte justo en el final de
//!   cada una para que el [`Tracker`] de bloques vea el cursor en su sitio
//!   exacto y deje su marca en el grid.
//! * El búfer de lectura es de 64 KiB en el montón en lugar de 1 MiB en la
//!   pila del hilo: con muchos paneles abiertos la diferencia se nota.
//! * Sin grabación para ref-tests ni genéricos que no usamos.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;
use alacritty_terminal::tty::{self, EventedPty, EventedReadWrite};
use alacritty_terminal::vte::ansi;
use polling::{Event as PollingEvent, Events, PollMode, Poller};

use crate::blocks::{BlockLog, Outcome, ShellEvent, Tracker};

/// Bytes por lectura.
const READ_BUFFER_SIZE: usize = 0x1_0000;
// Claves de `polling` que usa `tty::Pty` (privadas en alacritty_terminal).
#[cfg(unix)]
const PTY_READ_WRITE_TOKEN: usize = 0;
#[cfg(unix)]
const PTY_CHILD_EVENT_TOKEN: usize = 1;
#[cfg(windows)]
const PTY_READ_WRITE_TOKEN: usize = 2;
#[cfg(windows)]
const PTY_CHILD_EVENT_TOKEN: usize = 1;

/// Máximo de bytes procesados con el terminal bloqueado.
const MAX_LOCKED_READ: usize = u16::MAX as usize;

/// Lo que el shell anuncia por secuencias OSC, compartido con la UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellReport {
    /// Directorio (OSC 7 / OSC 9;9).
    pub dir: Option<PathBuf>,
    /// Código de salida del último comando (OSC 133;D).
    pub last_exit: Option<i32>,
    /// Cuántos comandos han terminado: sirve para saber si hay que refrescar git.
    pub commands: u64,
    /// Hay un comando en marcha (entre C/B y D).
    pub busy: bool,
    /// El shell ya mostró su primer prompt (marca B).
    pub ready: bool,
    /// Dónde empieza lo que el usuario escribe (línea, columna, tamaño del
    /// historial en ese momento), mientras está en el prompt.
    pub input_start: Option<(i32, usize, usize)>,
}

pub type SharedReport = Arc<Mutex<ShellReport>>;
pub type SharedBlocks = Arc<Mutex<BlockLog>>;

#[derive(Debug)]
pub enum Msg {
    Input(Cow<'static, [u8]>),
    Shutdown,
    Resize(WindowSize),
}

#[derive(Clone)]
pub struct PtySender {
    sender: Sender<Msg>,
    poller: Arc<Poller>,
}

impl PtySender {
    pub fn send(&self, msg: Msg) {
        if self.sender.send(msg).is_ok() {
            let _ = self.poller.notify();
        }
    }
}

/// Estado que el bucle mantiene para los bloques y el informe.
pub struct Hooks {
    pub report: SharedReport,
    pub blocks: SharedBlocks,
    pub start_dir: Option<PathBuf>,
    #[cfg(target_os = "linux")]
    pub pid: u32,
    scanner: OscScanner,
    tracker: Tracker,
}

impl Hooks {
    pub fn new(report: SharedReport, blocks: SharedBlocks, start_dir: Option<PathBuf>) -> Self {
        Self {
            report,
            blocks,
            start_dir,
            #[cfg(target_os = "linux")]
            pid: 0,
            scanner: OscScanner::default(),
            tracker: Tracker::default(),
        }
    }

    fn cwd(&self) -> Option<PathBuf> {
        #[cfg(target_os = "linux")]
        if let Ok(p) = std::fs::read_link(format!("/proc/{}/cwd", self.pid)) {
            return Some(p);
        }
        self.report
            .lock()
            .ok()
            .and_then(|r| r.dir.clone())
            .or_else(|| self.start_dir.clone())
    }

    /// Procesa un trozo: lo pasa al parser partido por las OSC que nos importan.
    fn advance<L: EventListener>(
        &mut self,
        parser: &mut ansi::Processor,
        term: &mut Term<L>,
        bytes: &[u8],
    ) {
        let mut found = Vec::new();
        self.scanner
            .feed(bytes, &mut |end, osc| found.push((end, osc)));
        let mut last = 0;
        for (end, osc) in found {
            parser.advance(term, &bytes[last..end]);
            last = end;
            self.handle(term, osc);
        }
        parser.advance(term, &bytes[last..]);
    }

    fn handle<L: EventListener>(&mut self, term: &mut Term<L>, osc: Osc) {
        let ev = match osc {
            Osc::Dir(d) => {
                if let Ok(mut r) = self.report.lock() {
                    r.dir = Some(d);
                }
                return;
            }
            Osc::PromptStart => ShellEvent::PromptStart,
            Osc::CommandStart => ShellEvent::CommandStart,
            Osc::OutputStart => ShellEvent::OutputStart,
            Osc::CommandDone(c) => ShellEvent::CommandDone(c),
        };
        let starts = matches!(ev, ShellEvent::OutputStart);
        let input = match ev {
            ShellEvent::CommandStart => {
                let c = term.grid().cursor.point;
                Some(Some((c.line.0, c.column.0, term.grid().history_size())))
            }
            ShellEvent::OutputStart | ShellEvent::CommandDone(_) => Some(None),
            ShellEvent::PromptStart => None,
        };
        // Con B el prompt ya está dibujado y el shell lee del teclado.
        let ready = matches!(ev, ShellEvent::CommandStart);
        let cwd = self.cwd();
        let outcome = match self.blocks.lock() {
            Ok(mut log) => self.tracker.on_event(term, &mut log, cwd, ev),
            Err(_) => return,
        };
        if let Ok(mut r) = self.report.lock() {
            r.ready |= ready;
            if let Some(i) = input {
                r.input_start = i;
            }
            if starts {
                r.busy = true;
            }
            if let Outcome::Finished(code) = outcome {
                r.last_exit = Some(code);
                r.commands += 1;
                r.busy = false;
            }
        }
    }
}

pub struct PtyLoop<L: EventListener> {
    poll: Arc<Poller>,
    pty: tty::Pty,
    rx: PeekableReceiver<Msg>,
    tx: Sender<Msg>,
    terminal: Arc<FairMutex<Term<L>>>,
    event_proxy: L,
    hooks: Hooks,
}

impl<L: EventListener + Send + 'static> PtyLoop<L> {
    pub fn new(
        terminal: Arc<FairMutex<Term<L>>>,
        event_proxy: L,
        pty: tty::Pty,
        hooks: Hooks,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        Ok(Self {
            poll: Poller::new()?.into(),
            pty,
            tx,
            rx: PeekableReceiver::new(rx),
            terminal,
            event_proxy,
            hooks,
        })
    }

    pub fn channel(&self) -> PtySender {
        PtySender {
            sender: self.tx.clone(),
            poller: self.poll.clone(),
        }
    }

    fn drain_recv_channel(&mut self, state: &mut State) -> bool {
        while let Some(msg) = self.rx.recv() {
            match msg {
                Msg::Input(input) => state.write_list.push_back(input),
                Msg::Resize(size) => self.pty.on_resize(size),
                Msg::Shutdown => return false,
            }
        }
        true
    }

    fn pty_read(&mut self, state: &mut State, buf: &mut [u8]) -> io::Result<()> {
        let mut unprocessed = 0;
        let mut processed = 0;

        let _lease = Some(self.terminal.lease());
        let mut terminal = None;

        loop {
            match self.pty.reader().read(&mut buf[unprocessed..]) {
                Ok(0) if unprocessed == 0 => break,
                Ok(got) => unprocessed += got,
                Err(err) => match err.kind() {
                    ErrorKind::Interrupted | ErrorKind::WouldBlock => {
                        if unprocessed == 0 {
                            break;
                        }
                    }
                    _ => return Err(err),
                },
            }

            let terminal = match &mut terminal {
                Some(t) => t,
                None => terminal.insert(match self.terminal.try_lock_unfair() {
                    None if unprocessed >= buf.len() => self.terminal.lock_unfair(),
                    None => continue,
                    Some(t) => t,
                }),
            };

            self.hooks
                .advance(&mut state.parser, &mut **terminal, &buf[..unprocessed]);

            processed += unprocessed;
            unprocessed = 0;
            if processed >= MAX_LOCKED_READ {
                break;
            }
        }

        if state.parser.sync_bytes_count() < processed && processed > 0 {
            self.event_proxy.send_event(Event::Wakeup);
        }
        Ok(())
    }

    fn pty_write(&mut self, state: &mut State) -> io::Result<()> {
        state.ensure_next();
        'write_many: while let Some(mut current) = state.writing.take() {
            loop {
                match self.pty.writer().write(current.remaining_bytes()) {
                    Ok(0) => {
                        state.writing = Some(current);
                        break 'write_many;
                    }
                    Ok(n) => {
                        current.written += n;
                        if current.written >= current.source.len() {
                            state.goto_next();
                            break;
                        }
                    }
                    Err(err) => {
                        state.writing = Some(current);
                        match err.kind() {
                            ErrorKind::Interrupted | ErrorKind::WouldBlock => break 'write_many,
                            _ => return Err(err),
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn spawn(mut self) -> io::Result<JoinHandle<()>> {
        std::thread::Builder::new()
            .name("PTY".into())
            // El búfer está en el montón: basta una pila pequeña.
            .stack_size(256 * 1024)
            .spawn(move || self.run())
    }

    fn run(&mut self) {
        let mut state = State::default();
        let mut buf = vec![0u8; READ_BUFFER_SIZE];
        let mode = PollMode::Level;
        let mut interest = PollingEvent::readable(0);

        // SAFETY: el PTY vive tanto como el bucle y se desregistra al salir.
        if unsafe { self.pty.register(&self.poll, interest, mode) }.is_err() {
            return;
        }
        let mut events = Events::with_capacity(NonZeroUsize::new(64).unwrap());

        'event_loop: loop {
            let handler = state.parser.sync_timeout();
            let timeout = handler
                .sync_timeout()
                .map(|st| st.saturating_duration_since(Instant::now()));

            events.clear();
            if let Err(err) = self.poll.wait(&mut events, timeout) {
                match err.kind() {
                    ErrorKind::Interrupted => continue,
                    _ => break 'event_loop,
                }
            }

            if events.is_empty() && self.rx.peek().is_none() {
                state.parser.stop_sync(&mut *self.terminal.lock());
                self.event_proxy.send_event(Event::Wakeup);
                continue;
            }

            if !self.drain_recv_channel(&mut state) {
                break;
            }

            for event in events.iter() {
                match event.key {
                    PTY_CHILD_EVENT_TOKEN => {
                        if let Some(tty::ChildEvent::Exited(status)) = self.pty.next_child_event() {
                            if let Some(status) = status {
                                self.event_proxy.send_event(Event::ChildExit(status));
                            }
                            let _ = self.pty_read(&mut state, &mut buf);
                            self.terminal.lock().exit();
                            self.event_proxy.send_event(Event::Wakeup);
                            break 'event_loop;
                        }
                    }
                    PTY_READ_WRITE_TOKEN => {
                        if event.is_interrupt() {
                            continue;
                        }
                        if event.readable
                            && let Err(err) = self.pty_read(&mut state, &mut buf)
                        {
                            // En Linux un `read` puede fallar con EIO cuando el
                            // hijo cuelga: llegará el evento `Exited`.
                            #[cfg(target_os = "linux")]
                            if err.raw_os_error() == Some(5) {
                                continue;
                            }
                            let _ = err;
                            break 'event_loop;
                        }
                        if event.writable && self.pty_write(&mut state).is_err() {
                            break 'event_loop;
                        }
                    }
                    _ => {}
                }
            }

            let needs_write = state.writing.is_some() || !state.write_list.is_empty();
            if needs_write != interest.writable {
                interest.writable = needs_write;
                if self.pty.reregister(&self.poll, interest, mode).is_err() {
                    break;
                }
            }
        }
        let _ = self.pty.deregister(&self.poll);
    }
}

struct Writing {
    source: Cow<'static, [u8]>,
    written: usize,
}

impl Writing {
    fn remaining_bytes(&self) -> &[u8] {
        &self.source[self.written..]
    }
}

#[derive(Default)]
struct State {
    write_list: VecDeque<Cow<'static, [u8]>>,
    writing: Option<Writing>,
    parser: ansi::Processor,
}

impl State {
    fn ensure_next(&mut self) {
        if self.writing.is_none() {
            self.goto_next();
        }
    }

    fn goto_next(&mut self) {
        self.writing = self
            .write_list
            .pop_front()
            .map(|source| Writing { source, written: 0 });
    }
}

struct PeekableReceiver<T> {
    rx: Receiver<T>,
    peeked: Option<T>,
}

impl<T> PeekableReceiver<T> {
    fn new(rx: Receiver<T>) -> Self {
        Self { rx, peeked: None }
    }

    fn peek(&mut self) -> Option<&T> {
        if self.peeked.is_none() {
            self.peeked = self.rx.try_recv().ok();
        }
        self.peeked.as_ref()
    }

    fn recv(&mut self) -> Option<T> {
        if self.peeked.is_some() {
            return self.peeked.take();
        }
        match self.rx.try_recv() {
            // La UI soltó la sesión sin Shutdown: se termina igual.
            Err(TryRecvError::Disconnected) => None,
            res => res.ok(),
        }
    }
}

// ---------------------------------------------------------------------------
// Secuencias OSC
// ---------------------------------------------------------------------------

/// Autómata mínimo para secuencias OSC. Solo guarda bytes mientras está
/// dentro de una OSC (y como mucho `MAX_OSC`), así que no cuesta memoria.
#[derive(Default)]
pub struct OscScanner {
    state: ScanState,
    buf: Vec<u8>,
}

#[derive(Default, PartialEq, Eq)]
enum ScanState {
    #[default]
    Ground,
    Esc,
    Osc,
    OscEsc,
}

const MAX_OSC: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub enum Osc {
    Dir(PathBuf),
    PromptStart,
    CommandStart,
    OutputStart,
    CommandDone(i32),
}

impl OscScanner {
    /// Procesa un trozo de salida y avisa de cada secuencia reconocida con
    /// el desplazamiento justo después de su terminador.
    pub fn feed(&mut self, bytes: &[u8], on: &mut impl FnMut(usize, Osc)) {
        for (i, &b) in bytes.iter().enumerate() {
            self.state = match (&self.state, b) {
                (ScanState::Ground, 0x1b) => ScanState::Esc,
                (ScanState::Ground, _) => ScanState::Ground,
                (ScanState::Esc, b']') => {
                    self.buf.clear();
                    ScanState::Osc
                }
                (ScanState::Esc, 0x1b) => ScanState::Esc,
                (ScanState::Esc, _) => ScanState::Ground,
                (ScanState::Osc, 0x07) => {
                    if let Some(ev) = self.dispatch() {
                        on(i + 1, ev);
                    }
                    ScanState::Ground
                }
                (ScanState::Osc, 0x1b) => ScanState::OscEsc,
                (ScanState::Osc, _) => {
                    if self.buf.len() < MAX_OSC {
                        self.buf.push(b);
                    }
                    ScanState::Osc
                }
                (ScanState::OscEsc, b'\\') => {
                    if let Some(ev) = self.dispatch() {
                        on(i + 1, ev);
                    }
                    ScanState::Ground
                }
                (ScanState::OscEsc, b']') => {
                    self.buf.clear();
                    ScanState::Osc
                }
                (ScanState::OscEsc, _) => ScanState::Ground,
            };
            if self.state == ScanState::Ground && self.buf.capacity() > 256 {
                self.buf = Vec::new();
            }
        }
    }

    fn dispatch(&mut self) -> Option<Osc> {
        let text = std::str::from_utf8(&self.buf).ok()?;
        if let Some(url) = text.strip_prefix("7;") {
            // file://host/ruta, con la ruta codificada en porcentaje.
            let rest = url.strip_prefix("file://")?;
            let path = &rest[rest.find('/')?..];
            let path = percent_decode(path);
            return Some(Osc::Dir(PathBuf::from(windows_drive_fix(&path))));
        }
        if let Some(path) = text.strip_prefix("9;9;") {
            let path = path.trim().trim_matches('"');
            return (!path.is_empty()).then(|| Osc::Dir(PathBuf::from(path)));
        }
        let rest = text.strip_prefix("133;")?;
        let (kind, args) = rest.split_at(rest.len().min(1));
        match kind {
            "A" => Some(Osc::PromptStart),
            "B" => Some(Osc::CommandStart),
            "C" => Some(Osc::OutputStart),
            // `133;D` o `133;D;código[;...]`
            "D" => Some(Osc::CommandDone(
                args.trim_start_matches(';')
                    .split(';')
                    .next()
                    .and_then(|c| c.trim().parse().ok())
                    .unwrap_or(0),
            )),
            _ => None,
        }
    }
}

/// `/C:/Users` → `C:/Users` (OSC 7 en Windows).
fn windows_drive_fix(path: &str) -> &str {
    let b = path.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        &path[1..]
    } else {
        path
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_osc_with_offsets_across_chunks() {
        let mut s = OscScanner::default();
        let mut feed = |bytes: &[u8]| {
            let mut out = Vec::new();
            s.feed(bytes, &mut |at, ev| out.push((at, ev)));
            out
        };
        assert_eq!(feed(b"hola \x1b]7;file://pc/home/m%C3%A1x/tienda"), vec![]);
        assert_eq!(
            feed(b"\x07$ "),
            vec![(1, Osc::Dir(PathBuf::from("/home/máx/tienda")))]
        );
        assert_eq!(
            feed(b"\x1b]133;D;1\x1b\\\x1b]9;9;\"C:\\Users\\Max\"\x1b\\PS> "),
            vec![
                (11, Osc::CommandDone(1)),
                (33, Osc::Dir(PathBuf::from("C:\\Users\\Max")))
            ]
        );
        assert_eq!(
            feed(b"\x1b]0;titulo\x07\x1b]133;D\x07"),
            vec![(19, Osc::CommandDone(0))]
        );
        assert_eq!(
            feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07"),
            vec![
                (8, Osc::PromptStart),
                (18, Osc::CommandStart),
                (30, Osc::OutputStart)
            ]
        );
        assert_eq!(
            feed(b"\x1b]7;file://pc/C:/dev\x07"),
            vec![(21, Osc::Dir(PathBuf::from("C:/dev")))]
        );
    }
}
