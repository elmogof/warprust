//! Árbol de paneles de una pestaña: cada hoja es una sesión y cada nodo
//! interno divide su área en dos, lado a lado (`Row`) o uno encima de otro
//! (`Column`).

use serde::{Deserialize, Serialize};

pub type PaneId = u64;

/// Proporción mínima de un lado de una división.
const MIN_RATIO: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// Lado a lado (el divisor es vertical).
    Row,
    /// Uno encima de otro (el divisor es horizontal).
    Column,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x as f64
            && py >= self.y as f64
            && px < (self.x + self.w as i32) as f64
            && py < (self.y + self.h as i32) as f64
    }

    pub fn right(&self) -> i32 {
        self.x + self.w as i32
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h as i32
    }

    fn center(&self) -> (i32, i32) {
        (self.x + self.w as i32 / 2, self.y + self.h as i32 / 2)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Layout {
    Pane(PaneId),
    Split {
        axis: Axis,
        /// Fracción del área que ocupa `a` (0..1).
        ratio: f32,
        a: Box<Layout>,
        b: Box<Layout>,
    },
}

/// Divisor entre dos paneles, para arrastrarlo con el ratón.
#[derive(Clone, Debug)]
pub struct Divider {
    pub rect: Rect,
    /// Camino desde la raíz hasta el nodo `Split` (false = a, true = b).
    pub path: Vec<bool>,
    pub axis: Axis,
    /// Área completa del nodo, para convertir la posición del ratón en proporción.
    pub area: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Layout {
    /// Ids de los paneles, en orden de izquierda a derecha / arriba a abajo.
    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<PaneId>) {
        match self {
            Layout::Pane(id) => out.push(*id),
            Layout::Split { a, b, .. } => {
                a.collect(out);
                b.collect(out);
            }
        }
    }

    pub fn contains(&self, target: PaneId) -> bool {
        match self {
            Layout::Pane(id) => *id == target,
            Layout::Split { a, b, .. } => a.contains(target) || b.contains(target),
        }
    }

    /// Divide el panel `target` en dos; `new` queda a la derecha o debajo.
    pub fn split(&mut self, target: PaneId, new: PaneId, axis: Axis) -> bool {
        match self {
            Layout::Pane(id) if *id == target => {
                *self = Layout::Split {
                    axis,
                    ratio: 0.5,
                    a: Box::new(Layout::Pane(target)),
                    b: Box::new(Layout::Pane(new)),
                };
                true
            }
            Layout::Pane(_) => false,
            Layout::Split { a, b, .. } => a.split(target, new, axis) || b.split(target, new, axis),
        }
    }

    /// Quita un panel y su hermano ocupa el espacio. Devuelve `false` si no
    /// estaba o si es el único panel (la raíz): eso lo resuelve quien llama.
    pub fn remove(&mut self, target: PaneId) -> bool {
        let Layout::Split { a, b, .. } = self else {
            return false;
        };
        if **a == Layout::Pane(target) {
            *self = std::mem::replace(&mut **b, Layout::Pane(0));
            return true;
        }
        if **b == Layout::Pane(target) {
            *self = std::mem::replace(&mut **a, Layout::Pane(0));
            return true;
        }
        a.remove(target) || b.remove(target)
    }

    /// Calcula el rectángulo de cada panel y de cada divisor dentro de `area`.
    pub fn compute(&self, area: Rect, gap: u32) -> (Vec<(PaneId, Rect)>, Vec<Divider>) {
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        self.compute_into(area, gap, &mut panes, &mut dividers, &mut Vec::new());
        (panes, dividers)
    }

    fn compute_into(
        &self,
        area: Rect,
        gap: u32,
        panes: &mut Vec<(PaneId, Rect)>,
        dividers: &mut Vec<Divider>,
        path: &mut Vec<bool>,
    ) {
        match self {
            Layout::Pane(id) => panes.push((*id, area)),
            Layout::Split { axis, ratio, a, b } => {
                let (ra, div, rb) = split_area(area, *axis, *ratio, gap);
                dividers.push(Divider {
                    rect: div,
                    path: path.clone(),
                    axis: *axis,
                    area,
                });
                path.push(false);
                a.compute_into(ra, gap, panes, dividers, path);
                path.pop();
                path.push(true);
                b.compute_into(rb, gap, panes, dividers, path);
                path.pop();
            }
        }
    }

    /// Fija la proporción del `Split` en `path`.
    pub fn set_ratio(&mut self, path: &[bool], value: f32) {
        let mut node = self;
        for &side in path {
            match node {
                Layout::Split { a, b, .. } => node = if side { b } else { a },
                Layout::Pane(_) => return,
            }
        }
        if let Layout::Split { ratio, .. } = node {
            *ratio = value.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
        }
    }

    /// Mueve el divisor más cercano a `target` cuyo eje es `axis`.
    pub fn resize(&mut self, target: PaneId, axis: Axis, delta: f32) -> bool {
        let Layout::Split {
            axis: ax,
            ratio,
            a,
            b,
        } = self
        else {
            return false;
        };
        let child = if a.contains(target) {
            a
        } else if b.contains(target) {
            b
        } else {
            return false;
        };
        if child.resize(target, axis, delta) {
            return true;
        }
        if *ax == axis {
            *ratio = (*ratio + delta).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
            return true;
        }
        false
    }
}

fn split_area(area: Rect, axis: Axis, ratio: f32, gap: u32) -> (Rect, Rect, Rect) {
    match axis {
        Axis::Row => {
            let total = area.w.saturating_sub(gap);
            let wa = (total as f32 * ratio).round() as u32;
            let wb = total - wa;
            (
                Rect::new(area.x, area.y, wa, area.h),
                Rect::new(area.x + wa as i32, area.y, gap, area.h),
                Rect::new(area.x + (wa + gap) as i32, area.y, wb, area.h),
            )
        }
        Axis::Column => {
            let total = area.h.saturating_sub(gap);
            let ha = (total as f32 * ratio).round() as u32;
            let hb = total - ha;
            (
                Rect::new(area.x, area.y, area.w, ha),
                Rect::new(area.x, area.y + ha as i32, area.w, gap),
                Rect::new(area.x, area.y + (ha + gap) as i32, area.w, hb),
            )
        }
    }
}

/// Panel vecino de `from` en la dirección dada, según la geometría en pantalla.
pub fn neighbor(rects: &[(PaneId, Rect)], from: PaneId, dir: Direction) -> Option<PaneId> {
    let (_, r) = rects.iter().find(|(id, _)| *id == from)?;
    let (cx, cy) = r.center();
    rects
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|(id, o)| {
            // Distancia en el eje del movimiento y solape en el eje cruzado.
            let (dist, overlaps) = match dir {
                Direction::Left => (r.x - o.right(), o.y < r.bottom() && o.bottom() > r.y),
                Direction::Right => (o.x - r.right(), o.y < r.bottom() && o.bottom() > r.y),
                Direction::Up => (r.y - o.bottom(), o.x < r.right() && o.right() > r.x),
                Direction::Down => (o.y - r.bottom(), o.x < r.right() && o.right() > r.x),
            };
            if dist < 0 || !overlaps {
                return None;
            }
            let (ox, oy) = o.center();
            let cross = match dir {
                Direction::Left | Direction::Right => (oy - cy).abs(),
                Direction::Up | Direction::Down => (ox - cx).abs(),
            };
            Some((dist, cross, *id))
        })
        .min_by_key(|&(d, c, _)| (d, c))
        .map(|(_, _, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_remove_keep_the_tree_consistent() {
        let mut l = Layout::Pane(1);
        assert!(l.split(1, 2, Axis::Row));
        assert!(l.split(2, 3, Axis::Column));
        assert_eq!(l.panes(), vec![1, 2, 3]);
        assert!(l.remove(2));
        assert_eq!(l.panes(), vec![1, 3]);
        assert!(l.remove(1));
        assert_eq!(l, Layout::Pane(3));
        assert!(!l.remove(3), "la raíz no se quita desde el árbol");
    }

    #[test]
    fn compute_splits_the_area_and_neighbors_follow_geometry() {
        let mut l = Layout::Pane(1);
        l.split(1, 2, Axis::Row);
        l.split(2, 3, Axis::Column);
        let (rects, dividers) = l.compute(Rect::new(0, 0, 202, 100), 2);
        assert_eq!(dividers.len(), 2);
        assert_eq!(rects[0], (1, Rect::new(0, 0, 100, 100)));
        assert_eq!(rects[1].1.x, 102);
        // 2 y 3 están a la derecha de 1; gana el más cercano a su centro.
        assert_eq!(neighbor(&rects, 1, Direction::Right), Some(3));
        assert_eq!(neighbor(&rects, 2, Direction::Down), Some(3));
        assert_eq!(neighbor(&rects, 3, Direction::Left), Some(1));
        assert_eq!(neighbor(&rects, 1, Direction::Left), None);
    }

    #[test]
    fn resize_moves_the_nearest_divider_on_the_axis() {
        let mut l = Layout::Pane(1);
        l.split(1, 2, Axis::Row);
        l.split(2, 3, Axis::Column);
        assert!(l.resize(3, Axis::Row, 0.1));
        let Layout::Split { ratio, .. } = l else {
            panic!()
        };
        assert!((ratio - 0.6).abs() < 1e-5);
    }
}
