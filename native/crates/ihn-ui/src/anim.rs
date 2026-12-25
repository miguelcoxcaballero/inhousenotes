//! CSS transitions, CSS animations and Web Animations on one timeline.
//!
//! The timeline is the time of the last frame. A new animation is *pending* until the next frame, which is its time
//! zero, so work done before that frame never makes it jump. Values are applied by [`Anims::apply`] on top of the
//! cascade's style: transitions first, then CSS animations, then Web Animations, each in order of creation.
use crate::computed::Computed;
use crate::css::props::{longhands, Direction, Fill, Name, Prop, Short, Target};
use crate::css::sheet::{Decl, Keyframe, Registered};
use crate::css::token::{Tok, Unit};
use crate::css::value::{Cur, Easing, Env};
use crate::style::{Styled, Var};
use crate::tree::{Atom, Id};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct AnimId(pub u32);

#[derive(Clone, Copy, PartialEq, Debug)]
enum What { Transition(Prop), TransitionVar(Atom), Css { name: Atom, index: usize }, Web }

#[derive(Clone)]
struct Frame { at: f64, easing: Easing, style: Rc<Styled>, props: Vec<Prop>, vars: Vec<Atom> }

#[derive(Clone, Copy, Debug)]
pub struct Timing { pub delay: f64, pub end_delay: f64, pub duration: f64, pub count: f64, pub direction: Direction, pub fill: Fill, pub easing: Easing }
impl Default for Timing {
    fn default() -> Timing { Timing { delay: 0.0, end_delay: 0.0, duration: 0.0, count: 1.0, direction: Direction::Normal, fill: Fill::None, easing: Easing::Linear } }
}
impl Timing {
    fn active(&self) -> f64 { if self.duration == 0.0 || self.count == 0.0 { 0.0 } else { self.duration * self.count } }
    pub fn end(&self) -> f64 { (self.delay + self.active() + self.end_delay).max(0.0) }
    /// Progress of the effect at local time `t`; `None`: no effect. Follows Web Animations §4.8–4.10.
    fn progress(&self, t: f64, rate: f64) -> Option<f64> {
        let active = self.active();
        let before = t < self.delay.min(self.end()) || (rate < 0.0 && t == self.delay.min(self.end()));
        let after = !before && (t > (self.delay + active).min(self.end()) || (rate >= 0.0 && t == (self.delay + active).min(self.end())));
        let at = if before { if !matches!(self.fill, Fill::Backwards | Fill::Both) { return None } (t - self.delay).max(0.0).min(0.0) }
            else if after { if !matches!(self.fill, Fill::Forwards | Fill::Both) { return None } active }
            else { t - self.delay };
        let overall = if self.duration == 0.0 { if before { 0.0 } else { self.count } } else { at / self.duration };
        let mut simple = if overall.is_infinite() { 0.0 } else { overall % 1.0 };
        if simple == 0.0 && after && (active != 0.0 || self.duration == 0.0) && self.count != 0.0 { simple = 1.0 }
        let iteration = if after && self.count.is_infinite() { f64::INFINITY } else if simple == 1.0 { overall.floor() - 1.0 } else { overall.floor() };
        let forward = match self.direction { Direction::Normal => true, Direction::Reverse => false, Direction::Alternate => iteration % 2.0 == 0.0, Direction::AlternateReverse => iteration % 2.0 != 0.0 };
        let directed = if forward { simple } else { 1.0 - simple };
        Some(self.easing.at(directed, before != !forward && before))
    }
}

