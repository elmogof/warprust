//! Renderizado por CPU sobre un framebuffer `u32` (0x00RRGGBB).
//!
//! Por qué CPU y no GPU: un contexto wgpu/OpenGL reserva decenas de MB
//! (driver, swapchain, atlas de texturas). Para una rejilla de texto,
//! rasterizar con glifos en caché y copiar al framebuffer es suficientemente
//! rápido y mantiene la huella de memoria mínima. La interfaz `draw` está
//! aislada para poder añadir un backend GPU opcional más adelante.
//!
//! Todo se dibuja dentro de un rectángulo de recorte (`clip`), de modo que
//! cada panel, la barra lateral y las pestañas comparten el mismo framebuffer
//! y la misma caché de glifos.

use std::collections::HashSet;
use std::time::Duration;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};

use crate::blocks::{self, Block, BlockLog, Mark, VRow, ViewFilter};
use crate::font::FontCache;
use crate::layout::Rect;
use crate::palette::Palette;
use crate::theme::mix;

pub struct Frame<'a> {
    pub pixels: &'a mut [u32],
    pub width: u32,
    pub height: u32,
    clip: Rect,
}

impl<'a> Frame<'a> {
    pub fn new(pixels: &'a mut [u32], width: u32, height: u32) -> Self {
        Self {
            pixels,
            width,
            height,
            clip: Rect::new(0, 0, width, height),
        }
    }

    /// Limita el dibujo a `r` (intersecado con el framebuffer).
    pub fn set_clip(&mut self, r: Rect) {
        let x0 = r.x.clamp(0, self.width as i32);
        let y0 = r.y.clamp(0, self.height as i32);
        let x1 = r.right().clamp(x0, self.width as i32);
        let y1 = r.bottom().clamp(y0, self.height as i32);
        self.clip = Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
    }

    pub fn reset_clip(&mut self) {
        self.clip = Rect::new(0, 0, self.width, self.height);
    }

    pub fn fill(&mut self, r: Rect, color: u32) {
        self.fill_rect(r.x, r.y, r.w, r.h, color);
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: u32, h: u32, color: u32) {
        let c = self.clip;
        let x0 = x.max(c.x);
        let y0 = y.max(c.y);
        let x1 = (x + w as i32).min(c.right());
        let y1 = (y + h as i32).min(c.bottom());
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for row in y0..y1 {
            let start = (row as u32 * self.width) as usize;
            self.pixels[start + x0 as usize..start + x1 as usize].fill(color);
        }
    }

    /// Contorno de 1 px de grosor `t`.
    pub fn outline(&mut self, r: Rect, t: u32, color: u32) {
        self.fill_rect(r.x, r.y, r.w, t, color);
        self.fill_rect(r.x, r.bottom() - t as i32, r.w, t, color);
        self.fill_rect(r.x, r.y, t, r.h, color);
        self.fill_rect(r.right() - t as i32, r.y, t, r.h, color);
    }

    /// Mezcla `color` sobre lo que ya hay, con opacidad `alpha` (0..=255).
    pub fn tint_rect(&mut self, x: i32, y: i32, w: u32, h: u32, color: u32, alpha: u32) {
        let c = self.clip;
        let x0 = x.max(c.x);
        let y0 = y.max(c.y);
        let x1 = (x + w as i32).min(c.right());
        let y1 = (y + h as i32).min(c.bottom());
        for row in y0..y1 {
            let start = (row as u32 * self.width) as usize;
            for px in &mut self.pixels[start + x0 as usize..start + x1.max(x0) as usize] {
                *px = mix(*px, color, alpha);
            }
        }
    }

    /// Mezcla un mapa alfa (glifo) con color `fg` sobre lo que ya hay.
    fn blend_mask(&mut self, x: i32, y: i32, w: usize, h: usize, mask: &[u8], fg: u32) {
        let c = self.clip;
        for gy in 0..h {
            let py = y + gy as i32;
            if py < c.y || py >= c.bottom() {
                continue;
            }
            for gx in 0..w {
                let px = x + gx as i32;
                if px < c.x || px >= c.right() {
                    continue;
                }
                let a = mask[gy * w + gx] as u32;
                if a == 0 {
                    continue;
                }
                let idx = (py as u32 * self.width + px as u32) as usize;
                self.pixels[idx] = if a == 255 {
                    fg
                } else {
                    mix(self.pixels[idx], fg, a)
                };
            }
        }
    }

