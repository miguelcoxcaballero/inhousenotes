//! The node tree: the seam between N1 (which owns and mutates it) and N2 (layout, text, SVG, paint: reads it).
//!
//! # What N2 reads
//! * `tree.boxes(id)` — the children that generate boxes in order: `::before`, the DOM children, `::after`.
//!   (`display: contents` and `none` are left to layout; `top_layer` elements are still children of their parent.)
//! * `tree.style(id)` — the *current* computed style: transitions and animations are already applied.
//! * `tree[id].kind` — [`Kind::Element`] (tag, attributes, form state, intrinsic size), [`Kind::Text`] or
//!   [`Kind::Pseudo`]; a pseudo element's text is `style.content`.
//! * `tree[id].scroll` — the scroll offset. N1 owns it and clamps it with the extents of [`Geom`].
//! * `tree.top_layer` — modal dialogs, bottom to top; each paints after everything else, its `::backdrop` first.
//! * `tree.images` — `request(url)` gives the image id used in the render stream (N1 emits `IMAGE_REQ`/`IMAGE_FREE`),
//!   `size(id)` its natural size once loaded.
//!
//! # Dirty flags
//! Every change marks the node with [`dirty`] bits and queues its id once in `tree.dirty`. `Layout::update` takes the
//! queue with `take_dirty()` and gets `(id, bits)` pairs; freed ids are in `take_removed()` (an id is recycled only
//! after that call). A node that is only transformed or faded gets `PROPS` and must not cause layout or a new list.
//!
//! # What N2 provides (`layout::Layout`)
//! ```ignore
//! impl Layout {
//!     pub fn new(fonts: Fonts) -> Layout;
//!     pub fn update(&mut self, tree: &mut Tree, vp: &Viewport);           // style is clean; lays out what is dirty
//!     pub fn geom(&self, id: Id) -> Option<&Geom>;                        // None: no box (display none, detached)
//!     pub fn tracks(&self, id: Id) -> Option<(Vec<f32>, Vec<f32>)>;       // used grid columns, rows (px)
//!     pub fn caret(&mut self, tree: &Tree, id: Id, x: f32, y: f32) -> usize; // byte index nearest to a point (border box)
//!     pub fn paint(&mut self, tree: &mut Tree, vp: &Viewport, out: &mut Vec<u8>); // render records of §2 that changed
//! }
//! ```
//! `cqi` units: when a `container-type` box changes width, N1 restyles its subtree and calls `update` again.
//! Hit testing, client rects and scrolling are N1's (`hit.rs`), on top of `geom` and [`crate::matrix`].
use crate::computed::{Computed, Sides};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Index of a node in the arena; [`Id::NONE`] is "no node".
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub struct Id(pub u32);
impl Id {
    pub const NONE: Id = Id(0);
    pub const DOCUMENT: Id = Id(1);
    pub const HTML: Id = Id(2);
    pub const BODY: Id = Id(3);
    pub fn some(self) -> bool { self.0 != 0 }
    pub fn is_none(self) -> bool { self.0 == 0 }
}

/// An interned name (tag, attribute, class, element id): comparisons are integer comparisons.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct Atom(pub u32);
#[derive(Default)]
struct Names { map: crate::hash::Map<&'static str, u32>, list: Vec<&'static str> }
thread_local!(static NAMES: RefCell<Names> = RefCell::default());
impl Atom {
    /// Interned for the life of the process: names of the markup, the stylesheets and `ihn-app` are a small fixed set.
    pub fn new(s: &str) -> Atom {
        NAMES.with_borrow_mut(|n| {
            if let Some(&i) = n.map.get(s) { return Atom(i) }
            let s: &'static str = Box::leak(s.into());
            let i = n.list.len() as u32;
            n.list.push(s);
            n.map.insert(s, i);
            Atom(i)
        })
    }
    /// The atom of `s` if anything interned it.
    pub fn find(s: &str) -> Option<Atom> { NAMES.with_borrow(|n| n.map.get(s).map(|&i| Atom(i))) }
    pub fn as_str(self) -> &'static str { NAMES.with_borrow(|n| n.list[self.0 as usize]) }
}
impl PartialEq<&str> for Atom { fn eq(&self, o: &&str) -> bool { self.as_str() == *o } }

