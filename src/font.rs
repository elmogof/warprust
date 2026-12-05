//! Carga de la fuente monoespaciada y caché de glifos rasterizados.
//!
//! Se usa `fontdb` solo para *encontrar* la fuente del sistema y `fontdue`
//! para rasterizarla por CPU. Los glifos se rasterizan bajo demanda y se
//! guardan en una caché pequeña (un mapa de alfa por carácter).

use std::collections::HashMap;
use std::rc::Rc;

use fontdue::{Font, FontSettings, Metrics};

/// Familias preferidas, en orden. La primera que exista en el sistema gana.
const PREFERRED_FAMILIES: &[&str] = &[
    "Cascadia Mono",
    "Cascadia Code",
    "JetBrains Mono",
    "Fira Code",
    "Consolas",
    "Menlo",
    "SF Mono",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Ubuntu Mono",
    "Noto Sans Mono",
];

/// Glifo rasterizado (cobertura alfa 0..=255).
pub struct Glyph {
    pub metrics: Metrics,
    pub bitmap: Vec<u8>,
}

/// Fuente + métricas de celda + caché de glifos.
pub struct FontCache {
    // `Rc`: las cachés de otros tamaños (zoom por panel) comparten la fuente.
    regular: Rc<Font>,
    bold: Option<Rc<Font>>,
    px: f32,
    /// Alto de línea relativo (1.0 = el de la fuente).
    line_height: f32,
    pub cell_width: u32,
    pub cell_height: u32,
    /// Distancia desde el borde superior de la celda hasta la línea base.
    pub baseline: i32,
    glyphs: HashMap<(char, bool), Glyph>,
    /// Fuentes de respaldo para símbolos que la principal no tiene (iconos
    /// de Nerd Font, flechas, emoji...). Se cargan la primera vez que falta
    /// un glifo, así que no cuestan nada si nunca hacen falta.
    fallbacks: Option<Rc<Vec<Font>>>,
}

/// Familias de respaldo, después de cualquier "Nerd Font" instalada.
const FALLBACK_FAMILIES: &[&str] = &[
    "Symbols Nerd Font Mono",
    "Symbols Nerd Font",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
    "Apple Symbols",
    "Noto Sans Symbols 2",
    "Noto Sans Symbols",
    "DejaVu Sans",
];

impl FontCache {
    /// Busca una fuente monoespaciada en el sistema y calcula las métricas de
    /// celda para el tamaño `px` (ya multiplicado por el factor de escala).
    /// `family` (de la configuración) tiene prioridad sobre la lista por defecto.
    pub fn load(px: f32, family: Option<&str>) -> Result<Self, String> {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();

        let (regular, bold) = find_mono(&db, family).ok_or_else(|| {
            "no se encontró ninguna fuente monoespaciada en el sistema".to_string()
        })?;

        let mut cache = Self {
            regular: Rc::new(regular),
            bold: bold.map(Rc::new),
            px,
            line_height: 1.0,
            cell_width: 1,
            cell_height: 1,
            baseline: 0,
            glyphs: HashMap::new(),
            fallbacks: None,
        };
        cache.set_size(px);
        Ok(cache)
    }

    /// Cambia el tamaño de la fuente (zoom o cambio de DPI) y vacía la caché.
    pub fn set_size(&mut self, px: f32) {
        self.px = px.max(4.0);
        self.glyphs.clear();

        let line = self
            .regular
            .horizontal_line_metrics(self.px)
            .expect("la fuente no tiene métricas horizontales");
        let advance = self.regular.metrics('M', self.px).advance_width;

        self.cell_width = advance.round().max(1.0) as u32;
        let natural = (line.ascent - line.descent + line.line_gap).ceil().max(1.0);
        self.cell_height = (natural * self.line_height).round().max(1.0) as u32;
        // El espacio extra se reparte arriba y abajo del texto.
        let extra = (self.cell_height as f32 - natural) / 2.0;
        self.baseline = (line.ascent + extra).round() as i32;
    }

    /// Cambia el alto de línea (espaciado entre filas) y recalcula.
    pub fn set_line_height(&mut self, lh: f32) {
        self.line_height = lh.clamp(1.0, 2.0);
        self.set_size(self.px);
    }

    pub fn size(&self) -> f32 {
        self.px
    }

    /// ¿Hay algún glifo (propio o de respaldo) para `c`?
    pub fn has(&mut self, c: char) -> bool {
        if self.regular.lookup_glyph_index(c) != 0 {
            return true;
        }
        let fallbacks = self
            .fallbacks
            .get_or_insert_with(|| Rc::new(load_fallbacks()));
        fallbacks.iter().any(|f| f.lookup_glyph_index(c) != 0)
    }

    /// Otra caché del mismo tipo de letra a otro tamaño (zoom de un panel).
    /// Comparte las fuentes: solo cuesta los glifos que se dibujen.
    pub fn sized(&self, px: f32) -> Self {
        let mut c = Self {
            regular: Rc::clone(&self.regular),
            bold: self.bold.clone(),
            px,
            line_height: self.line_height,
            cell_width: 1,
            cell_height: 1,
            baseline: 0,
            glyphs: HashMap::new(),
            fallbacks: self.fallbacks.clone(),
        };
        c.set_size(px);
        c
    }

