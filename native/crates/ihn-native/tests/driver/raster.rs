//! What the platform draws on the canvases of the app, so that a test can ask whether there is ink somewhere. Text and
//! pictures are grey boxes: their pixels are proven elsewhere (native/android CanvasTest, ihn-ui tests/pixels.rs).

use ihn_core::render::cmd::op as cmd;
use std::collections::HashMap;
use tiny_skia::*;

#[derive(Clone)]
struct State {
    ctm: Transform,
    fill: Color,
    stroke: Color,
    width: f32,
    cap: LineCap,
    join: LineJoin,
    dash: Vec<f32>,
    alpha: f32,
    blend: BlendMode,
    clip: Option<Mask>,
}
impl Default for State {
    fn default() -> State {
        State { ctm: Transform::identity(), fill: Color::BLACK, stroke: Color::BLACK, width: 1.0, cap: LineCap::Butt, join: LineJoin::Miter, dash: vec![], alpha: 1.0, blend: BlendMode::SourceOver, clip: None }
    }
}

struct Surf {
    size: (u32, u32),
    map: Option<Pixmap>,
    now: State,
    saved: Vec<State>,
    path: PathBuilder,
}
impl Surf {
    fn resized(&mut self) {
        self.map = Pixmap::new(self.size.0, self.size.1);
        self.now = State::default();
        self.saved.clear();
    }
}

#[derive(Default)]
pub struct Raster {
    surfs: HashMap<u32, Surf>,
    /// The element of a surface.
    keys: HashMap<u32, u32>,
    paths: HashMap<u32, PathBuilder>,
    cur: u32,
    into: Option<u32>,
    /// The canvases that were made to JPEGs, as they were at that moment.
    pub encoded: Vec<Pixmap>,
    /// How often each surface was cleared or got a picture: a page that is painted anew does that.
    wipes: HashMap<u32, u32>,
}

fn colour(s: &str) -> Color {
    let hex = |s: &str| u8::from_str_radix(s, 16).unwrap_or(0);
    if let Some(h) = s.strip_prefix('#') {
        let c = if h.len() < 6 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
        return Color::from_rgba8(hex(&c[0..2]), hex(&c[2..4]), hex(&c[4..6]), if c.len() > 7 { hex(&c[6..8]) } else { 255 });
    }
    if let Some((_, list)) = s.split_once('(') {
        let v: Vec<f32> = list.trim_end_matches(')').split([',', ' ', '/']).filter(|p| !p.is_empty()).filter_map(|p| p.parse().ok()).collect();
        if v.len() >= 3 {
            return Color::from_rgba8(v[0] as u8, v[1] as u8, v[2] as u8, (v.get(3).unwrap_or(&1.0) * 255.0) as u8);
        }
    }
    match s {
        "white" => Color::WHITE,
        "transparent" => Color::TRANSPARENT,
        _ => Color::BLACK,
    }
}

