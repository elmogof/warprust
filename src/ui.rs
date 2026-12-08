//! Interfaz propia mínima: barra lateral de grupos, barra de pestañas y la
//! paleta de comandos. Se dibuja con el mismo renderer de celdas y la misma
//! caché de glifos que la terminal: sin toolkit de UI, sin memoria extra.
//!
//! Al dibujar se rellena un mapa de zonas (`Hits`) que el ratón consulta.

use crate::commands::Overlay;
use crate::explorer::Explorer;
use crate::font::FontCache;
use crate::git::{FileState, GitInfo};
use crate::layout::{PaneId, Rect};
use crate::renderer::Frame;
use crate::theme::{Theme, mix};
use crate::workspace::Workspace;

/// Medidas de la interfaz en píxeles físicos, derivadas de la fuente.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub row_h: u32,
    pub pad: u32,
    pub sidebar_w: u32,
    /// Grosor del divisor entre paneles.
    pub gap: u32,
    /// Margen interior de cada panel de terminal.
    pub term_pad: u32,
    pub cw: u32,
    pub ch: u32,
    explorer_w: u32,
}

/// Ancho por defecto de la barra lateral y del explorador, en columnas.
pub const PANEL_CELLS: [u32; 2] = [26, 34];

impl Metrics {
    pub fn explorer_w(&self) -> u32 {
        self.explorer_w
    }

    /// Anchos de los paneles laterales elegidos por el usuario (en columnas).
    pub fn panels(mut self, cells: [u32; 2]) -> Self {
        self.sidebar_w = self.cw * cells[0].clamp(12, 80) + 2 * self.pad;
        self.explorer_w = self.cw * cells[1].clamp(16, 100) + 2 * self.pad;
        self
    }

    pub fn new(font: &FontCache, scale: f64) -> Self {
        let pad = (font.cell_height / 4).max(3);
        Self {
            row_h: font.cell_height + 2 * pad,
            pad,
            sidebar_w: font.cell_width * 26 + 2 * pad,
            gap: (2.0 * scale).round().max(1.0) as u32,
            term_pad: (6.0 * scale).round() as u32,
            cw: font.cell_width,
            ch: font.cell_height,
            explorer_w: 0,
        }
        .panels(PANEL_CELLS)
    }
}

/// Reparto de la ventana.
pub struct Chrome {
    /// Barra superior: botones de los paneles y ajustes.
    pub topbar: Rect,
    pub sidebar: Option<Rect>,
    pub tabbar: Rect,
    pub content: Rect,
    pub explorer: Option<Rect>,
    pub status: Option<Rect>,
}

/// Qué paneles fijos están visibles.
#[derive(Clone, Copy, Debug)]
pub struct Panels {
    pub sidebar: bool,
    pub explorer: bool,
    pub status: bool,
}

pub fn chrome(width: u32, height: u32, m: &Metrics, panels: Panels) -> Chrome {
    let sw = if panels.sidebar && width > m.sidebar_w * 2 {
        m.sidebar_w
    } else {
        0
    };
    let ew = m.explorer_w();
    let ew = if panels.explorer && width > sw + ew + m.sidebar_w {
        ew
    } else {
        0
    };
    let th = m.row_h.min(height / 3);
    let top = th;
    let sh = if panels.status && height > 5 * m.row_h {
        m.row_h
    } else {
        0
    };
    // Como en Warp: barra superior y debajo grupos | árbol | terminal.
    let below = height.saturating_sub(top);
    let mid_w = width - sw - ew;
    let mx = (sw + ew) as i32;
    let t = top as i32;
    Chrome {
        topbar: Rect::new(0, 0, width, top),
        sidebar: (sw > 0).then(|| Rect::new(0, t, sw, below)),
        tabbar: Rect::new(mx, t, mid_w, th),
        content: Rect::new(mx, t + th as i32, mid_w, below.saturating_sub(th + sh)),
        explorer: (ew > 0).then(|| Rect::new(sw as i32, t, ew, below.saturating_sub(sh))),
        status: (sh > 0).then(|| Rect::new(sw as i32, (height - sh) as i32, width - sw, sh)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    GroupToggle(usize),
    Group(usize),
    Tab(usize, usize),
    CloseTab(usize, usize),
    NewTab,
    NewGroup,
    Pane(PaneId),
    Divider(usize),
    PaletteItem(usize),
    Overlay,
    ExplorerRow(usize),
    ExplorerToggle(usize),
    Favorite(usize),
    GitLink,
    ReviewLink,
    LaunchLink,
    Explorer,
    /// Cerrar un grupo desde su × en la barra lateral.
    CloseGroup(usize),
    /// Botones para mostrar u ocultar los paneles laterales.
    SidebarButton,
    ExplorerButton,
    /// Botón «Cancelar» de una confirmación.
    Cancel,
    /// Borde derecho de la barra lateral (0) o del explorador (1): se arrastra.
    PanelEdge(u8),
    /// Opción del selector en línea (cd, archivos, ramas, scripts).
    PickerItem(usize),
    /// Caja de búsqueda de pestañas de la barra lateral.
    TabSearch,
    /// Botón «+» de la barra lateral: elegir terminal, grupo, reabrir.
    PlusMenu,
    /// Botón de ajustes de la barra superior.
    SettingsButton,
    /// Botones de un bloque (al pasar el ratón): filtrar su salida y menú «⋮».
    BlockFilter(PaneId, u32),
    BlockMenu(PaneId, u32),
}

impl Hit {
    /// Texto de ayuda al dejar el ratón quieto encima.
    pub fn tooltip(&self) -> Option<(&'static str, Option<crate::config::Action>)> {
        use crate::config::Action as A;
        Some(match self {
            Hit::SidebarButton => ("Mostrar u ocultar los grupos", Some(A::ToggleSidebar)),
            Hit::ExplorerButton => ("Mostrar u ocultar el explorador", Some(A::ToggleExplorer)),
            Hit::NewTab => ("Nueva pestaña", Some(A::NewTab)),
            Hit::NewGroup => ("Nuevo grupo", Some(A::NewGroup)),
            Hit::CloseTab(..) => (
                "Cerrar pestaña (clic derecho: más opciones)",
                Some(A::CloseTab),
            ),
            Hit::CloseGroup(_) => ("Cerrar grupo", None),
            Hit::GroupToggle(_) => ("Plegar o desplegar", Some(A::ToggleGroup)),
            Hit::GitLink => ("Abrir la rama en el navegador", Some(A::OpenRemote)),
            Hit::ReviewLink => ("Abrir o crear la PR/MR", Some(A::OpenReview)),
            Hit::LaunchLink => ("Configuraciones de warprust.toml", Some(A::Launch)),
            Hit::Favorite(_) => ("Abrir una pestaña en este favorito", None),
            Hit::PanelEdge(_) => ("Arrastra para cambiar el ancho", None),
            Hit::TabSearch => ("Buscar entre grupos y pestañas", None),
            Hit::PlusMenu => ("Nueva terminal, grupo o reabrir", Some(A::NewTab)),
            Hit::SettingsButton => ("Ajustes", Some(A::Settings)),
            Hit::BlockFilter(..) => ("Filtrar la salida del bloque", None),
            Hit::BlockMenu(..) => ("Más acciones del bloque", None),
            _ => return None,
        })
    }
}

#[derive(Default)]
pub struct Hits(Vec<(Rect, Hit)>);

impl Hits {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn push(&mut self, r: Rect, hit: Hit) {
        self.0.push((r, hit));
    }

    /// Añade una zona por debajo de todas las demás.
    pub fn insert_under(&mut self, r: Rect, hit: Hit) {
        self.0.insert(0, (r, hit));
    }

    /// La última zona añadida gana (lo que se dibuja encima).
    pub fn at(&self, x: f64, y: f64) -> Option<Hit> {
        self.0
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, h)| *h)
    }
}

