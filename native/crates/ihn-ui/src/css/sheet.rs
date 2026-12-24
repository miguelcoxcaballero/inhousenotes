//! Stylesheets: rules, media queries, `@keyframes`, `@property`.
use super::props::{name, Name, Short, Work, IGNORED};
use super::selector::{parse, split, Selector, Target};
use super::token::{tokenize, Tok};
use super::value::{Cur, Easing, Env};
use crate::tree::{Atom, Media, Viewport};
use std::collections::HashMap;
use std::rc::Rc;

/// Something of the stylesheets or markup that does not do what a browser does with it.
#[derive(Clone, PartialEq, Debug)]
pub struct Diagnostic {
    /// `None`: not supported. `Some`: why it needs nothing here.
    pub reason: Option<&'static str>,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Decl {
    pub name: Name,
    pub toks: Rc<[Tok]>,
    /// The text of a custom property's value.
    pub raw: Option<Rc<str>>,
    /// Contains `var()` or `env()`.
    pub sub: bool,
    pub important: bool,
}
pub struct Rule { pub sel: Selector, pub decls: Rc<[Decl]>, /** Index in `media`; 0 = always. */ pub media: u16 }
pub struct Keyframe { pub at: f64, pub decls: Rc<[Decl]>, pub easing: Option<Easing> }
/// `@property`: the initial value; only `<angle>` and numbers are interpolated.
pub struct Registered { pub name: Atom, pub initial: Rc<[Tok]>, pub raw: Rc<str>, pub inherits: bool }

#[derive(Default)]
pub struct Sheets {
    pub rules: Vec<Rule>,
    pub media: Vec<Query>,
    pub keyframes: HashMap<Atom, Rc<[Keyframe]>>,
    pub registered: Vec<Registered>,
    pub diagnostics: Vec<Diagnostic>,
    /// Declarations read so far, by the hash of their text; only while parsing.
    seen: crate::hash::Map<u64, (Box<str>, Box<str>, Decl)>,
}

/// A media query list: any alternative with every condition true.
#[derive(Clone, PartialEq, Debug)]
pub struct Query(Vec<Vec<Cond>>);
#[derive(Clone, PartialEq, Debug)]
enum Cond { MinWidth(f64), MaxWidth(f64), MinHeight(f64), MaxHeight(f64), Dark(bool), Reduce(bool), Hover(bool), AnyHover(bool), /** 0 none, 1 coarse, 2 fine */ Pointer(u8), Portrait(bool), Never }
impl Query {
    pub fn parse(s: &str) -> Result<Query, String> {
        let mut any = vec![];
        for q in split(s) {
            let mut all = vec![];
            for part in q.split(" and ").flat_map(|p| if let Some(r) = p.trim().strip_prefix("and") { vec![r.trim()] } else { vec![p.trim()] }) {
                let Some(inner) = part.strip_prefix('(').and_then(|p| p.strip_suffix(')')) else {
                    match part.strip_prefix("only ").unwrap_or(part) { "screen" | "all" | "" => {} "print" | "speech" => all.push(Cond::Never), _ => return Err(s.into()) }
                    continue;
                };
                let (k, v) = inner.split_once(':').map_or((inner.trim(), ""), |(k, v)| (k.trim(), v.trim()));
                let px = || -> Result<f64, String> { let env = Env::default(); Cur::new(&tokenize(v), &env).px().map(|v| v as f64).ok_or_else(|| s.to_string()) };
                all.push(match (k, v) {
                    ("min-width", _) => Cond::MinWidth(px()?), ("max-width", _) => Cond::MaxWidth(px()?), ("min-height", _) => Cond::MinHeight(px()?), ("max-height", _) => Cond::MaxHeight(px()?),
                    ("prefers-color-scheme", v) => Cond::Dark(v == "dark"), ("prefers-reduced-motion", v) => Cond::Reduce(v != "no-preference"),
                    ("hover", v) => Cond::Hover(v != "none"), ("any-hover", v) => Cond::AnyHover(v != "none"),
                    ("pointer" | "any-pointer", v) => Cond::Pointer(match v { "none" => 0, "coarse" => 1, _ => 2 }), ("orientation", v) => Cond::Portrait(v == "portrait"),
                    ("display-mode", v) => if v == "browser" { continue } else { Cond::Never }
                    _ => return Err(s.into()),
                });
            }
            any.push(all);
        }
        Ok(Query(any))
    }
    pub fn matches(&self, vp: &Viewport, m: &Media) -> bool {
        self.0.iter().any(|all| all.iter().all(|c| match *c {
            Cond::MinWidth(v) => vp.w as f64 >= v, Cond::MaxWidth(v) => vp.w as f64 <= v, Cond::MinHeight(v) => vp.h as f64 >= v, Cond::MaxHeight(v) => vp.h as f64 <= v,
            Cond::Dark(v) => m.dark == v, Cond::Reduce(v) => m.reduced_motion == v, Cond::Hover(v) | Cond::AnyHover(v) => m.hover == v,
            Cond::Pointer(v) => v == if m.fine_pointer { 2 } else { 1 }, Cond::Portrait(v) => (vp.h >= vp.w) == v, Cond::Never => false,
        }))
    }
}

