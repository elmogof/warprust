//! Tabla de colores del terminal (a partir del tema) y resolución de colores de celda.

use alacritty_terminal::term::color::{COUNT, Colors};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

use crate::theme::Theme;

/// Tabla completa de 269 colores (ver `alacritty_terminal::term::color`).
pub struct Palette([u32; COUNT]);

impl Palette {
    pub fn new(theme: &Theme) -> Self {
        let mut p = [0u32; COUNT];
        p[..16].copy_from_slice(&theme.ansi);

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

        p[NamedColor::Foreground as usize] = theme.foreground;
        p[NamedColor::Background as usize] = theme.background;
        p[NamedColor::Cursor as usize] = theme.cursor;
        p[NamedColor::BrightForeground as usize] = theme.foreground;
        p[NamedColor::DimForeground as usize] = dim(theme.foreground);
        for i in 0..8 {
            p[NamedColor::DimBlack as usize + i] = dim(theme.ansi[i]);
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

    /// Fondo por defecto, respetando un posible OSC 11 de la aplicación.
    pub fn background(&self, overrides: &Colors) -> u32 {
        self.indexed(NamedColor::Background as usize, overrides)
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
