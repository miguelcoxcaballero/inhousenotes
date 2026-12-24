//! Input: pointers, touches, the mouse, gestures, focus, keys, form controls and dialogs, in the order Chromium
//! fires their events (recorded from Chromium; see the tests in `tests/events.rs`).
use crate::css::selector::{self, state};
use crate::dom::{n, Obj};
use crate::event::{Event, Sample, TouchPoint};
use crate::hit;
use crate::scroll::{self, Curve, Motion, Tracker};
use crate::tree::{dirty, Atom, Id, InputType};
use crate::ui::{ptr, Request, Sink, Ui};
use ihn_app::abi::{ety, ev as flag, ptr as pk, ret};
use std::collections::HashMap;
use std::rc::Rc;

/// One platform motion event of one pointer: contract §3.1.
#[derive(Clone, Debug)]
pub struct PointerInput {
    pub action: Action,
    /// `abi::ptr::{MOUSE, PEN, TOUCH}`.
    pub ptype: u8,
    pub id: i32,
    /// The button that changed (−1: none).
    pub button: i32,
    /// `abi::ev` modifier bits.
    pub mods: u32,
    /// Oldest first; the last one is the event itself.
    pub samples: Vec<Sample>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action { Down, Move, Up, Cancel, Hover }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum By { Script, Pointer, Key }

/// A pointer that is on the screen, or the hovering mouse or pen.
struct Pointer {
    ptype: u8,
    primary: bool,
    /// The element that got the last `pointerover`.
    over: Id,
    /// Where it went down, and the target of its touch events.
    down: Id,
    buttons: u32,
    at: (f64, f64),
    /// Current capture, and the one that takes effect before the next event.
    captured: Id,
    pending: Id,
    /// Touch: the browser took the pointer for scrolling.
    taken: bool,
    /// `pointerdown` was prevented: no compatibility mouse events.
    quiet: bool,
}
/// The gesture of the first finger.
struct Gesture {
    id: i32,
    target: Id,
    start: (f64, f64),
    t: f64,
    last: (f64, f64),
    tracker: Tracker,
    /// Left the slop region.
    moved: bool,
    /// The page keeps the gesture (`touch-action`, `preventDefault`).
    page: bool,
    scroll: Option<Drag>,
    pressed: bool,
    long: bool,
    /// The touch stopped a fling: it is not a tap.
    caught: Option<(Id, (f64, f64), f64)>,
}
struct Drag { x: Id, y: Id, allow: (bool, bool), origin: (f64, f64) }
/// Movement a finger may make and still tap.
const SLOP: f64 = 8.0;
/// `touchmove`s inside this region are not sent (Chrome's touch slop suppression).
const TOUCH_SLOP: f64 = 8.0;
const SHOW_PRESS: f64 = 100.0;
const LONG_PRESS: f64 = 500.0;
const MIN_ACTIVE: f64 = 150.0;

#[derive(Default)]
pub struct Input {
    pointers: HashMap<i32, Pointer>,
    /// Pointers in contact in the order they came.
    touching: Vec<i32>,
    hover: Vec<Id>,
    active: Vec<Id>,
    /// Clear `:active` at this time.
    release_at: Option<f64>,
    gesture: Option<Gesture>,
    /// Last click: time, place, count.
    clicks: (f64, (f64, f64), i32),
    /// The mouse went down on this element.
    mouse_down: Id,
    /// A range input that follows a pointer: element, pointer, value before.
    slider: Option<(Id, i32, String)>,
    last_mouse: bool,
    had_key: bool,
    /// The element space went down on.
    key_press: Id,
    /// Dialogs: the element focused before `showModal()`.
    before: HashMap<Id, Id>,
    /// Focused elements that were removed and wait for their blur event.
    pub(crate) departed: Vec<Id>,
    /// Selection in the content-editable title, UTF-8 bytes.
    pub(crate) title_sel: Option<(usize, usize)>,
    /// Files chosen per file input.
    files: HashMap<Id, u32>,
    /// `scrollend` is due once the box rests.
    ending: Vec<Id>,
}
impl Input { pub(crate) fn hovered(&self) -> Option<Id> { self.hover.first().copied() } }

trait OrPage { /** What is held outside the window belongs to the page. */ fn or_page(self) -> Id; }
impl OrPage for Id { fn or_page(self) -> Id { if self.is_none() { Id::HTML } else { self } } }
fn point(s: &Sample) -> (f64, f64) { (s.x as f64, s.y as f64) }

impl Ui {
    pub(crate) fn input_forget(&mut self, id: Id) {
        let i = &mut self.input;
        for p in i.pointers.values_mut() { for x in [&mut p.over, &mut p.down, &mut p.captured, &mut p.pending] { if *x == id { *x = Id::NONE } } }
        i.hover.retain(|x| *x != id);
        i.active.retain(|x| *x != id);
        if i.mouse_down == id { i.mouse_down = Id::NONE }
        if i.key_press == id { i.key_press = Id::NONE }
        if i.slider.as_ref().is_some_and(|s| s.0 == id) { i.slider = None }
        i.before.retain(|a, b| *a != id && *b != id);
        i.files.remove(&id);
        i.ending.retain(|x| *x != id);
        if let Some(g) = &mut i.gesture { if g.target == id { g.target = Id::NONE; g.page = true } if g.caught.is_some_and(|c| c.0 == id) { g.caught = None } if g.scroll.as_ref().is_some_and(|s| s.x == id || s.y == id) { g.scroll = None; g.page = true; self.motions.retain(|_, m| m.ms.is_finite()) } }
    }
    pub(crate) fn input_deadline(&self) -> Option<f64> {
        let g = self.input.gesture.as_ref().filter(|g| !g.moved && !g.long && g.scroll.is_none());
        [g.filter(|g| !g.pressed).map(|g| g.t + SHOW_PRESS), g.filter(|g| g.caught.is_none()).map(|g| g.t + LONG_PRESS), self.input.release_at].into_iter().flatten().reduce(f64::min)
    }
    /// Show press, long press and the end of `:active`.
    pub(crate) fn timers(&mut self, sink: &mut dyn Sink) {
        if self.input.release_at.is_some_and(|t| self.now >= t) { self.input.release_at = None; self.set_active(Id::NONE) }
        let Some(g) = &mut self.input.gesture else { return };
        if g.moved || g.long || g.scroll.is_some() { return }
        if !g.pressed && self.now >= g.t + SHOW_PRESS { g.pressed = true; let t = g.target; self.set_active(t); }
        let Some(g) = &mut self.input.gesture else { return };
        if self.now < g.t + LONG_PRESS || g.caught.is_some() { return }
        g.long = true;
        let (target, at, id) = (g.target, g.last, g.id);
        if target.is_none() { return }
        let Some(p) = self.input.pointers.get(&id) else { return };
        let e = Event { x: at.0, y: at.1, cancelable: true, ptype: p.ptype, primary: p.primary, pointer: id, ..Event::new(ety::CONTEXTMENU, Obj::Node(target), self.now) };
        self.fire(Some(sink), e);
        self.set_active(Id::NONE);
    }

    // --- pointers -------------------------------------------------------------------------------------------------------

