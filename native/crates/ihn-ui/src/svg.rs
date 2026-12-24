//! SVG: the inline icons of the markup, `data:` backgrounds and the picture files the app ships.
//!
//! Everything becomes `PATH` items (docs/native/CONTRACTS.md §2) in user units under one matrix, so icons stay sharp
//! at any density and are recorded once. Supported: the basic shapes, paths with every command, groups, transforms,
//! `viewBox` / `preserveAspectRatio`, presentation attributes, `style=""`, clip paths and patterns.
use crate::computed::{Computed, Display, Rgba, Visibility};
use crate::render::{List, Verb};
use crate::tree::{Id, Tree};
use std::collections::HashMap;

/// a, b, c, d, e, f.
pub type M = [f32; 6];
pub const ID: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
pub fn mul(a: &M, b: &M) -> M {
    [a[0] * b[0] + a[2] * b[1], a[1] * b[0] + a[3] * b[1], a[0] * b[2] + a[2] * b[3], a[1] * b[2] + a[3] * b[3], a[0] * b[4] + a[2] * b[5] + a[4], a[1] * b[4] + a[3] * b[5] + a[5]]
}

// ---- values --------------------------------------------------------------------------------------------------------
/// Numbers of a list: `1,2 -3.5e1.5` is four of them.
struct Nums<'a> { s: &'a [u8], i: usize }
impl Nums<'_> {
    fn skip(&mut self) { while self.i < self.s.len() && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',') { self.i += 1 } }
    fn next(&mut self) -> Option<f32> {
        self.skip();
        let (s, start) = (self.s, self.i);
        let mut i = start;
        if i < s.len() && (s[i] == b'-' || s[i] == b'+') { i += 1 }
        let digits = i;
        while i < s.len() && s[i].is_ascii_digit() { i += 1 }
        if i < s.len() && s[i] == b'.' { i += 1; while i < s.len() && s[i].is_ascii_digit() { i += 1 } }
        if i == digits || (i == digits + 1 && s[digits] == b'.') { return None }
        if i < s.len() && (s[i] | 32) == b'e' {
            let mut j = i + 1;
            if j < s.len() && (s[j] == b'-' || s[j] == b'+') { j += 1 }
            if j < s.len() && s[j].is_ascii_digit() { while j < s.len() && s[j].is_ascii_digit() { j += 1 } i = j }
        }
        self.i = i;
        std::str::from_utf8(&s[start..i]).ok()?.parse().ok()
    }
    /// An arc flag: one digit, possibly glued to what follows.
    fn flag(&mut self) -> Option<bool> { self.skip(); let c = *self.s.get(self.i)?; self.i += 1; match c { b'0' => Some(false), b'1' => Some(true), _ => None } }
}
fn nums(s: &str) -> Vec<f32> { let mut n = Nums { s: s.as_bytes(), i: 0 }; std::iter::from_fn(|| n.next()).collect() }
fn number(s: &str) -> Option<f32> { Nums { s: s.as_bytes(), i: 0 }.next() }

/// `viewBox`: x, y, width, height.
pub fn view_box(s: &str) -> Option<[f32; 4]> { nums(s).try_into().ok().filter(|v: &[f32; 4]| v[2] > 0.0 && v[3] > 0.0) }

/// Maps the view box onto a `w`×`h` viewport.
pub fn fit(vb: Option<[f32; 4]>, par: &str, w: f32, h: f32) -> M {
    let Some([x, y, vw, vh]) = vb else { return ID };
    let (mut sx, mut sy) = (w / vw, h / vh);
    let p = par.trim();
    if p.starts_with("none") { return [sx, 0.0, 0.0, sy, -x * sx, -y * sy] }
    let k = if p.ends_with("slice") { sx.max(sy) } else { sx.min(sy) };
    (sx, sy) = (k, k);
    let part = |a: &str, b: &str| if p.contains(a) { 0.0 } else if p.contains(b) { 1.0 } else { 0.5 };
    [sx, 0.0, 0.0, sy, (w - vw * k) * part("xMin", "xMax") - x * k, (h - vh * k) * part("YMin", "YMax") - y * k]
}