    /// Dibuja un carácter en la celda cuya esquina superior izquierda es (x, y).
    pub fn glyph(&mut self, font: &mut FontCache, x: i32, y: i32, c: char, bold: bool, fg: u32) {
        let baseline = font.baseline;
        let glyph = font.glyph(c, bold);
        let m = glyph.metrics;
        let gx = x + m.xmin;
        let gy = y + baseline - m.height as i32 - m.ymin;
        self.blend_mask(gx, gy, m.width, m.height, &glyph.bitmap, fg);
    }

    /// Texto en una línea, recortado a `max_w` píxeles con «…». Devuelve el ancho usado.
    pub fn text(
        &mut self,
        font: &mut FontCache,
        x: i32,
        y: i32,
        text: &str,
        fg: u32,
        max_w: u32,
    ) -> u32 {
        let cw = font.cell_width;
        let max_cells = (max_w / cw) as usize;
        if max_cells == 0 {
            return 0;
        }
        let count = text.chars().count();
        let mut cx = x;
        for (i, c) in text.chars().enumerate() {
            if count > max_cells && i + 1 == max_cells {
                self.glyph(font, cx, y, '…', false, fg);
                cx += cw as i32;
                break;
            }
            if c != ' ' {
                self.glyph(font, cx, y, c, false, fg);
            }
            cx += cw as i32;
        }
        (cx - x) as u32
    }
}

/// Colores de la decoración de bloques.
pub struct BlockStyle {
    pub ok: u32,
    pub err: u32,
    pub running: u32,
    pub muted: u32,
    pub accent: u32,
    pub find: u32,
    pub separator: u32,
}

/// Cómo se ve un panel: bloques plegados, filtro, bloque seleccionado.
pub struct PaneView<'a> {
    pub folded: &'a HashSet<u32>,
    /// Filtro de búsqueda en minúsculas.
    pub query: Option<&'a str>,
    pub selected: Option<u32>,
    /// Desplazamiento (en filas) de la vista virtual.
    pub scroll: usize,
    pub log: Option<&'a BlockLog>,
    pub style: &'a BlockStyle,
    /// Texto seleccionado con el ratón.
    pub selection: Option<alacritty_terminal::selection::SelectionRange>,
    /// Filtro limitado a un bloque.
    pub filter_block: Option<u32>,
}

/// Filas que se ven en el panel, de arriba abajo.
pub fn visible_rows<L: EventListener>(term: &Term<L>, view: &PaneView<'_>) -> Vec<VRow> {
    let lines = term.screen_lines();
    let filter = ViewFilter {
        folded: view.folded,
        only: view.query,
        block: view.filter_block,
    };
    if term.mode().contains(TermMode::ALT_SCREEN) || filter.is_plain() {
        let off = term.grid().display_offset() as i32;
        return (0..lines as i32).map(|r| VRow::Line(r - off)).collect();
    }
    let mut v = blocks::rows_from_bottom(term, &filter, lines + view.scroll);
    v.drain(..view.scroll.min(v.len()));
    v.truncate(lines);
    v.reverse();
    v
}

