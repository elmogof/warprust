//! Modelo de la ventana: **grupos** (proyecto o temática) → **pestañas** →
//! árbol de **paneles**. Aquí no hay sesiones ni píxeles: solo estructura e
//! índices, para poder probarla y guardarla en `state.toml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::layout::{Axis, Layout, PaneId};
use crate::theme::{GROUP_COLORS, group_color_index};

#[derive(Clone, Debug)]
pub struct Tab {
    /// Nombre puesto por el usuario; si no hay, se muestra el título del shell.
    pub name: Option<String>,
    pub layout: Layout,
    pub focus: PaneId,
    /// Color propio de la pestaña (índice en `GROUP_COLORS`); `None` = el del grupo.
    pub color: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    /// Índice en `GROUP_COLORS`.
    pub color: usize,
    pub collapsed: bool,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    /// Fijado arriba y sin botón de cerrar.
    pub pinned: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Workspace {
    pub groups: Vec<Group>,
    pub active: usize,
}

/// Qué quedó después de cerrar un panel.
#[derive(Debug, PartialEq, Eq)]
pub enum Closed {
    Pane,
    Tab,
    Group,
    Everything,
}

impl Workspace {
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    pub fn group(&self) -> Option<&Group> {
        self.groups.get(self.active)
    }

    pub fn group_mut(&mut self) -> Option<&mut Group> {
        self.groups.get_mut(self.active)
    }

    pub fn tab(&self) -> Option<&Tab> {
        let g = self.group()?;
        g.tabs.get(g.active_tab)
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        let g = self.group_mut()?;
        g.tabs.get_mut(g.active_tab)
    }

    pub fn focused(&self) -> Option<PaneId> {
        self.tab().map(|t| t.focus)
    }

    /// Crea un grupo con una pestaña de un panel y lo activa.
    pub fn add_group(&mut self, name: String, pane: PaneId) -> usize {
        let used: Vec<usize> = self.groups.iter().map(|g| g.color).collect();
        let color = (0..GROUP_COLORS.len())
            .find(|c| !used.contains(c))
            .unwrap_or(self.groups.len() % GROUP_COLORS.len());
        self.groups.push(Group {
            name,
            color,
            collapsed: false,
            pinned: false,
            tabs: vec![Tab::single(pane)],
            active_tab: 0,
        });
        self.active = self.groups.len() - 1;
        self.active
    }

    /// Mueve la pestaña activa a un grupo nuevo llamado `name`.
    pub fn move_tab_to_new_group(&mut self, name: String) {
        if self.tab().is_none() {
            return;
        }
        let used: Vec<usize> = self.groups.iter().map(|g| g.color).collect();
        let color = (0..GROUP_COLORS.len())
            .find(|c| !used.contains(c))
            .unwrap_or(self.groups.len() % GROUP_COLORS.len());
        self.groups.push(Group {
            name,
            color,
            collapsed: false,
            pinned: false,
            tabs: Vec::new(),
            active_tab: 0,
        });
        self.move_tab_to(self.groups.len() - 1);
    }

    /// Nombre libre del estilo «Grupo 3».
    pub fn next_group_name(&self) -> String {
        (1..)
            .map(|n| format!("Grupo {n}"))
            .find(|n| !self.groups.iter().any(|g| &g.name == n))
            .unwrap()
    }

    /// Añade una pestaña al grupo activo, justo después de la actual.
    pub fn add_tab(&mut self, pane: PaneId) {
        let Some(g) = self.group_mut() else {
            return;
        };
        let at = (g.active_tab + 1).min(g.tabs.len());
        g.tabs.insert(at, Tab::single(pane));
        g.active_tab = at;
        g.collapsed = false;
    }

    pub fn split(&mut self, new: PaneId, axis: Axis) -> bool {
        let Some(tab) = self.tab_mut() else {
            return false;
        };
        let ok = tab.layout.split(tab.focus, new, axis);
        if ok {
            tab.focus = new;
        }
        ok
    }

    /// Dónde está un panel: (grupo, pestaña).
    pub fn find(&self, pane: PaneId) -> Option<(usize, usize)> {
        self.groups.iter().enumerate().find_map(|(gi, g)| {
            g.tabs
                .iter()
                .position(|t| t.layout.contains(pane))
                .map(|ti| (gi, ti))
        })
    }

