//! A software renderer of the render stream (CONTRACTS.md §2), to compare `ihn-ui` with Chromium's screenshots.
use super::System;
use ihn_ui::computed::Family;
use ihn_ui::text::{FontKey, TextMetrics};
use ihn_ui::Fonts;
use std::collections::HashMap;
use tiny_skia::*;

type R = [f32; 4];
type K = [f32; 8];
/// 3×3 row-major, for points (x, y, 1).
type H = [f32; 9];
fn mul(a: &H, b: &H) -> H { let mut r = [0.0; 9]; for i in 0..3 { for j in 0..3 { r[i * 3 + j] = (0..3).map(|k| a[i * 3 + k] * b[k * 3 + j]).sum() } } r }
fn shift(x: f32, y: f32) -> H { [1., 0., x, 0., 1., y, 0., 0., 1.] }
fn affine(m: &[f32]) -> H { [m[0], m[2], m[4], m[1], m[3], m[5], 0., 0., 1.] }
fn map(m: &H, x: f32, y: f32) -> (f32, f32) { let w = m[6] * x + m[7] * y + m[8]; let w = if w.abs() < 1e-6 { 1e-6 } else { w }; ((m[0] * x + m[1] * y + m[2]) / w, (m[3] * x + m[4] * y + m[5]) / w) }
fn scale(m: &H) -> f32 { let w = m[8].abs().max(1e-6); ((m[0] * m[4] - m[1] * m[3]).abs() / (w * w)).sqrt() }

#[derive(Clone, Debug)]
pub enum Fill { Color(u32), Linear { p: R, repeat: bool, stops: Vec<(f32, u32)> }, Pattern { image: u32, tile: R } }
#[derive(Clone, Debug)]
pub enum Op {
    Box(R, K, Fill), Border(R, K, [f32; 4], [u32; 4], u8), Shadow(R, K, [f32; 4], u32, bool),
    /** Blurs the next text. */ TextBlur(f32),
    Text { x: f32, y: f32, family: u8, weight: u16, size: f32, spacing: f32, color: u32, deco: u8, width: f32, s: String },
    Path { m: H, fill: Option<u32>, evenodd: bool, stroke: Option<(u32, f32, u8, u8)>, dash: Vec<f32>, path: Option<Path> },
    Image(u32, R, K, R, f32), Canvas(u32, R, K), Child(u32), Clip(R, K), ClipPath(Option<Path>), Opacity(f32), Matrix(H), Mask(R, Fill), Restore, Colour([f32; 20]),
}
#[derive(Default, Clone)]
pub struct Layer { pub w: f32, pub h: f32, pub ops: Vec<Op>, pub p: Props }
#[derive(Clone, Debug)]
pub struct Props { pub x: f32, pub y: f32, pub opacity: f32, pub matrix: Option<H>, pub clip: Option<(R, K)>, pub blur: f32, pub glass: (f32, f32), pub scroll: (f32, f32) }
impl Default for Props { fn default() -> Props { Props { x: 0.0, y: 0.0, opacity: 1.0, matrix: None, clip: None, blur: 0.0, glass: (0.0, 1.0), scroll: (0.0, 0.0) } } }

/// Little-endian reader.
struct Rd<'a>(&'a [u8]);
impl Rd<'_> {
    fn n<const N: usize>(&mut self) -> [u8; N] { let (a, b) = self.0.split_at(N); self.0 = b; a.try_into().unwrap() }
    fn u8(&mut self) -> u8 { self.n::<1>()[0] }
    fn u16(&mut self) -> u16 { u16::from_le_bytes(self.n()) }
    fn u32(&mut self) -> u32 { u32::from_le_bytes(self.n()) }
    fn f(&mut self) -> f32 { let v = f32::from_le_bytes(self.n()); assert!(v.is_finite(), "not a number in the stream"); v }
    fn fs<const N: usize>(&mut self) -> [f32; N] { std::array::from_fn(|_| self.f()) }
    fn str(&mut self) -> String { let n = self.u32() as usize; let (a, b) = self.0.split_at(n); self.0 = b; String::from_utf8(a.into()).unwrap() }
    fn fill(&mut self) -> Fill {
        match self.u8() {
            0 => Fill::Color(self.u32()),
            1 => { let p = self.fs(); let repeat = self.u8() != 0; let n = self.u8(); Fill::Linear { p, repeat, stops: (0..n).map(|_| (self.f(), self.u32())).collect() } }
            2 => Fill::Pattern { image: self.u32(), tile: self.fs() },
            k => panic!("paint {k}"),
        }
    }
    fn path(&mut self) -> Option<Path> {
        let mut b = PathBuilder::new();
        for _ in 0..self.u32() {
            match self.u8() {
                0 => { let [x, y] = self.fs(); b.move_to(x, y) } 1 => { let [x, y] = self.fs(); b.line_to(x, y) }
                2 => { let [a, c, x, y] = self.fs(); b.quad_to(a, c, x, y) } 3 => { let [a, c, d, e, x, y] = self.fs(); b.cubic_to(a, c, d, e, x, y) }
                4 => b.close(), k => panic!("verb {k}"),
            }
        }
        b.finish()
    }
}

