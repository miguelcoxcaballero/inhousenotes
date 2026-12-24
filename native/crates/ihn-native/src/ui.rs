//! The seam to `ihn-ui` (docs/native/CONTRACTS.md §1): what the engine uses of it, and the encodings of the platform.
//! Without the feature `ui` there is a stand-in that keeps and draws nothing (engine tests, headless builds).

use ihn_app::abi::Node;
use ihn_core::codec::Reader;

#[cfg(feature = "ui")]
pub use ihn_ui::{Media, Request, Sink, Ui, Viewport};
#[cfg(not(feature = "ui"))]
pub use stub::{Media, Request, Sink, Ui, Viewport};

/// Set in the keys of canvases with `data-live-ink`: the platform keeps those on their own surface.
pub const LIVE_INK: u32 = 1 << 31;

/// The key of a canvas element for the platform, its `width` and its `height`.
pub fn canvas(ui: &mut Ui, n: Node) -> (u32, u32, u32) {
    #[cfg(feature = "ui")]
    {
        let id = ui.doc.node(n.0);
        if let Some(e) = ui.doc.tree.element(id) {
            return (id.0 | if e.attr("data-live-ink").is_some() { LIVE_INK } else { 0 }, e.canvas.0, e.canvas.1);
        }
    }
    let _ = (ui, n);
    (0, 300, 150)
}

/// `canvas.width = v` / `canvas.height = v` by a command: also the element's natural size.
pub fn canvas_size(ui: &mut Ui, key: u32, name: &str, v: u32) {
    #[cfg(feature = "ui")]
    {
        let id = ihn_ui::tree::Id(key & !LIVE_INK);
        let old = ui.doc.tree.element(id).filter(|e| e.tag == "canvas").map(|e| if name == "width" { e.canvas.0 } else { e.canvas.1 });
        if old.is_some_and(|o| o != v) {
            ui.doc.attr(id, name, Some(&v.to_string()));
        }
    }
    let _ = (ui, key, name, v);
}

pub fn new(html: &str, css: &[&str], vp: Viewport, media: Media) -> Ui {
    #[cfg(feature = "ui")]
    return Ui::new(html, css, ihn_ui::Fonts::bundled(), vp, media);
    #[cfg(not(feature = "ui"))]
    Ui::new(html, css, vp, media)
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
