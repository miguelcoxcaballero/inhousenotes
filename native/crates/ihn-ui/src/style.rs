//! The cascade: rule index, matching, custom properties, inheritance and invalidation.
//!
//! Like a browser, elements under `display: none` have no style until someone asks ([`Styler::on_demand`]). A change
//! marks nodes through the features its selectors mention ([`Styler::invalidate`]); [`Styler::flush`] then visits only
//! marked nodes and, when an inherited value changed, their descendants.
use crate::anim::Anims;
use crate::computed::{Computed, Content, Display};
use crate::css::props::{self, Extra, Name, Work};
use crate::css::selector::{self, Comb, Compound, Complex, Pc, Target};
use crate::css::sheet::{Decl, Diagnostic, Rule, Sheets};
use crate::css::token::{Tok, Unit};
use crate::css::value::Env;
use crate::tree::{dirty, Atom, Id, Kind, Media, Pseudo, Tree, Viewport};
use crate::hash::Map;
use std::collections::HashMap;
use std::rc::Rc;

/// `Node::restyle` bits.
pub mod need {
    /// Match again.
    pub const SELF: u8 = 1;
    /// Every descendant too.
    pub const SUBTREE: u8 = 2;
    /// Something below needs work.
    pub const CHILD: u8 = 4;
    /// Same rules, other inputs (an animated custom property, a container width).
    pub const AGAIN: u8 = 8;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Var { pub toks: Rc<[Tok]>, pub raw: Rc<str> }
/// Custom properties: what the element sets, over what it inherits.
#[derive(Default)]
pub struct Vars { own: Vec<(Atom, Option<Var>)>, parent: Option<Rc<Vars>> }
impl Vars {
    pub fn get(&self, n: Atom) -> Option<&Var> {
        let mut v = self;
        loop {
            if let Some(x) = v.own.iter().find(|x| x.0 == n) { return x.1.as_ref() }
            v = v.parent.as_deref()?;
        }
    }
}

/// The style of one element or pseudo element.
#[derive(Clone)]
pub struct Styled {
    pub c: Rc<Computed>,
    pub x: Rc<Extra>,
    pub vars: Rc<Vars>,
    /// Reads non-inherited values of its parent (`background: inherit`).
    pub(crate) inherits: bool,
}
impl Styled {
    pub fn initial() -> Rc<Styled> { Rc::new(Styled { c: Rc::new(Computed::default()), x: Rc::new(Extra { list_type: 1, ..Default::default() }), vars: Rc::default(), inherits: false }) }
}

#[derive(Default, Clone)]
struct Slot {
    /// Without animations.
    base: Option<Rc<Styled>>,
    /// With animations: what children inherit from. The same `Rc` as `base` when nothing runs.
    current: Option<Rc<Styled>>,
    matched: Option<Rc<Matched>>,
    /// A child reads non-inherited values.
    child_inherits: bool,
    /// Width its `cqi` units used.
    cq: Option<f32>,
}
/// Rule indexes in cascade order, per target.
#[derive(Default, PartialEq, Eq, Hash)]
struct Matched { own: Vec<u32>, before: Vec<u32>, after: Vec<u32>, backdrop: Vec<u32>, placeholder: Vec<u32> }

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Feature { Class(Atom), Id(Atom), Attr(Atom), State(u8), Checked, Value, Empty, First, Last, Nth, Sibling }
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Key { Id(Atom), Class(Atom), Tag(Atom), Any }
/// What to match again when a feature of an element changes.
#[derive(Default, Debug, Clone)]
struct Effect { own: bool, below: Vec<Key>, after: Vec<Key>, has: Vec<(Comb, Effect)> }
impl Effect {
    fn add(&mut self, o: &Effect) {
        self.own |= o.own;
        for k in &o.below { if !self.below.contains(k) { self.below.push(*k) } }
        for k in &o.after { if !self.after.contains(k) { self.after.push(*k) } }
        for (c, e) in &o.has { match self.has.iter_mut().find(|h| h.0 == *c) { Some(h) => h.1.add(e), None => self.has.push((*c, e.clone())) } }
    }
}

type CacheKey = (Vec<u32>, *const Styled, u8, u32, Vec<(Atom, Rc<str>)>);

/// Entries per generation of the style cache. The largest screen needs a few hundred: equal siblings share one.
const GENERATION: usize = 768;

pub struct Styler {
    rules: Vec<Rule>,
    /// Sort key of each rule: origin, specificity, order.
    order: Vec<u64>,
    media: Vec<crate::css::sheet::Query>,
    on: Vec<bool>,
    by_id: Map<Atom, Vec<u32>>,
    by_class: Map<Atom, Vec<u32>>,
    by_tag: Map<Atom, Vec<u32>>,
    any: Vec<u32>,
    effects: Map<Feature, Effect>,
    pub(crate) sheets: Sheets,
    slots: Vec<Slot>,
    /// Computed styles, each with its parent: as long as the entry lives, the address in its key stays that parent's.
    cache: Map<CacheKey, (Rc<Styled>, Rc<Styled>)>,
    /// The entries before the last [`GENERATION`]. One that is used again moves to `cache`; the others go when the next
    /// generation is full, so the styles of a screen that was left are not held for ever.
    older: Map<CacheKey, (Rc<Styled>, Rc<Styled>)>,
    pub vp: Viewport,
    pub mq: Media,
    rem: f32,
    root: Rc<Styled>,
    /// Content widths of `container-type` boxes at the last layout.
    pub containers: HashMap<Id, f32>,
    /// Compute under `display: none` too (tests).
    pub everything: bool,
    /// Elements computed since the last reset (tests, statistics).
    pub computed: usize,
}

const PRESENTATION: [&str; 12] = ["fill", "stroke", "stroke-width", "stroke-linecap", "stroke-linejoin", "stroke-dasharray", "stroke-dashoffset", "fill-rule", "opacity", "width", "height", "color"];

struct Walk<'a> { anims: &'a mut Anims }
/// What a node takes from above.
#[derive(Clone)]
struct Above { parent: Rc<Styled>, /** Display of the box parent. */ display: Display, cq: Option<f32> }