struct Anim {
    id: AnimId,
    node: Id,
    what: What,
    frames: Vec<Frame>,
    timing: Timing,
    /// Timeline time at which the current time is 0; `None` while held or pending.
    start: Option<f64>,
    /// The current time while held (paused, finished) or pending.
    hold: Option<f64>,
    rate: f64,
    pending: bool,
    /// The finish event was sent for this finished state.
    done: bool,
    cancelled: bool,
    /// Held by `ihn-app` (Web Animations only).
    handle: bool,
    // Transitions.
    adjusted: Option<Rc<Styled>>,
    factor: f64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum EventKind { TransitionEnd, AnimationEnd, Finish, Ready }
#[derive(Clone, PartialEq, Debug)]
pub struct AnimEvent { pub kind: EventKind, pub node: Id, pub anim: AnimId, /** Property or animation name. */ pub name: &'static str }

#[derive(Default)]
pub struct Anims {
    list: Vec<Anim>,
    /// Number of entries of `list` per node.
    nodes: crate::hash::Map<Id, u32>,
    events: Vec<AnimEvent>,
    next: u32,
    now: f64,
}

impl Anim {
    fn current(&self, now: f64) -> Option<f64> {
        if self.cancelled { return None }
        if let Some(h) = self.hold { return Some(h) }
        Some((now - self.start?) * self.rate)
    }
    fn finished(&self, now: f64) -> bool {
        !self.pending && self.current(now).is_some_and(|t| if self.rate >= 0.0 { t >= self.timing.end() } else { t <= 0.0 })
    }
    fn progress(&self, now: f64) -> Option<f64> { self.timing.progress(self.current(now)?, self.rate) }
    /// Writes the values at `now` onto `c`. `under`: the style below this animation.
    fn paint(&self, now: f64, c: &mut Computed) {
        let Some(p) = self.progress(now) else { return };
        for (i, f) in self.frames.iter().enumerate() {
            for prop in &f.props {
                if self.frames[..i].iter().any(|g| g.props.contains(prop)) { continue }
                let (from, to, at) = self.span(p, |f| f.props.contains(prop));
                let under = c.clone();
                let a = from.map_or(&under, |f| &*f.style.c);
                let b = to.map_or(&under, |f| &*f.style.c);
                if !prop.lerp(a, b, at, c) { prop.copy(if at < 0.5 { a } else { b }, c) }
            }
        }
    }
    /// The key frames around progress `p` among those `f` accepts (`None`: the underlying value) and the eased
    /// position between them.
    fn span(&self, p: f64, f: impl Fn(&Frame) -> bool) -> (Option<&Frame>, Option<&Frame>, f64) {
        let mut from: Option<&Frame> = None;
        let mut to: Option<&Frame> = None;
        let list: Vec<&Frame> = self.frames.iter().filter(|x| f(x)).collect();
        let (first, last) = (list[0], list[list.len() - 1]);
        if p < 0.0 && first.at == 0.0 {
            from = Some(first);
            to = list.iter().find(|x| x.at > 0.0).copied();
        } else if p >= 1.0 && last.at == 1.0 {
            to = Some(last);
            from = list.iter().rev().find(|x| x.at < 1.0).copied();
        } else {
            for x in &list { if x.at <= p { from = Some(x) } else if to.is_none() { to = Some(x) } }
        }
        let (a, b) = (from.map_or(0.0, |f| f.at), to.map_or(1.0, |f| f.at));
        let easing = from.map_or_else(|| if matches!(self.what, What::Css { .. }) { first.easing } else { Easing::Linear }, |f| f.easing);
        let local = if b == a { 1.0 } else { (p - a) / (b - a) };
        (from, to, easing.at(local, false))
    }
}

impl Anims {
    pub fn has(&self, id: Id) -> bool { self.nodes.contains_key(&id) }
    fn of(&self, id: Id) -> impl Iterator<Item = &Anim> { self.list.iter().filter(move |a| a.node == id) }
    fn at(&mut self, a: AnimId) -> Option<&mut Anim> { self.list.iter_mut().find(|x| x.id == a) }
    fn add(&mut self, node: Id, what: What, frames: Vec<Frame>, timing: Timing) -> AnimId {
        self.next += 1;
        let id = AnimId(self.next);
        self.list.push(Anim { id, node, what, frames, timing, start: None, hold: Some(0.0), rate: 1.0, pending: true, done: false, cancelled: false, handle: false, adjusted: None, factor: 1.0 });
        *self.nodes.entry(node).or_default() += 1;
        id
    }
    fn retain(&mut self, mut keep: impl FnMut(&Anim) -> bool) {
        let nodes = &mut self.nodes;
        self.list.retain(|a| {
            let k = keep(a);
            if !k { if let Some(n) = nodes.get_mut(&a.node) { *n -= 1; if *n == 0 { nodes.remove(&a.node); } } }
            k
        });
    }
    /// The element lost its box: its transitions and CSS animations are cancelled.
    pub fn drop_css(&mut self, id: Id) { if self.has(id) { self.retain(|a| a.node != id || matches!(a.what, What::Web)) } }
    /// The node is gone.
    pub fn forget(&mut self, id: Id) { if self.has(id) { self.retain(|a| a.node != id) } }