/// Dibuja el contenido visible de `term` dentro de `area` (con `pad` de
/// margen) y devuelve las filas dibujadas, para el ratón.
#[allow(clippy::too_many_arguments)]
pub fn draw<L: EventListener>(
    frame: &mut Frame<'_>,
    area: Rect,
    pad: u32,
    term: &Term<L>,
    font: &mut FontCache,
    palette: &Palette,
    focused: bool,
    view: &PaneView<'_>,
) -> (Vec<VRow>, Vec<Option<u32>>) {
    let overrides = term.colors();
    let background = palette.background(overrides);

    frame.set_clip(area);
    frame.fill(area, background);

    let cw = font.cell_width;
    let ch = font.cell_height;
    let baseline = font.baseline;
    let ox = area.x + pad as i32;
    let oy = area.y + pad as i32;
    let grid = term.grid();
    let cols = grid.columns();
    let alt = term.mode().contains(TermMode::ALT_SCREEN);
    let rows = visible_rows(term, view);
    let st = view.style;
    let decorate = !alt && view.log.is_some();
    // El filtro de un bloque no cambia la decoración del resto.
    let filtering = view.query.is_some() && view.filter_block.is_none();
    let mut row_blocks: Vec<Option<u32>> = Vec::with_capacity(rows.len());

    // ¿La primera fila está dentro de un bloque que empieza más arriba?
    let mut inblock = match rows.first() {
        Some(VRow::Line(l)) if decorate && !filtering => block_above(term, *l),
        _ => None,
    };

    for (i, row) in rows.iter().enumerate() {
        let y = oy + i as i32 * ch as i32;
        let line = match *row {
            VRow::Line(l) => l,
            VRow::Folded { id, hidden } => {
                row_blocks.push(Some(id));
                let color = block_color(view.log, id, st);
                frame.fill_rect(area.x + 1, y, 2, ch, color);
                let label = if hidden == 1 {
                    "… 1 línea plegada".to_string()
                } else {
                    format!("… {hidden} líneas plegadas")
                };
                frame.tint_rect(ox, y, cols as u32 * cw, ch, st.muted, 24);
                frame.text(font, ox + 2 * cw as i32, y, &label, st.muted, area.w);
                if view.selected == Some(id) {
                    frame.tint_rect(area.x, y, area.w, ch, st.accent, 22);
                }
                frame.fill_rect(area.x, y + ch as i32 - 1, area.w, 1, st.separator);
                // El resumen ocupa el sitio de la última línea del bloque.
                inblock = None;
                continue;
            }
        };
        // Un bloque en marcha no se pinta por debajo del cursor.
        if line > grid.cursor.point.line.0 {
            inblock = None;
        }
        let row_cells = &grid[Line(line)];
        let marks: Vec<Mark> = if decorate {
            blocks::marks_of(&row_cells[Column(0)]).collect()
        } else {
            Vec::new()
        };
        let header = marks.iter().find_map(|m| match m {
            Mark::Command(id) => Some(*id),
            _ => None,
        });
        if !filtering && header.is_some() {
            inblock = header;
        }

        row_blocks.push(inblock);
        // Bloques terminados con un fondo apenas más claro, como en Warp.
        if decorate && inblock.is_some() {
            frame.tint_rect(area.x, y, area.w, ch, st.muted, 12);
        }
        for c in 0..cols {
            let cell = &row_cells[Column(c)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let x = ox + c as i32 * cw as i32;
            let mut fg = palette.resolve(cell.fg, overrides);
            let mut bg = palette.resolve(cell.bg, overrides);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags.contains(Flags::DIM) {
                fg = mix(bg, fg, 170);
            }
            let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                cw * 2
            } else {
                cw
            };
            if bg != background {
                frame.fill_rect(x, y, width, ch, bg);
            }
            if cell.c != ' ' && cell.c != '\t' && !cell.flags.contains(Flags::HIDDEN) {
                frame.glyph(font, x, y, cell.c, cell.flags.contains(Flags::BOLD), fg);
            }
            if cell.flags.intersects(Flags::ALL_UNDERLINES) {
                frame.fill_rect(x, y + baseline + 2, width, 1, fg);
            }
            if cell.flags.contains(Flags::STRIKEOUT) {
                frame.fill_rect(x, y + ch as i32 / 2, width, 1, fg);
            }
        }

        if let Some(sel) = &view.selection
            && sel.start.line.0 <= line
            && line <= sel.end.line.0
        {
            let c0 = if line == sel.start.line.0 && !sel.is_block {
                sel.start.column.0
            } else if sel.is_block {
                sel.start.column.0.min(sel.end.column.0)
            } else {
                0
            };
            let c1 = if line == sel.end.line.0 && !sel.is_block {
                sel.end.column.0
            } else if sel.is_block {
                sel.start.column.0.max(sel.end.column.0)
            } else {
                cols - 1
            };
            if c1 >= c0 {
                let x = ox + c0 as i32 * cw as i32;
                frame.tint_rect(x, y, (c1 - c0 + 1) as u32 * cw, ch, st.accent, 80);
            }
        }

        if let Some(q) = view.query
            && (view.filter_block.is_none() || inblock == view.filter_block)
        {
            for (start, len) in find_in_row(term, line, q) {
                let x = ox + start as i32 * cw as i32;
                frame.tint_rect(x, y, len as u32 * cw, ch, st.find, 90);
            }
        }

        if let (Some(id), Some(log)) = (header, view.log)
            && let Some(b) = log.get(id)
        {
            let text = badge(b);
            let w = text.chars().count() as u32 * cw;
            // Deja sitio a la derecha para los botones de filtro y menú.
            let x = area.right() - pad as i32 - w as i32 - 6 * cw as i32;
            frame.fill_rect(x - cw as i32 / 2, y, w + cw, ch, background);
            frame.text(font, x, y, &text, block_color(view.log, id, st), w + cw);
        }
        if let Some(id) = inblock {
            frame.fill_rect(area.x + 1, y, 2, ch, block_color(view.log, id, st));
            if view.selected == Some(id) {
                frame.tint_rect(area.x, y, area.w, ch, st.accent, 22);
            }
        }
        if marks.iter().any(|m| matches!(m, Mark::End(_))) {
            if !filtering {
                frame.fill_rect(area.x, y + ch as i32 - 1, area.w, 1, st.separator);
            }
            if marks
                .iter()
                .any(|m| matches!(m, Mark::End(id) if Some(*id) == inblock))
            {
                inblock = None;
            }
        }
    }

    // Cursor (solo si está visible y en pantalla). En paneles sin foco se
    // dibuja hueco, como hacen la mayoría de terminales.
    let cursor = grid.cursor.point;
    let shape = term.cursor_style().shape;
    let at = rows.iter().position(|r| *r == VRow::Line(cursor.line.0));
    if let Some(row) = at
        && term.mode().contains(TermMode::SHOW_CURSOR)
        && shape != CursorShape::Hidden
    {
        let x = ox + cursor.column.0 as i32 * cw as i32;
        let y = oy + row as i32 * ch as i32;
        let color = palette.resolve(Color::Named(NamedColor::Cursor), overrides);
        let shape = if focused {
            shape
        } else {
            CursorShape::HollowBlock
        };
        match shape {
            CursorShape::Beam => frame.fill_rect(x, y, 2, ch, color),
            CursorShape::Underline => frame.fill_rect(x, y + ch as i32 - 2, cw, 2, color),
            CursorShape::HollowBlock => frame.outline(Rect::new(x, y, cw, ch), 1, color),
            // Bloque: semitransparente para que el carácter siga legible.
            _ => frame.tint_rect(x, y, cw, ch, color, 140),
        }
    }
    frame.reset_clip();
    (rows, row_blocks)
}