    /// Devuelve el glifo de `c`, rasterizándolo si aún no está en caché.
    pub fn glyph(&mut self, c: char, bold: bool) -> &Glyph {
        let bold = bold && self.bold.is_some();
        if !self.glyphs.contains_key(&(c, bold)) {
            let glyph = self.rasterize(c, bold);
            self.glyphs.insert((c, bold), glyph);
        }
        &self.glyphs[&(c, bold)]
    }

    fn rasterize(&mut self, c: char, bold: bool) -> Glyph {
        let px = self.px;
        let main = if bold {
            self.bold.as_ref().unwrap()
        } else {
            &self.regular
        };
        let (cw, ch) = (self.cell_width as f32, self.cell_height as f32);
        let baseline = self.baseline;
        // Separadores Powerline: ocupan todo el alto de la celda para que los
        // segmentos del prompt se unan aunque haya más espacio entre líneas.
        let powerline = matches!(c as u32, 0xE0B0..=0xE0D4);
        if c.is_control() || c == ' ' || (!powerline && main.lookup_glyph_index(c) != 0) {
            let (metrics, bitmap) = main.rasterize(c, px);
            return Glyph { metrics, bitmap };
        }
        let fallbacks = self
            .fallbacks
            .get_or_insert_with(|| Rc::new(load_fallbacks()));
        if powerline {
            let font = if main.lookup_glyph_index(c) != 0 {
                Some(&**main)
            } else {
                fallbacks.iter().find(|f| f.lookup_glyph_index(c) != 0)
            };
            if let Some(font) = font {
                let h = font.metrics(c, px).height.max(1) as f32;
                let (mut metrics, bitmap) = font.rasterize(c, px * ch / h);
                metrics.ymin = baseline - metrics.height as i32;
                metrics.xmin = 0;
                return Glyph { metrics, bitmap };
            }
        }
        if let Some(font) = fallbacks.iter().find(|f| f.lookup_glyph_index(c) != 0) {
            // Iconos (zona de uso privado: Nerd Fonts, Powerline): se escalan
            // para ocupar casi toda la altura de la celda, como en Windows
            // Terminal, sin pasar de dos celdas de ancho, y se centran.
            let icon = matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0x10FFFF);
            let m = font.metrics(c, px);
            let (w, h) = (m.width.max(1) as f32, m.height.max(1) as f32);
            let scale = if icon {
                (ch * 0.82 / h).min(cw * 1.9 / w)
            } else if m.advance_width > cw * 2.0 {
                cw * 2.0 / m.advance_width
            } else {
                1.0
            };
            let (mut metrics, bitmap) = font.rasterize(c, px * scale);
            if icon {
                let (gw, gh) = (metrics.width as i32, metrics.height as i32);
                metrics.ymin = baseline - gh - (ch as i32 - gh) / 2;
                metrics.xmin = ((cw as i32 - gw) / 2).max(0);
            }
            return Glyph { metrics, bitmap };
        }
        let (metrics, bitmap) = main.rasterize(c, px);
        Glyph { metrics, bitmap }
    }
}

/// Busca hasta tres fuentes de respaldo: primero una "Nerd Font" (prefiere
/// las variantes Mono) y luego las familias de símbolos habituales.
fn load_fallbacks() -> Vec<Font> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let mut names: Vec<String> = Vec::new();
    let mut nerd: Vec<&str> = db
        .faces()
        .flat_map(|f| f.families.iter().map(|(n, _)| n.as_str()))
        .filter(|n| n.contains("Nerd Font"))
        .collect();
    nerd.sort_by_key(|n| (!n.contains("Mono"), n.len()));
    names.extend(nerd.first().map(|n| n.to_string()));
    names.extend(FALLBACK_FAMILIES.iter().map(|n| n.to_string()));
    let mut fonts = Vec::new();
    for name in &names {
        if fonts.len() == 3 {
            break;
        }
        if let Some(font) = query(&db, fontdb::Family::Name(name), fontdb::Weight::NORMAL) {
            fonts.push(font);
        }
    }
    fonts
}

fn find_mono(db: &fontdb::Database, family: Option<&str>) -> Option<(Font, Option<Font>)> {
    let mut families: Vec<fontdb::Family<'_>> = family
        .into_iter()
        .chain(PREFERRED_FAMILIES.iter().copied())
        .map(fontdb::Family::Name)
        .collect();
    families.push(fontdb::Family::Monospace);

    for family in &families {
        let regular = query(db, *family, fontdb::Weight::NORMAL);
        if let Some(regular) = regular {
            let bold = query(db, *family, fontdb::Weight::BOLD);
            return Some((regular, bold));
        }
    }

    // Último recurso: cualquier fuente marcada como monoespaciada.
    let id = db.faces().find(|f| f.monospaced)?.id;
    Some((load_face(db, id)?, None))
}

fn query(
    db: &fontdb::Database,
    family: fontdb::Family<'_>,
    weight: fontdb::Weight,
) -> Option<Font> {
    let id = db.query(&fontdb::Query {
        families: &[family],
        weight,
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
    })?;
    // `query` puede devolver un peso distinto si no existe el pedido.
    let face = db.face(id)?;
    if weight == fontdb::Weight::BOLD && face.weight != fontdb::Weight::BOLD {
        return None;
    }
    load_face(db, id)
}

fn load_face(db: &fontdb::Database, id: fontdb::ID) -> Option<Font> {
    db.with_face_data(id, |data, index| {
        Font::from_bytes(
            data,
            FontSettings {
                collection_index: index,
                scale: 40.0,
                ..FontSettings::default()
            },
        )
        .ok()
    })?
}
