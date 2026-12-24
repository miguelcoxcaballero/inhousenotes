//! Text measurement: shaping with the bundled fonts (kerning, ligatures) and line metrics rounded like Chrome's.
//!
//! Advances are linear in the font size (unhinted, subpixel positioned), so a string is shaped once per face, in font
//! units, and only scaled afterwards. Families that are not bundled (`System`, `Mono`) and characters that a bundled
//! face lacks go to [`Fallback`], which on Android asks the platform's own text stack.
use crate::computed::{Computed, Family};
use std::collections::HashMap;
use std::rc::Rc;

/// What selects a face and its scale.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FontKey { pub family: Family, pub weight: u16, pub italic: bool, pub size: f32 }
impl FontKey {
    pub fn of(c: &Computed) -> FontKey { FontKey { family: c.family, weight: c.font_weight, italic: c.italic, size: c.font_size } }
}

/// Line metrics in px. `ascent` and `descent` are whole numbers, as in Chrome.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct LineMetrics {
    pub ascent: f32,
    pub descent: f32,
    /// `line-height: normal`.
    pub height: f32,
    pub x_height: f32,
    /// Unrounded, for painting decorations.
    pub underline: (f32, f32), // offset below the baseline, thickness
}

/// Unrounded vertical metrics of a font, as fractions of the font size.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Raw { pub ascent: f32, pub descent: f32, pub gap: f32, pub x_height: f32, pub underline: f32, pub thickness: f32 }

/// Text measured by the platform: system fonts and characters outside the bundled faces.
pub trait Fallback {
    /// Appends one advance per `char` (px); a cluster's advance is on its first char.
    fn advance(&mut self, font: &FontKey, text: &str, out: &mut Vec<f32>);
    fn raw(&mut self, font: &FontKey) -> Raw;
}

/// Text measurement as layout sees it.
pub trait TextMetrics {
    /// Appends one advance per `char` of `text` (px, without letter spacing); a cluster's advance is on its first
    /// char. `spaced`: letter spacing is set, which disables ligatures.
    fn advance(&mut self, font: &FontKey, text: &str, spaced: bool, out: &mut Vec<f32>);
    fn line(&mut self, font: &FontKey) -> LineMetrics;
}

