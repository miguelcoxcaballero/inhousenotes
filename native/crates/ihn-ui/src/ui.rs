//! [`Ui`]: the browser of the native app. It applies DOM ops, answers measurements, turns input into events and
//! writes the render stream (docs/native/CONTRACTS.md §1).
//!
//! # For the engine (N4)
//! * After applying ops outside a `Ui` dispatch (timers, IO, frame callbacks) call [`Ui::pump`]; events those ops
//!   fired are delivered then.
//! * One display frame is `ui.frame(sink, t)`, then the app's own frame callback (if requested) with its ops and
//!   `ui.pump`, then `ui.settle(sink)` (layout and `ResizeObserver`s), then `ui.paint(out)`.
//! * Schedule a frame while [`Ui::wants_frame`] is true; otherwise only at [`Ui::next_deadline`].
//! * [`Ui::take_requests`] holds what only the platform can do (file picker, native select menu, links).
use crate::anim::{AnimId, EventKind, Timing};
use crate::computed::{Computed, Family};
use crate::css::props::{Direction, Fill};
use crate::css::sheet::{Diagnostic, Query};
use crate::css::token::tokenize;
use crate::css::value::{Cur, Easing, Env};
use crate::dom::{Doc, Mutation, Obj, PropValue};
use crate::event::{Call, Event, Listeners, POINTER};
use crate::hit::{self, Space};
use crate::input::Input;
use crate::json::Json;
use crate::layout::Layout;
use crate::render::{self, op};
use crate::scroll::Motion;
use crate::text::Fonts;
use crate::tree::{dirty, Atom, Id, InputType, Tree};
pub use crate::tree::{Media, Viewport};
use ihn_app::abi::{dom_op, ety, observe, Node, LONG_STYLE, SAME_LONG_STYLE};
use ihn_app::host::{Ask, Metric, Rect};
use std::cell::RefCell;
use std::collections::VecDeque;

/// Events for `ihn-app`, encoded as `ihn_event` payloads. Returns the `abi::ret` bits. The implementation runs the
/// app and applies its out-buffer to `ui` before it returns.
pub trait Sink { fn event(&mut self, ui: &mut Ui, kind: u32, payload: &[u8]) -> u32; }

/// What the platform has to do for the user.
#[derive(Clone, PartialEq, Debug)]
pub enum Request {
    /// A file input was activated: answer with [`Ui::files_chosen`] (or nothing when the user cancels).
    PickFiles { key: u32, accept: String, multiple: bool },
    /// A `<select>` was opened: show the options (label, disabled) at the rectangle and answer with [`Ui::select_option`].
    Select { key: u32, rect: [f64; 4], options: Vec<(String, bool)>, selected: i32 },
    OpenLink { href: String, target: String, download: Option<String> },
    /// The user copied text of an element.
    Haptic(u8),
}

pub(crate) struct Observer { pub id: u32, pub h: u32, what: u8, filter: Vec<Atom>, nodes: Vec<Id>, sizes: crate::hash::Map<Id, (f32, f32)> }
impl Observer {
    pub fn wants(&self, t: &Tree, r: &(Id, Mutation)) -> bool {
        let kind = match &r.1 {
            Mutation::Attr(a) => self.what & observe::ATTRIBUTES != 0 && (self.filter.is_empty() || self.filter.contains(a)),
            Mutation::Children => self.what & observe::CHILD_LIST != 0, Mutation::Text => self.what & observe::CHARACTER_DATA != 0,
        };
        kind && self.nodes.iter().any(|n| *n == r.0 || (self.what & observe::SUBTREE != 0 && t[r.0].live && t.contains(*n, r.0)))
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Stats { /** Events sent to the app. */ pub events: u32, /** Layout updates that did something. */ pub layouts: u32, pub paints: u32 }

#[derive(Clone, PartialEq)]
struct Edit { key: u32, rect: [f64; 4], value: String, sel: (usize, usize), placeholder: String, font: (Family, u16, bool, f32, f32), color: u32, kind: u8, align: u8 }

pub struct Ui {
    pub doc: Doc,
    pub(crate) layout: Layout,
    pub(crate) vp: Viewport,
    pub(crate) media: Media,
    /// Time of the last frame or input, ms.
    pub(crate) now: f64,
    pub(crate) listeners: Listeners,
    pub(crate) queue: VecDeque<Call>,
    pub(crate) running: bool,
    /// The drawing listener that took the last raw update: `(handle, pointer, result)`.
    pub(crate) raw: (u32, i32, u32),
    pub(crate) scratch: RefCell<Vec<u8>>,
    pub(crate) observers: Vec<Observer>,
    pub(crate) input: Input,
    /// Boxes that moved since their last `scroll` event.
    pub(crate) scrolled: Vec<Id>,
    /// Running scroll animations and flings.
    pub(crate) motions: crate::hash::Map<Id, Motion>,
    /// Boxes with a scroll offset: clamped after a layout.
    pub(crate) offsets: crate::hash::Set<Id>,
    pub(crate) requests: Vec<Request>,
    long_style: String,
    edit: Option<Edit>,
    cursor: u8,
    pub(crate) cursor_dirty: bool,
    pub stats: Stats,
    /// Collects every event that fires, also without listeners (tests).
    pub trace: Option<Vec<Event>>,
}

struct Reader<'a> { b: &'a [u8], i: usize }
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] { let e = (self.i + n).min(self.b.len()); let s = &self.b[self.i.min(e)..e]; self.i += n; s }
    fn u8(&mut self) -> u8 { self.take(1).first().copied().unwrap_or(0) }
    fn u32(&mut self) -> u32 { self.take(4).try_into().map_or(0, u32::from_le_bytes) }
    fn f64(&mut self) -> f64 { self.take(8).try_into().map_or(0.0, f64::from_le_bytes) }
    fn bytes(&mut self) -> &'a [u8] { let n = self.u32() as usize; self.take(n) }
    fn str(&mut self) -> &'a str { std::str::from_utf8(self.bytes()).unwrap_or("") }
    fn opt(&mut self) -> Option<&'a str> { let n = self.u32(); if n == u32::MAX { None } else { Some(std::str::from_utf8(self.take(n as usize)).unwrap_or("")) } }
}

