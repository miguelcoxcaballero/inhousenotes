//! Selectors: parsing, specificity and matching.
use super::token::{is_name, is_name_start, name, string};
use crate::tree::{Atom, Element, Id, Kind, Pseudo, Tree};
use std::rc::Rc;

/// Interaction states kept as bits on every node (`Node::state`).
pub mod state {
    pub const HOVER: u8 = 1;
    pub const ACTIVE: u8 = 2;
    pub const FOCUS: u8 = 4;
    pub const FOCUS_VISIBLE: u8 = 8;
    pub const FOCUS_WITHIN: u8 = 16;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Comb { Descendant, Child, Next, Later }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AttrOp { Has, Is, Word, Prefix, Suffix, Contains, Dash }
#[derive(Clone, Debug, PartialEq)]
pub enum Pc {
    State(u8), Disabled, Enabled, Checked, Empty, First, Last, Only, Nth(i32, i32), NthLast(i32, i32), FirstOfType, LastOfType, Root, Scope, PlaceholderShown,
    Not(Vec<Complex>), Is(Vec<Complex>), Has(Vec<(Comb, Complex)>),
    /** `:fullscreen` and other states this runtime never enters. */ Never,
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Compound { pub tag: Option<Atom>, pub id: Option<Atom>, pub classes: Vec<Atom>, pub attrs: Vec<(Atom, AttrOp, Rc<str>)>, pub pseudo: Vec<Pc> }
/// `parts[0]` is the subject; `parts[i].0` relates `parts[i]` to `parts[i - 1]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Complex { pub parts: Vec<(Comb, Compound)> }
#[derive(Clone, Debug)]
pub struct Selector { pub complex: Complex, pub spec: u32, pub pseudo: Option<Target> }
/// The pseudo element a rule styles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target { Box(Pseudo), /** Scrollbars, slider thumbs…: nothing here draws them. */ Vendor }

struct P<'a> { s: &'a str, i: usize }
impl<'a> P<'a> {
    fn b(&self) -> u8 { self.s.as_bytes().get(self.i).copied().unwrap_or(0) }
    fn ws(&mut self) -> bool {
        let start = self.i;
        loop {
            if self.b().is_ascii_whitespace() { self.i += 1 }
            else if self.s[self.i..].starts_with("/*") { self.i = self.s[self.i..].find("*/").map_or(self.s.len(), |e| self.i + e + 2) }
            else { return self.i > start }
        }
    }
    fn name(&mut self) -> Option<std::borrow::Cow<'a, str>> {
        if !(is_name(self.b()) || self.b() == b'\\') { return None }
        let (n, e) = name(self.s, self.i);
        self.i = e;
        Some(n)
    }
    /// The text of `(…)` starting at `(`.
    fn parens(&mut self) -> Option<&'a str> {
        if self.b() != b'(' { return None }
        let (start, mut depth) = (self.i + 1, 0);
        while self.i < self.s.len() {
            match self.b() {
                b'(' => depth += 1,
                b')' => { depth -= 1; if depth == 0 { self.i += 1; return Some(&self.s[start..self.i - 1]) } }
                b'"' | b'\'' => { self.i = string(self.s, self.i).1; continue }
                _ => {}
            }
            self.i += 1;
        }
        None
    }
}

/// Splits at top-level commas.
pub fn split(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut from, mut i) = (vec![], 0, 0, 0);
    let b = s.as_bytes();
    while i < b.len() {
        match b[i] {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b'"' | b'\'' => { i = string(s, i).1; continue }
            b',' if depth == 0 => { out.push(s[from..i].trim()); from = i + 1 }
            _ => {}
        }
        i += 1;
    }
    out.push(s[from..].trim());
    out
}

/// One selector; `Err` names what is not supported.
pub fn parse(s: &str) -> Result<Selector, String> {
    let mut p = P { s, i: 0 };
    let (complex, pseudo) = complex(&mut p)?;
    let spec = specificity(&complex) + pseudo.is_some() as u32;
    Ok(Selector { complex, spec, pseudo })
}
fn inner_list(s: &str) -> Result<Vec<Complex>, String> { split(s).into_iter().map(|s| complex(&mut P { s, i: 0 }).map(|c| c.0)).collect() }