    // --- values ---------------------------------------------------------------------------------------------------

    /// `base` with the animations of `id` applied.
    pub fn apply(&self, id: Id, base: &Rc<Styled>) -> Rc<Styled> {
        if !self.has(id) { return base.clone() }
        let mut c = (*base.c).clone();
        for pass in 0..3 {
            for a in self.of(id) {
                let k = match a.what { What::Transition(_) | What::TransitionVar(_) => 0, What::Css { .. } => 1, What::Web => 2 };
                if k == pass { a.paint(self.now, &mut c) }
            }
        }
        if c == *base.c { return base.clone() }
        Rc::new(Styled { c: Rc::new(c), ..(**base).clone() })
    }
    /// The animated custom properties of `id`.
    pub fn vars(&self, id: Id) -> Vec<(Atom, Var)> {
        let mut out: Vec<(Atom, Var)> = vec![];
        if !self.has(id) { return out }
        for a in self.of(id) {
            let Some(p) = a.progress(self.now) else { continue };
            let mut names: Vec<Atom> = a.frames.iter().flat_map(|f| f.vars.iter().copied()).collect();
            names.dedup();
            for n in names {
                let (from, to, at) = a.span(p, |f| f.vars.contains(&n));
                let val = |f: Option<&Frame>| f.and_then(|f| f.style.vars.get(n).cloned());
                let v = match (val(from), val(to)) {
                    (Some(a), Some(b)) => mix_var(&a, &b, at).or(Some(if at < 0.5 { a } else { b })),
                    (a, b) => if at < 0.5 { a } else { b },
                };
                if let Some(v) = v { out.retain(|x| x.0 != n); out.push((n, v)) }
            }
        }
        out
    }

    // --- transitions ----------------------------------------------------------------------------------------------

    /// The cascade changed the style of `id` from `old` to `new`: starts, retargets and cancels transitions.
    pub fn transitions(&mut self, id: Id, old: &Rc<Styled>, new: &Rc<Styled>, registered: &[Registered]) {
        let m = new.x.motion.as_deref();
        let current = self.apply(id, old);
        // The last entry that names a property decides.
        let mut wanted: Vec<(Prop, usize)> = vec![];
        let mut vars: Vec<(Atom, usize)> = vec![];
        if let Some(m) = m {
            for (i, t) in m.targets.iter().enumerate() {
                let (d, w) = (m.durations[i % m.durations.len()], m.delays[i % m.delays.len()]);
                let live = d.max(0.0) + w > 0.0;
                let mut set = |p: Prop| { wanted.retain(|x| x.0 != p); if live && p.animatable() { wanted.push((p, i)) } };
                match t {
                    Target::All => { if live || self.has(id) { Prop::ALL.iter().for_each(|p| set(*p)) } if live { vars.extend(registered.iter().map(|r| (r.name, i))) } }
                    Target::Prop(p) => set(*p),
                    Target::Group(Short::Background) => set(Prop::BackgroundColor),
                    Target::Group(s) => longhands(s.to_owned()).iter().for_each(|p| set(*p)),
                    Target::Custom(n) => if live && registered.iter().any(|r| r.name == *n) { vars.push((*n, i)) },
                    Target::Other => {}
                }
            }
        }
        if self.has(id) {
            // No longer listed, or listed without a duration: the value jumps.
            self.retain(|a| a.node != id || match a.what {
                What::Transition(p) => wanted.iter().any(|w| w.0 == p) || p.same(&a.frames[1].style.c, &new.c), What::TransitionVar(n) => vars.iter().any(|w| w.0 == n), _ => true,
            });
        }
        let Some(m) = m else { return };
        let mut probe = Computed::default();
        for (p, i) in wanted {
            let running = self.list.iter().position(|a| a.node == id && a.what == What::Transition(p));
            if running.is_none() && p.same(&old.c, &new.c) { continue }
            let (mut from, mut adjusted, mut factor) = (old.clone(), old.clone(), 1.0);
            if let Some(r) = running {
                let a = &self.list[r];
                if p.same(&a.frames[1].style.c, &new.c) { continue }
                from = current.clone();
                adjusted = from.clone();
                let reversed = a.adjusted.as_ref().is_some_and(|s| p.same(&s.c, &new.c));
                if reversed {
                    let done = a.progress(self.now).unwrap_or(0.0);
                    factor = (done * a.factor + 1.0 - a.factor).abs().clamp(0.0, 1.0);
                    adjusted = a.frames[1].style.clone();
                }
                let gone = a.id;
                self.retain(|a| a.id != gone);
                if p.same(&from.c, &new.c) { continue }
            }
            if !p.lerp(&from.c, &new.c, 0.5, &mut probe) { continue }
            let g = |v: &[f64]| v[i % v.len()];
            let (duration, delay) = (g(&m.durations).max(0.0) * factor, g(&m.delays));
            let timing = Timing { duration, delay: if delay < 0.0 { delay * factor } else { delay }, fill: Fill::Backwards, easing: m.easings[i % m.easings.len()], ..Default::default() };
            let frame = |at, style: &Rc<Styled>| Frame { at, easing: Easing::Linear, style: style.clone(), props: vec![p], vars: vec![] };
            let t = self.add(id, What::Transition(p), vec![frame(0.0, &from), frame(1.0, new)], timing);
            let a = self.at(t).unwrap();
            a.adjusted = Some(adjusted);
            a.factor = factor;
        }
        for (n, i) in vars {
            let (a, b) = (old.vars.get(n), new.vars.get(n));
            if a == b || a.is_none() || b.is_none() || self.list.iter().any(|x| x.node == id && x.what == What::TransitionVar(n)) || mix_var(a.unwrap(), b.unwrap(), 0.5).is_none() { continue }
            let g = |v: &[f64]| v[i % v.len()];
            let timing = Timing { duration: g(&m.durations), delay: g(&m.delays), fill: Fill::Backwards, easing: m.easings[i % m.easings.len()], ..Default::default() };
            let frame = |at, style: &Rc<Styled>| Frame { at, easing: Easing::Linear, style: style.clone(), props: vec![], vars: vec![n] };
            self.add(id, What::TransitionVar(n), vec![frame(0.0, old), frame(1.0, new)], timing);
        }
    }