    /// Quita un panel; si era el último de su pestaña se cierra la pestaña, y
    /// si era la última del grupo se cierra el grupo.
    pub fn remove_pane(&mut self, pane: PaneId) -> Option<Closed> {
        let (gi, ti) = self.find(pane)?;
        let tab = &mut self.groups[gi].tabs[ti];
        if tab.layout.remove(pane) {
            if tab.focus == pane {
                tab.focus = tab.layout.panes()[0];
            }
            return Some(Closed::Pane);
        }
        Some(self.remove_tab(gi, ti))
    }

    /// Quita una pestaña (los paneles los cierra quien llama).
    pub fn remove_tab(&mut self, gi: usize, ti: usize) -> Closed {
        let g = &mut self.groups[gi];
        g.tabs.remove(ti);
        if !g.tabs.is_empty() {
            if g.active_tab > ti || g.active_tab >= g.tabs.len() {
                g.active_tab = g.active_tab.saturating_sub(1);
            }
            return Closed::Tab;
        }
        self.remove_group(gi);
        if self.groups.is_empty() {
            Closed::Everything
        } else {
            Closed::Group
        }
    }

    pub fn remove_group(&mut self, gi: usize) -> Vec<PaneId> {
        let g = self.groups.remove(gi);
        if self.active > gi || self.active >= self.groups.len() {
            self.active = self.active.saturating_sub(1);
        }
        g.tabs.iter().flat_map(|t| t.layout.panes()).collect()
    }

    pub fn select(&mut self, gi: usize, ti: usize) {
        if let Some(g) = self.groups.get_mut(gi) {
            self.active = gi;
            g.active_tab = ti.min(g.tabs.len().saturating_sub(1));
        }
    }

    /// Selecciona el grupo/pestaña que contiene `pane` y le da el foco.
    pub fn focus_pane(&mut self, pane: PaneId) {
        if let Some((gi, ti)) = self.find(pane) {
            self.select(gi, ti);
            self.groups[gi].tabs[ti].focus = pane;
        }
    }

    pub fn cycle_tab(&mut self, delta: isize) {
        if let Some(g) = self.group_mut() {
            let n = g.tabs.len() as isize;
            g.active_tab = (g.active_tab as isize + delta).rem_euclid(n) as usize;
        }
    }

    pub fn cycle_group(&mut self, delta: isize) {
        let n = self.groups.len() as isize;
        if n > 0 {
            self.active = (self.active as isize + delta).rem_euclid(n) as usize;
        }
    }

    /// Mueve la pestaña activa a otro grupo (y la sigue).
    pub fn move_tab_to(&mut self, target: usize) {
        let src = self.active;
        if target == src || target >= self.groups.len() {
            return;
        }
        let g = &mut self.groups[src];
        let tab = g.tabs.remove(g.active_tab);
        let emptied = g.tabs.is_empty();
        g.active_tab = g.active_tab.min(g.tabs.len().saturating_sub(1));
        let dst = &mut self.groups[target];
        dst.tabs.push(tab);
        dst.active_tab = dst.tabs.len() - 1;
        dst.collapsed = false;
        self.active = target;
        if emptied {
            self.groups.remove(src);
            if self.active > src {
                self.active -= 1;
            }
        }
    }

    /// Mueve la pestaña `(gi, ti)` al grupo `to`, en la posición `at` (al
    /// final si es `None`). Si el grupo de origen queda vacío, desaparece.
    pub fn move_tab(&mut self, gi: usize, ti: usize, to: usize, at: Option<usize>) {
        if gi >= self.groups.len() || to >= self.groups.len() || ti >= self.groups[gi].tabs.len() {
            return;
        }
        let tab = self.groups[gi].tabs.remove(ti);
        let emptied = self.groups[gi].tabs.is_empty();
        {
            let g = &mut self.groups[gi];
            if g.active_tab > ti || g.active_tab >= g.tabs.len() {
                g.active_tab = g.active_tab.saturating_sub(1);
            }
        }
        let dst = &mut self.groups[to];
        let at = at.unwrap_or(dst.tabs.len()).min(dst.tabs.len());
        dst.tabs.insert(at, tab);
        dst.active_tab = at;
        dst.collapsed = false;
        self.active = to;
        if emptied && gi != to {
            self.groups.remove(gi);
            if self.active > gi {
                self.active -= 1;
            }
        }
    }