fn transform(s: &str) -> M {
    let mut m = ID;
    for f in s.split(')') {
        let Some((name, args)) = f.split_once('(') else { continue };
        let v = nums(args);
        let g = |i: usize| v.get(i).copied().unwrap_or(0.0);
        let r = |deg: f32| { let (s, c) = deg.to_radians().sin_cos(); [c, s, -s, c, 0.0, 0.0] };
        let f = match name.trim_start_matches([',', ' ', '\n', '\t']).trim_end() {
            "translate" => [1.0, 0.0, 0.0, 1.0, g(0), g(1)],
            "scale" => [g(0), 0.0, 0.0, if v.len() > 1 { v[1] } else { g(0) }, 0.0, 0.0],
            "rotate" => mul(&mul(&[1.0, 0.0, 0.0, 1.0, g(1), g(2)], &r(g(0))), &[1.0, 0.0, 0.0, 1.0, -g(1), -g(2)]),
            "skewX" => [1.0, 0.0, g(0).to_radians().tan(), 1.0, 0.0, 0.0],
            "skewY" => [1.0, g(0).to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            "matrix" if v.len() == 6 => [v[0], v[1], v[2], v[3], v[4], v[5]],
            _ => ID,
        };
        m = mul(&m, &f);
    }
    m
}

/// Path data to absolute verbs.
pub fn path(d: &str) -> Vec<Verb> {
    let mut n = Nums { s: d.as_bytes(), i: 0 };
    let mut out: Vec<Verb> = Vec::with_capacity(d.len() / 6);
    let (mut x, mut y, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    // The control point the smooth commands mirror, and which kind it belongs to.
    let (mut cx, mut cy, mut last) = (0.0f32, 0.0f32, 0u8);
    let mut cmd = 0u8;
    loop {
        n.skip();
        let Some(&c) = n.s.get(n.i) else { break };
        if c.is_ascii_alphabetic() { cmd = c; n.i += 1; } else if cmd == b'M' { cmd = b'L' } else if cmd == b'm' { cmd = b'l' } else if matches!(cmd, 0 | b'z' | b'Z') { break }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        macro_rules! num { () => { match n.next() { Some(v) => v, None => return out } } }
        let up = cmd.to_ascii_uppercase();
        match up {
            b'M' => { x = ox + num!(); y = oy + num!(); (sx, sy) = (x, y); out.push(Verb::M(x, y)) }
            b'L' => { x = ox + num!(); y = oy + num!(); out.push(Verb::L(x, y)) }
            b'H' => { x = ox + num!(); out.push(Verb::L(x, y)) }
            b'V' => { y = oy + num!(); out.push(Verb::L(x, y)) }
            b'C' | b'S' => {
                let (a, b) = if up == b'C' { (ox + num!(), oy + num!()) } else if last == b'C' { (2.0 * x - cx, 2.0 * y - cy) } else { (x, y) };
                (cx, cy) = (ox + num!(), oy + num!());
                x = ox + num!(); y = oy + num!();
                out.push(Verb::C(a, b, cx, cy, x, y));
            }
            b'Q' | b'T' => {
                (cx, cy) = if up == b'Q' { (ox + num!(), oy + num!()) } else if last == b'Q' { (2.0 * x - cx, 2.0 * y - cy) } else { (x, y) };
                x = ox + num!(); y = oy + num!();
                out.push(Verb::Q(cx, cy, x, y));
            }
            b'A' => {
                let (rx, ry, rot) = (num!(), num!(), num!());
                let (Some(large), Some(sweep)) = (n.flag(), n.flag()) else { return out };
                let (nx, ny) = (ox + num!(), oy + num!());
                arc(&mut out, x, y, rx.abs(), ry.abs(), rot, large, sweep, nx, ny);
                (x, y) = (nx, ny);
            }
            b'Z' => { (x, y) = (sx, sy); out.push(Verb::Z) }
            _ => return out,
        }
        last = match up { b'C' | b'S' => b'C', b'Q' | b'T' => b'Q', _ => 0 };
    }
    out
}
/// An elliptical arc as cubics (SVG 1.1 appendix F.6).
#[allow(clippy::too_many_arguments)]
fn arc(out: &mut Vec<Verb>, x0: f32, y0: f32, rx: f32, ry: f32, rot: f32, large: bool, sweep: bool, x: f32, y: f32) {
    if rx == 0.0 || ry == 0.0 { out.push(Verb::L(x, y)); return }
    if x0 == x && y0 == y { return }
    let (mut rx, mut ry) = (rx as f64, ry as f64);
    let (x0, y0, x, y) = (x0 as f64, y0 as f64, x as f64, y as f64);
    let (s, c) = (rot as f64).to_radians().sin_cos();
    let (dx, dy) = ((x0 - x) / 2.0, (y0 - y) / 2.0);
    let (x1, y1) = (c * dx + s * dy, -s * dx + c * dy);
    let l = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry);
    if l > 1.0 { rx *= l.sqrt(); ry *= l.sqrt() }
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let k = ((rx * rx * ry * ry - den) / den).max(0.0).sqrt() * if large == sweep { -1.0 } else { 1.0 };
    let (cx1, cy1) = (k * rx * y1 / ry, -k * ry * x1 / rx);
    let (cx, cy) = (c * cx1 - s * cy1 + (x0 + x) / 2.0, s * cx1 + c * cy1 + (y0 + y) / 2.0);
    let a0 = ((y1 - cy1) / ry).atan2((x1 - cx1) / rx);
    let mut da = ((-y1 - cy1) / ry).atan2((-x1 - cx1) / rx) - a0;
    if sweep && da < 0.0 { da += std::f64::consts::TAU } else if !sweep && da > 0.0 { da -= std::f64::consts::TAU }
    let parts = (da.abs() / std::f64::consts::FRAC_PI_2 - 1e-9).ceil().max(1.0) as usize;
    let step = da / parts as f64;
    let t = 4.0 / 3.0 * (step / 4.0).tan();
    let p = |u: f64, v: f64| ((c * u * rx - s * v * ry + cx) as f32, (s * u * rx + c * v * ry + cy) as f32);
    for i in 0..parts {
        let (s0, c0) = (a0 + step * i as f64).sin_cos();
        let (s1, c1) = (a0 + step * (i + 1) as f64).sin_cos();
        let (a, b) = p(c0 - t * s0, s0 + t * c0);
        let (d, e) = p(c1 + t * s1, s1 - t * c1);
        let (px, py) = if i + 1 == parts { (x as f32, y as f32) } else { p(c1, s1) };
        out.push(Verb::C(a, b, d, e, px, py));
    }
}
const K: f32 = 0.552_284_8;
fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<Verb> {
    if rx <= 0.0 || ry <= 0.0 { return vec![] }
    let (kx, ky) = (rx * K, ry * K);
    vec![
        Verb::M(cx + rx, cy), Verb::C(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry), Verb::C(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy),
        Verb::C(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry), Verb::C(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy), Verb::Z,
    ]
}
/// A rounded rectangle; also used for CSS clip shapes.
pub fn rounded(x: f32, y: f32, w: f32, h: f32, rx: f32, ry: f32) -> Vec<Verb> {
    if w <= 0.0 || h <= 0.0 { return vec![] }
    let (rx, ry) = (rx.min(w / 2.0).max(0.0), ry.min(h / 2.0).max(0.0));
    let (r, b) = (x + w, y + h);
    if rx == 0.0 || ry == 0.0 { return vec![Verb::M(x, y), Verb::L(r, y), Verb::L(r, b), Verb::L(x, b), Verb::Z] }
    let (kx, ky) = (rx * (1.0 - K), ry * (1.0 - K));
    vec![
        Verb::M(x + rx, y), Verb::L(r - rx, y), Verb::C(r - kx, y, r, y + ky, r, y + ry), Verb::L(r, b - ry), Verb::C(r, b - ky, r - kx, b, r - rx, b),
        Verb::L(x + rx, b), Verb::C(x + kx, b, x, b - ky, x, b - ry), Verb::L(x, y + ry), Verb::C(x, y + ky, x + kx, y, x + rx, y), Verb::Z,
    ]
}
/// The outline of a shape element in user units. `None`: not a shape.
fn geometry<'a>(tag: &str, a: &dyn Fn(&str) -> Option<&'a str>) -> Option<Vec<Verb>> {
    let g = |n: &str| a(n).and_then(number).unwrap_or(0.0);
    let poly = |close: bool| {
        let v = nums(a("points").unwrap_or(""));
        let mut out: Vec<Verb> = v.chunks_exact(2).enumerate().map(|(i, p)| if i == 0 { Verb::M(p[0], p[1]) } else { Verb::L(p[0], p[1]) }).collect();
        if close && !out.is_empty() { out.push(Verb::Z) }
        out
    };
    Some(match tag {
        "path" => path(a("d").unwrap_or("")),
        "line" => vec![Verb::M(g("x1"), g("y1")), Verb::L(g("x2"), g("y2"))],
        "polyline" => poly(false),
        "polygon" => poly(true),
        "circle" => ellipse(g("cx"), g("cy"), g("r"), g("r")),
        "ellipse" => ellipse(g("cx"), g("cy"), g("rx"), g("ry")),
        "rect" => {
            let (rx, ry) = (a("rx").and_then(number), a("ry").and_then(number));
            rounded(g("x"), g("y"), g("width"), g("height"), rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0))
        }
        _ => return None,
    })
}
/// Bounds of the control points.
fn bounds(p: &[Verb]) -> Option<[f32; 4]> {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut add = |x: f32, y: f32| { b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)] };
    for v in p {
        match *v { Verb::M(x, y) | Verb::L(x, y) => add(x, y), Verb::Q(a, b, x, y) => { add(a, b); add(x, y) } Verb::C(a, b, c, d, x, y) => { add(a, b); add(c, d); add(x, y) } Verb::Z => {} }
    }
    (b[0] <= b[2]).then_some(b)
}