    // --- CSS animations -------------------------------------------------------------------------------------------

    /// Matches the running CSS animations of `id` with `animation-*`. Returns those that need their key frames.
    pub fn css_animations(&mut self, id: Id, style: &Styled, rules: &HashMap<Atom, Rc<[Keyframe]>>) -> Vec<(AnimId, Rc<[Keyframe]>)> {
        let m = style.x.motion.as_deref();
        let names: Vec<(usize, Atom)> = m.map_or(vec![], |m| m.names.iter().enumerate().filter_map(|(i, n)| Some((i, (*n)?))).filter(|(_, n)| rules.contains_key(n)).collect());
        if self.has(id) { self.retain(|a| a.node != id || match a.what { What::Css { name, .. } => names.iter().any(|n| n.1 == name), _ => true }) }
        let mut out = vec![];
        let Some(m) = m else { return out };
        let now = self.now;
        for (i, name) in names {
            let timing = Timing {
                delay: m.a_delays[i % m.a_delays.len()], duration: m.a_durations[i % m.a_durations.len()].max(0.0), count: m.counts[i % m.counts.len()], direction: m.directions[i % m.directions.len()],
                fill: m.fills[i % m.fills.len()], ..Default::default()
            };
            let paused = m.paused[i % m.paused.len()];
            let running = self.list.iter_mut().find(|a| a.node == id && matches!(a.what, What::Css { name: n, .. } if n == name));
            let a = match running {
                Some(a) => { a.timing = timing; a.what = What::Css { name, index: i }; a }
                None => {
                    let a = self.add(id, What::Css { name, index: i }, vec![], timing);
                    out.push((a, rules[&name].clone()));
                    self.at(a).unwrap()
                }
            };
            if paused && (a.start.is_some() || a.pending) { a.hold = a.current(now); a.start = None; a.pending = false }
            else if !paused && a.start.is_none() && !a.pending { a.pending = true }
        }
        out
    }
    /// The computed key frames of a CSS animation; the default easing is the element's `animation-timing-function`.
    pub fn set_keyframes(&mut self, a: AnimId, style: &Styled, frames: Vec<(f64, Option<Easing>, Rc<Styled>, Rc<[Decl]>)>) {
        let Some(a) = self.at(a) else { return };
        let What::Css { index, .. } = a.what else { return };
        let easing = style.x.motion.as_ref().map_or(Easing::EASE, |m| m.a_easings[index % m.a_easings.len()]);
        a.frames = frames.into_iter().map(|(at, e, style, d)| frame(at, e.unwrap_or(easing), style, &d)).collect();
        a.frames.retain(|f| !f.props.is_empty() || !f.vars.is_empty());
    }

