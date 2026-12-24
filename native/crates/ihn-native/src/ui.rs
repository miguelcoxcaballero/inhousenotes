//! The seam to `ihn-ui` (docs/native/CONTRACTS.md §1): what the engine uses of it, and the encodings of the platform.
//! Without the feature `ui` there is a stand-in that keeps and draws nothing (engine tests, headless builds).

use crate::platform::Platform;
use ihn_app::abi::Node;
use ihn_core::codec::Reader;
use std::sync::Arc;

#[cfg(feature = "ui")]
pub use ihn_ui::{Media, Request, Sink, Ui, Viewport};
#[cfg(not(feature = "ui"))]
pub use stub::{Media, Request, Sink, Ui, Viewport};

/// The key of a canvas element for the platform, its `width` and its `height`.
pub fn canvas(ui: &mut Ui, n: Node) -> (u32, u32, u32) {
    #[cfg(feature = "ui")]
    {
        let id = ui.doc.node(n.0);
        if let Some(e) = ui.doc.tree.element(id) {
            return (ihn_ui::paint::canvas_key(&ui.doc.tree, id), e.canvas.0, e.canvas.1);
        }
    }
    let _ = (ui, n);
    (0, 300, 150)
}

/// `canvas.width = v` / `canvas.height = v` by a command: also the element's natural size.
pub fn canvas_size(ui: &mut Ui, key: u32, name: &str, v: u32) {
    #[cfg(feature = "ui")]
    {
        let id = ihn_ui::paint::canvas_node(key);
        let old = ui.doc.tree.element(id).filter(|e| e.tag == "canvas").map(|e| if name == "width" { e.canvas.0 } else { e.canvas.1 });
        if old.is_some_and(|o| o != v) {
            ui.doc.attr(id, name, Some(&v.to_string()));
        }
    }
    let _ = (ui, key, name, v);
}

pub fn new(html: &str, css: &[&str], vp: Viewport, media: Media, platform: Arc<dyn Platform>) -> Ui {
    #[cfg(feature = "ui")]
    {
        let mut fonts = ihn_ui::Fonts::bundled();
        fonts.set_fallback(Box::new(device::Fonts::new(platform)));
        Ui::new(html, css, fonts, vp, media)
    }
    #[cfg(not(feature = "ui"))]
    {
        let _ = platform;
        Ui::new(html, css, vp, media)
    }
}

/// The fonts of the device (`sans-serif`, `monospace`, and what the bundled faces lack), measured by the platform with
/// the paint that draws them.
#[cfg(feature = "ui")]
mod device {
    use super::*;
    use crate::platform::intl;
    use ihn_ui::text::{Fallback, FontKey, Raw};
    use std::collections::HashMap;

    type Face = (u8, u16, bool);
    pub struct Fonts {
        platform: Arc<dyn Platform>,
        /// Widths in ems, one per char.
        widths: HashMap<(Face, Box<str>), Box<[f32]>>,
        raw: HashMap<Face, Raw>,
    }

    impl Fonts {
        pub fn new(platform: Arc<dyn Platform>) -> Fonts { Fonts { platform, widths: HashMap::new(), raw: HashMap::new() } }
        fn ask(&self, op: u32, (family, weight, italic): Face, text: Option<&str>) -> Vec<f32> {
            let input = format!("{family}\0{weight}\0{}{}{}", italic as u8, if text.is_some() { "\0" } else { "" }, text.unwrap_or(""));
            self.platform.intl(op, &input).split_ascii_whitespace().map(|v| v.parse().unwrap_or(f32::NAN)).collect()
        }
    }

    fn face(k: &FontKey) -> Face { (k.family as u8, k.weight, k.italic) }