#[derive(Default)]
pub struct Scene {
    pub layers: HashMap<u32, Layer>, pub root: u32, pub background: u32, pub images: HashMap<u32, String>,
    /// Records of the last `apply`: LAYER, PROPS, FREE, others.
    pub counts: [usize; 4],
    pixmaps: HashMap<u32, Option<Pixmap>>,
}
impl Scene {
    pub fn apply(&mut self, stream: &[u8]) {
        let mut r = Rd(stream);
        self.counts = [0; 4];
        while !r.0.is_empty() {
            assert_eq!(r.u8(), 5);
            let op = r.u8();
            let n = r.u32() as usize;
            let (a, b) = r.0.split_at(n);
            r.0 = b;
            let mut p = Rd(a);
            match op {
                1 => { let id = p.u32(); let (w, h) = (p.f(), p.f()); let ops = items(&mut p); let l = self.layers.entry(id).or_default(); (l.w, l.h, l.ops) = (w, h, ops); self.counts[0] += 1 }
                2 => { let id = p.u32(); let v = props(&mut p); self.layers.entry(id).or_default().p = v; self.counts[1] += 1 }
                3 => { assert!(self.layers.remove(&p.u32()).is_some(), "free of an unknown layer"); self.counts[2] += 1 }
                4 => { self.root = p.u32(); self.background = p.u32() }
                5 => { let id = p.u32(); let u = p.str(); self.images.insert(id, u); self.counts[3] += 1 }
                _ => self.counts[3] += 1,
            }
            assert!(p.0.is_empty() || op >= 6, "{} bytes left in record {op}", p.0.len())
        }
        for (k, l) in &self.layers { for o in &l.ops { if let Op::Child(c) = o { assert!(self.layers.contains_key(c), "layer {k} shows {c}, which does not exist") } } }
    }
}
fn props(r: &mut Rd) -> Props {
    let mut p = Props { x: r.f(), y: r.f(), opacity: r.f(), ..Props::default() };
    if r.u8() != 0 { let m: [f32; 16] = r.fs(); p.matrix = Some([m[0], m[4], m[12], m[1], m[5], m[13], m[3], m[7], m[15]]) }
    if r.u8() != 0 { p.clip = Some((r.fs(), r.fs())) }
    p.blur = r.f(); p.glass = (r.f(), r.f()); p.scroll = (r.f(), r.f());
    p
}
fn items(r: &mut Rd) -> Vec<Op> {
    let mut v = vec![];
    let mut open = 0;
    while !r.0.is_empty() {
        v.push(match r.u8() {
            1 => Op::Box(r.fs(), [0.0; 8], r.fill()), 2 => Op::Box(r.fs(), r.fs(), r.fill()),
            3 => Op::Border(r.fs(), r.fs(), r.fs(), std::array::from_fn(|_| r.u32()), r.u8()),
            4 => Op::Shadow(r.fs(), r.fs(), r.fs(), r.u32(), r.u8() != 0),
            5 => { let (x, y, family, weight, _i, size, spacing, color, deco, width) = (r.f(), r.f(), r.u8(), r.u16(), r.u8(), r.f(), r.f(), r.u32(), r.u8(), r.f()); Op::Text { x, y, family, weight, size, spacing, color, deco, width, s: r.str() } }
            6 => { let m: [f32; 6] = r.fs(); let f = r.u8(); let (fc, sc, w, cap, join) = (r.u32(), r.u32(), r.f(), r.u8(), r.u8()); let n = r.u16(); let dash = (0..n).map(|_| r.f()).collect(); Op::Path { m: affine(&m), fill: (f & 1 != 0).then_some(fc), evenodd: f & 4 != 0, stroke: (f & 2 != 0).then_some((sc, w, cap, join)), dash, path: r.path() } }
            7 => Op::Image(r.u32(), r.fs(), r.fs(), r.fs(), r.f()), 8 => Op::Canvas(r.u32(), r.fs(), r.fs()), 9 => Op::Child(r.u32()),
            10 => { open += 1; Op::Clip(r.fs(), r.fs()) } 11 => { open += 1; Op::ClipPath(r.path()) } 12 => { open += 1; Op::Opacity(r.f()) }
            13 => { open += 1; Op::Matrix(affine(&r.fs::<6>())) } 14 => { open += 1; Op::Mask(r.fs(), r.fill()) } 15 => { open -= 1; assert!(open >= 0); Op::Restore } 16 => { open += 1; Op::Colour(r.fs()) } 17 => Op::TextBlur(r.f()),
            k => panic!("item {k}"),
        });
    }
    assert_eq!(open, 0, "unbalanced saves");
    v
}