/// CSS px.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Viewport { pub w: f32, pub h: f32, pub dpr: f32, /** top, right, bottom, left */ pub safe: [f32; 4] }
impl Default for Viewport { fn default() -> Viewport { Viewport { w: 0.0, h: 0.0, dpr: 1.0, safe: [0.0; 4] } } }
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Media { pub dark: bool, pub reduced_motion: bool, pub hover: bool, pub fine_pointer: bool }

/// What changed on a node since the last `Layout::update` / `paint`.
pub mod dirty {
    /// A property or text that takes part in layout.
    pub const LAYOUT: u8 = 1;
    /// Children or pseudo elements were added, removed or reordered.
    pub const CHILDREN: u8 = 2;
    /// The node's own display list (colours, background, value of a field, image loaded, …).
    pub const PAINT: u8 = 4;
    /// Only `transform`, `opacity`, `filter`, `backdrop-filter` or a sticky/top-layer offset.
    pub const PROPS: u8 = 8;
    pub const SCROLL: u8 = 16;
    /// Paint order: `z-index`, `position`, isolation, `overflow`, top layer.
    pub const STACK: u8 = 32;
    /// Inherited text paint (colour): text children must be re-recorded.
    pub const TEXT_PAINT: u8 = 64;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Pseudo { Before, After, Backdrop, Placeholder }

pub enum Kind {
    Document,
    Element(Box<Element>),
    Text(Rc<str>),
    Pseudo(Pseudo),
}

/// `<input type>` as far as behaviour and rendering differ.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputType { Text, Email, Search, Password, Number, Checkbox, Radio, Range, File, Hidden, Button }

/// State of `<input>`, `<textarea>` and `<select>`.
#[derive(Clone, Debug)]
pub struct Form {
    pub ty: InputType,
    /// The current value (for `<select>` the chosen option's value).
    pub value: String,
    /// The value was changed by script or the user, so the `value` attribute no longer sets it.
    pub dirty_value: bool,
    pub checked: bool,
    pub dirty_checked: bool,
    /// Index among the options (`-1`: none).
    pub selected: i32,
    /// Selection in UTF-8 bytes.
    pub sel: (usize, usize),
    /// The value when focus arrived: `change` fires on blur when it differs.
    pub at_focus: String,
    /// Edited by the user since then.
    pub edited: bool,
}

pub struct Element {
    pub tag: Atom,
    pub svg: bool,
    pub id: Option<Atom>,
    pub classes: Vec<Atom>,
    pub attrs: Vec<(Atom, Rc<str>)>,
    pub form: Option<Box<Form>>,
    /// `<img>`: id in [`Tree::images`] (0 = no source).
    pub image: u32,
    /// `<canvas>`: `width` and `height` attributes.
    pub canvas: (u32, u32),
    /// Shown with `showModal()` / `show()`.
    pub open_modal: bool,
    /// The inline style, in declaration order.
    pub(crate) inline: Vec<crate::css::sheet::Decl>,
    pub before: Id,
    pub after: Id,
    pub backdrop: Id,
    pub placeholder: Id,
}
impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        let a = Atom::find(name)?;
        self.attrs.iter().find(|x| x.0 == a).map(|x| &*x.1)
    }
    pub fn attr_atom(&self, a: Atom) -> Option<&str> { self.attrs.iter().find(|x| x.0 == a).map(|x| &*x.1) }
    pub fn has_class(&self, c: Atom) -> bool { self.classes.contains(&c) }
}