impl Styler {
    pub fn new(css: &[&str], vp: Viewport, mq: Media) -> Styler {
        let mut all = vec![include_str!("css/ua.css")];
        let ua = Sheets::new(&all).rules.len();
        all.extend_from_slice(css);
        let mut sheets = Sheets::new(&all);
        let rules = std::mem::take(&mut sheets.rules);
        let media = std::mem::take(&mut sheets.media);
        let order = rules.iter().enumerate().map(|(i, r)| ((i >= ua) as u64) << 60 | (r.sel.spec as u64) << 24 | i as u64).collect();
        let mut s = Styler {
            order, on: vec![], by_id: Map::default(), by_class: Map::default(), by_tag: Map::default(), any: vec![], effects: Map::default(), sheets, slots: vec![],
            cache: Map::default(), older: Map::default(), vp, mq, rem: 16.0, root: Styled::initial(), containers: HashMap::new(), everything: false, computed: 0, media, rules,
        };
        for i in 0..s.rules.len() {
            let c = &s.rules[i].sel.complex.parts[0].1;
            match key(c) {
                Key::Id(a) => s.by_id.entry(a).or_default(), Key::Class(a) => s.by_class.entry(a).or_default(), Key::Tag(a) => s.by_tag.entry(a).or_default(), Key::Any => &mut s.any,
            }.push(i as u32);
            let sel = s.rules[i].sel.complex.clone();
            s.features(&sel);
        }
        s.on = s.media.iter().map(|m| m.matches(&vp, &mq)).collect();
        s
    }
    pub fn diagnostics(&self) -> &[Diagnostic] { &self.sheets.diagnostics }
    pub(crate) fn report(&mut self, d: Diagnostic) { if !self.sheets.diagnostics.contains(&d) { self.sheets.diagnostics.push(d) } }

    // --- invalidation -------------------------------------------------------------------------------------------

