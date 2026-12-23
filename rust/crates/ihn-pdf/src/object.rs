//! PDF objects: the value tree, a tolerant parser over a window of the file, and the serialiser.

use crate::filter::hex_value;

/// An indirect reference.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ref {
    pub num: u32,
    pub gen: u16,
}

/// A PDF value. Names and strings are the decoded bytes.
#[derive(Clone, PartialEq, Debug, Default)]
pub enum Obj {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Str(Vec<u8>),
    Name(Vec<u8>),
    Array(Vec<Obj>),
    Dict(Dict),
    Ref(Ref),
}

impl Obj {
    pub fn name(s: &str) -> Obj { Obj::Name(s.as_bytes().to_vec()) }
    pub fn reference(num: u32) -> Obj { Obj::Ref(Ref { num, gen: 0 }) }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Obj::Int(v) => Some(*v),
            // Some writers print integers as reals.
            Obj::Real(v) if v.is_finite() => Some(*v as i64),
            _ => None,
        }
    }
    pub fn as_num(&self) -> Option<f64> {
        match self {
            Obj::Int(v) => Some(*v as f64),
            Obj::Real(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_name(&self) -> Option<&[u8]> { if let Obj::Name(n) = self { Some(n) } else { None } }
    pub fn as_str(&self) -> Option<&[u8]> { if let Obj::Str(s) = self { Some(s) } else { None } }
    pub fn as_dict(&self) -> Option<&Dict> { if let Obj::Dict(d) = self { Some(d) } else { None } }
    pub fn as_array(&self) -> Option<&[Obj]> { if let Obj::Array(a) = self { Some(a) } else { None } }
    pub fn as_ref(&self) -> Option<Ref> { if let Obj::Ref(r) = self { Some(*r) } else { None } }
    pub fn is_name(&self, s: &str) -> bool { self.as_name() == Some(s.as_bytes()) }
}

/// A dictionary in file order; keys are unique (the last definition wins).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Dict(pub Vec<(Vec<u8>, Obj)>);

static NULL: Obj = Obj::Null;

impl Dict {
    pub fn new() -> Dict { Dict(Vec::new()) }
    /// The value of `key`, `Null` when missing.
    pub fn get(&self, key: &str) -> &Obj { self.0.iter().find(|e| e.0 == key.as_bytes()).map_or(&NULL, |e| &e.1) }
    pub fn has(&self, key: &str) -> bool { self.0.iter().any(|e| e.0 == key.as_bytes()) }
    pub fn set(&mut self, key: &str, v: Obj) {
        match self.0.iter_mut().find(|e| e.0 == key.as_bytes()) {
            Some(e) => e.1 = v,
            None => self.0.push((key.as_bytes().to_vec(), v)),
        }
    }
    pub fn remove(&mut self, key: &str) -> Option<Obj> {
        let at = self.0.iter().position(|e| e.0 == key.as_bytes())?;
        Some(self.0.remove(at).1)
    }
    /// Builder form of [`Dict::set`].
    pub fn with(mut self, key: &str, v: Obj) -> Dict {
        self.set(key, v);
        self
    }
    fn dedup(&mut self) {
        let n = self.0.len();
        if n < 2 {
            return;
        }
        // Sorted positions by key, latest first: every later one of an equal run is stale.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_unstable_by(|&a, &b| self.0[a].0.cmp(&self.0[b].0).then(b.cmp(&a)));
        let stale: Vec<usize> = order.windows(2).filter(|w| self.0[w[0]].0 == self.0[w[1]].0).map(|w| w[1]).collect();
        if !stale.is_empty() {
            let mut keep = vec![true; n];
            stale.iter().for_each(|&i| keep[i] = false);
            let mut it = keep.iter();
            self.0.retain(|_| *it.next().unwrap_or(&true));
        }
    }
}

pub fn is_space(b: u8) -> bool { matches!(b, 0 | 9 | 10 | 12 | 13 | 32) }
pub fn is_delim(b: u8) -> bool { matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%') }
fn is_regular(b: u8) -> bool { !is_space(b) && !is_delim(b) }

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ParseError {
    /// The window ended inside the value; retry with a larger one.
    Short,
    Bad,
}

/// Containers nested deeper than this are refused.
const MAX_DEPTH: u32 = 64;

/// Parser over `d[p..]`. `eof`: the window reaches the end of the data, so nothing more will come.
pub struct Parser<'a> {
    pub d: &'a [u8],
    pub p: usize,
    pub eof: bool,
}

type Parsed<T> = Result<T, ParseError>;

impl Parser<'_> {
    fn end<T>(&self) -> Parsed<T> { Err(if self.eof { ParseError::Bad } else { ParseError::Short }) }
    fn peek(&self, n: usize) -> Option<u8> { self.d.get(self.p + n).copied() }

    /// Skips white space and comments.
    pub fn space(&mut self) {
        while let Some(b) = self.peek(0) {
            if b == b'%' {
                while self.peek(0).is_some_and(|b| b != 10 && b != 13) {
                    self.p += 1;
                }
            } else if is_space(b) {
                self.p += 1;
            } else {
                return;
            }
        }
    }

    /// Consumes `word` when it is next (after white space).
    pub fn keyword(&mut self, word: &[u8]) -> Parsed<bool> {
        self.space();
        if self.d[self.p..].starts_with(word) {
            self.p += word.len();
            return Ok(true);
        }
        if self.d.len() - self.p < word.len() && !self.eof {
            return Err(ParseError::Short);
        }
        Ok(false)
    }

    /// An unsigned integer token (after white space).
    pub fn uint(&mut self) -> Parsed<u64> {
        self.space();
        let from = self.p;
        let mut v = 0u64;
        while let Some(b @ b'0'..=b'9') = self.peek(0) {
            v = v.saturating_mul(10).saturating_add((b - b'0') as u64);
            self.p += 1;
        }
        match self.peek(0) {
            None if !self.eof => Err(ParseError::Short),
            _ if self.p == from => Err(ParseError::Bad),
            _ => Ok(v),
        }
    }

    fn number(&mut self) -> Parsed<Obj> {
        let from = self.p;
        let (mut neg, mut int, mut frac, mut scale, mut real, mut digits) = (false, 0u64, 0f64, 1f64, false, 0);
        let (mut big, mut value) = (false, 0f64);
        while let Some(b) = self.peek(0) {
            match b {
                b'-' if self.p == from => neg = true,
                // `--5` and `5-3`: viewers ignore the extra signs.
                b'+' | b'-' => {}
                b'.' if !real => real = true,
                b'0'..=b'9' => {
                    digits += 1;
                    let v = b - b'0';
                    if real {
                        if scale < 1e17 {
                            scale *= 10.0;
                            frac = frac * 10.0 + v as f64;
                        }
                    } else {
                        value = value * 10.0 + v as f64;
                        match int.checked_mul(10).and_then(|i| i.checked_add(v as u64)).filter(|i| *i < 1 << 63) {
                            Some(i) => int = i,
                            None => big = true,
                        }
                    }
                }
                _ => break,
            }
            self.p += 1;
        }
        if self.p == self.d.len() && !self.eof {
            return Err(ParseError::Short);
        }
        if digits == 0 && !real {
            return Err(ParseError::Bad);
        }
        let sign = if neg { -1.0 } else { 1.0 };
        Ok(if real {
            // Digits as one integer over a power of ten round like the decimal text up to 2^53.
            let whole = value * scale + frac;
            Obj::Real(sign * if whole < 9e15 { whole / scale } else { value + frac / scale })
        } else if big {
            Obj::Real(sign * value.min(1e300))
        } else {
            Obj::Int(if neg { -(int as i64) } else { int as i64 })
        })
    }

    fn name(&mut self) -> Parsed<Vec<u8>> {
        self.p += 1;
        let mut out = Vec::new();
        while let Some(b) = self.peek(0) {
            if !is_regular(b) {
                return Ok(out);
            }
            if b == b'#' {
                if self.d.len() - self.p < 3 && !self.eof {
                    return Err(ParseError::Short);
                }
                if let (Some(h), Some(l)) = (self.peek(1).and_then(hex_value), self.peek(2).and_then(hex_value)) {
                    out.push(h << 4 | l);
                    self.p += 3;
                    continue;
                }
            }
            out.push(b);
            self.p += 1;
        }
        if self.eof {
            Ok(out)
        } else {
            Err(ParseError::Short)
        }
    }

    fn literal(&mut self) -> Parsed<Vec<u8>> {
        self.p += 1;
        let (mut out, mut depth) = (Vec::new(), 1);
        while let Some(b) = self.peek(0) {
            self.p += 1;
            match b {
                b'(' => {
                    depth += 1;
                    out.push(b);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                    out.push(b);
                }
                b'\r' => {
                    if self.peek(0) == Some(b'\n') {
                        self.p += 1;
                    }
                    out.push(b'\n');
                }
                b'\\' => {
                    let Some(e) = self.peek(0) else { return self.end() };
                    self.p += 1;
                    match e {
                        b'n' => out.push(10),
                        b'r' => out.push(13),
                        b't' => out.push(9),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'0'..=b'7' => {
                            let mut v = (e - b'0') as u32;
                            for _ in 0..2 {
                                let Some(o @ b'0'..=b'7') = self.peek(0) else { break };
                                v = v * 8 + (o - b'0') as u32;
                                self.p += 1;
                            }
                            out.push(v as u8);
                        }
                        b'\n' => {}
                        b'\r' => {
                            if self.peek(0) == Some(b'\n') {
                                self.p += 1;
                            }
                        }
                        _ => out.push(e),
                    }
                }
                _ => out.push(b),
            }
        }
        self.end()
    }

    fn hex(&mut self) -> Parsed<Vec<u8>> {
        self.p += 1;
        let (mut out, mut half) = (Vec::new(), None);
        while let Some(b) = self.peek(0) {
            self.p += 1;
            if b == b'>' {
                out.extend(half.map(|h: u8| h << 4));
                return Ok(out);
            }
            let Some(v) = hex_value(b) else { continue };
            half = match half {
                Some(h) => {
                    out.push(h << 4 | v);
                    None
                }
                None => Some(v),
            };
        }
        self.end()
    }

    /// One value. Structural damage inside containers is skipped the way viewers do; `Bad` when there is no value.
    pub fn value(&mut self) -> Parsed<Obj> { self.nested(0) }

    fn nested(&mut self, depth: u32) -> Parsed<Obj> {
        self.space();
        let Some(b) = self.peek(0) else { return self.end() };
        if depth > MAX_DEPTH {
            return Err(ParseError::Bad);
        }
        match b {
            b'/' => Ok(Obj::Name(self.name()?)),
            b'(' => Ok(Obj::Str(self.literal()?)),
            b'<' => match self.peek(1) {
                None => self.end(),
                Some(b'<') => Ok(Obj::Dict(self.dict(depth)?)),
                _ => Ok(Obj::Str(self.hex()?)),
            },
            b'[' => {
                self.p += 1;
                let mut out = Vec::new();
                loop {
                    self.space();
                    match self.peek(0) {
                        None => return self.end(),
                        Some(b']') => {
                            self.p += 1;
                            return Ok(Obj::Array(out));
                        }
                        // The array was never closed.
                        Some(b'>') => return Ok(Obj::Array(out)),
                        _ => {}
                    }
                    if self.stops()? {
                        return Ok(Obj::Array(out));
                    }
                    match self.nested(depth + 1) {
                        Ok(v) => out.push(v),
                        Err(ParseError::Bad) if depth < MAX_DEPTH => self.skip(),
                        Err(e) => return Err(e),
                    }
                }
            }
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                let v = self.number()?;
                self.reference(v)
            }
            _ => {
                let from = self.p;
                while self.peek(0).is_some_and(is_regular) {
                    self.p += 1;
                }
                if self.p == self.d.len() && !self.eof {
                    return Err(ParseError::Short);
                }
                match &self.d[from..self.p] {
                    b"true" => Ok(Obj::Bool(true)),
                    b"false" => Ok(Obj::Bool(false)),
                    b"null" => Ok(Obj::Null),
                    _ => {
                        self.p = from;
                        Err(ParseError::Bad)
                    }
                }
            }
        }
    }

    /// `v` may be the first number of `n g R`.
    fn reference(&mut self, v: Obj) -> Parsed<Obj> {
        let Obj::Int(num @ 0..=0xffff_ffff) = v else { return Ok(v) };
        let back = self.p;
        self.space();
        if !matches!(self.peek(0), Some(b'0'..=b'9')) {
            if self.p == self.d.len() && !self.eof {
                return Err(ParseError::Short);
            }
            self.p = back;
            return Ok(v);
        }
        let gen = match self.uint() {
            Ok(g) => g,
            Err(ParseError::Short) => return Err(ParseError::Short),
            Err(_) => 0,
        };
        self.space();
        match self.peek(0) {
            Some(b'R') if gen <= 0xffff && self.peek(1).is_none_or(|b| !is_regular(b)) => {
                if self.peek(1).is_none() && !self.eof {
                    return Err(ParseError::Short);
                }
                self.p += 1;
                Ok(Obj::Ref(Ref { num: num as u32, gen: gen as u16 }))
            }
            None if !self.eof => Err(ParseError::Short),
            _ => {
                self.p = back;
                Ok(v)
            }
        }
    }

    /// Something that ends the object is next: the container it is in was never closed.
    fn stops(&mut self) -> Parsed<bool> { Ok(self.keyword(b"endobj")? || self.keyword(b"stream")?).inspect(|hit| self.p -= if *hit { 6 } else { 0 }) }

    /// Steps over one token that is no value.
    fn skip(&mut self) {
        let from = self.p;
        while self.peek(0).is_some_and(is_regular) {
            self.p += 1;
        }
        self.p = self.p.max(from + 1).min(self.d.len());
    }

    fn dict(&mut self, depth: u32) -> Parsed<Dict> {
        self.p += 2;
        let mut out = Dict::new();
        loop {
            self.space();
            match self.peek(0) {
                None => return self.end(),
                Some(b'>') => {
                    if self.peek(1).is_none() && !self.eof {
                        return Err(ParseError::Short);
                    }
                    self.p += if self.peek(1) == Some(b'>') { 2 } else { 1 };
                    break;
                }
                Some(b'/') => {
                    let key = self.name()?;
                    self.space();
                    if self.peek(0) == Some(b'>') && self.peek(1) == Some(b'>') {
                        continue; // a key without a value
                    }
                    match self.nested(depth + 1) {
                        Ok(v) => out.0.push((key, v)),
                        Err(ParseError::Bad) if depth < MAX_DEPTH => {
                            if self.stops()? {
                                break;
                            }
                            self.skip();
                        }
                        Err(e) => return Err(e),
                    }
                }
                _ => {
                    if self.stops()? {
                        break;
                    }
                    self.skip();
                }
            }
        }
        out.dedup();
        Ok(out)
    }
}