/// Lo que la interfaz necesita saber del estado de la app.
pub struct View<'a> {
    pub ws: &'a Workspace,
    /// Título visible de cada pestaña: `titles[grupo][pestaña]`.
    pub titles: &'a [Vec<String>],
    /// Pestañas con salida nueva sin ver: `activity[grupo][pestaña]`.
    pub activity: &'a [Vec<bool>],
    /// Pestañas ocultas cuyo último comando falló: `errors[grupo][pestaña]`.
    pub errors: &'a [Vec<bool>],
    pub theme: &'a Theme,
    pub palette_hint: Option<String>,
    pub sidebar_open: bool,
    pub explorer_open: bool,
    /// Búsqueda de pestañas: `Some` mientras se escribe en ella.
    pub tab_query: Option<&'a str>,
    /// Segunda línea de cada pestaña (rama o carpeta).
    pub subtitles: &'a [Vec<String>],
    /// RAM de cada pestaña («1.4 GB»; vacía si no se mide).
    pub mem: &'a [Vec<String>],
}

/// Fila de texto centrada verticalmente en `row`.
fn text_y(m: &Metrics, row: Rect) -> i32 {
    row.y + (row.h.saturating_sub(m.ch) / 2) as i32
}

/// Triángulo de plegado: ▸ (plegado) o ▾ (abierto).
fn disclosure(frame: &mut Frame<'_>, x: i32, cy: i32, size: i32, open: bool, color: u32) {
    if open {
        for r in 0..size {
            let w = (2 * (size - r)) as u32;
            frame.fill_rect(x + r, cy - size / 2 + r, w, 1, color);
        }
    } else {
        for k in -size..=size {
            let w = (size - k.abs()) as u32;
            frame.fill_rect(x + size / 2, cy + k, w, 1, color);
        }
    }
}

fn activity_dot(frame: &mut Frame<'_>, m: &Metrics, row: Rect, x: i32, color: u32) {
    let d = (m.ch / 4).max(3);
    let cy = row.y + (row.h / 2) as i32 - d as i32 / 2;
    frame.fill_rect(x, cy, d, d, color);
}

/// Icono de panel lateral dibujado con rectángulos (no depende de la
/// fuente): un marco con la franja izquierda rellena si está abierto.
fn panel_icon(frame: &mut Frame<'_>, m: &Metrics, area: Rect, open: bool, color: u32) {
    let w = m.cw * 2;
    let h = (m.ch * 3 / 4).max(8);
    let x = area.x + (area.w as i32 - w as i32) / 2;
    let y = area.y + (area.h as i32 - h as i32) / 2;
    frame.outline(Rect::new(x, y, w, h), 1, color);
    let strip = (w / 3).max(2);
    if open {
        frame.fill_rect(x, y, strip, h, color);
    } else {
        frame.fill_rect(x + strip as i32, y, 1, h, color);
    }
}

/// Icono de carpeta (explorador) dibujado con rectángulos.
fn folder_icon(frame: &mut Frame<'_>, m: &Metrics, area: Rect, open: bool, color: u32) {
    let w = m.cw * 2 + m.cw / 2;
    let h = (m.ch * 3 / 4).max(8);
    let x = area.x + (area.w as i32 - w as i32) / 2;
    let y = area.y + (area.h as i32 - h as i32) / 2 + 1;
    let tab = (h / 4).max(2);
    // Pestaña de la carpeta y cuerpo.
    frame.fill_rect(x, y - tab as i32 + 1, w / 2, tab, color);
    if open {
        frame.fill_rect(x, y, w, h, color);
    } else {
        frame.outline(Rect::new(x, y, w, h), 1, color);
    }
}

/// Icono de «menú» (tres rayas) para los ajustes.
fn menu_icon(frame: &mut Frame<'_>, m: &Metrics, area: Rect, color: u32) {
    let w = m.cw * 2;
    let x = area.x + (area.w as i32 - w as i32) / 2;
    let gap = (m.ch / 4).max(3) as i32;
    let cy = area.y + area.h as i32 / 2;
    for k in -1..=1 {
        frame.fill_rect(x, cy + k * gap - 1, w, 2, color);
    }
}

/// Barra superior: mostrar/ocultar grupos y explorador, y ajustes.
pub fn draw_topbar(
    frame: &mut Frame<'_>,
    m: &Metrics,
    area: Rect,
    view: &View<'_>,
    hits: &mut Hits,
) {
    let t = view.theme;
    frame.set_clip(area);
    frame.fill(area, mix(t.chrome, 0, 60));
    frame.fill_rect(area.x, area.bottom() - 1, area.w, 1, t.border);
    let bw = m.cw * 4;
    let mut x = area.x + m.pad as i32;
    for (hit, open) in [
        (Hit::SidebarButton, view.sidebar_open),
        (Hit::ExplorerButton, view.explorer_open),
    ] {
        let b = Rect::new(x, area.y + 2, bw, area.h.saturating_sub(4));
        if open {
            frame.fill(b, mix(t.chrome, t.highlight, 200));
        }
        let c = if open { t.accent } else { t.muted };
        if hit == Hit::SidebarButton {
            panel_icon(frame, m, b, open, c);
        } else {
            folder_icon(frame, m, b, open, c);
        }
        hits.push(b, hit);
        x += bw as i32 + (m.pad / 2) as i32;
    }
    let b = Rect::new(
        area.right() - (bw + m.pad) as i32,
        area.y + 2,
        bw,
        area.h.saturating_sub(4),
    );
    menu_icon(frame, m, b, t.muted);
    hits.push(b, Hit::SettingsButton);
    frame.reset_clip();
}

