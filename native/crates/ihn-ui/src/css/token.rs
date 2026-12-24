//! CSS tokens of property values. White space is dropped: no value grammar used here depends on it (a `-` between
//! spaces is a delimiter, `-1px` is a number, as CSS requires around operators in `calc()`).
use crate::tree::Atom;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit { Px, Em, Rem, Ex, Ch, Vw, Vh, Svh, Dvh, Vmin, Vmax, Cqi, Cqw, Pt, Cm, Mm, In, Pc, Deg, Rad, Turn, Grad, S, Ms, Fr, Other }

#[derive(Clone, PartialEq, Debug)]
pub enum Tok {
    Ident(&'static str),
    /// `name(`; its arguments run to the matching [`Tok::Close`].
    Func(&'static str),
    Open,
    Close,
    Hash(Rc<str>),
    Str(Rc<str>),
    Url(Rc<str>),
    Num(f64),
    Pct(f64),
    Dim(f64, Unit),
    Comma,
    Slash,
    Delim(char),
}

pub fn unit(s: &str) -> Unit {
    use Unit::*;
    let mut b = [0u8; 5];
    let n = s.len().min(5);
    b[..n].copy_from_slice(&s.as_bytes()[..n]);
    b.make_ascii_lowercase();
    match &b[..n] {
        b"px" => Px, b"em" => Em, b"rem" => Rem, b"ex" => Ex, b"ch" => Ch, b"vw" => Vw, b"vh" | b"lvh" => Vh, b"svh" => Svh, b"dvh" => Dvh,
        b"vmin" => Vmin, b"vmax" => Vmax, b"cqi" => Cqi, b"cqw" => Cqw, b"pt" => Pt, b"cm" => Cm, b"mm" => Mm, b"in" => In, b"pc" => Pc,
        b"deg" => Deg, b"rad" => Rad, b"turn" => Turn, b"grad" => Grad, b"s" => S, b"ms" => Ms, b"fr" => Fr, _ => Other,
    }
}

pub(crate) fn is_name_start(c: u8) -> bool { c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 }
pub(crate) fn is_name(c: u8) -> bool { is_name_start(c) || c.is_ascii_digit() || c == b'-' }

/// Reads a name with escapes from `s[i..]`; returns it and the end.
pub(crate) fn name(s: &str, mut i: usize) -> (std::borrow::Cow<'_, str>, usize) {
    let b = s.as_bytes();
    let start = i;
    while i < b.len() && is_name(b[i]) { i += 1 }
    if i >= b.len() || b[i] != b'\\' { return (s[start..i].into(), i) }
    let mut out = s[start..i].to_string();
    while i < b.len() {
        if is_name(b[i]) { let c = s[i..].chars().next().unwrap(); out.push(c); i += c.len_utf8() }
        else if b[i] == b'\\' { let (c, e) = escape(s, i); out.push(c); i = e }
        else { break }
    }
    (out.into(), i)
}
/// The character escaped at `s[i] == '\\'` and the end.
pub(crate) fn escape(s: &str, i: usize) -> (char, usize) {
    let b = s.as_bytes();
    let mut j = i + 1;
    while j < b.len() && j < i + 7 && b[j].is_ascii_hexdigit() { j += 1 }
    if j > i + 1 {
        let c = u32::from_str_radix(&s[i + 1..j], 16).ok().and_then(char::from_u32).filter(|c| *c != '\0').unwrap_or('\u{fffd}');
        if j < b.len() && b[j].is_ascii_whitespace() { j += 1 }
        return (c, j);
    }
    s[i + 1..].chars().next().map_or(('\u{fffd}', i + 1), |c| (c, i + 1 + c.len_utf8()))
}
/// The string that starts with the quote at `s[i]`, and the end.
pub(crate) fn string(s: &str, i: usize) -> (Rc<str>, usize) {
    let b = s.as_bytes();
    let q = b[i];
    let mut j = i + 1;
    while j < b.len() && b[j] != q && b[j] != b'\\' { j += 1 }
    if j >= b.len() || b[j] == q { return (s[i + 1..j].into(), (j + 1).min(b.len())) }
    let mut out = s[i + 1..j].to_string();
    while j < b.len() && b[j] != q {
        if b[j] == b'\\' {
            if b.get(j + 1) == Some(&b'\n') { j += 2; continue }
            let (c, e) = escape(s, j);
            out.push(c);
            j = e;
        } else { let c = s[j..].chars().next().unwrap(); out.push(c); j += c.len_utf8() }
    }
    (out.into(), (j + 1).min(b.len()))
}

fn intern(s: &str) -> &'static str { Atom::new(s).as_str() }
fn intern_lower(s: &str) -> &'static str { if s.bytes().any(|c| c.is_ascii_uppercase()) { intern(&s.to_ascii_lowercase()) } else { intern(s) } }

pub fn tokenize(s: &str) -> Vec<Tok> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(4);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let at = |k: usize| b.get(i + k).copied().unwrap_or(0);
        match c {
            b' ' | b'\n' | b'\t' | b'\r' | 0x0c => i += 1,
            b'/' if at(1) == b'*' => i = s[i + 2..].find("*/").map_or(b.len(), |e| i + e + 4),
            b'"' | b'\'' => { let (t, e) = string(s, i); out.push(Tok::Str(t)); i = e }
            b'#' if is_name(at(1)) => { let (t, e) = name(s, i + 1); out.push(Tok::Hash(t.as_ref().into())); i = e }
            b'(' => { out.push(Tok::Open); i += 1 }
            b')' => { out.push(Tok::Close); i += 1 }
            b',' => { out.push(Tok::Comma); i += 1 }
            b'/' => { out.push(Tok::Slash); i += 1 }
            b'0'..=b'9' => i = number(s, i, &mut out),
            b'.' if at(1).is_ascii_digit() => i = number(s, i, &mut out),
            b'+' | b'-' if at(1).is_ascii_digit() || (at(1) == b'.' && at(2).is_ascii_digit()) => i = number(s, i, &mut out),
            _ if is_name_start(c) || c == b'\\' || (c == b'-' && (is_name_start(at(1)) || at(1) == b'-' || at(1) == b'\\')) => {
                let (t, e) = name(s, i);
                i = e;
                if b.get(i) == Some(&b'(') {
                    i += 1;
                    if t.eq_ignore_ascii_case("url") {
                        while i < b.len() && b[i].is_ascii_whitespace() { i += 1 }
                        let u: Rc<str>;
                        if i < b.len() && (b[i] == b'"' || b[i] == b'\'') { (u, i) = string(s, i) }
                        else {
                            let e = s[i..].find(')').map_or(b.len(), |e| i + e);
                            u = s[i..e].trim_end().into();
                            i = e;
                        }
                        i = s[i..].find(')').map_or(b.len(), |e| i + e + 1);
                        out.push(Tok::Url(u));
                    } else { out.push(Tok::Func(intern_lower(&t))) }
                } else if t.starts_with("--") { out.push(Tok::Ident(intern(&t))) } else { out.push(Tok::Ident(intern(&t))) }
            }
            _ => { let ch = s[i..].chars().next().unwrap(); out.push(Tok::Delim(ch)); i += ch.len_utf8() }
        }
    }
    out
}