    fn features(&mut self, c: &Complex) {
        for i in 0..c.parts.len() {
            let mut e = Effect { own: i == 0, ..Default::default() };
            if i > 0 {
                let k = key(&c.parts[0].1);
                match c.parts[i].0 { Comb::Descendant | Comb::Child => e.below.push(k), Comb::Next | Comb::Later => { e.after.push(k); self.effects.entry(Feature::Sibling).or_default().add(&Effect { after: vec![k], own: i == 1, ..Default::default() }) } }
            }
            self.compound_features(&c.parts[i].1, &e);
        }
    }
    fn compound_features(&mut self, c: &Compound, e: &Effect) {
        let mut on = |f: Feature| self.effects.entry(f).or_default().add(e);
        if let Some(a) = c.id { on(Feature::Id(a)) }
        c.classes.iter().for_each(|a| on(Feature::Class(*a)));
        c.attrs.iter().for_each(|a| on(Feature::Attr(a.0)));
        for p in &c.pseudo {
            match p {
                Pc::State(b) => on(Feature::State(*b)),
                Pc::Disabled | Pc::Enabled => on(Feature::Attr(Atom::new("disabled"))),
                Pc::Checked => on(Feature::Checked),
                Pc::PlaceholderShown => on(Feature::Value),
                Pc::Empty => on(Feature::Empty),
                Pc::First => on(Feature::First),
                Pc::Last => on(Feature::Last),
                Pc::Only => { on(Feature::First); on(Feature::Last) }
                Pc::Nth(..) | Pc::NthLast(..) | Pc::FirstOfType | Pc::LastOfType => on(Feature::Nth),
                Pc::Root | Pc::Scope | Pc::Never => {}
                Pc::Not(_) | Pc::Is(_) | Pc::Has(_) => {}
            }
        }
        for p in &c.pseudo {
            match p {
                Pc::Not(l) | Pc::Is(l) => for x in l {
                    self.compound_features(&x.parts[0].1, e);
                    // An ancestor or sibling inside :not() can change the match of anything below or after it.
                    for part in &x.parts[1..] { self.compound_features(&part.1, &Effect { own: false, below: vec![Key::Any], after: vec![Key::Any], has: vec![] }) }
                },
                Pc::Has(l) => for (comb, x) in l {
                    let up = Effect { has: vec![(*comb, e.clone())], ..Default::default() };
                    for part in &x.parts { self.compound_features(&part.1, &up) }
                    self.effects.entry(Feature::Sibling).or_default().add(&up);
                },
                _ => {}
            }
        }
    }
    fn grow(&mut self, id: Id) { if self.slots.len() <= id.0 as usize { self.slots.resize(id.0 as usize + 1, Slot::default()) } }
    fn styled(&self, id: Id) -> bool { self.slots.get(id.0 as usize).is_some_and(|s| s.base.is_some()) }
    /// Marks a node; a node that has no style is computed when it is reached anyway.
    pub fn need(&self, t: &mut Tree, id: Id, bits: u8) {
        if !self.styled(id) && bits & need::CHILD == 0 && t[id].restyle & need::SELF != 0 { return }
        t[id].restyle |= bits;
        let mut p = t[id].parent;
        while p.some() && t[p].restyle & need::CHILD == 0 { t[p].restyle |= need::CHILD; p = t[p].parent }
    }
    /// `f` of `id` changed.
    pub fn invalidate(&mut self, t: &mut Tree, id: Id, f: Feature) {
        if !t[id].connected { return }
        let Some(e) = self.effects.remove(&f) else { return };
        self.affect(t, id, &e);
        self.effects.insert(f, e);
    }
    fn affect(&self, t: &mut Tree, id: Id, e: &Effect) {
        if e.own && self.styled(id) { self.need(t, id, need::SELF) }
        if !e.below.is_empty() && (self.shown(t, id)) {
            if e.below.contains(&Key::Any) { self.need(t, id, need::SUBTREE) } else { self.below(t, id, &e.below) }
        }
        if !e.after.is_empty() {
            let mut n = selector::next_element(t, id);
            while n.some() {
                if self.styled(n) {
                    if e.after.iter().any(|k| key_matches(t, n, *k)) { self.need(t, n, need::SELF) }
                    if self.shown(t, n) { self.below(t, n, &e.after) }
                }
                n = selector::next_element(t, n);
            }
        }
        for (comb, e) in &e.has {
            match comb {
                Comb::Next => { let p = selector::prev_element(t, id); if p.some() { self.affect(t, p, e) } }
                Comb::Later => { let mut p = selector::prev_element(t, id); while p.some() { self.affect(t, p, e); p = selector::prev_element(t, p) } }
                Comb::Child => { let p = t[id].parent; if p.some() { self.affect(t, p, e) } }
                Comb::Descendant => { let up: Vec<Id> = t.ancestors(id).collect(); for p in up { self.affect(t, p, e) } }
            }
        }
    }
    fn shown(&self, t: &Tree, id: Id) -> bool { id == Id::DOCUMENT || (self.styled(id) && (self.everything || t[id].style.display != Display::None)) }
    fn below(&self, t: &mut Tree, id: Id, keys: &[Key]) {
        let mut c = t[id].first;
        while c.some() {
            if self.styled(c) && t[c].element().is_some() {
                if keys.iter().any(|k| key_matches(t, c, *k)) { self.need(t, c, need::SELF) }
                if self.shown(t, c) { self.below(t, c, keys) }
            }
            c = t[c].next;
        }
    }
    /// Children of `parent` changed: `prev` and `next` are the elements around what was inserted or removed, `new` the
    /// first inserted element (none for a removal), `was_empty`: it had no child before.
    pub fn children_changed(&mut self, t: &mut Tree, parent: Id, prev: Id, next: Id, new: Id, was_empty: bool) {
        if !t[parent].connected { return }
        if was_empty != t[parent].first.is_none() { self.invalidate(t, parent, Feature::Empty) }
        if new.some() { self.need(t, new, need::SELF | need::SUBTREE) }
        if prev.is_none() && next.some() { self.invalidate(t, next, Feature::First) }
        if next.is_none() && prev.some() { self.invalidate(t, prev, Feature::Last) }
        if let Some(e) = self.effects.remove(&Feature::Sibling) {
            // What `prev` (and everything before it) means to the elements after it, and `:has(+ …)` of `prev`.
            if next.some() && !e.after.is_empty() {
                let mut n = next;
                while n.some() {
                    if self.styled(n) {
                        if e.after.iter().any(|k| key_matches(t, n, *k)) { self.need(t, n, need::SELF) }
                        if self.shown(t, n) { self.below(t, n, &e.after) }
                    }
                    n = selector::next_element(t, n);
                }
            }
            for (comb, x) in &e.has {
                match comb {
                    Comb::Next => if prev.some() { self.affect(t, prev, x) },
                    Comb::Later => { let mut p = prev; while p.some() { self.affect(t, p, x); p = selector::prev_element(t, p) } }
                    Comb::Child => self.affect(t, parent, x),
                    Comb::Descendant => { let up: Vec<Id> = std::iter::once(parent).chain(t.ancestors(parent)).collect(); for p in up { self.affect(t, p, x) } }
                }
            }
            self.effects.insert(Feature::Sibling, e);
        }
        if self.effects.contains_key(&Feature::Nth) {
            let kids: Vec<Id> = t.children(parent).filter(|c| t[*c].element().is_some()).collect();
            for k in kids { if self.styled(k) { self.invalidate(t, k, Feature::Nth) } }
        }
    }
    /// The viewport or the media features changed. Everything is computed again when a query flips or a unit depends on it.
    pub fn set_media(&mut self, t: &mut Tree, vp: Viewport, mq: Media) {
        let on: Vec<bool> = self.media.iter().map(|m| m.matches(&vp, &mq)).collect();
        if on == self.on && vp == self.vp { self.mq = mq; return }
        (self.vp, self.mq, self.on) = (vp, mq, on);
        self.forget();
        self.need(t, Id::DOCUMENT, need::SUBTREE);
    }
    fn forget(&mut self) { self.cache.clear(); self.older.clear() }

    /// Everything is computed again, without anything remembered.
    pub fn all(&mut self, t: &mut Tree) { self.forget(); self.need(t, Id::HTML, need::SUBTREE | need::SELF) }

    // --- matching -----------------------------------------------------------------------------------------------

    fn matched(&self, t: &Tree, id: Id) -> Matched {
        let mut m = Matched::default();
        let Some(e) = t.element(id) else { return m };
        let mut test = |list: &[u32]| for &i in list {
            let r = &self.rules[i as usize];
            if !self.on[r.media as usize] || !selector::matches(t, id, &r.sel.complex, Id::NONE) { continue }
            match r.sel.pseudo {
                None => m.own.push(i),
                Some(Target::Box(Pseudo::Before)) => m.before.push(i), Some(Target::Box(Pseudo::After)) => m.after.push(i),
                Some(Target::Box(Pseudo::Backdrop)) => m.backdrop.push(i), Some(Target::Box(Pseudo::Placeholder)) => m.placeholder.push(i),
                Some(Target::Vendor) => {}
            }
        };
        test(&self.any);
        if let Some(l) = self.by_tag.get(&e.tag) { test(l) }
        for c in &e.classes { if let Some(l) = self.by_class.get(c) { test(l) } }
        if let Some(l) = e.id.and_then(|i| self.by_id.get(&i)) { test(l) }
        for l in [&mut m.own, &mut m.before, &mut m.after, &mut m.backdrop, &mut m.placeholder] { l.sort_unstable_by_key(|i| self.order[*i as usize]) }
        m
    }