/// End of the block or statement that starts at `i`: the index of the first top-level `stop` byte.
fn until(s: &str, mut i: usize, stops: &[u8]) -> usize {
    /// The bytes that mean something here.
    const SPECIAL: [bool; 256] = {
        let (mut t, mut i, k) = ([false; 256], 0, b"\"'/(){}[]\\;,");
        while i < k.len() { t[k[i] as usize] = true; i += 1 }
        t
    };
    let b = s.as_bytes();
    let mut depth = 0;
    while i < b.len() {
        let c = b[i];
        if !SPECIAL[c as usize] { i += 1; continue }
        if depth == 0 && stops.contains(&c) { return i }
        match c {
            b'"' | b'\'' => { i += 1; while i < b.len() && b[i] != c { i += 1 + (b[i] == b'\\') as usize } }
            b'/' if b.get(i + 1) == Some(&b'*') => { i = s[i + 2..].find("*/").map_or(b.len(), |e| i + e + 4); continue }
            // An unquoted url() may hold any of the stop characters.
            b'(' => {
                if i >= 3 && s.is_char_boundary(i - 3) && s[i - 3..i].eq_ignore_ascii_case("url") && !matches!(s[i + 1..].trim_start().as_bytes().first(), Some(b'"' | b'\'')) {
                    i = s[i..].find(')').map_or(b.len(), |e| i + e + 1);
                    continue;
                }
                depth += 1
            }
            b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => depth -= 1,
            b'\\' => i += 1,
            _ => {}
        }
        i += 1;
    }
    b.len()
}
fn skip(s: &str, mut i: usize) -> usize {
    let b = s.as_bytes();
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() { i += 1 }
        if s[i..].starts_with("/*") { i = s[i + 2..].find("*/").map_or(b.len(), |e| i + e + 4) } else { return i }
    }
}

/// Parses one declaration's value. `None`: empty.
pub fn decl(prop: &str, value: &str) -> Option<Decl> {
    let mut value = value.trim();
    let n = if prop.starts_with("--") { name(prop) } else if prop.bytes().any(|c| c.is_ascii_uppercase()) { name(&prop.to_ascii_lowercase()) } else { name(prop) };
    let mut important = false;
    if let Some(i) = value.rfind('!') { if value[i + 1..].trim().eq_ignore_ascii_case("important") { important = true; value = value[..i].trim_end() } }
    if value.is_empty() && !matches!(n, Name::Custom(_)) { return None }
    let toks: Rc<[Tok]> = tokenize(value).into();
    let sub = toks.iter().any(|t| matches!(t, Tok::Func("var" | "env")));
    Some(Decl { name: n, toks, raw: matches!(n, Name::Custom(_)).then(|| value.into()), sub, important })
}
/// A declaration list without its braces; `f` gets the text of each name and value.
pub fn declarations(s: &str, mut f: impl FnMut(&str, &str)) {
    let mut i = skip(s, 0);
    while i < s.len() {
        let e = until(s, i, b";");
        if let Some((k, v)) = s[i..e].split_once(':') { f(k.trim(), v) }
        i = skip(s, (e + 1).min(s.len()));
    }
}

