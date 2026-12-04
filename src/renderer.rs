//! Renderizado por CPU sobre un framebuffer `u32` (0x00RRGGBB).
//!
//! Por qué CPU y no GPU: un contexto wgpu/OpenGL reserva decenas de MB
//! (driver, swapchain, atlas de texturas). Para una rejilla de texto,
//! rasterizar con glifos en caché y copiar al framebuffer es suficientemente
//! rápido y mantiene la huella de memoria mínima. La interfaz `draw` está
//! aislada para poder añadir un backend GPU opcional más adelante.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::CursorShape;

use crate::font::FontCache;
use crate::palette::{self, Palette};

/// Margen interior de la ventana, en píxeles físicos.
pub const PADDING: u32 = 6;

pub struct Frame<'a> {
    pub pixels: &'a mut [u32],
    pub width: u32,
    pub height: u32,
}

impl Frame<'_> {
    fn fill_rect(&mut self, x: i32, y: i32, w: u32, h: u32, color: u32) {
        let x0 = x.max(0) as u32;
        let y0 = y.max(0) as u32;
        let x1 = ((x + w as i32).max(0) as u32).min(self.width);
        let y1 = ((y + h as i32).max(0) as u32).min(self.height);
        for row in y0..y1 {
            let start = (row * self.width) as usize;
            self.pixels[start + x0 as usize..start + x1 as usize].fill(color);
        }
    }

    /// Mezcla un mapa alfa (glifo) con color `fg` sobre lo que ya hay.
    fn blend_mask(&mut self, x: i32, y: i32, w: usize, h: usize, mask: &[u8], fg: u32) {
        for gy in 0..h {
            let py = y + gy as i32;
            if py < 0 || py >= self.height as i32 {
                continue;
            }
            for gx in 0..w {
                let px = x + gx as i32;
                if px < 0 || px >= self.width as i32 {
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
}

/// Dibuja el contenido visible de `term` en `frame`.
pub fn draw<L: EventListener>(
    frame: &mut Frame<'_>,
    term: &Term<L>,
    font: &mut FontCache,
    palette: &Palette,
) {
    frame.pixels.fill(palette::BACKGROUND);

    let content = term.renderable_content();
    let overrides = content.colors;
    let cw = font.cell_width;
    let ch = font.cell_height;
    let baseline = font.baseline;
    let offset = content.display_offset as i32;

    for indexed in content.display_iter {
        let cell = indexed.cell;
        let col = indexed.point.column.0 as i32;
        let line = indexed.point.line.0 + offset;
        let x = PADDING as i32 + col * cw as i32;
        let y = PADDING as i32 + line * ch as i32;

        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }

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
        if bg != palette::BACKGROUND {
            frame.fill_rect(x, y, width, ch, bg);
        }

        if cell.c != ' ' && cell.c != '\t' && !cell.flags.contains(Flags::HIDDEN) {
            let glyph = font.glyph(cell.c, cell.flags.contains(Flags::BOLD));
            let m = glyph.metrics;
            let gx = x + m.xmin;
            let gy = y + baseline - m.height as i32 - m.ymin;
            frame.blend_mask(gx, gy, m.width, m.height, &glyph.bitmap, fg);
        }

        if cell.flags.intersects(Flags::ALL_UNDERLINES) {
            frame.fill_rect(x, y + baseline + 2, width, 1, fg);
        }
        if cell.flags.contains(Flags::STRIKEOUT) {
            frame.fill_rect(x, y + ch as i32 / 2, width, 1, fg);
        }
    }

    // Cursor (solo si está visible y en pantalla).
    let cursor = content.cursor;
    if content.mode.contains(TermMode::SHOW_CURSOR) && cursor.shape != CursorShape::Hidden {
        let line = cursor.point.line.0 + offset;
        let x = PADDING as i32 + cursor.point.column.0 as i32 * cw as i32;
        let y = PADDING as i32 + line * ch as i32;
        let color = palette::CURSOR;
        match cursor.shape {
            CursorShape::Beam => frame.fill_rect(x, y, 2, ch, color),
            CursorShape::Underline => frame.fill_rect(x, y + ch as i32 - 2, cw, 2, color),
            CursorShape::HollowBlock => {
                frame.fill_rect(x, y, cw, 1, color);
                frame.fill_rect(x, y + ch as i32 - 1, cw, 1, color);
                frame.fill_rect(x, y, 1, ch, color);
                frame.fill_rect(x + cw as i32 - 1, y, 1, ch, color);
            }
            _ => {
                // Bloque: se dibuja semitransparente para que el carácter siga legible.
                for row in 0..ch as i32 {
                    let py = y + row;
                    if py < 0 || py >= frame.height as i32 {
                        continue;
                    }
                    for col in 0..cw as i32 {
                        let px = x + col;
                        if px < 0 || px >= frame.width as i32 {
                            continue;
                        }
                        let idx = (py as u32 * frame.width + px as u32) as usize;
                        frame.pixels[idx] = mix(frame.pixels[idx], color, 140);
                    }
                }
            }
        }
    }
}

/// Interpola `a` → `b` con peso `t` (0..=255).
fn mix(a: u32, b: u32, t: u32) -> u32 {
    let ch = |s: u32| {
        let ca = (a >> s) & 0xff;
        let cb = (b >> s) & 0xff;
        ((ca * (255 - t) + cb * t) / 255) << s
    };
    ch(16) | ch(8) | ch(0)
}
