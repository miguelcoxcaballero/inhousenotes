//! The seam to `ihn-ui` (docs/native/CONTRACTS.md §1).
//!
//! TODO: `ihn_ui::Ui` has not landed. This stand-in has the same API, keeps nothing and draws nothing.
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

pub struct Ui;
#[allow(unused_variables)]
impl Ui {
    pub fn new(html: &str, css: &[&str], vp: Viewport, media: Media) -> Ui { Ui }
    pub fn apply(&mut self, op: u8, payload: &[u8]) {}
    pub fn canvas_key(&mut self, n: Node) -> u32 { n.0 }
    pub fn rect(&mut self, n: Node) -> Rect { Rect::default() }
    pub fn metric(&mut self, n: Node, m: Metric) -> f64 { 0.0 }
    pub fn ask(&mut self, q: Ask, input: &str) -> String { String::new() }
    pub fn set_viewport(&mut self, vp: Viewport) {}
    pub fn set_media(&mut self, m: Media) {}
    pub fn pointer(&mut self, sink: &mut dyn Sink, batch: &[u8]) -> u32 { 0 }
    pub fn key(&mut self, sink: &mut dyn Sink, down: bool, key: &str, code: &str, meta: u32) -> u32 { 0 }
    pub fn text_edit(&mut self, sink: &mut dyn Sink, key: u32, value: &str, start: u32, end: u32, action: u32) -> u32 { 0 }
    pub fn wheel(&mut self, sink: &mut dyn Sink, x: f32, y: f32, dx: f32, dy: f32, meta: u32) -> u32 { 0 }
    pub fn image_loaded(&mut self, id: u32, size: Option<(u32, u32)>) {}
    /// Delivers the events that records caused (`focus()`, `click()`, observers).
    pub fn settle(&mut self, sink: &mut dyn Sink) {}
    pub fn frame(&mut self, sink: &mut dyn Sink, now: f64) -> bool { false }
    pub fn paint(&mut self, out: &mut Vec<u8>) {}
    pub fn next_deadline(&self) -> Option<f64> { None }
}