struct Face { family: Family, weight: u16, shaper: rustybuzz::Face<'static>, upm: f32, raw: Raw }

/// The faces the app ships and the measurement cache.
pub struct Fonts {
    faces: Vec<Face>,
    fallback: Option<Box<dyn Fallback>>,
    /// Pixels of the screen per CSS px: Chrome's line metrics are whole ones of these.
    dpr: f32,
    shaped: HashMap<(u8, bool), HashMap<Box<str>, Rc<[i32]>>>,
    lines: Vec<(FontKey, LineMetrics)>,
    count: usize,
}

const BUNDLED: [(Family, u16, &[u8]); 7] = [
    (Family::Comfortaa, 400, include_bytes!("../../../../vendor/fonts/ui-0.ttf")),
    (Family::Comfortaa, 500, include_bytes!("../../../../vendor/fonts/ui-1.ttf")),
    (Family::Comfortaa, 600, include_bytes!("../../../../vendor/fonts/ui-2.ttf")),
    (Family::Comfortaa, 700, include_bytes!("../../../../vendor/fonts/ui-3.ttf")),
    (Family::DmSans, 400, include_bytes!("../../../../vendor/fonts/ui-4.ttf")),
    (Family::DmSans, 500, include_bytes!("../../../../vendor/fonts/ui-5.ttf")),
    (Family::DmSans, 600, include_bytes!("../../../../vendor/fonts/ui-6.ttf")),
];
/// Cached strings before the cache is dropped: far more than one screen shows.
const CACHE: usize = 8192;
/// A char the face has no glyph for.
const MISSING: i32 = i32::MIN;

impl Default for Fonts { fn default() -> Fonts { Fonts::bundled() } }
impl Fonts {
    /// Comfortaa and DM Sans, compiled in.
    pub fn bundled() -> Fonts {
        let mut f = Fonts { faces: vec![], fallback: None, dpr: 1.0, shaped: HashMap::new(), lines: vec![], count: 0 };
        for (family, weight, data) in BUNDLED { f.add(family, weight, data); }
        f
    }
    /// Adds a face from memory (`System` or `Mono` on platforms whose font files can be read). `false`: not a font.
    pub fn add(&mut self, family: Family, weight: u16, data: &'static [u8]) -> bool {
        let Some(shaper) = rustybuzz::Face::from_slice(data, 0) else { return false };
        let upm = shaper.units_per_em() as f32;
        let u = shaper.underline_metrics();
        let raw = Raw {
            ascent: shaper.ascender() as f32 / upm, descent: -shaper.descender() as f32 / upm, gap: shaper.line_gap() as f32 / upm,
            x_height: shaper.x_height().map_or(0.5, |x| x as f32 / upm),
            underline: u.map_or(0.1, |u| -u.position as f32 / upm), thickness: u.map_or(0.05, |u| u.thickness as f32 / upm),
        };
        self.faces.push(Face { family, weight, shaper, upm, raw });
        true
    }
    /// Sets the density of the screen.
    pub fn set_dpr(&mut self, dpr: f32) { if self.dpr != dpr { self.dpr = dpr; self.lines.clear() } }
    /// Whole pixels of the screen, downwards.
    pub fn floor(&self, v: f32) -> f32 { (v * self.dpr + 1e-3).floor() / self.dpr }
    pub fn ceil(&self, v: f32) -> f32 { (v * self.dpr - 1e-3).ceil() / self.dpr }
    pub fn set_fallback(&mut self, f: Box<dyn Fallback>) { self.fallback = Some(f); self.lines.clear() }

    /// CSS font matching among the weights of a family.
    fn face(&self, family: Family, weight: u16) -> Option<usize> {
        let score = |w: u16| -> u32 {
            let (w, want) = (w as i32, weight as i32);
            (if (400..=500).contains(&want) {
                if w >= want && w <= 500 { w - want } else if w < want { 1000 + want - w } else { 2000 + w }
            } else if want < 400 { if w <= want { want - w } else { 1000 + w } } else if w >= want { w - want } else { 1000 + want - w }) as u32
        };
        self.faces.iter().enumerate().filter(|(_, f)| f.family == family).min_by_key(|(_, f)| score(f.weight)).map(|(i, _)| i)
    }
    /// The weight of the face that draws `weight` (what the render stream carries).
    pub fn weight(&self, family: Family, weight: u16) -> u16 { self.face(family, weight).map_or(weight, |i| self.faces[i].weight) }
    /// The font data behind a key, for rasterisers in tests.
    pub fn outline_face(&self, family: Family, weight: u16) -> Option<&ttf_parser::Face<'static>> { self.face(family, weight).map(|i| &*self.faces[i].shaper) }

    fn raw(&mut self, key: &FontKey) -> Raw {
        if let Some(i) = self.face(key.family, key.weight) { return self.faces[i].raw }
        match &mut self.fallback {
            Some(f) => f.raw(key),
            None => Raw { ascent: 0.93, descent: 0.24, gap: 0.0, x_height: 0.52, underline: 0.1, thickness: 0.05 },
        }
    }