impl Ui {
    /// `html`: the page; `css`: its linked stylesheets in document order (`<style>` elements keep their place among them).
    pub fn new(html: &str, css: &[&str], fonts: Fonts, vp: Viewport, media: Media) -> Ui {
        let mut links = css.iter().copied();
        let mut sheets: Vec<&str> = crate::html::sheets(html).into_iter().filter_map(|s| s.or_else(|| links.next())).collect();
        sheets.extend(links);
        let mut doc = Doc::new(&sheets, vp, media);
        doc.load(html);
        Ui {
            doc, layout: Layout::new(fonts), vp, media, now: 0.0, listeners: Listeners::default(), queue: VecDeque::new(), running: false, raw: (0, 0, 0), scratch: RefCell::default(), observers: vec![], input: Input::default(),
            scrolled: vec![], motions: Default::default(), offsets: Default::default(), requests: vec![], long_style: String::new(), edit: None, cursor: 0, cursor_dirty: false, stats: Stats::default(), trace: None,
        }
    }
    /// Everything of the markup, the stylesheets and the ops that is not (or on purpose not) supported.
    pub fn diagnostics(&self) -> Vec<Diagnostic> { self.doc.style.diagnostics().iter().chain(&self.doc.problems).cloned().collect() }
    pub fn take_requests(&mut self) -> Vec<Request> { std::mem::take(&mut self.requests) }
    pub fn viewport(&self) -> Viewport { self.vp }
    /// The key a canvas handle has in the render stream (`CANVAS`, `BIND`); 0: no such element.
    pub fn canvas_key(&self, n: Node) -> u32 { crate::paint::canvas_key(&self.doc.tree, self.doc.node(n.0)) }

    // --- ops --------------------------------------------------------------------------------------------------------

