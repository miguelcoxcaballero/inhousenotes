//! Paint: turns laid-out boxes into layers of display items (docs/native/CONTRACTS.md §2).
//!
//! A layer is what moves on its own: a transformed, faded, filtered or `will-change` element, and the content of a
//! scroll container. Everything else is recorded into the layer around it, in the painting order of CSS 2.1
//! appendix E. The renderer keeps the layers, so a frame sends only layers whose content changed ([`Layout::paint`]
//! compares the bytes) and the few numbers of [`Props`] for the ones that moved.
//!
//! Scroll containers paint as one unit: a positioned descendant is ordered inside its scroller, unless the scroller
//! does not contain it (then it is painted, unscrolled, with the scroller's stacking context).
use crate::computed::*;
use crate::hit::{clips, scrolls, stacks};
use crate::layout::{inline::{FragKind, Ifc, ELLIPSIS}, moved, Layout, Rep};
use crate::matrix::{self, M4};
use crate::render::{self, List, Paint, Props, Radii, R};
use crate::svg;
use crate::text::{FontKey, TextMetrics};
use crate::tree::{Geom, Id, Images, InputType, Kind, Tree, Viewport};

/// Layer ids: four per node.
const BOX: u32 = 0;
/// The content of a scroll container.
const CONTENT: u32 = 1;
/// The own plane of a `preserve-3d` element.
const PLANE: u32 = 2;
/// Blurred copy: `drop-shadow()`, `text-shadow`.
const SHADE: u32 = 3;
fn key(id: Id, part: u32) -> u32 { id.0 * 4 + part }

/// Set in the keys of canvases with `data-live-ink`: the platform keeps those on a surface of their own.
pub const LIVE_INK: u32 = 1 << 31;
/// The key of a canvas element for the platform, in `BIND` commands and `CANVAS` items alike.
pub fn canvas_key(t: &Tree, id: Id) -> u32 { id.0 | if t.attr(id, "data-live-ink").is_some() { LIVE_INK } else { 0 } }
/// The element of a canvas key.
pub fn canvas_node(key: u32) -> Id { Id(key & !LIVE_INK) }

#[derive(Default)]
pub struct State {
    // Scratch memory of `layout`.
    pub(crate) seen: Vec<bool>,
    pub(crate) order: Vec<u32>,
    layers: crate::hash::Map<u32, Layer>,
    /// The layer that painted each node last.
    of: Vec<u32>,
    memo: Vec<(u32, f32, f32)>,
    stamp: u32,
    escapes: crate::hash::Map<Id, Vec<Id>>,
    out: crate::hash::Set<Id>,
    focus: Id,
    top: Vec<Id>,
    root: Option<Rgba>,
    vp: Option<Viewport>,
    /// The text of the focused field is painted too (no: the platform shows its own editor there).
    pub show_edited: bool,
    /// Device px per CSS px that boxes snap to (0: the viewport's).
    grid: f32,
    pub stats: Stats,
}
/// What the last `paint` did.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Stats { pub recorded: u32, pub layers: u32, pub props: u32, pub freed: u32 }

struct Layer {
    node: Id,
    list: List,
    w: f32, h: f32,
    props: Props,
    kids: Vec<u32>,
    /// The layer that shows it.
    up: u32,
    depth: u32,
    /// Origin of the node inside the layer: what the snapped position left over.
    frac: (f32, f32),
    /// Maps the box to its 3D rendering context (children of `preserve-3d` boxes).
    space: Option<M4>,
    dirty: bool,
}

fn faded(c: Rgba, o: f32) -> Rgba { if o >= 1.0 { c } else { Rgba((c.0 & 0xff_ffff) | ((c.alpha() as f32 * o.max(0.0)).round() as u32) << 24) } }
/// Is the box a layer of its own? A box with `perspective` (the art of a folder) stacks on its own too: hidden while the
/// folder is open and shown again, it does not have the whole library behind it drawn anew.
fn layered(c: &Computed) -> bool { c.perspective.is_some() || !c.transform.is_empty() || c.opacity < 1.0 || !c.filter.is_empty() || !c.backdrop.is_empty() || c.will_change || c.preserve_3d }
/// Does its content keep the third dimension (grouping properties flatten it)?
fn deep(c: &Computed) -> bool { c.preserve_3d && c.opacity >= 1.0 && c.filter.is_empty() && !clips(c) && c.clip == Clip::None && c.mask.is_none() }
fn flexible(c: &Computed) -> bool { matches!(c.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid) }
fn turned(m: &M4) -> bool {
    let c = |r: usize, s: usize| m[s * 4 + r];
    let cof = c(0, 0) * c(1, 1) - c(0, 1) * c(1, 0);
    let det = c(0, 0) * (c(1, 1) * c(2, 2) - c(1, 2) * c(2, 1)) - c(0, 1) * (c(1, 0) * c(2, 2) - c(1, 2) * c(2, 0)) + c(0, 2) * (c(1, 0) * c(2, 1) - c(1, 1) * c(2, 0));
    cof * det < 0.0
}

/// Border radii of a box in px, scaled down where they overlap.
pub(crate) fn radii(c: &Computed, w: f32, h: f32) -> Radii {
    if c.radius.iter().all(|r| *r == Len::ZERO) { return [0.0; 8] }
    let mut r = [0.0; 8];
    for i in 0..4 { r[i * 2] = c.radius[i].resolve(w).unwrap_or(0.0).max(0.0); r[i * 2 + 1] = c.radius[i].resolve(h).unwrap_or(0.0).max(0.0) }
    let k = [w / (r[0] + r[2]), w / (r[4] + r[6]), h / (r[1] + r[7]), h / (r[3] + r[5])].into_iter().fold(1.0f32, |a, b| if b.is_nan() { a } else { a.min(b) });
    if k < 1.0 { for v in &mut r { *v *= k } }
    r
}
/// Radii of the edge `s` further in.
fn inner(r: &Radii, s: &Sides<f32>) -> Radii {
    let d = [s.left, s.top, s.right, s.top, s.right, s.bottom, s.left, s.bottom];
    let mut o = [0.0; 8];
    for i in 0..8 { o[i] = (r[i] - d[i]).max(0.0) }
    for i in 0..4 { if o[i * 2] == 0.0 || o[i * 2 + 1] == 0.0 { o[i * 2] = 0.0; o[i * 2 + 1] = 0.0 } }
    o
}
fn inset(r: R, s: &Sides<f32>) -> R { R { x: r.x + s.left, y: r.y + s.top, w: (r.w - s.left - s.right).max(0.0), h: (r.h - s.top - s.bottom).max(0.0) } }

/// A CSS gradient over `r` as the renderer's. The renderer blends colours that are not premultiplied, CSS the
/// opposite: a transparent stop takes the colour of its neighbour, and fades between two colours get extra stops.
pub(crate) fn gradient(g: &Gradient, r: R) -> Option<Paint> {
    if g.stops.is_empty() || r.w <= 0.0 || r.h <= 0.0 { return None }
    let (dx, dy) = match g.angle {
        Angle::Deg(d) => { let a = d.to_radians(); (a.sin(), -a.cos()) }
        // To a corner: the 50% line runs through the two other corners.
        Angle::Corner(x, y) => { let (x, y) = (x as f32 * r.h, y as f32 * r.w); let l = x.hypot(y).max(1e-6); (x / l, y / l) }
    };
    let len = (r.w * dx).abs() + (r.h * dy).abs();
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let n = g.stops.len();
    let mut at: Vec<f32> = vec![f32::NAN; n];
    for (i, s) in g.stops.iter().enumerate() { if let Some(l) = s.at { at[i] = l.resolve(len).unwrap_or(0.0) / len } }
    if at[0].is_nan() { at[0] = 0.0 }
    if at[n - 1].is_nan() { at[n - 1] = at[..n - 1].iter().copied().filter(|v| !v.is_nan()).fold(1.0, f32::max) }
    let mut last = at[0];
    for a in at.iter_mut() { if !a.is_nan() { *a = a.max(last); last = *a } }
    let mut i = 1;
    while i < n {
        if at[i].is_nan() { let e = (i..n).find(|k| !at[*k].is_nan()).unwrap(); let (a, b) = (at[i - 1], at[e]); for k in i..e { at[k] = a + (b - a) * (k - i + 1) as f32 / (e - i + 1) as f32 } i = e }
        i += 1;
    }
    let mut stops: Vec<(f32, Rgba)> = vec![(at[0], g.stops[0].color)];
    if g.stops[0].color.alpha() == 0 && n > 1 { stops[0].1 = Rgba(g.stops[1].color.0 & 0xff_ffff) }
    for i in 1..n {
        let (a, b) = (g.stops[i - 1].color, g.stops[i].color);
        let (p, q) = (at[i - 1], at[i]);
        if a.alpha() == 0 && i > 1 { stops.push((p, Rgba(b.0 & 0xff_ffff))) }
        if b.alpha() == 0 { stops.push((q, Rgba(a.0 & 0xff_ffff))); continue }
        if a.alpha() != b.alpha() && a.alpha() != 0 && a.0 & 0xff_ffff != b.0 & 0xff_ffff && q > p {
            for k in 1..6 {
                let t = k as f32 / 6.0;
                let (aa, ba) = (a.alpha() as f32, b.alpha() as f32);
                let al = aa + (ba - aa) * t;
                let ch = |s: u32| { let (x, y) = ((a.0 >> s & 255) as f32 * aa, (b.0 >> s & 255) as f32 * ba); (((x + (y - x) * t) / al).round() as u32).min(255) << s };
                stops.push((p + (q - p) * t, Rgba((al.round() as u32) << 24 | ch(16) | ch(8) | ch(0))));
            }
        }
        stops.push((q, b));
    }
    if stops.len() == 1 { return Some(Paint::Color(stops[0].1)) }
    let (s, e) = if g.repeating || at[0] < 0.0 || at[n - 1] > 1.0 { (at[0], at[n - 1]) } else { (0.0, 1.0) };
    if e - s < 1e-6 { return Some(Paint::Color(stops.last().unwrap().1)) }
    for x in &mut stops { x.0 = (x.0 - s) / (e - s) }
    let p = |t: f32| (cx + dx * len * (t - 0.5), cy + dy * len * (t - 0.5));
    stops.truncate(255);
    Some(Paint::Linear { from: p(s), to: p(e), repeat: g.repeating, stops })
}