    /// Advances of `text` in font units, one per char.
    fn shape(&mut self, face: usize, spaced: bool, text: &str) -> Rc<[i32]> {
        let cache = self.shaped.entry((face as u8, spaced)).or_default();
        if let Some(v) = cache.get(text) { return v.clone() }
        self.count += 1;
        if self.count > CACHE { self.shaped.clear(); self.count = 1; }
        let f = &self.faces[face].shaper;
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let off = [rustybuzz::Feature::new(ttf_parser::Tag::from_bytes(b"liga"), 0, ..), rustybuzz::Feature::new(ttf_parser::Tag::from_bytes(b"clig"), 0, ..)];
        let glyphs = rustybuzz::shape(f, if spaced { &off } else { &[] }, buffer);
        let mut by_byte = vec![0i32; text.len()];
        for (i, p) in glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()) {
            let slot = &mut by_byte[i.cluster as usize];
            if i.glyph_id == 0 { *slot = MISSING } else if *slot != MISSING { *slot += p.x_advance }
        }
        let v: Rc<[i32]> = text.char_indices().map(|(i, c)| if c == '\n' || c == '\u{200b}' { 0 } else { by_byte[i] }).collect();
        self.shaped.entry((face as u8, spaced)).or_default().insert(text.into(), v.clone());
        v
    }
}

impl TextMetrics for Fonts {
    fn advance(&mut self, font: &FontKey, text: &str, spaced: bool, out: &mut Vec<f32>) {
        let Some(face) = self.face(font.family, font.weight) else {
            match &mut self.fallback {
                Some(f) => f.advance(font, text, out),
                None => out.extend(text.chars().map(|_| font.size * 0.5)),
            }
            return;
        };
        let units = self.shape(face, spaced, text);
        let k = scaled(font.size, self.dpr) / self.faces[face].upm;
        let at = out.len();
        out.extend(units.iter().map(|u| if *u == MISSING { f32::NAN } else { *u as f32 * k }));
        if !units.contains(&MISSING) { return }
        // Runs of missing characters are measured in the platform's fallback fonts.
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut i = 0;
        while i < chars.len() {
            if !out[at + i].is_nan() { i += 1; continue }
            let start = i;
            while i < chars.len() && out[at + i].is_nan() { i += 1 }
            let run = &text[chars[start].0..chars.get(i).map_or(text.len(), |c| c.0)];
            let mut v = Vec::new();
            let system = FontKey { family: Family::System, ..*font };
            if let Some(s) = self.face(Family::System, font.weight) {
                let u = self.shape(s, spaced, run);
                let k = scaled(font.size, self.dpr) / self.faces[s].upm;
                v.extend(u.iter().map(|x| if *x == MISSING { font.size } else { *x as f32 * k }));
            } else if let Some(f) = &mut self.fallback { f.advance(&system, run, &mut v) }
            v.resize(i - start, if v.is_empty() { font.size } else { 0.0 });
            out[at + start..at + i].copy_from_slice(&v);
        }
    }
    fn line(&mut self, font: &FontKey) -> LineMetrics {
        if let Some((_, m)) = self.lines.iter().find(|(k, _)| k == font) { return *m }
        let r = self.raw(font);
        let (s, z) = (font.size, font.size * self.dpr);
        let round = |v: f32| (v + 0.5).floor();
        let (mut ascent, mut descent) = (round(r.ascent * z), round(r.descent * z));
        // SimpleFontData::PlatformInit: a px of the ascent goes to the descent for system fonts drawn with subpixel positioning.
        let system = matches!(font.family, Family::System | Family::Mono);
        if system && self.dpr >= 1.5 && descent < r.descent * z && ascent >= 1.0 { descent += 1.0; ascent -= 1.0; }
        let m = LineMetrics {
            ascent: ascent / self.dpr, descent: descent / self.dpr, height: (ascent + descent + round(r.gap * z)) / self.dpr, x_height: r.x_height * s,
            underline: (r.underline * s, (r.thickness * s).max(1.0 / self.dpr)),
        };
        if self.lines.len() > 64 { self.lines.clear() }
        self.lines.push((*font, m));
        m
    }
}

/// FreeType scales glyphs to a size in 1/64 px; Skia truncates to it.
fn scaled(size: f32, dpr: f32) -> f32 { (size * dpr * 64.0 + 1e-3).floor() / 64.0 / dpr }