    // --- computing ----------------------------------------------------------------------------------------------

    fn presentation(&self, t: &Tree, id: Id) -> Vec<(Atom, Rc<str>)> {
        thread_local!(static NAMES: Vec<Atom> = PRESENTATION.iter().map(|n| Atom::new(n)).collect());
        let Some(e) = t.element(id) else { return vec![] };
        if !(e.svg || e.tag == "img" || e.tag == "iframe") { return vec![] }
        // `width` and `height` are geometry attributes of shapes, dimensions only of the outer <svg>.
        let sized = !e.svg || e.tag == "svg";
        let mut v: Vec<(Atom, Rc<str>)> = NAMES.with(|n| e.attrs.iter().filter(|(a, _)| n.iter().position(|x| x == a).is_some_and(|i| if e.svg { i < 9 || i == 11 || sized } else { i == 9 || i == 10 })).cloned().collect());
        // UA rules that would be tested against every element.
        if e.svg && e.tag != "svg" { v.push((Atom::new("transform-origin"), "0 0".into())) }
        if e.tag == "img" { if let (Some(w), Some(h)) = (e.attr("width").and_then(|v| v.parse::<f32>().ok()), e.attr("height").and_then(|v| v.parse::<f32>().ok())) { v.push((Atom::new("aspect-ratio"), format!("{w} / {h}").into())) } }
        v
    }
    /// The style of `id` (or of its pseudo element) from the rules `m`; `extra` are keyframe declarations and
    /// `over` animated custom properties, both above normal declarations and below important ones.
    fn compute(&mut self, t: &Tree, id: Id, m: &[u32], own: bool, pseudo: u8, a: &Above, extra: &[Decl], over: &[(Atom, Var)]) -> Rc<Styled> {
        let inline: &[Decl] = if own { t.element(id).map_or(&[], |e| &e.inline) } else { &[] };
        let pres = if own { self.presentation(t, id) } else { vec![] };
        let block = matches!(a.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid | Display::WebkitBox);
        let root = own && t[id].parent == Id::DOCUMENT;
        let plain = inline.is_empty() && extra.is_empty() && over.is_empty();
        let k: CacheKey = (m.to_vec(), Rc::as_ptr(&a.parent), pseudo << 2 | (block as u8) << 1 | root as u8, a.cq.map_or(0, f32::to_bits), pres);
        if plain {
            if let Some(s) = self.cache.get(&k) { return s.0.clone() }
            if let Some(s) = self.older.remove(&k) {
                let found = s.0.clone();
                self.remember(k, s);
                return found;
            }
        }
        self.computed += 1;
        let hints: Vec<Decl> = k.4.iter().filter_map(|(n, v)| {
            let v: String = if matches!(n.as_str(), "width" | "height") && v.bytes().all(|c| c.is_ascii_digit() || c == b'.') { format!("{v}px") } else { v.to_string() };
            crate::css::sheet::decl(n.as_str(), &v).filter(crate::css::sheet::valid)
        }).collect();
        // Cascade order: UA, presentation attributes, author, inline, animations; then the important ones.
        let split = m.partition_point(|i| self.order[*i as usize] >> 60 == 0);
        let decls = |r: &'_ [u32]| -> Vec<Rc<[Decl]>> { r.iter().map(|i| self.rules[*i as usize].decls.clone()).collect() };
        let (ua, author) = (decls(&m[..split]), decls(&m[split..]));
        let mut list: Vec<&Decl> = Vec::with_capacity(64);
        fn normal(d: &&Decl) -> bool { !d.important }
        ua.iter().for_each(|d| list.extend(d.iter().filter(normal)));
        list.extend(&hints);
        author.iter().for_each(|d| list.extend(d.iter().filter(normal)));
        list.extend(inline.iter().filter(normal));
        list.extend(extra);
        let animated = list.len();
        author.iter().for_each(|d| list.extend(d.iter().filter(|d| d.important)));
        list.extend(inline.iter().filter(|d| d.important));
        let vars = self.vars(&a.parent.vars, &list, animated, over);

        let p = &a.parent;
        let mut env = Env {
            em: p.c.font_size as f64, rem: if root { 16.0 } else { self.rem as f64 }, vw: self.vp.w as f64, vh: self.vp.h as f64, cq: a.cq.map(|v| v as f64),
            dpr: self.vp.dpr as f64, color: p.c.color,
        };
        if root { env.em = 16.0 }
        let mut w = Work::new(&p.c, &p.x, env);
        let safe = self.vp.safe;
        let mut subst: Vec<Option<Option<Vec<Tok>>>> = vec![None; list.len()];
        let early = |n: Name| matches!(n, Name::Long(props::Prop::FontSize | props::Prop::Color) | Name::Short(props::Short::Font));
        fn toks<'x>(d: &'x Decl, s: &'x mut Option<Option<Vec<Tok>>>, vars: &Vars, safe: &[f32; 4]) -> Option<&'x [Tok]> {
            if !d.sub { return Some(&d.toks) }
            if s.is_none() { let mut out = vec![]; *s = Some(substitute(&d.toks, &mut out, &mut |n| vars.get(n).map(|v| v.toks.clone()), safe).then_some(out)) }
            s.as_ref()?.as_deref()
        }
        for (d, s) in list.iter().zip(&mut subst) {
            if early(d.name) && !toks(d, s, &vars, &safe).is_some_and(|t| w.early(d.name, t)) && d.sub { if let Name::Long(p) = d.name { w.unset(p) } }
        }
        w.sized();
        for (d, s) in list.iter().zip(&mut subst) {
            if matches!(d.name, Name::Custom(_) | Name::Long(props::Prop::FontSize | props::Prop::Color)) { continue }
            if !toks(d, s, &vars, &safe).is_some_and(|t| w.apply(d.name, t)) && d.sub { w.invalid(d.name) }
        }
        let (mut c, x, inherits) = w.finish(block, root);
        // Decorations of the parent are drawn by its text and by inline descendants.
        if p.c.underline && matches!(c.display, Display::Inline | Display::Block) && !matches!(c.position, crate::computed::Position::Absolute | crate::computed::Position::Fixed) { c.underline = true }
        let s = Rc::new(Styled { c: Rc::new(c), x: Rc::new(x), vars, inherits });
        if plain {
            self.remember(k, (s.clone(), a.parent.clone()));
        }
        s
    }
    fn remember(&mut self, k: CacheKey, s: (Rc<Styled>, Rc<Styled>)) {
        if self.cache.len() >= GENERATION { self.older = std::mem::take(&mut self.cache) }
        self.cache.insert(k, s);
    }
    fn vars(&self, parent: &Rc<Vars>, list: &[&Decl], animated: usize, over: &[(Atom, Var)]) -> Rc<Vars> {
        let mut own: Vec<(Atom, Option<Var>, Option<&Decl>)> = vec![];
        for (i, d) in list.iter().enumerate() {
            if i == animated { for (n, v) in over { put(&mut own, *n, Some(v.clone()), None) } }
            if let Name::Custom(n) = d.name { put(&mut own, n, None, Some(d)) }
        }
        if animated >= list.len() { for (n, v) in over { put(&mut own, *n, Some(v.clone()), None) } }
        if own.is_empty() { return parent.clone() }
        fn put<'d>(own: &mut Vec<(Atom, Option<Var>, Option<&'d Decl>)>, n: Atom, v: Option<Var>, d: Option<&'d Decl>) {
            match own.iter().position(|x| x.0 == n) { Some(i) => own[i] = (n, v, d), None => own.push((n, v, d)) }
        }
        // Values may refer to each other: resolve on demand, a cycle is invalid.
        fn resolve(i: usize, own: &[(Atom, Option<Var>, Option<&Decl>)], done: &mut Vec<Option<Option<Var>>>, busy: &mut Vec<usize>, parent: &Vars, safe: &[f32; 4]) -> Option<Var> {
            if let Some(v) = &done[i] { return v.clone() }
            if busy.contains(&i) { return None }
            let v = match (&own[i].1, own[i].2) {
                (Some(v), _) => Some(v.clone()),
                (None, Some(d)) => {
                    let raw = || d.raw.clone().unwrap_or_else(|| "".into());
                    if let [Tok::Ident(k @ ("inherit" | "unset" | "initial"))] = &*d.toks { if *k == "initial" { None } else { parent.get(own[i].0).cloned() } }
                    else if !d.sub { Some(Var { toks: d.toks.clone(), raw: raw() }) }
                    else {
                        busy.push(i);
                        let mut out = vec![];
                        let ok = substitute(&d.toks, &mut out, &mut |n| match own.iter().position(|o| o.0 == n) {
                            Some(j) => resolve(j, own, done, busy, parent, safe).map(|v| v.toks),
                            None => parent.get(n).map(|v| v.toks.clone()),
                        }, safe);
                        busy.pop();
                        ok.then(|| Var { raw: crate::css::sheet::text(&out).into(), toks: out.into() })
                    }
                }
                _ => None,
            };
            done[i] = Some(v.clone());
            v
        }
        let mut done = vec![None; own.len()];
        let mut busy = vec![];
        let vals: Vec<(Atom, Option<Var>)> = (0..own.len()).map(|i| (own[i].0, resolve(i, &own, &mut done, &mut busy, parent, &self.vp.safe))).collect();
        Rc::new(Vars { own: vals, parent: Some(parent.clone()) })
    }

    // --- walking ------------------------------------------------------------------------------------------------

    pub fn base(&self, id: Id) -> Option<&Rc<Styled>> { self.slots.get(id.0 as usize)?.base.as_ref() }
    pub fn current(&self, id: Id) -> Option<&Rc<Styled>> { self.slots.get(id.0 as usize)?.current.as_ref() }
    pub fn pending(&self, t: &Tree) -> bool { t[Id::DOCUMENT].restyle != 0 }

    /// Brings every rendered style up to date.
    pub fn flush(&mut self, t: &mut Tree, anims: &mut Anims) {
        if t[Id::DOCUMENT].restyle == 0 { return }
        self.grow(Id(t.len() as u32));
        let all = t[Id::DOCUMENT].restyle & need::SUBTREE != 0;
        t[Id::DOCUMENT].restyle = 0;
        self.slots[1].base = Some(self.root.clone());
        self.slots[1].current = Some(self.root.clone());
        let above = Above { parent: self.root.clone(), display: Display::Block, cq: None };
        let mut w = Walk { anims };
        let mut c = t[Id::DOCUMENT].first;
        while c.some() { self.visit(t, c, &above, false, all, &mut w); c = t[c].next }
    }
    fn visit(&mut self, t: &mut Tree, id: Id, a: &Above, inherit: bool, all: bool, w: &mut Walk) {
        let bits = std::mem::take(&mut t[id].restyle);
        match t[id].kind { Kind::Element(_) => {} _ => return }
        let i = id.0 as usize;
        let fresh = self.slots[i].base.is_none();
        let rematch = fresh || all || bits & (need::SELF | need::SUBTREE) != 0;
        let below = all || bits & need::SUBTREE != 0;
        let (mut pass, mut moved) = (false, false);
        if rematch || inherit || bits & need::AGAIN != 0 || self.slots[i].cq != a.cq {
            self.slots[i].cq = a.cq;
            let m = if rematch { Rc::new(self.matched(t, id)) } else { self.slots[i].matched.clone().unwrap_or_default() };
            let over = w.anims.vars(id);
            let base = self.compute(t, id, &m.own, true, 0, a, &[], &over);
            self.slots[i].matched = Some(m.clone());
            let old = self.slots[i].base.replace(base.clone());
            let was = if fresh { None } else { self.slots[i].current.clone() };
            // Transitions compare what the cascade gave before and now; an element without a box has no "before".
            let hidden = !self.everything && was.as_ref().is_some_and(|s| s.c.display == Display::None);
            if base.x.motion.is_some() || old.as_ref().is_some_and(|o| o.x.motion.is_some()) || w.anims.has(id) {
                if base.c.display == Display::None && !self.everything { w.anims.drop_css(id) }
                else {
                    let before = if fresh || hidden { None } else { old.as_ref() };
                    self.motion(t, id, &m.own, true, 0, a, before, &base, w)
                }
            }
            let now = w.anims.apply(id, &base);
            pass = self.settle(t, id, was, now, a);
            self.pseudos(t, id, &m, a, w);
            moved = true;
        }
        let s = self.slots[i].current.clone().unwrap();
        if s.c.display == Display::None && !self.everything {
            if t[id].first.some() { self.hide(t, id, w.anims) }
            return;
        }
        let down = pass || inherit && self.slots[i].child_inherits;
        if !(down || below || bits & need::CHILD != 0 || fresh || (moved && a.cq.is_some())) { return }
        // The width is known after the first layout; until then units resolve as without a container.
        let cq = if s.c.container { Some(*self.containers.entry(id).or_insert(f32::NAN)).filter(|v| !v.is_nan()).or(a.cq) } else { self.containers.remove(&id); a.cq };
        let above = Above { parent: s.clone(), display: if s.c.display == Display::Contents { a.display } else { s.c.display }, cq };
        if pass { self.slots[i].child_inherits = false }
        let mut c = t[id].first;
        while c.some() {
            if t[c].element().is_some() {
                self.visit(t, c, &above, down, below, w);
                if self.slots[c.0 as usize].base.as_ref().is_some_and(|b| b.inherits) { self.slots[i].child_inherits = true }
            } else { self.text(t, c, &s.c) }
            c = t[c].next;
        }
    }
    fn text(&self, t: &mut Tree, id: Id, c: &Rc<Computed>) {
        t[id].restyle = 0;
        if Rc::ptr_eq(&t[id].style, c) { return }
        if !props::inherited_same(&t[id].style, c) || t[id].style.underline != c.underline {
            let bits = props::diff(&t[id].style, c) & (dirty::LAYOUT | dirty::PAINT | dirty::TEXT_PAINT);
            t.mark(id, bits)
        }
        t[id].style = c.clone();
    }
    /// Stores the style a node shows; `true` when its children must be computed again.
    fn settle(&mut self, t: &mut Tree, id: Id, was: Option<Rc<Styled>>, now: Rc<Styled>, _a: &Above) -> bool {
        let i = id.0 as usize;
        self.slots[i].current = Some(now.clone());
        let Some(was) = was else {
            t[id].style = now.c.clone();
            t.mark(id, dirty::LAYOUT | dirty::CHILDREN | dirty::PAINT | dirty::STACK);
            if t[id].parent == Id::DOCUMENT { self.set_rem(now.c.font_size) }
            return true;
        };
        if Rc::ptr_eq(&was, &now) { return false }
        let same = Rc::ptr_eq(&was.c, &now.c) || *was.c == *now.c;
        if !same {
            let bits = props::diff(&was.c, &now.c);
            t.mark(id, bits);
            t[id].style = now.c.clone();
            if t[id].parent == Id::DOCUMENT && now.c.font_size != self.rem { self.set_rem(now.c.font_size); let kids: Vec<Id> = t.children(id).collect(); for k in kids { self.need(t, k, need::SUBTREE) } }
        }
        !same && (!props::inherited_same(&was.c, &now.c) || was.c.display != now.c.display || was.c.underline != now.c.underline || self.slots[i].child_inherits)
            || !Rc::ptr_eq(&was.vars, &now.vars) && !same_vars(&was.vars, &now.vars)
            || was.x.line_height != now.x.line_height || was.x.list_type != now.x.list_type
    }
    fn set_rem(&mut self, v: f32) { if v != self.rem { self.rem = v; self.forget() } }

    fn pseudos(&mut self, t: &mut Tree, id: Id, m: &Matched, a: &Above, w: &mut Walk) {
        let s = self.slots[id.0 as usize].current.clone().unwrap();
        let above = Above { parent: s.clone(), display: if s.c.display == Display::Contents { a.display } else { s.c.display }, cq: if s.c.container { self.containers.get(&id).copied().filter(|v| !v.is_nan()).or(a.cq) } else { a.cq } };
        let none = s.c.display == Display::None && !self.everything;
        let e = t.element(id).unwrap();
        let (tag, modal, has_text, field) = (e.tag.as_str(), e.open_modal, e.attr("placeholder").is_some(), e.form.is_some());
        // Check boxes and radio buttons have generated content (the knob of the switches is one).
        let boxed = e.form.as_ref().is_some_and(|f| matches!(f.ty, crate::tree::InputType::Checkbox | crate::tree::InputType::Radio));
        let void = !boxed && matches!(tag, "img" | "input" | "br" | "canvas" | "select" | "textarea" | "iframe");
        for (kind, rules) in [(Pseudo::Before, &m.before), (Pseudo::After, &m.after), (Pseudo::Backdrop, &m.backdrop), (Pseudo::Placeholder, &m.placeholder)] {
            let e = t.element(id).unwrap();
            let at = match kind { Pseudo::Before => e.before, Pseudo::After => e.after, Pseudo::Backdrop => e.backdrop, Pseudo::Placeholder => e.placeholder };
            let possible = !none && match kind { Pseudo::Before | Pseudo::After => !rules.is_empty() && !void, Pseudo::Backdrop => modal, Pseudo::Placeholder => field && has_text };
            if !possible && at.is_none() { continue }
            let made = possible.then(|| self.compute(t, id, rules, false, kind as u8 + 1, &above, &[], &[])).filter(|p| {
                !matches!(kind, Pseudo::Before | Pseudo::After) || (p.c.content != Content::None && p.c.display != Display::None)
            });
            let Some(base) = made else {
                if at.some() { self.drop_pseudo(t, id, kind, w.anims); t.mark(id, dirty::CHILDREN | dirty::PAINT) }
                continue;
            };
            let p = if at.some() { at } else {
                let p = t.alloc(Kind::Pseudo(kind));
                t[p].parent = id;
                t[p].connected = true;
                let e = t.element_mut(id).unwrap();
                match kind { Pseudo::Before => e.before = p, Pseudo::After => e.after = p, Pseudo::Backdrop => e.backdrop = p, Pseudo::Placeholder => e.placeholder = p }
                self.grow(p);
                self.slots[p.0 as usize] = Slot::default();
                t.mark(id, dirty::CHILDREN);
                p
            };
            let i = p.0 as usize;
            let old = self.slots[i].base.replace(base.clone());
            let was = self.slots[i].current.clone();
            if base.x.motion.is_some() || old.as_ref().is_some_and(|o| o.x.motion.is_some()) || w.anims.has(p) {
                self.motion(t, p, rules, false, kind as u8 + 1, &above, old.as_ref(), &base, w)
            }
            let now = w.anims.apply(p, &base);
            self.settle(t, p, was, now, &above);
        }
    }
    fn drop_pseudo(&mut self, t: &mut Tree, id: Id, kind: Pseudo, anims: &mut Anims) {
        let Some(e) = t.element_mut(id) else { return };
        let p = std::mem::take(match kind { Pseudo::Before => &mut e.before, Pseudo::After => &mut e.after, Pseudo::Backdrop => &mut e.backdrop, Pseudo::Placeholder => &mut e.placeholder });
        if p.some() { anims.forget(p); self.slots[p.0 as usize] = Slot::default(); t.release(p) }
    }
    /// The subtree of `id` lost its boxes: its styles, pseudo elements and CSS animations end.
    fn hide(&mut self, t: &mut Tree, id: Id, anims: &mut Anims) {
        let mut c = t[id].first;
        while c.some() {
            if self.styled(c) {
                self.clear(t, c, anims);
                self.hide(t, c, anims);
            }
            t[c].restyle = 0;
            c = t[c].next;
        }
    }
    fn clear(&mut self, t: &mut Tree, id: Id, anims: &mut Anims) {
        for k in [Pseudo::Before, Pseudo::After, Pseudo::Backdrop, Pseudo::Placeholder] { self.drop_pseudo(t, id, k, anims) }
        anims.drop_css(id);
        self.slots[id.0 as usize] = Slot::default();
    }
    /// `id` and its subtree left the document (`gone`: for good).
    pub fn detach(&mut self, t: &mut Tree, id: Id, anims: &mut Anims, gone: bool) {
        self.grow(id);
        self.clear(t, id, anims);
        if gone { anims.forget(id) }
        t[id].restyle = 0;
        let mut c = t[id].first;
        while c.some() { self.detach(t, c, anims, gone); c = t[c].next }
    }

    /// Starts, updates and ends the transitions and CSS animations of a node.
    fn motion(&mut self, t: &Tree, id: Id, rules: &[u32], own: bool, pseudo: u8, a: &Above, before: Option<&Rc<Styled>>, base: &Rc<Styled>, w: &mut Walk) {
        let host = if own { id } else { t[id].parent };
        if let Some(old) = before { w.anims.transitions(id, old, base, &self.sheets.registered) }
        let started = w.anims.css_animations(id, base, &self.sheets.keyframes);
        for (anim, frames) in started {
            let mut out = vec![];
            for f in frames.iter() {
                let s = self.compute(t, host, rules, own, pseudo, a, &f.decls, &[]);
                out.push((f.at, f.easing, s, f.decls.clone()));
            }
            w.anims.set_keyframes(anim, base, out);
        }
    }
    /// Shows the current values of the animations of `id` without a cascade, when only its own box changes.
    pub fn animate(&mut self, t: &mut Tree, id: Id, anims: &Anims, vars: bool) {
        let Some(base) = self.base(id).cloned() else { return };
        let i = id.0 as usize;
        let was = self.slots[i].current.clone().unwrap();
        let now = anims.apply(id, &base);
        if vars || self.slots[i].child_inherits || !props::inherited_same(&was.c, &now.c) {
            let host = if t[id].element().is_some() { id } else { t[id].parent };
            return self.need(t, host, need::AGAIN);
        }
        if Rc::ptr_eq(&was.c, &now.c) { return }
        self.slots[i].current = Some(now.clone());
        t.mark(id, props::diff(&was.c, &now.c));
        t[id].style = now.c.clone();
        let mut c = t[id].first;
        while c.some() { if let Kind::Text(_) = t[c].kind { t[c].style = now.c.clone() } c = t[c].next }
    }
    /// The style of `id` with declarations added above its normal ones: a Web Animations keyframe.
    pub fn keyframe(&mut self, t: &Tree, id: Id, decls: &[Decl]) -> Option<Rc<Styled>> {
        let m = self.slots.get(id.0 as usize)?.matched.clone()?;
        let a = self.above(t, id)?;
        Some(self.compute(t, id, &m.own, true, 0, &a, decls, &[]))
    }
    fn above(&self, t: &Tree, id: Id) -> Option<Above> {
        let p = t[id].parent;
        let parent = if p == Id::DOCUMENT { self.root.clone() } else { self.current(p)?.clone() };
        let mut display = parent.c.display;
        let mut q = p;
        while display == Display::Contents { q = t[q].parent; display = if q == Id::DOCUMENT { Display::Block } else { self.current(q)?.c.display } }
        let cq = std::iter::once(p).chain(t.ancestors(p)).find(|x| self.current(*x).is_some_and(|s| s.c.container)).and_then(|x| self.containers.get(&x).copied().filter(|v| !v.is_nan()));
        Some(Above { parent, display, cq })
    }
    /// The style of a connected element that has no box (`getComputedStyle` under `display: none`).
    pub fn on_demand(&mut self, t: &Tree, id: Id) -> Rc<Styled> {
        if let Some(s) = self.current(id) { return s.clone() }
        let p = t[id].parent;
        let parent = if p.is_none() || p == Id::DOCUMENT { self.root.clone() } else { self.on_demand(t, p) };
        let a = Above { display: parent.c.display, parent, cq: None };
        let m = self.matched(t, id);
        self.compute(t, id, &m.own, true, 0, &a, &[], &[])
    }
    /// Content widths after a layout: marks the subtrees whose `cqi` units change. `true`: flush and lay out again.
    pub fn set_container(&mut self, t: &mut Tree, id: Id, w: f32) -> bool {
        if self.containers.get(&id).is_some_and(|v| (v - w).abs() < 0.01) { return false }
        self.containers.insert(id, w);
        let kids: Vec<Id> = t.children(id).collect();
        for k in kids { if t[k].element().is_some() { self.need(t, k, need::SUBTREE | need::AGAIN) } }
        self.need(t, id, need::AGAIN);
        true
    }
}

