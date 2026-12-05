//! Bloques de comando al estilo Warp, sin duplicar texto en memoria.
//!
//! El shell marca su ciclo con OSC 133 (`A` prompt, `B` empieza el comando,
//! `C` empieza la salida, `D;código` terminó). Nuestro bucle del PTY procesa
//! esas marcas en el punto exacto del flujo y deja una **marca invisible en
//! el propio grid**: un carácter de uso privado como «zero-width» en la
//! columna 0 de la línea del comando y de la última línea de salida. Las
//! marcas viajan con sus filas al hacer scroll, al pasar al historial o al
//! redimensionar, y desaparecen cuando la fila sale del historial. Así un
//! bloque cuesta unos pocos bytes (comando, código, duración), no su salida.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};

/// Primer carácter del área de uso privado del plano 15.
const MARK_BASE: u32 = 0xF_0000;
/// Ids distintos antes de repetir (dos marcas por id).
const ID_SPACE: u32 = 0x7FFF;
/// Bloques recordados por sesión.
const MAX_BLOCKS: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Línea (última) del comando.
    Command(u32),
    /// Última línea de la salida.
    End(u32),
}

impl Mark {
    fn to_char(self) -> char {
        let v = match self {
            Mark::Command(id) => MARK_BASE + id * 2,
            Mark::End(id) => MARK_BASE + id * 2 + 1,
        };
        char::from_u32(v).unwrap_or('\u{F0000}')
    }

    fn from_char(c: char) -> Option<Self> {
        let v = c as u32;
        if !(MARK_BASE..MARK_BASE + ID_SPACE * 2 + 2).contains(&v) {
            return None;
        }
        let off = v - MARK_BASE;
        Some(if off % 2 == 0 {
            Mark::Command(off / 2)
        } else {
            Mark::End(off / 2)
        })
    }
}

/// Marcas de una celda (normalmente ninguna).
pub fn marks_of(cell: &Cell) -> impl Iterator<Item = Mark> + '_ {
    cell.zerowidth()
        .unwrap_or(&[])
        .iter()
        .filter_map(|c| Mark::from_char(*c))
}

pub fn is_mark_char(c: char) -> bool {
    Mark::from_char(c).is_some()
}

#[derive(Clone, Debug)]
pub struct Block {
    pub id: u32,
    pub command: String,
    pub cwd: Option<PathBuf>,
    pub started: Instant,
    pub started_at: SystemTime,
    pub exit: Option<i32>,
    pub duration: Option<Duration>,
}

/// Bloques de una sesión (los más antiguos se olvidan).
#[derive(Default, Debug)]
pub struct BlockLog {
    pub blocks: VecDeque<Block>,
    next_id: u32,
    /// Bloques ya pasados al historial de comandos.
    pub archived: u64,
    pub finished: u64,
}

impl BlockLog {
    pub fn get(&self, id: u32) -> Option<&Block> {
        self.blocks.iter().rev().find(|b| b.id == id)
    }

    fn get_mut(&mut self, id: u32) -> Option<&mut Block> {
        self.blocks.iter_mut().rev().find(|b| b.id == id)
    }

    fn push(&mut self, command: String, cwd: Option<PathBuf>) -> u32 {
        let id = self.next_id;
        self.next_id = (self.next_id + 1) % ID_SPACE;
        if self.blocks.len() >= MAX_BLOCKS {
            self.blocks.pop_front();
        }
        self.blocks.push_back(Block {
            id,
            command,
            cwd,
            started: Instant::now(),
            started_at: SystemTime::now(),
            exit: None,
            duration: None,
        });
        id
    }

    /// Bloques terminados desde la última llamada (para el historial).
    pub fn take_finished(&mut self) -> Vec<Block> {
        let new = self.finished.saturating_sub(self.archived) as usize;
        self.archived = self.finished;
        self.blocks
            .iter()
            .rev()
            .filter(|b| b.exit.is_some())
            .take(new)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    }
}

/// Posición de la marca B, para recuperar el texto del comando.
#[derive(Clone, Copy, Debug)]
struct Pos {
    line: i32,
    col: usize,
    history: usize,
}

/// Máquina de estados del ciclo del prompt; vive en el hilo del PTY.
#[derive(Default)]
pub struct Tracker {
    command_start: Option<Pos>,
    running: Option<u32>,
    seen_prompt: bool,
}

/// Lo que el bucle del PTY le cuenta al tracker.
pub enum ShellEvent {
    PromptStart,
    CommandStart,
    OutputStart,
    CommandDone(i32),
}

/// Resultado para el informe de la sesión.
pub enum Outcome {
    None,
    Finished(i32),
}

