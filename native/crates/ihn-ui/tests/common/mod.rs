//! Real app states recorded in Chromium by `native/tools/record-boxes.mjs`, laid out by this crate.
#![allow(dead_code)]
use flate2::read::GzDecoder;
use ihn_ui::computed::Family;
use ihn_ui::dom::Doc;
use ihn_ui::hit::Space;
use ihn_ui::layout::Layout;
use ihn_ui::text::{unit_ceil, Fallback, FontKey, Fonts, Raw};
use ihn_ui::tree::{Id, Kind, Media, Viewport};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
pub mod raster;

pub fn dir() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures") }
/// Where the recorder leaves Chromium's pictures.
pub fn shots() -> PathBuf { let d = std::env::var("IHN_SHOTS").map_or_else(|_| dir().join("../../../../../test-results/ihn-ui-shots"), PathBuf::from); d.canonicalize().unwrap_or(d) }
pub fn gunzip(p: &Path) -> String { let mut s = String::new(); GzDecoder::new(std::fs::File::open(p).unwrap()).read_to_string(&mut s).unwrap(); s }
pub fn css() -> String { gunzip(&dir().join("app.css.gz")) }
/// Names of the recorded states (`IHN_ONLY=a,b` keeps those that contain one of the parts).
pub fn names() -> Vec<String> {
    let only = std::env::var("IHN_ONLY").unwrap_or_default();
    let mut v: Vec<String> = std::fs::read_dir(dir()).unwrap().filter_map(|e| e.unwrap().file_name().into_string().unwrap().strip_suffix(".json.gz").filter(|n| *n != "computed" /* cascade.rs */).map(String::from)).collect();
    v.retain(|n| only.is_empty() || only.split(',').any(|o| n.contains(o)));
    v.sort();
    v
}

