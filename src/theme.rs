//! Temas: colores del terminal (16 ANSI + fondo/texto/cursor) y de la interfaz.
//!
//! Hay dos temas incluidos ("oscuro" y "claro") y se pueden añadir más como
//! archivos `.toml` en `<config>/themes/`. Los colores de la interfaz
//! (barra lateral, pestañas) se derivan del fondo y el texto si el archivo no
//! los define.

use std::path::Path;

use serde::Deserialize;

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
    pub foreground: u32,
    pub background: u32,
    pub cursor: u32,
    pub ansi: [u32; 16],
    /// Fondo de la barra lateral y de la barra de pestañas.
    pub chrome: u32,
    /// Fila seleccionada / pestaña activa en la barra lateral.
    pub highlight: u32,
    /// Texto secundario.
    pub muted: u32,
    /// Bordes y divisores.
    pub border: u32,
    /// Color de acento (foco, paleta de comandos).
    pub accent: u32,
}

/// Colores para los grupos (nombre visible, valor).
pub const GROUP_COLORS: &[(&str, u32)] = &[
    ("turquesa", 0x09cfc3),
    ("azul", 0x2b8fd8),
    ("verde", 0xa6e3a1),
    ("amarillo", 0xf9e2af),
    ("rojo", 0xf38ba8),
    ("morado", 0xcba6f7),
    ("cian", 0x94e2d5),
    ("naranja", 0xfab387),
    ("rosa", 0xf5c2e7),
];

pub fn group_color_index(name: &str) -> Option<usize> {
    GROUP_COLORS.iter().position(|(n, _)| *n == name)
}

pub const BUILTIN: &[&str] = &["oscuro", "claro"];

impl Theme {
    pub fn dark() -> Self {
        // Colores del icono: fondo casi negro azulado, turquesa, cian y azul.
        Self::derive(
            "oscuro",
            0xd2e2f0,
            0x030a18,
            0x09cfc3,
            [
                0x1c2a44, 0xf0717a, 0x3ddc97, 0xf2c66d, 0x2b8fd8, 0xb48ef0, 0x09cfc3, 0xb5c5d6,
                0x46587a, 0xff8a92, 0x5ff0ad, 0xffd88a, 0x4fb0f0, 0xc9a8ff, 0x4fe6da, 0xe6f0f8,
            ],
            Some(0x061230),
            Some(0x09cfc3),
        )
    }

    pub fn light() -> Self {
        Self::derive(
            "claro",
            0x4c4f69,
            0xeff1f5,
            0xdc8a78,
            [
                0x5c5f77, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0xacb0be,
                0x6c6f85, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0xbcc0cc,
            ],
            None,
            Some(0x1e66f5),
        )
    }

    fn derive(
        name: &str,
        fg: u32,
        bg: u32,
        cursor: u32,
        ansi: [u32; 16],
        chrome: Option<u32>,
        accent: Option<u32>,
    ) -> Self {
        let chrome = chrome.unwrap_or_else(|| mix(bg, fg, 14));
        Self {
            name: name.to_string(),
            foreground: fg,
            background: bg,
            cursor,
            ansi,
            chrome,
            highlight: mix(chrome, fg, 30),
            muted: mix(bg, fg, 140),
            border: mix(bg, fg, 45),
            accent: accent.unwrap_or(ansi[12]),
        }
    }

    /// Color de un grupo; en temas claros se oscurece para que se lea.
    pub fn group_color(&self, idx: usize) -> u32 {
        let c = GROUP_COLORS[idx % GROUP_COLORS.len()].1;
        if self.is_light() {
            mix(c, 0x000000, 100)
        } else {
            c
        }
    }

    fn is_light(&self) -> bool {
        let b = self.background;
        let (r, g, bl) = ((b >> 16) & 0xff, (b >> 8) & 0xff, b & 0xff);
        r * 299 + g * 587 + bl * 114 > 128_000
    }