    /// Feeds one motion event; returns whether the page prevented its default (`touchstart`/`touchmove`/`pointerdown`).
    pub fn pointer(&mut self, sink: &mut dyn Sink, p: PointerInput) -> bool {
        let Some(last) = p.samples.last().copied() else { return false };
        self.now = self.now.max(last.t);
        self.pump(sink);
        if p.ptype == pk::MOUSE || (p.ptype == pk::PEN && p.action == Action::Hover) || (p.action == Action::Hover) { return self.mouse(sink, p, last) }
        // A pen that hovered comes down: it stays the same pointer.
        self.timers(sink);
        match p.action {
            Action::Down => self.touch_down(sink, p, last), Action::Move => self.touch_move(sink, p, last), Action::Up => self.touch_up(sink, p, last, false), Action::Cancel => self.touch_up(sink, p, last, true), Action::Hover => false,
        }
    }
    fn pointer_event(&self, k: u8, target: Id, p: &PointerInput, s: &Sample, button: i32, buttons: u32) -> Event {
        let primary = self.input.pointers.get(&p.id).is_none_or(|x| x.primary);
        let quiet = matches!(k, pk::ENTER | pk::LEAVE);
        let sample = Sample { buttons, pressure: if p.ptype == pk::MOUSE { if buttons != 0 { 0.5 } else { 0.0 } } else { s.pressure }, ..*s };
        Event {
            bubbles: !quiet, cancelable: !matches!(k, pk::ENTER | pk::LEAVE | pk::CANCEL | pk::GOT_CAPTURE | pk::LOST_CAPTURE | pk::RAW_UPDATE), mods: p.mods, button, buttons, x: s.x as f64, y: s.y as f64, ptype: p.ptype, primary, pointer: p.id,
            sample, ..Event::new(ptr(k), Obj::Node(target), s.t)
        }
    }
    fn pointer_to(&mut self, sink: &mut dyn Sink, k: u8, target: Id, p: &PointerInput, s: &Sample, button: i32, buttons: u32) -> u32 {
        if target.is_none() || !self.wants(ptr(k)) { return 0 }
        let e = self.pointer_event(k, target, p, s, button, buttons);
        self.fire(Some(sink), e)
    }
    /// Captures that `setPointerCapture` asked for take effect before the next event of the pointer.
    fn settle_capture(&mut self, sink: &mut dyn Sink, p: &PointerInput, s: &Sample) {
        let Some(x) = self.input.pointers.get_mut(&p.id) else { return };
        let (old, new, buttons) = (x.captured, x.pending, x.buttons);
        if old == new { return }
        x.captured = new;
        if old.some() { self.pointer_to(sink, pk::LOST_CAPTURE, old, p, s, 0, buttons); }
        if new.some() && self.doc.tree[new].live { self.pointer_to(sink, pk::GOT_CAPTURE, new, p, s, 0, buttons); }
    }
    /// `pointerout/leave/over/enter` (and the mouse ones) when the element under a pointer changes.
    fn cross(&mut self, sink: &mut dyn Sink, p: &PointerInput, s: &Sample, to: Id, mouse: bool) {
        let Some(x) = self.input.pointers.get_mut(&p.id) else { return };
        let (from, buttons) = (std::mem::replace(&mut x.over, to), x.buttons);
        if from == to { return }
        let (a, b) = (self.doc.chain(from), self.doc.chain(to));
        let button = if mouse { -1 } else { 0 };
        if from.some() {
            self.pointer_to(sink, pk::OUT, from, p, s, button, buttons);
            for n in &a { if !b.contains(n) && self.doc.tree[*n].live { self.pointer_to(sink, pk::LEAVE, *n, p, s, button, buttons); } }
        }
        if to.some() {
            self.pointer_to(sink, pk::OVER, to, p, s, button, buttons);
            for n in b.iter().rev() { if !a.contains(n) && self.doc.tree[*n].live { self.pointer_to(sink, pk::ENTER, *n, p, s, button, buttons); } }
        }
        if mouse { self.mouse_cross(sink, p, s, &a, &b, buttons) }
    }
    fn mouse_event(&mut self, sink: &mut dyn Sink, ty: u8, target: Id, p: &PointerInput, s: &Sample, button: i32, buttons: u32, detail: i32) -> u32 {
        if target.is_none() || !self.doc.tree[target].live { return 0 }
        let e = Event { mods: p.mods, button, buttons, x: s.x as f64, y: s.y as f64, detail, cancelable: true, bubbles: !matches!(ty, ety::MOUSEENTER | ety::MOUSELEAVE), ptype: if ty == ety::CLICK || ty == ety::CONTEXTMENU { p.ptype } else { 0 }, ..Event::new(ty, Obj::Node(target), s.t) };
        self.fire(Some(sink), e)
    }
    fn mouse_cross(&mut self, sink: &mut dyn Sink, p: &PointerInput, s: &Sample, from: &[Id], to: &[Id], buttons: u32) {
        for n in from { if !to.contains(n) { self.mouse_event(sink, ety::MOUSELEAVE, *n, p, s, 0, buttons, 0); } }
        for n in to.iter().rev() { if !from.contains(n) { self.mouse_event(sink, ety::MOUSEENTER, *n, p, s, 0, buttons, 0); } }
        self.hover(to.first().copied().unwrap_or(Id::NONE))
    }
    fn hover(&mut self, to: Id) {
        let now = self.doc.chain(to);
        if now == self.input.hover { return }
        let old = std::mem::replace(&mut self.input.hover, now.clone());
        self.doc.set_state(state::HOVER, &old, &now);
        self.cursor_dirty = true;
    }
    fn set_active(&mut self, to: Id) {
        let now = self.doc.chain(to);
        let old = std::mem::replace(&mut self.input.active, now.clone());
        self.doc.set_state(state::ACTIVE, &old, &now);
    }
    /// Is `id` a disabled control (no mouse events)?
    fn disabled(&self, id: Id) -> bool { std::iter::once(id).chain(self.doc.tree.ancestors(id)).any(|x| self.doc.tree.element(x).is_some_and(|e| matches!(e.tag.as_str(), "button" | "input" | "select" | "textarea") && selector::is_disabled(&self.doc.tree, x, e))) }

    pub(crate) fn capture(&mut self, node: Id, pointer: i32, on: bool) {
        if self.raw.1 == pointer { self.raw.0 = 0 }
        let Some(p) = self.input.pointers.get_mut(&pointer) else { return };
        // Only a pointer with a button down can be captured.
        if on { if node.some() && self.doc.tree[node].connected && p.buttons != 0 { p.pending = node } } else if p.pending == node { p.pending = Id::NONE }
    }
    /// The element `pointer` is (about to be) captured by.
    pub(crate) fn captured(&self, pointer: i32) -> Id { self.input.pointers.get(&pointer).map_or(Id::NONE, |p| p.pending) }

    // --- mouse ----------------------------------------------------------------------------------------------------------

    fn mouse(&mut self, sink: &mut dyn Sink, p: PointerInput, s: Sample) -> bool {
        let at = point(&s);
        if p.action == Action::Cancel {
            let over = self.input.pointers.get(&p.id).map_or(Id::NONE, |x| x.over);
            // The platform took a mouse with a button down: whoever follows it has to know.
            if self.input.pointers.get(&p.id).is_some_and(|x| x.buttons != 0) {
                self.settle_capture(sink, &p, &s);
                let t = self.target(p.id, at).or_page();
                self.pointer_to(sink, pk::CANCEL, t, &p, &s, 0, 0);
                if let Some(x) = self.input.pointers.get_mut(&p.id) { x.pending = Id::NONE; x.buttons = 0 }
                self.settle_capture(sink, &p, &s);
                self.end_slide(sink, p.id);
                self.input.mouse_down = Id::NONE;
            }
            if over.some() { self.cross(sink, &p, &s, Id::NONE, true) }
            self.input.pointers.remove(&p.id);
            self.set_active(Id::NONE);
            return false;
        }
        let buttons = match p.action { Action::Hover => 0, _ => s.buttons };
        let was = self.input.pointers.get(&p.id).map_or(0, |x| x.buttons);
        let x = self.input.pointers.entry(p.id).or_insert(Pointer { ptype: p.ptype, primary: true, over: Id::NONE, down: Id::NONE, buttons: 0, at, captured: Id::NONE, pending: Id::NONE, taken: false, quiet: false });
        let moved = x.at != at || x.over.is_none();
        x.at = at;
        if p.action != Action::Up { x.buttons = if p.action == Action::Down { was } else { buttons } }
        self.settle_capture(sink, &p, &s);
        // A button that is held keeps the mouse with the page outside the window too: its release must arrive.
        let holds = matches!(p.action, Action::Down | Action::Up) || self.input.pointers[&p.id].buttons != 0;
        let held = |t: Id| if holds { t.or_page() } else { t };
        let target = held(self.target(p.id, at));
        self.cross(sink, &p, &s, target, true);
        if target.some() && (moved || matches!(p.action, Action::Move | Action::Hover)) {
            let b = self.input.pointers[&p.id].buttons;
            if p.action == Action::Move || p.action == Action::Hover {
                let list: Rc<[Sample]> = p.samples.clone().into();
                for k in [pk::RAW_UPDATE, pk::MOVE] { if self.wants(ptr(k)) { let e = Event { coalesced: list.clone(), ..self.pointer_event(k, target, &p, &s, -1, b) }; self.fire(Some(sink), e); } }
            } else { self.pointer_to(sink, pk::MOVE, target, &p, &s, -1, b); }
            if !self.disabled(target) { self.mouse_event(sink, ety::MOUSEMOVE, target, &p, &s, 0, b, 0); }
            if let Some((r, id, _)) = self.input.slider.clone() { if id == p.id { self.slide(sink, r, at.0) } }
        }
        let target = held(self.target(p.id, at));
        match p.action {
            Action::Down => {
                let Some(x) = self.input.pointers.get_mut(&p.id) else { return false };
                x.buttons = buttons;
                x.down = target;
                // A further button is a chord: it arrives as a move.
                let quiet = if was == 0 { let r = self.pointer_to(sink, pk::DOWN, target, &p, &s, p.button, buttons); let q = r & ret::PREVENT_DEFAULT != 0; if let Some(x) = self.input.pointers.get_mut(&p.id) { x.quiet = q } q }
                    else { self.pointer_to(sink, pk::MOVE, target, &p, &s, p.button, buttons); self.input.pointers.get(&p.id).is_some_and(|x| x.quiet) };
                let count = self.click_count(s.t, at, true);
                if p.button == 0 { self.input.mouse_down = target; self.input.release_at = None; self.set_active(target) }
                let dead = self.disabled(target);
                let prevented = quiet || (!dead && self.mouse_event(sink, ety::MOUSEDOWN, target, &p, &s, p.button, buttons, count) & ret::PREVENT_DEFAULT != 0);
                if !prevented { self.press(sink, target, at, p.id, p.button == 0) }
                if p.button == 2 && !dead { self.mouse_event(sink, ety::CONTEXTMENU, target, &p, &s, 2, buttons, 0); }
                return prevented;
            }
            Action::Up => {
                let quiet = self.input.pointers.get(&p.id).is_some_and(|x| x.quiet);
                if let Some(x) = self.input.pointers.get_mut(&p.id) { x.buttons = buttons }
                if buttons == 0 { self.pointer_to(sink, pk::UP, target, &p, &s, p.button, 0); } else { self.pointer_to(sink, pk::MOVE, target, &p, &s, p.button, buttons); }
                let count = self.input.clicks.2.max(1);
                if !quiet && !self.disabled(target) { self.mouse_event(sink, ety::MOUSEUP, target, &p, &s, p.button, buttons, count); }
                self.end_slide(sink, p.id);
                if buttons == 0 { if let Some(x) = self.input.pointers.get_mut(&p.id) { x.pending = Id::NONE; x.quiet = false } self.settle_capture(sink, &p, &s) }
                if p.button == 0 {
                    self.set_active(Id::NONE);
                    let down = std::mem::take(&mut self.input.mouse_down);
                    if down.some() && target.some() && self.doc.tree[down].connected {
                        // The click goes to the nearest common ancestor of press and release.
                        let common = std::iter::once(target).chain(self.doc.tree.ancestors(target)).find(|x| self.doc.tree.contains(*x, down)).unwrap_or(Id::NONE);
                        if common.some() && common != Id::DOCUMENT { self.click_event(sink, common, &p, &s, count) }
                    }
                }
                // Where the mouse is without the capture.
                if self.input.pointers.contains_key(&p.id) { let t = self.hit(at.0, at.1); self.cross(sink, &p, &s, t, true) }
            }
            _ => {}
        }
        false
    }
    fn target(&mut self, id: i32, at: (f64, f64)) -> Id {
        let c = self.input.pointers.get(&id).map_or(Id::NONE, |p| p.captured);
        if c.some() && self.doc.tree[c].connected { c } else { self.hit(at.0, at.1) }
    }
    fn click_count(&mut self, t: f64, at: (f64, f64), down: bool) -> i32 {
        let (pt, pp, n) = self.input.clicks;
        if down { let again = n > 0 && t - pt < 500.0 && (pp.0 - at.0).abs() < 5.0 && (pp.1 - at.1).abs() < 5.0; self.input.clicks = (t, at, if again { n + 1 } else { 1 }) }
        self.input.clicks.2
    }
    /// The default action of `mousedown`: focus, the caret, dragging a slider, opening a menu.
    fn press(&mut self, sink: &mut dyn Sink, target: Id, at: (f64, f64), pointer: i32, main: bool) {
        if main { if let Some(r) = self.range_at(target) { self.start_slide(sink, r, at.0, pointer) } }
        let f = self.focusable_above(target);
        if f.some() { self.focus_node(Some(sink), f, By::Pointer, true); self.place_caret(f, at) }
        else if self.doc.tree.focus.some() { self.input.last_mouse = false; self.input.had_key = false; self.move_focus(Some(sink), Id::NONE, false) }
        if main && self.doc.tree.tag(target) == "select" && !self.disabled(target) { self.open_select(target) }
    }