pub fn draw_sidebar(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    area: Rect,
    view: &View<'_>,
    hits: &mut Hits,
) {
    let t = view.theme;
    frame.set_clip(area);
    frame.fill(area, t.chrome);
    frame.fill_rect(area.right() - 1, area.y, 1, area.h, t.border);

    let cw = m.cw as i32;
    let inner_w = area.w - 1;
    let mut y = area.y + m.pad as i32;

    // Cabecera: búsqueda de pestañas y botón «+», como en Warp.
    let plus_w = 3 * m.cw;
    let header = Rect::new(area.x, y, inner_w, m.row_h);
    let sb = Rect::new(
        area.x + m.pad as i32,
        y + 2,
        inner_w.saturating_sub(plus_w + 3 * m.pad),
        m.row_h.saturating_sub(4),
    );
    let searching = view.tab_query.is_some();
    frame.fill(sb, mix(t.chrome, t.background, 160));
    frame.outline(sb, 1, if searching { t.accent } else { t.border });
    let sty = text_y(m, header);
    let sx = sb.x + m.cw as i32;
    match view.tab_query {
        Some(q) => {
            let used = frame.text(
                font,
                sx,
                sty,
                q,
                t.foreground,
                sb.w.saturating_sub(2 * m.cw),
            );
            frame.fill_rect(sx + used as i32, sty, 2, m.ch, t.cursor);
        }
        None => {
            frame.text(
                font,
                sx,
                sty,
                "Buscar pestañas…",
                t.muted,
                sb.w.saturating_sub(2 * m.cw),
            );
        }
    }
    hits.push(sb, Hit::TabSearch);
    let plus = Rect::new(
        sb.right() + m.pad as i32,
        y + 2,
        plus_w,
        m.row_h.saturating_sub(4),
    );
    frame.fill(plus, mix(t.chrome, t.highlight, 200));
    let pc = plus.x + plus.w as i32 / 2;
    let pcy = plus.y + plus.h as i32 / 2;
    let arm = (m.ch / 3).max(4) as i32;
    frame.fill_rect(pc - arm, pcy - 1, (2 * arm) as u32, 2, t.foreground);
    frame.fill_rect(pc - 1, pcy - arm, 2, (2 * arm) as u32, t.foreground);
    hits.push(plus, Hit::PlusMenu);
    y += (m.row_h + m.pad) as i32;

    let query = view.tab_query.filter(|q| !q.trim().is_empty());
    let pad = m.pad as i32;
    let ch = m.ch as i32;
    // Como en Warp: cada grupo es un bloque teñido con su color y cada
    // pestaña una tarjeta con icono de terminal, título y rama/carpeta.
    let head_h = (2 * m.ch + 2 * m.pad) as i32;
    let card_h = (2 * m.ch + 2 * m.pad) as i32;
    for (gi, g) in view.ws.groups.iter().enumerate() {
        // Con búsqueda: solo los grupos con alguna coincidencia.
        let shown: Vec<usize> = match query {
            Some(q) if crate::commands::fuzzy_score(q, &g.name).is_none() => (0..g.tabs.len())
                .filter(|&ti| crate::commands::fuzzy_score(q, &view.titles[gi][ti]).is_some())
                .collect(),
            _ => (0..g.tabs.len()).collect(),
        };
        if query.is_some() && shown.is_empty() {
            continue;
        }
        let active_group = gi == view.ws.active;
        let gcol = t.group_color(g.color);
        let open = !g.collapsed || query.is_some();
        let block_h = head_h
            + if open {
                shown.len() as i32 * (card_h + pad / 2) + pad / 2
            } else {
                0
            };
        let block = Rect::new(
            area.x + pad / 2,
            y,
            inner_w.saturating_sub(m.pad),
            block_h as u32,
        );
        frame.fill(
            block,
            mix(t.chrome, gcol, if active_group { 60 } else { 34 }),
        );

        // Cabecera del grupo: nombre y número de pestañas.
        let row = Rect::new(block.x, y, block.w, head_h as u32);
        let cy = row.y + row.h as i32 / 2;
        let x0 = row.x + pad;
        disclosure(frame, x0, cy, (m.ch / 5).max(3) as i32, open, t.muted);
        let name_x = x0 + cw * 2;
        let close_w = 2 * m.cw;
        let close_x = row.right() - (close_w + m.pad) as i32;
        let name_max = ((close_x - name_x).max(0) as u32).saturating_sub(m.cw);
        let fg = if active_group {
            t.foreground
        } else {
            mix(t.foreground, t.muted, 110)
        };
        let ty = row.y + pad;
        frame.text(font, name_x, ty, &g.name, fg, name_max);
        let n = g.tabs.len();
        let sub = if n == 1 {
            "1 pestaña".to_string()
        } else {
            format!("{n} pestañas")
        };
        frame.text(font, name_x, ty + ch, &sub, t.muted, name_max);
        let hidden = g.collapsed || !active_group;
        if hidden && view.errors[gi].iter().any(|a| *a) {
            activity_dot(frame, m, row, close_x - cw, t.ansi[1]);
        } else if g.collapsed && view.activity[gi].iter().any(|a| *a) {
            activity_dot(frame, m, row, close_x - cw, gcol);
        }
        if g.pinned {
            // Grupo fijado: sin ×, con una marca de su color.
            let d = (m.ch / 3).max(4);
            frame.fill_rect(close_x + cw / 2, cy - d as i32 / 2, d, d, gcol);
        } else {
            frame.text(font, close_x + cw / 2, cy - ch / 2, "×", t.muted, m.cw);
        }
        hits.push(row, Hit::Group(gi));
        hits.push(
            Rect::new(row.x, row.y, (pad + cw * 2) as u32, row.h),
            Hit::GroupToggle(gi),
        );
        if !g.pinned {
            hits.push(
                Rect::new(close_x, row.y, close_w, row.h),
                Hit::CloseGroup(gi),
            );
        }
        y += head_h;

        if !open {
            y += pad / 2;
            continue;
        }
        for ti in shown {
            let card = Rect::new(
                block.x + pad,
                y,
                block.w.saturating_sub(2 * m.pad),
                card_h as u32,
            );
            let active = active_group && ti == g.active_tab;
            let tcol = g.tabs[ti].color.map_or(gcol, |c| t.group_color(c));
            let bg = if active {
                mix(t.chrome, tcol, 150)
            } else {
                mix(t.chrome, tcol, 55)
            };
            frame.fill(card, bg);
            if active {
                frame.outline(card, 1, tcol);
            }
            // Icono de terminal «>_» en un recuadro.
            let ib = (2 * m.ch).min(card.h.saturating_sub(m.pad)).max(8);
            let icon = Rect::new(
                card.x + pad,
                card.y + (card.h as i32 - ib as i32) / 2,
                ib,
                ib,
            );
            frame.fill(icon, mix(bg, 0, 90));
            frame.text(
                font,
                icon.x + (ib as i32 - 2 * cw) / 2,
                icon.y + (ib as i32 - ch) / 2,
                ">_",
                t.foreground,
                ib,
            );
            let x = icon.right() + pad;
            let close_x = card.right() - (close_w + m.pad / 2) as i32;
            let max = ((close_x - x).max(0) as u32).saturating_sub(m.cw / 2);
            let fg = if active {
                t.foreground
            } else {
                mix(t.foreground, t.muted, 80)
            };
            let tty = card.y + pad;
            frame.text(font, x, tty, &view.titles[gi][ti], fg, max);
            // RAM de la pestaña, a la derecha de la segunda línea. Un GB o
            // más se resalta: suele ser un servidor de desarrollo olvidado.
            let mem = view
                .mem
                .get(gi)
                .and_then(|g| g.get(ti))
                .map_or("", |s| s.as_str());
            let mem_w = if mem.is_empty() {
                0
            } else {
                mem.chars().count() as u32 * m.cw
            };
            let mut sub_max = max;
            if mem_w > 0 && mem_w + 4 * m.cw <= max {
                let heavy = mem.ends_with("GB");
                let col = if heavy { t.ansi[3] } else { mix(fg, bg, 120) };
                frame.text(font, x + (max - mem_w) as i32, tty + ch, mem, col, mem_w);
                sub_max = max - mem_w - m.cw;
            }
            let sub = &view.subtitles[gi][ti];
            if !sub.is_empty() {
                frame.text(font, x, tty + ch, sub, mix(fg, bg, 90), sub_max);
            }
            if view.errors[gi][ti] {
                activity_dot(frame, m, card, close_x - cw / 2, t.ansi[1]);
            } else if view.activity[gi][ti] {
                activity_dot(frame, m, card, close_x - cw / 2, tcol);
            }
            frame.text(
                font,
                close_x + cw / 2,
                card.y + (card.h as i32 - ch) / 2,
                "×",
                t.muted,
                m.cw,
            );
            hits.push(card, Hit::Tab(gi, ti));
            hits.push(
                Rect::new(close_x, card.y, close_w, card.h),
                Hit::CloseTab(gi, ti),
            );
            y += card_h + pad / 2;
        }
        y += pad / 2 + pad;
    }

    let row = Rect::new(area.x, y + m.pad as i32, inner_w, m.row_h);
    frame.text(
        font,
        area.x + m.pad as i32,
        text_y(m, row),
        "+ Nuevo grupo",
        t.muted,
        inner_w,
    );
    hits.push(row, Hit::NewGroup);

    if let Some(hint) = &view.palette_hint {
        let row = Rect::new(area.x, area.bottom() - m.row_h as i32, inner_w, m.row_h);
        if row.y > y + 2 * m.row_h as i32 {
            let label = format!("{hint}  comandos");
            frame.text(
                font,
                area.x + m.pad as i32,
                text_y(m, row),
                &label,
                t.muted,
                inner_w,
            );
        }
    }
    frame.reset_clip();
}