    impl Fallback for Fonts {
        fn advance(&mut self, k: &FontKey, text: &str, out: &mut Vec<f32>) {
            let key = (face(k), text.into());
            if let Some(w) = self.widths.get(&key) {
                return out.extend(w.iter().map(|w| w * k.size));
            }
            let units = self.ask(intl::ADVANCES, key.0, Some(text));
            // One number per UTF-16 unit, or the platform has no fonts (tests).
            let ok = units.len() == text.encode_utf16().count() && units.iter().all(|w| w.is_finite());
            let mut at = 0;
            let per_char = |c: char| {
                let from = at;
                at += c.len_utf16();
                if ok { units[from..at].iter().sum() } else { 0.5 }
            };
            let widths: Box<[f32]> = text.chars().map(per_char).collect();
            out.extend(widths.iter().map(|w| w * k.size));
            if self.widths.len() >= 4096 {
                self.widths.clear();
            }
            self.widths.insert(key, widths);
        }

        fn raw(&mut self, k: &FontKey) -> Raw {
            let f = face(k);
            if let Some(r) = self.raw.get(&f) {
                return *r;
            }
            // Roboto's, unless the platform knows better.
            let mut r = Raw { ascent: 0.927_734_4, descent: 0.244_140_62, gap: 0.0, x_height: 0.528, underline: 0.1, thickness: 0.05 };
            if let [ascent, descent, gap, x] = self.ask(intl::METRICS, f, None)[..] {
                if ascent > 0.0 && descent >= 0.0 && gap >= 0.0 && x > 0.0 {
                    r = Raw { ascent, descent, gap, x_height: x, ..r };
                }
            }
            self.raw.insert(f, r);
            r
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        struct Phone(std::sync::atomic::AtomicU32);
        impl Platform for Phone {
            fn wake(&self) {}
            fn request(&self, _: u32, _: u8, _: &[u8]) {}
            fn log(&self, _: u32, _: &str) {}
            fn intl(&self, op: u32, input: &str) -> String {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                match op {
                    64 => input.splitn(4, '\0').nth(3).unwrap().encode_utf16().map(|u| if u == 'i' as u16 { "0.25 " } else if u >> 10 == 0x37 { "0 " } else { "0.6 " }).collect(),
                    _ => "0.9 0.25 0 0.53".into(),
                }
            }
        }

        #[test]
        fn widths_come_from_the_device() {
            let phone = Arc::new(Phone(Default::default()));
            let mut f = Fonts::new(phone.clone());
            let key = FontKey { family: ihn_ui::computed::Family::System, weight: 500, italic: false, size: 10.0 };
            for size in [10.0, 20.0] {
                let mut out = vec![];
                f.advance(&FontKey { size, ..key }, "ai😀", &mut out);
                assert_eq!(out, [0.6 * size, 0.25 * size, 0.6 * size]);
            }
            assert_eq!(phone.0.load(std::sync::atomic::Ordering::Relaxed), 1, "asked once per text");
            assert_eq!((f.raw(&key).ascent, f.raw(&key).descent), (0.9, 0.25));
        }
    }
}

/// One batch of docs/native/CONTRACTS.md §3.1; `origin` = the engine's time 0. Returns whether the event was consumed.
pub fn pointer(ui: &mut Ui, sink: &mut dyn Sink, batch: &[u8], origin: f64) -> Option<bool> {
    #[cfg(feature = "ui")]
    {
        use ihn_ui::{Action, PointerInput, Sample};
        let mut r = Reader::new(batch);
        let f = |r: &mut Reader| r.u32().map(f32::from_bits);
        let action = match r.u8()? {
            1 => Action::Down,
            2 => Action::Move,
            3 => Action::Up,
            4 => Action::Cancel,
            _ => Action::Hover,
        };
        let (ptype, id, button, mods) = (r.u8()?, r.i32()?, r.i32()?, r.u32()?);
        let samples = (0..r.u32()?)
            .map(|_| Some(Sample { x: f(&mut r)?, y: f(&mut r)?, t: r.f64()? - origin, pressure: f(&mut r)?, tilt_x: f(&mut r)?, tilt_y: f(&mut r)?, buttons: r.u32()? }))
            .collect::<Option<Vec<_>>>()?;
        if samples.is_empty() {
            return None;
        }
        Some(ui.pointer(sink, PointerInput { action, ptype, id, button, mods, samples }))
    }
    #[cfg(not(feature = "ui"))]
    {
        let _ = (ui, sink, origin, Reader::new(batch).u8()?);
        Some(false)
    }
}

#[cfg(not(feature = "ui"))]
mod stub {
    use ihn_app::abi::Node;
    use ihn_app::{Ask, Metric, Rect};