fn complex(p: &mut P) -> Result<(Complex, Option<Target>), String> {
    let mut parts = vec![];
    let mut pseudo = None;
    p.ws();
    let mut comb = Comb::Descendant;
    loop {
        let c = compound(p, &mut pseudo)?;
        // `comb` relates this part to the one on its left: stored on the left part.
        if let Some(last) = parts.last_mut() { let l: &mut (Comb, Compound) = last; l.0 = comb }
        parts.push((Comb::Descendant, c));
        let space = p.ws();
        comb = match p.b() { 0 => break, b'>' => Comb::Child, b'+' => Comb::Next, b'~' => Comb::Later, _ if space => { comb = Comb::Descendant; continue } _ => return Err(p.s.to_string()) };
        p.i += 1;
        p.ws();
    }
    parts.reverse();
    Ok((Complex { parts }, pseudo))
}

fn compound(p: &mut P, target: &mut Option<Target>) -> Result<Compound, String> {
    let mut c = Compound::default();
    let start = p.i;
    let bad = |p: &P| Err(p.s.to_string());
    if p.b() == b'*' { p.i += 1 } else if is_name_start(p.b()) || (p.b() == b'-' && p.i + 1 < p.s.len()) { c.tag = Some(Atom::new(&p.name().unwrap_or_default().to_ascii_lowercase())) }
    loop {
        match p.b() {
            b'#' => { p.i += 1; c.id = Some(Atom::new(&p.name().ok_or(p.s)?)) }
            b'.' => { p.i += 1; c.classes.push(Atom::new(&p.name().ok_or(p.s)?)) }
            b'[' => {
                p.i += 1;
                p.ws();
                let a = Atom::new(&p.name().ok_or(p.s)?.to_ascii_lowercase());
                p.ws();
                let op = match p.b() { b']' => AttrOp::Has, b'=' => AttrOp::Is, b'~' => AttrOp::Word, b'^' => AttrOp::Prefix, b'$' => AttrOp::Suffix, b'*' => AttrOp::Contains, b'|' => AttrOp::Dash, _ => return bad(p) };
                let mut v: Rc<str> = "".into();
                if op != AttrOp::Has {
                    p.i += if op == AttrOp::Is { 1 } else { 2 };
                    p.ws();
                    if p.b() == b'"' || p.b() == b'\'' { (v, p.i) = string(p.s, p.i) } else { v = p.name().ok_or(p.s)?.as_ref().into() }
                    p.ws();
                }
                if p.b() != b']' { return bad(p) }
                p.i += 1;
                c.attrs.push((a, op, v));
            }
            b':' => {
                p.i += 1;
                let double = p.b() == b':';
                if double { p.i += 1 }
                let n = p.name().ok_or(p.s)?.to_ascii_lowercase();
                if double || matches!(n.as_str(), "before" | "after") {
                    *target = Some(match n.as_str() {
                        "before" => Target::Box(Pseudo::Before), "after" => Target::Box(Pseudo::After), "backdrop" => Target::Box(Pseudo::Backdrop), "placeholder" => Target::Box(Pseudo::Placeholder),
                        n if n.starts_with("-webkit-") || n.starts_with("-moz-") => Target::Vendor,
                        _ => return bad(p),
                    });
                    continue;
                }
                c.pseudo.push(match n.as_str() {
                    "hover" => Pc::State(state::HOVER), "active" => Pc::State(state::ACTIVE), "focus" => Pc::State(state::FOCUS), "focus-visible" => Pc::State(state::FOCUS_VISIBLE), "focus-within" => Pc::State(state::FOCUS_WITHIN),
                    "disabled" => Pc::Disabled, "enabled" => Pc::Enabled, "checked" => Pc::Checked, "empty" => Pc::Empty, "first-child" => Pc::First, "last-child" => Pc::Last, "only-child" => Pc::Only,
                    "first-of-type" => Pc::FirstOfType, "last-of-type" => Pc::LastOfType, "root" => Pc::Root, "scope" => Pc::Scope, "placeholder-shown" => Pc::PlaceholderShown,
                    "fullscreen" | "-webkit-full-screen" | "-webkit-autofill" | "autofill" | "target" | "visited" => Pc::Never,
                    "nth-child" => { let (a, b) = nth(p.parens().ok_or(p.s)?).ok_or(p.s)?; Pc::Nth(a, b) }
                    "nth-last-child" => { let (a, b) = nth(p.parens().ok_or(p.s)?).ok_or(p.s)?; Pc::NthLast(a, b) }
                    "not" => Pc::Not(inner_list(p.parens().ok_or(p.s)?)?),
                    "is" | "where" | "matches" => { let l = inner_list(p.parens().ok_or(p.s)?)?; if n == "where" { return bad(p) } Pc::Is(l) }
                    "has" => {
                        let mut v = vec![];
                        for s in split(p.parens().ok_or(p.s)?) {
                            let (comb, rest) = match s.as_bytes().first() { Some(b'>') => (Comb::Child, &s[1..]), Some(b'+') => (Comb::Next, &s[1..]), Some(b'~') => (Comb::Later, &s[1..]), _ => (Comb::Descendant, s) };
                            v.push((comb, complex(&mut P { s: rest, i: 0 })?.0));
                        }
                        Pc::Has(v)
                    }
                    _ => return bad(p),
                });
            }
            _ => break,
        }
    }
    if p.i == start { return bad(p) }
    Ok(c)
}
fn nth(s: &str) -> Option<(i32, i32)> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    match s.as_str() { "odd" => return Some((2, 1)), "even" => return Some((2, 0)), _ => {} }
    let Some(n) = s.find('n') else { return s.parse().ok().map(|b| (0, b)) };
    let a = match &s[..n] { "" | "+" => 1, "-" => -1, a => a.parse().ok()? };
    let b = if n + 1 == s.len() { 0 } else { s[n + 1..].parse().ok()? };
    Some((a, b))
}