    /// A wheel or trackpad step at a point, in px. `mods` as in events.
    pub fn wheel(&mut self, sink: &mut dyn Sink, x: f64, y: f64, dx: f64, dy: f64, mods: u32, t: f64) -> bool {
        self.now = self.now.max(t);
        self.pump(sink);
        let target = self.hit(x, y);
        if target.is_none() { return false }
        let e = Event { mods, x, y, dx, dy, cancelable: true, ..Event::new(ety::WHEEL, Obj::Node(target), t) };
        if self.fire(Some(sink), e) & ret::PREVENT_DEFAULT != 0 { return true }
        if mods & flag::CTRL != 0 { return false }
        let (dx, dy) = if mods & flag::SHIFT != 0 && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
        for (d, vertical) in [(dx, false), (dy, true)] {
            if d == 0.0 { continue }
            let s = self.scroller(target, d, vertical);
            if s.is_none() { continue }
            let from = self.offset(s);
            // Steps add up while the previous one still moves.
            let base = self.motions.get(&s).filter(|m| m.curve == Curve::Ease).map_or(from, |m| m.to);
            let max = self.scroll_range(s);
            let to = if vertical { (base.0, (base.1 + d).clamp(0.0, max.1)) } else { ((base.0 + d).clamp(0.0, max.0), base.1) };
            let to = self.snapped(s, to).unwrap_or(to);
            self.motions.insert(s, Motion { ms: 120.0, ..Motion::ease(from, to) });
        }
        false
    }

    // --- touch and pen ----------------------------------------------------------------------------------------------------

    fn touch_points(&self, changed: i32, at: (f64, f64)) -> (Rc<[TouchPoint]>, Rc<[TouchPoint]>) {
        let list: Vec<TouchPoint> = self.input.touching.iter().filter_map(|i| self.input.pointers.get(i).map(|p| TouchPoint { id: *i, x: p.at.0, y: p.at.1 })).collect();
        (list.into(), Rc::new([TouchPoint { id: changed, x: at.0, y: at.1 }]))
    }
    fn touch_event(&mut self, sink: &mut dyn Sink, ty: u8, p: &PointerInput, s: &Sample, cancelable: bool) -> bool {
        if !self.wants(ty) { return false }
        let target = self.input.pointers.get(&p.id).map_or(Id::NONE, |x| x.down);
        if target.is_none() || !self.doc.tree[target].live { return false }
        let (touches, changed) = self.touch_points(p.id, point(s));
        let e = Event { touches, changed, mods: p.mods, cancelable, ..Event::new(ty, Obj::Node(target), s.t) };
        self.fire(Some(sink), e) & ret::PREVENT_DEFAULT != 0
    }
    fn touch_down(&mut self, sink: &mut dyn Sink, p: PointerInput, s: Sample) -> bool {
        let at = point(&s);
        let buttons = if s.buttons != 0 { s.buttons } else { 1 };
        // A second DOWN of a pointer that never went up: the platform lost the end.
        if self.input.touching.contains(&p.id) { self.touch_up(sink, p.clone(), s, true); }
        let caught = self.stop_fling(at);
        let first = !self.input.touching.iter().any(|i| self.input.pointers.get(i).is_some_and(|x| x.ptype == p.ptype));
        let hovering = self.input.pointers.get(&p.id).map_or(Id::NONE, |x| x.over);
        // A finger on the very edge, or while the window turns: the page.
        let target = self.hit(at.0, at.1).or_page();
        self.input.pointers.insert(p.id, Pointer { ptype: p.ptype, primary: first, over: hovering, down: target, buttons, at, captured: Id::NONE, pending: Id::NONE, taken: false, quiet: false });
        self.input.touching.push(p.id);
        self.cross(sink, &p, &s, target, false);
        let quiet = self.pointer_to(sink, pk::DOWN, target, &p, &s, p.button.max(0), buttons) & ret::PREVENT_DEFAULT != 0;
        if let Some(x) = self.input.pointers.get_mut(&p.id) { x.quiet = quiet; if x.pending.is_none() { x.pending = x.down } }
        let mut stop = self.touch_event(sink, ety::TOUCHSTART, &p, &s, true);
        if self.input.touching.len() == 1 {
            // The slider handles its touches itself: no tap, no mouse events.
            if !stop { if let Some(r) = self.range_at(target) { stop = true; self.start_slide(sink, r, at.0, p.id) } }
            self.input.release_at = None;
            let mut tracker = Tracker::default();
            tracker.add(s.t, at.0, at.1);
            // Its presses count from now: the events may have waited while the app was busy.
            self.input.gesture = Some(Gesture { id: p.id, target, start: at, t: self.now, last: at, tracker, moved: stop, page: stop, scroll: None, pressed: false, long: false, caught });
        } else if let Some(g) = &mut self.input.gesture {
            // A second finger: no tap any more. A scroll goes on with the first one.
            if g.scroll.is_none() { g.moved = true; g.page = true }
            if self.input.gesture.as_ref().is_some_and(|g| g.pressed && g.scroll.is_none()) { self.set_active(Id::NONE) }
        }
        quiet || stop
    }
    fn touch_move(&mut self, sink: &mut dyn Sink, p: PointerInput, s: Sample) -> bool {
        let at = point(&s);
        let Some(x) = self.input.pointers.get_mut(&p.id) else { return false };
        if !self.input.touching.contains(&p.id) { return false }
        x.at = at;
        let buttons = if s.buttons != 0 { s.buttons } else { 1 };
        let chord = x.buttons != buttons;
        x.buttons = buttons;
        let mut prevented = false;
        if !x.taken {
            self.settle_capture(sink, &p, &s);
            let target = self.target(p.id, at).or_page();
            self.cross(sink, &p, &s, target, false);
            let list: Rc<[Sample]> = p.samples.iter().map(|q| Sample { buttons: if q.buttons != 0 { q.buttons } else { 1 }, ..*q }).collect();
            for k in [pk::RAW_UPDATE, pk::MOVE] {
                if !self.wants(ptr(k)) { continue }
                let e = Event { coalesced: list.clone(), ..self.pointer_event(k, target, &p, &s, if chord && k == pk::MOVE { p.button } else { -1 }, buttons) };
                prevented |= self.fire(Some(sink), e) & ret::PREVENT_DEFAULT != 0;
            }
        }
        if let Some((r, id, _)) = self.input.slider.clone() { if id == p.id { self.touch_event(sink, ety::TOUCHMOVE, &p, &s, true); self.slide(sink, r, at.0); return true } }
        let first = self.input.gesture.as_ref().is_some_and(|g| g.id == p.id);
        if !first { return self.touch_event(sink, ety::TOUCHMOVE, &p, &s, true) || prevented }
        let g = self.input.gesture.as_mut().unwrap();
        for q in &p.samples { g.tracker.add(q.t, q.x as f64, q.y as f64) }
        g.last = at;
        let (dx, dy) = (at.0 - g.start.0, at.1 - g.start.1);
        if g.scroll.is_some() {
            self.touch_event(sink, ety::TOUCHMOVE, &p, &s, false);
            self.drag(at);
            return true;
        }
        let far = dx.hypot(dy) > SLOP;
        if !g.moved && far {
            g.moved = true;
            if g.pressed { self.set_active(Id::NONE) }
        }
        if dx.hypot(dy) <= TOUCH_SLOP && !self.input.gesture.as_ref().unwrap().page { return prevented }
        let undecided = { let g = self.input.gesture.as_ref().unwrap(); far && !g.page && !g.long };
        let stop = self.touch_event(sink, ety::TOUCHMOVE, &p, &s, true);
        if !undecided { return stop || prevented }
        let Some(g) = self.input.gesture.as_mut() else { return stop };
        if stop { g.page = true; return true }
        let target = g.target;
        let allow = self.touch_action(target);
        let horizontal = dx.abs() > dy.abs();
        if !(if horizontal { allow.0 } else { allow.1 }) || self.input.touching.len() > 1 { if let Some(g) = &mut self.input.gesture { g.page = true } return prevented }
        // The browser takes the pointer.
        if let Some(x) = self.input.pointers.get_mut(&p.id) { x.taken = true; x.pending = Id::NONE; let over = x.over; let t = if x.captured.some() { x.captured } else { over }.or_page(); self.pointer_to(sink, pk::CANCEL, t, &p, &s, 0, 0); }
        self.leave(sink, &p, &s);
        let x = if allow.0 { self.scroller(target, -dx, false) } else { Id::NONE };
        let y = if allow.1 { self.scroller(target, -dy, true) } else { Id::NONE };
        // A clearly straight start locks the scroll to its axis (rails).
        let rail = |a: f64, b: f64| a.abs() > 2.0 * b.abs();
        let allow = (allow.0 && !rail(dy, dx), allow.1 && !rail(dx, dy));
        let Some(g) = self.input.gesture.as_mut() else { return true };
        // Movement inside the slop region does not scroll.
        let k = (SLOP / dx.hypot(dy)).min(1.0);
        let origin = (g.start.0 + dx * k, g.start.1 + dy * k);
        g.scroll = Some(Drag { x, y, allow, origin });
        self.input.ending.retain(|e| *e != x && *e != y);
        self.drag(at);
        true
    }
    /// The pointer leaves the page's hands: lost capture, out, leave.
    fn leave(&mut self, sink: &mut dyn Sink, p: &PointerInput, s: &Sample) {
        if let Some(x) = self.input.pointers.get_mut(&p.id) { x.pending = Id::NONE; x.buttons = 0 }
        self.settle_capture(sink, p, s);
        self.cross(sink, p, s, Id::NONE, false);
    }
    fn touch_up(&mut self, sink: &mut dyn Sink, p: PointerInput, s: Sample, cancel: bool) -> bool {
        let at = point(&s);
        let Some(x) = self.input.pointers.get_mut(&p.id) else { return false };
        x.at = at;
        x.buttons = 0;
        let (taken, quiet) = (x.taken, x.quiet);
        if !taken {
            self.settle_capture(sink, &p, &s);
            let target = self.target(p.id, at).or_page();
            self.pointer_to(sink, if cancel { pk::CANCEL } else { pk::UP }, target, &p, &s, p.button.max(0), 0);
            self.leave(sink, &p, &s);
        }
        self.input.touching.retain(|i| *i != p.id);
        let stop = self.touch_event(sink, if cancel { ety::TOUCHCANCEL } else { ety::TOUCHEND }, &p, &s, !taken);
        self.end_slide(sink, p.id);
        self.input.pointers.remove(&p.id);
        if self.input.gesture.as_ref().is_none_or(|g| g.id != p.id) { return stop }
        let mut g = self.input.gesture.take().unwrap();
        g.tracker.add(s.t, at.0, at.1);
        if let Some(d) = g.scroll { self.release_scroll(&d, g.tracker.velocity(s.t), g.caught); return stop }
        if let Some((id, _, _)) = g.caught { self.rest(id) }
        if cancel || stop || g.moved || g.long || g.caught.is_some() || !self.input.touching.is_empty() { self.set_active(Id::NONE); return stop }
        self.tap(sink, &p, &s, quiet, g.pressed);
        stop
    }
    /// The mouse events a tap stands for.
    fn tap(&mut self, sink: &mut dyn Sink, p: &PointerInput, s: &Sample, quiet: bool, pressed: bool) {
        let at = point(s);
        let target = self.hit(at.0, at.1);
        if target.is_none() { return self.set_active(Id::NONE) }
        // A quick tap shows :active for a moment.
        self.set_active(target);
        self.input.release_at = Some(if pressed { self.now } else { self.now + MIN_ACTIVE });
        let old = self.input.hover.clone();
        let now = self.doc.chain(target);
        if old.first() != Some(&target) { self.mouse_cross(sink, p, s, &old, &now, 0) }
        let count = self.click_count(s.t, at, true);
        let dead = self.disabled(target);
        if !quiet && !dead {
            self.mouse_event(sink, ety::MOUSEMOVE, target, p, s, 0, 0, 0);
            if self.mouse_event(sink, ety::MOUSEDOWN, target, p, s, 0, 1, count) & ret::PREVENT_DEFAULT == 0 && self.doc.tree[target].live { self.press(sink, target, at, i32::MIN, false) }
            self.mouse_event(sink, ety::MOUSEUP, target, p, s, 0, 0, count);
        }
        let t = if self.doc.tree[target].connected { target } else { self.hit(at.0, at.1) };
        if t.some() { self.click_event(sink, t, p, s, count) }
        if self.doc.tree.tag(t) == "select" && !dead { self.open_select(t) }
        if pressed { self.input.release_at = None; self.set_active(Id::NONE) }
    }

