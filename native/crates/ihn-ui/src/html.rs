//! HTML fragments: the markup of `index.html` and every string `ihn-app` inserts. Not a validating parser: it follows
//! the HTML rules those strings rely on (void elements, raw text, implied end tags, entities, foreign SVG content).
use crate::dom::Doc;
use crate::tree::{Id, Kind};
use std::borrow::Cow;

const VOID: [&str; 14] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

pub fn is_void(tag: &str) -> bool { VOID.contains(&tag) }

fn entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&", "lt" => "<", "gt" => ">", "quot" => "\"", "apos" => "'", "nbsp" => "\u{a0}", "middot" => "\u{b7}", "hellip" => "\u{2026}", "times" => "\u{d7}", "mdash" => "\u{2014}", "ndash" => "\u{2013}",
        "copy" => "\u{a9}", "reg" => "\u{ae}", "bull" => "\u{2022}", "larr" => "\u{2190}", "rarr" => "\u{2192}", "uarr" => "\u{2191}", "darr" => "\u{2193}", "lsquo" => "\u{2018}", "rsquo" => "\u{2019}", "ldquo" => "\u{201c}",
        "rdquo" => "\u{201d}", "laquo" => "\u{ab}", "raquo" => "\u{bb}", "check" => "\u{2713}", "deg" => "\u{b0}", "euro" => "\u{20ac}", "thinsp" => "\u{2009}", "shy" => "\u{ad}", "zwj" => "\u{200d}", "zwnj" => "\u{200c}",
        _ => return None,
    })
}
/// Decodes character references.
pub fn unescape(s: &str) -> Cow<'_, str> {
    if !s.contains('&') { return s.into() }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.as_bytes().iter().take(12).position(|c| *c == b';');
        let found = end.and_then(|e| {
            let n = &rest[1..e];
            if let Some(num) = n.strip_prefix('#') {
                let v = num.strip_prefix(['x', 'X']).map_or_else(|| num.parse().ok(), |h| u32::from_str_radix(h, 16).ok())?;
                return char::from_u32(v).map(|c| (c.to_string(), e + 1));
            }
            entity(n).map(|t| (t.to_string(), e + 1))
        });
        match found { Some((t, n)) => { out.push_str(&t); rest = &rest[n..] } None => { out.push('&'); rest = &rest[1..] } }
    }
    out.push_str(rest);
    out.into()
}