    // --- Web Animations -------------------------------------------------------------------------------------------

    pub fn animate(&mut self, node: Id, timing: Timing) -> AnimId {
        let a = self.add(node, What::Web, vec![], timing);
        self.at(a).unwrap().handle = true;
        a
    }
    pub fn set_web_keyframes(&mut self, a: AnimId, frames: Vec<(f64, Easing, Rc<Styled>, Vec<Decl>)>) {
        if let Some(a) = self.at(a) { a.frames = frames.into_iter().map(|(at, e, s, d)| frame(at, e, s, &d)).collect() }
    }
    pub fn node(&self, a: AnimId) -> Id { self.list.iter().find(|x| x.id == a).map_or(Id::NONE, |a| a.node) }
    pub fn current_time(&self, a: AnimId) -> f64 { self.list.iter().find(|x| x.id == a).and_then(|a| a.current(self.now)).unwrap_or(0.0) }
    pub fn cancel(&mut self, a: AnimId) {
        self.events.retain(|e| e.anim != a);
        if let Some(a) = self.at(a) { a.cancelled = true; a.start = None; a.hold = None; a.pending = false }
    }
    pub fn finish(&mut self, id: AnimId) {
        let now = self.now;
        let Some(a) = self.at(id) else { return };
        if a.rate == 0.0 || (a.rate > 0.0 && a.timing.end().is_infinite()) { return }
        let t = if a.rate > 0.0 { a.timing.end() } else { 0.0 };
        let ready = a.pending;
        a.cancelled = false;
        a.pending = false;
        a.hold = Some(t);
        a.start = Some(now - t / a.rate);
        if ready { self.ready(id) }
        self.finished();
    }
    pub fn play(&mut self, id: AnimId) {
        let now = self.now;
        let Some(a) = self.at(id) else { return };
        let end = a.timing.end();
        let t = a.current(now);
        a.cancelled = false;
        a.done = false;
        let t = if a.rate >= 0.0 { t.filter(|t| (0.0..end).contains(t)).unwrap_or(0.0) } else { t.filter(|t| *t > 0.0 && *t <= end).unwrap_or(end) };
        a.hold = Some(t);
        a.start = None;
        a.pending = true;
    }
    pub fn pause(&mut self, id: AnimId) {
        let now = self.now;
        let Some(a) = self.at(id) else { return };
        a.hold = Some(a.current(now).unwrap_or(0.0));
        a.start = None;
        a.cancelled = false;
        if std::mem::take(&mut a.pending) { self.ready(id) }
    }
    pub fn reverse(&mut self, id: AnimId) {
        let now = self.now;
        let Some(a) = self.at(id) else { return };
        // `host/dom.js`: at time zero the animation ends at once instead of rewinding from the far end.
        if a.current(now).is_some_and(|t| t > 0.0) {
            let t = a.current(now);
            a.rate = -a.rate;
            a.hold = t;
            a.start = None;
            self.play(id)
        } else {
            a.rate = -1.0;
            self.finish(id)
        }
    }
    /// `a.startTime = with.startTime`.
    pub fn join(&mut self, id: AnimId, with: AnimId) {
        let start = self.list.iter().find(|x| x.id == with).and_then(|w| w.start);
        let now = self.now;
        let Some(a) = self.at(id) else { return };
        a.cancelled = false;
        match start {
            Some(s) => { a.start = Some(s); a.hold = None }
            None => { a.hold = a.current(now); a.start = None }
        }
        if std::mem::take(&mut a.pending) { self.ready(id) }
    }
    pub fn release(&mut self, id: AnimId) { if let Some(a) = self.at(id) { a.handle = false } }
    fn ready(&mut self, id: AnimId) {
        let node = self.node(id);
        self.events.push(AnimEvent { kind: EventKind::Ready, node, anim: id, name: "" })
    }

    // --- frames ---------------------------------------------------------------------------------------------------