fn block_color(log: Option<&BlockLog>, id: u32, st: &BlockStyle) -> u32 {
    match log.and_then(|l| l.get(id)).and_then(|b| b.exit) {
        None => st.running,
        Some(0) => st.ok,
        Some(_) => st.err,
    }
}

/// «ok · 1,2 s», «código 1 · 30 ms», «en curso».
pub fn badge(b: &Block) -> String {
    let Some(code) = b.exit else {
        return "en curso".into();
    };
    let d = b.duration.map(format_duration).unwrap_or_default();
    let status = if code == 0 {
        "ok".to_string()
    } else {
        format!("código {code}")
    };
    if d.is_empty() {
        status
    } else {
        format!("{status} · {d}")
    }
}

pub fn format_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{},{} s", ms / 1000, (ms % 1000) / 100)
    } else {
        let s = d.as_secs();
        format!("{} min {} s", s / 60, s % 60)
    }
}

/// Busca hacia arriba la última marca: si es el comando de un bloque sin
/// cerrar, la línea `line` está dentro de ese bloque.
fn block_above<L: EventListener>(term: &Term<L>, line: i32) -> Option<u32> {
    let grid = term.grid();
    let top = -(grid.history_size() as i32);
    let mut l = line - 1;
    let mut budget = 10_000;
    while l >= top && budget > 0 {
        // La última marca de la fila manda (un bloque sin salida tiene las dos).
        match blocks::marks_of(&grid[Line(l)][Column(0)]).last() {
            Some(Mark::End(_)) => return None,
            Some(Mark::Command(id)) => return Some(id),
            None => {}
        }
        l -= 1;
        budget -= 1;
    }
    None
}

