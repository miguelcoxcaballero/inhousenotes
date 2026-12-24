//! Geometry in the viewport: client rects through scrolling and transforms, scroll ranges, and `elementFromPoint`.
use crate::computed::{BoxSizing, Clip, Computed, Display, Overflow, Position, Visibility};
use crate::layout::Layout;
use crate::matrix::{self, M4};
use crate::tree::{Geom, Id, Kind, Pseudo, Tree, Viewport};
use std::collections::HashMap;

/// Does this style make a stacking context? `item`: a child of a flex or grid container.
pub fn stacks(c: &Computed, item: bool) -> bool {
    matches!(c.position, Position::Fixed | Position::Sticky) || (c.z_index.is_some() && (item || c.position != Position::Static)) || c.opacity < 1.0 || !c.transform.is_empty() || c.perspective.is_some() || c.preserve_3d
        || !c.filter.is_empty() || !c.backdrop.is_empty() || c.isolate || c.will_change || c.clip != Clip::None || c.mask.is_some() || c.contain
}
pub fn clips(c: &Computed) -> bool { c.overflow_x != Overflow::Visible || c.overflow_y != Overflow::Visible || c.contain }
/// Scrolled by the user along x, y.
pub fn scrolls(c: &Computed) -> (bool, bool) { (matches!(c.overflow_x, Overflow::Auto | Overflow::Scroll), matches!(c.overflow_y, Overflow::Auto | Overflow::Scroll)) }

/// The unrounded client box.
pub fn client(g: &Geom) -> (f32, f32) { ((g.w - g.border.left - g.border.right).max(0.0), (g.h - g.border.top - g.border.bottom).max(0.0)) }
/// How far a box scrolls.
pub fn range(g: &Geom) -> (f32, f32) {
    let (w, h) = client(g);
    // Extents are compared after rounding, or a fraction of a pixel would scroll.
    let r = |s: f32, c: f32| if s.round() <= c.round() { 0.0 } else { s - c };
    (r(g.scroll_w, w), r(g.scroll_h, h))
}

pub struct Space<'a> { t: &'a Tree, l: &'a Layout, vp: Viewport, memo: HashMap<Id, View> }
#[derive(Clone, Copy)]
struct View { /** Border box to viewport. */ m: M4, /** The point under test is outside a clip above. */ out: bool }

impl<'a> Space<'a> {
    pub fn new(t: &'a Tree, l: &'a Layout, vp: Viewport) -> Space<'a> { Space { t, l, vp, memo: HashMap::new() } }