fn faded(c: Rgba, o: f32) -> Rgba { if o >= 1.0 { c } else { Rgba((c.0 & 0xff_ffff) | ((c.alpha() as f32 * o.max(0.0)).round() as u32) << 24) } }

// ---- inline <svg> --------------------------------------------------------------------------------------------------
/// Draws an inline `<svg>` into its content box (`x`, `y`, `w`, `h`).
pub fn inline(t: &Tree, id: Id, x: f32, y: f32, w: f32, h: f32, out: &mut List) {
    let Some(e) = t.element(id) else { return };
    let m = mul(&[1.0, 0.0, 0.0, 1.0, x, y], &fit(e.attr("viewBox").and_then(view_box), e.attr("preserveAspectRatio").unwrap_or(""), w, h));
    let clips = t.style(id).overflow_x != crate::computed::Overflow::Visible;
    let mut body = List::default();
    let mut outside = false;
    let mut view = |b: [f32; 4], m: &M| {
        // Everything drawn so far lies in the viewport unless one corner does not.
        for (px, py) in [(b[0], b[1]), (b[2], b[1]), (b[0], b[3]), (b[2], b[3])] {
            let (px, py) = (m[0] * px + m[2] * py + m[4], m[1] * px + m[3] * py + m[5]);
            if px < x - 0.01 || py < y - 0.01 || px > x + w + 0.01 || py > y + h + 0.01 { outside = true }
        }
    };
    for c in t.children(id) { element(t, c, &m, &mut body, &mut view) }
    if body.b.is_empty() { return }
    if clips && outside { out.save_clip(crate::render::R { x, y, w, h }, &[0.0; 8]) }
    out.b.extend_from_slice(&body.b);
    if clips && outside { out.restore() }
}
fn element(t: &Tree, id: Id, m: &M, out: &mut List, view: &mut dyn FnMut([f32; 4], &M)) {
    let Some(e) = t.element(id) else { return };
    let c: &Computed = t.style(id);
    if c.display == Display::None { return }
    let mut m = e.attr("transform").map_or(*m, |s| mul(m, &transform(s)));
    if !c.transform.is_empty() {
        // Lengths of an SVG element's transform are user units about the view box origin.
        let a = crate::matrix::list(&c.transform, 0.0, 0.0);
        let (ox, oy) = (c.transform_origin.0.resolve(0.0).unwrap_or(0.0), c.transform_origin.1.resolve(0.0).unwrap_or(0.0));
        m = mul(&m, &mul(&[a[0], a[1], a[4], a[5], a[12] + ox, a[13] + oy], &[1.0, 0.0, 0.0, 1.0, -ox, -oy]));
    }
    let tag = e.tag.as_str();
    let group = matches!(tag, "g" | "a" | "svg" | "switch");
    let shape = if group { None } else { geometry(tag, &|n| e.attr(n)) };
    if !group && shape.is_none() { return }
    let op = |n: &str| e.attr(n).and_then(number).unwrap_or(1.0);
    let both = c.fill.is_some() && c.stroke.is_some();
    let layer = c.opacity < 1.0 && (group || both);
    if layer { out.save_opacity(c.opacity) }
    if group { for k in t.children(id) { element(t, k, &m, out, view) } }
    if let Some(p) = shape.filter(|p| !p.is_empty() && c.visibility == Visibility::Visible) {
        let o = if layer { 1.0 } else { c.opacity };
        let fill = c.fill.map(|f| faded(f, o * op("fill-opacity"))).filter(|f| f.alpha() > 0);
        let stroke = c.stroke.filter(|_| c.stroke_width > 0.0).map(|s| faded(s, o * op("stroke-opacity"))).filter(|s| s.alpha() > 0);
        if fill.is_some() || stroke.is_some() {
            if let Some(b) = bounds(&p) { let s = if stroke.is_some() { c.stroke_width / 2.0 } else { 0.0 }; view([b[0] - s, b[1] - s, b[2] + s, b[3] + s], &m) }
            let attr: Vec<f32>;
            let dash = if c.stroke_dash.is_empty() { attr = e.attr("stroke-dasharray").map(nums).unwrap_or_default(); &attr } else { &c.stroke_dash };
            let dash: Vec<f32> = if dash.len() % 2 == 1 { dash.iter().chain(dash.iter()).copied().collect() } else { dash.clone() };
            out.path(m, fill, c.fill_rule_evenodd || e.attr("fill-rule") == Some("evenodd"), stroke.map(|s| (s, c.stroke_width, c.stroke_cap, c.stroke_join)), &dash, &p);
        }
    }
    if layer { out.restore() }
}