    /// One DOM-family record of the out-buffer. Ops on a missing node do nothing.
    pub fn apply(&mut self, op: u8, payload: &[u8]) {
        let mut r = Reader { b: payload, i: 0 };
        let h = r.u32();
        let node = self.doc.node(h);
        match op {
            dom_op::BIND => { let id = self.doc.by_id(r.str()); self.doc.set(h, some(id)) }
            dom_op::QUERY => { let root = r.u32(); let root = self.doc.node(root); let id = self.doc.query(root, r.str()); self.doc.set(h, some(id)) }
            dom_op::CREATE => { let id = self.doc.new_element(&r.str().to_ascii_lowercase(), false); self.doc.set(h, some(id)) }
            dom_op::INSERT_HTML => { let (p, b) = (r.u32(), r.u32()); let (p, b) = (self.doc.node(p), self.doc.node(b)); let id = self.doc.insert_html(p, b, r.str()); self.doc.set(h, some(id)) }
            dom_op::CHILD => {
                let root = r.u32();
                let mut n = self.doc.node(root);
                for i in r.bytes() { n = if n.some() { self.doc.tree.children(n).filter(|c| self.doc.tree[*c].element().is_some()).nth(*i as usize).unwrap_or(Id::NONE) } else { Id::NONE } }
                self.doc.set(h, some(n))
            }
            dom_op::INSERT => { let (b, n) = (r.u32(), r.u32()); let (b, n) = (self.doc.node(b), self.doc.node(n)); self.doc.insert(node, b, n) }
            dom_op::REMOVE => self.doc.remove(node),
            dom_op::RELEASE => self.doc.forget(h),
            dom_op::ATTR => { let name = r.str(); self.doc.attr(node, name, r.opt()) }
            dom_op::PROP => {
                let name = r.str();
                let v = match r.u8() { 0 => PropValue::Str(r.str()), 1 => PropValue::Num(r.f64()), _ => PropValue::Bool(r.u8() != 0) };
                match (name, &v) {
                    ("scrollTop", PropValue::Num(y)) => self.scroll_to(node, None, Some(*y), false),
                    ("scrollLeft", PropValue::Num(x)) => self.scroll_to(node, Some(*x), None, false),
                    _ => self.doc.prop(node, name, &v),
                }
            }
            dom_op::TEXT => self.doc.set_text(node, r.str()),
            dom_op::CLASS => { let name = r.str(); self.doc.class(node, name, r.u8() != 0) }
            dom_op::CLASS_SET => { let v = r.str(); if self.doc.tree.attr(node.some_or(Id::DOCUMENT), "class") != Some(v) { self.doc.attr(node, "class", Some(v)) } }
            dom_op::STYLE => {
                let name = r.str();
                if payload.get(r.i..r.i + 4) == Some(&SAME_LONG_STYLE.to_le_bytes()) { let v = std::mem::take(&mut self.long_style); self.doc.inline(node, name, Some(&v)); self.long_style = v }
                else { let v = r.opt(); if let Some(v) = v.filter(|v| v.len() >= LONG_STYLE) { self.long_style = v.into() } self.doc.inline(node, name, v) }
            }
            dom_op::LISTEN => { let ty = r.str(); let (id, bits, code) = (r.u32(), r.u8(), r.u8()); self.listen(h, ty, id, bits, code) }
            dom_op::UNLISTEN => self.listeners.unlisten(h),
            dom_op::FOCUS => { let quiet = r.u8() != 0; self.focus_node(None, node, crate::input::By::Script, quiet) }
            dom_op::BLUR => if node.some() && self.doc.tree.focus == node { self.move_focus(None, Id::NONE, false) },
            dom_op::SCROLL_TO => {
                let (x, y, b) = (r.f64(), r.f64(), r.u8());
                let v = |v: f64| (!v.is_nan()).then_some(v);
                self.scroll_to(node, v(x), v(y), b == 1)
            }
            dom_op::ANIMATE => { let n = r.u32(); let n = self.doc.node(n); let (k, o) = (r.str(), r.str()); let a = self.animate(n, k, o); self.doc.set(h, a.map_or(Obj::None, Obj::Anim)) }
            dom_op::ANIM_CANCEL => if let Obj::Anim(a) = self.doc.obj(h) { self.doc.anims.cancel(a); self.repaint(a) },
            dom_op::ANIM_FINISH => if let Obj::Anim(a) = self.doc.obj(h) { self.doc.anims.finish(a); self.repaint(a) },
            dom_op::ANIM_SET => {
                let (play, frames, with) = (r.u8(), r.opt(), r.u32());
                if let Obj::Anim(a) = self.doc.obj(h) {
                    if let Some(f) = frames { self.key_frames(a, f) }
                    match play { 1 => self.doc.anims.play(a), 2 => self.doc.anims.pause(a), 3 => self.doc.anims.reverse(a), _ => {} }
                    if let Obj::Anim(w) = self.doc.obj(with) { self.doc.anims.join(a, w) }
                    self.repaint(a)
                }
            }
            dom_op::POINTER_CAPTURE => { let id = r.u32() as i32; self.capture(node, id, r.u8() != 0) }
            dom_op::DIALOG => match r.u8() { 0 => self.show_dialog(None, node, false), 1 => self.show_dialog(None, node, true), _ => self.close_dialog(None, node) },
            dom_op::CLICK => self.click_node(None, node, false, 0),
            dom_op::HTML => self.doc.set_html(node, r.str()),
            dom_op::SELECT => self.select_all(node),
            dom_op::OBSERVE => { let (id, what) = (r.u32(), r.u8()); let filter = r.str(); self.observe(node, h, id, what, filter) }
            dom_op::UNOBSERVE => { self.observers.retain(|o| o.id != h); self.doc.watching = self.observers.iter().any(|o| o.what != observe::RESIZE) }
            _ => self.doc.style.report(Diagnostic { reason: None, text: format!("DOM op {op}") }),
        }
        if self.doc.unfocused.some() { self.blurred_by_removal() }
        self.after_apply();
    }
    fn listen(&mut self, h: u32, ty: &str, id: u32, bits: u8, code: u8) {
        let o = self.doc.obj(h);
        if o == Obj::None { return }
        if code == ety::OTHER { self.doc.style.report(Diagnostic { reason: None, text: format!("listener for {ty}") }) }
        self.listeners.listen(o, h, id, code, if code == ety::READY { bits | ihn_app::abi::listen::ONCE } else { bits })
    }
    fn observe(&mut self, n: Id, h: u32, id: u32, what: u8, filter: &str) {
        if n.is_none() { return }
        let i = self.observers.iter().position(|o| o.id == id).unwrap_or_else(|| {
            self.observers.push(Observer { id, h, what, filter: filter.split(',').filter(|f| !f.is_empty()).map(Atom::new).collect(), nodes: vec![], sizes: Default::default() });
            self.observers.len() - 1
        });
        let o = &mut self.observers[i];
        if !o.nodes.contains(&n) { o.nodes.push(n) }
        self.doc.watching |= what != observe::RESIZE;
    }
    /// Work that ops leave behind and that must not wait for a frame.
    pub(crate) fn after_apply(&mut self) {
        for id in std::mem::take(&mut self.doc.freed) {
            self.listeners.forget(Obj::Node(id));
            self.motions.remove(&id);
            self.offsets.remove(&id);
            self.scrolled.retain(|x| *x != id);
            self.observers.iter_mut().for_each(|o| { o.nodes.retain(|x| *x != id); o.sizes.remove(&id); });
            self.input_forget(id);
        }
    }
    fn blurred_by_removal(&mut self) {
        let id = self.doc.unfocused;
        self.fire(None, Event::quiet(ety::BLUR, Obj::Node(id), self.now));
        self.fire(None, Event::new(ety::FOCUSOUT, Obj::Node(id), self.now));
        // The queued calls name the node: it is freed once they are out.
        if self.queue.is_empty() { self.doc.settle_unfocused() } else { self.doc.unfocused = Id::NONE; self.input.departed.push(id) }
    }