pub fn draw_tabbar(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    area: Rect,
    view: &View<'_>,
    hits: &mut Hits,
) {
    let t = view.theme;
    frame.set_clip(area);
    frame.fill(area, t.chrome);
    frame.fill_rect(area.x, area.bottom() - 1, area.w, 1, t.border);

    let Some(g) = view.ws.group() else {
        frame.reset_clip();
        return;
    };
    let gi = view.ws.active;
    let accent = t.group_color(g.color);

    // A la derecha: nombre del grupo (los avisos salen como toast).
    let right_text = &g.name;
    let right_cells = right_text.chars().count().min(40) as u32;
    let right_w = (right_cells + 3) * m.cw + m.pad;
    let rx = area.right() - right_w as i32;
    let ty = text_y(m, area);
    {
        let sq = (m.ch / 2).max(4);
        let cy = area.y + area.h as i32 / 2 - sq as i32 / 2;
        frame.fill_rect(rx + m.cw as i32 / 2, cy, sq, sq, accent);
        frame.text(
            font,
            rx + (2 * m.cw) as i32,
            ty,
            right_text,
            t.muted,
            right_cells * m.cw,
        );
    }

    let tabs_x = area.x;

    // Pestañas del grupo activo.
    let plus_w = m.cw * 3;
    let avail = (rx - tabs_x).max(0) as u32;
    let avail = avail.saturating_sub(plus_w);
    let n = g.tabs.len().max(1) as u32;
    let natural: Vec<u32> = view.titles[gi]
        .iter()
        .map(|s| ((s.chars().count() as u32 + 5) * m.cw).clamp(10 * m.cw, 26 * m.cw))
        .collect();
    let total: u32 = natural.iter().sum();
    let shrink = total > avail;
    let mut x = tabs_x;
    for (ti, nat) in natural.iter().enumerate() {
        let w = if shrink {
            (avail / n).max(4 * m.cw)
        } else {
            *nat
        };
        let tab = Rect::new(x, area.y, w, area.h);
        let active = ti == g.active_tab;
        if active {
            frame.fill(Rect::new(tab.x, tab.y, tab.w, tab.h), t.background);
            frame.fill_rect(tab.x, tab.y, tab.w, 2, accent);
        }
        frame.fill_rect(
            tab.right() - 1,
            tab.y + m.pad as i32,
            1,
            tab.h - 2 * m.pad,
            t.border,
        );
        let fg = if active { t.foreground } else { t.muted };
        let label_x = tab.x + m.cw as i32;
        let close_x = tab.right() - (2 * m.cw) as i32;
        let max = (close_x - label_x).max(0) as u32;
        frame.text(font, label_x, ty, &view.titles[gi][ti], fg, max);
        if (view.activity[gi][ti] || view.errors[gi][ti]) && !active {
            let accent = if view.errors[gi][ti] {
                t.ansi[1]
            } else {
                accent
            };
            let d = (m.ch / 4).max(3);
            frame.fill_rect(
                close_x + (m.cw / 2) as i32,
                area.y + (area.h / 2) as i32 - d as i32 / 2,
                d,
                d,
                accent,
            );
        } else {
            frame.text(font, close_x, ty, "×", t.muted, m.cw);
        }
        hits.push(tab, Hit::Tab(gi, ti));
        hits.push(
            Rect::new(close_x - (m.cw / 2) as i32, tab.y, 2 * m.cw, tab.h),
            Hit::CloseTab(gi, ti),
        );
        x += w as i32;
    }
    let plus = Rect::new(x, area.y, plus_w, area.h);
    frame.text(font, x + m.cw as i32, ty, "+", t.muted, m.cw);
    hits.push(plus, Hit::NewTab);
    frame.reset_clip();
}

const MAX_ITEMS: usize = 12;

pub fn draw_overlay(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    top: i32,
    overlay: &Overlay,
    theme: &Theme,
    hits: &mut Hits,
) {
    match overlay {
        Overlay::Palette {
            items,
            selected,
            at: Some(at),
            ..
        } => return draw_menu(frame, font, m, *at, items, *selected, theme, hits),
        Overlay::Confirm { message, .. } => {
            return draw_confirm(frame, font, m, top, message, theme, hits);
        }
        _ => {}
    }
    let window = Rect::new(0, 0, frame.width, frame.height);
    let accent = theme.accent;
    // Oscurece lo de detrás para que la paleta destaque.
    frame.tint_rect(window.x, window.y, window.w, window.h, 0, 70);

    let box_w = (72 * m.cw).min(window.w.saturating_sub(4 * m.cw));
    let x = window.x + (window.w as i32 - box_w as i32) / 2;
    let (rows, title) = match overlay {
        Overlay::Palette { filtered, .. } => (1 + filtered.len().clamp(1, MAX_ITEMS), None),
        Overlay::Prompt { title, .. } => (2, Some(title.as_str())),
        Overlay::Confirm { .. } => return,
    };
    let box_h = rows as u32 * m.row_h + 2 * m.pad;
    let outer = Rect::new(x, top, box_w, box_h);
    frame.fill(outer, theme.chrome);
    frame.outline(outer, 1, accent);
    hits.push(outer, Hit::Overlay);

    let inner_x = x + m.pad as i32;
    let inner_w = box_w - 2 * m.pad;
    let mut y = top + m.pad as i32;

    if let Some(title) = title {
        let row = Rect::new(x, y, box_w, m.row_h);
        frame.text(font, inner_x, text_y(m, row), title, theme.muted, inner_w);
        y += m.row_h as i32;
    }

    // Línea de entrada.
    let input = match overlay {
        Overlay::Palette { query, .. } => query,
        Overlay::Prompt { text, .. } => text,
        Overlay::Confirm { .. } => return,
    };
    let row = Rect::new(x, y, box_w, m.row_h);
    let ty = text_y(m, row);
    frame.text(font, inner_x, ty, "›", accent, m.cw);
    let shown_cells = (inner_w / m.cw).saturating_sub(4) as usize;
    let count = input.chars().count();
    let visible: String = input
        .chars()
        .skip(count.saturating_sub(shown_cells))
        .collect();
    let used = frame.text(
        font,
        inner_x + (2 * m.cw) as i32,
        ty,
        &visible,
        theme.foreground,
        inner_w,
    );
    frame.fill_rect(
        inner_x + (2 * m.cw + used) as i32,
        ty,
        2,
        m.ch,
        theme.cursor,
    );
    if input.is_empty() {
        let placeholder = match overlay {
            Overlay::Palette { placeholder, .. } => placeholder.as_str(),
            _ => "Escribe y pulsa Enter (Esc para cancelar)",
        };
        frame.text(
            font,
            inner_x + (3 * m.cw) as i32,
            ty,
            placeholder,
            theme.muted,
            inner_w - 3 * m.cw,
        );
    }
    y += m.row_h as i32;

    let Overlay::Palette {
        items,
        filtered,
        selected,
        ..
    } = overlay
    else {
        return;
    };
    frame.fill_rect(x + 1, y, box_w - 2, 1, theme.border);
    if filtered.is_empty() {
        let row = Rect::new(x, y, box_w, m.row_h);
        frame.text(
            font,
            inner_x,
            text_y(m, row),
            "Sin resultados",
            theme.muted,
            inner_w,
        );
        return;
    }
    let start = selected.saturating_sub(MAX_ITEMS - 1);
    for (pos, &idx) in filtered.iter().enumerate().skip(start).take(MAX_ITEMS) {
        let row = Rect::new(x + 1, y, box_w - 2, m.row_h);
        if pos == *selected {
            frame.fill(row, theme.highlight);
            frame.fill_rect(row.x, row.y, 3, row.h, accent);
        }
        let item = &items[idx];
        let ty = text_y(m, row);
        let hint_cells = item.hint.chars().count() as u32;
        let hint_w = hint_cells * m.cw;
        let label_max = inner_w.saturating_sub(hint_w + 2 * m.cw);
        frame.text(
            font,
            inner_x + m.cw as i32,
            ty,
            &item.label,
            theme.foreground,
            label_max,
        );
        if hint_cells > 0 {
            let hx = x + (box_w - 2 * m.pad - hint_w) as i32;
            frame.text(font, hx, ty, &item.hint, theme.muted, hint_w);
        }
        hits.push(row, Hit::PaletteItem(pos));
        y += m.row_h as i32;
    }
}

/// Círculo relleno (para los colores del menú de grupo).
fn disc(frame: &mut Frame<'_>, cx: i32, cy: i32, r: i32, color: u32) {
    for dy in -r..=r {
        let w = (((r * r - dy * dy) as f64).sqrt()) as i32;
        frame.fill_rect(cx - w, cy + dy, (2 * w + 1) as u32, 1, color);
    }
}