// ---- documents -----------------------------------------------------------------------------------------------------
struct Xml { tag: String, attrs: Vec<(String, String)>, kids: Vec<Xml> }
impl Xml {
    fn attr(&self, n: &str) -> Option<&str> { self.attrs.iter().find(|a| a.0 == n).map(|a| a.1.as_str()) }
    fn find<'a>(&'a self, id: &str) -> Option<&'a Xml> { if self.attr("id") == Some(id) { Some(self) } else { self.kids.iter().find_map(|k| k.find(id)) } }
}
fn parse_xml(s: &str) -> Option<Xml> {
    let b = s.as_bytes();
    let mut stack = vec![Xml { tag: String::new(), attrs: vec![], kids: vec![] }];
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' { i += 1; continue }
        if s[i..].starts_with("<!--") { i += s[i..].find("-->")? + 3; continue }
        if matches!(b.get(i + 1), Some(b'?' | b'!')) { i += s[i..].find('>')? + 1; continue }
        if b.get(i + 1) == Some(&b'/') {
            i += s[i..].find('>')? + 1;
            if stack.len() > 1 { let x = stack.pop()?; stack.last_mut()?.kids.push(x) }
            continue;
        }
        i += 1;
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' && b[i] != b'/' { i += 1 }
        let mut x = Xml { tag: s[start..i].to_string(), attrs: vec![], kids: vec![] };
        let mut open = true;
        while i < b.len() {
            if b[i].is_ascii_whitespace() { i += 1; continue }
            if b[i] == b'/' { open = false; i += 1; continue }
            if b[i] == b'>' { i += 1; break }
            let start = i;
            while i < b.len() && b[i] != b'=' && b[i] != b'>' && !b[i].is_ascii_whitespace() { i += 1 }
            let name = s[start..i].to_string();
            while i < b.len() && b[i].is_ascii_whitespace() { i += 1 }
            if b.get(i) != Some(&b'=') { continue }
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() { i += 1 }
            let q = *b.get(i)?;
            if q != b'"' && q != b'\'' { return None }
            let end = i + 1 + s[i + 1..].find(q as char)?;
            x.attrs.push((name, s[i + 1..end].replace("&quot;", "\"").replace("&amp;", "&")));
            i = end + 1;
        }
        // `style="a: b"` overrides the attributes of the same name.
        if let Some(st) = x.attr("style").map(str::to_string) {
            for d in st.split(';') { if let Some((n, v)) = d.split_once(':') { x.attrs.insert(0, (n.trim().to_string(), v.trim().to_string())) } }
        }
        if open { stack.push(x) } else { stack.last_mut()?.kids.push(x) }
    }
    while stack.len() > 1 { let x = stack.pop()?; stack.last_mut()?.kids.push(x) }
    stack.pop()?.kids.into_iter().find(|k| k.tag == "svg")
}
fn color(s: &str) -> Option<Rgba> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix('#') {
        let v = u32::from_str_radix(h, 16).ok()?;
        return Some(Rgba(match h.len() {
            3 => 0xff00_0000 | (v & 0xf00) * 0x1100 | (v & 0xf0) * 0x110 | (v & 0xf) * 0x11,
            6 => 0xff00_0000 | v,
            8 => (v >> 8) | (v << 24),
            _ => return None,
        }));
    }
    if let Some(a) = s.strip_prefix("rgb(").or_else(|| s.strip_prefix("rgba(")) {
        let v = nums(a);
        if v.len() < 3 { return None }
        return Some(Rgba(((v.get(3).copied().unwrap_or(1.0) * 255.0) as u32) << 24 | (v[0] as u32) << 16 | (v[1] as u32) << 8 | v[2] as u32));
    }
    Some(Rgba(match s { "black" | "currentColor" => 0xff00_0000, "white" => 0xffff_ffff, "red" => 0xffff_0000, "green" => 0xff00_8000, "blue" => 0xff00_00ff, "gray" | "grey" => 0xff80_8080, "transparent" => 0, _ => return None }))
}

