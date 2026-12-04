//! Paleta de colores por defecto y resolución de colores de celda.

use alacritty_terminal::term::color::{COUNT, Colors};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

/// Tema oscuro por defecto (16 colores ANSI + fg/bg/cursor).
const ANSI: [u32; 16] = [
    0x1e1e2e, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5,
    0xbac2de, // normales
    0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5,
    0xa6adc8, // brillantes
];
pub const FOREGROUND: u32 = 0xcdd6f4;
pub const BACKGROUND: u32 = 0x181825;
pub const CURSOR: u32 = 0xf5e0dc;

/// Tabla completa de 269 colores (ver `alacritty_terminal::term::color`).
pub struct Palette([u32; COUNT]);

impl Palette {
    pub fn new() -> Self {
        let mut p = [0u32; COUNT];
        p[..16].copy_from_slice(&ANSI);

        // Cubo 6x6x6 (16..232).
        let steps = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
        for r in 0..6 {
            for g in 0..6 {
                for b in 0..6 {
                    p[16 + r * 36 + g * 6 + b] = rgb(steps[r], steps[g], steps[b]);
                }
            }
        }
        // Rampa de grises (232..256).
        for i in 0..24 {
            let v = 8 + i as u8 * 10;
            p[232 + i] = rgb(v, v, v);
        }

        p[NamedColor::Foreground as usize] = FOREGROUND;
        p[NamedColor::Background as usize] = BACKGROUND;
        p[NamedColor::Cursor as usize] = CURSOR;
        p[NamedColor::BrightForeground as usize] = FOREGROUND;
        p[NamedColor::DimForeground as usize] = dim(FOREGROUND);
        for i in 0..8 {
            p[NamedColor::DimBlack as usize + i] = dim(ANSI[i]);
        }
        Self(p)
    }

    /// Resuelve un color de celda. Los colores que la aplicación haya
    /// redefinido con OSC 4/10/11 (`overrides`) tienen prioridad.
    pub fn resolve(&self, color: Color, overrides: &Colors) -> u32 {
        match color {
            Color::Spec(c) => rgb_from(c),
            Color::Named(n) => self.indexed(n as usize, overrides),
            Color::Indexed(i) => self.indexed(i as usize, overrides),
        }
    }

    fn indexed(&self, idx: usize, overrides: &Colors) -> u32 {
        match overrides[idx] {
            Some(c) => rgb_from(c),
            None => self.0[idx.min(COUNT - 1)],
        }
    }
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

fn rgb_from(c: Rgb) -> u32 {
    rgb(c.r, c.g, c.b)
}

fn dim(c: u32) -> u32 {
    let ch = |s: u32| (((c >> s) & 0xff) * 2 / 3) << s;
    ch(16) | ch(8) | ch(0)
}
