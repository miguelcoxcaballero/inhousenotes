//! Listeners, dispatch and the encoding of events as `ihn_event` payloads (`host/dom.js` op by op).
use crate::dom::Obj;
use crate::tree::{Id, Kind};
use crate::ui::{Sink, Ui};
use ihn_app::abi::{ety, ev as flag, kind, listen as bits, ptr, ret};
use std::collections::HashMap;
use std::rc::Rc;

/// `abi::ptr` kinds and `abi::ety` types in one number space: pointer types have this bit.
pub const POINTER: u8 = 128;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Sample { pub x: f32, pub y: f32, pub t: f64, pub pressure: f32, pub tilt_x: f32, pub tilt_y: f32, pub buttons: u32 }
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TouchPoint { pub id: i32, pub x: f64, pub y: f64 }

#[derive(Clone, Debug)]
pub struct Event {
    /// `abi::ety`, or [`POINTER`]` | abi::ptr`.
    pub ty: u8,
    pub target: Obj,
    pub related: Id,
    pub bubbles: bool,
    pub cancelable: bool,
    pub trusted: bool,
    pub mods: u32,
    pub repeat: bool,
    pub composing: bool,
    pub primary: bool,
    /// A clipboard or drag that carries files.
    pub files: bool,
    pub t: f64,
    pub button: i32,
    pub buttons: u32,
    pub x: f64,
    pub y: f64,
    pub dx: f64,
    pub dy: f64,
    pub detail: i32,
    pub ptype: u8,
    /// Object handle of the clipboard, the drag or the chosen files.
    pub obj: u32,
    pub key: Rc<str>,
    pub code: Rc<str>,
    /// `animationName` / `propertyName`.
    pub name: &'static str,
    pub touches: Rc<[TouchPoint]>,
    pub changed: Rc<[TouchPoint]>,
    pub pointer: i32,
    pub sample: Sample,
    pub coalesced: Rc<[Sample]>,
}
impl Event {
    pub fn new(ty: u8, target: Obj, t: f64) -> Event {
        Event {
            ty, target, related: Id::NONE, bubbles: true, cancelable: false, trusted: true, mods: 0, repeat: false, composing: false, primary: false, files: false, t, button: 0, buttons: 0, x: 0.0, y: 0.0, dx: 0.0, dy: 0.0,
            detail: 0, ptype: 0, obj: 0, key: "".into(), code: "".into(), name: "", touches: Rc::new([]), changed: Rc::new([]), pointer: 0, sample: Sample::default(), coalesced: Rc::new([]),
        }
    }
    pub fn quiet(ty: u8, target: Obj, t: f64) -> Event { Event { bubbles: false, ..Event::new(ty, target, t) } }
}

#[derive(Clone, Copy, Debug)]
struct Listener { id: u32, ty: u8, bits: u8, h: u32, serial: u32 }
#[derive(Default)]
pub struct Listeners {
    on: HashMap<Obj, Vec<Listener>>,
    /// Where each id is registered: `(object, type)`.
    ids: HashMap<u32, Vec<(Obj, u8)>>,
    count: HashMap<u8, u32>,
    serial: u32,
    /// The registration with `PEN_SURFACE`.
    surface: Option<(Obj, u32)>,
}
impl Listeners {
    pub fn any(&self, ty: u8) -> bool { self.count.contains_key(&ty) }
    fn remove(&mut self, o: Obj, id: u32, ty: u8) -> bool {
        let Some(v) = self.on.get_mut(&o) else { return false };
        let Some(i) = v.iter().position(|l| l.id == id && l.ty == ty) else { return false };
        let l = v.remove(i);
        if v.is_empty() { self.on.remove(&o); }
        if self.surface == Some((o, l.serial)) { self.surface = None }
        if let Some(c) = self.count.get_mut(&ty) { *c -= 1; if *c == 0 { self.count.remove(&ty); } }
        true
    }
    pub fn listen(&mut self, o: Obj, h: u32, id: u32, ty: u8, b: u8) {
        if let Some(l) = self.on.get_mut(&o).and_then(|v| v.iter_mut().find(|l| l.id == id && l.ty == ty)) {
            // Keeps the registration order.
            if l.h == h && l.bits ^ b == bits::BARREL_START { l.bits = b; return }
        }
        let old = self.ids.get(&id).and_then(|v| v.iter().find(|x| x.1 == ty).copied());
        if let Some((p, _)) = old { self.remove(p, id, ty); self.ids.get_mut(&id).unwrap().retain(|x| x.1 != ty) }
        self.serial += 1;
        self.on.entry(o).or_default().push(Listener { id, ty, bits: b, h, serial: self.serial });
        self.ids.entry(id).or_default().push((o, ty));
        *self.count.entry(ty).or_default() += 1;
        if b & bits::PEN_SURFACE != 0 { self.surface = Some((o, self.serial)) }
    }
    pub fn unlisten(&mut self, id: u32) { for (o, ty) in self.ids.remove(&id).unwrap_or_default() { self.remove(o, id, ty); } }
    /// The object is gone.
    pub fn forget(&mut self, o: Obj) {
        for l in self.on.get(&o).cloned().unwrap_or_default() {
            self.remove(o, l.id, l.ty);
            if let Some(v) = self.ids.get_mut(&l.id) { v.retain(|x| *x != (o, l.ty)); if v.is_empty() { self.ids.remove(&l.id); } }
        }
    }
    fn live(&self, o: Obj, serial: u32) -> Option<Listener> { self.on.get(&o)?.iter().find(|l| l.serial == serial).copied() }
}