impl Tracker {
    pub fn on_event<L: EventListener>(
        &mut self,
        term: &mut Term<L>,
        log: &mut BlockLog,
        cwd: Option<PathBuf>,
        ev: ShellEvent,
    ) -> Outcome {
        // En pantalla alternativa (vim, less, tmux…) no hay prompt que marcar.
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return Outcome::None;
        }
        let cursor = term.grid().cursor.point;
        match ev {
            ShellEvent::PromptStart => {}
            ShellEvent::CommandStart => {
                self.seen_prompt = true;
                self.command_start = Some(Pos {
                    line: cursor.line.0,
                    col: cursor.column.0,
                    history: term.grid().history_size(),
                });
            }
            ShellEvent::OutputStart => {
                if self.running.is_none() {
                    // La línea del comando es la anterior al cursor (tras el Enter).
                    let cmd_line = if cursor.column.0 == 0 {
                        cursor.line.0 - 1
                    } else {
                        cursor.line.0
                    };
                    self.start_block(term, log, cwd, cmd_line);
                }
            }
            ShellEvent::CommandDone(code) => {
                if !self.seen_prompt && self.command_start.is_none() && self.running.is_none() {
                    // Primer prompt: no hubo comando.
                    self.seen_prompt = true;
                    return Outcome::None;
                }
                self.seen_prompt = true;
                if self.running.is_none()
                    && let Some(b) = self.command_start
                {
                    // Shells sin marca C (PowerShell): el comando está en la línea de B.
                    let hist = term.grid().history_size();
                    let line = b.line - (hist - b.history.min(hist)) as i32;
                    if line >= -(hist as i32) {
                        let last = last_wrapped(term, line);
                        self.start_block(term, log, cwd, last);
                    }
                }
                self.command_start = None;
                // Sin bloque (Enter vacío, shell sin B) igual cuenta: sirve
                // para refrescar git tras cada comando.
                let Some(id) = self.running.take() else {
                    return Outcome::Finished(code);
                };
                let end_line = if cursor.column.0 == 0 {
                    cursor.line.0 - 1
                } else {
                    cursor.line.0
                };
                put_mark(term, end_line, Mark::End(id));
                if let Some(b) = log.get_mut(id) {
                    b.exit = Some(code);
                    b.duration = Some(b.started.elapsed());
                }
                log.finished += 1;
                self.command_start = None;
                return Outcome::Finished(code);
            }
        }
        Outcome::None
    }

    fn start_block<L: EventListener>(
        &mut self,
        term: &mut Term<L>,
        log: &mut BlockLog,
        cwd: Option<PathBuf>,
        cmd_line: i32,
    ) {
        let command = self.command_text(term, cmd_line);
        // Un Enter en un prompt vacío no es un bloque.
        if command.trim().is_empty() {
            self.command_start = None;
            return;
        }
        let id = log.push(command, cwd);
        put_mark(term, cmd_line, Mark::Command(id));
        self.running = Some(id);
    }

    /// Texto del comando: desde la columna de B hasta el final de las líneas
    /// envueltas que terminan en `last`.
    fn command_text<L: EventListener>(&self, term: &Term<L>, last: i32) -> String {
        let grid = term.grid();
        let top = -(grid.history_size() as i32);
        let mut first = last;
        while first > top && row_wraps(term, first - 1) {
            first -= 1;
        }
        let start = self.command_start.map(|b| {
            let shift = grid.history_size() as i32 - b.history.min(grid.history_size()) as i32;
            (b.line - shift, b.col)
        });
        let mut out = String::new();
        for line in first..=last {
            let col = match start {
                Some((l, c)) if l == line => c,
                _ => 0,
            };
            out.push_str(&line_text(term, line, col));
        }
        out.trim().to_string()
    }
}

fn row_wraps<L: EventListener>(term: &Term<L>, line: i32) -> bool {
    let grid = term.grid();
    let cols = grid.columns();
    cols > 0
        && grid[Line(line)][Column(cols - 1)]
            .flags
            .contains(Flags::WRAPLINE)
}

/// Última línea del grupo de líneas envueltas que empieza en `line`.
fn last_wrapped<L: EventListener>(term: &Term<L>, line: i32) -> i32 {
    let bottom = term.grid().screen_lines() as i32 - 1;
    let mut l = line;
    while l < bottom && row_wraps(term, l) {
        l += 1;
    }
    l
}

fn put_mark<L: EventListener>(term: &mut Term<L>, line: i32, mark: Mark) {
    let grid = term.grid_mut();
    let top = -(grid.history_size() as i32);
    let bottom = grid.screen_lines() as i32 - 1;
    if line < top || line > bottom || grid.columns() == 0 {
        return;
    }
    grid[Line(line)][Column(0)].push_zerowidth(mark.to_char());
}