impl Sheets {
    pub fn new(css: &[&str]) -> Sheets {
        let mut s = Sheets { media: vec![Query(vec![vec![]])], ..Default::default() };
        for c in css { s.block(c, 0) }
        s.seen = Default::default();
        s
    }
    fn report(&mut self, text: String, reason: Option<&'static str>) {
        let d = Diagnostic { reason, text };
        if !self.diagnostics.contains(&d) { self.diagnostics.push(d) }
    }
    fn block(&mut self, s: &str, media: u16) {
        let mut i = skip(s, 0);
        while i < s.len() {
            let open = until(s, i, b"{;}");
            if open >= s.len() || s.as_bytes()[open] != b'{' {
                if s.as_bytes()[i] == b'@' && !s[i..].starts_with("@charset") { self.report(s[i..open].to_string(), None) }
                i = skip(s, (open + 1).min(s.len()));
                continue;
            }
            let close = until(s, open + 1, b"}");
            let (head, body) = (s[i..open].trim(), &s[open + 1..close]);
            i = skip(s, (close + 1).min(s.len()));
            if let Some(at) = head.strip_prefix('@') {
                let k = at.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(at.len());
                let (kind, rest) = (&at[..k], at[k..].trim());
                match kind {
                    "media" => match Query::parse(rest) {
                        Ok(q) if media == 0 => {
                            let m = self.media.iter().position(|x| *x == q).unwrap_or_else(|| { self.media.push(q); self.media.len() - 1 });
                            self.block(body, m as u16)
                        }
                        Ok(q) => {
                            // Nested: the conjunction of both.
                            let outer = self.media[media as usize].clone();
                            let both = Query(outer.0.iter().flat_map(|a| q.0.iter().map(move |b| a.iter().chain(b).cloned().collect())).collect());
                            self.media.push(both);
                            self.block(body, self.media.len() as u16 - 1)
                        }
                        Err(e) => self.report(format!("@media {e}"), None),
                    },
                    "supports" => self.block(body, media),
                    "keyframes" | "-webkit-keyframes" => self.frames(Atom::new(rest), body),
                    "property" => {
                        let (mut initial, mut inherits) = (String::new(), true);
                        declarations(body, |k, v| match k { "initial-value" => initial = v.trim().into(), "inherits" => inherits = v.trim() == "true", _ => {} });
                        self.registered.push(Registered { name: Atom::new(rest), initial: tokenize(&initial).into(), raw: initial.as_str().into(), inherits });
                    }
                    "font-face" => self.report("@font-face".into(), Some("fonts are in the package")),
                    _ => self.report(format!("@{at}"), None),
                }
                continue;
            }
            let decls = self.decls(body, head);
            let decls: Rc<[Decl]> = decls.into();
            for sel in split(head) {
                match parse(sel) {
                    Ok(Selector { pseudo: Some(Target::Vendor), .. }) => self.report(sel.to_string(), Some(if sel.contains("scrollbar") { "Android scrollbars are overlays drawn by nothing here" } else if sel.contains("slider") { "the range input draws its own thumb" } else { "vendor pseudo element of another engine" })),
                    Ok(sel) => self.rules.push(Rule { sel, decls: decls.clone(), media }),
                    // An invalid selector drops the whole rule.
                    Err(e) => { self.report(format!("selector {e}"), None); break }
                }
            }
        }
    }
    fn decls(&mut self, body: &str, head: &str) -> Vec<Decl> {
        let mut out: Vec<Decl> = vec![];
        let mut bad = vec![];
        declarations(body, |k, v| {
            // Two thirds of the declarations of the stylesheets repeat an earlier one, letter by letter.
            let hash = { use std::hash::Hasher; let mut h = crate::hash::Fx::default(); h.write(k.as_bytes()); h.write_u8(0); h.write(v.as_bytes()); h.finish() };
            if let Some((_, _, d)) = self.seen.get(&hash).filter(|s| &*s.0 == k && &*s.1 == v) { out.push(d.clone()); return }
            let Some(d) = decl(k, v) else { return };
            match d.name {
                Name::Unknown => bad.push((format!("{head} {{ {k}:{v} }}"), None)),
                Name::Ignored => bad.push((k.to_string(), IGNORED.iter().find(|i| i.0 == k).map(|i| i.1))),
                _ => if d.sub || valid(&d) { self.seen.insert(hash, (k.into(), v.into(), d.clone())); out.push(d) } else { bad.push((format!("{head} {{ {k}:{v} }}"), None)) },
            }
        });
        for (t, r) in bad { self.report(t, r) }
        out
    }
    fn frames(&mut self, name: Atom, body: &str) {
        let mut list: Vec<Keyframe> = vec![];
        let mut i = skip(body, 0);
        while i < body.len() {
            let open = until(body, i, b"{");
            if open >= body.len() { break }
            let close = until(body, open + 1, b"}");
            let head = body[i..open].trim();
            let mut decls = self.decls(&body[open + 1..close], head);
            let mut easing = None;
            decls.retain(|d| {
                if d.name == Name::Short(Short::AnimationTiming) { let env = Env::default(); easing = Cur::new(&d.toks, &env).easing(); false } else { true }
            });
            let decls: Rc<[Decl]> = decls.into();
            for k in head.split(',') {
                let at = match k.trim() { "from" => 0.0, "to" => 1.0, k => match k.strip_suffix('%').and_then(|k| k.trim().parse::<f64>().ok()) { Some(v) => v / 100.0, None => continue } };
                list.push(Keyframe { at, decls: decls.clone(), easing });
            }
            i = skip(body, (close + 1).min(body.len()));
        }
        list.sort_by(|a, b| a.at.total_cmp(&b.at));
        self.keyframes.insert(name, list.into());
    }
}
/// Whether the value parses for its property (it holds no `var()`).
pub fn valid(d: &Decl) -> bool {
    if matches!(d.name, Name::Custom(_)) { return true }
    // One scratch style for all of them: whether a value parses does not depend on the others.
    thread_local!(static WORK: std::cell::RefCell<Work<'static>> = {
        let base: &'static (crate::computed::Computed, super::props::Extra) = Box::leak(Box::default());
        std::cell::RefCell::new(Work::new(&base.0, &base.1, Env::default()))
    });
    WORK.with_borrow_mut(|w| w.early(d.name, &d.toks) && w.apply(d.name, &d.toks))
}
/// The declarations of an inline `style` attribute.
pub fn inline(s: &str) -> Vec<(String, Decl)> {
    let mut v = vec![];
    declarations(s, |k, t| if let Some(d) = decl(k, t).filter(|d| !matches!(d.name, Name::Unknown | Name::Ignored) && (d.sub || valid(d))) { v.push((k.to_string(), d)) });
    v
}
/// The text of a token list, for `getPropertyValue`.
pub fn text(t: &[Tok]) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    for (i, k) in t.iter().enumerate() {
        let glue = i == 0 || matches!(k, Tok::Comma | Tok::Close) || matches!(t[i - 1], Tok::Func(_) | Tok::Open);
        if !glue { s.push(' ') }
        let _ = match k {
            Tok::Ident(v) => write!(s, "{v}"), Tok::Func(v) => write!(s, "{v}("), Tok::Open => write!(s, "("), Tok::Close => write!(s, ")"), Tok::Hash(v) => write!(s, "#{v}"),
            Tok::Str(v) => write!(s, "\"{v}\""), Tok::Url(v) => write!(s, "url(\"{v}\")"), Tok::Num(v) => write!(s, "{v}"), Tok::Pct(v) => write!(s, "{v}%"),
            Tok::Dim(v, u) => write!(s, "{v}{}", format!("{u:?}").to_ascii_lowercase()), Tok::Comma => write!(s, ","), Tok::Slash => write!(s, "/"), Tok::Delim(c) => write!(s, "{c}"),
        };
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules_media_and_urls() {
        let s = Sheets::new(&["/* x */ a{color:red;background:url(data:image/svg+xml;utf8,<svg>{;}</svg>) no-repeat} @media (max-width:720px){ b,c{width:1px} } @keyframes k{from{opacity:0}50%,60%{opacity:.5;animation-timing-function:ease-in}to{opacity:1}}"]);
        assert_eq!(s.rules.len(), 3);
        assert_eq!(s.rules[0].decls.len(), 2);
        assert_eq!((s.rules[0].media, s.rules[1].media), (0, 1));
        assert_eq!(s.keyframes[&Atom::new("k")].iter().map(|k| k.at).collect::<Vec<_>>(), [0.0, 0.5, 0.6, 1.0]);
        assert!(s.diagnostics.is_empty(), "{:?}", s.diagnostics);
        let vp = Viewport { w: 720.0, h: 300.0, dpr: 1.0, safe: [0.0; 4] };
        assert!(s.media[1].matches(&vp, &Media::default()));
        assert!(!s.media[1].matches(&Viewport { w: 721.0, ..vp }, &Media::default()));
        let q = Query::parse("(hover: none), (pointer: coarse)").unwrap();
        assert!(q.matches(&vp, &Media::default()) && !q.matches(&vp, &Media { hover: true, fine_pointer: true, ..Default::default() }));
    }
    #[test]
    fn invalid_declarations_are_reported_and_dropped() {
        let s = Sheets::new(&["a{width:12foo;height:100vh;height:100svh;frob:1;-webkit-tap-highlight-color:transparent} x:unknown,y{color:red}"]);
        let t: Vec<_> = s.diagnostics.iter().map(|d| (d.text.as_str(), d.reason.is_some())).collect();
        assert_eq!(t, [("a { width:12foo }", false), ("a { frob:1 }", false), ("-webkit-tap-highlight-color", true), ("selector x:unknown", false)]);
        assert_eq!(s.rules.len(), 1);
        assert_eq!(s.rules[0].decls.len(), 2);
    }
}