impl Raster {
    fn paint(c: Color, s: &State) -> Paint<'static> {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba(c.red(), c.green(), c.blue(), c.alpha() * s.alpha).unwrap());
        p.blend_mode = s.blend;
        p
    }
    fn fill(&mut self, path: &Path, c: Option<Color>, blend: Option<BlendMode>) {
        let Some(s) = self.surfs.get_mut(&self.cur) else { return };
        let mut p = Raster::paint(c.unwrap_or(s.now.fill), &s.now);
        if let Some(b) = blend {
            p.blend_mode = b;
        }
        if let Some(m) = &mut s.map {
            m.fill_path(path, &p, FillRule::Winding, s.now.ctm, s.now.clip.as_ref());
        }
    }
    fn stroke(&mut self, path: &Path) {
        let Some(s) = self.surfs.get_mut(&self.cur) else { return };
        let dash = if s.now.dash.is_empty() { None } else { StrokeDash::new(s.now.dash.repeat(2 - (s.now.dash.len() + 1) % 2), 0.0) };
        let stroke = Stroke { width: s.now.width, line_cap: s.now.cap, line_join: s.now.join, dash, ..Default::default() };
        let p = Raster::paint(s.now.stroke, &s.now);
        if let Some(m) = &mut s.map {
            m.stroke_path(path, &p, &stroke, s.now.ctm, s.now.clip.as_ref());
        }
    }
    fn rect(f: &[f64]) -> Option<Path> {
        let (x, y, w, h) = (f[0] as f32, f[1] as f32, f[2] as f32, f[3] as f32);
        Rect::from_ltrb(x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h)).map(PathBuilder::from_rect)
    }
    fn path(&mut self) -> Option<&mut PathBuilder> {
        match self.into {
            Some(id) => self.paths.get_mut(&id),
            None => self.surfs.get_mut(&self.cur).map(|s| &mut s.path),
        }
    }

    /// One command with its integers, floats and text.
    pub fn op(&mut self, code: u8, i: &[u32], f: &[f64], text: &str) {
        if matches!(code, cmd::CLEAR_RECT | cmd::DRAW_IMAGE) {
            *self.wipes.entry(self.cur).or_default() += 1;
        }
        let v: Vec<f32> = f.iter().map(|x| *x as f32).collect();
        match code {
            cmd::CREATE => {
                let size = if i.len() > 2 { (i[1], i[2]) } else { (300, 150) };
                self.surfs.insert(i[0], Surf { size, map: Pixmap::new(size.0, size.1), now: State::default(), saved: vec![], path: PathBuilder::new() });
            }
            cmd::BIND => {
                self.op(cmd::CREATE, &[i[0]], &[], "");
                self.keys.retain(|_, s| *s != i[0]);
                self.keys.insert(i[1], i[0]);
            }
            cmd::DROP => {
                self.surfs.remove(&i[0]);
                self.keys.retain(|_, s| *s != i[0]);
            }
            cmd::WIDTH | cmd::HEIGHT => {
                if let Some(s) = self.surfs.get_mut(&i[0]) {
                    *(if code == cmd::WIDTH { &mut s.size.0 } else { &mut s.size.1 }) = i[1];
                    s.resized();
                }
            }
            cmd::CTX | cmd::SELECT => self.cur = i[0],
            cmd::PATH_BEGIN => {
                self.paths.insert(i[0], PathBuilder::new());
                self.into = Some(i[0]);
            }
            cmd::PATH_END => self.into = None,
            cmd::PATH_DROP => drop(self.paths.remove(&i[0])),
            cmd::MOVE_TO => drop(self.path().map(|p| p.move_to(v[0], v[1]))),
            cmd::LINE_TO => drop(self.path().map(|p| if p.is_empty() { p.move_to(v[0], v[1]) } else { p.line_to(v[0], v[1]) })),
            cmd::QUAD_TO => drop(self.path().map(|p| p.quad_to(v[0], v[1], v[2], v[3]))),
            cmd::BEZIER_TO => drop(self.path().map(|p| p.cubic_to(v[0], v[1], v[2], v[3], v[4], v[5]))),
            cmd::CLOSE_PATH => drop(self.path().map(|p| p.close())),
            cmd::ARC => drop(self.path().map(|p| {
                for n in 0..=48 {
                    let a = v[3] + (v[4] - v[3]) * n as f32 / 48.0;
                    let (x, y) = (v[0] + v[2] * a.cos(), v[1] + v[2] * a.sin());
                    // The outline goes on from where it was, as on a canvas.
                    if p.is_empty() { p.move_to(x, y) } else { p.line_to(x, y) }
                }
            })),
            cmd::RECT | cmd::ROUND_RECT => {
                if let (Some(r), Some(p)) = (Rect::from_xywh(v[0], v[1], v[2], v[3]), self.path()) {
                    p.push_rect(r);
                }
            }
            cmd::STROKE_PATH | cmd::FILL_PATH => {
                if let Some(path) = self.paths.get(&i[0]).and_then(|p| p.clone().finish()) {
                    if code == cmd::STROKE_PATH { self.stroke(&path) } else { self.fill(&path, None, None) }
                }
            }
            cmd::STROKE | cmd::FILL => {
                if let Some(path) = self.surfs.get(&self.cur).and_then(|s| s.path.clone().finish()) {
                    if code == cmd::STROKE { self.stroke(&path) } else { self.fill(&path, None, None) }
                }
            }
            cmd::FILL_RECT => drop(Raster::rect(f).map(|p| self.fill(&p, None, None))),
            cmd::CLEAR_RECT => drop(Raster::rect(f).map(|p| self.fill(&p, Some(Color::BLACK), Some(BlendMode::Clear)))),
            cmd::STROKE_RECT => drop(Raster::rect(f).map(|p| self.stroke(&p))),
            cmd::TO_BLOB | cmd::TO_DATA_URL | cmd::ASYNC_DATA_URL => self.encoded.extend(self.surfs.get(&i[0]).and_then(|s| s.map.clone())),
            cmd::DRAW_IMAGE => self.image(i, &v),
            _ => {
                let Some(s) = self.surfs.get_mut(&self.cur) else { return };
                let now = &mut s.now;
                match code {
                    cmd::SAVE => s.saved.push(s.now.clone()),
                    cmd::RESTORE => drop(s.saved.pop().map(|p| s.now = p)),
                    cmd::SET_TRANSFORM => now.ctm = Transform::from_row(v[0], v[1], v[2], v[3], v[4], v[5]),
                    cmd::SCALE => now.ctm = now.ctm.pre_scale(v[0], v[1]),
                    cmd::TRANSLATE => now.ctm = now.ctm.pre_translate(v[0], v[1]),
                    cmd::ROTATE => now.ctm = now.ctm.pre_concat(Transform::from_rotate(v[0].to_degrees())),
                    cmd::FILL_STYLE => now.fill = colour(text),
                    cmd::STROKE_STYLE => now.stroke = colour(text),
                    cmd::LINE_WIDTH => now.width = v[0],
                    cmd::LINE_CAP => now.cap = [LineCap::Butt, LineCap::Round, LineCap::Square][i[0] as usize],
                    cmd::LINE_JOIN => now.join = [LineJoin::Round, LineJoin::Miter, LineJoin::Bevel][i[0] as usize],
                    cmd::LINE_DASH => now.dash = v,
                    cmd::GLOBAL_ALPHA => now.alpha = v[0],
                    cmd::COMPOSITE => now.blend = [BlendMode::SourceOver, BlendMode::Multiply, BlendMode::DestinationOut][i[0] as usize],
                    cmd::BEGIN_PATH => s.path = PathBuilder::new(),
                    cmd::CLIP => {
                        if let Some(path) = s.path.clone().finish() {
                            match &mut now.clip {
                                Some(m) => m.intersect_path(&path, FillRule::Winding, true, now.ctm),
                                none => {
                                    let mut m = Mask::new(s.size.0.max(1), s.size.1.max(1)).unwrap();
                                    m.fill_path(&path, FillRule::Winding, true, now.ctm);
                                    *none = Some(m);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// `i`: kind, handle; `v`: the 2, 4 or 8 arguments of `drawImage`.
    fn image(&mut self, i: &[u32], v: &[f32]) {
        let from = if i[0] == 0 { self.surfs.get(&i[1]).and_then(|s| s.map.clone()) } else { None };
        if i[0] == 0 && from.is_none() {
            return;
        }
        let size = from.as_ref().map_or((220.0, 311.0), |m| (m.width() as f32, m.height() as f32));
        let (sx, sy, sw, sh, dx, dy, dw, dh) = match v.len() {
            2 => (0.0, 0.0, size.0, size.1, v[0], v[1], size.0, size.1),
            4 => (0.0, 0.0, size.0, size.1, v[0], v[1], v[2], v[3]),
            _ => (v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7]),
        };
        let Some(dst) = Rect::from_xywh(dx, dy, dw, dh) else { return };
        let Some(s) = self.surfs.get_mut(&self.cur) else { return };
        let mut p = Raster::paint(Color::from_rgba8(230, 230, 230, 255), &s.now);
        if let Some(m) = &from {
            let t = Transform::from_translate(-sx, -sy).post_scale(dw / sw, dh / sh).post_translate(dx, dy);
            p.shader = Pattern::new(m.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, s.now.alpha, t);
        }
        if let Some(m) = &mut s.map {
            m.fill_rect(dst, &p, s.now.ctm, s.now.clip.as_ref());
        }
    }

    pub fn has(&self, key: u32) -> bool { self.keys.contains_key(&key) }
    pub fn size(&self, key: u32) -> (u32, u32) { self.keys.get(&key).and_then(|s| self.surfs.get(s)).map_or((0, 0), |s| s.size) }
    /// The pixel at `x`, `y` (0 to 1 over the whole canvas): red, green, blue, alpha.
    pub fn at(&self, key: u32, x: f64, y: f64) -> [u8; 4] {
        let Some(m) = self.keys.get(&key).and_then(|s| self.surfs.get(s)).and_then(|s| s.map.as_ref()) else { return [0; 4] };
        m.pixel((x * m.width() as f64) as u32, (y * m.height() as f64) as u32).map_or([0; 4], |p| { let p = p.demultiply(); [p.red(), p.green(), p.blue(), p.alpha()] })
    }
    /// The darkest channel of a pixel of the last page made to a JPEG of `size`.
    pub fn thumb(&self, size: (u32, u32), x: u32, y: u32) -> Option<u8> {
        let p = self.encoded.iter().rev().find(|m| (m.width(), m.height()) == size)?.pixel(x, y)?;
        Some(p.red().max(p.green()).max(p.blue()))
    }
    pub fn wipes(&self, key: u32) -> u32 { self.keys.get(&key).and_then(|s| self.wipes.get(s)).copied().unwrap_or(0) }
    /// The pixels of a part of a page canvas, in its 794 units.
    pub fn part(&self, key: u32, [x, y, w, h]: [u32; 4]) -> Vec<[u8; 4]> {
        (y * 2..(y + h) * 2).flat_map(|y| (x * 2..(x + w) * 2).map(move |x| (x, y))).map(|(x, y)| self.at(key, x as f64 / 1588.0, y as f64 / 2246.0)).collect()
    }
    /// All pixels of a canvas, to compare two moments.
    pub fn copy(&self, key: u32) -> Vec<u8> { self.keys.get(&key).and_then(|s| self.surfs.get(s)).and_then(|s| s.map.as_ref()).map_or(vec![], |m| m.data().to_vec()) }
}