/// The fonts of the recording: parts of Android's Roboto, Droid Sans Mono and Noto Sans Symbols (fixtures/fonts).
pub struct System(Vec<(Family, u16, ttf_parser::Face<'static>, rustybuzz::Face<'static>)>);
impl System {
    pub fn load() -> System {
        let font = |n: &str| dir().join(format!("fonts/{n}.ttf"));
        let f = |family, weight: u16, path: PathBuf| { let b: &'static [u8] = Box::leak(std::fs::read(path).ok()?.into_boxed_slice()); Some((family, weight, ttf_parser::Face::parse(b, 0).ok()?, rustybuzz::Face::from_slice(b, 0)?)) };
        System([f(Family::System, 400, font("Roboto-Regular")), f(Family::System, 500, font("Roboto-Medium")), f(Family::System, 700, font("Roboto-Bold")), f(Family::Mono, 400, font("DroidSansMono")), f(Family::Comfortaa, 400, font("NotoSansSymbols"))].into_iter().flatten().collect())
    }
    fn pick(&self, k: &FontKey) -> Option<usize> {
        let m = if k.family == Family::Mono { Family::Mono } else { Family::System };
        let near = |w: u16| (k.weight > 500 && w < k.weight, w.abs_diff(k.weight));
        (0..self.0.len()).filter(|i| self.0[*i].0 == m).min_by_key(|i| near(self.0[*i].1))
    }
    fn face(&self, k: &FontKey) -> Option<&ttf_parser::Face<'static>> { self.pick(k).map(|i| &self.0[i].2) }
    /// The face and glyph that draw `c`.
    pub fn glyph(&self, k: &FontKey, c: char) -> Option<(&ttf_parser::Face<'static>, ttf_parser::GlyphId)> { self.face(k).into_iter().chain(self.0.iter().map(|f| &f.2)).find_map(|f| f.glyph_index(c).map(|g| (f, g))) }
}
impl Fallback for System {
    fn advance(&mut self, k: &FontKey, text: &str, out: &mut Vec<f32>) {
        // With kerning when one face has it all.
        if let Some(f) = self.pick(k).map(|i| &self.0[i]).filter(|f| text.chars().all(|c| f.2.glyph_index(c).is_some())) {
            let mut b = rustybuzz::UnicodeBuffer::new();
            b.push_str(text);
            let g = rustybuzz::shape(&f.3, &[rustybuzz::Feature::new(ttf_parser::Tag::from_bytes(b"liga"), 0, ..)], b);
            let from = out.len();
            out.extend(text.chars().map(|_| 0.0));
            for (i, p) in g.glyph_infos().iter().zip(g.glyph_positions()) { out[from + text[..i.cluster as usize].chars().count()] += p.x_advance as f32 / f.2.units_per_em() as f32 * k.size }
            return;
        }
        for c in text.chars() { out.push(self.glyph(k, c).map_or(if c == '\u{fe0f}' { 0.0 } else { k.size }, |(f, g)| f.glyph_hor_advance(g).unwrap_or(0) as f32 / f.units_per_em() as f32 * k.size)) }
    }
    fn raw(&mut self, k: &FontKey) -> Raw {
        let Some(f) = self.face(k) else { return Raw { ascent: 0.9, descent: 0.2, gap: 0.0, x_height: 0.5, underline: 0.1, thickness: 0.05 } };
        let u = f.units_per_em() as f32;
        Raw { ascent: f.ascender() as f32 / u, descent: -f.descender() as f32 / u, gap: f.line_gap() as f32 / u, x_height: f.x_height().unwrap_or(0) as f32 / u, underline: f.underline_metrics().map_or(0.1, |m| -m.position as f32 / u), thickness: f.underline_metrics().map_or(0.05, |m| m.thickness as f32 / u) }
    }
}
pub fn fonts() -> Fonts {
    let mut f = Fonts::bundled();
    f.set_fallback(Box::new(System::load()));
    f
}

pub struct Page { pub name: String, pub fx: Value, pub doc: Doc, pub layout: Layout, pub vp: Viewport, /** Elements in the recorder's order. */ pub els: Vec<Id>, /** Pixels of small network images, as `data:` URLs by image. */ pub pics: std::collections::HashMap<u32, String> }
const SKIP: [&str; 8] = ["script", "style", "link", "noscript", "iframe", "template", "meta", "title"];
impl Page {
    pub fn load(name: &str, css: &str) -> Page {
        let fx: Value = serde_json::from_str(&gunzip(&dir().join(format!("{name}.json.gz")))).unwrap();
        let n = |v: &Value| v.as_f64().unwrap() as f32;
        let vp = Viewport { w: n(&fx["vp"][0]), h: n(&fx["vp"][1]), dpr: n(&fx["vp"][2]), safe: [0.0; 4] };
        let b = |k: &str| fx["media"][k].as_bool().unwrap();
        // Emulated fractional densities do not zoom layout, so Chromium snapped borders to whole CSS px.
        let mut doc = Doc::new(&[css], Viewport { dpr: vp.dpr.floor().min(1.0), ..vp }, Media { dark: b("dark"), reduced_motion: false, hover: b("hover"), fine_pointer: b("fine") });
        doc.load(&format!("<html{}>{}</html>", fx["root"].as_str().unwrap(), fx["html"].as_str().unwrap()));
        let mut els = vec![];
        fn walk(d: &Doc, id: Id, out: &mut Vec<Id>) {
            if d.tree.element(id).is_none() || SKIP.contains(&d.tree.tag(id)) { return }
            out.push(id);
            for c in d.tree.children(id) { walk(d, c, out) }
        }
        walk(&doc, Id::BODY, &mut els);
        let rec = fx["els"].as_array().unwrap();
        assert_eq!(els.len(), rec.len(), "{name}: parsed another number of elements");
        let mut pics = std::collections::HashMap::new();
        for (id, e) in els.iter().zip(rec) {
            let tag = doc.tree.tag(*id);
            assert_eq!(tag, e["t"].as_str().unwrap(), "{name}");
            if tag == "select" { let o = doc.tree.options(*id); if let Some(o) = o.get(e["v"].as_i64().unwrap_or(0).max(0) as usize) { let v = doc.option_value(*o); doc.set_value(*id, &v, true); } }
            else if let Some(v) = e["v"].as_str() { doc.set_value(*id, v, true); doc.set_checked(*id, !e["k"].is_null()) }
            if let (Some(s), true) = (e["n"].as_array(), tag == "img") { let i = doc.tree.element(*id).unwrap().image; doc.image_loaded(i, Some((s[0].as_u64().unwrap() as u32, s[1].as_u64().unwrap() as u32))); }
            if let Some(p) = e["p"].as_str() { pics.insert(doc.tree.element(*id).unwrap().image, p.to_string()); }
            if !e["m"].is_null() { doc.show_modal(*id) }
            if !e["f"].is_null() { doc.set_focus(*id, false) }
            if !e["y"].is_null() { let now = doc.chain(*id); doc.set_state(ihn_ui::css::selector::state::HOVER, &[], &now); }
            // Values of animations in flight when the state was recorded.
            if let Some(a) = e["a"].as_object() { doc.inline(*id, "animation", Some("none")); for (k, v) in a { doc.inline(*id, k, v.as_str()) } }
            if let Some(o) = e["o"].as_array() { doc.tree[*id].scroll = (n(&o[0]), n(&o[1])) }
        }
        let mut p = Page { name: name.into(), fx, doc, layout: Layout::new(fonts()), vp, els, pics };
        p.settle();
        // The other animations were over.
        for now in [1.0, 1e6] { for (n, vars) in p.doc.anims.tick(now) { p.doc.style.animate(&mut p.doc.tree, n, &p.doc.anims, vars) } }
        p.doc.anims.take_events();
        p.settle();
        p
    }
    /// Styles and layout until container widths stop changing.
    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.doc.style.flush(&mut self.doc.tree, &mut self.doc.anims);
            self.layout.update(&mut self.doc.tree, &self.vp);
            if !self.containers() { break }
        }
    }
    fn containers(&mut self) -> bool {
        let mut again = false;
        for i in 1..self.doc.tree.len() {
            let id = Id(i as u32);
            if !self.doc.tree[id].connected || !matches!(self.doc.tree[id].kind, Kind::Element(_)) || !self.doc.tree.style(id).container { continue }
            if let Some(w) = self.layout.content_width(id) { again |= self.doc.style.set_container(&mut self.doc.tree, id, w) }
        }
        again
    }
    /// Scrolls a box, and lets the layout know.
    pub fn scroll(&mut self, id: Id, y: f32) {
        self.doc.tree[id].scroll.1 = y;
        self.doc.tree.mark(id, ihn_ui::tree::dirty::SCROLL);
        self.layout.update(&mut self.doc.tree, &self.vp);
    }
    /// The first paint, with the pictures that need no network; ends with a stream that shows everything.
    pub fn first_paint(&mut self) -> Vec<u8> {
        let mut out = vec![];
        self.layout.show_edited(true);
        self.layout.snap_grid(1.0);
        self.layout.paint(&mut self.doc.tree, &self.vp, &mut out);
        for i in 1..5000 {
            let Some(m) = self.doc.tree.images.get(i) else { continue };
            let Some(b) = m.url.strip_prefix("data:image/png;base64,") else { continue };
            let b = raster::base64(&b[..64]);
            let n = |k: usize| u32::from_be_bytes(b[k..k + 4].try_into().unwrap());
            if m.size.is_none() { self.doc.image_loaded(i, Some((n(16), n(20)))); }
        }
        self.settle();
        self.layout.paint(&mut self.doc.tree, &self.vp, &mut out);
        out
    }
    /// Every image of the page with its URL, or its pixels when they were recorded.
    pub fn images(&self) -> Vec<(u32, String)> { (1..5000).filter_map(|i| Some((i, self.pics.get(&i).cloned().unwrap_or_else(|| self.doc.tree.images.get(i).map_or(String::new(), |m| m.url.to_string()))))).filter(|m| !m.1.is_empty()).collect() }
    pub fn space(&self) -> Space<'_> { Space::new(&self.doc.tree, &self.layout, self.vp) }
    pub fn find(&self, id: &str) -> Id { self.doc.by_id(id) }
    /// `div#drive-home > div.bar > …` of the last few ancestors.
    pub fn path(&self, id: Id) -> String {
        let one = |i: Id| { let e = self.doc.tree.element(i).unwrap(); let mut s = e.tag.as_str().to_string(); if let Some(a) = e.id { s += "#"; s += a.as_str() } for c in e.classes.iter().take(2) { s += "."; s += c.as_str() } s };
        let mut v: Vec<String> = self.doc.tree.ancestors(id).filter(|a| self.doc.tree.element(*a).is_some()).take(2).map(one).collect();
        v.reverse();
        if self.doc.tree.element(id).is_some() { v.push(one(id)) }
        v.join(" > ")
    }
    /// Non-blank text nodes of an element, in order (adjacent text is one node).
    pub fn texts(&self, id: Id) -> Vec<Id> { self.doc.tree.children(id).filter(|c| self.doc.tree[*c].text().is_some_and(|t| !t.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}').is_empty())).collect() }
}
pub fn rect(v: &Value) -> Option<[f64; 4]> { let a = v.as_array()?; Some([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?, a[3].as_f64()?]) }
pub fn ceil(v: f32) -> f32 { unit_ceil(v) }
impl Page {
    /// A small page for unit tests.
    pub fn html(html: &str, css: &str, w: f32, h: f32, dpr: f32) -> Page {
        let vp = Viewport { w, h, dpr, safe: [0.0; 4] };
        let mut doc = Doc::new(&[css], vp, Media::default());
        doc.load(&format!("<html><body>{html}</body></html>"));
        let mut p = Page { name: "test".into(), fx: Value::Null, doc, layout: Layout::new(fonts()), vp, els: vec![], pics: Default::default() };
        p.settle();
        p
    }
    /// x, y, w, h of the element with this id, from the viewport.
    pub fn at(&self, id: &str) -> [f64; 4] { self.space().rect(self.find(id)).map_or([f64::NAN; 4], |r| r.map(|v| (v * 1000.0).round() / 1000.0)) }
}