    /// Whether a finger on `id` may pan along x, y.
    fn touch_action(&self, id: Id) -> (bool, bool) {
        let mut allow = (true, true);
        let t = &self.doc.tree;
        let mut n = id;
        // Panning is decided up to the nearest scroller, `none` anywhere above it.
        let mut inside = (true, true);
        while n.some() && n != Id::DOCUMENT {
            let c = &t[n].style;
            if inside.0 && c.touch_action & 1 == 0 { allow.0 = false }
            if inside.1 && c.touch_action & 2 == 0 { allow.1 = false }
            let s = hit::scrolls(c);
            if s.0 || s.1 { inside = (inside.0 && !s.0, inside.1 && !s.1); if s.0 && s.1 { break } }
            n = t[n].parent;
        }
        allow
    }

    // --- scrolling --------------------------------------------------------------------------------------------------------

    pub(crate) fn offset(&self, id: Id) -> (f64, f64) { let s = self.doc.tree[id].scroll; (s.0 as f64, s.1 as f64) }
    pub(crate) fn scroll_range(&self, id: Id) -> (f64, f64) { self.layout.geom(id).map_or((0.0, 0.0), |g| { let r = hit::range(g); (r.0 as f64, r.1 as f64) }) }
    /// The box that a scroll by `d` from `id` moves: the nearest one that can go that way, up to a contained one.
    fn scroller(&self, id: Id, d: f64, vertical: bool) -> Id {
        let mut n = id;
        while n.some() && n != Id::DOCUMENT {
            let c = &self.doc.tree[n].style;
            let s = hit::scrolls(c);
            if if vertical { s.1 } else { s.0 } {
                let (o, m) = (self.offset(n), self.scroll_range(n));
                let (o, m) = if vertical { (o.1, m.1) } else { (o.0, m.0) };
                if (d > 0.0 && o < m - 0.5) || (d < 0.0 && o > 0.5) { return n }
                let contain = if vertical { c.overscroll_contain.1 } else { c.overscroll_contain.0 };
                if contain && m > 0.0 { return n }
                if contain { return Id::NONE }
            }
            n = self.layout.geom(n).map_or(self.doc.tree[n].parent, |g| g.container);
        }
        Id::NONE
    }
    /// Sets a clamped offset; queues the scroll event when it moved.
    pub(crate) fn set_scroll(&mut self, id: Id, x: f64, y: f64) -> bool {
        let m = self.scroll_range(id);
        let snap = |v: f64, m: f64| { let d = self.vp.dpr.max(1.0) as f64; ((v.clamp(0.0, m) * d).round() / d).min(m) as f32 };
        let to = (snap(x, m.0), snap(y, m.1));
        if self.doc.tree[id].scroll == to { return false }
        self.doc.tree[id].scroll = to;
        self.doc.tree.mark(id, dirty::SCROLL);
        if to == (0.0, 0.0) { self.offsets.remove(&id); } else { self.offsets.insert(id); }
        if !self.scrolled.contains(&id) { self.scrolled.push(id) }
        true
    }
    pub(crate) fn scroll_to(&mut self, id: Id, x: Option<f64>, y: Option<f64>, smooth: bool) {
        if id.is_none() || self.doc.tree[id].element().is_none() { return }
        self.layout_now();
        if self.layout.geom(id).is_none() || !hit::clips(&self.doc.tree[id].style) { return }
        let from = self.offset(id);
        let m = self.scroll_range(id);
        let to = (x.unwrap_or(from.0).clamp(0.0, m.0), y.unwrap_or(from.1).clamp(0.0, m.1));
        self.motions.remove(&id);
        if smooth && !self.media.reduced_motion && to != from { self.motions.insert(id, Motion::ease(from, to)); }
        else if self.set_scroll(id, to.0, to.1) && !self.input.ending.contains(&id) { self.input.ending.push(id) }
    }
    fn drag(&mut self, at: (f64, f64)) {
        let Some(g) = &mut self.input.gesture else { return };
        let Some(d) = &mut g.scroll else { return };
        let (dx, dy) = (if d.allow.0 { d.origin.0 - at.0 } else { 0.0 }, if d.allow.1 { d.origin.1 - at.1 } else { 0.0 });
        d.origin = at;
        let (x, y) = (d.x, d.y);
        if x.some() && dx != 0.0 { let o = self.exact(x); self.set_exact(x, o.0 + dx, o.1) }
        if y.some() && dy != 0.0 { let o = self.exact(y); self.set_exact(y, o.0, o.1 + dy) }
    }
    /// Offsets snap to device pixels; a slow drag must not lose the fractions.
    fn exact(&self, id: Id) -> (f64, f64) { self.motions.get(&id).map_or(self.offset(id), |m| m.from) }
    fn set_exact(&mut self, id: Id, x: f64, y: f64) {
        let m = self.scroll_range(id);
        let v = (x.clamp(0.0, m.0), y.clamp(0.0, m.1));
        self.motions.insert(id, Motion { start: Some(f64::INFINITY), from: v, to: v, ms: f64::INFINITY, curve: Curve::Fling, velocity: (0.0, 0.0) });
        self.set_scroll(id, v.0, v.1);
    }
    /// A finger lands: running flings under it stop. Returns the box, its speed and the time.
    fn stop_fling(&mut self, at: (f64, f64)) -> Option<(Id, (f64, f64), f64)> {
        if self.motions.is_empty() { return None }
        let target = self.hit(at.0, at.1);
        let mut out = None;
        for id in self.motions.keys().copied().collect::<Vec<_>>() {
            if !self.doc.tree[id].live || !self.doc.tree.contains(id, target) { continue }
            let m = self.motions.remove(&id).unwrap();
            if !m.ms.is_finite() { continue }
            let v = m.speed(self.now);
            if !self.input.ending.contains(&id) { self.input.ending.push(id) }
            // A nearly finished fling does not swallow the tap.
            if m.curve == Curve::Fling && v.0.hypot(v.1) > scroll::MIN_FLING { out = Some((id, v, self.now)) }
        }
        out
    }
    fn release_scroll(&mut self, d: &Drag, v: (f64, f64), caught: Option<(Id, (f64, f64), f64)>) {
        for id in [d.x, d.y] { if id.some() { let e = self.exact(id); self.motions.remove(&id); let _ = e; } }
        for (id, v, vertical) in [(d.x, -v.0, false), (d.y, -v.1, true)] {
            if id.is_none() || (vertical && id == d.x && self.motions.contains_key(&id)) { continue }
            let mut v = if if vertical { d.allow.1 } else { d.allow.0 } { v } else { 0.0 };
            // A second flick in the same direction adds to the first (Chrome's fling boosting).
            if let Some((b, s, t)) = caught { let s = if vertical { s.1 } else { s.0 }; if b == id && s * v > 0.0 && v.abs() >= 350.0 && s.abs() >= 350.0 && self.now - t < 200.0 { v += s } }
            let v = v.clamp(-scroll::MAX_FLING, scroll::MAX_FLING);
            let (from, max) = (self.offset(id), self.scroll_range(id));
            let (o, m) = if vertical { (from.1, max.1) } else { (from.0, max.0) };
            let fling = v.abs() >= scroll::MIN_FLING;
            let natural = if fling { o + scroll::distance(v) } else { o };
            let at = |e: f64| if vertical { (from.0, e) } else { (e, from.1) };
            if let Some(to) = self.snapped(id, at(natural.clamp(0.0, m))) {
                let e = if vertical { to.1 } else { to.0 };
                if (e - o).abs() < 0.5 { self.rest(id); continue }
                // The fling is stretched to end on the snap point.
                let ms = if fling && (e - o) * v > 0.0 { scroll::duration(scroll::velocity_for(e - o)).clamp(200.0, 700.0) } else { Motion::ease(from, to).ms.max(150.0) };
                self.motions.insert(id, Motion { start: None, from, to, ms, curve: if fling && (e - o) * v > 0.0 { Curve::Fling } else { Curve::Ease }, velocity: (0.0, 0.0) });
                continue;
            }
            if !fling || (v > 0.0 && o >= m) || (v < 0.0 && o <= 0.0) { self.rest(id); continue }
            // Not clamped: the box stops at its edge while the curve runs on.
            self.motions.insert(id, Motion { start: Some(self.now), from, to: at(natural), ms: scroll::duration(v), curve: Curve::Fling, velocity: at(v) });
        }
    }
    fn rest(&mut self, id: Id) { if !self.input.ending.contains(&id) { self.input.ending.push(id) } }
    /// Where a scroll that ends at `to` comes to rest with `scroll-snap`.
    fn snapped(&self, id: Id, to: (f64, f64)) -> Option<(f64, f64)> {
        let c = &self.doc.tree[id].style;
        if c.scroll_snap == 0 { return None }
        let vertical = c.scroll_snap > 2;
        let mandatory = c.scroll_snap % 2 == 0;
        let g = self.layout.geom(id)?;
        let (view, max) = (hit::client(g), self.scroll_range(id));
        let pad = self.doc.style.current(id).map_or((0.0, 0.0), |s| s.x.scroll_padding);
        let mut points = vec![];
        for k in self.doc.tree.children(id) {
            let a = self.doc.tree[k].style.scroll_snap_align;
            let Some(b) = self.layout.geom(k).filter(|b| a != 0 && b.container == id) else { continue };
            let (p, s, v) = if vertical { (b.y - g.border.top, b.h, view.1) } else { (b.x - g.border.left, b.w, view.0) };
            points.push(match a { 1 => p - if vertical { pad.0 } else { g.padding.left.min(0.0) }, 2 => p + s / 2.0 - v / 2.0, _ => p + s - v + if vertical { pad.1 } else { 0.0 } } as f64);
        }
        let (end, m, v) = if vertical { (to.1, max.1, view.1) } else { (to.0, max.0, view.0) };
        let e = scroll::snap(end, m, v as f64, mandatory, &points)?;
        Some(if vertical { (to.0, e) } else { (e, to.1) })
    }
    /// Moves what scrolls by itself and sends the scroll events of this frame.
    pub(crate) fn scroll_frame(&mut self, sink: &mut dyn Sink) {
        if !self.motions.is_empty() {
            self.layout_now();
            for id in self.motions.keys().copied().collect::<Vec<_>>() {
                let now = self.now;
                let m = self.motions.get_mut(&id).unwrap();
                if !m.ms.is_finite() { continue }
                m.start.get_or_insert(now);
                let ((x, y), mut done) = m.at(now);
                let to = m.to;
                if !self.doc.tree[id].connected || self.layout.geom(id).is_none() { self.motions.remove(&id); continue }
                self.set_scroll(id, x, y);
                let max = self.scroll_range(id);
                // At the edge the rest of a fling is lost.
                let beyond = |v: f64, t: f64, m: f64| (v <= 0.0 && t < 0.0) || (v >= m && t > m);
                done |= beyond(x, to.0, max.0) || beyond(y, to.1, max.1);
                if done { self.motions.remove(&id); self.rest(id) }
            }
        }
        for id in std::mem::take(&mut self.scrolled) {
            if !self.doc.tree[id].live || !self.doc.tree[id].connected { continue }
            self.fire(Some(sink), Event::quiet(ety::SCROLL, Obj::Node(id), self.now));
        }
        let held = self.input.gesture.as_ref().and_then(|g| g.scroll.as_ref()).map_or((Id::NONE, Id::NONE), |d| (d.x, d.y));
        for id in std::mem::take(&mut self.input.ending) {
            if !self.doc.tree[id].live || self.motions.contains_key(&id) || id == held.0 || id == held.1 { continue }
            self.fire(Some(sink), Event::quiet(ety::SCROLLEND, Obj::Node(id), self.now));
        }
    }
    /// Scrolls every scroller above `id` so that it is visible, centred when it was not.
    pub fn scroll_into_view(&mut self, id: Id) {
        self.layout_now();
        let up: Vec<Id> = self.doc.tree.ancestors(id).filter(|a| self.doc.tree[*a].element().is_some()).collect();
        for a in up {
            if !hit::clips(&self.doc.tree[a].style) || self.scroll_range(a) == (0.0, 0.0) { continue }
            let (Some(r), Some(v)) = (self.space().rect(id), self.space().rect(a)) else { return };
            let o = self.offset(a);
            let f = |r0: f64, r1: f64, v0: f64, v1: f64, o: f64| if r0 >= v0 && r0 + r1 <= v0 + v1 { o } else { o + r0 + r1 / 2.0 - (v0 + v1 / 2.0) };
            self.set_scroll(a, f(r[0], r[2], v[0], v[2], o.0), f(r[1], r[3], v[1], v[3], o.1));
        }
    }