    // --- Web Animations -----------------------------------------------------------------------------------------------

    fn animate(&mut self, n: Id, frames: &str, options: &str) -> Option<AnimId> {
        self.doc.tree.element(n)?;
        let o = Json::parse(options);
        let easing = |j: &Json| j.str().and_then(|s| { let env = Env::default(); Cur::new(&tokenize(s), &env).easing() }).unwrap_or(Easing::Linear);
        let t = if let Json::Num(d) = o { Timing { duration: d, ..Default::default() } } else {
            Timing {
                duration: o.get("duration").num().unwrap_or(0.0), delay: o.get("delay").num().unwrap_or(0.0), end_delay: o.get("endDelay").num().unwrap_or(0.0), easing: easing(o.get("easing")),
                count: match o.get("iterations") { Json::Num(n) => *n, Json::Str(_) | Json::Null if o.get("iterations") != &Json::Null => f64::INFINITY, _ => 1.0 },
                fill: match o.get("fill").str() { Some("forwards") => Fill::Forwards, Some("backwards") => Fill::Backwards, Some("both") => Fill::Both, _ => Fill::None },
                direction: match o.get("direction").str() { Some("reverse") => Direction::Reverse, Some("alternate") => Direction::Alternate, Some("alternate-reverse") => Direction::AlternateReverse, _ => Direction::Normal },
            }
        };
        let a = self.doc.anims.animate(n, t);
        self.key_frames(a, frames);
        self.repaint(a);
        Some(a)
    }
    fn key_frames(&mut self, a: AnimId, json: &str) {
        let n = self.doc.anims.node(a);
        if n.is_none() { return }
        self.restyle();
        let list = match Json::parse(json) {
            Json::List(l) => l,
            // `{opacity: [0, 1]}`: one frame per value.
            Json::Map(m) => {
                let n = m.iter().filter_map(|e| if let Json::List(l) = &e.1 { Some(l.len()) } else { None }).max().unwrap_or(1);
                (0..n).map(|i| Json::Map(m.iter().map(|(k, v)| (k.clone(), if let Json::List(l) = v { l.get(i).cloned().unwrap_or(Json::Null) } else { v.clone() })).collect())).collect()
            }
            _ => vec![],
        };
        let count = list.len();
        let mut at: Vec<Option<f64>> = list.iter().map(|f| f.get("offset").num()).collect();
        if count > 0 { if at[count - 1].is_none() { at[count - 1] = Some(1.0) } if at[0].is_none() { at[0] = Some(0.0) } }
        let mut i = 0;
        while i < count { if at[i].is_none() { let j = (i..count).find(|j| at[*j].is_some()).unwrap(); let (a, b) = (at[i - 1].unwrap(), at[j].unwrap()); at[i] = Some(a + (b - a) / (j - i + 1) as f64) } i += 1 }
        let mut out = vec![];
        for (f, at) in list.iter().zip(at) {
            let Json::Map(m) = f else { continue };
            let env = Env::default();
            let easing = f.get("easing").str().and_then(|s| Cur::new(&tokenize(s), &env).easing()).unwrap_or(Easing::Linear);
            let mut decls = vec![];
            for (k, v) in m {
                if matches!(k.as_str(), "offset" | "easing" | "composite") { continue }
                let text = match v { Json::Str(s) => s.clone(), Json::Num(n) => ihn_core::jsfmt::num(*n), _ => continue };
                let name = if k == "cssOffset" { "offset".into() } else { crate::dom::kebab(k) };
                match crate::css::sheet::decl(&name, &text).filter(|d| d.sub || crate::css::sheet::valid(d)) { Some(d) => decls.push(d), None => self.doc.problems.push(Diagnostic { reason: None, text: format!("keyframe {name}: {text}") }) }
            }
            let Some(style) = self.doc.style.keyframe(&self.doc.tree, n, &decls) else { continue };
            out.push((at.unwrap(), easing, style, decls));
        }
        self.doc.anims.set_web_keyframes(a, out)
    }
    /// Shows the current state of the animations of `a`'s node.
    fn repaint(&mut self, a: AnimId) { let n = self.doc.anims.node(a); if n.some() { self.doc.style.animate(&mut self.doc.tree, n, &self.doc.anims, false) } }

