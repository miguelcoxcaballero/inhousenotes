//! Layout: turns the styled tree into boxes with Chrome's geometry.
//!
//! * `mod.rs` — the box tree: which nodes make boxes, anonymous boxes, incremental rebuilds, resulting [`Geom`]s.
//! * `flow.rs` — sizing: block flow, replaced elements and form controls here, flex and grid through `taffy`.
//! * `inline.rs` — inline formatting contexts: white space, line breaking, line boxes, vertical alignment.
//! * `positioned.rs` — absolutely and fixed positioned boxes.
//!
//! Boxes keep their measurements between updates; a change clears only the boxes between it and the root (or the
//! nearest out-of-flow box), so the cost of an update follows the size of the change.
mod flow;
pub(crate) use flow::unit;
pub(crate) mod inline;
mod positioned;

use crate::computed::{Computed, Display, Filter, Overflow, Position, Sides};
use crate::text::{FontKey, Fonts, TextMetrics};
use crate::tree::{dirty, Geom, Id, InputType, Kind, Tree, Viewport};
use inline::Ifc;
use std::rc::Rc;

/// Index of a box. 0 is "none".
pub(crate) type B = u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum What {
    /// Block container with block-level children (or none).
    Block,
    /// Block container with inline content; its lines are in `ifc`.
    Lines,
    Flex,
    Grid,
    /// Content comes from outside CSS: images, canvases, SVG, form controls.
    Replaced(Rep),
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Rep { Image, Canvas, Svg, Field, Area, Select, Check, Range, Frame }

/// How a node takes part in its parent's layout; a change rebuilds the parent's boxes.
type Sig = u32;

pub(crate) struct Bx {
    /// The node (for an anonymous box: the node whose children it wraps).
    pub node: Id,
    pub anon: bool,
    pub live: bool,
    /// Holds a line of its own for `<button>`: content is centred vertically.
    pub centre: bool,
    /// Width `auto` means shrink-to-fit also in block flow (buttons, controls, replaced elements, keywords).
    pub shrink: bool,
    pub what: What,
    /// Containing box in the box tree (for out-of-flow boxes: where the box would have been).
    pub parent: B,
    pub kids: Vec<B>,
    /// Out-of-flow: 0 no, 1 absolute, 2 fixed; and the box it is positioned against (0: the viewport).
    pub out: u8,
    pub cb: B,
    /// For out-of-flow boxes whose parent is not a line box: the in-flow sibling before it.
    pub after: B,
    /// Clamped number of lines.
    pub clamp: Option<u32>,
    pub style: taffy::Style,
    pub cache: flow::Cache,
    /// Position from the parent box's border box, and size.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub border: Sides<f32>,
    pub padding: Sides<f32>,
    pub margin: Sides<f32>,
    /// First and last baselines from the top of the border box.
    pub base: (Option<f32>, Option<f32>),
    pub ifc: Option<Box<Ifc>>,
    pub mark: bool,
}

/// Rectangle of one piece of a text node or inline box on a line, from the border box of `container`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fragment { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

pub struct Layout {
    pub fonts: Fonts,
    pub(crate) bx: Vec<Bx>,
    free: Vec<B>,
    /// Box of each node, by id; inline boxes point to the box whose lines hold them.
    pub(crate) of: Vec<B>,
    sig: Vec<Sig>,
    geoms: Vec<Option<Geom>>,
    /// Bits for paint, by node: see [`moved`].
    pub(crate) changed: Vec<u8>,
    pub(crate) changes: Vec<Id>,
    root: B,
    /// Out-of-flow boxes in document order.
    outs: Vec<B>,
    vp: Viewport,
    tracks: std::collections::HashMap<B, (Vec<f32>, Vec<f32>)>,
    /// Counts `PerformLayout` runs, to notice when measuring disturbed final positions.
    performs: u64,
    pub(crate) paint: crate::paint::State,
    /// Vector pictures the layout and paint know without the platform.
    pub(crate) docs: crate::svg::Docs,
    /// What the last `update` did (tests and the profiler read it).
    pub stats: Stats,
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Stats { pub rebuilt: u32, pub laid_out: bool, pub computed: u32 }

/// Bits of `Layout::changed`.
pub(crate) mod moved {
    pub const SIZE: u8 = 1;
    pub const PLACE: u8 = 2;
    pub const LINES: u8 = 4;
    pub const GONE: u8 = 8;
    pub const PAINT: u8 = 16;
    pub const PROPS: u8 = 32;
    pub const STACK: u8 = 64;
    pub const SCROLL: u8 = 128;
}

/// Boxes that position fixed descendants (and make stacking contexts).
pub(crate) fn traps_fixed(c: &Computed) -> bool {
    !c.transform.is_empty() || c.perspective.is_some() || c.preserve_3d || c.contain || c.will_change
        || c.filter.iter().any(|f| !matches!(f, Filter::Opacity(_))) || !c.filter.is_empty() || !c.backdrop.is_empty()
}

fn signature(t: &Tree, id: Id) -> Sig {
    let c = t.style(id);
    let out = matches!(c.position, Position::Absolute | Position::Fixed);
    (c.display as u32) | (c.position as u32) << 4 | (traps_fixed(c) as u32) << 7 | (out as u32) << 8 | 1 << 9
        | (c.line_clamp.map_or(0, |n| n + 1) << 10) | ((t.top_layer.contains(&id) as u32) << 20)
}

impl Layout {
    pub fn new(fonts: Fonts) -> Layout {
        Layout {
            fonts, bx: vec![blank(Id::NONE)], free: vec![], of: vec![], sig: vec![], geoms: vec![], changed: vec![], changes: vec![], root: 0, outs: vec![],
            vp: Viewport { w: 0.0, h: 0.0, dpr: 0.0, safe: [0.0; 4] }, tracks: Default::default(), performs: 0, paint: Default::default(), docs: Default::default(), stats: Stats::default(),
        }
    }

    /// Lays out what changed since the last call. Styles must be up to date.
    pub fn update(&mut self, t: &mut Tree, vp: &Viewport) {
        self.stats = Stats::default();
        let n = t.len();
        if self.of.len() < n {
            self.of.resize(n, 0);
            self.sig.resize(n, 0);
            self.geoms.resize(n, None);
            self.changed.resize(n, 0);
        }
        let resized = self.vp != *vp;
        if resized {
            self.fonts.subpixel_system = vp.dpr >= 1.5;
            self.vp = *vp;
            if self.root != 0 { self.invalidate(self.root); for o in self.outs.clone() { self.invalidate(o) } }
        }
        let mut owners: Vec<B> = vec![];
        let mut fresh = vec![];
        let mut layout = resized;
        for (id, bits) in t.take_dirty() {
            if !t[id].connected { continue }
            let mut p = 0;
            if bits & (dirty::PAINT | dirty::TEXT_PAINT | dirty::CHILDREN) != 0 { p |= moved::PAINT }
            if bits & dirty::PROPS != 0 { p |= moved::PROPS }
            if bits & dirty::STACK != 0 { p |= moved::STACK }
            if bits & dirty::SCROLL != 0 { p |= moved::SCROLL }
            self.touch(id, p);
            let sig = match t[id].kind { Kind::Text(_) => 0, _ => signature(t, id) };
            let flipped = sig != self.sig[id.0 as usize];
            if bits & (dirty::LAYOUT | dirty::CHILDREN) == 0 && !(bits & (dirty::PROPS | dirty::STACK) != 0 && flipped) {
                // An image that arrived, or a field whose text changed, may change size.
                if bits & dirty::PAINT != 0 && self.sized_by_content(t, id) { self.invalidate(self.of[id.0 as usize]); layout = true }
                continue;
            }
            layout = true;
            if flipped { fresh.push(id) }
            let own = self.owner(t, id);
            // A node that takes part in another way gets a new box from its parent; its old one must not claim the children.
            if let (Some(b), false) = (own, flipped) {
                if self.bx[b as usize].node == id && !self.bx[b as usize].anon { self.restyle(t, b) }
                owners.push(b);
            }
            if flipped || own.is_none() { if let Some(b) = self.owner(t, t[id].parent) { owners.push(b) } }
        }
        let gone = t.take_removed();
        for id in &gone { self.of[id.0 as usize] = 0; self.sig[id.0 as usize] = 0; }
        if self.root == 0 { self.root = self.build(t, Id::HTML, 0); layout = true; fresh.clear() }
        if !owners.is_empty() || !gone.is_empty() || self.outs.is_empty() {
            for id in fresh { if id != Id::HTML { self.of[id.0 as usize] = 0 } }
            owners.sort_unstable();
            owners.dedup();
            for b in owners { if self.current(b) { self.invalidate(b); self.rebuild(t, b); self.stats.rebuilt += 1 } }
            self.sweep(t);
        }
        if !layout && gone.is_empty() { return }
        self.stats.laid_out = true;
        self.flow(t);
        self.finish(t);
    }

    pub fn geom(&self, id: Id) -> Option<&Geom> { self.geoms.get(id.0 as usize)?.as_ref() }
    /// Content-box width of a node: the reference of `cqi`.
    pub fn content_width(&self, id: Id) -> Option<f32> { self.geom(id).map(|g| g.w - g.border.left - g.border.right - g.padding.left - g.padding.right) }
    /// Used sizes of a grid's columns and rows.
    pub fn tracks(&self, id: Id) -> Option<(Vec<f32>, Vec<f32>)> { self.tracks.get(self.of.get(id.0 as usize)?).cloned() }
    /// The pieces of a text node or an inline element on its lines, from the border box of `geom(id).container`.
    pub fn fragments(&self, id: Id) -> Vec<Fragment> {
        let Some(&b) = self.of.get(id.0 as usize) else { return vec![] };
        let bx = &self.bx[b as usize];
        let Some(ifc) = &bx.ifc else { return vec![] };
        let (dx, dy) = if bx.anon { (bx.x, bx.y) } else { (0.0, 0.0) };
        ifc.fragments(id).map(|f| Fragment { x: f.x + dx, y: f.y + dy, w: f.w, h: f.h }).collect()
    }
    /// The byte index in `tree.control_text(id)` nearest to a point of the border box of a text control.
    pub fn caret(&mut self, t: &Tree, id: Id, x: f32, y: f32) -> usize {
        let (text, placeholder) = t.control_text(id);
        let Some(g) = self.geom(id).copied() else { return 0 };
        if placeholder { return 0 }
        let c = t.style(id);
        let line = c.line_height.unwrap_or_else(|| self.fonts.line(&FontKey::of(c)).height);
        let mut ifc = Ifc::plain(id, &text, c);
        let width = g.w - g.border.left - g.border.right - g.padding.left - g.padding.right;
        let area = t.tag(id) == "textarea";
        ifc.shape(self, t);
        ifc.break_lines(if area { width } else { f32::INFINITY });
        let row = if area { ((y - g.border.top - g.padding.top + t[id].scroll.1) / line).max(0.0) as usize } else { 0 };
        ifc.nearest(row, x - g.border.left - g.padding.left + t[id].scroll.0).min(text.len())
    }

    // ---- what paint asks -------------------------------------------------------------------------------------------
    /// Nodes of the out-of-flow boxes.
    pub(crate) fn out_nodes(&self) -> impl Iterator<Item = Id> + '_ { self.outs.iter().map(|b| self.bx[*b as usize].node) }
    /// `None`: no box of its own (text, inline boxes); `true`: on a line; `false`: a block, flex or grid box.
    pub(crate) fn box_kind(&self, id: Id) -> Option<bool> {
        let b = *self.of.get(id.0 as usize)? as usize;
        let x = &self.bx[b];
        if b == 0 || x.node != id || x.anon { return None }
        let p = &self.bx[x.parent as usize];
        Some(x.parent != 0 && p.what == What::Lines && x.out == 0)
    }
    /// The box whose lines hold `id`, and its origin from the border box of `geom(id).container`.
    pub(crate) fn line_box(&self, id: Id) -> Option<(B, f32, f32)> {
        let b = *self.of.get(id.0 as usize)?;
        let x = &self.bx[b as usize];
        x.ifc.as_ref()?;
        Some(if x.anon { (b, x.x, x.y) } else { (b, 0.0, 0.0) })
    }
    pub(crate) fn take_lines(&mut self, b: B) -> Option<Box<Ifc>> { self.bx[b as usize].ifc.take() }
    pub(crate) fn put_lines(&mut self, b: B, i: Box<Ifc>) { self.bx[b as usize].ifc = Some(i) }
    pub(crate) fn first_baseline(&self, id: Id) -> Option<f32> { self.bx[*self.of.get(id.0 as usize)? as usize].base.0 }
    /// Width of an ellipsis.
    pub(crate) fn dots(&mut self, c: &Computed) -> f32 { let mut v = vec![]; self.fonts.advance(&FontKey::of(c), inline::ELLIPSIS, c.letter_spacing != 0.0, &mut v); v.iter().sum() }

    // ---- box tree --------------------------------------------------------------------------------------------------
    pub(crate) fn touch(&mut self, id: Id, bits: u8) {
        if bits == 0 { return }
        let c = &mut self.changed[id.0 as usize];
        if *c == 0 { self.changes.push(id) }
        *c |= bits;
    }
    fn sized_by_content(&self, t: &Tree, id: Id) -> bool {
        let b = self.of[id.0 as usize];
        b != 0 && !matches!(t[id].kind, Kind::Text(_)) && matches!(self.bx[b as usize].what, What::Replaced(Rep::Image | Rep::Canvas | Rep::Select))
    }
    /// The box whose children hold the boxes of `id`'s children.
    fn owner(&self, t: &Tree, mut id: Id) -> Option<B> {
        loop {
            if id.is_none() { return None }
            let b = self.of[id.0 as usize];
            if b != 0 {
                // A text or inline node points at its line container, possibly an anonymous child of the owner.
                let bx = &self.bx[b as usize];
                return Some(if bx.anon { bx.parent } else { b });
            }
            if id == Id::HTML { return None }
            id = t[id].parent;
        }
    }
    /// Whether `b` is still the box of its node. A node that changed its part got another one, and with it the boxes of
    /// its children: rebuilding the old box would take them back and leave them under a slot that is about to be freed.
    fn current(&self, b: B) -> bool {
        let x = &self.bx[b as usize];
        if !x.live || x.node.is_none() { return false }
        let o = self.of[x.node.0 as usize];
        o == b || self.bx[o as usize].anon && self.bx[o as usize].parent == b
    }
    fn alloc(&mut self, node: Id) -> B {
        match self.free.pop() {
            Some(b) => { self.bx[b as usize] = blank(node); b }
            None => { self.bx.push(blank(node)); self.bx.len() as B - 1 }
        }
    }
    /// Forgets the measurements of a box and of everything that depends on them.
    pub(crate) fn invalidate(&mut self, mut b: B) {
        while b != 0 {
            let x = &mut self.bx[b as usize];
            x.cache.clear();
            if let Some(i) = &mut x.ifc { i.forget() }
            if x.out != 0 { break }
            b = x.parent;
        }
    }

    /// Makes the box of an element (not inline, not `none`) and its content.
    fn build(&mut self, t: &Tree, id: Id, parent: B) -> B {
        let b = self.alloc(id);
        self.bx[b as usize].parent = parent;
        self.of[id.0 as usize] = b;
        self.restyle(t, b);
        self.rebuild(t, b);
        b
    }
    /// Refreshes what the box takes from its node's style.
    fn restyle(&mut self, t: &Tree, b: B) {
        let id = self.bx[b as usize].node;
        self.sig[id.0 as usize] = signature(t, id);
        let c = t.style(id);
        let rep = replaced(t, id);
        let button = t.tag(id) == "button";
        let x = &mut self.bx[b as usize];
        x.style = flow::style(c);
        x.what = match (rep, c.display) {
            (Some(r), _) => What::Replaced(r),
            (_, Display::Flex | Display::InlineFlex) => What::Flex,
            (_, Display::Grid | Display::InlineGrid) => What::Grid,
            _ => if x.ifc.is_some() { What::Lines } else { What::Block },
        };
        x.shrink = rep.is_some() || button || flow::keyword(c.width);
        x.centre = button && matches!(x.what, What::Block | What::Lines);
        x.clamp = if c.display == Display::WebkitBox { c.line_clamp } else { None };
        x.out = match c.position { Position::Absolute => 1, Position::Fixed => 2, _ => 0 };
        if t.top_layer.contains(&id) { x.out = 3 }
        x.style.item_is_table = x.shrink;
        x.style.item_is_replaced = matches!(rep, Some(Rep::Image | Rep::Canvas | Rep::Svg | Rep::Field | Rep::Select | Rep::Area | Rep::Range));
    }

    /// (Re)creates the children of a box, keeping the boxes of children that did not change.
    fn rebuild(&mut self, t: &Tree, b: B) {
        let id = self.bx[b as usize].node;
        self.bx[b as usize].kids.clear();
        self.bx[b as usize].ifc = None;
        let what = self.bx[b as usize].what;
        if matches!(what, What::Replaced(_)) { return }
        let items = matches!(what, What::Flex | What::Grid);
        let mut run = Run { ifc: Ifc::new(id, t.style(id)), used: false };
        let mut any_block = false;
        let mut kids: Vec<B> = vec![];
        self.collect(t, b, id, items, &mut run, &mut kids, &mut any_block);
        if items || any_block {
            self.close_run(t, b, &mut run, &mut kids);
            if items { kids.sort_by_key(|k| if self.bx[*k as usize].anon { 0 } else { t.style(self.bx[*k as usize].node).order }) }
            self.bx[b as usize].kids = kids;
            if !items { self.bx[b as usize].what = What::Block }
        } else if run.ifc.has_content() {
            self.adopt(b, &run.ifc);
            self.bx[b as usize].ifc = Some(Box::new(std::mem::replace(&mut run.ifc, Ifc::new(id, t.style(id)))));
            self.bx[b as usize].what = What::Lines;
        } else {
            // Only collapsed white space and perhaps out-of-flow boxes.
            for o in run.ifc.outs() { self.bx[o as usize].parent = b; self.bx[o as usize].after = 0; }
            self.adopt(b, &run.ifc);
            self.bx[b as usize].what = What::Block;
        }
    }
    /// Points the nodes of an inline run at the box that holds its lines.
    fn adopt(&mut self, b: B, ifc: &Ifc) {
        for id in ifc.nodes() { self.of[id.0 as usize] = b }
        for k in ifc.boxes() { self.bx[k as usize].parent = b }
    }
    /// Ends an anonymous block: it exists only if it has something to show.
    fn close_run(&mut self, t: &Tree, b: B, run: &mut Run, kids: &mut Vec<B>) {
        if !std::mem::take(&mut run.used) { return }
        let id = self.bx[b as usize].node;
        let ifc = std::mem::replace(&mut run.ifc, Ifc::new(id, t.style(id)));
        if !ifc.has_content() {
            let after = kids.last().copied().unwrap_or(0);
            for o in ifc.outs() { self.bx[o as usize].parent = b; self.bx[o as usize].after = after; }
            for n in ifc.nodes() { self.of[n.0 as usize] = 0 }
            return;
        }
        let a = self.alloc(id);
        self.adopt(a, &ifc);
        let x = &mut self.bx[a as usize];
        x.anon = true;
        x.parent = b;
        x.what = What::Lines;
        x.style = taffy::Style { display: taffy::Display::Block, ..Default::default() };
        x.ifc = Some(Box::new(ifc));
        kids.push(a);
    }
    /// Walks the children of `id` into the inline run or into block-level boxes. `items`: `b` is a flex or grid box.
    fn collect(&mut self, t: &Tree, b: B, id: Id, items: bool, run: &mut Run, kids: &mut Vec<B>, any_block: &mut bool) {
        for c in t.boxes(id) {
            if let Kind::Text(s) = &t[c].kind {
                run.used = true;
                run.ifc.text(c, s, t.style(id));
                continue;
            }
            let s = t.style(c);
            self.sig[c.0 as usize] = signature(t, c);
            if s.display == Display::None { self.of[c.0 as usize] = 0; continue }
            if s.display == Display::Contents { self.of[c.0 as usize] = 0; self.collect(t, b, c, items, run, kids, any_block); continue }
            let out = matches!(s.position, Position::Absolute | Position::Fixed) || t.top_layer.contains(&c);
            let inline = s.display == Display::Inline && replaced(t, c).is_none();
            if inline && !out && !items && !self.has_block(t, c) {
                run.used = true;
                self.of[c.0 as usize] = 0;
                run.ifc.open(c, s);
                if let Kind::Pseudo(_) = t[c].kind { if let crate::computed::Content::Text(x) = &s.content { run.ifc.text(c, x, s) } }
                if t.tag(c) == "br" { run.ifc.newline(c) }
                self.collect(t, b, c, false, run, kids, any_block);
                run.ifc.close(c, s);
                continue;
            }
            let had = self.of[c.0 as usize];
            let k = if had != 0 && self.bx[had as usize].node == c && !self.bx[had as usize].anon { had } else { self.build(t, c, b) };
            self.bx[k as usize].parent = b;
            if out {
                // In a line (or before anything else) it stays in the run, which knows its static position.
                self.bx[k as usize].after = kids.last().copied().unwrap_or(0);
                if !items { run.used = true; run.ifc.out(k, inline_level(s.display)) } else if run.used { self.close_run(t, b, run, kids); self.bx[k as usize].after = kids.last().copied().unwrap_or(0) }
                continue;
            }
            if !items && (inline_level(s.display) || (s.display == Display::Inline)) {
                run.used = true;
                run.ifc.atom(c, k);
                continue;
            }
            self.close_run(t, b, run, kids);
            *any_block = true;
            kids.push(k);
        }
        // A pseudo element that is a block, a flex item or positioned: its text is its only content.
        if let (Kind::Pseudo(_), crate::computed::Content::Text(x)) = (&t[id].kind, &t.style(id).content) {
            if self.bx[b as usize].node == id && !x.is_empty() { run.used = true; run.ifc.text(id, x, t.style(id)) }
        }
        if self.bx[b as usize].node == id && t.style(id).list_marker { run.ifc.marker = true }
    }
    /// An inline element that contains a block is laid out as a block.
    fn has_block(&self, t: &Tree, id: Id) -> bool {
        t.boxes(id).any(|c| match t[c].kind {
            Kind::Text(_) => false,
            _ => {
                let s = t.style(c);
                match s.display {
                    Display::None => false,
                    _ if matches!(s.position, Position::Absolute | Position::Fixed) => false,
                    Display::Inline | Display::Contents => self.has_block(t, c),
                    Display::Block | Display::Flex | Display::Grid | Display::WebkitBox => replaced(t, c).is_none() || s.display != Display::Inline,
                    _ => false,
                }
            }
        })
    }
    /// After a structural change: frees unreachable boxes, orders out-of-flow boxes, finds their containing blocks.
    fn sweep(&mut self, t: &Tree) {
        for b in &mut self.bx { b.mark = false }
        self.outs.clear();
        self.mark(t, self.root, 0, 0);
        for b in 1..self.bx.len() {
            if !self.bx[b].mark && self.bx[b].live {
                let id = self.bx[b].node;
                if self.of[id.0 as usize] == b as B { self.of[id.0 as usize] = 0 }
                self.bx[b] = blank(Id::NONE);
                self.bx[b].live = false;
                self.free.push(b as B);
            }
        }
        for n in 0..self.of.len() {
            // Nodes under a removed subtree or a hidden box no longer have one.
            let b = self.of[n];
            if b != 0 && !self.bx[b as usize].live { self.of[n] = 0 }
        }
    }
    fn mark(&mut self, t: &Tree, b: B, abs: B, fixed: B) {
        let i = b as usize;
        self.bx[i].mark = true;
        let (mut abs, mut fixed) = (abs, fixed);
        if self.bx[i].out != 0 {
            let cb = match self.bx[i].out { 1 => abs, 2 => fixed, _ => 0 };
            if cb != self.bx[i].cb { self.bx[i].cb = cb; self.bx[i].cache.clear() }
            self.outs.push(b);
        }
        if !self.bx[i].anon {
            let c = t.style(self.bx[i].node);
            let traps = traps_fixed(c);
            if traps { fixed = b }
            if traps || c.position != Position::Static || self.bx[i].out != 0 { abs = b }
        }
        // Document order: in-flow and out-of-flow children interleaved is not needed, only ancestors first.
        let kids = std::mem::take(&mut self.bx[i].kids);
        for &k in &kids { debug_assert_eq!(self.bx[k as usize].parent, b); self.mark(t, k, abs, fixed) }
        self.bx[i].kids = kids;
        if let Some(ifc) = self.bx[i].ifc.take() {
            for (k, cb) in ifc.boxes_with_inline_cb(t) {
                let abs = if cb.is_none() { abs } else if self.bx[i].anon { self.bx[i].parent } else { b };
                debug_assert_eq!(self.bx[k as usize].parent, b);
                self.mark(t, k, abs, fixed);
            }
            self.bx[i].ifc = Some(ifc);
        }
        // Out-of-flow boxes of flex, grid and block containers are only reachable through the tree.
        if !self.bx[i].anon {
            let id = self.bx[i].node;
            self.mark_outs(t, id, b, abs, fixed);
        }
    }
    fn mark_outs(&mut self, t: &Tree, id: Id, b: B, abs: B, fixed: B) {
        if matches!(self.bx[b as usize].what, What::Replaced(_)) { return }
        for c in t.boxes(id).collect::<Vec<_>>() {
            if matches!(t[c].kind, Kind::Text(_)) { continue }
            let k = self.of[c.0 as usize];
            if k == 0 { if matches!(t.style(c).display, Display::Contents) { self.mark_outs(t, c, b, abs, fixed) } continue }
            let x = &self.bx[k as usize];
            if x.node == c && !x.anon && x.out != 0 && !x.mark { self.mark(t, k, abs, fixed) }
        }
    }

    // ---- results ---------------------------------------------------------------------------------------------------
    /// Copies positions into the nodes' geometry and notes what changed.
    fn finish(&mut self, t: &Tree) {
        let mut seen = std::mem::take(&mut self.paint.seen);
        seen.clear();
        seen.resize(self.of.len(), false);
        self.place(t, self.root, 0.0, 0.0, Id::NONE, &mut seen);
        for i in 0..self.geoms.len() {
            if !seen[i] && self.geoms[i].is_some() {
                self.geoms[i] = None;
                self.touch(Id(i as u32), moved::GONE);
            }
        }
        self.paint.seen = seen;
        for i in 0..self.outs.len() {
            let b = self.outs[i];
            let cb = self.bx[b as usize].cb;
            let _ = (b, cb);
        }
        self.overflow(t);
    }
    /// `dx`, `dy`: the box parent's origin from the border box of `container`.
    fn place(&mut self, t: &Tree, b: B, dx: f32, dy: f32, container: Id, seen: &mut [bool]) {
        let i = b as usize;
        let (x, y) = (self.bx[i].x + dx, self.bx[i].y + dy);
        let (inner, ix, iy) = if self.bx[i].anon { (container, x, y) } else {
            let id = self.bx[i].node;
            let b = &self.bx[i];
            let container = if b.out != 0 { self.bx[b.cb as usize].node } else { container };
            self.set(id, Geom { container, x, y, w: b.w, h: b.h, border: b.border, padding: b.padding, scroll_w: 0.0, scroll_h: 0.0 }, seen);
            (id, 0.0, 0.0)
        };
        for k in 0..self.bx[i].kids.len() { let k = self.bx[i].kids[k]; self.place(t, k, ix, iy, inner, seen) }
        if let Some(ifc) = self.bx[i].ifc.take() {
            for (id, f) in ifc.unions() {
                let c = t.style(id);
                let text = matches!(t[id].kind, Kind::Text(_));
                let g = Geom { container: inner, x: f.x + ix, y: f.y + iy, w: f.w, h: f.h,
                    border: if text { Sides::all(0.0) } else { c.border }, padding: if text { Sides::all(0.0) } else { flow::px_sides(&c.padding, self.bx[i].w) }, scroll_w: 0.0, scroll_h: 0.0 };
                self.set(id, g, seen);
            }
            for k in ifc.boxes() { if self.bx[k as usize].out == 0 { self.place(t, k, ix, iy, inner, seen) } }
            if ifc.relaid.take() { let id = self.bx[i].node; self.touch(id, moved::LINES) }
            self.bx[i].ifc = Some(ifc);
        }
        if b == self.root { for o in 0..self.outs.len() { let o = self.outs[o]; self.place(t, o, 0.0, 0.0, Id::NONE, seen) } }
    }
    fn set(&mut self, id: Id, mut g: Geom, seen: &mut [bool]) {
        seen[id.0 as usize] = true;
        let old = self.geoms[id.0 as usize];
        let mut bits = 0;
        match old {
            Some(o) => {
                if o.w != g.w || o.h != g.h || o.border != g.border || o.padding != g.padding { bits |= moved::SIZE }
                if o.x != g.x || o.y != g.y || o.container != g.container { bits |= moved::PLACE }
                (g.scroll_w, g.scroll_h) = (o.scroll_w, o.scroll_h);
            }
            None => bits = moved::SIZE | moved::PLACE | moved::STACK,
        }
        self.geoms[id.0 as usize] = Some(g);
        self.touch(id, bits);
    }

    /// Scrollable overflow of every box, children first.
    fn overflow(&mut self, t: &Tree) {
        // Extents (right, bottom) from each node's border box, collected into its container.
        let mut ext: Vec<(f32, f32)> = vec![(0.0, 0.0); self.geoms.len()];
        let mut order = std::mem::take(&mut self.paint.order);
        order.clear();
        self.preorder(t, self.root, &mut order);
        for o in 0..self.outs.len() { let o = self.outs[o]; self.preorder(t, o, &mut order) }
        // Out-of-flow boxes come after their containing blocks, and reversed before them.
        for &b in order.iter().rev() {
            let x = &self.bx[b as usize];
            let id = x.node;
            let Some(g) = self.geoms[id.0 as usize] else { continue };
            let c = t.style(id);
            let e = &mut ext[id.0 as usize];
            let scrolls = c.overflow_x != Overflow::Visible || c.overflow_y != Overflow::Visible;
            let (pw, ph) = (g.w - g.border.left - g.border.right, g.h - g.border.top - g.border.bottom);
            let content = self.content_extent(b);
            e.0 = e.0.max(content.0 + if scrolls { g.padding.right } else { 0.0 });
            e.1 = e.1.max(content.1 + if scrolls { g.padding.bottom } else { 0.0 });
            let (sw, sh) = ((e.0 - g.border.left).max(pw), (e.1 - g.border.top).max(ph));
            // What this box adds to its container: its own box and, where it does not clip, what sticks out.
            let (mut r, mut btm) = (g.w, g.h);
            if c.overflow_x == Overflow::Visible && !c.contain { r = r.max(e.0) }
            if c.overflow_y == Overflow::Visible && !c.contain { btm = btm.max(e.1) }
            let (mut x0, mut y0) = (r, btm);
            if let Some(m) = crate::matrix::of(c, g.w, g.h) {
                let ps = [(0.0, 0.0), (r, 0.0), (0.0, btm), (r, btm)].map(|(x, y)| crate::matrix::map(&m, x, y));
                x0 = ps.iter().map(|p| p.0).fold(f32::MIN, f32::max);
                y0 = ps.iter().map(|p| p.1).fold(f32::MIN, f32::max);
            }
            let fixed = x.out >= 2;
            let g = self.geoms[id.0 as usize].as_mut().unwrap();
            if g.scroll_w != sw || g.scroll_h != sh {
                (g.scroll_w, g.scroll_h) = (sw, sh);
                self.touch(id, moved::SCROLL);
            }
            let g = self.geoms[id.0 as usize].unwrap();
            if g.container.some() && !fixed && !(r <= 0.0 && btm <= 0.0) {
                let p = &mut ext[g.container.0 as usize];
                p.0 = p.0.max(g.x + x0);
                p.1 = p.1.max(g.y + y0);
            }
        }
        self.paint.order = order;
    }
    fn preorder(&self, t: &Tree, b: B, out: &mut Vec<B>) {
        let x = &self.bx[b as usize];
        if !x.anon { out.push(b) }
        for &k in &x.kids { self.preorder(t, k, out) }
        if let Some(i) = &x.ifc { for k in i.boxes() { if self.bx[k as usize].out == 0 { self.preorder(t, k, out) } } }
    }
    /// Right and bottom edges of a box's in-flow content (margins included), from its border box.
    fn content_extent(&self, b: B) -> (f32, f32) {
        let x = &self.bx[b as usize];
        let mut e = (0.0f32, 0.0f32);
        if let Some(i) = &x.ifc { let (r, btm) = i.extent(); e = (r, btm) }
        for &k in &x.kids {
            let c = &self.bx[k as usize];
            e.0 = e.0.max(c.x + c.w + c.margin.right.max(0.0));
            e.1 = e.1.max(c.y + c.h + c.margin.bottom.max(0.0));
            if c.anon { let (r, btm) = self.content_extent(k); e.0 = e.0.max(c.x + r); e.1 = e.1.max(c.y + btm); }
        }
        e
    }
}

struct Run { ifc: Ifc, used: bool }

fn inline_level(d: Display) -> bool { matches!(d, Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid) }

/// Elements whose content is not laid out as CSS boxes.
pub(crate) fn replaced(t: &Tree, id: Id) -> Option<Rep> {
    let e = t.element(id)?;
    if e.svg { return (e.tag == "svg").then_some(Rep::Svg) }
    Some(match e.tag.as_str() {
        "img" => Rep::Image,
        "canvas" => Rep::Canvas,
        "iframe" => Rep::Frame,
        "textarea" => Rep::Area,
        "select" => Rep::Select,
        "input" => match e.form.as_ref().map_or(InputType::Text, |f| f.ty) {
            // Without the native look it is an ordinary box, with its `::before` and `::after`.
            InputType::Checkbox | InputType::Radio => if t.style(id).appearance_none { return None } else { Rep::Check },
            InputType::Range => Rep::Range,
            _ => Rep::Field,
        },
        _ => return None,
    })
}

fn blank(node: Id) -> Bx {
    Bx {
        node, anon: false, live: true, centre: false, shrink: false, what: What::Block, parent: 0, kids: vec![], out: 0, cb: 0, after: 0, clamp: None,
        style: taffy::Style::default(), cache: Default::default(), x: 0.0, y: 0.0, w: 0.0, h: 0.0,
        border: Sides::all(0.0), padding: Sides::all(0.0), margin: Sides::all(0.0), base: (None, None), ifc: None, mark: false,
    }
}

/// A style shared by tests.
#[cfg(test)]
pub(crate) fn rc(c: Computed) -> Rc<Computed> { Rc::new(c) }
#[cfg(not(test))]
type _Unused = Rc<Computed>;