#[derive(Clone)]
struct St { fill: Src, stroke: Src, width: f32, cap: u8, join: u8, evenodd: bool, fo: f32, so: f32, dash: Vec<f32> }
#[derive(Clone, PartialEq)]
enum Src { None, Color(Rgba), Ref(String) }

/// A parsed SVG document, ready to draw at any size.
pub struct Doc { root: Xml, vb: Option<[f32; 4]>, par: String, /** Natural size. */ pub size: (f32, f32) }
impl Doc {
    pub fn parse(s: &str) -> Option<Doc> {
        let root = parse_xml(s)?;
        let vb = root.attr("viewBox").and_then(view_box);
        let px = |n: &str| root.attr(n).filter(|v| !v.ends_with('%')).and_then(number);
        let ratio = vb.map(|v| v[2] / v[3]);
        let size = match (px("width"), px("height"), ratio) { (Some(w), Some(h), _) => (w, h), (Some(w), None, Some(r)) => (w, w / r), (None, Some(h), Some(r)) => (h * r, h), (_, _, Some(_)) => vb.map(|v| (v[2], v[3])).unwrap(), _ => (300.0, 150.0) };
        let par = root.attr("preserveAspectRatio").unwrap_or("").to_string();
        Some(Doc { root, vb, par, size })
    }
    /// Whether the picture has a size of its own (`background-size: auto` uses it).
    pub fn sized(&self) -> bool { self.root.attr("width").is_some() && self.root.attr("height").is_some() }
    /// Draws the picture over `x`, `y`, `w`, `h`.
    pub fn draw(&self, x: f32, y: f32, w: f32, h: f32, out: &mut List) {
        let m = mul(&[1.0, 0.0, 0.0, 1.0, x, y], &fit(self.vb.or(Some([0.0, 0.0, self.size.0, self.size.1])), &self.par, w, h));
        let s = St { fill: Src::Color(Rgba::BLACK), stroke: Src::None, width: 1.0, cap: 0, join: 0, evenodd: false, fo: 1.0, so: 1.0, dash: vec![] };
        let s = self.inherit(&self.root, &s);
        for k in &self.root.kids { self.node(k, &m, &s, out) }
    }
    fn inherit(&self, x: &Xml, s: &St) -> St {
        let mut s = s.clone();
        let src = |v: &str, old: &Src| match v.trim() { "none" => Src::None, "inherit" => old.clone(), v => match v.strip_prefix("url(#") { Some(r) => Src::Ref(r.trim_end_matches(')').to_string()), None => color(v).map_or(old.clone(), Src::Color) } };
        if let Some(v) = x.attr("fill") { s.fill = src(v, &s.fill) }
        if let Some(v) = x.attr("stroke") { s.stroke = src(v, &s.stroke) }
        if let Some(v) = x.attr("stroke-width").and_then(number) { s.width = v }
        if let Some(v) = x.attr("stroke-linecap") { s.cap = match v { "round" => 1, "square" => 2, _ => 0 } }
        if let Some(v) = x.attr("stroke-linejoin") { s.join = match v { "round" => 1, "bevel" => 2, _ => 0 } }
        if let Some(v) = x.attr("fill-rule") { s.evenodd = v == "evenodd" }
        if let Some(v) = x.attr("fill-opacity").and_then(number) { s.fo = v }
        if let Some(v) = x.attr("stroke-opacity").and_then(number) { s.so = v }
        if let Some(v) = x.attr("stroke-dasharray") { s.dash = nums(v); if s.dash.len() % 2 == 1 { s.dash.extend_from_within(..) } }
        s
    }
    fn node(&self, x: &Xml, m: &M, s: &St, out: &mut List) {
        if x.attr("display") == Some("none") || matches!(x.tag.as_str(), "defs" | "clipPath" | "pattern" | "linearGradient" | "radialGradient" | "mask" | "title" | "desc") { return }
        let m = x.attr("transform").map_or(*m, |t| mul(m, &transform(t)));
        let s = self.inherit(x, s);
        let opacity = x.attr("opacity").and_then(number).unwrap_or(1.0);
        let mut saves = 0;
        if let Some(c) = x.attr("clip-path").and_then(|v| v.strip_prefix("url(#")).and_then(|v| self.root.find(v.trim_end_matches(')'))) {
            let mut p = vec![];
            for k in &c.kids { if let Some(g) = geometry(&k.tag, &|n| k.attr(n)) { map(&g, &m, &mut p) } }
            // Clipping to the whole picture changes nothing.
            if !self.whole(&c.kids) { out.save_clip_path(&p); saves += 1 }
        }
        if x.tag == "g" || x.tag == "a" || x.tag == "svg" {
            if opacity < 1.0 { out.save_opacity(opacity); saves += 1 }
            for k in &x.kids { self.node(k, &m, &s, out) }
        } else if let Some(p) = geometry(&x.tag, &|n| x.attr(n)).filter(|p| !p.is_empty()) {
            let fill = match &s.fill { Src::Color(c) => Some(faded(*c, s.fo * opacity)).filter(|c| c.alpha() > 0), _ => None };
            let stroke = match &s.stroke { Src::Color(c) if s.width > 0.0 => Some(faded(*c, s.so * opacity)).filter(|c| c.alpha() > 0), _ => None };
            if let Src::Ref(r) = &s.fill { if let Some(r) = self.root.find(r) { self.pattern(r, &p, &m, out) } }
            if fill.is_some() || stroke.is_some() { out.path(m, fill, s.evenodd, stroke.map(|c| (c, s.width, s.cap, s.join)), &s.dash, &p) }
        }
        for _ in 0..saves { out.restore() }
    }
    fn whole(&self, clip: &[Xml]) -> bool {
        let Some(v) = self.vb else { return false };
        clip.len() == 1 && geometry(&clip[0].tag, &|n| clip[0].attr(n)).and_then(|p| bounds(&p)).is_some_and(|b| b[0] <= v[0] + 0.1 && b[1] <= v[1] + 0.1 && b[2] >= v[0] + v[2] - 0.1 && b[3] >= v[1] + v[3] - 0.1)
    }
    /// The mean colour of a gradient over a disc, weighted by area: what a dot of a few px shows.
    fn paint(&self, src: &Src) -> Option<(Rgba, f32)> {
        match src {
            Src::Color(c) => Some((*c, 1.0)),
            Src::Ref(r) => {
                let g = self.root.find(r)?;
                let stop = |x: &Xml| (x.attr("offset").map_or(0.0, |v| number(v).unwrap_or(0.0) / if v.ends_with('%') { 100.0 } else { 1.0 }), x.attr("stop-color").and_then(color).unwrap_or(Rgba::BLACK), x.attr("stop-opacity").and_then(number).unwrap_or(1.0));
                let (a, b) = (stop(g.kids.first()?), stop(g.kids.last()?));
                // Opaque up to `a`, fading out to `b`: a solid disc with the same coverage.
                if b.2 == 0.0 { return Some((a.1, ((b.0 * b.0 + b.0 * a.0 + a.0 * a.0) / 3.0).sqrt())) }
                Some((a.1, 1.0))
            }
            Src::None => None,
        }
    }
    /// Fills `area` with a pattern: every tile's shapes are merged into one path.
    fn pattern(&self, p: &Xml, area: &[Verb], m: &M, out: &mut List) {
        if p.tag != "pattern" { return }
        let g = |n: &str| p.attr(n).and_then(number).unwrap_or(0.0);
        let (tw, th) = (g("width"), g("height"));
        let Some(b) = bounds(area) else { return };
        if tw <= 0.0 || th <= 0.0 { return }
        let (i0, i1) = (((b[0] - g("x")) / tw).floor() as i32, ((b[2] - g("x")) / tw - 1e-4).floor() as i32);
        let (j0, j1) = (((b[1] - g("y")) / th).floor() as i32, ((b[3] - g("y")) / th - 1e-4).floor() as i32);
        if (i1 - i0 + 1).max(0) as i64 * (j1 - j0 + 1).max(0) as i64 > 20_000 { return }
        let mut clip = vec![];
        map(area, m, &mut clip);
        out.save_clip_path(&clip);
        let base = St { fill: Src::Color(Rgba::BLACK), stroke: Src::None, width: 1.0, cap: 0, join: 0, evenodd: false, fo: 1.0, so: 1.0, dash: vec![] };
        for k in &p.kids {
            let s = self.inherit(k, &base);
            let tiles = |each: &mut dyn FnMut(f32, f32)| for j in j0..=j1 { for i in i0..=i1 { each(g("x") + i as f32 * tw, g("y") + j as f32 * th) } };
            let mut all = vec![];
            if k.tag == "circle" && s.stroke == Src::None {
                // Dots: zero-length lines with round caps, a tenth of the size of circles.
                let n = |a: &str| k.attr(a).and_then(number).unwrap_or(0.0);
                let Some((c, r)) = self.paint(&s.fill) else { continue };
                tiles(&mut |x, y| { let (x, y) = (x + n("cx"), y + n("cy")); all.push(Verb::M(x, y)); all.push(Verb::L(x + 0.001 * tw, y)) });
                out.path(*m, None, false, Some((faded(c, s.fo), n("r") * r * 2.0, 1, 1)), &[], &all);
            } else if let Some(v) = geometry(&k.tag, &|n| k.attr(n)) {
                tiles(&mut |x, y| map(&v, &[1.0, 0.0, 0.0, 1.0, x, y], &mut all));
                out.path(*m, self.paint(&s.fill).map(|c| faded(c.0, s.fo)), s.evenodd, self.paint(&s.stroke).map(|c| (faded(c.0, s.so), s.width, s.cap, s.join)), &s.dash, &all);
            }
        }
        out.restore();
    }
}
fn map(p: &[Verb], m: &M, out: &mut Vec<Verb>) {
    let f = |x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
    out.extend(p.iter().map(|v| match *v {
        Verb::M(x, y) => { let p = f(x, y); Verb::M(p.0, p.1) }
        Verb::L(x, y) => { let p = f(x, y); Verb::L(p.0, p.1) }
        Verb::Q(a, b, x, y) => { let (c, p) = (f(a, b), f(x, y)); Verb::Q(c.0, c.1, p.0, p.1) }
        Verb::C(a, b, c, d, x, y) => { let (u, v, p) = (f(a, b), f(c, d), f(x, y)); Verb::C(u.0, u.1, v.0, v.1, p.0, p.1) }
        Verb::Z => Verb::Z,
    }))
}