fn specificity(c: &Complex) -> u32 { c.parts.iter().map(|p| compound_spec(&p.1)).sum() }
fn compound_spec(c: &Compound) -> u32 {
    let mut s = (c.id.is_some() as u32) << 16 | ((c.classes.len() + c.attrs.len()) as u32) << 8 | c.tag.is_some() as u32;
    for p in &c.pseudo {
        s += match p {
            Pc::Not(l) | Pc::Is(l) => l.iter().map(specificity).max().unwrap_or(0),
            Pc::Has(l) => l.iter().map(|x| specificity(&x.1)).max().unwrap_or(0),
            _ => 1 << 8,
        };
    }
    s
}

pub fn prev_element(t: &Tree, id: Id) -> Id { let mut p = t[id].prev; while p.some() && t[p].element().is_none() { p = t[p].prev } p }
pub fn next_element(t: &Tree, id: Id) -> Id { let mut p = t[id].next; while p.some() && t[p].element().is_none() { p = t[p].next } p }
pub fn is_disabled(t: &Tree, id: Id, e: &Element) -> bool {
    thread_local!(static A: Atom = Atom::new("disabled"));
    let own = e.attr_atom(A.with(|a| *a)).is_some();
    own && matches!(e.tag.as_str(), "button" | "input" | "select" | "textarea" | "option" | "fieldset") || (e.form.is_some() && t.ancestors(id).any(|p| t.tag(p) == "fieldset" && t.attr(p, "disabled").is_some()))
}