    // --- style and layout -----------------------------------------------------------------------------------------------

    pub(crate) fn restyle(&mut self) { let d = &mut self.doc; d.style.flush(&mut d.tree, &mut d.anims) }
    /// Brings styles and boxes up to date.
    pub fn layout_now(&mut self) {
        for _ in 0..4 {
            self.restyle();
            if !self.doc.tree.has_dirty() { return }
            self.layout.update(&mut self.doc.tree, &self.vp);
            self.stats.layouts += self.layout.stats.laid_out as u32;
            let boxes: Vec<Id> = self.doc.style.containers.keys().copied().collect();
            let mut again = false;
            for id in boxes { if let Some(w) = self.layout.content_width(id) { again |= self.doc.style.set_container(&mut self.doc.tree, id, w) } }
            if !again { break }
        }
        // Content may have become shorter than the scroll offset.
        if !self.offsets.is_empty() {
            for id in self.offsets.clone() {
                if !self.doc.tree[id].connected { self.offsets.remove(&id); continue }
                let (x, y) = self.doc.tree[id].scroll;
                if self.layout.geom(id).is_some() { self.set_scroll(id, x as f64, y as f64); }
                else if (x, y) != (0.0, 0.0) { self.doc.tree[id].scroll = (0.0, 0.0); self.offsets.remove(&id); }
            }
        }
    }
    /// See [`Layout::stale`].
    /// Boxes that a layout from nothing puts elsewhere than the one that followed every change: must be none (tests).
    #[doc(hidden)]
    pub fn misplaced(&mut self) -> Vec<(Id, crate::tree::Geom, crate::tree::Geom)> {
        if self.doc.tree.has_dirty() || self.stats.layouts == 0 { return vec![] }
        let mut fresh = Layout::new(std::mem::take(&mut self.layout.fonts));
        self.doc.tree.mark(Id::HTML, dirty::LAYOUT | dirty::CHILDREN);
        fresh.update(&mut self.doc.tree, &self.vp);
        self.layout.fonts = std::mem::take(&mut fresh.fonts);
        let n = |g: &crate::tree::Geom| [g.x, g.y, g.w, g.h];
        (1..self.doc.tree.len() as u32).map(Id).filter(|id| self.doc.tree[*id].live && self.doc.tree[*id].connected).filter_map(|id| {
            let (a, b) = (self.layout.geom(id).copied().unwrap_or_default(), fresh.geom(id).copied().unwrap_or_default());
            (a.container != b.container || n(&a).iter().zip(n(&b)).any(|(x, y)| (x - y).abs() > 0.05)).then_some((id, a, b))
        }).collect()
    }
    #[doc(hidden)]
    pub fn checked(&self) -> bool { self.layout.paint_stats().recorded > 0 }
    #[doc(hidden)]
    pub fn stale(&mut self) -> Vec<u8> { let vp = self.vp; self.layout.stale(&mut self.doc.tree, &vp) }
    pub fn space(&self) -> Space<'_> { Space::new(&self.doc.tree, &self.layout, self.vp) }