    // --- focus --------------------------------------------------------------------------------------------------------------

    /// Can `id` take focus (by script or pointer)?
    pub(crate) fn focusable(&self, id: Id) -> bool {
        let t = &self.doc.tree;
        let Some(e) = t.element(id) else { return false };
        let kind = match e.tag.as_str() {
            "input" => e.form.as_ref().is_some_and(|f| f.ty != InputType::Hidden), "button" | "select" | "textarea" | "iframe" | "summary" => true, "a" => e.attr("href").is_some(), _ => false,
        } || e.attr("tabindex").is_some_and(|v| v.trim().parse::<i32>().is_ok()) || e.attr("contenteditable").is_some_and(|v| v != "false");
        if !kind || !t[id].connected || selector::is_disabled(t, id, e) { return false }
        let modal = t.top_layer.last();
        if modal.is_some_and(|m| !t.contains(*m, id)) { return false }
        let inert = n().inert;
        !std::iter::once(id).chain(t.ancestors(id)).any(|p| t.element(p).is_some_and(|x| x.attr_atom(inert).is_some() || t[p].style.display == crate::computed::Display::None)) && t[id].style.visibility == crate::computed::Visibility::Visible && self.doc.style.current(id).is_some()
    }
    fn focusable_above(&mut self, id: Id) -> Id {
        self.restyle();
        if id.is_none() { return id }
        std::iter::once(id).chain(self.doc.tree.ancestors(id)).find(|x| self.focusable(*x)).unwrap_or(Id::NONE)
    }
    /// `focus()`.
    pub(crate) fn focus_node(&mut self, sink: Option<&mut dyn Sink>, id: Id, by: By, quiet: bool) {
        if id.is_none() { return }
        self.restyle();
        if !self.focusable(id) || self.doc.tree.focus == id { if by == By::Pointer { self.input.last_mouse = true; self.input.had_key = false } return }
        match by { By::Pointer => { self.input.last_mouse = true; self.input.had_key = false } By::Key => { self.input.last_mouse = false; self.input.had_key = true } By::Script => {} }
        let visible = self.edit_kind(id).is_some() || !self.input.last_mouse || self.input.had_key;
        self.move_focus(sink, id, visible);
        if !quiet && self.doc.tree.focus == id { self.scroll_into_view(id) }
    }
    /// Moves focus with its events ([`Id::NONE`]: to the body).
    pub(crate) fn move_focus(&mut self, mut sink: Option<&mut dyn Sink>, id: Id, visible: bool) {
        let old = self.doc.tree.focus;
        if old == id { return }
        self.input.title_sel = None;
        if old.some() { self.commit(sink.as_deref_mut().map(|s| s as &mut dyn Sink), old) }
        self.doc.set_focus(id, visible);
        let t = self.now;
        let rel = |ty, a: Id, b: Id, bubbles| Event { related: b, bubbles, ..Event::new(ty, Obj::Node(a), t) };
        if old.some() {
            self.fire(sink.as_deref_mut().map(|s| s as &mut dyn Sink), rel(ety::BLUR, old, id, false));
            self.fire(sink.as_deref_mut().map(|s| s as &mut dyn Sink), rel(ety::FOCUSOUT, old, id, true));
            // The blur handler moved focus elsewhere.
            if self.doc.tree.focus != id { return }
        }
        if id.is_none() { return }
        if let Some(f) = self.doc.form(id) { f.at_focus = f.value.clone() }
        self.fire(sink.as_deref_mut().map(|s| s as &mut dyn Sink), rel(ety::FOCUS, id, old, false));
        if self.doc.tree.focus == id { self.fire(sink, rel(ety::FOCUSIN, id, old, true)); }
    }
    /// `change` of a text field whose value the user edited.
    fn commit(&mut self, sink: Option<&mut dyn Sink>, id: Id) {
        if self.edit_kind(id).is_none() { return }
        let Some(f) = self.doc.form(id) else { return };
        if !f.dirty_value || f.at_focus == f.value || !std::mem::take(&mut f.edited) { return }
        f.at_focus = f.value.clone();
        let e = Event::new(ety::CHANGE, Obj::Node(id), self.now);
        self.fire(sink, e);
    }
    /// An element that was hidden or disabled loses focus at the next frame.
    pub(crate) fn focus_fixup(&mut self, sink: &mut dyn Sink) {
        for d in std::mem::take(&mut self.input.departed) { if self.doc.tree[d].live && !self.doc.tree[d].connected { self.doc.unfocused = d; self.doc.settle_unfocused() } }
        self.after_apply();
        let f = self.doc.tree.focus;
        if f.some() && self.doc.tree.top_layer.last() != Some(&f) && !self.focusable(f) { self.move_focus(Some(sink), Id::NONE, false) }
    }
    /// The app window gained or lost focus.
    pub fn focus_change(&mut self, sink: &mut dyn Sink, on: bool) {
        self.pump(sink);
        let f = self.doc.tree.focus;
        if f.is_none() { return }
        if on { self.fire(Some(sink), Event::quiet(ety::FOCUS, Obj::Node(f), self.now)); self.fire(Some(sink), Event::new(ety::FOCUSIN, Obj::Node(f), self.now)); }
        else { self.commit(Some(sink), f); self.fire(Some(sink), Event::quiet(ety::BLUR, Obj::Node(f), self.now)); self.fire(Some(sink), Event::new(ety::FOCUSOUT, Obj::Node(f), self.now)); }
    }
    /// Elements Tab stops at, in order.
    fn tab_stops(&self) -> Vec<Id> {
        let root = self.doc.tree.top_layer.last().copied().unwrap_or(Id::BODY);
        let mut v: Vec<(i32, Id)> = vec![];
        selector::first_match(&self.doc.tree, root, &mut |x| {
            let i = self.doc.tree.attr(x, "tabindex").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0);
            if i >= 0 && self.focusable(x) {
                // One stop per radio group: the checked one, else the first.
                let radio = self.doc.tree.element(x).and_then(|e| e.form.as_ref()).is_some_and(|f| f.ty == InputType::Radio && !f.checked);
                let skip = radio && { let g = self.doc.radio_group(x); g.iter().any(|r| self.doc.tree.element(*r).unwrap().form.as_ref().unwrap().checked) || g.first() != Some(&x) };
                if !skip { v.push((if i == 0 { i32::MAX } else { i }, x)) }
            }
            false
        });
        v.sort_by_key(|x| x.0);
        v.into_iter().map(|x| x.1).collect()
    }