/// Texto de una línea desde `from` (sin marcas, sin espacios finales).
pub fn line_text<L: EventListener>(term: &Term<L>, line: i32, from: usize) -> String {
    let grid = term.grid();
    let row = &grid[Line(line)];
    let mut s = String::new();
    for c in from..grid.columns() {
        let cell = &row[Column(c)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        s.push(cell.c);
        if let Some(zw) = cell.zerowidth() {
            s.extend(zw.iter().filter(|c| !is_mark_char(**c)));
        }
    }
    if !row_wraps(term, line) {
        let t = s.trim_end().len();
        s.truncate(t);
    }
    s
}

/// Texto desde `from` (línea, columna) hasta el cursor, sin incluirlo.
pub fn text_to_cursor<L: EventListener>(term: &Term<L>, from: (i32, usize)) -> String {
    let grid = term.grid();
    let cur = grid.cursor.point;
    let mut out = String::new();
    for line in from.0..=cur.line.0 {
        let start = if line == from.0 { from.1 } else { 0 };
        let end = if line == cur.line.0 {
            cur.column.0
        } else {
            grid.columns()
        };
        let row = &grid[Line(line)];
        for c in start..end.min(grid.columns()) {
            let cell = &row[Column(c)];
            if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                out.push(cell.c);
            }
        }
    }
    out
}

/// Busca las líneas de un bloque: (línea del comando, última línea de salida).
pub fn find_block<L: EventListener>(term: &Term<L>, id: u32) -> (Option<i32>, Option<i32>) {
    let grid = term.grid();
    let top = -(grid.history_size() as i32);
    let bottom = grid.screen_lines() as i32 - 1;
    let (mut cmd, mut end) = (None, None);
    for line in (top..=bottom).rev() {
        for m in marks_of(&grid[Line(line)][Column(0)]) {
            match m {
                Mark::End(i) if i == id => end = Some(line),
                Mark::Command(i) if i == id => cmd = Some(line),
                _ => {}
            }
        }
        if cmd.is_some() {
            break;
        }
    }
    (cmd, end)
}

/// Salida de un bloque como texto (las líneas envueltas se unen).
pub fn block_output<L: EventListener>(term: &Term<L>, id: u32) -> Option<String> {
    let (cmd, end) = find_block(term, id);
    let cmd = cmd?;
    let end = end.unwrap_or(term.grid().cursor.point.line.0 - 1);
    let mut out = String::new();
    for line in cmd + 1..=end {
        out.push_str(&line_text(term, line, 0));
        if !row_wraps(term, line) {
            out.push('\n');
        }
    }
    Some(out.trim_end_matches('\n').to_string())
}