    /// `getBoundingClientRect()`.
    pub fn rect(&mut self, n: Node) -> Rect {
        let n = self.doc.node(n.0);
        if n.is_none() { Rect::default() } else { self.rect_of(n) }
    }
    /// `getBoundingClientRect` of a tree node.
    pub fn rect_of(&mut self, n: Id) -> Rect {
        self.layout_now();
        self.space().rect(n).map_or(Rect::default(), |r| Rect { x: r[0], y: r[1], w: r[2], h: r[3] })
    }
    pub fn metric(&mut self, n: Node, m: Metric) -> f64 {
        let o = self.doc.obj(n.0);
        let node = if let Obj::Node(n) = o { n } else { Id::NONE };
        let (w, vh) = (self.vp.w.round() as f64, self.vp.h.round() as f64);
        match m {
            Metric::InnerWidth | Metric::VisualWidth => return w, Metric::InnerHeight | Metric::VisualHeight => return vh,
            Metric::DevicePixelRatio => return self.vp.dpr as f64, Metric::VisualScale => return 1.0,
            Metric::VisualOffsetLeft | Metric::VisualOffsetTop | Metric::ScrollX | Metric::ScrollY => return 0.0,
            Metric::Connected => return (node.some() && self.doc.tree[node].connected) as u8 as f64,
            Metric::AnimCurrentTime => return if let Obj::Anim(a) = o { self.doc.anims.current_time(a) } else { 0.0 },
            Metric::NaturalWidth | Metric::NaturalHeight => {
                let s = self.doc.tree.element(node.some_or(Id::DOCUMENT)).and_then(|e| self.doc.tree.images.size(e.image)).unwrap_or((0, 0));
                return if m == Metric::NaturalWidth { s.0 } else { s.1 } as f64;
            }
            _ => {}
        }
        if self.doc.tree.element(node.some_or(Id::DOCUMENT)).is_none() { return 0.0 }
        self.layout_now();
        let Some(g) = self.layout.geom(node).copied() else { return 0.0 };
        let (cw, ch) = if node == Id::HTML { (self.vp.w, self.vp.h) } else { hit::client(&g) };
        let r = |v: f32| (v as f64 + 0.5).floor();
        match m {
            Metric::ScrollTop => self.doc.tree[node].scroll.1 as f64, Metric::ScrollLeft => self.doc.tree[node].scroll.0 as f64,
            Metric::ScrollHeight => r(g.scroll_h.max(ch)), Metric::ScrollWidth => r(g.scroll_w.max(cw)),
            Metric::ClientWidth => r(cw), Metric::ClientHeight => r(ch), Metric::OffsetWidth => r(g.w), Metric::OffsetHeight => r(g.h),
            Metric::OffsetTop | Metric::OffsetLeft => {
                let (mut x, mut y, mut p) = (g.x, g.y, g.container);
                let parent = self.offset_parent(node);
                while p.some() && p != parent { let Some(q) = self.layout.geom(p) else { break }; x += q.x; y += q.y; p = q.container }
                if let (true, Some(q)) = (parent.some() && p == parent && parent != Id::BODY, self.layout.geom(parent)) { x -= q.border.left; y -= q.border.top }
                r(if m == Metric::OffsetLeft { x } else { y })
            }
            _ => 0.0,
        }
    }
    fn offset_parent(&self, n: Id) -> Id {
        let t = &self.doc.tree;
        if t[n].style.position == crate::computed::Position::Fixed { return Id::NONE }
        t.ancestors(n).find(|p| *p == Id::BODY || { let c = &t[*p].style; c.position != crate::computed::Position::Static || !c.transform.is_empty() }).unwrap_or(Id::NONE)
    }
    pub fn ask(&mut self, q: Ask, input: &str) -> String {
        let mut f = input.split('\0');
        let a = f.next().unwrap_or("");
        let b = f.next().unwrap_or("");
        let list = |v: Vec<u32>| v.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        match q {
            Ask::Style => { let n = self.doc.node(a.parse().unwrap_or(0)); self.computed_style(n, b) }
            Ask::Media => match Query::parse(a) {
                Ok(q) => if q.matches(&self.vp, &self.media) { "1" } else { "0" }.into(),
                Err(e) => { self.doc.style.report(Diagnostic { reason: None, text: format!("matchMedia {e}") }); "0".into() }
            },
            Ask::Hit => { let n = self.hit(a.parse().unwrap_or(-1.0), b.parse().unwrap_or(-1.0)); list(self.path(some(n))) }
            Ask::Active => list(self.path(Obj::Node(self.doc.tree.focus.some_or(Id::BODY)))),
            Ask::Capture => { let n = self.doc.node(a.parse().unwrap_or(0)); if n.some() && self.captured(b.parse().unwrap_or(0)) == n { "1" } else { "0" }.into() }
        }
    }
    /// `getComputedStyle(n)[name]`.
    pub fn computed_style(&mut self, n: Id, name: &str) -> String {
        if self.doc.tree.element(n.some_or(Id::DOCUMENT)).is_none() || !self.doc.tree[n].connected { return String::new() }
        let name = if name.contains('-') { name.to_string() } else { crate::dom::kebab(name) };
        if name.starts_with("--") {
            self.restyle();
            let s = self.doc.style.on_demand(&self.doc.tree, n);
            return Atom::find(&name).and_then(|a| s.vars.get(a)).map_or(String::new(), |v| v.raw.trim().to_string());
        }
        self.layout_now();
        let s = self.doc.style.on_demand(&self.doc.tree, n);
        let g = self.layout.geom(n).copied();
        let tracks = if g.is_some() && name.starts_with("grid-template") { self.layout.tracks(n) } else { None };
        match crate::serialize::property(&s, &name, g.as_ref(), tracks.as_ref()) {
            Some(v) => v,
            None => { self.doc.style.report(Diagnostic { reason: None, text: format!("getComputedStyle {name}") }); String::new() }
        }
    }
    /// `elementFromPoint`.
    pub fn hit(&mut self, x: f64, y: f64) -> Id { self.layout_now(); self.space().hit(x as f32, y as f32) }

    // --- environment ---------------------------------------------------------------------------------------------------

