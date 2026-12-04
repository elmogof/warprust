//! Carga de la fuente monoespaciada y caché de glifos rasterizados.
//!
//! Se usa `fontdb` solo para *encontrar* la fuente del sistema y `fontdue`
//! para rasterizarla por CPU. Los glifos se rasterizan bajo demanda y se
//! guardan en una caché pequeña (un mapa de alfa por carácter).

use std::collections::HashMap;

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
    regular: Font,
    bold: Option<Font>,
    px: f32,
    pub cell_width: u32,
    pub cell_height: u32,
    /// Distancia desde el borde superior de la celda hasta la línea base.
    pub baseline: i32,
    glyphs: HashMap<(char, bool), Glyph>,
}

impl FontCache {
    /// Busca una fuente monoespaciada en el sistema y calcula las métricas de
    /// celda para el tamaño `px` (ya multiplicado por el factor de escala).
    pub fn load(px: f32) -> Result<Self, String> {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();

        let (regular, bold) = find_mono(&db).ok_or_else(|| {
            "no se encontró ninguna fuente monoespaciada en el sistema".to_string()
        })?;

        let mut cache = Self {
            regular,
            bold,
            px,
            cell_width: 1,
            cell_height: 1,
            baseline: 0,
            glyphs: HashMap::new(),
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
        self.cell_height = (line.ascent - line.descent + line.line_gap).ceil().max(1.0) as u32;
        self.baseline = line.ascent.round() as i32;
    }

    pub fn size(&self) -> f32 {
        self.px
    }

    /// Devuelve el glifo de `c`, rasterizándolo si aún no está en caché.
    pub fn glyph(&mut self, c: char, bold: bool) -> &Glyph {
        let bold = bold && self.bold.is_some();
        let px = self.px;
        let font = if bold {
            self.bold.as_ref().unwrap()
        } else {
            &self.regular
        };
        self.glyphs.entry((c, bold)).or_insert_with(|| {
            let (metrics, bitmap) = font.rasterize(c, px);
            Glyph { metrics, bitmap }
        })
    }
}

fn find_mono(db: &fontdb::Database) -> Option<(Font, Option<Font>)> {
    let mut families: Vec<fontdb::Family<'_>> = PREFERRED_FAMILIES
        .iter()
        .map(|f| fontdb::Family::Name(f))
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