/// Pictures the app ships, by path without query.
const FILES: [(&str, &str); 4] = [
    ("icons/welcome-pages.svg", include_str!("../../../../icons/welcome-pages.svg")),
    ("icons/bullet-page.svg", include_str!("../../../../icons/bullet-page.svg")),
    ("icons/agenda.svg", include_str!("../../../../icons/agenda.svg")),
    ("icons/diary.svg", include_str!("../../../../icons/diary.svg")),
];
/// The source of an SVG image URL that needs no network: a `data:` URL or a file of the app.
pub fn source(url: &str) -> Option<String> {
    if let Some(d) = url.strip_prefix("data:image/svg+xml") {
        let (kind, data) = d.split_once(',')?;
        return if kind.contains("base64") { String::from_utf8(base64(data)?).ok() } else { Some(percent(data)) };
    }
    let path = url.split(['?', '#']).next()?;
    FILES.iter().find(|f| path.ends_with(f.0)).map(|f| f.1.to_string())
}
fn percent(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' { if let (Some(h), Some(l)) = (b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) { out.push((h * 16 + l) as u8); i += 3; continue } }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn base64(s: &str) -> Option<Vec<u8>> {
    let (mut out, mut acc, mut bits) = (Vec::with_capacity(s.len() * 3 / 4), 0u32, 0);
    for c in s.bytes() {
        let v = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'+' | b'-' => 62, b'/' | b'_' => 63, b'=' => break, c if c.is_ascii_whitespace() => continue, _ => return None };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 { bits -= 8; out.push((acc >> bits) as u8) }
    }
    Some(out)
}