/// Menú contextual: caja pequeña junto al ratón, sin oscurecer el fondo.
/// Una opción con etiqueta «-» es un separador, y las opciones de color de
/// grupo se dibujan juntas como una fila de círculos (como en Warp).
#[allow(clippy::too_many_arguments)]
fn draw_menu(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    (mx, my): (i32, i32),
    items: &[crate::commands::Item],
    selected: usize,
    theme: &Theme,
    hits: &mut Hits,
) {
    use crate::commands::Command;
    let is_sep = |it: &crate::commands::Item| it.label == "-";
    let swatch = |it: &crate::commands::Item| match it.command {
        Command::SetGroupColor(gi, ci) => Some((gi, ci)),
        Command::SetTabColor(_, ti, ci) => Some((ti, ci)),
        _ => None,
    };
    let sep_h = m.pad as i32 + 1;
    let n_swatch = items.iter().filter(|it| swatch(it).is_some()).count();
    let label_cells = items
        .iter()
        .filter(|it| !is_sep(it) && swatch(it).is_none())
        .map(|it| it.label.chars().count() + it.hint.chars().count() + 4)
        .max()
        .unwrap_or(10) as u32;
    let d = (m.ch * 3 / 4).max(10);
    let sw_w = n_swatch as u32 * (d + m.cw) + m.cw;
    let w = (label_cells * m.cw + 2 * m.pad)
        .max(22 * m.cw)
        .max(sw_w + 2 * m.pad);
    let mut h = 2 * m.pad as i32;
    for it in items {
        if is_sep(it) {
            h += sep_h;
        } else if swatch(it).is_none() {
            h += m.row_h as i32;
        }
    }
    if n_swatch > 0 {
        h += (m.row_h + m.pad) as i32;
    }
    let h = h as u32;
    let x = mx.min(frame.width as i32 - w as i32 - 2).max(0);
    let y = my.min(frame.height as i32 - h as i32 - 2).max(0);
    let outer = Rect::new(x, y, w, h);
    frame.tint_rect(x + 3, y + 3, w, h, 0, 90);
    frame.fill(outer, mix(theme.chrome, theme.highlight, 60));
    frame.outline(outer, 1, theme.border);
    hits.push(outer, Hit::Overlay);
    let mut ry = y + m.pad as i32;
    let mut sx = x + (m.pad + m.cw) as i32;
    let sw_y = y + h as i32 - (m.row_h / 2 + m.pad) as i32;
    if n_swatch > 0 {
        frame.fill_rect(
            x + 1,
            sw_y - (m.row_h / 2 + m.pad / 2) as i32,
            w - 2,
            1,
            theme.border,
        );
    }
    for (i, item) in items.iter().enumerate() {
        if is_sep(item) {
            frame.fill_rect(x + 1, ry + sep_h / 2, w - 2, 1, theme.border);
            ry += sep_h;
            continue;
        }
        if let Some((_, ci)) = swatch(item) {
            let r = (d / 2) as i32;
            let cx = sx + r;
            if i == selected || item.hint == "actual" {
                disc(frame, cx, sw_y, r + 3, theme.foreground);
                disc(
                    frame,
                    cx,
                    sw_y,
                    r + 1,
                    mix(theme.chrome, theme.highlight, 60),
                );
            }
            disc(frame, cx, sw_y, r, theme.group_color(ci));
            hits.push(
                Rect::new(sx - 2, sw_y - r - 3, d + 4, d + 6),
                Hit::PaletteItem(i),
            );
            sx += (d + m.cw) as i32;
            continue;
        }
        let row = Rect::new(x + 1, ry, w - 2, m.row_h);
        if i == selected {
            frame.fill(row, theme.highlight);
            frame.fill_rect(row.x, row.y, 2, row.h, theme.accent);
        }
        let ty = text_y(m, row);
        let danger = item.label.starts_with("Cerrar");
        let fg = if danger {
            theme.ansi[1]
        } else {
            theme.foreground
        };
        frame.text(font, x + m.pad as i32 + m.cw as i32, ty, &item.label, fg, w);
        if !item.hint.is_empty() {
            let hw = item.hint.chars().count() as u32 * m.cw;
            let hx = x + (w - m.pad - hw) as i32;
            frame.text(font, hx, ty, &item.hint, theme.muted, hw);
        }
        hits.push(row, Hit::PaletteItem(i));
        ry += m.row_h as i32;
    }
}

/// Diálogo de confirmación con dos botones.
fn draw_confirm(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    top: i32,
    message: &str,
    theme: &Theme,
    hits: &mut Hits,
) {
    let window = Rect::new(0, 0, frame.width, frame.height);
    frame.tint_rect(window.x, window.y, window.w, window.h, 0, 90);
    let cells = message.chars().count() as u32 + 4;
    let w = (cells * m.cw + 2 * m.pad).clamp(40 * m.cw, window.w.saturating_sub(4 * m.cw).max(10));
    let h = 3 * m.row_h + 2 * m.pad;
    let x = (window.w as i32 - w as i32) / 2;
    let outer = Rect::new(x, top, w, h);
    frame.fill(outer, theme.chrome);
    frame.outline(outer, 1, theme.accent);
    hits.push(outer, Hit::Overlay);
    let ix = x + (m.pad + m.cw) as i32;
    let row = Rect::new(x, top + m.pad as i32, w, m.row_h);
    frame.text(
        font,
        ix,
        text_y(m, row),
        message,
        theme.foreground,
        w - 2 * m.cw,
    );

    // Botones a la derecha: [Cancelar] [Aceptar]
    let by = top + (m.pad + 3 * m.row_h / 2) as i32;
    let bh = m.row_h;
    let ok_label = "Aceptar  ⏎";
    let no_label = "Cancelar  Esc";
    let ok_w = (ok_label.chars().count() as u32 + 2) * m.cw;
    let no_w = (no_label.chars().count() as u32 + 2) * m.cw;
    let ok = Rect::new(outer.right() - (ok_w + m.pad + m.cw) as i32, by, ok_w, bh);
    let no = Rect::new(ok.x - (no_w + m.cw) as i32, by, no_w, bh);
    frame.fill(ok, theme.accent);
    frame.text(
        font,
        ok.x + m.cw as i32,
        text_y(m, ok),
        ok_label,
        theme.background,
        ok_w,
    );
    frame.outline(no, 1, theme.border);
    frame.text(
        font,
        no.x + m.cw as i32,
        text_y(m, no),
        no_label,
        theme.muted,
        no_w,
    );
    hits.push(ok, Hit::PaletteItem(0));
    hits.push(no, Hit::Cancel);
}

/// Aviso breve (toast) abajo a la derecha de `area`.
pub fn draw_toast(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    area: Rect,
    text: &str,
    theme: &Theme,
) {
    let cells = text.chars().count().min(90) as u32;
    let w = (cells + 4) * m.cw;
    let h = m.row_h + m.pad;
    let x = area.right() - w as i32 - (2 * m.pad) as i32;
    let y = area.bottom() - h as i32 - (2 * m.pad) as i32;
    let r = Rect::new(x.max(area.x), y, w.min(area.w), h);
    frame.tint_rect(r.x + 3, r.y + 3, r.w, r.h, 0, 90);
    frame.fill(r, mix(theme.chrome, theme.highlight, 100));
    frame.outline(r, 1, theme.border);
    frame.fill_rect(r.x, r.y, 3, r.h, theme.accent);
    frame.text(
        font,
        r.x + (2 * m.cw) as i32,
        text_y(m, r),
        text,
        theme.foreground,
        cells * m.cw,
    );
}

/// Etiqueta flotante junto al ratón (tooltips y lo que se arrastra).
pub fn draw_label(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    (mx, my): (i32, i32),
    text: &str,
    theme: &Theme,
) {
    let cells = text.chars().count().min(80) as u32;
    let w = (cells + 2) * m.cw;
    let h = m.ch + m.pad;
    let x = (mx + 12).min(frame.width as i32 - w as i32 - 2).max(0);
    let mut y = my + 18;
    if y + h as i32 > frame.height as i32 {
        y = my - h as i32 - 4;
    }
    let r = Rect::new(x, y, w, h);
    frame.fill(r, mix(theme.chrome, theme.highlight, 160));
    frame.outline(r, 1, theme.border);
    frame.text(
        font,
        x + m.cw as i32,
        y + (m.pad / 2) as i32,
        text,
        theme.foreground,
        cells * m.cw,
    );
}