    /// Fija o suelta un grupo: los fijados van arriba, en orden.
    pub fn toggle_pin(&mut self, gi: usize) {
        let Some(g) = self.groups.get_mut(gi) else {
            return;
        };
        g.pinned = !g.pinned;
        let pinned_before = self.groups[..gi].iter().filter(|g| g.pinned).count();
        let to = if self.groups[gi].pinned {
            pinned_before
        } else {
            // Justo después del último fijado.
            self.groups.iter().filter(|g| g.pinned).count()
        };
        let to = to.min(self.groups.len() - 1);
        if to != gi {
            self.move_group_to(gi, to);
        } else {
            self.active = gi;
        }
    }

    /// Cada pestaña del grupo pasa a ser un grupo propio.
    pub fn ungroup(&mut self, gi: usize, names: Vec<String>) {
        let Some(g) = self.groups.get_mut(gi) else {
            return;
        };
        if g.tabs.len() < 2 {
            return;
        }
        let rest: Vec<Tab> = g.tabs.drain(1..).collect();
        g.active_tab = 0;
        let color = g.color;
        for (k, (tab, name)) in rest.into_iter().zip(names.into_iter().skip(1)).enumerate() {
            self.groups.insert(
                gi + 1 + k,
                Group {
                    name,
                    color: (color + k + 1) % GROUP_COLORS.len(),
                    collapsed: false,
                    pinned: false,
                    tabs: vec![tab],
                    active_tab: 0,
                },
            );
        }
        if let Some(n) = names_first(&self.groups[gi]) {
            self.groups[gi].name = n;
        }
    }

    /// Lleva el grupo `from` a la posición `to`.
    pub fn move_group_to(&mut self, from: usize, to: usize) {
        if from >= self.groups.len() || to >= self.groups.len() || from == to {
            return;
        }
        let g = self.groups.remove(from);
        self.groups.insert(to, g);
        self.active = to;
    }

    /// Saca una pestaña de un solo panel y la pone como división junto a
    /// `target`. Devuelve `false` si no se pudo (pestaña con varios paneles).
    pub fn merge_tab_into(&mut self, gi: usize, ti: usize, target: PaneId, axis: Axis) -> bool {
        let Some(tab) = self.groups.get(gi).and_then(|g| g.tabs.get(ti)) else {
            return false;
        };
        let panes = tab.layout.panes();
        if panes.len() != 1 || panes[0] == target {
            return false;
        }
        let moved = panes[0];
        self.remove_tab(gi, ti);
        let Some((g, t)) = self.find(target) else {
            return false;
        };
        self.select(g, t);
        self.focus_pane(target);
        self.split(moved, axis)
    }