    fn view(&mut self, id: Id, at: Option<(f32, f32)>) -> View {
        if let Some(v) = self.memo.get(&id) { return *v }
        let Some(g) = self.l.geom(id).copied() else { return View { m: matrix::IDENTITY, out: true } };
        let (mut m, mut out) = (matrix::IDENTITY, false);
        if g.container.some() {
            let v = self.view(g.container, at);
            (m, out) = (v.m, v.out);
            let c = &self.t[g.container].style;
            let (w, h, scroll) = self.l.geom(g.container).map_or((0.0, 0.0, (0.0, 0.0)), |p| (p.w, p.h, self.t[g.container].scroll));
            if !c.preserve_3d { m = matrix::flatten(&m) }
            if let Some(p) = matrix::perspective_of(c, w, h) { m = matrix::mul(&m, &p) }
            if let (Some(p), false) = (at, out) { out = self.clipped(g.container, &v.m, p) }
            m = matrix::mul(&m, &matrix::translate(g.x - scroll.0, g.y - scroll.1, 0.0));
        } else { m = matrix::mul(&m, &matrix::translate(g.x, g.y, 0.0)) }
        if let Some(x) = matrix::of(&self.t[id].style, g.w, g.h) { if !matches!(self.t[id].kind, Kind::Text(_)) { m = matrix::mul(&m, &x) } }
        let v = View { m, out };
        self.memo.insert(id, v);
        v
    }
    /// Is `p` outside what box `id` shows of its content?
    fn clipped(&self, id: Id, m: &M4, p: (f32, f32)) -> bool {
        let c = &self.t[id].style;
        if !clips(c) && c.clip == Clip::None { return false }
        let Some(g) = self.l.geom(id) else { return false };
        let Some((x, y)) = matrix::unmap(m, p.0, p.1) else { return true };
        if clips(c) && c.display != Display::Inline {
            let (w, h) = client(g);
            let (x, y) = (x - g.border.left, y - g.border.top);
            let (cx, cy) = (c.overflow_x != Overflow::Visible || c.contain, c.overflow_y != Overflow::Visible || c.contain);
            if (cx && !(0.0..w).contains(&x)) || (cy && !(0.0..h).contains(&y)) || (cx && cy && !rounded(c, g, x, y, w, h, true)) { return true }
        }
        match &c.clip {
            Clip::None => false,
            Clip::Inset(s, _) => { let r = |l: crate::computed::Len, o: f32| l.resolve(o).unwrap_or(0.0); x < r(s.left, g.w) || y < r(s.top, g.h) || x >= g.w - r(s.right, g.w) || y >= g.h - r(s.bottom, g.h) }
            Clip::Polygon(pts) => {
                let pts: Vec<(f32, f32)> = pts.iter().map(|q| (q.0.resolve(g.w).unwrap_or(0.0), q.1.resolve(g.h).unwrap_or(0.0))).collect();
                let mut inside = false;
                for i in 0..pts.len() { let (a, b) = (pts[i], pts[(i + 1) % pts.len()]); if (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0 { inside = !inside } }
                !inside
            }
        }
    }

    /// `getBoundingClientRect`: x, y, width, height.
    pub fn rect(&mut self, id: Id) -> Option<[f64; 4]> {
        let g = *self.l.geom(id)?;
        self.area(id, 0.0, 0.0, g.w, g.h)
    }
    /// The bounds on the screen of a rectangle in the border box of `id`.
    pub fn area(&mut self, id: Id, x: f32, y: f32, w: f32, h: f32) -> Option<[f64; 4]> {
        self.l.geom(id)?;
        let m = self.view(id, None).m;
        let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
        for (x, y) in [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] {
            let (x, y) = matrix::map(&m, x, y);
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
        Some([b[0] as f64, b[1] as f64, (b[2] - b[0]) as f64, (b[3] - b[1]) as f64])
    }
    /// A viewport point in the border box of `id`.
    pub fn local(&mut self, id: Id, x: f32, y: f32) -> Option<(f32, f32)> { let m = self.view(id, None).m; matrix::unmap(&m, x, y) }

    /// `document.elementFromPoint`; [`Id::NONE`] outside the viewport.
    pub fn hit(&mut self, x: f32, y: f32) -> Id {
        if !(0.0..self.vp.w).contains(&x) || !(0.0..self.vp.h).contains(&y) { return Id::NONE }
        // Everything outside the topmost modal dialog is inert, and its backdrop covers the viewport.
        if let Some(&top) = self.t.top_layer.last() { let h = self.context(top, (x, y)); return if h.some() { h } else { top } }
        let h = self.context(Id::HTML, (x, y));
        if h.some() { h } else { Id::HTML }
    }
    fn skip(&self, id: Id) -> bool { self.t[id].style.display == Display::None || self.t.element(id).is_some_and(|e| e.attr_atom(crate::dom::n().inert).is_some()) || self.t.top_layer.contains(&id) }
    fn item(&self, parent: Id) -> bool { matches!(self.t[parent].style.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid) }
    fn kids(&self, id: Id) -> Vec<Id> { self.t.boxes(id).filter(|c| !matches!(self.t[*c].kind, Kind::Pseudo(Pseudo::Backdrop | Pseudo::Placeholder))).collect() }
    fn context(&mut self, id: Id, p: (f32, f32)) -> Id {
        let mut items: Vec<(i32, Id, bool)> = vec![];
        self.gather(id, &mut items);
        items.sort_by_key(|i| i.0);
        let first = items.partition_point(|i| i.0 < 0);
        for &(_, n, ctx) in items[first..].iter().rev() { let h = if ctx { self.context(n, p) } else { self.flow(n, p) }; if h.some() { return h } }
        let h = self.content(id, p);
        if h.some() { return h }
        for &(_, n, ctx) in items[..first].iter().rev() { let h = if ctx { self.context(n, p) } else { self.flow(n, p) }; if h.some() { return h } }
        self.own(id, p)
    }
    /// The positioned descendants and nested stacking contexts of a stacking context.
    fn gather(&self, id: Id, out: &mut Vec<(i32, Id, bool)>) {
        let item = self.item(id);
        for c in self.kids(id) {
            if matches!(self.t[c].kind, Kind::Text(_)) || self.skip(c) { continue }
            let s = &self.t[c].style;
            if s.display != Display::Contents && stacks(s, item) { out.push((s.z_index.unwrap_or(0), c, true)); continue }
            if s.position != Position::Static { out.push((0, c, false)) }
            self.gather(c, out)
        }
    }
    /// The parts of `id` that are not positioned: its content, then its own box.
    fn flow(&mut self, id: Id, p: (f32, f32)) -> Id { let h = self.content(id, p); if h.some() { h } else { self.own(id, p) } }
    fn content(&mut self, id: Id, p: (f32, f32)) -> Id {
        if self.t.element(id).is_some_and(|e| e.svg && e.tag == "svg") { return Id::NONE }
        let item = self.item(id);
        for c in self.kids(id).into_iter().rev() {
            if let Kind::Text(_) = self.t[c].kind { if self.text(c, p) { return self.element(c) } continue }
            let s = &self.t[c].style;
            if self.skip(c) || (s.display != Display::Contents && (stacks(s, item) || s.position != Position::Static)) { continue }
            let h = self.flow(c, p);
            if h.some() { return h }
        }
        Id::NONE
    }
    fn element(&self, id: Id) -> Id { if self.t[id].element().is_some() { id } else { self.t[id].parent } }
    fn takes(&self, id: Id) -> bool { let s = &self.t[id].style; s.pointer_events && s.visibility == Visibility::Visible }
    fn text(&mut self, id: Id, p: (f32, f32)) -> bool {
        if !self.takes(id) { return false }
        let Some(g) = self.l.geom(id).copied() else { return false };
        let v = self.view(id, Some(p));
        if v.out { return false }
        let Some((x, y)) = matrix::unmap(&v.m, p.0, p.1) else { return false };
        (0.0..g.w).contains(&x) && (0.0..g.h).contains(&y) && self.l.fragments(id).iter().any(|f| (f.x..f.x + f.w).contains(&(x + g.x)) && (f.y..f.y + f.h).contains(&(y + g.y)))
    }
    fn own(&mut self, id: Id, p: (f32, f32)) -> Id {
        if !self.takes(id) { return Id::NONE }
        let Some(g) = self.l.geom(id).copied() else { return Id::NONE };
        let v = self.view(id, Some(p));
        let c = self.t[id].style.clone();
        if v.out || (c.backface_hidden && turned(&v.m)) { return Id::NONE }
        let Some((x, y)) = matrix::unmap(&v.m, p.0, p.1) else { return Id::NONE };
        if !(0.0..g.w).contains(&x) || !(0.0..g.h).contains(&y) || !rounded(&c, &g, x, y, g.w, g.h, false) { return Id::NONE }
        if c.clip != Clip::None && self.clipped(id, &v.m, p) { return Id::NONE }
        if c.display == Display::Inline && self.t[id].element().is_some_and(|e| !e.svg) {
            let f = self.l.fragments(id);
            if !f.is_empty() && !f.iter().any(|f| (f.x..f.x + f.w).contains(&(x + g.x)) && (f.y..f.y + f.h).contains(&(y + g.y))) { return Id::NONE }
        }
        self.element(id)
    }
}
/// Faces away from the viewer.
fn turned(m: &M4) -> bool {
    let c = |r: usize, s: usize| m[s * 4 + r];
    let cof = c(0, 0) * c(1, 1) - c(0, 1) * c(1, 0);
    let det = c(0, 0) * (c(1, 1) * c(2, 2) - c(1, 2) * c(2, 1)) - c(0, 1) * (c(1, 0) * c(2, 2) - c(1, 2) * c(2, 0)) + c(0, 2) * (c(1, 0) * c(2, 1) - c(1, 1) * c(2, 0));
    cof * det < 0.0
}
/// Inside the rounded corners of a box of `w` × `h` (`inner`: the padding box)?
fn rounded(c: &Computed, g: &Geom, x: f32, y: f32, w: f32, h: f32, inner: bool) -> bool {
    if c.radius.iter().all(|r| *r == crate::computed::Len::ZERO) { return true }
    let mut r: Vec<(f32, f32)> = c.radius.iter().map(|r| (r.resolve(g.w).unwrap_or(0.0), r.resolve(g.h).unwrap_or(0.0))).collect();
    let k = [g.w / (r[0].0 + r[1].0), g.w / (r[2].0 + r[3].0), g.h / (r[0].1 + r[3].1), g.h / (r[1].1 + r[2].1)].into_iter().fold(1.0f32, |a, b| if b.is_nan() { a } else { a.min(b) });
    let b = if inner { [g.border.left, g.border.top, g.border.right, g.border.bottom] } else { [0.0; 4] };
    for (i, q) in r.iter_mut().enumerate() { q.0 = (q.0 * k - if i == 0 || i == 3 { b[0] } else { b[2] }).max(0.0); q.1 = (q.1 * k - if i < 2 { b[1] } else { b[3] }).max(0.0) }
    for (i, q) in r.iter().enumerate() {
        let (dx, dy) = (if i == 0 || i == 3 { q.0 - x } else { x - (w - q.0) }, if i < 2 { q.1 - y } else { y - (h - q.1) });
        if dx > 0.0 && dy > 0.0 && (dx / q.0).powi(2) + (dy / q.1).powi(2) > 1.0 { return false }
    }
    true
}

/// The resolved value of `width`/`height`: the used size in the terms of `box-sizing`.
pub fn used_size(c: &Computed, g: &Geom) -> (f32, f32) {
    if c.box_sizing == BoxSizing::Border { return (g.w, g.h) }
    let (w, h) = client(g);
    (w - g.padding.left - g.padding.right, h - g.padding.top - g.padding.bottom)
}