/// Parsed documents by URL.
#[derive(Default)]
pub struct Docs(HashMap<String, Option<std::rc::Rc<Doc>>>);
impl Docs {
    /// `None`: not an SVG this module can draw; the platform has to load it.
    pub fn get(&mut self, url: &str) -> Option<std::rc::Rc<Doc>> {
        if let Some(d) = self.0.get(url) { return d.clone() }
        let d = if url.contains("svg") { source(url).and_then(|s| Doc::parse(&s)).map(std::rc::Rc::new) } else { None };
        self.0.insert(url.to_string(), d.clone());
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn end(d: &str) -> (f32, f32) { match path(d).last().unwrap() { Verb::L(x, y) | Verb::C(.., x, y) | Verb::Q(.., x, y) | Verb::M(x, y) => (*x, *y), Verb::Z => (0.0, 0.0) } }
    #[test]
    fn path_grammar() {
        assert_eq!(path("M1 2L3-4.5.5"), [Verb::M(1.0, 2.0), Verb::L(3.0, -4.5)]);
        assert_eq!(path("m1 1 2 2h3V9z"), [Verb::M(1.0, 1.0), Verb::L(3.0, 3.0), Verb::L(6.0, 3.0), Verb::L(6.0, 9.0), Verb::Z]);
        assert_eq!(path("M0 0C0 1 1 2 2 2S4 3 4 4"), [Verb::M(0.0, 0.0), Verb::C(0.0, 1.0, 1.0, 2.0, 2.0, 2.0), Verb::C(3.0, 2.0, 4.0, 3.0, 4.0, 4.0)]);
        let e = end("M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07");
        assert!((e.0 - 13.47).abs() < 1e-4 && (e.1 - 3.47).abs() < 1e-4);
        assert_eq!(end("M0 0a2 2 0 012-2"), (2.0, -2.0));
        assert!(path("M0 0L1").len() == 1);
    }
    #[test]
    fn arcs_pass_through_the_circle() {
        for v in path("M10 0A10 10 0 1 1 0 -10") { if let Verb::C(.., x, y) = v { assert!((x.hypot(y) - 10.0).abs() < 1e-3) } }
    }
    #[test]
    fn view_boxes() {
        assert_eq!(fit(view_box("0 0 24 24"), "", 48.0, 24.0), [1.0, 0.0, 0.0, 1.0, 12.0, 0.0]);
        assert_eq!(fit(view_box("0 0 10 20"), "none", 20.0, 20.0), [2.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert_eq!(fit(view_box("0 0 10 20"), "xMinYMin slice", 20.0, 20.0), [2.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
    }
    #[test]
    fn documents() {
        let url = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='16' height='16' viewBox='0 0 24 24' fill='none' stroke='%23666' stroke-width='2'%3E%3Cpolyline points='6 9 12 15 18 9'%3E%3C/polyline%3E%3C/svg%3E";
        let d = Docs::default().get(url).unwrap();
        assert_eq!((d.size, d.sized()), ((16.0, 16.0), true));
        let mut l = List::default();
        d.draw(0.0, 0.0, 16.0, 16.0, &mut l);
        assert!(!l.b.is_empty());
        for (name, _) in FILES { let mut l = List::default(); Docs::default().get(&format!("{name}?native=1")).unwrap().draw(0.0, 0.0, 300.0, 300.0, &mut l); assert!(l.b.len() > 1000, "{name}"); }
    }
}