    /// Mueve un grupo una posición arriba (-1) o abajo (+1) en la barra lateral.
    pub fn move_group(&mut self, delta: isize) {
        let to = self.active as isize + delta;
        if to >= 0 && (to as usize) < self.groups.len() {
            self.groups.swap(self.active, to as usize);
            self.active = to as usize;
        }
    }
}

/// El grupo que queda con una sola pestaña toma el nombre de esa pestaña
/// si la tenía.
fn names_first(g: &Group) -> Option<String> {
    g.tabs.first()?.name.clone()
}

impl Tab {
    fn single(pane: PaneId) -> Self {
        Tab {
            name: None,
            layout: Layout::Pane(pane),
            focus: pane,
            color: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Persistencia: state.toml
// ---------------------------------------------------------------------------

/// Lo necesario para volver a lanzar un panel.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PaneSpec {
    /// Directorio del shell al guardar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// Programa y argumentos (vacío = shell de la configuración).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub program: Vec<String>,
    /// Comando que se escribe en el shell al arrancar (p. ej. `npm run dev`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum LayoutState {
    Pane(PaneSpec),
    Split {
        axis: Axis,
        ratio: f32,
        a: Box<LayoutState>,
        b: Box<LayoutState>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Posición del panel con foco en el orden de `Layout::panes`.
    #[serde(default)]
    pub focus: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub layout: LayoutState,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupState {
    pub name: String,
    pub color: String,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(default)]
    pub active_tab: usize,
    pub tabs: Vec<TabState>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub active_group: usize,
    #[serde(default = "yes")]
    pub sidebar: bool,
    /// Tamaño lógico de la ventana [ancho, alto].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<[u32; 2]>,
    /// Posición de la ventana en pantalla (píxeles físicos).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_pos: Option<[i32; 2]>,
    #[serde(default)]
    pub maximized: bool,
    /// Ancho de la barra lateral y del explorador, en columnas de texto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel_cells: Option<[u32; 2]>,
    #[serde(default)]
    pub groups: Vec<GroupState>,
    /// Explorador de archivos abierto.
    #[serde(default)]
    pub explorer: bool,
    /// Favoritos del explorador: raíz del proyecto → rutas relativas.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub favorites: BTreeMap<String, Vec<String>>,
}

fn yes() -> bool {
    true
}

impl State {
    pub fn load(path: &Path) -> Result<Option<Self>, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text)
                .map(Some)
                .map_err(|e| format!("state.toml: {}", e.message().trim())),
            Err(_) => Ok(None),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        // Escribir a un temporal y renombrar: nunca queda un archivo a medias.
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, format!("{STATE_HEADER}{text}")).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }
}

const STATE_HEADER: &str = "# Sesión de warprust: grupos, pestañas y paneles.\n\
# Se reescribe al cerrar. Puedes editar `run` de un panel para lanzar un comando al abrir.\n\n";

/// Convierte el layout vivo en estado guardable; `spec` da el `PaneSpec` de cada panel.
pub fn snapshot(ws: &Workspace, spec: &mut impl FnMut(PaneId) -> PaneSpec) -> Vec<GroupState> {
    ws.groups
        .iter()
        .map(|g| GroupState {
            name: g.name.clone(),
            color: GROUP_COLORS[g.color % GROUP_COLORS.len()].0.to_string(),
            collapsed: g.collapsed,
            pinned: g.pinned,
            active_tab: g.active_tab,
            tabs: g
                .tabs
                .iter()
                .map(|t| TabState {
                    name: t.name.clone(),
                    color: t
                        .color
                        .map(|c| GROUP_COLORS[c % GROUP_COLORS.len()].0.to_string()),
                    focus: t
                        .layout
                        .panes()
                        .iter()
                        .position(|&p| p == t.focus)
                        .unwrap_or(0),
                    layout: layout_state(&t.layout, spec),
                })
                .collect(),
        })
        .collect()
}

fn layout_state(l: &Layout, spec: &mut impl FnMut(PaneId) -> PaneSpec) -> LayoutState {
    match l {
        Layout::Pane(id) => LayoutState::Pane(spec(*id)),
        Layout::Split { axis, ratio, a, b } => LayoutState::Split {
            axis: *axis,
            ratio: (*ratio * 1000.0).round() / 1000.0,
            a: Box::new(layout_state(a, spec)),
            b: Box::new(layout_state(b, spec)),
        },
    }
}

/// Reconstruye el workspace; `spawn` crea cada panel y devuelve su id
/// (o `None` si no se pudo lanzar, y entonces se omite).
pub fn restore(
    groups: &[GroupState],
    active: usize,
    spawn: &mut impl FnMut(&PaneSpec) -> Option<PaneId>,
) -> Workspace {
    let mut ws = Workspace::default();
    for gs in groups {
        let tabs: Vec<Tab> = gs
            .tabs
            .iter()
            .filter_map(|ts| {
                let layout = restore_layout(&ts.layout, spawn)?;
                let panes = layout.panes();
                let focus = *panes.get(ts.focus).unwrap_or(&panes[0]);
                Some(Tab {
                    name: ts.name.clone(),
                    layout,
                    focus,
                    color: ts.color.as_deref().and_then(group_color_index),
                })
            })
            .collect();
        if tabs.is_empty() {
            continue;
        }
        ws.groups.push(Group {
            name: gs.name.clone(),
            color: group_color_index(&gs.color).unwrap_or(0),
            collapsed: gs.collapsed,
            pinned: gs.pinned,
            active_tab: gs.active_tab.min(tabs.len() - 1),
            tabs,
        });
    }
    ws.active = active.min(ws.groups.len().saturating_sub(1));
    ws
}

fn restore_layout(
    s: &LayoutState,
    spawn: &mut impl FnMut(&PaneSpec) -> Option<PaneId>,
) -> Option<Layout> {
    match s {
        LayoutState::Pane(spec) => spawn(spec).map(Layout::Pane),
        LayoutState::Split { axis, ratio, a, b } => {
            match (restore_layout(a, spawn), restore_layout(b, spawn)) {
                (Some(a), Some(b)) => Some(Layout::Split {
                    axis: *axis,
                    ratio: ratio.clamp(0.1, 0.9),
                    a: Box::new(a),
                    b: Box::new(b),
                }),
                (Some(one), None) | (None, Some(one)) => Some(one),
                (None, None) => None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Workspace {
        let mut ws = Workspace::default();
        ws.add_group("Tienda".into(), 1);
        ws.split(2, Axis::Row);
        ws.add_tab(3);
        ws.add_group("Blog".into(), 4);
        ws
    }

    #[test]
    fn closing_panes_cascades_to_tabs_and_groups() {
        let mut ws = sample();
        assert_eq!(ws.active, 1);
        assert_eq!(ws.groups[0].color, 0);
        assert_eq!(ws.groups[1].color, 1);
        assert_eq!(ws.remove_pane(2), Some(Closed::Pane));
        assert_eq!(ws.groups[0].tabs[0].focus, 1);
        assert_eq!(ws.remove_pane(4), Some(Closed::Group));
        assert_eq!(ws.active, 0);
        assert_eq!(ws.remove_pane(3), Some(Closed::Tab));
        assert_eq!(ws.remove_pane(1), Some(Closed::Everything));
        assert!(ws.is_empty());
    }

    #[test]
    fn move_tab_between_groups() {
        let mut ws = sample();
        ws.select(0, 1);
        ws.move_tab_to(1);
        assert_eq!(ws.active, 1);
        assert_eq!(ws.groups[1].tabs.len(), 2);
        assert_eq!(ws.focused(), Some(3));
        ws.select(1, 0);
        ws.move_tab_to(0);
        // El grupo «Blog» se queda con la pestaña 3; «Tienda» recibe la 4.
        assert_eq!(ws.groups[0].tabs.len(), 2);
        ws.select(1, 0);
        ws.move_tab_to(0);
        assert_eq!(ws.groups.len(), 1, "un grupo vacío desaparece");
    }

    #[test]
    fn state_roundtrips_through_toml() {
        let ws = sample();
        let mut spec = |id: PaneId| PaneSpec {
            cwd: Some(PathBuf::from(format!("/proyectos/{id}"))),
            program: vec![],
            run: (id == 2).then(|| "npm run dev".to_string()),
        };
        let state = State {
            active_group: ws.active,
            sidebar: true,
            window: Some([960, 600]),
            window_pos: Some([-8, 40]),
            maximized: false,
            panel_cells: Some([30, 40]),
            groups: snapshot(&ws, &mut spec),
            explorer: true,
            favorites: BTreeMap::from([("/proyectos".into(), vec!["api".into(), String::new()])]),
        };
        let text = toml::to_string(&state).unwrap();
        let back: State = toml::from_str(&text).unwrap();
        assert_eq!(back, state);

        let mut next = 10;
        let mut seen = Vec::new();
        let restored = restore(&back.groups, back.active_group, &mut |s| {
            seen.push(s.clone());
            next += 1;
            Some(next)
        });
        assert_eq!(restored.groups.len(), 2);
        assert_eq!(restored.groups[0].tabs[0].layout.panes(), vec![11, 12]);
        assert_eq!(restored.groups[0].tabs[0].focus, 12);
        assert_eq!(seen[1].run.as_deref(), Some("npm run dev"));
        assert_eq!(restored.groups[1].name, "Blog");
    }

    #[test]
    fn restore_skips_panes_that_fail_to_spawn() {
        let groups = vec![GroupState {
            name: "X".into(),
            color: "inexistente".into(),
            collapsed: false,
            pinned: false,
            active_tab: 5,
            tabs: vec![TabState {
                name: None,
                color: None,
                focus: 1,
                layout: LayoutState::Split {
                    axis: Axis::Column,
                    ratio: 0.5,
                    a: Box::new(LayoutState::Pane(PaneSpec::default())),
                    b: Box::new(LayoutState::Pane(PaneSpec {
                        run: Some("falla".into()),
                        ..Default::default()
                    })),
                },
            }],
        }];
        let ws = restore(&groups, 0, &mut |s| s.run.is_none().then_some(7));
        assert_eq!(ws.groups[0].tabs[0].layout, Layout::Pane(7));
        assert_eq!(ws.groups[0].active_tab, 0);
        assert_eq!(ws.groups[0].color, 0);
    }
}