pub struct Node {
    pub parent: Id,
    pub first: Id,
    pub last: Id,
    pub prev: Id,
    pub next: Id,
    pub kind: Kind,
    /// Current style, animations applied. Text nodes share their parent's.
    pub style: Rc<Computed>,
    pub scroll: (f32, f32),
    pub dirty: u8,
    /// In the document (reachable from [`Id::DOCUMENT`]).
    pub connected: bool,
    pub live: bool,
    /// Interaction states (`css::selector::state`): hover, active, focus.
    pub state: u8,
    /// Pending style work (`style::need`).
    pub(crate) restyle: u8,
}
impl Node {
    pub fn element(&self) -> Option<&Element> { if let Kind::Element(e) = &self.kind { Some(e) } else { None } }
    pub fn text(&self) -> Option<&Rc<str>> { if let Kind::Text(t) = &self.kind { Some(t) } else { None } }
}

/// Box geometry of one node, in CSS px, unrounded.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Geom {
    /// The box whose coordinate space `x`, `y` use: the parent box, or the containing block of an absolutely or fixed
    /// positioned box. [`Id::NONE`]: the viewport.
    pub container: Id,
    /// Border-box origin from the container's border-box origin, before the container's scroll offset (subtracted by
    /// the reader) and before any transform.
    pub x: f32,
    pub y: f32,
    /// Border-box size (an inline box: the union of its fragments).
    pub w: f32,
    pub h: f32,
    pub border: Sides<f32>,
    pub padding: Sides<f32>,
    /// `scrollWidth` / `scrollHeight`: extent of the scrollable overflow, at least the padding box.
    pub scroll_w: f32,
    pub scroll_h: f32,
}
impl Default for Geom {
    fn default() -> Geom {
        Geom { container: Id::NONE, x: 0.0, y: 0.0, w: 0.0, h: 0.0, border: Sides::all(0.0), padding: Sides::all(0.0), scroll_w: 0.0, scroll_h: 0.0 }
    }
}

/// `naturalWidth` and `naturalHeight` of an SVG that needs no platform: 300 px wide when only its proportions are given.
fn natural(url: &str) -> Option<(u32, u32)> {
    if !url.contains("svg") { return None }
    // The opening tag says it; the rest is read when it is drawn.
    let s = crate::svg::source(url)?;
    let s = &s[s.find("<svg")?..];
    let d = crate::svg::Doc::parse(&format!("{}/>", s[..s.find('>')?].trim_end_matches('/')))?;
    let (w, h) = if d.sized() || d.size.0 <= 0.0 { d.size } else { (300.0, 300.0 * d.size.1 / d.size.0) };
    Some((w.round() as u32, h.round() as u32))
}
/// Image sources by id.
#[derive(Default)]
pub struct Images {
    by_url: HashMap<Rc<str>, u32>,
    list: HashMap<u32, Image>,
    next: u32,
    /// Ids whose `IMAGE_REQ` has not been written yet.
    pub(crate) pending: Vec<u32>,
}
pub struct Image { pub url: Rc<str>, pub size: Option<(u32, u32)>, pub failed: bool, /** An SVG that `svg.rs` draws: the platform never hears of it. */ pub own: bool }
impl Images {
    /// The id of `url`, requested from the platform on first use. SVG that this crate draws is there at once.
    pub fn request(&mut self, url: &str) -> u32 {
        if let Some(&id) = self.by_url.get(url) { return id }
        self.next += 1;
        let (id, url): (u32, Rc<str>) = (self.next, url.into());
        self.by_url.insert(url.clone(), id);
        let size = natural(&url);
        if size.is_none() { self.pending.push(id) }
        self.list.insert(id, Image { url, size, failed: false, own: size.is_some() });
        id
    }
    /// Asks once more for an image that failed.
    pub(crate) fn retry(&mut self, id: u32) {
        if let Some(i) = self.list.get_mut(&id).filter(|i| i.failed) { i.failed = false; if !self.pending.contains(&id) { self.pending.push(id) } }
    }
    pub fn get(&self, id: u32) -> Option<&Image> { self.list.get(&id) }
    pub fn find(&self, url: &str) -> Option<u32> { self.by_url.get(url).copied() }
    /// Natural size in px once loaded.
    pub fn size(&self, id: u32) -> Option<(u32, u32)> { self.list.get(&id)?.size }
    pub(crate) fn get_mut(&mut self, id: u32) -> Option<&mut Image> { self.list.get_mut(&id) }
    pub(crate) fn len(&self) -> usize { self.list.len() }
    /// Drops every image `used` does not contain; returns the ids the platform was asked for.
    pub(crate) fn sweep(&mut self, used: &std::collections::HashSet<u32>) -> Vec<u32> {
        let gone: Vec<u32> = self.list.keys().copied().filter(|id| !used.contains(id)).collect();
        let mut out = vec![];
        for id in gone {
            let Some(i) = self.list.remove(&id) else { continue };
            self.by_url.remove(&i.url);
            if i.own { continue }
            if let Some(p) = self.pending.iter().position(|x| *x == id) { self.pending.remove(p); } else { out.push(id) }
        }
        out.sort_unstable();
        out
    }
}