fn color(c: u32) -> Color { Color::from_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8) }
pub fn rrect(r: R, k: K) -> Option<Path> {
    let [x, y, w, h] = r;
    if w <= 0.0 || h <= 0.0 { return None }
    if k == [0.0; 8] { return Some(PathBuilder::from_rect(Rect::from_xywh(x, y, w, h)?)) }
    let mut b = PathBuilder::new();
    let s = [w / (k[0] + k[2]).max(1e-6), w / (k[4] + k[6]).max(1e-6), h / (k[1] + k[7]).max(1e-6), h / (k[3] + k[5]).max(1e-6)].into_iter().fold(1.0, f32::min);
    let k = k.map(|v| v * s);
    let d = 1.0 - 0.5523;
    b.move_to(x + k[0], y);
    b.line_to(x + w - k[2], y); b.cubic_to(x + w - k[2] * d, y, x + w, y + k[3] * d, x + w, y + k[3]);
    b.line_to(x + w, y + h - k[5]); b.cubic_to(x + w, y + h - k[5] * d, x + w - k[4] * d, y + h, x + w - k[4], y + h);
    b.line_to(x + k[6], y + h); b.cubic_to(x + k[6] * d, y + h, x, y + h - k[7] * d, x, y + h - k[7]);
    b.line_to(x, y + k[1]); b.cubic_to(x, y + k[1] * d, x + k[0] * d, y, x + k[0], y);
    b.close();
    b.finish()
}
fn grow(r: R, d: f32) -> R { [r[0] - d, r[1] - d, (r[2] + 2.0 * d).max(0.0), (r[3] + 2.0 * d).max(0.0)] }
fn inner(r: R, k: K, w: [f32; 4]) -> (R, K) {
    let d = [w[3], w[0], w[1], w[0], w[1], w[2], w[3], w[2]];
    ([r[0] + w[3], r[1] + w[0], (r[2] - w[1] - w[3]).max(0.0), (r[3] - w[0] - w[2]).max(0.0)], std::array::from_fn(|i| (k[i] - d[i]).max(0.0)))
}
fn joined(a: &Path, b: Option<&Path>) -> Path { let mut p = PathBuilder::new(); p.push_path(a); if let Some(b) = b { p.push_path(b) } p.finish().unwrap() }
/// `p` seen through `m`.
fn project(p: &Path, m: &H) -> Option<Path> {
    let mut b = PathBuilder::new();
    let t = |q: Point| map(m, q.x, q.y);
    for s in p.segments() {
        match s {
            PathSegment::MoveTo(a) => { let a = t(a); b.move_to(a.0, a.1) } PathSegment::LineTo(a) => { let a = t(a); b.line_to(a.0, a.1) }
            PathSegment::QuadTo(a, c) => { let (a, c) = (t(a), t(c)); b.quad_to(a.0, a.1, c.0, c.1) }
            PathSegment::CubicTo(a, c, d) => { let (a, c, d) = (t(a), t(c), t(d)); b.cubic_to(a.0, a.1, c.0, c.1, d.0, d.1) }
            PathSegment::Close => b.close(),
        }
    }
    b.finish()
}
/// Three box blurs over the premultiplied pixels.
fn blur(p: &mut Pixmap, sigma: f32) {
    if sigma <= 0.05 { return }
    let d = ((sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5).floor() as i32).max(1);
    let (w, h) = (p.width() as usize, p.height() as usize);
    let data = p.data_mut();
    let mut tmp = data.to_vec();
    for pass in 0..3 {
        let (l, r) = if d % 2 == 1 || pass == 2 { (d / 2, d / 2) } else if pass == 0 { (d / 2, d / 2 - 1) } else { (d / 2 - 1, d / 2) };
        let n = (l + r + 1) as u32;
        let line = |data: &[u8], tmp: &mut [u8], start: usize, step: usize, len: usize| {
            for c in 0..4 {
                let at = |i: i32| if i < 0 || i >= len as i32 { 0u32 } else { data[start + i as usize * step + c] as u32 };
                let mut sum: u32 = (-l..=r).map(at).sum();
                for i in 0..len as i32 { tmp[start + i as usize * step + c] = ((sum + n / 2) / n) as u8; sum = sum + at(i + r + 1) - at(i - l) }
            }
        };
        for y in 0..h { line(data, &mut tmp, y * w * 4, 4, w) }
        data.copy_from_slice(&tmp);
        for x in 0..w { line(data, &mut tmp, x * 4, w * 4, h) }
        data.copy_from_slice(&tmp);
    }
}
fn recolour(p: &mut Pixmap, m: &[f32; 20]) {
    for q in p.pixels_mut() {
        let c = q.demultiply();
        let v = [c.red(), c.green(), c.blue(), c.alpha()].map(|v| v as f32 / 255.0);
        let o: [f32; 4] = std::array::from_fn(|i| ((0..4).map(|j| m[i * 5 + j] * v[j]).sum::<f32>() + m[i * 5 + 4]).clamp(0.0, 1.0) * 255.0 + 0.5);
        *q = ColorU8::from_rgba(o[0] as u8, o[1] as u8, o[2] as u8, o[3] as u8).premultiply();
    }
}