/// Bloques visibles en orden (para navegar con el teclado): ids de abajo arriba.
pub fn block_ids<L: EventListener>(term: &Term<L>) -> Vec<u32> {
    let grid = term.grid();
    let top = -(grid.history_size() as i32);
    let bottom = grid.screen_lines() as i32 - 1;
    let mut out = Vec::new();
    for line in (top..=bottom).rev() {
        for m in marks_of(&grid[Line(line)][Column(0)]) {
            if let Mark::Command(id) = m {
                out.push(id);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Vista virtual: bloques plegados y filtro de búsqueda
// ---------------------------------------------------------------------------

/// Una fila de la vista: una línea del grid o el resumen de un bloque plegado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VRow {
    Line(i32),
    Folded { id: u32, hidden: usize },
}

pub struct ViewFilter<'a> {
    pub folded: &'a HashSet<u32>,
    /// Solo las líneas que contienen esto (en minúsculas).
    pub only: Option<&'a str>,
    /// Con `only`: filtrar solo la salida de este bloque (como el filtro de
    /// bloque de Warp); el resto se ve entero.
    pub block: Option<u32>,
}

impl ViewFilter<'_> {
    pub fn is_plain(&self) -> bool {
        self.folded.is_empty() && self.only.is_none()
    }
}

/// Filas de la vista desde abajo hacia arriba, como mucho `max`.
pub fn rows_from_bottom<L: EventListener>(
    term: &Term<L>,
    filter: &ViewFilter<'_>,
    max: usize,
) -> Vec<VRow> {
    let grid = term.grid();
    let top = -(grid.history_size() as i32);
    let bottom = grid.screen_lines() as i32 - 1;
    let mut out = Vec::with_capacity(max.min(4096));
    let mut hiding: Option<(u32, usize)> = None;
    let mut in_block = false;
    let mut line = bottom;
    while line >= top && out.len() < max {
        let marks: Vec<Mark> = marks_of(&grid[Line(line)][Column(0)]).collect();
        if let Some(b) = filter.block
            && marks.contains(&Mark::End(b))
        {
            in_block = true;
        }
        if let Some((id, hidden)) = hiding {
            if marks.contains(&Mark::Command(id)) {
                out.push(VRow::Folded { id, hidden });
                hiding = None;
                // La línea del comando se muestra (más abajo).
            } else {
                hiding = Some((id, hidden + 1));
                line -= 1;
                continue;
            }
        } else if filter.only.is_none()
            && let Some(id) = marks.iter().find_map(|m| match m {
                Mark::End(id) if filter.folded.contains(id) => Some(*id),
                _ => None,
            })
            && !marks.contains(&Mark::Command(id))
        {
            hiding = Some((id, 1));
            line -= 1;
            continue;
        }
        let is_header = marks.iter().any(|m| matches!(m, Mark::Command(_)));
        let keep = match (filter.only, filter.block) {
            (Some(q), Some(_)) => {
                !in_block || is_header || line_text(term, line, 0).to_lowercase().contains(q)
            }
            (Some(q), None) => line_text(term, line, 0).to_lowercase().contains(q),
            (None, _) => true,
        };
        if keep {
            out.push(VRow::Line(line));
        }
        if let Some(b) = filter.block
            && marks.contains(&Mark::Command(b))
        {
            in_block = false;
        }
        line -= 1;
    }
    if let Some((id, hidden)) = hiding
        && out.len() < max
    {
        out.push(VRow::Folded { id, hidden });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    struct Size(usize, usize);
    impl Dimensions for Size {
        fn total_lines(&self) -> usize {
            self.1
        }
        fn screen_lines(&self) -> usize {
            self.1
        }
        fn columns(&self) -> usize {
            self.0
        }
    }

    fn feed(term: &mut Term<VoidListener>, p: &mut Processor, s: &str) {
        p.advance(term, s.as_bytes());
    }

    #[test]
    fn marks_survive_scrolling_and_describe_blocks() {
        let mut term = Term::new(Config::default(), &Size(40, 5), VoidListener);
        let mut p = Processor::new();
        let mut t = Tracker::default();
        let mut log = BlockLog::default();

        // Primer prompt (D sin comando previo se ignora).
        t.on_event(&mut term, &mut log, None, ShellEvent::CommandDone(0));
        feed(&mut term, &mut p, "$ ");
        t.on_event(&mut term, &mut log, None, ShellEvent::CommandStart);
        feed(&mut term, &mut p, "ls -la\r\n");
        t.on_event(&mut term, &mut log, None, ShellEvent::OutputStart);
        feed(&mut term, &mut p, "uno\r\ndos\r\ntres\r\n");
        let out = t.on_event(&mut term, &mut log, None, ShellEvent::CommandDone(2));
        assert!(matches!(out, Outcome::Finished(2)));
        feed(&mut term, &mut p, "$ ");
        t.on_event(&mut term, &mut log, None, ShellEvent::CommandStart);
        // PowerShell: sin C.
        feed(&mut term, &mut p, "echo hola\r\nhola\r\n");
        t.on_event(&mut term, &mut log, None, ShellEvent::CommandDone(0));
        // Más salida para que todo pase al historial.
        feed(&mut term, &mut p, "$ \r\n\r\n\r\n\r\n\r\n");

        assert_eq!(log.blocks.len(), 2);
        assert_eq!(log.blocks[0].command, "ls -la");
        assert_eq!(log.blocks[0].exit, Some(2));
        assert_eq!(log.blocks[1].command, "echo hola");
        assert_eq!(block_output(&term, 0).unwrap(), "uno\ndos\ntres");
        assert_eq!(block_output(&term, 1).unwrap(), "hola");
        assert_eq!(block_ids(&term), vec![1, 0]);

        // Plegar el primero: «uno dos tres» se resumen en una fila.
        let folded: HashSet<u32> = [0].into();
        let rows = rows_from_bottom(
            &term,
            &ViewFilter {
                folded: &folded,
                only: None,
                block: None,
            },
            100,
        );
        assert!(rows.contains(&VRow::Folded { id: 0, hidden: 3 }));
        let none = HashSet::new();
        let only = rows_from_bottom(
            &term,
            &ViewFilter {
                folded: &none,
                only: Some("hola"),
                block: None,
            },
            100,
        );
        assert_eq!(only.len(), 2, "«echo hola» y «hola»");
        assert_eq!(log.take_finished().len(), 2);
        assert!(log.take_finished().is_empty());
    }
}