    // --- keys -----------------------------------------------------------------------------------------------------------------

    /// A key of a hardware or on-screen keyboard. `true`: the default action was prevented or done here, so the native
    /// editor must not handle it.
    pub fn key(&mut self, sink: &mut dyn Sink, down: bool, key: &str, code: &str, mods: u32, repeat: bool, t: f64) -> bool {
        self.now = self.now.max(t);
        self.pump(sink);
        let target = if self.doc.tree.focus.some() { self.doc.tree.focus } else { Id::BODY };
        let e = Event { key: key.into(), code: code.into(), mods, repeat, cancelable: true, ..Event::new(if down { ety::KEYDOWN } else { ety::KEYUP }, Obj::Node(target), t) };
        if down && !matches!(key, "Shift" | "Control" | "Alt" | "Meta") { self.input.had_key = true }
        let prevented = self.fire(Some(sink), e) & ret::PREVENT_DEFAULT != 0;
        let press = std::mem::take(&mut self.input.key_press);
        if prevented { return true }
        let f = self.doc.tree.focus;
        let tag = self.doc.tree.tag(f.some_or(Id::BODY));
        let edit = if f.some() { self.edit_kind(f) } else { None };
        let ty = self.doc.tree.element(f.some_or(Id::BODY)).and_then(|e| e.form.as_ref()).map(|f| f.ty);
        if !down {
            if key == " " && press.some() && press == f { self.click_node(Some(sink), f, true, 0); return true }
            return false;
        }
        if mods & (flag::CTRL | flag::ALT | flag::META) != 0 && key != "Tab" { return false }
        let back = mods & flag::SHIFT != 0;
        match key {
            "Tab" if mods & (flag::CTRL | flag::ALT | flag::META) == 0 => {
                self.restyle();
                let v = self.tab_stops();
                if v.is_empty() { return true }
                let next = match v.iter().position(|x| *x == f) {
                    Some(i) => if back { i.checked_sub(1) } else { (i + 1 < v.len()).then_some(i + 1) }.or_else(|| Some(if back { v.len() - 1 } else { 0 })),
                    // After the focused element in document order, or from the start.
                    None => Some(if back { v.len() - 1 } else { 0 }),
                };
                if let Some(i) = next { self.focus_node(Some(sink), v[i], By::Key, false); if self.edit_kind(v[i]).is_some() { self.select_all(v[i]) } }
                true
            }
            "Escape" => self.cancel_dialog(sink),
            "Enter" => match edit {
                Some(4) => false,
                Some(_) if tag == "input" => { self.commit(Some(sink), f); self.implicit_submit(sink, f); true }
                Some(_) => false,
                None if matches!(tag, "button" | "a" | "summary") || ty == Some(InputType::File) => { self.click_node(Some(sink), f, true, 0); true }
                None if tag == "input" => { self.implicit_submit(sink, f); true }
                None if tag == "select" => { self.open_select(f); true }
                None => false,
            },
            " " if edit.is_none() => {
                if matches!(tag, "button" | "summary") || matches!(ty, Some(InputType::Checkbox | InputType::Radio | InputType::File | InputType::Button)) { self.input.key_press = f; return true }
                if tag == "select" { self.open_select(f); return true }
                self.key_scroll(f, 0.0, if back { -0.875 } else { 0.875 }, true)
            }
            "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight" | "PageUp" | "PageDown" | "Home" | "End" if edit.is_none() => {
                let up = matches!(key, "ArrowUp" | "ArrowRight" | "PageUp");
                match ty {
                    Some(InputType::Range) => {
                        let (min, max, step) = self.doc.limits(f);
                        let v: f64 = self.doc.tree.element(f).unwrap().form.as_ref().unwrap().value.parse().unwrap_or(min);
                        let step = if step == 0.0 { (max - min) / 100.0 } else { step };
                        let big = ((max - min) / 10.0).max(step);
                        let v = match key { "Home" => min, "End" => max, "PageUp" | "PageDown" => if up { v + big } else { v - big }, _ => if up { v + step } else { v - step } };
                        if self.user_value(sink, f, &ihn_core::jsfmt::num(v)) { self.fire(Some(sink), Event::new(ety::CHANGE, Obj::Node(f), self.now)); }
                        true
                    }
                    Some(InputType::Radio) if key.starts_with("Arrow") => {
                        let g: Vec<Id> = self.doc.radio_group(f).into_iter().filter(|x| self.focusable(*x)).collect();
                        let Some(i) = g.iter().position(|x| *x == f) else { return true };
                        let j = if matches!(key, "ArrowDown" | "ArrowRight") { (i + 1) % g.len() } else { (i + g.len() - 1) % g.len() };
                        if i != j { self.focus_node(Some(sink), g[j], By::Key, false); self.click_node(Some(sink), g[j], true, 0) }
                        true
                    }
                    _ if tag == "select" => {
                        let e = self.doc.tree.element(f).unwrap().form.as_ref().unwrap();
                        let i = e.selected + if matches!(key, "ArrowDown" | "ArrowRight") { 1 } else if key.starts_with("Arrow") { -1 } else { 0 };
                        self.select_option(sink, f.0, i);
                        true
                    }
                    _ => { let (x, y, page) = match key { "ArrowUp" => (0.0, -40.0, false), "ArrowDown" => (0.0, 40.0, false), "ArrowLeft" => (-40.0, 0.0, false), "ArrowRight" => (40.0, 0.0, false), "PageUp" => (0.0, -0.875, true), "PageDown" => (0.0, 0.875, true), "Home" => (0.0, -1e6, true), _ => (0.0, 1e6, true) }; self.key_scroll(f, x, y, page) }
                }
            }
            _ => false,
        }
    }
    fn key_scroll(&mut self, from: Id, x: f64, y: f64, page: bool) -> bool {
        self.layout_now();
        let from = if from.some() { from } else { let (w, h) = (self.vp.w as f64 / 2.0, self.vp.h as f64 / 2.0); self.hit(w, h) };
        let (d, vertical) = if y != 0.0 { (y, true) } else { (x, false) };
        let s = self.scroller(from, d, vertical);
        if s.is_none() { return false }
        let view = self.layout.geom(s).map_or(0.0, |g| hit::client(g).1 as f64);
        let base = self.motions.get(&s).filter(|m| m.curve == Curve::Ease).map_or(self.offset(s), |m| m.to);
        let k = if page { view } else { 1.0 };
        self.scroll_to(s, Some(base.0 + x * k), Some(base.1 + y * k), true);
        true
    }