/// Does opening `tag` end an open `top`?
fn closes(top: &str, tag: &str) -> bool {
    match top {
        "p" => matches!(tag, "p" | "div" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4" | "section" | "nav" | "header" | "footer" | "main" | "article" | "aside" | "form" | "pre" | "hr" | "dialog" | "details" | "figure" | "li"),
        "li" => tag == "li", "option" => matches!(tag, "option" | "optgroup"), "optgroup" => tag == "optgroup",
        "dt" | "dd" => matches!(tag, "dt" | "dd"),
        _ => false,
    }
}

impl Doc {
    /// Parses `s` and appends its nodes to `parent` (a detached node or one still being built).
    pub(crate) fn parse_into(&mut self, parent: Id, s: &str) {
        let b = s.as_bytes();
        let mut open = vec![parent];
        let mut i = 0;
        let mut text_from = 0;
        while i < b.len() {
            if b[i] != b'<' { i += s[i..].find('<').unwrap_or(b.len() - i); continue }
            let next = b.get(i + 1).copied().unwrap_or(0);
            if !(next.is_ascii_alphabetic() || next == b'/' || next == b'!' || next == b'?') { i += 1; continue }
            self.parse_text(*open.last().unwrap(), &s[text_from..i]);
            if s[i..].starts_with("<!--") { i = s[i + 4..].find("-->").map_or(b.len(), |e| i + e + 7) }
            else if next == b'!' || next == b'?' { i = s[i..].find('>').map_or(b.len(), |e| i + e + 1) }
            else if next == b'/' {
                let e = s[i..].find('>').map_or(b.len(), |e| i + e);
                let name = s[i + 2..e].trim().to_ascii_lowercase();
                if let Some(k) = open.iter().skip(1).rposition(|n| self.tree.tag(*n).eq_ignore_ascii_case(&name)) { open.truncate(k + 1) }
                i = (e + 1).min(b.len());
            } else {
                let e = i + 1 + b[i + 1..].iter().position(|c| c.is_ascii_whitespace() || *c == b'>' || *c == b'/').unwrap_or(b.len() - i - 1);
                let raw = &s[i + 1..e];
                let svg = raw.eq_ignore_ascii_case("svg") || open.last().is_some_and(|n| self.tree.element(*n).is_some_and(|x| x.svg));
                let tag = if raw.bytes().any(|c| c.is_ascii_uppercase()) && !svg { raw.to_ascii_lowercase() } else { raw.to_string() };
                i = e;
                let mut attrs: Vec<(Cow<str>, Cow<str>)> = vec![];
                let mut closed = false;
                loop {
                    while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') { closed = b[i] == b'/'; i += 1 }
                    if i >= b.len() || b[i] == b'>' { i = (i + 1).min(b.len()); break }
                    closed = false;
                    let e = i + b[i..].iter().position(|c| c.is_ascii_whitespace() || matches!(c, b'=' | b'>' | b'/')).unwrap_or(b.len() - i);
                    let name: Cow<str> = if svg { s[i..e].into() } else { s[i..e].to_ascii_lowercase().into() };
                    i = e;
                    while i < b.len() && b[i].is_ascii_whitespace() { i += 1 }
                    let mut value: Cow<str> = "".into();
                    if b.get(i) == Some(&b'=') {
                        i += 1;
                        while i < b.len() && b[i].is_ascii_whitespace() { i += 1 }
                        let (from, e) = match b.get(i) {
                            Some(q @ (b'"' | b'\'')) => (i + 1, i + 1 + b[i + 1..].iter().position(|c| c == q).unwrap_or(b.len() - i - 1)),
                            _ => (i, i + b[i..].iter().position(|c| c.is_ascii_whitespace() || *c == b'>').unwrap_or(b.len() - i)),
                        };
                        value = unescape(&s[from..e]);
                        i = if from == i { e } else { (e + 1).min(b.len()) };
                    }
                    if name.is_empty() { i += 1; continue }
                    if !attrs.iter().any(|a| a.0 == name) { attrs.push((name, value)) }
                }
                while open.len() > 1 && closes(self.tree.tag(*open.last().unwrap()), &tag) { open.pop(); }
                // A whole document: its <html> and <body> are the ones every document has.
                let top = match tag.as_str() { "html" if parent == Id::DOCUMENT => Some(Id::HTML), "body" if parent == Id::DOCUMENT => Some(Id::BODY), _ => None };
                let node = top.unwrap_or_else(|| self.new_element(&tag, svg));
                for (k, v) in &attrs { self.set_attr_quiet(node, k, v) }
                if top.is_none() { self.append_quiet(*open.last().unwrap(), node) } else if node == Id::BODY { open.truncate(2) }
                self.element_done(node);
                if matches!(tag.as_str(), "script" | "style" | "textarea" | "title") && !svg {
                    let end = s[i..].to_ascii_lowercase_find(&format!("</{tag}")).map_or(b.len(), |e| i + e);
                    let t = &s[i..end];
                    if tag == "textarea" { let t = unescape(t); self.append_text(node, t.strip_prefix('\n').unwrap_or(&t)) } else if tag != "style" { self.append_text(node, t) }
                    i = s[end..].find('>').map_or(b.len(), |e| end + e + 1);
                    self.element_done(node);
                } else if !(is_void(&tag) && !svg || svg && closed) { open.push(node) }
            }
            text_from = i;
        }
        self.parse_text(*open.last().unwrap(), &s[text_from.min(s.len())..]);
    }
    fn parse_text(&mut self, parent: Id, s: &str) {
        if s.is_empty() || parent == Id::DOCUMENT || parent == Id::HTML { return }
        let t = unescape(s);
        self.append_text(parent, &t)
    }
    fn append_text(&mut self, parent: Id, s: &str) {
        if s.is_empty() { return }
        let t = self.tree.alloc(Kind::Text(s.into()));
        self.append_quiet(parent, t);
    }
}
trait FindLower { fn to_ascii_lowercase_find(&self, what: &str) -> Option<usize>; }
impl FindLower for str {
    fn to_ascii_lowercase_find(&self, what: &str) -> Option<usize> {
        // `what` starts with `<`, which is rare in scripts and styles.
        self.match_indices('<').map(|m| m.0).find(|i| self.as_bytes()[*i..].get(..what.len()).is_some_and(|w| w.eq_ignore_ascii_case(what.as_bytes())))
    }
}

/// `outerHTML`, for tests and the e2e bridge.
pub fn serialize(t: &crate::tree::Tree, id: Id, out: &mut String) {
    let esc = |s: &str, quote: bool| { let s = s.replace('&', "&amp;").replace('\u{a0}', "&nbsp;"); if quote { s.replace('"', "&quot;") } else { s.replace('<', "&lt;").replace('>', "&gt;") } };
    match &t[id].kind {
        Kind::Text(s) => out.push_str(&if matches!(t.tag(t[id].parent), "script" | "style") { s.to_string() } else { esc(s, false) }),
        Kind::Element(e) => {
            out.push('<'); out.push_str(e.tag.as_str());
            for (k, v) in &e.attrs { if k.as_str().starts_with("-ihn") { continue } out.push(' '); out.push_str(k.as_str()); out.push_str("=\""); out.push_str(&esc(v, true)); out.push('"') }
            out.push('>');
            if is_void(e.tag.as_str()) { return }
            for c in t.children(id) { serialize(t, c, out) }
            out.push_str("</"); out.push_str(e.tag.as_str()); out.push('>')
        }
        _ => for c in t.children(id) { serialize(t, c, out) },
    }
}
/// The stylesheets of a page in document order: the text of `<style>` elements, `None` for each linked one.
pub fn sheets(html: &str) -> Vec<Option<&str>> {
    let mut v = vec![];
    let mut at = 0;
    while let Some(i) = html[at..].find('<') {
        let i = at + i;
        let rest = &html[i..];
        at = i + 1;
        let Some(close) = rest.find('>') else { break };
        if rest.starts_with("<style") {
            let Some(e) = rest[close..].find("</style") else { break };
            v.push(Some(&rest[close + 1..close + e]));
            at = i + close + e;
        } else if rest.starts_with("<script") { at = i + rest.find("</script").unwrap_or(close) }
        else if rest.starts_with("<!--") { at = i + rest.find("-->").unwrap_or(close) }
        else if rest.starts_with("<link") && rest[..close].contains("rel=\"stylesheet\"") { v.push(None) }
    }
    v
}