/// Coincidencias de `q` (minúsculas) en una fila: (columna, ancho en celdas).
fn find_in_row<L: EventListener>(term: &Term<L>, line: i32, q: &str) -> Vec<(usize, usize)> {
    let q: Vec<char> = q.chars().collect();
    if q.is_empty() {
        return Vec::new();
    }
    let grid = term.grid();
    let row = &grid[Line(line)];
    let mut chars = Vec::with_capacity(grid.columns());
    let mut col_of = Vec::with_capacity(grid.columns());
    for c in 0..grid.columns() {
        let cell = &row[Column(c)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        for lc in cell.c.to_lowercase() {
            chars.push(lc);
            col_of.push(c);
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i + q.len() <= chars.len() {
        if chars[i..i + q.len()] == q[..] {
            let start = col_of[i];
            let end = col_of[i + q.len() - 1] + 1;
            out.push((start, end - start));
            i += q.len();
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_naturally() {
        assert_eq!(format_duration(Duration::from_millis(320)), "320 ms");
        assert_eq!(format_duration(Duration::from_millis(1234)), "1,2 s");
        assert_eq!(format_duration(Duration::from_secs(125)), "2 min 5 s");
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    /// Tiempo de un fotograma 4K lleno de texto (cargo test --release bench_4k -- --ignored --nocapture).
    #[test]
    #[ignore]
    fn bench_4k() {
        let mut font = FontCache::load(28.0, None).expect("fuente");
        let (w, h) = (3840u32, 2160u32);
        let cols = (w / font.cell_width) as usize;
        let lines = (h / font.cell_height) as usize;
        let size = crate::terminal::GridSize {
            columns: cols,
            lines,
        };
        let mut term = Term::new(Config::default(), &size, VoidListener);
        let mut p: Processor = Processor::new();
        for i in 0..lines {
            let s = format!(
                "\x1b[3{}m{:>5} lorem ipsum dolor sit amet {}\r\n",
                i % 8,
                i,
                "x".repeat(cols.saturating_sub(40))
            );
            p.advance(&mut term, s.as_bytes());
        }
        let mut px = vec![0u32; (w * h) as usize];
        let theme = crate::theme::Theme::load("oscuro", std::path::Path::new("/nada")).unwrap();
        let palette = Palette::new(&theme);
        let folded = HashSet::new();
        let st = BlockStyle {
            ok: 0,
            err: 0,
            running: 0,
            muted: 0,
            accent: 0,
            find: 0,
            separator: 0,
        };
        let view = PaneView {
            folded: &folded,
            query: None,
            selected: None,
            scroll: 0,
            log: None,
            style: &st,
            selection: None,
            filter_block: None,
        };
        let area = Rect::new(0, 0, w, h);
        let mut frame = Frame::new(&mut px, w, h);
        draw(&mut frame, area, 0, &term, &mut font, &palette, true, &view);
        let t = std::time::Instant::now();
        let n = 20;
        for _ in 0..n {
            draw(&mut frame, area, 0, &term, &mut font, &palette, true, &view);
        }
        eprintln!(
            "4K {cols}x{lines} celdas: {:?} por fotograma",
            t.elapsed() / n
        );
    }
}