/// Does `id` (an element) match? `scope`: what `:scope` means.
pub fn matches(t: &Tree, id: Id, c: &Complex, scope: Id) -> bool { from(t, id, &c.parts, scope) }
fn from(t: &Tree, id: Id, parts: &[(Comb, Compound)], scope: Id) -> bool {
    let Some(((_, first), rest)) = parts.split_first() else { return true };
    if !compound_matches(t, id, first, scope) { return false }
    let Some((comb, _)) = rest.first() else { return true };
    match comb {
        Comb::Descendant => { let mut p = t[id].parent; while p.some() { if from(t, p, rest, scope) { return true } p = t[p].parent } false }
        Comb::Child => { let p = t[id].parent; p.some() && from(t, p, rest, scope) }
        Comb::Next => { let p = prev_element(t, id); p.some() && from(t, p, rest, scope) }
        Comb::Later => { let mut p = prev_element(t, id); while p.some() { if from(t, p, rest, scope) { return true } p = prev_element(t, p) } false }
    }
}
pub fn attr_matches(v: &str, op: AttrOp, w: &str) -> bool {
    match op {
        AttrOp::Has => true, AttrOp::Is => v == w, AttrOp::Word => !w.is_empty() && v.split_ascii_whitespace().any(|x| x == w), AttrOp::Prefix => !w.is_empty() && v.starts_with(w),
        AttrOp::Suffix => !w.is_empty() && v.ends_with(w), AttrOp::Contains => !w.is_empty() && v.contains(w), AttrOp::Dash => v == w || v.strip_prefix(w).is_some_and(|r| r.starts_with('-')),
    }
}
pub fn compound_matches(t: &Tree, id: Id, c: &Compound, scope: Id) -> bool {
    let n = &t[id];
    let Kind::Element(e) = &n.kind else { return false };
    if c.tag.is_some_and(|x| x != e.tag) || (c.id.is_some() && c.id != e.id) || !c.classes.iter().all(|x| e.classes.contains(x)) { return false }
    if !c.attrs.iter().all(|(a, op, w)| e.attr_atom(*a).is_some_and(|v| attr_matches(v, *op, w))) { return false }
    c.pseudo.iter().all(|p| match p {
        Pc::State(b) => n.state & b != 0,
        Pc::Disabled => is_disabled(t, id, e),
        Pc::Enabled => matches!(e.tag.as_str(), "button" | "input" | "select" | "textarea") && !is_disabled(t, id, e),
        Pc::Checked => e.form.as_ref().is_some_and(|f| f.checked),
        Pc::Empty => n.first.is_none(),
        Pc::First => prev_element(t, id).is_none(),
        Pc::Last => next_element(t, id).is_none(),
        Pc::Only => prev_element(t, id).is_none() && next_element(t, id).is_none(),
        Pc::Nth(a, b) => { let mut i = 1; let mut p = prev_element(t, id); while p.some() { i += 1; p = prev_element(t, p) } nth_is(*a, *b, i) }
        Pc::NthLast(a, b) => { let mut i = 1; let mut p = next_element(t, id); while p.some() { i += 1; p = next_element(t, p) } nth_is(*a, *b, i) }
        Pc::FirstOfType => { let mut p = prev_element(t, id); while p.some() && t[p].element().is_some_and(|x| x.tag != e.tag) { p = prev_element(t, p) } p.is_none() }
        Pc::LastOfType => { let mut p = next_element(t, id); while p.some() && t[p].element().is_some_and(|x| x.tag != e.tag) { p = next_element(t, p) } p.is_none() }
        Pc::Root => n.parent == Id::DOCUMENT,
        Pc::Scope => id == scope || (scope == Id::DOCUMENT && n.parent == Id::DOCUMENT),
        Pc::PlaceholderShown => e.form.as_ref().is_some_and(|f| f.value.is_empty()) && e.attr("placeholder").is_some(),
        Pc::Not(l) => !l.iter().any(|c| matches(t, id, c, scope)),
        Pc::Is(l) => l.iter().any(|c| matches(t, id, c, scope)),
        Pc::Has(l) => l.iter().any(|(comb, c)| has(t, id, *comb, c)),
        Pc::Never => false,
    })
}
fn nth_is(a: i32, b: i32, i: i32) -> bool { if a == 0 { i == b } else { (i - b) % a == 0 && (i - b) / a >= 0 } }
fn has(t: &Tree, id: Id, comb: Comb, c: &Complex) -> bool {
    match comb {
        Comb::Next => { let n = next_element(t, id); n.some() && matches(t, n, c, id) }
        Comb::Later => { let mut n = next_element(t, id); while n.some() { if matches(t, n, c, id) { return true } n = next_element(t, n) } false }
        Comb::Child => t.children(id).any(|k| matches(t, k, c, id)),
        Comb::Descendant => first_match(t, id, &mut |k| matches(t, k, c, id)).some(),
    }
}
/// The first descendant element of `root` in document order that satisfies `f`.
pub fn first_match(t: &Tree, root: Id, f: &mut dyn FnMut(Id) -> bool) -> Id {
    let mut n = t[root].first;
    while n.some() {
        if t[n].element().is_some() && f(n) { return n }
        if t[n].first.some() { n = t[n].first; continue }
        while n.some() && t[n].next.is_none() { n = t[n].parent; if n == root { return Id::NONE } }
        if n.some() { n = t[n].next }
    }
    Id::NONE
}
/// `root.querySelector(list)`.
pub fn query(t: &Tree, root: Id, list: &[Complex]) -> Id { first_match(t, root, &mut |n| list.iter().any(|c| matches(t, n, c, root))) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn specificity_and_parts() {
        let s = |x: &str| parse(x).unwrap().spec;
        assert_eq!(s("#a .b > c:hover::before"), 0x1_0202);
        assert_eq!(s("html[data-boot-destination=\"drive\"]:not([data-app-ready=\"true\"]) #welcome-view"), 0x1_0201);
        assert_eq!(s(".x:has(+ .y:empty)"), 0x300);
        assert_eq!(s("*"), 0);
        let p = parse(".a>.b + .c ~ d e").unwrap().complex.parts;
        assert_eq!(p.iter().map(|x| x.0).skip(1).collect::<Vec<_>>(), [Comb::Descendant, Comb::Later, Comb::Next, Comb::Child]);
        assert!(parse("a:frobnicate").is_err() && parse("").is_err() && parse("a >").is_err());
        assert_eq!(parse(".z::-webkit-slider-thumb").unwrap().pseudo, Some(Target::Vendor));
        assert_eq!(nth("2n + 1"), Some((2, 1)));
        assert_eq!(nth("-n+3"), Some((-1, 3)));
        assert_eq!(split("a, b:is(c, d), [e=\"f,g\"]"), ["a", "b:is(c, d)", "[e=\"f,g\"]"]);
    }
}