    pub fn set_viewport(&mut self, vp: Viewport) {
        if vp == self.vp { return }
        let resized = (vp.w, vp.h) != (self.vp.w, self.vp.h);
        self.vp = vp;
        self.doc.style.set_media(&mut self.doc.tree, vp, self.media);
        self.doc.tree.mark(Id::HTML, dirty::LAYOUT);
        if resized { self.fire(None, Event::quiet(ety::RESIZE, Obj::Window, self.now)); }
    }
    pub fn set_media(&mut self, m: Media) { self.media = m; self.doc.style.set_media(&mut self.doc.tree, self.vp, m) }

    /// The answer to `IMAGE_REQ` (`None`: it could not be loaded).
    pub fn image_loaded(&mut self, id: u32, size: Option<(u32, u32)>) { for n in self.doc.image_loaded(id, size) { if !self.doc.loaded.contains(&n) { self.doc.loaded.push(n) } } }

    // --- frames ----------------------------------------------------------------------------------------------------------

    /// One display frame: scroll physics and events, animations and their events, image loads. `true`: call again.
    pub fn frame(&mut self, sink: &mut dyn Sink, now: f64) -> bool {
        self.now = self.now.max(now);
        self.pump(sink);
        self.timers(sink);
        for n in std::mem::take(&mut self.doc.loaded) {
            let Some(e) = self.doc.tree.element(n) else { continue };
            // Meanwhile it may have another source, which is still on its way.
            let Some(ok) = self.doc.tree.images.get(e.image).filter(|i| i.size.is_some() || i.failed).map(|i| i.size.is_some()) else { continue };
            self.fire(Some(sink), Event::quiet(if ok { ety::LOAD } else { ety::ERROR }, Obj::Node(n), self.now));
        }
        self.scroll_frame(sink);
        // Styles first: transitions started by the last ops begin at this frame.
        self.restyle();
        for (n, vars) in self.doc.anims.tick(now) { self.doc.style.animate(&mut self.doc.tree, n, &self.doc.anims, vars) }
        self.restyle();
        for e in self.doc.anims.take_events() {
            let (ty, target) = match e.kind {
                EventKind::TransitionEnd => (ety::TRANSITIONEND, self.host(e.node)), EventKind::AnimationEnd => (ety::ANIMATIONEND, self.host(e.node)),
                EventKind::Finish => (ety::FINISH, Obj::Anim(e.anim)), EventKind::Ready => (ety::READY, Obj::Anim(e.anim)),
            };
            if let Obj::Node(n) = target { if !self.doc.tree[n].connected { continue } }
            // A promise has no event: only the time is known.
            let ready = ty == ety::READY;
            let ev = Event { name: e.name, bubbles: !matches!(target, Obj::Anim(_)), trusted: !ready, ..Event::new(ty, target, self.now) };
            self.fire(Some(sink), ev);
        }
        self.focus_fixup(sink);
        self.wants_frame()
    }
    fn host(&self, n: Id) -> Obj { Obj::Node(if self.doc.tree[n].element().is_some() { n } else { self.doc.tree[n].parent }) }
    /// Layout and `ResizeObserver` callbacks: after the app's frame callback, right before [`Ui::paint`].
    pub fn settle(&mut self, sink: &mut dyn Sink) {
        self.pump(sink);
        for _ in 0..8 {
            self.layout_now();
            let mut hits = vec![];
            for o in self.observers.iter_mut().filter(|o| o.what == observe::RESIZE) {
                let mut first = Id::NONE;
                for n in &o.nodes {
                    let size = self.layout.geom(*n).map_or((0.0, 0.0), |g| { let (w, h) = hit::client(g); ((w - g.padding.left - g.padding.right).max(0.0), (h - g.padding.top - g.padding.bottom).max(0.0)) });
                    let old = o.sizes.insert(*n, size).unwrap_or((0.0, 0.0));
                    if old != size && first.is_none() { first = *n }
                }
                if first.some() { hits.push((o.id, o.h, first)) }
            }
            if hits.is_empty() { return }
            for (id, h, n) in hits { if self.observers.iter().any(|o| o.id == id) { self.observed(sink, id, h, ety::RESIZE_OBSERVED, n) } }
        }
    }
    /// Something changes at the next frame even without input.
    pub fn wants_frame(&self) -> bool {
        self.doc.anims.moving() || self.motions.values().any(|m| m.ms.is_finite()) || !self.scrolled.is_empty() || !self.doc.loaded.is_empty() || !self.queue.is_empty() || !self.doc.mutations.is_empty() || self.doc.style.pending(&self.doc.tree) || self.doc.tree.has_dirty()
            || !self.doc.tree.images.pending.is_empty() || self.doc.images_changed || self.cursor_dirty
    }
    /// The next time something happens by itself while no frame is wanted: a delayed animation, a long press.
    pub fn next_deadline(&self) -> Option<f64> { [self.doc.anims.deadline(), self.input_deadline()].into_iter().flatten().reduce(f64::min) }