/// Selector en línea bajo el cursor del panel (como el de Warp al escribir `cd`).
#[allow(clippy::too_many_arguments)]
pub fn draw_picker(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    (cx, cy): (i32, i32),
    pane: Rect,
    p: &crate::picker::Picker,
    theme: &Theme,
    hits: &mut Hits,
) {
    const SHOWN: usize = 10;
    let rows = p.entries.len().clamp(1, SHOWN) as u32 + 2;
    let w = (46 * m.cw)
        .min(pane.w.saturating_sub(2 * m.cw))
        .max(20 * m.cw);
    let h = rows * m.row_h;
    let x = cx
        .min(pane.right() - w as i32 - m.cw as i32)
        .max(pane.x + 2);
    // Debajo del cursor si cabe; si no, encima.
    let y = if cy + h as i32 <= pane.bottom() {
        cy
    } else {
        (cy - m.ch as i32 - h as i32).max(pane.y)
    };
    let outer = Rect::new(x, y, w, h);
    frame.set_clip(pane);
    frame.tint_rect(x + 3, y + 3, w, h, 0, 90);
    frame.fill(outer, mix(theme.chrome, theme.highlight, 60));
    frame.outline(outer, 1, theme.border);
    hits.push(outer, Hit::Overlay);
    let ix = x + m.cw as i32;
    let inner = w - 2 * m.cw;

    let head = Rect::new(x, y, w, m.row_h);
    let title = if p.base.is_empty() {
        p.kind.title().to_string()
    } else {
        format!("{} · {}", p.kind.title(), p.base)
    };
    frame.text(font, ix, text_y(m, head), &title, theme.muted, inner);
    frame.fill_rect(x + 1, head.bottom() - 1, w - 2, 1, theme.border);

    let mut ry = head.bottom();
    if p.entries.is_empty() {
        let r = Rect::new(x, ry, w, m.row_h);
        frame.text(
            font,
            ix,
            text_y(m, r),
            "Sin coincidencias",
            theme.muted,
            inner,
        );
        ry += m.row_h as i32;
    }
    let start = p.selected.saturating_sub(SHOWN - 1);
    for (i, e) in p.entries.iter().enumerate().skip(start).take(SHOWN) {
        let r = Rect::new(x + 1, ry, w - 2, m.row_h);
        if i == p.selected {
            frame.fill(r, theme.highlight);
            frame.fill_rect(r.x, r.y, 2, r.h, theme.accent);
        }
        let ty = text_y(m, r);
        let fg = if e.is_dir {
            theme.accent
        } else {
            theme.foreground
        };
        let hw = e.hint.chars().count() as u32 * m.cw;
        frame.text(font, ix, ty, &e.label, fg, inner.saturating_sub(hw + m.cw));
        frame.text(
            font,
            x + (w - m.cw - hw) as i32,
            ty,
            e.hint,
            theme.muted,
            hw,
        );
        hits.push(r, Hit::PickerItem(i));
        ry += m.row_h as i32;
    }
    let foot = Rect::new(x, ry, w, m.row_h);
    frame.fill_rect(x + 1, foot.y, w - 2, 1, theme.border);
    let help = if p.kind == crate::picker::Kind::Dirs {
        "↑↓ elegir · Tab completar · Enter ir · Esc"
    } else {
        "↑↓ elegir · Tab/Enter completar · Esc"
    };
    frame.text(font, ix, text_y(m, foot), help, theme.muted, inner);
    frame.reset_clip();
}

/// Barra de desplazamiento fina en el borde derecho de un panel.
pub fn draw_scrollbar(
    frame: &mut Frame<'_>,
    pane: Rect,
    total: usize,
    shown: usize,
    offset: usize,
    color: u32,
) {
    if total <= shown || pane.h < 20 {
        return;
    }
    let track = pane.h as f64 - 4.0;
    let h = (track * shown as f64 / total as f64).max(16.0);
    // `offset` = filas por encima del final que se están viendo.
    let top = (track - h) * (1.0 - offset as f64 / (total - shown) as f64);
    frame.tint_rect(
        pane.right() - 6,
        pane.y + 2 + top as i32,
        4,
        h as u32,
        color,
        150,
    );
}

// ---------------------------------------------------------------------------
// Fase 2: explorador y barra de contexto
// ---------------------------------------------------------------------------

pub struct ExplorerView<'a> {
    pub explorer: &'a Explorer,
    pub git: Option<&'a GitInfo>,
    pub favorites: &'a [String],
    pub focused: bool,
    pub theme: &'a Theme,
    pub accent: u32,
    /// Hay una Nerd Font: iconos de Material Design en el árbol.
    pub nerd: bool,
}

fn state_color(t: &Theme, s: FileState) -> u32 {
    match s {
        FileState::Modified => t.ansi[3],
        FileState::Staged => t.ansi[2],
        FileState::Untracked => t.ansi[6],
        FileState::Deleted => t.ansi[1],
    }
}