/// Parses one value from complete data.
pub fn parse(d: &[u8]) -> Option<Obj> { Parser { d, p: 0, eof: true }.value().ok() }

// ---- output ---------------------------------------------------------------------------------------------------------

pub fn write_int(out: &mut Vec<u8>, v: i64) {
    if v < 0 {
        out.push(b'-');
    }
    let (mut n, from) = (v.unsigned_abs(), out.len());
    loop {
        out.push(b'0' + (n % 10) as u8);
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out[from..].reverse();
}

/// A real with at most 6 decimals when that is exact enough, otherwise in full; never an exponent.
pub fn write_real(out: &mut Vec<u8>, v: f64) {
    if !v.is_finite() {
        return out.push(b'0');
    }
    let scaled = v * 1e6;
    if scaled.abs() < 9e15 && (scaled.round() - scaled).abs() < 1e-6 {
        let n = scaled.round() as i64;
        if n < 0 {
            out.push(b'-');
        }
        let n = n.unsigned_abs();
        write_int(out, (n / 1_000_000) as i64);
        let mut frac = n % 1_000_000;
        if frac != 0 {
            out.push(b'.');
            let mut unit = 100_000;
            while frac != 0 {
                out.push(b'0' + (frac / unit) as u8);
                frac %= unit;
                unit /= 10;
            }
        }
        return;
    }
    out.extend_from_slice(format!("{v}").as_bytes());
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

pub fn write_name(out: &mut Vec<u8>, n: &[u8]) {
    out.push(b'/');
    for &b in n {
        if b == b'#' || !(33..=126).contains(&b) || is_delim(b) {
            out.extend_from_slice(&[b'#', HEX[b as usize >> 4], HEX[b as usize & 15]]);
        } else {
            out.push(b);
        }
    }
}

/// Printable strings as literals, others in hex.
pub fn write_str(out: &mut Vec<u8>, s: &[u8]) {
    if s.iter().all(|b| (32..127).contains(b)) {
        out.push(b'(');
        for &b in s {
            if matches!(b, b'(' | b')' | b'\\') {
                out.push(b'\\');
            }
            out.push(b);
        }
        out.push(b')');
    } else {
        out.push(b'<');
        for b in s {
            out.extend_from_slice(&[HEX[*b as usize >> 4], HEX[*b as usize & 15]]);
        }
        out.push(b'>');
    }
}

pub fn write_obj(out: &mut Vec<u8>, o: &Obj) {
    match o {
        Obj::Null => out.extend_from_slice(b"null"),
        Obj::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Obj::Int(v) => write_int(out, *v),
        Obj::Real(v) => write_real(out, *v),
        Obj::Str(s) => write_str(out, s),
        Obj::Name(n) => write_name(out, n),
        Obj::Ref(r) => {
            write_int(out, r.num as i64);
            out.push(b' ');
            write_int(out, r.gen as i64);
            out.extend_from_slice(b" R");
        }
        Obj::Array(a) => {
            out.push(b'[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                write_obj(out, v);
            }
            out.push(b']');
        }
        Obj::Dict(d) => write_dict(out, d),
    }
}

pub fn write_dict(out: &mut Vec<u8>, d: &Dict) {
    out.extend_from_slice(b"<<");
    for (k, v) in &d.0 {
        write_name(out, k);
        if !matches!(v, Obj::Name(_) | Obj::Str(_) | Obj::Array(_) | Obj::Dict(_)) {
            out.push(b' ');
        }
        write_obj(out, v);
    }
    out.extend_from_slice(b">>");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(o: &Obj) -> String {
        let mut out = Vec::new();
        write_obj(&mut out, o);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn parses_and_prints() {
        let cases: &[(&str, &str)] = &[
            ("<</Type/Page /Kids [1 0 R 2 3 R 4 5] /N 1.50/F -.002/B true/Z null>>", "<</Type/Page/Kids[1 0 R 2 3 R 4 5]/N 1.5/F -0.002/B true/Z null>>"),
            ("(a\\(b\\)\\\\(n)\\101\\7x\\\r\nq)", "<612862295C286E29410778712E>"),
            ("(a(b)c)", "(a\\(b\\)c)"),
            ("<48 6 5 6c6>", "(Hel`)"),
            ("/A#20B#", "/A#20B#23"),
            ("[/A/B<<>>(x)%c\n7]", "[/A /B <<>> (x) 7]"),
            ("--5", "-5"),
            ("10000000000000000000", "10000000000000000000"),
            ("0.1234567890123", "0.1234567890123"),
            ("<</A 1/A 2/B 3>>", "<</A 2/B 3>>"),
            ("<</K foo/A 1/Bad>>", "<</A 1>>"),
            ("[1 foo 2", ""),
            ("<</A[1 2>>", "<</A[1 2]>>"),
            ("<</A 1 endobj", "<</A 1>>"),
            ("[1 0 RG]", "[1 0]"),
            ("595.275590551", "595.275590551"),
        ];
        for (from, to) in cases {
            let got = parse(from.as_bytes());
            if from.starts_with("(a\\(b") {
                assert_eq!(got, Some(Obj::Str(b"a(b)\\(n)A\x07xq".to_vec())));
            } else if to.is_empty() {
                assert_eq!(got, None, "{from}");
            } else {
                assert_eq!(got.as_ref().map(text).as_deref(), Some(*to), "{from}");
            }
        }
        assert_eq!(parse(b"(a\r\nb\rc)"), Some(Obj::Str(b"a\nb\nc".to_vec())));
        // Beyond the depth limit brackets are skipped like any damage, in linear time and without deep recursion.
        parse(&[vec![b'['; 300_000], vec![b']'; 300_000]].concat());
        parse(&b"<</A".repeat(100_000));
    }

    /// Cutting a value anywhere asks for more data instead of returning something else.
    #[test]
    fn a_short_window_is_never_mistaken_for_the_value() {
        let d = b"<</A[1 0 R 22 (st\\)r) <4142>]/N#41me/Other 1.25/T true/D<</X 7>>>> ";
        let whole = parse(d).unwrap();
        for end in 0..d.len() - 1 {
            assert_eq!(Parser { d: &d[..end], p: 0, eof: false }.value(), Err(ParseError::Short), "{end}");
        }
        assert_eq!(Parser { d, p: 0, eof: false }.value(), Ok(whole.clone()));
        assert_eq!(parse(text(&whole).as_bytes()), Some(whole));
        for (d, short) in [(&b"12"[..], true), (b"12 ", true), (b"12 0", true), (b"12 0 R", true), (b"12 0 R ", false), (b"12 0 X", false)] {
            assert_eq!(Parser { d, p: 0, eof: false }.value() == Err(ParseError::Short), short, "{d:?}");
        }
    }

    #[test]
    fn reals_keep_their_value() {
        let mut rng = crate::testutil::Rng::new(4);
        for _ in 0..20_000 {
            let v = (rng.below(2_000_000) as f64 - 1e6) / 10f64.powi(rng.below(12) as i32);
            let mut out = Vec::new();
            write_real(&mut out, v);
            let back = parse(&out).unwrap().as_num().unwrap();
            assert!((back - v).abs() <= 1e-9 * v.abs().max(1e-3), "{v} {back}");
        }
        let mut out = Vec::new();
        write_real(&mut out, f64::NAN);
        write_real(&mut out, 1e-9);
        assert_eq!(out, b"00.000000001");
    }
}