/// `brightness`, `saturate` and `grayscale` as one matrix of 4 rows × 5 columns (colours 0..1).
fn colour_matrix(f: &[Filter]) -> Option<[f32; 20]> {
    let mut m: Option<[f32; 20]> = None;
    for x in f {
        let k = match *x {
            Filter::Brightness(b) => [b, 0., 0., 0., 0., 0., b, 0., 0., 0., 0., 0., b, 0., 0., 0., 0., 0., 1., 0.],
            Filter::Saturate(_) | Filter::Grayscale(_) => {
                let s = match *x { Filter::Saturate(s) => s, Filter::Grayscale(g) => 1.0 - g.clamp(0.0, 1.0), _ => 1.0 };
                let (r, g, b) = (0.2126 * (1.0 - s), 0.7152 * (1.0 - s), 0.0722 * (1.0 - s));
                [r + s, g, b, 0., 0., r, g + s, b, 0., 0., r, g, b + s, 0., 0., 0., 0., 0., 1., 0.]
            }
            _ => continue,
        };
        m = Some(match m { None => k, Some(o) => { let mut r = [0.0; 20]; for i in 0..4 { for j in 0..5 { r[i * 5 + j] = (0..4).map(|n| k[i * 5 + n] * o[n * 5 + j]).sum::<f32>() + if j == 4 { k[i * 5 + 4] } else { 0.0 } } } r } });
    }
    m
}

struct Item { z: i32, id: Id, ctx: bool, /** Non-layer boxes that clip it, outermost first. */ clip: Vec<Id>, /** Inside the clip of the context itself. */ inside: bool }

struct Rec<'a> {
    l: &'a mut Layout,
    t: &'a Tree,
    s: &'a mut State,
    images: &'a mut Images,
    out: &'a mut Vec<u8>,
    vp: Viewport,
    // The layer being recorded.
    list: List,
    cur: u32,
    root: Id,
    frac: (f32, f32),
    kids: Vec<u32>,
    stamp: u32,
    /// Recording a blurred copy: it shares the layers of the original.
    copy: bool,
}

impl Layout {
    /// Paints the text of the focused field too; the platform's editor normally does.
    pub fn show_edited(&mut self, on: bool) { self.paint.show_edited = on }
    /// Snaps boxes to another grid than the screen's: Chromium emulating a density keeps them on whole CSS px.
    pub fn snap_grid(&mut self, dpr: f32) { self.paint.grid = dpr }
    pub fn paint_stats(&self) -> Stats { self.paint.stats }

    /// What a full repaint would send now although nothing changed since the last `paint`: must be nothing (tests).
    #[doc(hidden)]
    pub fn stale(&mut self, t: &mut Tree, vp: &Viewport) -> Vec<u8> {
        let mut out = vec![];
        self.paint.stats.recorded = 0;
        if t.has_dirty() || !self.changes.is_empty() || self.paint.vp.is_none() { return out }
        self.paint.vp = None;
        self.paint(t, vp, &mut out);
        out
    }

    /// Appends the layers and properties that changed since the last call.
    pub fn paint(&mut self, t: &mut Tree, vp: &Viewport, out: &mut Vec<u8>) {
        let mut s = std::mem::take(&mut self.paint);
        let mut images = std::mem::take(&mut t.images);
        self.paint_with(t, vp, &mut s, &mut images, out);
        t.images = images;
        self.paint = s;
    }
    fn paint_with(&mut self, t: &Tree, vp: &Viewport, s: &mut State, images: &mut Images, out: &mut Vec<u8>) {
        s.stats = Stats::default();
        let n = t.len();
        if s.of.len() < n { s.of.resize(n, 0); s.memo.resize(n, (0, 0.0, 0.0)) }
        let changes = std::mem::take(&mut self.changes);
        let first = s.layers.is_empty();
        if self.geom(Id::HTML).is_none() { for id in changes { self.changed[id.0 as usize] = 0 } return }
        let all = first || s.vp != Some(*vp);
        s.vp = Some(*vp);
        let mut moved_props: Vec<Id> = vec![];
        let mut tree_changed = first;
        for &id in &changes {
            let bits = std::mem::take(&mut self.changed[id.0 as usize]);
            let own = s.layers.contains_key(&key(id, BOX));
            if bits & moved::GONE != 0 {
                tree_changed = true;
                let l = holder(t, s, id);
                touch(s, l);
                if self.geom(id).is_none() { s.of[id.0 as usize] = 0; continue }
            }
            let text = matches!(t[id].kind, Kind::Text(_));
            let wants = !text && t[id].connected && self.geom(id).is_some() && layered(t.style(id));
            if bits & moved::STACK != 0 || (own != wants && !text) {
                tree_changed = true;
                let mut l = inside(t, s, t[id].parent);
                let h = holder(t, s, id);
                touch(s, h);
                while l != 0 { touch(s, l); l = s.layers.get(&l).map_or(0, |x| x.up) }
            }
            if bits & (moved::PAINT | moved::SIZE | moved::LINES) != 0 {
                let l = if own { key(id, BOX) } else { holder(t, s, id) };
                touch(s, l);
                if own && bits & moved::SIZE != 0 { let up = s.layers[&key(id, BOX)].up; touch(s, up) }
                for p in [CONTENT, PLANE] { if s.layers.contains_key(&key(id, p)) { touch(s, key(id, p)) } }
            }
            if bits & moved::PLACE != 0 {
                let l = if own { s.layers[&key(id, BOX)].up } else { holder(t, s, id) };
                touch(s, l);
                tree_changed = true;
            }
            if bits & moved::PROPS != 0 && own && wants { moved_props.push(id) } else if bits & moved::PROPS != 0 { let l = holder(t, s, id); if self.geom(id).is_none() { touch(s, l) } }
            if bits & moved::SCROLL != 0 {
                let c = key(id, CONTENT);
                if s.layers.contains_key(&c) != (self.geom(id).is_some() && self.scroller(t, id)) || !s.layers.contains_key(&c) && t.element(id).is_some_and(|e| e.form.is_some()) {
                    let l = if own { key(id, BOX) } else { holder(t, s, id) };
                    touch(s, l);
                } else if let Some(p) = s.layers.get(&c).map(|l| l.props.clone()) {
                    let p = Props { scroll: snap_scroll(t[id].scroll, vp.dpr), ..p };
                    let l = s.layers.get_mut(&c).unwrap();
                    if l.props != p { render::props(out, c, &p); l.props = p; s.stats.props += 1 }
                }
            }
        }
        if s.focus != t.focus {
            for id in [s.focus, t.focus] { if id.some() && (id.0 as usize) < n && t[id].live { for p in [BOX, CONTENT] { if s.layers.contains_key(&key(id, p)) { touch(s, key(id, p)) } } let l = holder(t, s, id); touch(s, l) } }
            s.focus = t.focus;
        }
        if s.top != t.top_layer { s.top = t.top_layer.clone(); touch(s, key(Id::HTML, BOX)); tree_changed = true }
        if all { for l in s.layers.values_mut() { l.dirty = true } }
        if tree_changed || all { self.find_escapes(t, s) }
        let mut r = Rec { l: self, t, s, images, out, vp: *vp, list: List::default(), cur: 0, root: Id::NONE, frac: (0.0, 0.0), kids: vec![], stamp: 0, copy: false };
        for id in moved_props { r.props_only(id) }
        let root = key(Id::HTML, BOX);
        if first { r.s.layers.insert(root, new_layer(Id::HTML, 0, 0)); }
        // From the top, so that what a new list drops is known when its turn comes. A dropped layer is not recorded: a row
        // that scrolled and is now a grid would put the layers of its cards back where they were in the row.
        let mut lost: Vec<u32> = vec![];
        loop {
            if let Some((&k, _)) = r.s.layers.iter().filter(|(_, l)| l.dirty).min_by_key(|(k, l)| (l.depth, **k)) {
                if r.shown(k, root) { r.record(k) } else { r.s.layers.get_mut(&k).unwrap().dirty = false; lost.push(k) }
                continue;
            }
            // Something recorded since may show it again.
            let Some(i) = lost.iter().position(|&k| r.shown(k, root)) else { break };
            touch(r.s, lost.swap_remove(i));
        }
        let bg = r.root_colour();
        if r.s.root != Some(bg) { r.s.root = Some(bg); render::root(r.out, root, bg) }
        if first { let p = Props::default(); render::props(r.out, root, &p) }
        r.collect(root);
    }
    fn scroller(&self, t: &Tree, id: Id) -> bool {
        let c = t.style(id);
        let (x, y) = scrolls(c);
        c.display != Display::Inline && (x || y || t[id].scroll != (0.0, 0.0) && clips(c)) && !matches!(crate::layout::replaced(t, id), Some(_))
    }
    /// Out-of-flow boxes that a scroller between them and their containing block does not scroll.
    fn find_escapes(&self, t: &Tree, s: &mut State) {
        s.escapes.clear();
        s.out.clear();
        for id in self.out_nodes() {
            let Some(g) = self.geom(id) else { continue };
            let mut found = Id::NONE;
            for p in t.ancestors(id) {
                if p == g.container || p.is_none() || t[p].element().is_none() { break }
                if self.geom(p).is_none() { continue }
                if self.scroller(t, p) { found = p }
                if stacks(t.style(p), t[p].parent.some() && flexible(t.style(t[p].parent))) { break }
            }
            if found.some() { s.escapes.entry(found).or_default().push(id); s.out.insert(id); }
        }
    }
}
fn new_layer(node: Id, up: u32, depth: u32) -> Layer { Layer { node, list: List::default(), w: -1.0, h: -1.0, props: Props { opacity: -1.0, ..Props::default() }, kids: vec![], up, depth, frac: (0.0, 0.0), space: None, dirty: true } }
fn touch(s: &mut State, k: u32) { if let Some(l) = s.layers.get_mut(&k) { l.dirty = true } }
/// The layer whose list contains `id` (0: none).
fn holder(t: &Tree, s: &State, id: Id) -> u32 {
    let k = s.of[id.0 as usize];
    if k != 0 && s.layers.contains_key(&k) { k } else if t[id].live { inside(t, s, t[id].parent) } else { 0 }
}
/// The layer that paints what `id` contains.
fn inside(t: &Tree, s: &State, id: Id) -> u32 {
    if id.is_none() { return 0 }
    [CONTENT, PLANE, BOX].into_iter().map(|p| key(id, p)).find(|k| s.layers.contains_key(k)).unwrap_or_else(|| holder(t, s, id))
}
fn snap_scroll(s: (f32, f32), dpr: f32) -> (f32, f32) { ((s.0 * dpr).round() / dpr, (s.1 * dpr).round() / dpr) }

