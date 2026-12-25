//! Writer of the render stream (docs/native/CONTRACTS.md §2). One place encodes every record, so the Kotlin replayer
//! and the Rust recorder cannot drift; `dump` is the text form used by tests.
use crate::computed::Rgba;

pub const FAMILY: u8 = 5;
pub mod op {
    pub const LAYER: u8 = 1;
    pub const PROPS: u8 = 2;
    pub const FREE: u8 = 3;
    pub const ROOT: u8 = 4;
    pub const IMAGE_REQ: u8 = 5;
    pub const IMAGE_FREE: u8 = 6;
    pub const EDIT: u8 = 7;
    pub const CURSOR: u8 = 8;
    pub const HAPTIC: u8 = 9;
}
pub mod item {
    pub const RECT: u8 = 1;
    pub const RRECT: u8 = 2;
    pub const BORDER: u8 = 3;
    pub const SHADOW: u8 = 4;
    pub const TEXT: u8 = 5;
    pub const PATH: u8 = 6;
    pub const IMAGE: u8 = 7;
    pub const CANVAS: u8 = 8;
    pub const CHILD: u8 = 9;
    pub const SAVE_CLIP: u8 = 10;
    pub const SAVE_CLIP_PATH: u8 = 11;
    pub const SAVE_OPACITY: u8 = 12;
    pub const SAVE_MATRIX: u8 = 13;
    pub const SAVE_MASK: u8 = 14;
    pub const RESTORE: u8 = 15;
    pub const SAVE_COLOUR: u8 = 16;
    pub const TEXT_BLUR: u8 = 17;
}

/// x, y, w, h in CSS px.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct R { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
/// rx, ry of each corner: top-left, top-right, bottom-right, bottom-left.
pub type Radii = [f32; 8];