pub struct Tree {
    pub(crate) nodes: Vec<Node>,
    free: Vec<Id>,
    removed: Vec<Id>,
    queue: Vec<Id>,
    /// Modal dialogs, bottom to top.
    pub top_layer: Vec<Id>,
    pub images: Images,
    /// The focused element ([`Id::NONE`]: the body).
    pub focus: Id,
}

impl std::ops::Index<Id> for Tree { type Output = Node; fn index(&self, i: Id) -> &Node { &self.nodes[i.0 as usize] } }
impl std::ops::IndexMut<Id> for Tree { fn index_mut(&mut self, i: Id) -> &mut Node { &mut self.nodes[i.0 as usize] } }

impl Default for Tree { fn default() -> Tree { Tree::new() } }
impl Tree {
    pub fn new() -> Tree {
        let mut t = Tree { nodes: vec![], free: vec![], removed: vec![], queue: vec![], top_layer: vec![], images: Images::default(), focus: Id::NONE };
        t.nodes.push(blank(Kind::Document));
        let doc = t.alloc(Kind::Document);
        debug_assert_eq!(doc, Id::DOCUMENT);
        t[doc].connected = true;
        t
    }
    pub(crate) fn alloc(&mut self, kind: Kind) -> Id {
        match self.free.pop() {
            Some(id) => { self[id] = blank(kind); id }
            None => { self.nodes.push(blank(kind)); Id(self.nodes.len() as u32 - 1) }
        }
    }
    /// Frees one node (already unlinked); its id is recycled after `take_removed`.
    pub(crate) fn release(&mut self, id: Id) {
        if self[id].live {
            self[id] = blank(Kind::Document);
            self[id].live = false;
            self.removed.push(id);
        }
    }
    pub fn len(&self) -> usize { self.nodes.len() }
    pub fn is_empty(&self) -> bool { false }
    pub fn style(&self, id: Id) -> &Computed { &self[id].style }
    pub fn element(&self, id: Id) -> Option<&Element> { self[id].element() }
    pub(crate) fn element_mut(&mut self, id: Id) -> Option<&mut Element> {
        if let Kind::Element(e) = &mut self[id].kind { Some(e) } else { None }
    }
    pub fn tag(&self, id: Id) -> &'static str { self.element(id).map_or("", |e| e.tag.as_str()) }
    pub fn attr(&self, id: Id, name: &str) -> Option<&str> { self.element(id)?.attr(name) }
    /// DOM children: elements and text, in order.
    pub fn children(&self, id: Id) -> Children<'_> { Children { tree: self, at: self[id].first, after: Id::NONE } }
    /// Children that generate boxes: `::before`, DOM children, `::after`.
    pub fn boxes(&self, id: Id) -> Children<'_> {
        let (before, after) = self.element(id).map_or((Id::NONE, Id::NONE), |e| (e.before, e.after));
        if before.some() { return Children { tree: self, at: before, after } }
        let first = self[id].first;
        if first.some() { Children { tree: self, at: first, after } } else { Children { tree: self, at: after, after: Id::NONE } }
    }
    pub fn ancestors(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        std::iter::successors(Some(self[id].parent), |p| Some(self[*p].parent)).take_while(|p| p.some())
    }
    /// `a.contains(b)`.
    pub fn contains(&self, a: Id, b: Id) -> bool { a == b || self.ancestors(b).any(|p| p == a) }
    pub fn text_content(&self, id: Id) -> String {
        fn add(t: &Tree, id: Id, out: &mut String) {
            if let Kind::Text(s) = &t[id].kind { out.push_str(s) }
            for c in t.children(id) { add(t, c, out) }
        }
        let mut s = String::new();
        add(self, id, &mut s);
        s
    }
    /// What a text field, `<textarea>` or `<select>` shows: the text and whether it is the placeholder (drawn with
    /// the style of `element.placeholder`).
    pub fn control_text(&self, id: Id) -> (String, bool) {
        let Some(e) = self.element(id) else { return Default::default() };
        let Some(f) = &e.form else { return Default::default() };
        if e.tag == "select" {
            return (self.options(id).get(f.selected.max(0) as usize).map(|o| self.label(*o)).unwrap_or_default(), false);
        }
        if f.value.is_empty() { (e.attr("placeholder").unwrap_or("").to_string(), true) }
        else if f.ty == InputType::Password { ("\u{2022}".repeat(f.value.chars().count()), false) }
        else { (f.value.clone(), false) }
    }
    /// The `<option>`s of a `<select>`.
    pub fn options(&self, id: Id) -> Vec<Id> {
        let mut v = vec![];
        for c in self.children(id) {
            match self.tag(c) { "option" => v.push(c), "optgroup" => v.extend(self.children(c).filter(|o| self.tag(*o) == "option")), _ => {} }
        }
        v
    }
    /// An option's text, white space collapsed.
    pub fn label(&self, option: Id) -> String { self.text_content(option).split_ascii_whitespace().collect::<Vec<_>>().join(" ") }

    pub fn mark(&mut self, id: Id, bits: u8) {
        let n = &mut self[id];
        if !n.live { return }
        let queued = n.dirty != 0;
        n.dirty |= bits;
        if !queued && bits != 0 { self.queue.push(id) }
    }
    /// The changed nodes with their bits; clears them. `Layout::update` calls this once.
    pub fn take_dirty(&mut self) -> Vec<(Id, u8)> {
        let q = std::mem::take(&mut self.queue);
        q.into_iter().filter_map(|id| { let b = std::mem::take(&mut self[id].dirty); (b != 0 && self[id].live).then_some((id, b)) }).collect()
    }
    pub fn has_dirty(&self) -> bool { !self.queue.is_empty() || !self.removed.is_empty() }
    /// Ids freed since the last call; they may be reused from now on.
    pub fn take_removed(&mut self) -> Vec<Id> {
        self.free.extend_from_slice(&self.removed);
        std::mem::take(&mut self.removed)
    }
}

fn blank(kind: Kind) -> Node {
    thread_local!(static STYLE: Rc<Computed> = Rc::new(Computed::default()));
    Node {
        parent: Id::NONE, first: Id::NONE, last: Id::NONE, prev: Id::NONE, next: Id::NONE, kind,
        style: STYLE.with(Rc::clone), scroll: (0.0, 0.0), dirty: 0, connected: false, live: true, state: 0, restyle: 0,
    }
}

#[derive(Clone)]
pub struct Children<'a> { tree: &'a Tree, at: Id, after: Id }
impl Iterator for Children<'_> {
    type Item = Id;
    fn next(&mut self) -> Option<Id> {
        let id = self.at;
        if id.is_none() { return None }
        let n = &self.tree[id];
        self.at = match n.kind {
            // `::before` continues with the first child of its element.
            Kind::Pseudo(Pseudo::Before) => self.tree[n.parent].first,
            Kind::Pseudo(_) => return Some(id).inspect(|_| self.at = Id::NONE),
            _ => n.next,
        };
        if self.at.is_none() { self.at = std::mem::take(&mut self.after) }
        Some(id)
    }
}