    // --- activation -------------------------------------------------------------------------------------------------------------

    fn click_event(&mut self, sink: &mut dyn Sink, target: Id, p: &PointerInput, s: &Sample, detail: i32) {
        if self.disabled(target) { return }
        let e = Event { mods: p.mods, x: s.x as f64, y: s.y as f64, detail, cancelable: true, ptype: p.ptype, primary: true, pointer: p.id, ..Event::new(ety::CLICK, Obj::Node(target), s.t) };
        self.activate(Some(sink), target, e, true)
    }
    /// `click()`, or the click a key stands for.
    pub(crate) fn click_node(&mut self, sink: Option<&mut dyn Sink>, id: Id, trusted: bool, depth: u8) {
        if id.is_none() || self.doc.tree.element(id).is_none_or(|e| selector::is_disabled(&self.doc.tree, id, e)) || depth > 2 { return }
        let e = Event { cancelable: true, trusted, ..Event::new(ety::CLICK, Obj::Node(id), self.now) };
        self.activate(sink, id, e, trusted)
    }
    /// Dispatches a click with the activation behaviour of the nearest element that has one.
    fn activate(&mut self, mut sink: Option<&mut dyn Sink>, target: Id, e: Event, user: bool) {
        let t = &self.doc.tree;
        let act = std::iter::once(target).chain(t.ancestors(target)).find(|x| t.element(*x).is_some_and(|e| match e.tag.as_str() { "button" | "label" | "summary" => true, "a" => e.attr("href").is_some(), "input" => true, _ => false })).unwrap_or(Id::NONE);
        let ty = t.element(act.some_or(Id::BODY)).and_then(|e| e.form.as_ref()).map(|f| (f.ty, f.checked));
        // Checkboxes change before the event and change back when it is prevented.
        let mut group = Id::NONE;
        match ty {
            Some((InputType::Checkbox, on)) => self.doc.set_checked(act, !on),
            Some((InputType::Radio, _)) => { group = self.doc.radio_group(act).into_iter().find(|x| self.doc.tree.element(*x).unwrap().form.as_ref().unwrap().checked).unwrap_or(Id::NONE); self.doc.set_checked(act, true) }
            _ => {}
        }
        let (t0, mods) = (e.t, e.mods);
        let prevented = self.fire(sink.as_deref_mut().map(|s| s as &mut dyn Sink), e) & ret::PREVENT_DEFAULT != 0;
        if act.is_none() || !self.doc.tree[act].live { return }
        if prevented {
            match ty { Some((InputType::Checkbox, on)) => self.doc.set_checked(act, on), Some((InputType::Radio, false)) => { if group.some() { self.doc.set_checked(group, true) } else { self.doc.set_checked(act, false) } } _ => {} }
            return;
        }
        let _ = (t0, mods);
        let tag = self.doc.tree.tag(act);
        match (tag, ty) {
            ("input", Some((InputType::Checkbox | InputType::Radio, was))) => {
                let now = self.doc.tree.element(act).unwrap().form.as_ref().unwrap().checked;
                if now != was && self.doc.tree[act].connected { for k in [ety::INPUT, ety::CHANGE] { self.fire(sink.as_deref_mut().map(|s| s as &mut dyn Sink), Event::new(k, Obj::Node(act), self.now)); } }
            }
            ("input", Some((InputType::File, _))) => { let g = |n: &str| self.doc.tree.attr(act, n); let r = Request::PickFiles { key: act.0, accept: g("accept").unwrap_or("").into(), multiple: g("multiple").is_some() }; self.requests.push(r) }
            ("input", Some((InputType::Button, _))) if self.doc.tree.attr(act, "type") == Some("submit") => self.submit(sink, act),
            ("button", _) if !matches!(self.doc.tree.attr(act, "type"), Some("button" | "reset")) => self.submit(sink, act),
            ("a", _) => { let g = |n: &str| self.doc.tree.attr(act, n).map(String::from); let r = Request::OpenLink { href: g("href").unwrap_or_default(), target: g("target").unwrap_or_default(), download: g("download") }; self.requests.push(r) }
            ("label", _) => {
                let c = self.labelled(act);
                // A click on the control inside its label is the control's own.
                if c.some() && !self.doc.tree.contains(c, target) {
                    if user { self.focus_node(sink.as_deref_mut().map(|s| s as &mut dyn Sink), c, By::Pointer, true) }
                    self.click_node(sink, c, user, 1)
                }
            }
            _ => {}
        }
    }
    fn labelled(&self, l: Id) -> Id {
        match self.doc.tree.attr(l, "for") { Some(f) => self.doc.by_id(f), None => selector::first_match(&self.doc.tree, l, &mut |x| matches!(self.doc.tree.tag(x), "input" | "select" | "textarea" | "button")) }
    }
    fn form_of(&self, id: Id) -> Id { self.doc.tree.ancestors(id).find(|x| self.doc.tree.tag(*x) == "form").unwrap_or(Id::NONE) }
    /// Enter in a field: a click on the form's default button.
    fn implicit_submit(&mut self, sink: &mut dyn Sink, id: Id) {
        let f = self.form_of(id);
        if f.is_none() { return }
        let b = selector::first_match(&self.doc.tree, f, &mut |x| { let ty = self.doc.tree.attr(x, "type"); match self.doc.tree.tag(x) { "button" => !matches!(ty, Some("button" | "reset")), "input" => ty == Some("submit"), _ => false } });
        if b.some() { self.click_node(Some(sink), b, true, 0) } else { self.submit(Some(sink), id) }
    }
    fn submit(&mut self, mut sink: Option<&mut dyn Sink>, by: Id) {
        let f = self.form_of(by);
        if f.is_none() { return }
        let e = Event { cancelable: true, ..Event::new(ety::SUBMIT, Obj::Node(f), self.now) };
        if self.fire(sink.as_deref_mut().map(|s| s as &mut dyn Sink), e) & ret::PREVENT_DEFAULT != 0 { return }
        if self.doc.tree.attr(f, "method").is_some_and(|m| m.eq_ignore_ascii_case("dialog")) {
            let d = self.doc.tree.ancestors(f).find(|x| self.doc.tree.tag(*x) == "dialog").unwrap_or(Id::NONE);
            self.close_dialog(sink, d)
        }
    }

    // --- dialogs ----------------------------------------------------------------------------------------------------------------