/// Chrome's layout unit: 1/64 px.
pub fn unit_ceil(v: f32) -> f32 { (v * 64.0 - 0.001).ceil() / 64.0 }
pub fn unit_floor(v: f32) -> f32 { (v * 64.0 + 0.001).floor() / 64.0 }

#[cfg(test)]
mod tests {
    use super::*;
    fn width(f: &mut Fonts, family: Family, weight: u16, size: f32, spacing: f32, s: &str) -> f32 {
        let mut v = vec![];
        f.advance(&FontKey { family, weight, italic: false, size }, s, spacing != 0.0, &mut v);
        unit_ceil(v.iter().map(|a| a + spacing).sum())
    }
    /// Widths, heights and baselines measured by Chromium (dpr 1 and 3 give the same for web fonts).
    #[test]
    fn matches_chromium() {
        if let Ok(path) = std::env::var("IHN_PROBE") { return probe(&path) }
        let mut f = Fonts::bundled();
        for (family, weight, size, spacing, text, w, h, base) in include!("../tests/text-reference.in") {
            let got = width(&mut f, family, weight, size, spacing, text);
            assert!((got - w).abs() <= 1.0 / 32.0, "{family:?} {weight} {size} {spacing} {text:?}: {got} != {w}");
            let m = f.line(&FontKey { family, weight, italic: false, size });
            assert_eq!((m.height, m.ascent), (h, base), "{family:?} {size}");
        }
    }
    /// `IHN_PROBE=<tsv>`: a larger comparison, family index, weight, size, spacing, width, height, baseline, text.
    fn probe(path: &str) {
        let mut f = Fonts::bundled();
        f.add(Family::System, 400, Box::leak(std::fs::read("/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf").unwrap().into()));
        let (mut n, mut bad, mut worst) = (0, 0, 0.0f32);
        for l in std::fs::read_to_string(path).unwrap().lines() {
            let c: Vec<&str> = l.split('\t').collect();
            let p = |i: usize| c[i].parse::<f32>().unwrap();
            let family = [Family::Comfortaa, Family::DmSans, Family::System][p(0) as usize];
            let got = width(&mut f, family, p(1) as u16, p(2), p(3), c[7]);
            let m = f.line(&FontKey { family, weight: p(1) as u16, italic: false, size: p(2) });
            let base = m.ascent + ((m.height - m.ascent - m.descent) / 2.0).floor();
            n += 1;
            worst = worst.max((got - p(4)).abs());
            if (got - p(4)).abs() > 1.0 / 32.0 || m.height != p(5) || (base - p(6)).abs() > 0.01 {
                bad += 1;
                if bad < 30 { println!("{family:?} {} {} {} {:?}: {got} {} {base} != {} {} {}", p(1), p(2), p(3), c[7], m.height, p(4), p(5), p(6)) }
            }
        }
        println!("{bad} of {n} differ, worst width {worst}");
        assert_eq!(bad, 0);
    }
    #[test]
    fn missing_glyphs_use_the_fallback() {
        struct Fixed;
        impl Fallback for Fixed {
            fn advance(&mut self, _: &FontKey, t: &str, out: &mut Vec<f32>) { out.extend(t.chars().map(|_| 7.0)) }
            fn raw(&mut self, _: &FontKey) -> Raw { Raw { ascent: 1.0, descent: 0.25, gap: 0.0, x_height: 0.5, underline: 0.1, thickness: 0.05 } }
        }
        let mut f = Fonts::bundled();
        f.set_fallback(Box::new(Fixed));
        let mut v = vec![];
        f.advance(&FontKey { family: Family::Comfortaa, weight: 700, italic: false, size: 10.0 }, "a\u{65e5}\u{672c}b", false, &mut v);
        assert_eq!((v.len(), v[1], v[2]), (4, 7.0, 7.0));
        assert!(v[0] > 4.0 && v[3] > 4.0);
        assert_eq!(f.line(&FontKey { family: Family::System, weight: 400, italic: false, size: 12.0 }).height, 15.0);
    }
}