fn same_vars(a: &Vars, b: &Vars) -> bool {
    a.own == b.own && match (&a.parent, &b.parent) { (Some(a), Some(b)) => Rc::ptr_eq(a, b) || same_vars(a, b), (None, None) => true, _ => false }
}
fn key(c: &Compound) -> Key {
    if let Some(a) = c.id { Key::Id(a) } else if let Some(a) = c.classes.first() { Key::Class(*a) } else if let Some(a) = c.tag { Key::Tag(a) } else { Key::Any }
}
fn key_matches(t: &Tree, id: Id, k: Key) -> bool {
    let Some(e) = t.element(id) else { return false };
    match k { Key::Any => true, Key::Id(a) => e.id == Some(a), Key::Class(a) => e.classes.contains(&a), Key::Tag(a) => e.tag == a }
}

/// The style that a list of computed values (as `getComputedStyle` prints them) stands for; the values that this crate
/// cannot read are pushed to `bad`. For tests against recorded browsers.
pub fn from_text(list: &[(&str, &str)], vp: &Viewport, bad: &mut Vec<String>) -> Styled {
    let root = Styled::initial();
    let env = Env { em: 16.0, rem: 16.0, vw: vp.w as f64, vh: vp.h as f64, cq: None, dpr: vp.dpr as f64, color: root.c.color };
    let mut w = Work::new(&root.c, &root.x, env);
    let decls: Vec<_> = list.iter().map(|(p, v)| (p, v, crate::css::sheet::decl(p, v))).collect();
    for (p, v, d) in &decls { if !d.as_ref().is_some_and(|d| w.early(d.name, &d.toks)) { bad.push(format!("{p}: {v}")) } }
    w.sized();
    for (p, v, d) in &decls { if let Some(d) = d { if !matches!(d.name, Name::Ignored) && !w.apply(d.name, &d.toks) { bad.push(format!("{p}: {v}")) } } }
    let (c, x, inherits) = w.finish(false, false);
    Styled { c: Rc::new(c), x: Rc::new(x), vars: Rc::default(), inherits }
}