fn number(s: &str, start: usize, out: &mut Vec<Tok>) -> usize {
    let b = s.as_bytes();
    let mut i = start;
    if b[i] == b'+' || b[i] == b'-' { i += 1 }
    while i < b.len() && b[i].is_ascii_digit() { i += 1 }
    if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() { i += 1; while i < b.len() && b[i].is_ascii_digit() { i += 1 } }
    if i < b.len() && (b[i] | 32) == b'e' {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') { j += 1 }
        if j < b.len() && b[j].is_ascii_digit() { i = j; while i < b.len() && b[i].is_ascii_digit() { i += 1 } }
    }
    let v: f64 = s[start..i].parse().unwrap_or(0.0);
    if i < b.len() && b[i] == b'%' { out.push(Tok::Pct(v)); return i + 1 }
    if i < b.len() && (is_name_start(b[i]) || (b[i] == b'-' && b.get(i + 1).is_some_and(|c| is_name_start(*c)))) {
        let (u, e) = name(s, i);
        out.push(Tok::Dim(v, unit(&u)));
        return e;
    }
    out.push(Tok::Num(v));
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tokens() {
        use Tok::*;
        assert_eq!(tokenize("calc(-1px - (var(--a-b) / 2))"), [
            Func("calc"), Dim(-1.0, Unit::Px), Delim('-'), Open, Func("var"), Ident("--a-b"), Close, Slash, Num(2.0), Close, Close]);
        assert_eq!(tokenize("url( a.png ) url('b)c') #fff8 .5s 1e2 50%/2"), [
            Url("a.png".into()), Url("b)c".into()), Hash("fff8".into()), Dim(0.5, Unit::S), Num(100.0), Pct(50.0), Slash, Num(2.0)]);
        assert_eq!(tokenize("\"\\201c x\\\"\" !important /* c */ -webkit-box"), [Str("\u{201c}x\"".into()), Delim('!'), Ident("important"), Ident("-webkit-box")]);
    }
}