/// Dibuja el explorador. Devuelve cuántas filas del árbol caben.
pub fn draw_explorer(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    area: Rect,
    v: &ExplorerView<'_>,
    hits: &mut Hits,
) -> usize {
    let t = v.theme;
    frame.set_clip(area);
    frame.fill(area, mix(t.chrome, t.background, 128));
    frame.fill_rect(area.right() - 1, area.y, 1, area.h, t.border);
    hits.push(area, Hit::Explorer);

    let x0 = area.x + m.pad as i32;
    let inner_w = area.w - 1 - 2 * m.pad;
    let rh = m.row_h as i32;
    let mut y = area.y;
    let row = |y: i32| Rect::new(area.x, y, area.w - 1, m.row_h);

    // Cabecera: nombre del proyecto.
    let name = v
        .explorer
        .root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| v.explorer.root.display().to_string());
    let r = row(y);
    let title_color = if v.focused {
        t.foreground
    } else {
        mix(t.foreground, t.muted, 90)
    };
    frame.text(
        font,
        x0,
        text_y(m, r),
        &name.to_uppercase(),
        title_color,
        inner_w - 3 * m.cw,
    );
    let close = Rect::new(r.right() - (3 * m.cw) as i32, r.y, 3 * m.cw, r.h);
    frame.text(
        font,
        close.x + m.cw as i32,
        text_y(m, r),
        "×",
        t.muted,
        m.cw,
    );
    hits.push(close, Hit::ExplorerButton);
    frame.fill_rect(r.x, r.bottom() - 1, r.w, 1, t.border);
    y += rh;

    // Lanzadores del proyecto (warprust.toml en la raíz).
    let has_launch = v
        .explorer
        .rows
        .iter()
        .any(|r| r.depth == 0 && !r.is_dir && r.name == crate::launch::FILE);
    if has_launch {
        let r = row(y);
        frame.text(
            font,
            x0,
            text_y(m, r),
            "Lanzar… (warprust.toml)",
            v.accent,
            inner_w,
        );
        hits.push(r, Hit::LaunchLink);
        y += rh;
    }

    // Favoritos.
    if !v.favorites.is_empty() {
        let r = row(y);
        frame.text(font, x0, text_y(m, r), "FAVORITOS", t.muted, inner_w);
        y += rh;
        for (i, fav) in v.favorites.iter().enumerate() {
            let r = row(y);
            let label = if fav.is_empty() { "." } else { fav.as_str() };
            frame.text(
                font,
                x0 + m.cw as i32,
                text_y(m, r),
                label,
                v.accent,
                inner_w - m.cw,
            );
            hits.push(r, Hit::Favorite(i));
            y += rh;
        }
    }

    // Árbol.
    let r = row(y);
    let hint = if v.explorer.show_hidden {
        "ARCHIVOS (+ocultos)"
    } else {
        "ARCHIVOS"
    };
    frame.text(font, x0, text_y(m, r), hint, t.muted, inner_w);
    y += rh;

    // La información del repositorio va al fondo de la columna.
    let git_rows = v.git.map_or(0, |g| {
        if g.error.is_some() {
            1
        } else {
            2 + if g.last_commit.is_some() { 2 } else { 0 }
                + g.remote.as_ref().map_or(0, |r| {
                    1 + i32::from(g.branch.is_some() && r.review_url("x").is_some())
                })
        }
    });
    let git_top = if git_rows > 0 {
        (area.bottom() - git_rows * rh - m.pad as i32).max(y + rh)
    } else {
        area.bottom()
    };
    let visible = ((git_top - y).max(0) / rh) as usize;
    let rows = &v.explorer.rows;
    if rows.is_empty() {
        let r = row(y);
        frame.text(font, x0, text_y(m, r), "(carpeta vacía)", t.muted, inner_w);
    }
    for (i, item) in rows
        .iter()
        .enumerate()
        .skip(v.explorer.scroll)
        .take(visible)
    {
        let r = row(y);
        let selected = i == v.explorer.selected;
        if selected {
            if v.focused {
                frame.fill(r, t.highlight);
                frame.fill_rect(r.x, r.y, 2, r.h, v.accent);
            } else {
                frame.fill(r, mix(t.chrome, t.highlight, 120));
            }
        }
        let ix = x0 + (item.depth as u32 * 2 * m.cw) as i32;
        let cy = r.y + r.h as i32 / 2;
        if item.is_dir {
            let size = (m.ch / 4).max(3) as i32;
            disclosure(frame, ix, cy, size, item.expanded, t.muted);
            hits.push(
                Rect::new(r.x, r.y, (ix - r.x) as u32 + 2 * m.cw, r.h),
                Hit::ExplorerToggle(i),
            );
        }
        let state = v.git.and_then(|g| {
            let rel = v.explorer.relative(&item.path)?;
            g.state_of(&rel, item.is_dir)
        });
        let color = match state {
            Some(s) => state_color(t, s),
            None if item.more > 0 => t.muted,
            None if item.is_dir => t.foreground,
            None => mix(t.foreground, t.muted, 100),
        };
        // Icono del tipo de archivo (Material Design, como en VS Code).
        let icx = ix + (2 * m.cw) as i32;
        let (glyph, icolor) = crate::icons::for_entry(&item.name, item.is_dir, item.expanded);
        let icolor = if item.more > 0 { t.muted } else { icolor };
        if v.nerd {
            frame.glyph(font, icx, text_y(m, r), glyph, false, icolor);
        } else if item.is_dir {
            folder_icon(
                frame,
                m,
                Rect::new(icx, r.y, 2 * m.cw, r.h),
                item.expanded,
                icolor,
            );
        } else {
            let s = (m.ch / 2).max(5);
            frame.fill_rect(
                icx + (m.cw as i32 - s as i32 / 2),
                r.y + (r.h as i32 - s as i32) / 2,
                s * 3 / 4,
                s,
                icolor,
            );
        }
        let nx = icx + (2 * m.cw) as i32 + (m.cw / 2) as i32;
        let max = (area.right() - nx - m.pad as i32).max(0) as u32;
        frame.text(font, nx, text_y(m, r), &item.name, color, max);
        hits.push(r, Hit::ExplorerRow(i));
        y += rh;
    }
    let _ = y;
    if git_rows > 0 {
        let mut y = git_top;
        frame.fill(
            Rect::new(area.x, y, area.w - 1, (area.bottom() - y).max(0) as u32),
            t.chrome,
        );
        frame.fill_rect(area.x, y, area.w - 1, 1, t.border);
        y += (m.pad / 2) as i32;
        if let Some(g) = v.git {
            if let Some(err) = &g.error {
                let r = row(y);
                frame.text(
                    font,
                    x0,
                    text_y(m, r),
                    &format!("git: {err}"),
                    t.ansi[1],
                    inner_w,
                );
                y += rh;
            } else {
                let r = row(y);
                let ty = text_y(m, r);
                let branch = g
                    .branch
                    .clone()
                    .unwrap_or_else(|| format!("({})", g.head_short.clone().unwrap_or_default()));
                let mut x = x0;
                x += frame.text(font, x, ty, &branch, v.accent, inner_w) as i32;
                if g.upstream.is_some() {
                    let sync = format!("  ↑{} ↓{}", g.ahead, g.behind);
                    let c = if g.ahead + g.behind > 0 {
                        t.foreground
                    } else {
                        t.muted
                    };
                    frame.text(font, x, ty, &sync, c, (area.right() - x).max(0) as u32);
                } else if g.branch.is_some() {
                    frame.text(
                        font,
                        x,
                        ty,
                        "  sin remoto",
                        t.muted,
                        (area.right() - x).max(0) as u32,
                    );
                }
                y += rh;

                let r = row(y);
                let ty = text_y(m, r);
                if g.is_dirty() {
                    let mut x = x0;
                    for (n, label, color) in [
                        (g.modified, "~", t.ansi[3]),
                        (g.staged, "+", t.ansi[2]),
                        (g.untracked, "?", t.ansi[6]),
                    ] {
                        if n > 0 {
                            let s = format!("{label}{n} ");
                            x += frame.text(font, x, ty, &s, color, inner_w) as i32;
                        }
                    }
                    if g.stash > 0 {
                        frame.text(
                            font,
                            x,
                            ty,
                            &format!(" stash {}", g.stash),
                            t.muted,
                            inner_w,
                        );
                    }
                } else {
                    let s = if g.stash > 0 {
                        format!("sin cambios  stash {}", g.stash)
                    } else {
                        "sin cambios".to_string()
                    };
                    frame.text(font, x0, ty, &s, t.muted, inner_w);
                }
                y += rh;

                if let Some((id, summary, author, time)) = &g.last_commit {
                    let r = row(y);
                    let s = format!("{id} {summary}");
                    frame.text(font, x0, text_y(m, r), &s, t.foreground, inner_w);
                    y += rh;
                    let r = row(y);
                    let s = format!("{author} · {}", crate::git::ago(*time));
                    frame.text(font, x0, text_y(m, r), &s, t.muted, inner_w);
                    y += rh;
                }

                if let Some(remote) = &g.remote {
                    let r = row(y);
                    frame.text(font, x0, text_y(m, r), &remote.label, v.accent, inner_w);
                    frame.fill_rect(
                        x0,
                        text_y(m, r) + m.ch as i32 - 1,
                        (remote.label.chars().count() as u32 * m.cw).min(inner_w),
                        1,
                        mix(t.chrome, v.accent, 120),
                    );
                    hits.push(r, Hit::GitLink);
                    y += rh;
                    if g.branch.is_some() && remote.review_url("x").is_some() {
                        let label = match remote.forge {
                            crate::git::Forge::GitLab => "Abrir merge request",
                            _ => "Abrir pull request",
                        };
                        let r = row(y);
                        frame.text(font, x0, text_y(m, r), label, t.muted, inner_w);
                        hits.push(r, Hit::ReviewLink);
                        y += rh;
                    }
                }
            }
        }

        let _ = y;
    }
    frame.reset_clip();
    visible
}

/// RAM para la barra de estado.
pub struct MemStatus {
    /// Pestaña con foco: total y desglose («node ×3 1.2 GB · java 300 MB»).
    pub tab: Option<(String, String)>,
    /// warprust solo.
    pub own: String,
    /// warprust y todo lo que ha lanzado (lo que suma el Administrador de tareas).
    pub all: String,
}

pub struct StatusView<'a> {
    pub dir: Option<String>,
    pub git: Option<&'a GitInfo>,
    pub node: Option<&'a str>,
    pub last_exit: Option<i32>,
    pub mem: Option<&'a MemStatus>,
    pub theme: &'a Theme,
    pub accent: u32,
}