/// One listener call that waits for the running one to return.
#[derive(Clone)]
pub(crate) struct Call { event: Rc<Event>, at: Obj, listener: Listener }

#[derive(Default)]
pub(crate) struct W(pub Vec<u8>);
impl W {
    fn u8(&mut self, v: u8) { self.0.push(v) }
    fn u32(&mut self, v: u32) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn i32(&mut self, v: i32) { self.u32(v as u32) }
    fn f32(&mut self, v: f32) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn f64(&mut self, v: f64) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn str(&mut self, s: &str) { self.u32(s.len() as u32); self.0.extend_from_slice(s.as_bytes()) }
    fn list(&mut self, v: &[u32]) { self.u32(v.len() as u32); for x in v { self.u32(*x) } }
    fn sample(&mut self, s: &Sample) { self.f64(s.x as f64); self.f64(s.y as f64); self.f64(s.t); self.f32(s.pressure); self.f32(s.tilt_x); self.f32(s.tilt_y); self.u32(s.buttons) }
    fn touches(&mut self, t: &[TouchPoint]) { self.u32(t.len() as u32); for t in t { self.i32(t.id); self.f64(t.x); self.f64(t.y) } }
}

impl Ui {
    pub(crate) fn wants(&self, ty: u8) -> bool { self.listeners.any(ty) || self.trace.is_some() }
    /// Known handles from `o` upwards, nearest first.
    pub(crate) fn path(&self, o: Obj) -> Vec<u32> {
        let mut v = vec![];
        match o {
            Obj::Node(mut id) => while id.some() { v.extend_from_slice(self.doc.handles(Obj::Node(id))); id = self.doc.tree[id].parent },
            Obj::None => {}
            o => v.extend_from_slice(self.doc.handles(o)),
        }
        v
    }
    /// `event.target.value`, the text of an editable element, or the event's own name.
    fn value_of(&self, e: &Event) -> String {
        if let Obj::Node(id) = e.target {
            if let Some(x) = self.doc.tree.element(id) {
                if let Some(f) = &x.form { return if f.ty == crate::tree::InputType::Checkbox || f.ty == crate::tree::InputType::Radio { x.attr("value").unwrap_or("on").into() } else { f.value.clone() } }
                match x.tag.as_str() { "button" => return x.attr("value").unwrap_or("").into(), "option" => return self.doc.option_value(id), _ => {} }
            }
            if self.editable(id) { return self.doc.tree.text_content(id) }
        }
        e.name.into()
    }
    pub(crate) fn editable(&self, id: Id) -> bool {
        std::iter::once(id).chain(self.doc.tree.ancestors(id)).find_map(|p| self.doc.tree.attr(p, "contenteditable")).is_some_and(|v| v != "false")
    }
    fn encode(&self, c: &Call) -> (u32, Vec<u8>) {
        let (e, l) = (&*c.event, &c.listener);
        let mut w = W(std::mem::take(&mut *self.scratch.borrow_mut()));
        w.0.clear();
        let pointer = l.ty & POINTER != 0;
        let k = if pointer { l.ty & 127 } else { 0 };
        let path = if (k == ptr::MOVE || k == ptr::RAW_UPDATE) && !(e.ptype == ptr::PEN && e.buttons & 2 != 0) { vec![] } else { self.path(e.target) };
        let checked = matches!(e.target, Obj::Node(id) if self.doc.tree.element(id).and_then(|x| x.form.as_ref()).is_some_and(|f| f.checked));
        let mut f = e.mods & 15;
        for (on, b) in [(e.composing, flag::COMPOSING), (e.repeat, flag::REPEAT), (checked, flag::CHECKED), (e.trusted, flag::TRUSTED), (e.primary, flag::PRIMARY), (path.first().is_some_and(|h| self.doc.obj(*h) == e.target), flag::EXACT), (e.files, flag::DT_FILES)] { if on { f |= b } }
        w.u32(l.id);
        w.u32(l.h);
        if pointer {
            w.u8(k); w.u8(e.ptype); w.i32(e.pointer); w.i32(e.button); w.u32(f);
            w.sample(&e.sample);
            let all = l.bits & bits::VIEWPORT_MOVE == 0 && e.coalesced.len() > 1 && (k == ptr::MOVE || (k == ptr::RAW_UPDATE && e.ptype == ptr::PEN && e.buttons & 1 != 0));
            let list: &[Sample] = if all { &e.coalesced } else { &[] };
            w.u32(list.len() as u32);
            for s in list { w.sample(s) }
            w.list(&path);
            return (kind::POINTER, w.0);
        }
        w.u8(l.ty); w.u32(f); w.f64(e.t); w.i32(e.button); w.u32(e.buttons);
        for v in [e.x, e.y, e.dx, e.dy] { w.f64(v) }
        w.u32(0); w.i32(e.detail); w.u8(e.ptype); w.u32(e.obj);
        w.str(&e.key); w.str(&e.code); w.str(&self.value_of(e));
        w.list(&path);
        w.list(&if e.related.some() { self.path(Obj::Node(e.related)) } else { vec![] });
        w.touches(&e.touches); w.touches(&e.changed);
        (kind::DOM, w.0)
    }