    /// Appends the render records that changed.
    pub fn paint(&mut self, out: &mut Vec<u8>) {
        self.layout_now();
        self.stats.paints += 1;
        self.image_requests(out);
        self.layout.paint(&mut self.doc.tree, &self.vp, out);
        self.image_requests(out);
        for id in self.doc.sweep_images() { render::image_free(out, id) }
        self.edit_record(out);
        if std::mem::take(&mut self.cursor_dirty) {
            let c = self.input.hovered().map_or(0, |n| self.cursor_of(n));
            if c != self.cursor { self.cursor = c; render::record(out, op::CURSOR, &[c]) }
        }
    }
    /// The computed cursor; `auto` over text of a field is the text cursor.
    fn cursor_of(&self, n: Id) -> u8 {
        let c = self.doc.tree[n].style.cursor;
        let text = crate::css::props::CURSORS.iter().position(|c| *c == "text").unwrap() as u8;
        if c == 0 && (self.edit_kind(n).is_some() || (self.text_node(n))) { text } else { c }
    }
    fn image_requests(&mut self, out: &mut Vec<u8>) {
        for id in std::mem::take(&mut self.doc.tree.images.pending) { if let Some(i) = self.doc.tree.images.get(id) { render::image_req(out, id, &i.url) } }
    }
    /// 0 text, 1 email, 2 search, 3 password, 4 multiline.
    pub(crate) fn edit_kind(&self, n: Id) -> Option<u8> {
        let e = self.doc.tree.element(n)?;
        if let Some(f) = &e.form {
            if e.tag == "textarea" { return Some(4) }
            if e.tag != "input" { return None }
            return match f.ty { InputType::Text | InputType::Number => Some(0), InputType::Email => Some(1), InputType::Search => Some(2), InputType::Password => Some(3), _ => None };
        }
        e.attr("contenteditable").is_some_and(|v| v != "false").then_some(0)
    }
    fn edit_record(&mut self, out: &mut Vec<u8>) {
        let n = self.doc.tree.focus;
        let now = if n.is_none() { None } else { self.edit_kind(n).and_then(|kind| {
            let g = *self.layout.geom(n)?;
            let r = self.space().rect(n)?;
            // The content box, without transforms of its own size (fields are never scaled while edited).
            let (w, h) = hit::client(&g);
            let rect = [r[0] + (g.border.left + g.padding.left) as f64, r[1] + (g.border.top + g.padding.top) as f64, (w - g.padding.left - g.padding.right) as f64, (h - g.padding.top - g.padding.bottom) as f64];
            let e = self.doc.tree.element(n)?;
            let c: &Computed = &self.doc.tree[n].style;
            let (value, sel) = e.form.as_ref().map_or_else(|| { let t = self.doc.tree.text_content(n); let l = t.len(); (t, self.input.title_sel.filter(|s| s.1 <= l).unwrap_or((l, l))) }, |f| (f.value.clone(), f.sel));
            Some(Edit { key: n.0, rect, sel, placeholder: e.attr("placeholder").unwrap_or("").into(), font: (c.family, c.font_weight, c.italic, c.font_size, c.letter_spacing), color: c.color.0, kind, align: c.text_align as u8, value })
        }) };
        if now == self.edit { return }
        let mut b = render::List::default();
        // Hiding carries the same fields as showing: the reader has one layout.
        let hide = Edit { key: 0, rect: [0.0; 4], value: String::new(), sel: (0, 0), placeholder: String::new(), font: (Family::System, 400, false, 0.0, 0.0), color: 0, kind: 0, align: 0 };
        b.u8(match (&now, &self.edit) { (None, _) => 0, (Some(e), Some(o)) if o.key == e.key => 2, _ => 1 });
        let e = now.as_ref().unwrap_or(&hide);
        b.u32(e.key); b.u8(e.kind);
        for v in e.rect { b.f(v as f32) }
        b.u8(e.font.0 as u8); b.u16(e.font.1); b.u8(e.font.2 as u8); b.f(e.font.3); b.f(e.font.4);
        b.u32(e.color); b.u8(e.align); b.str(&e.value);
        // Positions are UTF-16 units, what the platform's text classes count in.
        let u = |i: usize| e.value.get(..i).unwrap_or(&e.value).encode_utf16().count() as u32;
        b.u32(u(e.sel.0)); b.u32(u(e.sel.1)); b.str(&e.placeholder);
        render::record(out, op::EDIT, &b.b);
        self.edit = now;
    }
}
/// Until `Layout` has its own `paint` (an inherent method wins over this one).
trait Unpainted { fn paint(&mut self, _: &mut Tree, _: &Viewport, _: &mut Vec<u8>) {} }
impl Unpainted for Layout {}
fn some(id: Id) -> Obj { if id.some() { Obj::Node(id) } else { Obj::None } }
impl Id { pub(crate) fn some_or(self, o: Id) -> Id { if self.some() { self } else { o } } }
pub(crate) const fn ptr(k: u8) -> u8 { POINTER | k }