/// Barra inferior con el contexto del panel con foco, en «chips» como la
/// zona de entrada de Warp: carpeta, rama, cambios, Node y último resultado.
pub fn draw_status(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    area: Rect,
    v: &StatusView<'_>,
) {
    let t = v.theme;
    frame.set_clip(area);
    frame.fill(area, t.chrome);
    frame.fill_rect(area.x, area.y, area.w, 1, t.border);
    let ty = text_y(m, area);
    let chip_h = (m.ch + m.pad).min(area.h.saturating_sub(2));
    let chip_y = area.y + (area.h as i32 - chip_h as i32) / 2;
    let pad = m.cw as i32;
    // Dibuja un chip con varios trozos de texto de colores y devuelve su ancho.
    let chip = |frame: &mut Frame<'_>, font: &mut FontCache, x: i32, parts: &[(&str, u32)]| {
        let cells: usize = parts.iter().map(|(s, _)| s.chars().count()).sum();
        let w = (cells as u32).min(60) * m.cw + 2 * m.cw;
        let r = Rect::new(x, chip_y, w, chip_h);
        frame.fill(r, mix(t.chrome, t.highlight, 140));
        frame.outline(r, 1, t.border);
        let mut tx = x + pad;
        for (s, c) in parts {
            tx += frame.text(font, tx, ty, s, *c, (r.right() - tx).max(0) as u32) as i32;
        }
        w as i32
    };
    let mut x = area.x + m.pad as i32;
    let gap = m.cw as i32;

    if let Some(dir) = &v.dir {
        x += chip(frame, font, x, &[(dir, t.foreground)]) + gap;
    }
    if let Some(g) = v.git
        && g.error.is_none()
    {
        let branch = g
            .branch
            .clone()
            .unwrap_or_else(|| g.head_short.clone().unwrap_or_default());
        let sync = if g.ahead + g.behind > 0 {
            format!(" ↑{} ↓{}", g.ahead, g.behind)
        } else {
            String::new()
        };
        x += chip(
            frame,
            font,
            x,
            &[(&branch, v.accent), (&sync, t.foreground)],
        ) + gap;
        let parts: Vec<(String, u32)> = [
            (g.modified, "~", t.ansi[3]),
            (g.staged, "+", t.ansi[2]),
            (g.untracked, "?", t.ansi[6]),
        ]
        .into_iter()
        .filter(|(n, ..)| *n > 0)
        .enumerate()
        .map(|(i, (n, l, c))| (format!("{}{l}{n}", if i > 0 { " " } else { "" }), c))
        .collect();
        if !parts.is_empty() {
            let refs: Vec<(&str, u32)> = parts.iter().map(|(s, c)| (s.as_str(), *c)).collect();
            x += chip(frame, font, x, &refs) + gap;
        }
    }
    if let Some(node) = v.node {
        x += chip(frame, font, x, &[("node ", t.muted), (node, t.ansi[2])]) + gap;
    }

    // A la derecha: último comando y, a su izquierda, la RAM.
    let mut right = area.right() - m.pad as i32;
    let width = |parts: &[(&str, u32)]| {
        let cells: usize = parts.iter().map(|(s, _)| s.chars().count()).sum();
        ((cells as u32).min(60) * m.cw + 2 * m.cw) as i32
    };
    if let Some(code) = v.last_exit {
        let (s, c) = if code == 0 {
            ("✓ ok".to_string(), t.ansi[2])
        } else {
            (format!("✗ salida {code}"), t.ansi[1])
        };
        let parts = [(s.as_str(), c)];
        right -= width(&parts);
        chip(frame, font, right, &parts);
        right -= gap;
    }
    // Sin pisar los chips de la izquierda.
    let half = x;
    if let Some(mem) = v.mem {
        // De más a menos detalle; se usa la primera combinación que cabe.
        // La RAM de la pestaña tiene prioridad sobre la de warprust.
        let app_full = [
            ("warprust ", t.muted),
            (mem.own.as_str(), t.foreground),
            (" · total ", t.muted),
            (mem.all.as_str(), t.foreground),
        ];
        let app_short = [("warprust ", t.muted), (mem.own.as_str(), t.foreground)];
        let (total, detail) = mem
            .tab
            .as_ref()
            .map_or(("", ""), |(a, b)| (a.as_str(), b.as_str()));
        let col = if total.ends_with("GB") {
            t.ansi[3]
        } else {
            t.foreground
        };
        let tab_full = [
            ("pestaña ", t.muted),
            (total, col),
            ("  ", t.muted),
            (detail, t.muted),
        ];
        let tab_short = [("pestaña ", t.muted), (total, col)];
        let has_tab = !total.is_empty();
        let has_detail = has_tab && !detail.is_empty();
        type Parts<'p> = &'p [(&'p str, u32)];
        let none: Parts<'_> = &[];
        let options: [(Parts<'_>, Parts<'_>, bool); 6] = [
            (&tab_full, &app_full, has_detail),
            (&tab_short, &app_full, has_tab),
            (&tab_full, &app_short, has_detail),
            (&tab_short, &app_short, has_tab),
            (&tab_short, none, has_tab),
            (none, &app_short, true),
        ];
        let w = |parts: &[(&str, u32)]| {
            if parts.is_empty() {
                0
            } else {
                width(parts) + gap
            }
        };
        if let Some((tab, app, _)) = options
            .iter()
            .find(|(tab, app, ok)| *ok && right + gap - w(tab) - w(app) >= half)
        {
            for parts in [*app, *tab] {
                if !parts.is_empty() {
                    right -= width(parts);
                    chip(frame, font, right, parts);
                    right -= gap;
                }
            }
        }
    }
    frame.reset_clip();
}

/// Botones de la cabecera de un bloque: embudo (filtrar) y «⋮» (menú).
#[allow(clippy::too_many_arguments)]
pub fn draw_block_tools(
    frame: &mut Frame<'_>,
    m: &Metrics,
    pane: Rect,
    row_y: i32,
    row_h: u32,
    ids: (PaneId, u32),
    filtering: bool,
    theme: &Theme,
    hits: &mut Hits,
) {
    let size = row_h.max(m.ch);
    let right = pane.right() - m.term_pad as i32 - m.cw as i32 / 2;
    let menu = Rect::new(right - size as i32, row_y, size, row_h);
    let filter = Rect::new(menu.x - size as i32 - 4, row_y, size, row_h);
    frame.set_clip(pane);
    let color = if filtering {
        theme.accent
    } else {
        theme.foreground
    };
    // Embudo: un trapecio de líneas que se estrechan y un pie.
    let fw = (size * 2 / 3) as i32;
    let fx = filter.x + (size as i32 - fw) / 2;
    let fy = filter.y + (row_h as i32 - fw) / 2;
    let top = fw * 2 / 3;
    for k in 0..top {
        let inset = k * (fw / 2 - 2) / top.max(1);
        frame.fill_rect(fx + inset, fy + k, (fw - 2 * inset) as u32, 1, color);
    }
    frame.fill_rect(
        fx + fw / 2 - 1,
        fy + top,
        3,
        (fw - top).max(2) as u32,
        color,
    );
    // Tres puntos verticales.
    let r = (size / 12).max(1) as i32;
    let cx = menu.x + menu.w as i32 / 2;
    let cy = menu.y + menu.h as i32 / 2;
    let gap = (size as i32 / 4).max(3);
    for k in -1..=1 {
        disc(frame, cx, cy + k * gap, r, theme.foreground);
    }
    frame.reset_clip();
    hits.push(filter, Hit::BlockFilter(ids.0, ids.1));
    hits.push(menu, Hit::BlockMenu(ids.0, ids.1));
}

/// Caja de filtro desplegada bajo los botones de un bloque (como en Warp).
#[allow(clippy::too_many_arguments)]
pub fn draw_block_filter(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    pane: Rect,
    below_y: i32,
    search: &crate::app::Search,
    theme: &Theme,
) {
    let w = (40 * m.cw).min(pane.w.saturating_sub(2 * m.cw));
    let h = m.row_h + m.pad;
    let x = pane.right() - w as i32 - (m.term_pad + m.cw) as i32;
    let y = below_y.clamp(pane.y, pane.bottom() - h as i32);
    let r = Rect::new(x, y, w, h);
    frame.set_clip(pane);
    frame.tint_rect(x + 3, y + 3, w, h, 0, 90);
    frame.fill(r, mix(theme.chrome, theme.highlight, 60));
    frame.outline(r, 1, theme.accent);
    let ty = text_y(m, r);
    let ix = x + m.cw as i32;
    let info = format!("{}  Esc", search.matches);
    let iw = info.chars().count() as u32 * m.cw;
    let used = frame.text(
        font,
        ix,
        ty,
        &search.query,
        theme.foreground,
        w.saturating_sub(iw + 3 * m.cw),
    );
    frame.fill_rect(ix + used as i32, ty, 2, m.ch, theme.cursor);
    if search.query.is_empty() {
        frame.text(
            font,
            ix + m.cw as i32,
            ty,
            "Filtrar la salida…",
            theme.muted,
            w / 2,
        );
    }
    frame.text(
        font,
        r.right() - (iw + m.cw) as i32,
        ty,
        &info,
        theme.muted,
        iw,
    );
    frame.reset_clip();
}

/// Barra de búsqueda al pie de un panel.
pub fn draw_search(
    frame: &mut Frame<'_>,
    font: &mut FontCache,
    m: &Metrics,
    pane: Rect,
    search: &crate::app::Search,
    theme: &Theme,
    accent: u32,
) {
    let h = m.row_h;
    let bar = Rect::new(pane.x, pane.bottom() - h as i32, pane.w, h);
    frame.set_clip(pane);
    frame.fill(bar, theme.chrome);
    frame.fill_rect(bar.x, bar.y, bar.w, 1, accent);
    let ty = text_y(m, bar);
    let mut x = bar.x + m.pad as i32;
    x += frame.text(font, x, ty, "Buscar ›", theme.muted, bar.w) as i32 + m.cw as i32;
    let used = frame.text(font, x, ty, &search.query, theme.foreground, bar.w / 2);
    frame.fill_rect(x + used as i32, ty, 2, m.ch, theme.cursor);
    let info = if search.query.is_empty() {
        "escribe para filtrar · Esc cierra".to_string()
    } else if search.matches == 1 {
        "1 línea · Esc cierra".to_string()
    } else {
        format!("{} líneas · Esc cierra", search.matches)
    };
    let w = info.chars().count() as u32 * m.cw;
    let ix = bar.right() - m.pad as i32 - w as i32;
    if ix > x + used as i32 + m.cw as i32 {
        frame.text(font, ix, ty, &info, theme.muted, w + m.cw);
    }
    frame.reset_clip();
}