    /// The listener calls of `e` in dispatch order.
    fn plan(&self, e: &Event) -> Vec<(Obj, Listener)> {
        let mut out = vec![];
        if !self.listeners.any(e.ty) { return out }
        let mut chain = vec![e.target];
        if let Obj::Node(id) = e.target { chain.extend(self.doc.tree.ancestors(id).map(Obj::Node)); if self.doc.tree[id].connected && e.ty != ety::LOAD { chain.push(Obj::Window) } }
        let of = |o: &Obj, capture: bool, out: &mut Vec<(Obj, Listener)>| if let Some(v) = self.listeners.on.get(o) { out.extend(v.iter().filter(|l| l.ty == e.ty && (l.bits & bits::CAPTURE != 0) == capture).map(|l| (*o, *l))) };
        for o in chain.iter().rev() { of(o, true, &mut out) }
        for (i, o) in chain.iter().enumerate() { if i == 0 || e.bubbles { of(o, false, &mut out) } }
        out
    }
    /// Dispatches `e` and returns the union of the result bits. Without a sink (an op is being applied) the calls wait
    /// in the queue and cannot cancel anything, like events fired while Rust runs in the browser.
    pub(crate) fn fire(&mut self, sink: Option<&mut dyn Sink>, e: Event) -> u32 {
        if let Some(t) = &mut self.trace { t.push(e.clone()) }
        let plan = self.plan(&e);
        if plan.is_empty() { return 0 }
        let event = Rc::new(e);
        let Some(sink) = sink else {
            for (at, listener) in plan { self.queue.push_back(Call { event: event.clone(), at, listener }) }
            return 0;
        };
        let (mut all, mut stop, mut raw) = (0, None, 0);
        for (at, listener) in plan {
            if stop.is_some_and(|s| s != at) { break }
            let Some(l) = self.listeners.live(at, listener.serial) else { continue };
            let mut r = self.call(sink, &Call { event: event.clone(), at, listener: l });
            // The browser delivers a raw update again as a move; the drawing listener that took it does not want it twice.
            if e_is(&event, ptr::RAW_UPDATE) { if r != 0 && event.ptype == ptr::PEN && event.buttons == 1 { raw = l.h } }
            if l.bits & bits::PASSIVE != 0 || !event.cancelable { r &= !ret::PREVENT_DEFAULT }
            all |= r;
            if r & ret::STOP_IMMEDIATE != 0 { break }
            if r & ret::STOP_PROPAGATION != 0 { stop = Some(at) }
        }
        if e_is(&event, ptr::RAW_UPDATE) { self.raw = (raw, event.pointer, all) }
        all
    }
    /// Dispatches an event made by the caller.
    pub fn send(&mut self, sink: &mut dyn Sink, e: Event) -> u32 { self.fire(Some(sink), e) }
    fn call(&mut self, sink: &mut dyn Sink, c: &Call) -> u32 {
        let (e, l) = (&*c.event, &c.listener);
        if l.bits & bits::ONCE != 0 { self.listeners.remove(c.at, l.id, l.ty); if let Some(v) = self.listeners.ids.get_mut(&l.id) { v.retain(|x| *x != (c.at, l.ty)) } }
        let pen = e.ptype == ptr::PEN;
        if l.ty & POINTER != 0 {
            if l.bits & bits::SKIP_SURFACE_PEN != 0 && pen { if let (Some((Obj::Node(s), _)), Obj::Node(t)) = (self.listeners.surface, e.target) { if self.doc.tree.contains(s, t) { return 0 } } }
            if l.bits & bits::BARREL_START != 0 && (!pen || e.buttons & 2 == 0) { return 0 }
            if l.bits & bits::VIEWPORT_MOVE != 0 && pen { return 0 }
            if l.ty == POINTER | ptr::MOVE && pen && e.buttons == 1 && self.raw.0 == l.h && self.raw.1 == e.pointer { return self.raw.2 }
        }
        let outer = std::mem::replace(&mut self.running, true);
        let (kind, buf) = self.encode(c);
        self.stats.events += 1;
        let r = sink.event(self, kind, &buf);
        *self.scratch.borrow_mut() = buf;
        self.after_apply();
        while let Some(c) = self.queue.pop_front() {
            if self.listeners.live(c.at, c.listener.serial).is_none() { continue }
            if c.listener.bits & bits::ONCE != 0 { self.listeners.remove(c.at, c.listener.id, c.listener.ty); }
            let (kind, buf) = self.encode(&c);
            self.stats.events += 1;
            sink.event(self, kind, &buf);
            *self.scratch.borrow_mut() = buf;
            self.after_apply();
        }
        self.running = outer;
        if !outer { self.microtasks(sink) }
        r
    }
    /// Delivers what ops applied outside a dispatch have fired (after a timer, an IO completion, a frame callback…).
    pub fn pump(&mut self, sink: &mut dyn Sink) {
        self.after_apply();
        while let Some(c) = self.queue.pop_front() { if self.listeners.live(c.at, c.listener.serial).is_some() { self.call(sink, &c); } }
        self.microtasks(sink);
    }
    /// `MutationObserver` callbacks.
    fn microtasks(&mut self, sink: &mut dyn Sink) {
        for _ in 0..100 {
            if self.doc.mutations.is_empty() { return }
            let records = std::mem::take(&mut self.doc.mutations);
            let hits: Vec<(u32, u32, Id)> = self.observers.iter().filter_map(|o| records.iter().find(|r| o.wants(&self.doc.tree, r)).map(|r| (o.id, o.h, r.0))).collect();
            for (id, h, target) in hits {
                if self.observers.iter().any(|o| o.id == id) { self.observed(sink, id, h, ety::MUTATION_OBSERVED, target) }
            }
        }
    }
    pub(crate) fn observed(&mut self, sink: &mut dyn Sink, id: u32, h: u32, ty: u8, target: Id) {
        let e = Event { trusted: false, t: 0.0, ..Event::quiet(ty, Obj::Node(target), self.now) };
        self.call(sink, &Call { event: Rc::new(e), at: Obj::None, listener: Listener { id, ty, bits: 0, h, serial: 0 } });
    }
    pub(crate) fn text_node(&self, id: Id) -> bool { matches!(self.doc.tree[id].kind, Kind::Text(_)) }
}
fn e_is(e: &Event, k: u8) -> bool { e.ty == POINTER | k }