pub struct Canvas { pub px: Pixmap, /** Places whose pixels come from outside: images and canvases. */ pub foreign: Vec<Path> }
struct Pen<'a> { s: &'a mut Scene, fonts: &'a mut Fonts, sys: &'a System, w: u32, h: u32, foreign: Vec<Path>, dst: Vec<Pixmap> }
#[derive(Clone)]
struct St { m: H, clip: Option<std::rc::Rc<Mask>> }

pub fn draw(s: &mut Scene, fonts: &mut Fonts, sys: &System, w: u32, h: u32, dpr: f32) -> Canvas {
    let mut px = Pixmap::new(w, h).unwrap();
    px.fill(color(s.background));
    let root = s.root;
    let mut p = Pen { s, fonts, sys, w, h, foreign: vec![], dst: vec![px] };
    p.layer(root, &St { m: [dpr, 0., 0., 0., dpr, 0., 0., 0., 1.], clip: None });
    Canvas { px: p.dst.pop().unwrap(), foreign: p.foreign }
}
impl Pen<'_> {
    fn top(&mut self) -> &mut Pixmap { self.dst.last_mut().unwrap() }
    fn clip(&self, st: &St, p: Option<Path>) -> St {
        let mut m = st.clip.as_ref().map_or_else(|| { let mut m = Mask::new(self.w, self.h).unwrap(); m.data_mut().fill(255); m }, |m| (**m).clone());
        match p.and_then(|p| project(&p, &st.m)) { Some(p) => m.intersect_path(&p, FillRule::Winding, true, Transform::identity()), None => m.clear() }
        St { m: st.m, clip: Some(m.into()) }
    }
    fn begin(&mut self) { let p = Pixmap::new(self.w, self.h).unwrap(); self.dst.push(p) }
    fn end(&mut self, st: &St, opacity: f32) {
        let p = self.dst.pop().unwrap();
        self.top().draw_pixmap(0, 0, p.as_ref(), &PixmapPaint { opacity, ..PixmapPaint::default() }, Transform::identity(), st.clip.as_deref());
    }
    fn paint_with(&mut self, st: &St, f: &Fill, p: &Path, rule: FillRule) {
        let Some(q) = project(p, &st.m) else { return };
        let mut paint = Paint { anti_alias: true, ..Paint::default() };
        let pix;
        // The affine part of the transform is enough for gradients.
        let t = Transform::from_row(st.m[0] / st.m[8], st.m[3] / st.m[8], st.m[1] / st.m[8], st.m[4] / st.m[8], st.m[2] / st.m[8], st.m[5] / st.m[8]);
        match f {
            Fill::Color(c) => paint.set_color(color(*c)),
            Fill::Linear { p, repeat, stops } => {
                // This library blends premultiplied colours: many stops show what a renderer without that does.
                let mut v = vec![];
                for w in stops.windows(2) { let ((a, x), (b, y)) = (w[0], w[1]); for k in 0..16 { let t = k as f32 / 16.0; let ch = |s: u32| { let (x, y) = ((x >> s & 255) as f32, (y >> s & 255) as f32); ((x + (y - x) * t).round() as u32) << s }; v.push(GradientStop::new((a + (b - a) * t).clamp(0.0, 1.0), color(ch(24) | ch(16) | ch(8) | ch(0)))) } }
                if let Some(l) = stops.last() { v.push(GradientStop::new(l.0.clamp(0.0, 1.0), color(l.1))) }
                match LinearGradient::new(Point::from_xy(p[0], p[1]), Point::from_xy(p[2], p[3]), v, if *repeat { SpreadMode::Repeat } else { SpreadMode::Pad }, t) { Some(s) => paint.shader = s, None => return }
            }
            Fill::Pattern { image, tile } => {
                let Some(i) = self.image(*image) else { self.foreign.push(q); return };
                pix = i;
                paint.shader = Pattern::new(pix.as_ref(), SpreadMode::Repeat, FilterQuality::Bilinear, 1.0, t.pre_translate(tile[0], tile[1]).pre_scale(tile[2] / pix.width() as f32, tile[3] / pix.height() as f32));
                self.dst.last_mut().unwrap().fill_path(&q, &paint, rule, Transform::identity(), st.clip.as_deref());
                return;
            }
        }
        self.dst.last_mut().unwrap().fill_path(&q, &paint, rule, Transform::identity(), st.clip.as_deref());
    }
    fn image(&mut self, id: u32) -> Option<Pixmap> {
        let url = self.s.images.get(&id).cloned();
        self.s.pixmaps.entry(id).or_insert_with(|| url.and_then(|u| Pixmap::decode_png(&base64(u.strip_prefix("data:image/png;base64,")?)).ok())).clone()
    }
    fn layer(&mut self, id: u32, st: &St) {
        let Some(l) = self.s.layers.get(&id).cloned() else { return };
        let p = &l.p;
        if p.opacity <= 0.0 { return }
        let mut m = mul(&st.m, &shift(p.x, p.y));
        if let Some(x) = &p.matrix { m = mul(&m, x) }
        let base = St { m, clip: st.clip.clone() };
        if p.glass != (0.0, 1.0) {
            let (r, k) = l.ops.iter().find_map(|o| if let Op::Box(r, k, _) = o { ((r[2] - l.w).abs() < 1.5 && (r[3] - l.h).abs() < 1.5).then_some((*r, *k)) } else { None }).unwrap_or(([0.0, 0.0, l.w, l.h], [0.0; 8]));
            let z = p.glass.0 * scale(&m);
            let Some(area) = rrect(r, k).and_then(|p| project(&p, &m)).map(|p| p.bounds()) else { return };
            let e = 3.0 * z + 2.0;
            let (x0, y0) = ((area.left() - e).floor().max(0.0) as i32, (area.top() - e).floor().max(0.0) as i32);
            let (x1, y1) = ((area.right() + e).ceil().min(self.w as f32) as i32, (area.bottom() + e).ceil().min(self.h as f32) as i32);
            if x1 <= x0 || y1 <= y0 { return }
            let mut b = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32).unwrap();
            for d in &self.dst { b.draw_pixmap(-x0, -y0, d.as_ref(), &PixmapPaint::default(), Transform::identity(), None) }
            blur(&mut b, z);
            // The screen's edge does not fade.
            for q in b.pixels_mut() { if (1..255).contains(&q.alpha()) { let c = q.demultiply(); *q = ColorU8::from_rgba(c.red(), c.green(), c.blue(), 255).premultiply() } }
            let s = p.glass.1;
            if s != 1.0 { let (r, g, b2) = (0.2126 * (1.0 - s), 0.7152 * (1.0 - s), 0.0722 * (1.0 - s)); recolour(&mut b, &[r + s, g, b2, 0., 0., r, g + s, b2, 0., 0., r, g, b2 + s, 0., 0., 0., 0., 0., 1., 0.]) }
            let c = self.clip(&base, rrect(r, k));
            self.top().draw_pixmap(x0, y0, b.as_ref(), &PixmapPaint { opacity: p.opacity, ..PixmapPaint::default() }, Transform::identity(), c.clip.as_deref());
        }
        let group = p.opacity < 1.0 || p.blur > 0.0;
        if group { self.begin() }
        let mut c = if group { St { m, clip: None } } else { base.clone() };
        if let Some((r, k)) = p.clip { c = self.clip(&c, rrect(r, k)) }
        c.m = mul(&c.m, &shift(-p.scroll.0, -p.scroll.1));
        self.ops(&l.ops, c);
        if group { if p.blur > 0.0 { let s = p.blur * scale(&m); blur(self.top(), s) } self.end(&base, p.opacity) }
    }
    fn ops(&mut self, ops: &[Op], first: St) {
        enum Save { State(St), Group(St, f32), Mask(St, R, Fill), Colour(St, [f32; 20]) }
        let mut st = first;
        let mut stack = vec![];
        let mut soft = 0.0;
        for o in ops {
            match o {
                Op::TextBlur(b) => { soft = *b; self.begin() }
                Op::Box(r, k, f) => if let Some(p) = rrect(*r, *k) { self.paint_with(&st, f, &p, FillRule::Winding) },
                Op::Border(r, k, w, c, style) => self.border(&st, *r, *k, *w, *c, *style),
                Op::Shadow(r, k, v, c, inset) => self.shadow(&st, *r, *k, *v, *c, *inset),
                Op::Text { x, y, family, weight, size, spacing, color, deco, width, s } => {
                    let key = FontKey { family: [Family::Comfortaa, Family::DmSans, Family::System, Family::Mono][*family as usize], weight: *weight, italic: false, size: *size };
                    let mut adv = vec![];
                    self.fonts.advance(&key, s, *spacing != 0.0, &mut adv);
                    let mut at = *x;
                    let mut b = PathBuilder::new();
                    for (c, a) in s.chars().zip(&adv) {
                        let own = self.fonts.outline_face(key.family, *weight).and_then(|f| f.glyph_index(c).map(|g| (f, g)));
                        if let Some((f, g)) = own.or_else(|| self.sys.glyph(&key, c)) { let z = *size / f.units_per_em() as f32; f.outline_glyph(g, &mut Outline { b: &mut b, x: at, y: *y, z }); }
                        at += a + spacing;
                    }
                    if let Some(p) = b.finish() { self.paint_with(&st, &Fill::Color(*color), &p, FillRule::Winding) }
                    if *deco & 1 != 0 { let z = scale(&st.m); let t = (size * z / 10.0).max(1.0).round() / z; if let Some(p) = rrect([*x, (y * z + (size * z / 20.0).ceil().max(1.0)).round() / z, *width, t], [0.0; 8]) { self.paint_with(&st, &Fill::Color(*color), &p, FillRule::Winding) } }
                    if soft > 0.0 { let z = soft / 2.0 * scale(&st.m); blur(self.top(), z); self.end(&st, 1.0); soft = 0.0 }
                }
                Op::Path { m, fill, evenodd, stroke, dash, path } => {
                    let Some(p) = path else { continue };
                    let s2 = St { m: mul(&st.m, m), clip: st.clip.clone() };
                    if let Some(c) = fill { self.paint_with(&s2, &Fill::Color(*c), p, if *evenodd { FillRule::EvenOdd } else { FillRule::Winding }) }
                    if let Some((c, w, cap, join)) = stroke {
                        let s = Stroke { width: *w, line_cap: [LineCap::Butt, LineCap::Round, LineCap::Square][*cap as usize], line_join: [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel][*join as usize], miter_limit: 4.0, dash: if dash.len() >= 2 { StrokeDash::new(dash.clone(), 0.0) } else { None } };
                        let k = scale(&s2.m);
                        let p2 = match &s.dash { Some(d) => p.dash(d, k), None => Some(p.clone()) };
                        if let Some(q) = p2.and_then(|p| p.stroke(&s, k)) { self.paint_with(&s2, &Fill::Color(*c), &q, FillRule::Winding) }
                    }
                }
                Op::Image(id, r, k, src, _) => {
                    let Some(p) = rrect(*r, *k) else { continue };
                    let tile = [r[0] - src[0] * r[2] / src[2], r[1] - src[1] * r[3] / src[3], r[2] / src[2], r[3] / src[3]];
                    self.paint_with(&st, &Fill::Pattern { image: *id, tile }, &p, FillRule::Winding)
                }
                Op::Canvas(_, r, k) => if let Some(p) = rrect(*r, *k).and_then(|p| project(&p, &st.m)) { self.foreign.push(p) },
                Op::Child(id) => { let s = st.clone(); self.layer(*id, &s) }
                Op::Clip(r, k) => { stack.push(Save::State(st.clone())); st = self.clip(&st, rrect(*r, *k)) }
                Op::ClipPath(p) => { stack.push(Save::State(st.clone())); st = self.clip(&st, p.clone()) }
                Op::Matrix(m) => { stack.push(Save::State(st.clone())); st.m = mul(&st.m, m) }
                Op::Opacity(a) => { stack.push(Save::Group(st.clone(), *a)); self.begin(); st.clip = None }
                Op::Mask(r, f) => { stack.push(Save::Mask(st.clone(), *r, f.clone())); self.begin(); st.clip = None }
                Op::Colour(m) => { stack.push(Save::Colour(st.clone(), *m)); self.begin(); st.clip = None }
                Op::Restore => match stack.pop().unwrap() {
                    Save::State(s) => st = s,
                    Save::Group(s, a) => { self.end(&s, a); st = s }
                    Save::Colour(s, m) => { recolour(self.top(), &m); self.end(&s, 1.0); st = s }
                    Save::Mask(s, r, f) => {
                        self.begin();
                        if let Some(p) = rrect(r, [0.0; 8]) { self.paint_with(&St { m: s.m, clip: None }, &f, &p, FillRule::Winding) }
                        let m = self.dst.pop().unwrap();
                        self.top().draw_pixmap(0, 0, m.as_ref(), &PixmapPaint { blend_mode: BlendMode::DestinationIn, ..PixmapPaint::default() }, Transform::identity(), None);
                        self.end(&s, 1.0);
                        st = s
                    }
                },
            }
        }
    }
    fn border(&mut self, st: &St, r: R, k: K, w: [f32; 4], c: [u32; 4], style: u8) {
        let Some(o) = rrect(r, k) else { return };
        let (ir, ik) = inner(r, k, w);
        let Some(one) = (0..4).find(|j| w[*j] > 0.0) else { return };
        let same = (0..4).filter(|i| w[*i] > 0.0).all(|i| c[i] == c[one]);
        if style != 0 {
            let h = w[one];
            let Some(p) = rrect(grow(r, -h / 2.0), k.map(|v| (v - h / 2.0).max(0.0))) else { return };
            let (on, off) = if style == 1 { (if h < 3.0 { 3.0 * h } else { 2.0 * h }, if h < 3.0 { 2.0 * h } else { h }) } else { (0.01, 2.0 * h) };
            let s = Stroke { width: h, line_cap: if style == 2 { LineCap::Round } else { LineCap::Butt }, dash: StrokeDash::new(vec![on, off], 0.0), ..Stroke::default() };
            let k = scale(&st.m);
            if let Some(q) = s.dash.as_ref().and_then(|d| p.dash(d, k)).and_then(|p| p.stroke(&s, k)) { self.paint_with(st, &Fill::Color(c[one]), &q, FillRule::Winding) }
            return;
        }
        let ring = joined(&o, rrect(ir, ik).as_ref());
        if same { return self.paint_with(st, &Fill::Color(c[one]), &ring, FillRule::EvenOdd) }
        let (x0, y0, x1, y1) = (r[0], r[1], r[0] + r[2], r[1] + r[3]);
        let (a0, b0, a1, b1) = (ir[0], ir[1], ir[0] + ir[2], ir[1] + ir[3]);
        // With radii the mitre goes on towards the middle.
        let deep = |x: f32, y: f32, a: f32, b: f32| if k == [0.0; 8] { (a, b) } else { let t = (r[2].min(r[3]) / 2.0) / (a - x).abs().max((b - y).abs()).max(0.01); (x + (a - x) * t, y + (b - y) * t) };
        let (tl, tr, br, bl) = (deep(x0, y0, a0, b0), deep(x1, y0, a1, b0), deep(x1, y1, a1, b1), deep(x0, y1, a0, b1));
        for (i, q) in [[(x0, y0), (x1, y0), tr, tl], [(x1, y0), (x1, y1), br, tr], [(x1, y1), (x0, y1), bl, br], [(x0, y1), (x0, y0), tl, bl]].iter().enumerate() {
            if w[i] <= 0.0 || c[i] >> 24 == 0 { continue }
            let mut b = PathBuilder::new();
            b.move_to(q[0].0, q[0].1); for p in &q[1..] { b.line_to(p.0, p.1) } b.close();
            let only = self.clip(st, b.finish());
            self.paint_with(&only, &Fill::Color(c[i]), &ring, FillRule::EvenOdd)
        }
    }
    fn shadow(&mut self, st: &St, r: R, k: K, v: [f32; 4], c: u32, inset: bool) {
        let [dx, dy, b, spread] = v;
        let d = if inset { -spread } else { spread };
        let s = grow([r[0] + dx, r[1] + dy, r[2], r[3]], d);
        let sk = k.map(|v| if v == 0.0 { 0.0 } else if d > 0.0 && v < d { v + d * (1.0 + (v / d - 1.0).powi(3)) } else { (v + d).max(0.0) });
        let shape = rrect(s, sk);
        let far = grow(r, b * 2.0 + dx.abs() + dy.abs() + spread.abs() + 4.0);
        // Only the part of the picture it can reach.
        let z = b / 2.0 * scale(&st.m);
        let Some(area) = rrect(far, [0.0; 8]).and_then(|p| project(&p, &st.m)).map(|p| p.bounds()) else { return };
        let (x0, y0) = ((area.left() - 3.0 * z).floor().max(0.0) as i32, (area.top() - 3.0 * z).floor().max(0.0) as i32);
        let (x1, y1) = ((area.right() + 3.0 * z).ceil().min(self.w as f32) as i32, (area.bottom() + 3.0 * z).ceil().min(self.h as f32) as i32);
        if x1 <= x0 || y1 <= y0 { return }
        self.dst.push(Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32).unwrap());
        let free = St { m: mul(&shift(-x0 as f32, -y0 as f32), &st.m), clip: None };
        if inset { if let Some(f) = rrect(far, [0.0; 8]) { let p = joined(&f, shape.as_ref()); self.paint_with(&free, &Fill::Color(c), &p, FillRule::EvenOdd) } }
        else if let Some(p) = &shape { self.paint_with(&free, &Fill::Color(c), p, FillRule::Winding) }
        blur(self.dst.last_mut().unwrap(), z);
        let clip = if inset { self.clip(st, rrect(r, k)) } else {
            // Everything but the box.
            let mut out = PathBuilder::new();
            if let Some(p) = rrect([-1e4, -1e4, 3e4, 3e4], [0.0; 8]) { out.push_path(&p) }
            if let Some(p) = rrect(r, k) { out.push_path(&p) }
            let p = out.finish().and_then(|p| project(&p, &st.m));
            let mut m = Mask::new(self.w, self.h).unwrap();
            if let Some(p) = p { m.fill_path(&p, FillRule::EvenOdd, true, Transform::identity()) }
            if let Some(c) = &st.clip { for (a, b) in m.data_mut().iter_mut().zip(c.data()) { *a = (*a as u32 * *b as u32 / 255) as u8 } }
            St { m: st.m, clip: Some(m.into()) }
        };
        let p = self.dst.pop().unwrap();
        self.top().draw_pixmap(x0, y0, p.as_ref(), &PixmapPaint::default(), Transform::identity(), clip.clip.as_deref());
    }
}
struct Outline<'a> { b: &'a mut PathBuilder, x: f32, y: f32, z: f32 }
impl ttf_parser::OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) { self.b.move_to(self.x + x * self.z, self.y - y * self.z) }
    fn line_to(&mut self, x: f32, y: f32) { self.b.line_to(self.x + x * self.z, self.y - y * self.z) }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) { self.b.quad_to(self.x + a * self.z, self.y - b * self.z, self.x + x * self.z, self.y - y * self.z) }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) { self.b.cubic_to(self.x + a * self.z, self.y - b * self.z, self.x + c * self.z, self.y - d * self.z, self.x + x * self.z, self.y - y * self.z) }
    fn close(&mut self) { self.b.close() }
}
pub fn base64(s: &str) -> Vec<u8> {
    let (mut out, mut acc, mut bits) = (vec![], 0u32, 0);
    for c in s.bytes() {
        let v = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'+' => 62, b'/' => 63, _ => continue };
        acc = acc << 6 | v as u32; bits += 6;
        if bits >= 8 { bits -= 8; out.push((acc >> bits) as u8) }
    }
    out
}