    /// Busca un tema por nombre: primero los incluidos y después
    /// `<themes_dir>/<nombre>.toml`.
    pub fn load(name: &str, themes_dir: &Path) -> Result<Self, String> {
        match name {
            "oscuro" | "dark" => return Ok(Self::dark()),
            "claro" | "light" => return Ok(Self::light()),
            _ => {}
        }
        let path = themes_dir.join(format!("{name}.toml"));
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("tema «{name}»: no se pudo leer {}: {e}", path.display()))?;
        let file: ThemeFile =
            toml::from_str(&text).map_err(|e| format!("tema «{name}»: {}", e.message()))?;
        file.into_theme(name)
            .map_err(|e| format!("tema «{name}»: {e}"))
    }

    /// Nombres de todos los temas disponibles (incluidos + archivos).
    pub fn available(themes_dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = BUILTIN.iter().map(|s| s.to_string()).collect();
        if let Ok(entries) = std::fs::read_dir(themes_dir) {
            let mut extra: Vec<String> = entries
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let p = e.path();
                    (p.extension()? == "toml")
                        .then(|| p.file_stem()?.to_str().map(String::from))
                        .flatten()
                })
                .filter(|n| !names.contains(n))
                .collect();
            extra.sort();
            names.extend(extra);
        }
        names
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    foreground: String,
    background: String,
    cursor: Option<String>,
    ansi: Vec<String>,
    chrome: Option<String>,
    accent: Option<String>,
}

impl ThemeFile {
    fn into_theme(self, name: &str) -> Result<Theme, String> {
        if self.ansi.len() != 16 {
            return Err(format!(
                "`ansi` debe tener 16 colores, tiene {}",
                self.ansi.len()
            ));
        }
        let mut ansi = [0u32; 16];
        for (slot, c) in ansi.iter_mut().zip(&self.ansi) {
            *slot = parse_hex(c)?;
        }
        let fg = parse_hex(&self.foreground)?;
        let opt = |c: &Option<String>| c.as_deref().map(parse_hex).transpose();
        Ok(Theme::derive(
            name,
            fg,
            parse_hex(&self.background)?,
            opt(&self.cursor)?.unwrap_or(fg),
            ansi,
            opt(&self.chrome)?,
            opt(&self.accent)?,
        ))
    }
}

/// `#rrggbb` → 0x00RRGGBB.
pub fn parse_hex(s: &str) -> Result<u32, String> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 {
        return Err(format!("color no válido: «{s}» (usa #rrggbb)"));
    }
    u32::from_str_radix(h, 16).map_err(|_| format!("color no válido: «{s}»"))
}

/// Interpola `a` → `b` con peso `t` (0..=255).
pub fn mix(a: u32, b: u32, t: u32) -> u32 {
    let ch = |s: u32| {
        let ca = (a >> s) & 0xff;
        let cb = (b >> s) & 0xff;
        ((ca * (255 - t) + cb * t) / 255) << s
    };
    ch(16) | ch(8) | ch(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_file_parses_and_derives_ui_colors() {
        let text = r##"
            foreground = "#ffffff"
            background = "#000000"
            ansi = ["#000000", "#ff0000", "#00ff00", "#ffff00", "#0000ff", "#ff00ff", "#00ffff", "#ffffff",
                    "#808080", "#ff0000", "#00ff00", "#ffff00", "#0000ff", "#ff00ff", "#00ffff", "#ffffff"]
        "##;
        let file: ThemeFile = toml::from_str(text).unwrap();
        let t = file.into_theme("prueba").unwrap();
        assert_eq!(t.background, 0);
        assert_eq!(t.cursor, 0xffffff);
        assert_eq!(t.accent, 0x0000ff);
        assert!(t.chrome > 0 && t.chrome < 0x303030);
    }

    #[test]
    fn hex_rejects_garbage() {
        assert_eq!(parse_hex("#a6e3a1"), Ok(0xa6e3a1));
        assert!(parse_hex("rojo").is_err());
    }
}