#[derive(Clone, PartialEq, Debug)]
pub enum Paint {
    Color(Rgba),
    Linear { from: (f32, f32), to: (f32, f32), repeat: bool, stops: Vec<(f32, Rgba)> },
    Pattern { image: u32, tile: R },
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verb { M(f32, f32), L(f32, f32), Q(f32, f32, f32, f32), C(f32, f32, f32, f32, f32, f32), Z }

/// A layer's compositor properties: changing them never re-records its content.
#[derive(Clone, PartialEq, Debug)]
pub struct Props {
    pub x: f32, pub y: f32,
    pub opacity: f32,
    /// Column-major 4×4 about the layer's own origin.
    pub matrix: Option<[f32; 16]>,
    pub clip: Option<(R, Radii)>,
    pub blur: f32,
    pub backdrop_blur: f32,
    pub backdrop_saturate: f32,
    /// Worth keeping as a picture: only the whole of it moves or fades.
    pub still: bool,
    pub scroll: (f32, f32),
}
impl Default for Props {
    fn default() -> Props { Props { x: 0.0, y: 0.0, opacity: 1.0, matrix: None, clip: None, blur: 0.0, backdrop_blur: 0.0, backdrop_saturate: 1.0, still: false, scroll: (0.0, 0.0) } }
}

/// Little-endian appender for one display list or record payload.
#[derive(Default, Clone, PartialEq, Debug)]
pub struct List { pub b: Vec<u8> }
#[allow(clippy::too_many_arguments)]
impl List {
    pub fn u8(&mut self, v: u8) { self.b.push(v) }
    pub fn u16(&mut self, v: u16) { self.b.extend_from_slice(&v.to_le_bytes()) }
    pub fn u32(&mut self, v: u32) { self.b.extend_from_slice(&v.to_le_bytes()) }
    pub fn f(&mut self, v: f32) { self.b.extend_from_slice(&v.to_le_bytes()) }
    pub fn fs(&mut self, v: &[f32]) { for x in v { self.f(*x) } }
    pub fn str(&mut self, s: &str) { self.u32(s.len() as u32); self.b.extend_from_slice(s.as_bytes()) }
    pub fn r(&mut self, r: R) { self.fs(&[r.x, r.y, r.w, r.h]) }
    pub fn paint(&mut self, p: &Paint) {
        match p {
            Paint::Color(c) => { self.u8(0); self.u32(c.0) }
            Paint::Linear { from, to, repeat, stops } => {
                self.u8(1);
                self.fs(&[from.0, from.1, to.0, to.1]);
                self.u8(*repeat as u8);
                self.u8(stops.len() as u8);
                for (at, c) in stops { self.f(*at); self.u32(c.0) }
            }
            Paint::Pattern { image, tile } => { self.u8(2); self.u32(*image); self.r(*tile) }
        }
    }
    pub fn rect(&mut self, r: R, p: &Paint) { self.u8(item::RECT); self.r(r); self.paint(p) }
    pub fn rrect(&mut self, r: R, radii: &Radii, p: &Paint) { self.u8(item::RRECT); self.r(r); self.fs(radii); self.paint(p) }
    pub fn border(&mut self, r: R, radii: &Radii, widths: [f32; 4], colors: [Rgba; 4], style: u8) {
        self.u8(item::BORDER); self.r(r); self.fs(radii); self.fs(&widths);
        for c in colors { self.u32(c.0) }
        self.u8(style)
    }
    pub fn shadow(&mut self, r: R, radii: &Radii, dx: f32, dy: f32, blur: f32, spread: f32, color: Rgba, inset: bool) {
        self.u8(item::SHADOW); self.r(r); self.fs(radii); self.fs(&[dx, dy, blur, spread]); self.u32(color.0); self.u8(inset as u8)
    }
    /// `decoration`: 1 underline, 2 line-through.
    pub fn text(&mut self, x: f32, baseline: f32, family: u8, weight: u16, italic: bool, size: f32, spacing: f32, color: Rgba, decoration: u8, width: f32, s: &str) {
        self.u8(item::TEXT); self.fs(&[x, baseline]); self.u8(family); self.u16(weight); self.u8(italic as u8);
        self.fs(&[size, spacing]); self.u32(color.0); self.u8(decoration); self.f(width); self.str(s)
    }
    /// A blurred `text-shadow`: the next item, a text, is drawn through a blur of this radius (sigma: half of it).
    pub fn text_blur(&mut self, radius: f32) { if radius > 0.0 { self.u8(item::TEXT_BLUR); self.f(radius) } }
    fn verbs(&mut self, path: &[Verb]) {
        self.u32(path.len() as u32);
        for v in path {
            match *v {
                Verb::M(x, y) => { self.u8(0); self.fs(&[x, y]) }
                Verb::L(x, y) => { self.u8(1); self.fs(&[x, y]) }
                Verb::Q(a, b, x, y) => { self.u8(2); self.fs(&[a, b, x, y]) }
                Verb::C(a, b, c, d, x, y) => { self.u8(3); self.fs(&[a, b, c, d, x, y]) }
                Verb::Z => self.u8(4),
            }
        }
    }
    pub fn path(&mut self, m: [f32; 6], fill: Option<Rgba>, evenodd: bool, stroke: Option<(Rgba, f32, u8, u8)>, dash: &[f32], path: &[Verb]) {
        self.u8(item::PATH); self.fs(&m);
        self.u8(fill.is_some() as u8 | (stroke.is_some() as u8) << 1 | (evenodd as u8) << 2);
        let (sc, sw, cap, join) = stroke.unwrap_or((Rgba(0), 0.0, 0, 0));
        self.u32(fill.unwrap_or_default().0); self.u32(sc.0); self.f(sw); self.u8(cap); self.u8(join);
        self.u16(dash.len() as u16); self.fs(dash);
        self.verbs(path)
    }
    /// `src` in fractions of the image.
    pub fn image(&mut self, image: u32, dst: R, radii: &Radii, src: R, opacity: f32) {
        self.u8(item::IMAGE); self.u32(image); self.r(dst); self.fs(radii); self.r(src); self.f(opacity)
    }
    pub fn canvas(&mut self, key: u32, dst: R, radii: &Radii) { self.u8(item::CANVAS); self.u32(key); self.r(dst); self.fs(radii) }
    pub fn child(&mut self, layer: u32) { self.u8(item::CHILD); self.u32(layer) }
    pub fn save_clip(&mut self, r: R, radii: &Radii) { self.u8(item::SAVE_CLIP); self.r(r); self.fs(radii) }
    pub fn save_clip_path(&mut self, path: &[Verb]) { self.u8(item::SAVE_CLIP_PATH); self.verbs(path) }
    pub fn save_opacity(&mut self, o: f32) { self.u8(item::SAVE_OPACITY); self.f(o) }
    pub fn save_matrix(&mut self, m: [f32; 6]) { self.u8(item::SAVE_MATRIX); self.fs(&m) }
    /// Multiplies what is drawn until `restore` by the gradient's alpha over `r`.
    pub fn save_mask(&mut self, r: R, p: &Paint) { self.u8(item::SAVE_MASK); self.r(r); self.paint(p) }
    /// Puts what is drawn until `restore` through a colour matrix: 4 rows (r, g, b, a) × 5 columns, colours 0..1 and not
    /// premultiplied.
    pub fn save_colour(&mut self, m: &[f32; 20]) { self.u8(item::SAVE_COLOUR); self.fs(m) }
    pub fn restore(&mut self) { self.u8(item::RESTORE) }
}

/// Appends one framed record.
pub fn record(out: &mut Vec<u8>, op: u8, payload: &[u8]) {
    out.push(FAMILY);
    out.push(op);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
}
pub fn layer(out: &mut Vec<u8>, id: u32, w: f32, h: f32, list: &List) {
    let mut p = List::default();
    p.u32(id); p.fs(&[w, h]); p.b.extend_from_slice(&list.b);
    record(out, op::LAYER, &p.b)
}
pub fn props(out: &mut Vec<u8>, id: u32, v: &Props) {
    let mut p = List::default();
    p.u32(id); p.fs(&[v.x, v.y, v.opacity]);
    p.u8(v.matrix.is_some() as u8);
    if let Some(m) = &v.matrix { p.fs(m) }
    p.u8(v.clip.is_some() as u8);
    if let Some((r, radii)) = &v.clip { p.r(*r); p.fs(radii) }
    p.fs(&[v.blur, v.backdrop_blur, v.backdrop_saturate, v.scroll.0, v.scroll.1]);
    p.u8(v.still as u8);
    record(out, op::PROPS, &p.b)
}
pub fn free(out: &mut Vec<u8>, id: u32) { record(out, op::FREE, &id.to_le_bytes()) }
pub fn root(out: &mut Vec<u8>, id: u32, background: Rgba) {
    let mut p = List::default();
    p.u32(id); p.u32(background.0);
    record(out, op::ROOT, &p.b)
}
pub fn image_req(out: &mut Vec<u8>, id: u32, url: &str) {
    let mut p = List::default();
    p.u32(id); p.str(url);
    record(out, op::IMAGE_REQ, &p.b)
}
pub fn image_free(out: &mut Vec<u8>, id: u32) { record(out, op::IMAGE_FREE, &id.to_le_bytes()) }