    /// Events of the UI for the app, encoded as `App::event` payloads; returns the `abi::ret` bits.
    pub trait Sink {
        fn event(&mut self, ui: &mut Ui, kind: u32, payload: &[u8]) -> u32;
    }
    #[derive(Clone, Copy, Debug, Default)]
    pub struct Viewport {
        pub w: f32,
        pub h: f32,
        pub dpr: f32,
        /// top, right, bottom, left.
        pub safe: [f32; 4],
    }
    #[derive(Clone, Copy, Debug, Default)]
    pub struct Media {
        pub dark: bool,
        pub reduced_motion: bool,
        pub hover: bool,
        pub fine_pointer: bool,
    }
    pub enum Request {
        PickFiles { key: u32, accept: String, multiple: bool },
        Select { key: u32, rect: [f64; 4], options: Vec<(String, bool)>, selected: i32 },
        OpenLink { href: String, target: String, download: Option<String> },
        Haptic(u8),
    }
    pub struct Ui;
    #[allow(unused_variables)]
    impl Ui {
        pub fn new(html: &str, css: &[&str], vp: Viewport, media: Media) -> Ui { Ui }
        pub fn apply(&mut self, op: u8, payload: &[u8]) {}
        pub fn rect(&mut self, n: Node) -> Rect { Rect::default() }
        pub fn metric(&mut self, n: Node, m: Metric) -> f64 { 0.0 }
        pub fn ask(&mut self, q: Ask, input: &str) -> String { String::new() }
        pub fn set_viewport(&mut self, vp: Viewport) {}
        pub fn set_media(&mut self, m: Media) {}
        pub fn key(&mut self, sink: &mut dyn Sink, down: bool, key: &str, code: &str, mods: u32, repeat: bool, t: f64) -> bool { false }
        pub fn text_edit(&mut self, sink: &mut dyn Sink, key: u32, value: &str, sel: (usize, usize), action: u8) {}
        pub fn wheel(&mut self, sink: &mut dyn Sink, x: f64, y: f64, dx: f64, dy: f64, mods: u32, t: f64) -> bool { false }
        pub fn transfer(&mut self, sink: &mut dyn Sink, ty: u8, x: f64, y: f64, obj: u32, files: bool) -> u32 { 0 }
        pub fn files_chosen(&mut self, sink: &mut dyn Sink, key: u32, obj: u32) {}
        pub fn select_option(&mut self, sink: &mut dyn Sink, key: u32, index: i32) {}
        pub fn focus_change(&mut self, sink: &mut dyn Sink, on: bool) {}
        pub fn cancel_dialog(&mut self, sink: &mut dyn Sink) -> bool { false }
        pub fn image_loaded(&mut self, id: u32, size: Option<(u32, u32)>) {}
        pub fn take_requests(&mut self) -> Vec<Request> { Vec::new() }
        pub fn pump(&mut self, sink: &mut dyn Sink) {}
        pub fn settle(&mut self, sink: &mut dyn Sink) {}
        pub fn frame(&mut self, sink: &mut dyn Sink, now: f64) -> bool { false }
        pub fn wants_frame(&self) -> bool { false }
        pub fn paint(&mut self, out: &mut Vec<u8>) {}
        pub fn next_deadline(&self) -> Option<f64> { None }
    }
}