/// Replaces `var()` and `env()`; `false`: a variable without value and fallback.
pub fn substitute(t: &[Tok], out: &mut Vec<Tok>, get: &mut dyn FnMut(Atom) -> Option<Rc<[Tok]>>, safe: &[f32; 4]) -> bool {
    let mut i = 0;
    while i < t.len() {
        let Tok::Func(f @ ("var" | "env")) = t[i] else { out.push(t[i].clone()); i += 1; continue };
        let start = i + 1;
        let mut depth = 1;
        i = start;
        while i < t.len() {
            match t[i] { Tok::Func(_) | Tok::Open => depth += 1, Tok::Close => depth -= 1, _ => {} }
            i += 1;
            if depth == 0 { break }
        }
        let args = &t[start..i - (depth == 0) as usize];
        let Some(Tok::Ident(n)) = args.first() else { return false };
        let fallback = matches!(args.get(1), Some(Tok::Comma)).then(|| &args[2..]);
        if f == "env" {
            let v = match *n { "safe-area-inset-top" => safe[0], "safe-area-inset-right" => safe[1], "safe-area-inset-bottom" => safe[2], "safe-area-inset-left" => safe[3], _ => match fallback { Some(f) => { if !substitute(f, out, get, safe) { return false } continue } None => return false } };
            out.push(Tok::Dim(v as f64, Unit::Px));
        } else if let Some(v) = get(Atom::new(n)) { out.extend_from_slice(&v) }
        else { match fallback { Some(f) => if !substitute(f, out, get, safe) { return false }, None => return false } }
    }
    true
}