    pub(crate) fn show_dialog(&mut self, sink: Option<&mut dyn Sink>, id: Id, modal: bool) {
        if self.doc.tree.tag(id.some_or(Id::BODY)) != "dialog" || !self.doc.tree[id].connected || self.doc.tree.attr(id, "open").is_some() { return }
        self.doc.attr(id, "open", Some(""));
        if modal {
            self.doc.show_modal(id);
        }
        let f = self.doc.tree.focus;
        self.input.before.insert(id, f);
        self.restyle();
        let auto = Atom::new("autofocus");
        let mut to = selector::first_match(&self.doc.tree, id, &mut |x| self.doc.tree.element(x).unwrap().attr_atom(auto).is_some() && self.focusable(x));
        if to.is_none() { to = selector::first_match(&self.doc.tree, id, &mut |x| self.focusable(x)) }
        if to.is_none() && modal { to = id }
        if to.some() { let v = self.edit_kind(to).is_some() || !self.input.last_mouse || self.input.had_key; self.move_focus(sink, to, v) }
        else if modal { self.move_focus(sink, Id::NONE, false) }
    }
    pub(crate) fn close_dialog(&mut self, mut sink: Option<&mut dyn Sink>, id: Id) {
        if self.doc.tree.tag(id.some_or(Id::BODY)) != "dialog" || self.doc.tree.attr(id, "open").is_none() { return }
        self.doc.attr(id, "open", None);
        self.doc.end_modal(id);
        let before = self.input.before.remove(&id).unwrap_or(Id::NONE);
        self.restyle();
        if before.some() && self.focusable(before) { let v = self.edit_kind(before).is_some() || !self.input.last_mouse || self.input.had_key; self.move_focus(sink.as_deref_mut().map(|s| s as &mut dyn Sink), before, v) }
        else if self.doc.tree.focus.some() && self.doc.tree.contains(id, self.doc.tree.focus) { self.move_focus(sink.as_deref_mut().map(|s| s as &mut dyn Sink), Id::NONE, false) }
        self.fire(sink, Event::quiet(ety::CLOSE, Obj::Node(id), self.now));
    }
    /// Escape or Back: asks the topmost modal dialog to close. `false`: there is none.
    pub fn cancel_dialog(&mut self, sink: &mut dyn Sink) -> bool {
        let Some(&d) = self.doc.tree.top_layer.last() else { return false };
        let e = Event { cancelable: true, ..Event::quiet(ety::CANCEL, Obj::Node(d), self.now) };
        if self.fire(Some(sink), e) & ret::PREVENT_DEFAULT == 0 && self.doc.tree[d].live { self.close_dialog(Some(sink), d) }
        true
    }

    // --- form controls ------------------------------------------------------------------------------------------------------------

    /// `true` when the user's value is another one; sends `input`.
    fn user_value(&mut self, sink: &mut dyn Sink, id: Id, v: &str) -> bool {
        if !self.doc.set_value(id, v, true) { return false }
        self.fire(Some(sink), Event::new(ety::INPUT, Obj::Node(id), self.now));
        true
    }
    fn range_at(&self, id: Id) -> Option<Id> { let e = self.doc.tree.element(id)?; (e.form.as_ref()?.ty == InputType::Range && !selector::is_disabled(&self.doc.tree, id, e)).then_some(id) }
    /// Side of the thumb of a range input: UA default, or what the app's `::-webkit-slider-thumb` rules say.
    pub(crate) fn thumb(&self, _id: Id) -> f64 { 16.0 }
    fn start_slide(&mut self, sink: &mut dyn Sink, id: Id, x: f64, pointer: i32) {
        let before = self.doc.tree.element(id).unwrap().form.as_ref().unwrap().value.clone();
        self.input.slider = Some((id, pointer, before.clone()));
        // A press on the thumb itself does not move it.
        if let (Some((l, track, thumb)), Ok(v)) = (self.track(id, x), before.parse::<f64>()) {
            let (min, max, _) = self.doc.limits(id);
            let at = if max > min { (v - min) / (max - min) * track } else { 0.0 };
            if (at..at + thumb).contains(&l) { return }
        }
        self.slide(sink, id, x)
    }
    /// Position in the track, its free length and the thumb's width.
    fn track(&self, id: Id, x: f64) -> Option<(f64, f64, f64)> {
        let g = *self.layout.geom(id)?;
        let r = self.space().rect(id)?;
        let thumb = self.thumb(id);
        let left = (g.border.left + g.padding.left) as f64;
        let w = (g.w - g.border.left - g.border.right - g.padding.left - g.padding.right) as f64;
        Some((x - r[0] - left, (w - thumb).max(1.0), thumb))
    }
    fn slide(&mut self, sink: &mut dyn Sink, id: Id, x: f64) {
        self.layout_now();
        let Some((l, track, thumb)) = self.track(id, x) else { return };
        let (min, max, _) = self.doc.limits(id);
        let v = min + ((l - thumb / 2.0) / track).clamp(0.0, 1.0) * (max - min);
        self.user_value(sink, id, &ihn_core::jsfmt::num(v));
    }
    fn end_slide(&mut self, sink: &mut dyn Sink, pointer: i32) {
        if self.input.slider.as_ref().is_none_or(|s| s.1 != pointer) { return }
        let (id, _, before) = self.input.slider.take().unwrap();
        if self.doc.tree.element(id).and_then(|e| e.form.as_ref()).is_some_and(|f| f.value != before) { self.fire(Some(sink), Event::new(ety::CHANGE, Obj::Node(id), self.now)); }
    }
    fn open_select(&mut self, id: Id) {
        let Some(f) = self.doc.tree.element(id).and_then(|e| e.form.as_ref()) else { return };
        if self.requests.iter().any(|r| matches!(r, Request::Select { key, .. } if *key == id.0)) { return }
        let options = self.doc.tree.options(id).iter().map(|o| (self.doc.tree.label(*o), self.doc.tree.attr(*o, "disabled").is_some())).collect();
        let r = Request::Select { key: id.0, rect: self.space().rect(id).unwrap_or_default(), options, selected: f.selected };
        self.requests.push(r)
    }
    /// The user chose an option (the answer to [`Request::Select`]).
    pub fn select_option(&mut self, sink: &mut dyn Sink, key: u32, index: i32) {
        let id = self.keyed(key);
        let Some(o) = self.doc.tree.options(id).get(index.max(-1) as usize).copied() else { return };
        if index < 0 || self.doc.tree.attr(o, "disabled").is_some() { return }
        let v = self.doc.option_value(o);
        let Some(f) = self.doc.form(id) else { return };
        if f.selected == index { return }
        (f.selected, f.value, f.dirty_value) = (index, v, true);
        self.doc.tree.mark(id, dirty::PAINT);
        for k in [ety::INPUT, ety::CHANGE] { self.fire(Some(sink), Event::new(k, Obj::Node(id), self.now)); }
    }
    /// The user chose files: `obj` is the object handle of the list.
    pub fn files_chosen(&mut self, sink: &mut dyn Sink, key: u32, obj: u32) {
        let id = self.keyed(key);
        if self.doc.form(id).is_none() { return }
        for k in [ety::INPUT, ety::CHANGE] { let e = Event { obj, ..Event::new(k, Obj::Node(id), self.now) }; self.fire(Some(sink), e); }
    }
    fn keyed(&self, key: u32) -> Id { if (key as usize) < self.doc.tree.len() && self.doc.tree[Id(key)].live { Id(key) } else { Id::BODY } }
    /// `paste`, `copy`, `cut`, `drop`, `dragover`… with a data object of the platform. Pastes go to the focused element,
    /// drags to the element at the point. Returns the result bits (1: the app took it).
    pub fn transfer(&mut self, sink: &mut dyn Sink, ty: u8, x: f64, y: f64, obj: u32, files: bool) -> u32 {
        self.pump(sink);
        let target = if matches!(ty, ety::PASTE | ety::COPY | ety::CUT) { self.doc.tree.focus.some_or(Id::BODY) } else { self.hit(x, y).some_or(Id::BODY) };
        let e = Event { x, y, obj, files, cancelable: true, ..Event::new(ty, Obj::Node(target), self.now) };
        self.fire(Some(sink), e)
    }

    /// The native editor changed the text or the selection of field `key` (UTF-16 positions). `action`: 0 change, 1 the
    /// editor's action key (Enter), 2 the editor closed.
    pub fn text_edit(&mut self, sink: &mut dyn Sink, key: u32, value: &str, sel: (usize, usize), action: u8) {
        self.pump(sink);
        let id = self.keyed(key);
        if self.edit_kind(id).is_none() { return }
        let byte = |u: usize| { let mut n = 0; value.char_indices().find(|(_, c)| { let h = n >= u; n += c.len_utf16(); h }).map_or(value.len(), |x| x.0) };
        let sel = (byte(sel.0), byte(sel.1));
        if self.doc.tree.element(id).is_some_and(|e| e.form.is_some()) {
            if self.doc.form(id).is_some_and(|f| f.value != value) {
                self.doc.form(id).unwrap().edited = true;
                self.user_value(sink, id, value);
            }
            if let Some(f) = self.doc.form(id) { if f.value.len() >= sel.1.max(sel.0) { f.sel = sel } }
        } else {
            if self.doc.tree.text_content(id) != value { self.doc.set_text(id, value); self.fire(Some(sink), Event::new(ety::INPUT, Obj::Node(id), self.now)); }
            self.input.title_sel = Some(sel);
        }
        match action {
            1 => { let t = self.now; for down in [true, false] { self.key(sink, down, "Enter", "Enter", 0, false, t); } }
            2 => if self.doc.tree.focus == id { self.move_focus(Some(sink), Id::NONE, false) },
            _ => {}
        }
    }
    pub(crate) fn select_all(&mut self, id: Id) {
        if id.is_none() || self.edit_kind(id).is_none() { return }
        match self.doc.form(id) { Some(f) => { f.sel = (0, f.value.len()); self.doc.tree.mark(id, dirty::PAINT) } None => { let l = self.doc.tree.text_content(id).len(); self.input.title_sel = Some((0, l)) } }
        // `select()` also focuses the field on Chrome for Android only when it is not focused: the app always focuses it.
    }
    fn place_caret(&mut self, id: Id, at: (f64, f64)) {
        if self.edit_kind(id).is_none() || self.doc.form(id).is_none() { return }
        self.layout_now();
        let Some(l) = self.space().local(id, at.0 as f32, at.1 as f32) else { return };
        let i = self.layout.caret(&self.doc.tree, id, l.0, l.1);
        if let Some(f) = self.doc.form(id) { let i = i.min(f.value.len()); f.sel = (i, i) }
    }
}