impl Rec<'_> {
    // ---- layers ----------------------------------------------------------------------------------------------------
    /// Records a dirty layer and sends it when it differs.
    fn record(&mut self, k: u32) {
        let Some(l) = self.s.layers.get_mut(&k) else { return };
        l.dirty = false;
        let (node, frac) = (l.node, l.frac);
        let alive = self.l.geom(node).is_some() || matches!(self.t[node].kind, Kind::Pseudo(crate::tree::Pseudo::Backdrop));
        if !self.t[node].connected || !alive { return }
        self.s.stats.recorded += 1;
        self.s.stamp += 1;
        let was = (std::mem::take(&mut self.list), self.cur, self.root, self.frac, std::mem::take(&mut self.kids), self.stamp, self.copy);
        (self.cur, self.root, self.frac, self.stamp) = (k, node, frac, self.s.stamp);
        self.copy = k % 4 == SHADE || was.6;
        let g = self.geo(node);
        let (mut w, mut h) = (g.w, g.h);
        match k % 4 {
            BOX => self.box_layer(node),
            CONTENT => { self.content(node); (w, h) = (w.max(g.border.left + g.scroll_w), h.max(g.border.top + g.scroll_h)) }
            PLANE => self.context(node),
            _ => self.shade(node),
        }
        let list = std::mem::replace(&mut self.list, was.0);
        let kids = std::mem::replace(&mut self.kids, was.4);
        (self.cur, self.root, self.frac, self.stamp, self.copy) = (was.1, was.2, was.3, was.5, was.6);
        let l = self.s.layers.get_mut(&k).unwrap();
        if l.list != list || l.w != w || l.h != h || kids != l.kids {
            render::layer(self.out, k, w, h, &list);
            self.s.stats.layers += 1;
            (l.list, l.w, l.h, l.kids) = (list, w, h, kids);
        }
    }
    /// Do the lists lead from the root to layer `k`?
    fn shown(&self, mut k: u32, root: u32) -> bool {
        while k != root {
            let Some(l) = self.s.layers.get(&k) else { return false };
            if !self.s.layers.get(&l.up).is_some_and(|u| u.kids.contains(&k)) { return false }
            k = l.up;
        }
        true
    }
    /// Shows layer `k` here.
    fn child(&mut self, k: u32, node: Id, props: Props, frac: (f32, f32), space: Option<M4>) {
        self.list.child(k);
        self.kids.push(k);
        let depth = self.s.layers.get(&self.cur).map_or(0, |l| l.depth) + 1;
        if self.copy && self.s.layers.contains_key(&k) { return }
        let (cur, fresh) = (self.cur, !self.s.layers.contains_key(&k));
        let l = self.s.layers.entry(k).or_insert_with(|| new_layer(node, cur, depth));
        (l.up, l.depth) = (cur, depth);
        if l.frac != frac { l.frac = frac; l.dirty = true }
        // A blurred copy has no changes of its own: it follows the list that shows it.
        if k % 4 == SHADE { l.dirty = true }
        l.space = space;
        if l.props != props { render::props(self.out, k, &props); l.props = props; self.s.stats.props += 1 }
        if fresh { self.record(k) }
    }
    /// Drops layers that nothing shows any more.
    fn collect(&mut self, root: u32) {
        let mut used = crate::hash::Set::default();
        let mut todo = vec![root];
        while let Some(k) = todo.pop() { if used.insert(k) { if let Some(l) = self.s.layers.get(&k) { todo.extend(&l.kids) } } }
        if used.len() == self.s.layers.len() { return }
        let mut gone: Vec<u32> = self.s.layers.keys().copied().filter(|k| !used.contains(k)).collect();
        gone.sort_unstable();
        for k in gone { self.s.layers.remove(&k); render::free(self.out, k); self.s.stats.freed += 1 }
    }
    /// The matrix and effects of `id` as a layer whose origin is snapped at `x`, `y` with `frac` left over.
    fn props_of(&self, id: Id, x: f32, y: f32, frac: (f32, f32), space: Option<M4>) -> Props {
        let c = self.t.style(id);
        let g = self.geo(id);
        let mut m = match space { Some(m) => Some(m), None => matrix::of(c, g.w, g.h).map(|m| self.lens(&g, m)) };
        if deep(c) && space.is_none() { m = None }
        let mut p = Props { x, y, opacity: c.opacity.clamp(0.0, 1.0), ..Props::default() };
        if c.backface_hidden && m.is_some_and(|m| turned(&m)) { p.opacity = 0.0 }
        if let (Some(v), true) = (&mut m, frac != (0.0, 0.0)) { *v = matrix::mul(&matrix::mul(&matrix::translate(frac.0, frac.1, 0.0), v), &matrix::translate(-frac.0, -frac.1, 0.0)) }
        p.matrix = m.filter(|m| *m != matrix::IDENTITY);
        for f in &c.filter { match f { Filter::Opacity(o) => p.opacity *= o.clamp(0.0, 1.0), Filter::Blur(b) => p.blur = b.max(0.0), _ => {} } }
        p.still = c.still;
        for f in &c.backdrop { match f { Filter::Blur(b) => p.backdrop_blur = b.max(0.0), Filter::Saturate(s) => p.backdrop_saturate = *s, _ => {} } }
        p
    }
    /// `m` seen through the `perspective` of the containing box.
    fn lens(&self, g: &Geom, m: M4) -> M4 {
        if g.container.is_none() { return m }
        let (pc, pg) = (self.t.style(g.container), self.geo(g.container));
        let Some(p) = matrix::perspective_of(pc, pg.w, pg.h) else { return m };
        matrix::mul(&matrix::mul(&matrix::mul(&matrix::translate(-g.x, -g.y, 0.0), &p), &matrix::translate(g.x, g.y, 0.0)), &m)
    }
    /// A transform or an opacity changed: nothing is recorded, unless the box takes part in a 3D scene.
    fn props_only(&mut self, id: Id) {
        let k = key(id, BOX);
        let Some(l) = self.s.layers.get(&k) else { return };
        let c = self.t.style(id);
        if l.space.is_some() || c.preserve_3d {
            let mut k = k;
            loop { let l = self.s.layers.get_mut(&k).unwrap(); l.dirty = true; if l.space.is_none() || l.up == 0 { break } k = l.up }
            return;
        }
        if c.filter.iter().any(|f| !matches!(f, Filter::Blur(_) | Filter::Opacity(_))) || l.kids.contains(&key(id, SHADE)) || l.list.b.first() == Some(&render::item::SAVE_COLOUR) { touch(self.s, k) }
        let l = &self.s.layers[&k];
        let p = self.props_of(id, l.props.x, l.props.y, l.frac, None);
        let l = self.s.layers.get_mut(&k).unwrap();
        if l.props != p { render::props(self.out, k, &p); l.props = p; self.s.stats.props += 1 }
    }

    // ---- geometry --------------------------------------------------------------------------------------------------
    fn geo(&self, id: Id) -> Geom {
        self.l.geom(id).copied().unwrap_or_else(|| Geom { w: self.vp.w, h: self.vp.h, scroll_w: self.vp.w, scroll_h: self.vp.h, ..Geom::default() })
    }
    /// The border box of `id` inside the current layer.
    fn at(&mut self, id: Id) -> (f32, f32) {
        if id == self.root { return self.frac }
        let m = self.s.memo[id.0 as usize];
        if m.0 == self.stamp { return (m.1, m.2) }
        let g = self.geo(id);
        let (x, y) = if g.container.some() {
            let (x, y) = self.at(g.container);
            // Only a layer root scrolls its content, and does it with a property.
            let s = if g.container != self.root && !self.under(g.container) { self.t[g.container].scroll } else { (0.0, 0.0) };
            (x + g.x - s.0, y + g.y - s.1)
        } else {
            let (x, y) = self.origin();
            (g.x - x, g.y - y)
        };
        self.s.memo[id.0 as usize] = (self.stamp, x, y);
        (x, y)
    }
    fn under(&self, id: Id) -> bool { self.t.contains(self.root, id) }
    /// The layer's origin from the viewport, transforms aside.
    fn origin(&self) -> (f32, f32) {
        let (mut x, mut y) = (-self.frac.0, -self.frac.1);
        let mut n = self.root;
        while n.some() {
            let g = self.geo(n);
            x += g.x; y += g.y;
            if g.container.some() { let s = self.t[g.container].scroll; x -= s.0; y -= s.1 }
            n = g.container;
        }
        (x, y)
    }
    /// The nearest position of the device's pixel grid.
    fn round(&self, v: f32) -> f32 { let g = if self.s.grid > 0.0 { self.s.grid } else { self.vp.dpr }; (v * g).round() / g }
    fn baseline(&self, v: f32) -> f32 { (v * self.vp.dpr).round() / self.vp.dpr }
    fn snap(&self, x: f32, y: f32, w: f32, h: f32) -> R { let (a, b) = (self.round(x), self.round(y)); R { x: a, y: b, w: self.round(x + w) - a, h: self.round(y + h) - b } }
    fn rect(&mut self, id: Id) -> R { let (x, y) = self.at(id); let g = self.geo(id); self.snap(x, y, g.w, g.h) }

    // ---- stacking contexts -----------------------------------------------------------------------------------------
    /// A stacking context or positioned box in the painting order of its parent context.
    fn enter(&mut self, id: Id) {
        let c = self.t.style(id);
        if !layered(c) { return self.context(id) }
        let (x, y) = self.at(id);
        let (sx, sy) = (self.round(x), self.round(y));
        let frac = if deep(c) { (0.0, 0.0) } else { (tidy(x - sx), tidy(y - sy)) };
        let p = self.props_of(id, sx, sy, frac, None);
        if !self.copy { self.s.of[id.0 as usize] = self.cur }
        self.child(key(id, BOX), id, p, frac, None)
    }
    /// The list of a box layer: its effects around its content.
    fn box_layer(&mut self, id: Id) {
        let c = self.t.style(id).clone();
        let space = self.s.layers.get(&key(id, BOX)).and_then(|l| l.space);
        if deep(&c) { return self.scene(id, space) }
        for f in &c.filter {
            if let Filter::DropShadow(s) = f { if !self.copy { self.child(key(id, SHADE), id, Props { x: s.dx, y: s.dy, blur: s.blur / 2.0, ..Props::default() }, self.frac, None) } }
        }
        let m = colour_matrix(&c.filter);
        if let Some(m) = &m { self.list.save_colour(m) }
        self.context(id);
        if m.is_some() { self.list.restore() }
    }
    /// The blurred copy behind a `drop-shadow()`.
    fn shade(&mut self, id: Id) {
        let Some(Filter::DropShadow(s)) = self.t.style(id).filter.iter().find(|f| matches!(f, Filter::DropShadow(_))).cloned() else { return };
        let ch = |k: u32| (s.color.0 >> k & 255) as f32 / 255.0;
        self.list.save_colour(&[0., 0., 0., 0., ch(16), 0., 0., 0., 0., ch(8), 0., 0., 0., 0., ch(0), 0., 0., 0., ch(24), 0.]);
        self.context(id);
        self.list.restore();
    }
    /// A `preserve-3d` box: its own plane and its transformed children, far to near.
    fn scene(&mut self, id: Id, space: Option<M4>) {
        let g = self.geo(id);
        let own = match space { Some(m) => m, None => self.lens(&g, matrix::of(self.t.style(id), g.w, g.h).unwrap_or(matrix::IDENTITY)) };
        let depth = |m: &M4, w: f32, h: f32| { let (x, y) = (w / 2.0, h / 2.0); (m[2] * x + m[6] * y + m[14]) / (m[3] * x + m[7] * y + m[15]).abs().max(1e-6) };
        let mut v: Vec<(f32, u32, Id, M4)> = vec![(depth(&own, g.w, g.h), key(id, PLANE), id, own)];
        for k in self.kids_3d(id) {
            let kg = self.geo(k);
            let m = matrix::mul(&matrix::mul(&own, &matrix::translate(kg.x, kg.y, 0.0)), &matrix::of(self.t.style(k), kg.w, kg.h).unwrap_or(matrix::IDENTITY));
            v.push((depth(&m, kg.w, kg.h), key(k, BOX), k, m));
        }
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, k, n, m) in v {
            let mut p = self.props_of(n, 0.0, 0.0, (0.0, 0.0), Some(m));
            // A nested scene has no plane of its own: its layers carry the whole matrix.
            if k % 4 == BOX && deep(self.t.style(n)) { p.matrix = None }
            if !self.copy { self.s.of[n.0 as usize] = self.cur }
            self.child(k, n, p, (0.0, 0.0), Some(m));
        }
    }
    fn kids_3d(&self, id: Id) -> Vec<Id> {
        self.t.boxes(id).filter(|k| !matches!(self.t[*k].kind, Kind::Text(_)) && self.l.geom(*k).is_some_and(|g| g.container == id) && { let c = self.t.style(*k); !c.transform.is_empty() || c.preserve_3d || c.backface_hidden }).collect()
    }
    fn is_item(&self, id: Id, parent_flexible: bool) -> bool { let c = self.t.style(id); c.display != Display::Contents && (c.position != Position::Static || stacks(c, parent_flexible)) }
    fn gone(&self, id: Id) -> bool { self.l.geom(id).is_none() && self.t.style(id).display != Display::Contents || self.t.top_layer.contains(&id) }

    /// The positioned descendants and nested contexts of `id`, in tree order.
    fn gather(&self, ctx: Id, id: Id, v: &mut Vec<Item>) {
        let flex = flexible(self.t.style(id));
        let scene = deep(self.t.style(ctx)) && self.cur % 4 == PLANE;
        for c in self.t.boxes(id) {
            if matches!(self.t[c].kind, Kind::Text(_)) || self.gone(c) || self.s.out.contains(&c) { continue }
            if scene && id == ctx && self.s.layers.get(&self.s.layers[&self.cur].up).is_some_and(|_| self.kids_3d(ctx).contains(&c)) { continue }
            let s = self.t.style(c);
            if self.is_item(c, flex) {
                let context = stacks(s, flex);
                v.push(self.item(ctx, c, if context || s.position != Position::Static { s.z_index.unwrap_or(0) } else { 0 }));
                if context { continue }
            }
            if self.t.element(c).is_some_and(|e| e.svg) { continue }
            if self.l.scroller(self.t, c) { if let Some(e) = self.s.escapes.get(&c) { for o in e { v.push(self.item(ctx, *o, self.t.style(*o).z_index.unwrap_or(0))) } } continue }
            self.gather(ctx, c, v)
        }
    }
    fn item(&self, ctx: Id, id: Id, z: i32) -> Item {
        let mut clip = vec![];
        let mut n = self.geo(id).container;
        let mut inside = false;
        while n.some() {
            if n == ctx { inside = true; break }
            if !self.t.contains(ctx, n) { break }
            let c = self.t.style(n);
            if (clips(c) && c.display != Display::Inline || c.clip != Clip::None) && !self.l.scroller(self.t, n) { clip.push(n) }
            n = self.geo(n).container;
        }
        clip.reverse();
        let c = self.t.style(id);
        Item { z, id, ctx: stacks(c, flexible(self.t.style(self.t[id].parent))), clip, inside }
    }

    fn context(&mut self, id: Id) {
        let c = self.t.style(id).clone();
        // A layer's root is held by the layer around it.
        if self.root != id || id == Id::HTML { self.visit(id) }
        let mut saves = 0;
        if c.clip != Clip::None { self.clip_shape(id, &c); saves += 1 }
        if let Some(m) = &c.mask { let r = self.rect(id); if let Some(p) = gradient(m, r) { self.list.save_mask(r, &p); saves += 1 } }
        self.decor(id, &c);
        if self.l.scroller(self.t, id) { self.scroll_context(id) } else { self.content(id) }
        self.outline(id, &c);
        if id == Id::HTML { self.top_layer() }
        for _ in 0..saves { self.list.restore() }
    }
    fn visit(&mut self, id: Id) { if !self.copy { self.s.of[id.0 as usize] = self.cur } }
    /// Everything inside a stacking context.
    fn content(&mut self, id: Id) {
        let mut items = vec![];
        if !self.t.element(id).is_some_and(|e| e.svg) { self.gather(id, id, &mut items) }
        items.sort_by_key(|i| i.z);
        let first = items.partition_point(|i| i.z < 0);
        // The clip of a scroller is a property of its content layer.
        let own = self.cur % 4 != CONTENT || self.root != id;
        let clipped = own && self.open_clip(id);
        for i in &items[..first] { self.paint_item(id, i, clipped) }
        self.blocks(id);
        self.lines(id);
        for i in &items[first..] { self.paint_item(id, i, clipped) }
        if clipped { self.list.restore() }
    }
    fn paint_item(&mut self, ctx: Id, i: &Item, clipped: bool) {
        let free = clipped && !i.inside;
        if free { self.list.restore() }
        let mut saves = 0;
        for c in &i.clip { let s = self.t.style(*c).clone(); if s.clip != Clip::None { self.clip_shape(*c, &s); saves += 1 } if self.open_clip(*c) { saves += 1 } }
        if i.ctx { self.enter(i.id) } else { self.atomic(i.id) }
        for _ in 0..saves { self.list.restore() }
        if free { self.open_clip(ctx); }
    }
    fn top_layer(&mut self) {
        for d in self.t.top_layer.clone() {
            if self.l.geom(d).is_none() { continue }
            let b = self.t.element(d).map_or(Id::NONE, |e| e.backdrop);
            if b.some() && self.t.style(b).display != Display::None {
                let c = self.t.style(b).clone();
                if layered(&c) { let p = self.props_of(b, 0.0, 0.0, (0.0, 0.0), None); self.visit(b); self.child(key(b, BOX), b, p, (0.0, 0.0), None) }
                else { self.visit(b); self.decor(b, &c) }
            }
            self.visit(d);
            self.enter(d);
        }
    }
    /// The clip of a box that hides its overflow (`false`: it does not).
    fn open_clip(&mut self, id: Id) -> bool {
        let c = self.t.style(id);
        if !clips(c) || c.display == Display::Inline || matches!(self.t[id].kind, Kind::Text(_)) || crate::layout::replaced(self.t, id).is_some() || id == Id::HTML || id == Id::BODY && self.viewport_scrolls() { return false }
        let (r, k) = self.padding_box(id);
        let c = self.t.style(id);
        let (x, y) = (c.overflow_x != Overflow::Visible || c.contain, c.overflow_y != Overflow::Visible || c.contain);
        let far = 1e5;
        let r = R { x: if x { r.x } else { r.x - far }, w: if x { r.w } else { r.w + 2.0 * far }, y: if y { r.y } else { r.y - far }, h: if y { r.h } else { r.h + 2.0 * far } };
        self.list.save_clip(r, &if x && y { k } else { [0.0; 8] });
        true
    }
    /// `overflow` of the body belongs to the viewport while the root has none.
    fn viewport_scrolls(&self) -> bool { let c = self.t.style(Id::HTML); c.overflow_x == Overflow::Visible && c.overflow_y == Overflow::Visible }
    fn padding_box(&mut self, id: Id) -> (R, Radii) {
        let g = self.geo(id);
        let r = self.rect(id);
        (inset(r, &g.border), inner(&radii(self.t.style(id), g.w, g.h), &g.border))
    }
    fn clip_shape(&mut self, id: Id, c: &Computed) {
        let (x, y) = self.at(id);
        let g = self.geo(id);
        let v = |l: Len, o: f32| l.resolve(o).unwrap_or(0.0);
        match &c.clip {
            Clip::Polygon(p) => {
                use render::Verb::*;
                let mut path: Vec<render::Verb> = p.iter().enumerate().map(|(i, q)| { let (a, b) = (x + v(q.0, g.w), y + v(q.1, g.h)); if i == 0 { M(a, b) } else { L(a, b) } }).collect();
                path.push(Z);
                self.list.save_clip_path(&path)
            }
            Clip::Inset(s, r) => self.list.save_clip(R { x: x + v(s.left, g.w), y: y + v(s.top, g.h), w: (g.w - v(s.left, g.w) - v(s.right, g.w)).max(0.0), h: (g.h - v(s.top, g.h) - v(s.bottom, g.h)).max(0.0) }, &[*r; 8]),
            Clip::None => self.list.save_clip(R { x, y, w: g.w, h: g.h }, &[0.0; 8]),
        }
    }
    /// A scroller that is a stacking context: what it holds without scrolling it (`position: fixed`) is painted around its content.
    fn scroll_context(&mut self, id: Id) {
        let mut items: Vec<Item> = self.s.escapes.get(&id).map_or(vec![], |e| e.iter().map(|o| self.item(id, *o, self.t.style(*o).z_index.unwrap_or(0))).collect());
        items.sort_by_key(|i| i.z);
        let first = items.partition_point(|i| i.z < 0);
        for i in &items[..first] { self.paint_item(id, i, false) }
        self.scroll_layer(id);
        for i in &items[first..] { self.paint_item(id, i, false) }
    }
    fn scroll_layer(&mut self, id: Id) {
        let (x, y) = self.at(id);
        let (sx, sy) = (self.round(x), self.round(y));
        let frac = (tidy(x - sx), tidy(y - sy));
        let (r, k) = self.padding_box(id);
        let p = Props { x: sx, y: sy, clip: Some((R { x: r.x - sx, y: r.y - sy, ..r }, k)), scroll: snap_scroll(self.t[id].scroll, self.vp.dpr), ..Props::default() };
        self.child(key(id, CONTENT), id, p, frac, None)
    }

    // ---- normal flow -----------------------------------------------------------------------------------------------
    /// 0: part of its parent's lines or plane; 1: a block; 2: painted as a unit among the lines.
    fn level(&self, id: Id, flex: bool) -> u8 {
        if flex || self.l.scroller(self.t, id) { return 2 }
        match self.l.box_kind(id) { None => 0, Some(true) => 2, Some(false) => 1 }
    }
    /// Backgrounds of block-level descendants.
    fn blocks(&mut self, id: Id) {
        let t = self.t;
        let flex = flexible(t.style(id));
        if flex || t.element(id).is_some_and(|e| e.svg) { return }
        for c in t.boxes(id) {
            if matches!(t[c].kind, Kind::Text(_)) || self.gone(c) || self.is_item(c, false) { continue }
            if t.style(c).display == Display::Contents { self.blocks(c); continue }
            match self.level(c, false) {
                0 => {}
                1 => { self.visit(c); let s = t.style(c).clone(); self.decor(c, &s); let k = self.open_clip(c); let n = self.list.b.len(); self.blocks(c); if k { self.close(n) } }
                _ => if self.l.box_kind(c) == Some(false) { self.visit(c); let s = t.style(c).clone(); self.decor(c, &s) }
            }
        }
    }
    /// Ends a clip; one that holds nothing is taken back.
    fn close(&mut self, start: usize) {
        if self.list.b.len() == start { self.list.b.truncate(start - 49) } else { self.list.restore() }
    }
    /// Text, inline boxes, atomic boxes and replaced content.
    fn lines(&mut self, id: Id) {
        let t = self.t;
        if let Some(r) = crate::layout::replaced(t, id) { return self.replaced(id, r) }
        let flex = flexible(t.style(id));
        if let Kind::Pseudo(_) = t[id].kind { self.text(id) }
        if t.style(id).list_marker { self.marker(id) }
        for c in t.boxes(id) {
            if let Kind::Text(_) = t[c].kind { self.visit(c); self.text(c); continue }
            if self.gone(c) || self.is_item(c, flex) { continue }
            if t.style(c).display == Display::Contents { if flex { self.flex_contents(c) } else { self.lines(c) } continue }
            match self.level(c, flex) {
                0 => { self.visit(c); self.inline_box(c); self.lines(c) }
                1 => { let k = self.open_clip(c); let n = self.list.b.len(); self.lines(c); if k { self.close(n) } let s = t.style(c); if s.outline.0 > 0.0 { let s = s.clone(); self.outline(c, &s) } }
                _ => if self.l.box_kind(c) == Some(false) && !flex { self.scroll_layer(c); let s = t.style(c).clone(); self.outline(c, &s) } else { self.atomic(c) }
            }
        }
    }
    fn flex_contents(&mut self, id: Id) {
        for c in self.t.boxes(id) {
            if let Kind::Text(_) = self.t[c].kind { self.visit(c); self.text(c); continue }
            if self.gone(c) || self.is_item(c, true) { continue }
            if self.t.style(c).display == Display::Contents { self.flex_contents(c) } else { self.atomic(c) }
        }
    }
    /// A box painted in one go; its positioned descendants belong to the context around it.
    fn atomic(&mut self, id: Id) {
        self.visit(id);
        let c = self.t.style(id).clone();
        if self.l.box_kind(id).is_none() { self.inline_box(id); return self.lines(id) }
        self.decor(id, &c);
        if self.l.scroller(self.t, id) { self.scroll_layer(id) } else {
            let k = self.open_clip(id);
            let n = self.list.b.len();
            self.blocks(id);
            self.lines(id);
            if k { self.close(n) }
        }
        self.outline(id, &c);
    }

    // ---- decoration ------------------------------------------------------------------------------------------------
    /// Shadows, background and border.
    fn decor(&mut self, id: Id, c: &Computed) {
        if c.visibility == Visibility::Hidden || c.display == Display::Contents { return }
        let g = self.geo(id);
        let r = self.rect(id);
        let k = radii(c, g.w, g.h);
        if id == Id::HTML || id == Id::BODY && self.canvas_node() == Id::BODY {
            // Its background covers the viewport.
            if self.canvas_node() == id && !c.bg.is_empty() { let v = R { x: 0.0, y: 0.0, w: self.vp.w, h: self.vp.h }; self.images(c, v, v, &[0.0; 8]) }
            return self.frame(c, &g, r, &k);
        }
        self.fill(c, &g, r, &k)
    }
    fn fill(&mut self, c: &Computed, g: &Geom, r: R, k: &Radii) {
        if r.w <= 0.0 && r.h <= 0.0 { return }
        for s in c.shadows.iter().rev().filter(|s| !s.inset && s.color.alpha() > 0) { self.list.shadow(r, k, s.dx, s.dy, s.blur, s.spread, s.color, false) }
        // Glass takes its shape from the first box of the layer.
        if c.bg_color.alpha() > 0 || !c.backdrop.is_empty() { self.solid(r, k, &Paint::Color(c.bg_color)) }
        if !c.bg.is_empty() { self.images(c, r, inset(r, &g.border), k) }
        if c.shadows.iter().any(|s| s.inset) {
            let (p, pk) = (inset(r, &g.border), inner(k, &g.border));
            for s in c.shadows.iter().rev().filter(|s| s.inset && s.color.alpha() > 0) { self.list.shadow(p, &pk, s.dx, s.dy, s.blur, s.spread, s.color, true) }
        }
        self.frame(c, g, r, k)
    }
    fn solid(&mut self, r: R, k: &Radii, p: &Paint) { if r.w > 0.0 && r.h > 0.0 { if *k == [0.0; 8] { self.list.rect(r, p) } else { self.list.rrect(r, k, p) } } }
    fn frame(&mut self, c: &Computed, g: &Geom, r: R, k: &Radii) {
        let b = &g.border;
        let w = [b.top, b.right, b.bottom, b.left];
        let s = [c.border_style.top, c.border_style.right, c.border_style.bottom, c.border_style.left];
        let col = [c.border_color.top, c.border_color.right, c.border_color.bottom, c.border_color.left];
        let shown = |i: usize| w[i] > 0.0 && s[i] != BorderStyle::None && col[i].alpha() > 0;
        // One item per style.
        for (n, st) in [BorderStyle::Solid, BorderStyle::Dashed, BorderStyle::Dotted].into_iter().enumerate() {
            if (0..4).any(|i| shown(i) && s[i] == st) { self.list.border(r, k, w, std::array::from_fn(|i| if s[i] == st { col[i] } else { Rgba::TRANSPARENT }), n as u8) }
        }
    }
    fn outline(&mut self, id: Id, c: &Computed) {
        let (w, st, col, off) = c.outline;
        if w <= 0.0 || st == BorderStyle::None || col.alpha() == 0 || c.visibility == Visibility::Hidden || self.l.geom(id).is_none() { return }
        let g = self.geo(id);
        let r = self.rect(id);
        let d = w + off;
        let mut k = radii(c, g.w, g.h);
        for v in &mut k { if *v > 0.0 { *v = (*v + d).max(0.0) } }
        self.list.border(R { x: r.x - d, y: r.y - d, w: r.w + 2.0 * d, h: r.h + 2.0 * d }, &k, [w; 4], [col; 4], match st { BorderStyle::Dashed => 1, BorderStyle::Dotted => 2, _ => 0 })
    }
    /// The element whose background is the canvas's.
    fn canvas_node(&self) -> Id { let c = self.t.style(Id::HTML); if c.bg_color.alpha() == 0 && c.bg.is_empty() { Id::BODY } else { Id::HTML } }
    fn root_colour(&self) -> Rgba {
        let c = self.t.style(self.canvas_node()).bg_color;
        // Pages are white where nothing is painted.
        let a = c.alpha() as u32;
        if a == 255 { return c }
        let ch = |s: u32| ((c.0 >> s & 255) * a + 255 * (255 - a) + 127) / 255 << s;
        Rgba(0xff00_0000 | ch(16) | ch(8) | ch(0))
    }
    /// Background images over `area`, positioned in `base`; the first layer is on top.
    fn images(&mut self, c: &Computed, area: R, base: R, k: &Radii) {
        for b in c.bg.iter().rev() {
            let doc = if let BgImage::Url(u) = &b.image { self.l.docs.get(u) } else { None };
            let (id, natural) = match (&b.image, &doc) {
                (BgImage::Gradient(_), _) => (0, None),
                (_, Some(d)) => (0, if d.sized() { Some(d.size) } else { Some((d.size.0, d.size.1)) }),
                (BgImage::Url(u), None) => { let id = self.images.request(u); match self.images.size(id) { Some((w, h)) if w > 0 && h > 0 => (id, Some((w as f32, h as f32))), _ => continue } }
            };
            let (w, h) = match (b.size, natural) {
                (BgSize::Size(a, b), n) => match (a.resolve(base.w), b.resolve(base.h), n) {
                    (Some(a), Some(b), _) => (a, b),
                    (Some(a), None, Some((nw, nh))) => (a, a * nh / nw),
                    (None, Some(b), Some((nw, nh))) => (b * nw / nh, b),
                    (a, b, None) => (a.unwrap_or(base.w), b.unwrap_or(base.h)),
                    (None, None, Some(n)) => n,
                },
                (BgSize::Auto, None) | (BgSize::Cover | BgSize::Contain, None) => (base.w, base.h),
                (BgSize::Auto, Some(n)) => if doc.as_ref().is_some_and(|d| !d.sized()) { let z = (base.w / n.0).min(base.h / n.1); (n.0 * z, n.1 * z) } else { n },
                (BgSize::Cover, Some(n)) => { let z = (base.w / n.0).max(base.h / n.1); (n.0 * z, n.1 * z) }
                (BgSize::Contain, Some(n)) => { let z = (base.w / n.0).min(base.h / n.1); (n.0 * z, n.1 * z) }
            };
            if w <= 0.0 || h <= 0.0 { continue }
            let (x, y) = (base.x + b.pos.0.resolve(base.w - w).unwrap_or(0.0), base.y + b.pos.1.resolve(base.h - h).unwrap_or(0.0));
            let tile = R { x, y, w, h };
            let covers = tile.x <= area.x + 0.01 && tile.y <= area.y + 0.01 && tile.x + w >= area.x + area.w - 0.01 && tile.y + h >= area.y + area.h - 0.01;
            // A tile that reaches from border to border is drawn once, over the borders too.
            let whole = covers || natural.is_none() && (w - base.w).abs() < 0.01 && (h - base.h).abs() < 0.01 && x == base.x && y == base.y;
            if let (BgImage::Gradient(g), true) = (&b.image, whole) { if let Some(p) = gradient(g, tile) { self.solid(area, k, &p) } continue }
            if id != 0 && b.repeat == (true, true) && !covers { self.solid(area, k, &Paint::Pattern { image: id, tile }); continue }
            // Tiles that show, one by one.
            let span = |from: f32, len: f32, at: f32, step: f32, on: bool| if on { (((from - at) / step).floor() as i32, ((from + len - at) / step).ceil() as i32) } else { (0, 1) };
            let (x0, x1) = span(area.x, area.w, x, w, b.repeat.0);
            let (y0, y1) = span(area.y, area.h, y, h, b.repeat.1);
            if (x1 - x0) as i64 * (y1 - y0) as i64 > 4096 { continue }
            self.list.save_clip(area, k);
            for j in y0..y1 {
                for i in x0..x1 {
                    let r = R { x: x + i as f32 * w, y: y + j as f32 * h, w, h };
                    match (&b.image, &doc) {
                        (BgImage::Gradient(g), _) => if let Some(p) = gradient(g, r) { self.list.rect(r, &p) },
                        (_, Some(d)) => { let r = self.snap(r.x, r.y, r.w, r.h); d.draw(r.x, r.y, r.w, r.h, &mut self.list) }
                        _ => self.list.image(id, r, &[0.0; 8], R { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, 1.0),
                    }
                }
            }
            self.list.restore();
        }
    }

    // ---- lines -----------------------------------------------------------------------------------------------------
    /// The lines that hold `id`, and the origin of their coordinates in this layer.
    fn with_lines(&mut self, id: Id, f: impl FnOnce(&mut Self, &Ifc, f32, f32)) {
        let Some(g) = self.l.geom(id).copied() else { return };
        let Some((b, dx, dy)) = self.l.line_box(id) else { return };
        let (x, y) = if g.container == self.root { self.frac } else { self.at(g.container) };
        let Some(ifc) = self.l.take_lines(b) else { return };
        f(self, &ifc, x + dx, y + dy);
        self.l.put_lines(b, ifc);
    }
    /// Background and border of an inline box, one piece per line.
    fn inline_box(&mut self, id: Id) {
        let c = self.t.style(id);
        if c.visibility == Visibility::Hidden || c.bg_color.alpha() == 0 && c.bg.is_empty() && c.shadows.is_empty() && self.geo(id).border == Sides::all(0.0) { return }
        let c = c.clone();
        let g = self.geo(id);
        self.with_lines(id, |s, ifc, x, y| {
            for f in ifc.frags.iter().filter(|f| f.node == id && f.kind == FragKind::Box && !f.hidden) {
                let mut g = g;
                let mut k = radii(&c, f.w, f.h);
                if !f.first { g.border.left = 0.0; for i in [0, 1, 6, 7] { k[i] = 0.0 } }
                if !f.last { g.border.right = 0.0; for i in 2..6 { k[i] = 0.0 } }
                let r = s.snap(x + f.x, y + f.y, f.w, f.h);
                s.fill(&c, &g, r, &k)
            }
        })
    }
    /// A text node, or the text of a pseudo element.
    fn text(&mut self, id: Id) {
        let t = self.t;
        let owner = if let Kind::Text(_) = t[id].kind { t[id].parent } else { id };
        let c = t.style(owner);
        if c.visibility == Visibility::Hidden || c.color.alpha() == 0 && c.text_shadows.is_empty() { return }
        if !self.s.show_edited && t.focus.some() && t.focus == owner { return }
        for s in c.text_shadows.iter().rev() { let (colour, d) = (s.color, (s.dx, s.dy)); self.text_in(id, owner, colour, d, s.blur) }
        self.text_in(id, owner, c.color, (0.0, 0.0), 0.0)
    }
    fn text_in(&mut self, id: Id, owner: Id, colour: Rgba, d: (f32, f32), blur: f32) {
        let c = self.t.style(owner);
        let weight = self.l.fonts.weight(c.family, c.font_weight);
        let deco = c.underline as u8 | (c.line_through as u8) << 1;
        self.with_lines(id, |s, ifc, x, y| {
            for f in ifc.frags.iter().filter(|f| f.node == id && f.kind == FragKind::Text && !f.hidden) {
                // Chrome rounds the top of the line, not the baseline.
                let (x, base) = (x + f.x + d.0, s.baseline(s.round(y + f.top) + f.base - f.top + d.1));
                let (end, dots) = match f.cut { Some((e, at)) => (e, Some(at)), None => (f.end, None) };
                let text = ifc.text.get(f.start as usize..end as usize).unwrap_or("");
                let w = if let Some(at) = dots { at - f.x } else { f.w };
                if !text.is_empty() && !(text == " " && deco == 0) { s.list.text_blur(blur); s.list.text(x, base, c.family as u8, weight, c.italic, c.font_size, c.letter_spacing, colour, deco, w, text) }
                if let Some(at) = dots { let w = s.l.dots(c); s.list.text_blur(blur); s.list.text(x - f.x + at, base, c.family as u8, weight, c.italic, c.font_size, c.letter_spacing, colour, deco, w, ELLIPSIS) }
            }
        })
    }
    /// The bullet of a list item (Chrome's disc).
    fn marker(&mut self, id: Id) {
        let c = self.t.style(id);
        if c.visibility == Visibility::Hidden { return }
        let m = self.l.fonts.line(&FontKey::of(c));
        let (x, y) = self.at(id);
        let g = self.geo(id);
        let half = c.line_height.map_or(0.0, |h| ((h - m.ascent - m.descent) / 2.0).floor());
        let asc: f32 = m.ascent.round();
        let size = (((asc * 2.0 / 3.0).floor() + 1.0) / 2.0).floor();
        let top = (3.0f32 * (asc - (asc * 2.0 / 3.0).floor()) / 2.0).floor();
        let r = self.snap(x + g.border.left + g.padding.left - (asc * 2.0 / 3.0).floor() - size - 1.0, y + g.border.top + g.padding.top + half + top, size, size);
        let col = c.color;
        self.list.rrect(r, &[size / 2.0; 8], &Paint::Color(col));
    }

    // ---- replaced elements and controls ----------------------------------------------------------------------------
    fn replaced(&mut self, id: Id, kind: Rep) {
        let t = self.t;
        let c = t.style(id);
        let Some(e) = t.element(id) else { return };
        if c.visibility == Visibility::Hidden { return }
        let g = self.geo(id);
        let (x, y) = self.at(id);
        let s = Sides { top: g.border.top + g.padding.top, right: g.border.right + g.padding.right, bottom: g.border.bottom + g.padding.bottom, left: g.border.left + g.padding.left };
        let r = self.snap(x + s.left, y + s.top, g.w - s.left - s.right, g.h - s.top - s.bottom);
        let k = inner(&radii(c, g.w, g.h), &s);
        match kind {
            Rep::Svg => if r.w > 0.0 && r.h > 0.0 { svg::inline(t, id, r.x, r.y, r.w, r.h, &mut self.list) },
            Rep::Canvas => if r.w > 0.0 && r.h > 0.0 && e.canvas.0 > 0 && e.canvas.1 > 0 { self.list.canvas(canvas_key(t, id), r, &k) },
            Rep::Image => {
                if e.image == 0 || r.w <= 0.0 || r.h <= 0.0 { return }
                let doc = self.images.get(e.image).map(|i| i.url.clone()).and_then(|u| self.l.docs.get(&u));
                let Some((nw, nh)) = doc.as_ref().map(|d| d.size).or_else(|| self.images.size(e.image).map(|(w, h)| (w as f32, h as f32))) else { return };
                if nw <= 0.0 || nh <= 0.0 { return }
                let z = match c.object_fit { ObjectFit::Fill => None, ObjectFit::Contain => Some((r.w / nw).min(r.h / nh)), ObjectFit::Cover => Some((r.w / nw).max(r.h / nh)), ObjectFit::None => Some(1.0), ObjectFit::ScaleDown => Some((r.w / nw).min(r.h / nh).min(1.0)) };
                let full = match z { None => r, Some(z) => { let (w, h) = (nw * z, nh * z); let p = |l: Len, f: f32| l.resolve(f).unwrap_or(0.0); R { x: r.x + p(c.object_position.0, r.w - w), y: r.y + p(c.object_position.1, r.h - h), w, h } } };
                if let Some(d) = doc {
                    self.list.save_clip(r, &k);
                    d.draw(full.x, full.y, full.w, full.h, &mut self.list);
                    self.list.restore();
                    return;
                }
                let (x0, y0, x1, y1) = (full.x.max(r.x), full.y.max(r.y), (full.x + full.w).min(r.x + r.w), (full.y + full.h).min(r.y + r.h));
                if x1 <= x0 || y1 <= y0 { return }
                let dst = R { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
                let whole = (dst.w - r.w).abs() < 0.01 && (dst.h - r.h).abs() < 0.01;
                if !whole && k != [0.0; 8] { self.list.save_clip(r, &k) }
                self.list.image(e.image, dst, &if whole { k } else { [0.0; 8] }, R { x: (x0 - full.x) / full.w, y: (y0 - full.y) / full.h, w: dst.w / full.w, h: dst.h / full.h }, 1.0);
                if !whole && k != [0.0; 8] { self.list.restore() }
            }
            Rep::Field | Rep::Area | Rep::Select => self.control_text(id, kind, r, y),
            Rep::Check => if !c.appearance_none { self.check(e.form.as_ref().is_some_and(|f| f.checked), e.form.as_ref().is_some_and(|f| f.ty == InputType::Radio), r) },
            Rep::Range => self.range(id, r),
            Rep::Frame => {}
        }
    }
    fn control_text(&mut self, id: Id, kind: Rep, r: R, top: f32) {
        let t = self.t;
        if !self.s.show_edited && t.focus == id && kind != Rep::Select { return }
        let (text, placeholder) = t.control_text(id);
        if text.is_empty() { return }
        let e = t.element(id).unwrap();
        let c = if placeholder && e.placeholder.some() { t.style(e.placeholder) } else { t.style(id) };
        let own = t.style(id);
        let mut ifc = Ifc::plain(id, &text, own);
        ifc.shape(self.l, t);
        ifc.break_lines(if kind == Rep::Area { r.w } else { f32::INFINITY });
        let line = own.line_height.map_or_else(|| self.l.fonts.line(&FontKey::of(own)).height, crate::layout::unit);
        let base = self.l.first_baseline(id).unwrap_or(line * 0.8);
        let weight = self.l.fonts.weight(own.family, own.font_weight);
        let scroll = t[id].scroll;
        let rows = ifc.rows_text();
        let pad = if kind == Rep::Select && !own.appearance_none { 4.0 } else { 0.0 };
        let fits = kind != Rep::Area && rows.first().is_some_and(|l| l.2 <= r.w + 0.5) || kind == Rep::Area && rows.len() as f32 * line <= r.h + 0.5;
        if !fits { self.list.save_clip(r, &[0.0; 8]) }
        for (i, (a, b, w)) in rows.into_iter().enumerate() {
            let free = r.w - w;
            let x = r.x + pad - scroll.0 + match own.text_align { TextAlign::Center if free > 0.0 => free / 2.0, TextAlign::Right | TextAlign::End if free > 0.0 => free, _ => 0.0 };
            let y = self.round(top + base + i as f32 * line - scroll.1);
            let s = text[a..b].trim_end_matches('\n');
            if !s.is_empty() { self.list.text(x, y, own.family as u8, weight, own.italic, own.font_size, own.letter_spacing, faded(c.color, c.opacity), 0, w, s) }
        }
        if !fits { self.list.restore() }
        if kind == Rep::Select && !own.appearance_none {
            // The native arrow.
            let (x, y) = (r.x + r.w - 14.0, r.y + r.h / 2.0 - 2.0);
            use render::Verb::*;
            self.list.path([1.0, 0.0, 0.0, 1.0, x, y], None, false, Some((own.color, 1.5, 0, 0)), &[], &[M(0.0, 0.0), L(4.0, 4.0), L(8.0, 0.0)]);
        }
    }
    /// Chrome's checkbox and radio button.
    fn check(&mut self, on: bool, radio: bool, r: R) {
        use render::Verb::*;
        let k = if radio { [r.w / 2.0; 8] } else { [2.0; 8] };
        if on {
            self.list.rrect(r, &k, &Paint::Color(Rgba(0xff00_75ff)));
            if radio { let i = r.w * 0.19; self.list.border(R { x: r.x + 1.0, y: r.y + 1.0, w: r.w - 2.0, h: r.h - 2.0 }, &[r.w / 2.0 - 1.0; 8], [i; 4], [Rgba(0xffff_ffff); 4], 0) }
            else { let z = r.w / 13.0; self.list.path([z, 0.0, 0.0, z, r.x, r.y], None, false, Some((Rgba(0xffff_ffff), 1.9, 0, 0)), &[], &[M(2.6, 6.8), L(5.2, 9.4), L(10.4, 3.6)]) }
        } else {
            self.list.rrect(r, &k, &Paint::Color(Rgba(0xffff_ffff)));
            self.list.border(r, &k, [1.0; 4], [Rgba(0xff76_7676); 4], 0)
        }
    }
    /// A slider. The app has one, whose thumb is styled with `::-webkit-slider-thumb` (16 px, 2 px white ring).
    fn range(&mut self, id: Id, r: R) {
        let t = self.t;
        let c = t.style(id);
        let e = t.element(id).unwrap();
        let num = |n: &str, d: f32| e.attr(n).and_then(|v| v.parse().ok()).unwrap_or(d);
        let (lo, hi) = (num("min", 0.0), num("max", 100.0));
        let v: f32 = e.form.as_ref().and_then(|f| f.value.parse().ok()).unwrap_or((lo + hi) / 2.0);
        let f = if hi > lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
        let mid = r.y + r.h / 2.0;
        if !c.appearance_none {
            let track = R { x: r.x, y: mid - 4.0, w: r.w, h: 8.0 };
            self.list.rrect(track, &[4.0; 8], &Paint::Color(Rgba(0xffef_efef)));
            self.list.border(track, &[4.0; 8], [1.0; 4], [Rgba(0xffb2_b2b2); 4], 0);
            self.list.rrect(R { w: (f * (r.w - 16.0) + 8.0).max(0.0), ..track }, &[4.0; 8], &Paint::Color(Rgba(0xff00_75ff)));
            return self.list.rrect(R { x: r.x + f * (r.w - 16.0), y: mid - 8.0, w: 16.0, h: 16.0 }, &[8.0; 8], &Paint::Color(Rgba(0xff00_75ff)));
        }
        let (ink, ring) = (Rgba(0xff1a_1a1a), Rgba(0xffff_ffff));
        let b = R { x: r.x + f * (r.w - 16.0), y: mid - 8.0, w: 16.0, h: 16.0 };
        self.list.shadow(b, &[8.0; 8], 0.0, 2.0, 6.0, 0.0, Rgba(0x4700_0000), false);
        self.list.rrect(b, &[8.0; 8], &Paint::Color(ink));
        self.list.border(b, &[8.0; 8], [2.0; 4], [ring; 4], 0)
    }
}
/// Rounding noise of positions is no fraction.
fn tidy(v: f32) -> f32 { let v = (v * 4096.0).round() / 4096.0; if v == 0.0 { 0.0 } else { v } }