    /// Moves the timeline to `now`; returns the nodes whose values may differ and whether custom properties do.
    pub fn tick(&mut self, now: f64) -> Vec<(Id, bool)> {
        self.now = now;
        let mut nodes: Vec<(Id, bool)> = vec![];
        let mut ready = vec![];
        for a in &mut self.list {
            let moving = a.pending || (a.start.is_some() && a.hold.is_none());
            if a.pending {
                a.pending = false;
                a.start = Some(now - a.hold.take().unwrap_or(0.0) / a.rate);
                if a.what == What::Web { ready.push(a.id) }
            }
            if moving || a.cancelled {
                let vars = a.frames.iter().any(|f| !f.vars.is_empty());
                match nodes.iter_mut().find(|n| n.0 == a.node) { Some(n) => n.1 |= vars, None => nodes.push((a.node, vars)) }
            }
        }
        for a in ready { self.ready(a) }
        self.finished();
        // Finished transitions, cancelled animations and Web Animations nobody can reach have no further effect.
        let t = self.now;
        self.retain(|a| match a.what {
            What::Transition(_) | What::TransitionVar(_) => !a.done,
            What::Css { .. } => true,
            What::Web => a.handle || !(a.cancelled || (a.done && a.progress(t).is_none())),
        });
        nodes
    }
    fn finished(&mut self) {
        let now = self.now;
        for a in &mut self.list {
            if !a.finished(now) { if !a.pending { a.done = false } continue }
            if a.done { continue }
            a.done = true;
            a.hold = Some(if a.rate >= 0.0 { a.timing.end() } else { 0.0 });
            let (kind, name) = match a.what {
                What::Transition(p) => (EventKind::TransitionEnd, p.css()), What::TransitionVar(n) => (EventKind::TransitionEnd, n.as_str()),
                What::Css { name, .. } => (EventKind::AnimationEnd, name.as_str()), What::Web => (EventKind::Finish, ""),
            };
            self.events.push(AnimEvent { kind, node: a.node, anim: a.id, name });
        }
    }
    pub fn take_events(&mut self) -> Vec<AnimEvent> { std::mem::take(&mut self.events) }
    /// Something moves at the next frame.
    pub fn moving(&self) -> bool {
        !self.events.is_empty() || self.list.iter().any(|a| a.pending || (a.cancelled && a.what == What::Web && !a.handle) || (a.start.is_some() && a.hold.is_none() && !self.waiting(a)))
    }
    fn waiting(&self, a: &Anim) -> bool { a.current(self.now).is_some_and(|t| a.rate > 0.0 && t < a.timing.delay - 1e-6) }
    /// The earliest end of a delay (timeline time), when nothing else moves.
    pub fn deadline(&self) -> Option<f64> {
        self.list.iter().filter(|a| a.start.is_some() && a.hold.is_none() && self.waiting(a)).map(|a| a.start.unwrap() + a.timing.delay / a.rate).reduce(f64::min)
    }
    /// Cancelled or changed since the last tick: `id` must be applied again.
    pub fn count(&self) -> usize { self.list.len() }
}

fn frame(at: f64, easing: Easing, style: Rc<Styled>, d: &[Decl]) -> Frame {
    let (mut props, mut vars) = (vec![], vec![]);
    for d in d {
        match d.name {
            Name::Long(p) => props.push(p), Name::Custom(n) => vars.push(n),
            Name::Short(s) => { props.extend_from_slice(longhands(s)); if matches!(s, Short::BackgroundPosition | Short::BackgroundSize) { props.push(Prop::BackgroundImage) } }
            _ => {}
        }
    }
    props.dedup();
    Frame { at, easing, style, props, vars }
}
/// Between two values of a registered custom property: angles and numbers.
fn mix_var(a: &Var, b: &Var, t: f64) -> Option<Var> {
    let env = Env::default();
    let deg = |v: &Var| { let mut c = Cur::new(&v.toks, &env); c.deg().filter(|_| c.done()) };
    let num = |v: &Var| { let mut c = Cur::new(&v.toks, &env); c.num().filter(|_| c.done()) };
    let (tok, raw) = if let (Some(x), Some(y)) = (deg(a), deg(b)) { let v = x + (y - x) * t; (Tok::Dim(v, Unit::Deg), format!("{v}deg")) }
        else { let (x, y) = (num(a)?, num(b)?); let v = x + (y - x) * t; (Tok::Num(v), v.to_string()) };
    Some(Var { toks: vec![tok].into(), raw: raw.into() })
}
