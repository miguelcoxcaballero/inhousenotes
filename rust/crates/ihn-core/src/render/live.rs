//! Live pen ink stays in a page-aligned tile until its stable segments are ready to commit.
//! Large jumps use the full cursor. All paths share one pressure profile for the contact.
//!
//! Functions that draw on an overlay return `Some(has_ink)` when 5.18.0 calls `setOverlayCanvasInk(overlay,
//! has_ink)` (the caller toggles `visibility`, once per change) and `None` when it does not.

use super::cmd::{Cap, Cmds, Composite, Join, Surf};
use super::{highlighter, ink, or, pen, with_css, PathCache, StrokeRef};
use crate::geom::{js_max, js_min};
use crate::op::Tool;

/// v5 `liveCursorPreviewBounds` entry of one cursor overlay: what the next draw clears first.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// `minX, minY, maxX, maxY` kept by the live highlighter.
    extent: Option<[f64; 4]>,
}

impl Bounds {
    pub fn rect(x: f64, y: f64, w: f64, h: f64) -> Bounds { Bounds { x, y, w, h, extent: None } }
}

/// A cursor overlay canvas and its scale (`dataset.overlayScale`).
pub struct Cursor {
    pub surf: Surf,
    pub scale: f64,
    /// Backing size, for the full clear.
    pub px: (u32, u32),
    pub bounds: Option<Bounds>,
}

/// A page canvas during a contact: `canvas.width / pageWidth`, `canvas.height / pageHeight`.
#[derive(Clone, Copy)]
pub struct PageTarget {
    pub surf: Surf,
    pub sx: f64,
    pub sy: f64,
}

impl PageTarget {
    fn begin(&self, c: &mut Cmds) {
        c.ctx(self.surf, false);
        c.set_transform(self.sx, 0.0, 0.0, self.sy, 0.0, 0.0);
    }
}

/// Per-stroke progress (v5 `stroke.liveCurveIndex`, `finalizedIndex`, `livePreviewPointCount`).
#[derive(Default, Debug)]
pub struct Live {
    pub curve: Option<usize>,
    pub finalized: Option<usize>,
    pub previewed: usize,
    pressure: ink::Pressure,
}

impl Live {
    pub fn reset(&mut self) {
        self.curve = None;
        self.finalized = None;
        self.previewed = 0;
        self.pressure.reset();
    }
}

fn extent(xy: &[f64], mut e: [f64; 4]) -> [f64; 4] {
    for p in xy.chunks_exact(2) {
        e = [js_min(e[0], p[0]), js_min(e[1], p[1]), js_max(e[2], p[0]), js_max(e[3], p[1])];
    }
    e
}

const EMPTY: [f64; 4] = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];

fn padded(e: [f64; 4], padding: f64, keep: bool) -> Bounds {
    Bounds { x: e[0] - padding, y: e[1] - padding, w: js_max(1.0, e[2] - e[0] + padding * 2.0), h: js_max(1.0, e[3] - e[1] + padding * 2.0), extent: keep.then_some(e) }
}

/// v5: `updateLiveStroke(pageIndex, canvas, stroke, previewCanvas, metrics)` (app-v5.js:4660), once per frame.
/// `predicted`: where the pen will probably be next (page px, W7), drawn on the tip layer only.
pub fn update(c: &mut Cmds, live: &mut Live, page: PageTarget, cursor: &mut Cursor, s: &StrokeRef, predicted: &[f64]) -> Option<bool> {
    if s.tool == Tool::Highlighter {
        return highlighter_append(c, live, cursor, s);
    }
    match s.len() {
        0 => None,
        1 => {
            if live.finalized.is_none() {
                page.begin(c);
                pen::dot(c, s);
                live.finalized = Some(0);
            }
            None
        }
        n => {
            // v5: finalizeStrokeSegments
            page.begin(c);
            let radii = live.pressure.live(s);
            pen::tail(c, s, &mut live.curve, false, radii);
            live.finalized = Some(n - 1);
            tip(c, live.curve, cursor, s, predicted, radii)
        }
    }
}

/// v5: `drawLivePenTip(previewCanvas, pageIndex, stroke, metrics)` (app-v5.js:4507): the newest segment.
fn tip(c: &mut Cmds, curve: Option<usize>, cursor: &mut Cursor, s: &StrokeRef, predicted: &[f64], radii: Option<&[f64]>) -> Option<bool> {
    c.ctx(cursor.surf, false);
    c.set_transform(cursor.scale, 0.0, 0.0, cursor.scale, 0.0, 0.0);
    if let Some(b) = cursor.bounds {
        c.clear_rect(b.x, b.y, b.w, b.h);
    }
    cursor.bounds = draw_tip(c, curve, s, predicted, radii);
    Some(cursor.bounds.is_some())
}

fn draw_tip(c: &mut Cmds, curve: Option<usize>, s: &StrokeRef, predicted: &[f64], radii: Option<&[f64]>) -> Option<Bounds> {
    let (last, from) = (s.len() - 1, curve.unwrap_or(0));
    let ahead = if radii.is_some() { predicted } else { &[] };
    if from >= last && ahead.is_empty() {
        return None;
    }
    let chain = &s.xy[2 * from.saturating_sub(1)..];
    let offset = (from > 0) as usize;
    pen::setup(c, s);
    if let Some(r) = radii {
        c.begin_path();
        ink::outline(c, ink::samples(s.xy, r, from.min(last), last));
        if !ahead.is_empty() {
            // The prediction continues from the last real point with its width; the next frame replaces it.
            let mut xy = Vec::with_capacity(4 + ahead.len());
            xy.extend_from_slice(&s.xy[2 * last.saturating_sub(1)..2 * last + 2]);
            xy.extend_from_slice(ahead);
            let start = xy.len() / 2 - 1 - ahead.len() / 2;
            ink::outline(c, ink::samples(&xy, &vec![r[last]; xy.len() / 2], start, xy.len() / 2 - 1));
        }
        with_css(s.color, |css| c.fill_style(css));
        c.fill();
    } else {
        c.line_width(s.width);
        c.begin_path();
        c.move_to(chain[2 * offset], chain[2 * offset + 1]);
        pen::segments(c, chain, offset, chain.len() / 2 - 1);
        c.stroke();
    }
    let reach = if radii.is_some() { js_max(4.0, s.width * ink::max_factor() + 2.0) } else { js_max(4.0, s.width + 2.0) };
    Some(padded(extent(ahead, extent(chain, EMPTY)), reach, false))
}

/// A small transparent surface at the exact pixel density of the visible
/// page. Keep the actual canvas unchanged until the pen leaves this region
/// or lifts. Only real samples can advance the committed curve.
pub const TILE_PX: u32 = 384;
const TILE_POINTS: usize = 48;

/// Discard the previous frame before the compositor reuses this surface at another position.
pub fn clear_tile(c: &mut Cmds, tile: Surf) {
    c.ctx(tile, false);
    c.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    c.clear_rect(0.0, 0.0, TILE_PX as f64, TILE_PX as f64);
}

pub fn update_tile(c: &mut Cmds, live: &mut Live, page: PageTarget, tile: Surf,
                   origin: Option<(f64, f64)>, s: &StrokeRef, predicted: &[f64]) -> Option<(f64, f64)> {
    let radii = live.pressure.live(s);
    let edge = TILE_PX as f64;
    let last = s.len().checked_sub(1)?;
    let (x, y) = s.pt(last);
    let centre = || (crate::jsmath::round(page.sx * x - edge * 0.5), crate::jsmath::round(page.sy * y - edge * 0.5));
    let mut at = origin.unwrap_or_else(centre);
    let pad = (s.width * ink::max_factor() + 4.0) * page.sx.max(page.sy) + 8.0;
    let fits = |at: (f64, f64), from: usize| {
        let [l, t, r, b] = extent(&s.xy[2 * from..], EMPTY);
        l * page.sx >= at.0 + pad && r * page.sx <= at.0 + edge - pad
            && t * page.sy >= at.1 + pad && b * page.sy <= at.1 + edge - pad
    };
    let from = live.curve.unwrap_or(0);
    if last - from >= TILE_POINTS || !fits(at, from) {
        page.begin(c);
        pen::tail(c, s, &mut live.curve, false, radii);
        at = centre();
        // Large jumps and very wide brushes need the full-page tip. The
        // caller continues from the same curve without duplicating ink.
        if !fits(at, live.curve.unwrap_or(0)) { return None; }
    }
    clear_tile(c, tile);
    c.set_transform(page.sx, 0.0, 0.0, page.sy, -at.0, -at.1);
    if last == 0 {
        pen::dot(c, s);
    } else {
        let mut preview = live.curve;
        // The entire tile is replaced next frame. Draw the same continuous
        // curve as a lift here, without overlapping caps at the last sample.
        // Never advance the permanent page cursor for provisional pixels.
        pen::tail(c, s, &mut preview, predicted.is_empty(), radii);
        if !predicted.is_empty() {
            draw_tip(c, preview, s, predicted, radii);
        }
    }
    Some(at)
}

/// v5: `drawLiveHighlighterAppend(pageIndex, stroke, previewCanvas, metrics)` (app-v5.js:4576).
fn highlighter_append(c: &mut Cmds, live: &mut Live, cursor: &mut Cursor, s: &StrokeRef) -> Option<bool> {
    let n = s.len();
    let start = live.previewed.min(n);
    if start >= n {
        return None;
    }
    c.ctx(cursor.surf, false);
    c.set_transform(cursor.scale, 0.0, 0.0, cursor.scale, 0.0, 0.0);
    let from = start.saturating_sub(1);
    let e = extent(&s.xy[2 * from..], cursor.bounds.and_then(|b| b.extent).unwrap_or(EMPTY));
    if start == 0 && n == 1 {
        pen::dot(c, s);
    } else {
        let (width, inner) = highlighter::widths(s.width);
        c.save();
        c.composite(Composite::Multiply);
        with_css(s.color, |css| c.stroke_style(if css.is_empty() { "#ffde00" } else { css }));
        c.line_cap(Cap::Round);
        c.line_join(Join::Round);
        c.begin_path();
        let (x, y) = s.pt(from);
        c.move_to(x, y);
        for i in start.max(1)..n {
            let (x, y) = s.pt(i);
            c.line_to(x, y);
        }
        c.global_alpha(0.22);
        c.line_width(width);
        c.stroke();
        c.global_alpha(0.1);
        c.line_width(inner);
        c.stroke();
        c.restore();
    }
    cursor.bounds = Some(padded(e, js_max(4.0, or(s.width, 12.0)), true));
    live.previewed = n;
    Some(true)
}

/// v5: `commitLiveStrokeToCanvas(pageIndex, canvas, stroke)` (app-v5.js:4636), at lift. For a highlighter `s` is
/// the stroke as it will be stored.
pub fn commit(c: &mut Cmds, paths: &mut PathCache, live: &mut Live, page: PageTarget, s: &StrokeRef) {
    if s.is_empty() {
        return;
    }
    c.ctx(page.surf, false);
    if s.len() == 1 {
        if live.finalized.is_none() {
            // A tap shown only on the tile has never set the page transform.
            c.set_transform(page.sx, 0.0, 0.0, page.sy, 0.0, 0.0);
            pen::dot(c, s);
        }
        return;
    }
    if s.tool == Tool::Highlighter {
        pen::draw(c, paths, s);
        return;
    }
    c.set_transform(page.sx, 0.0, 0.0, page.sy, 0.0, 0.0);
    pen::tail(c, s, &mut live.curve, true, live.pressure.live(s));
}

/// v5: `clearEraserPreview(pageIndex)` (app-v5.js:4708) — also how the live tip is removed at lift. Always
/// followed by `setOverlayCanvasInk(overlay, false)`.
pub fn clear_cursor(c: &mut Cmds, cursor: &mut Cursor) {
    c.ctx(cursor.surf, false);
    match cursor.bounds.take() {
        Some(b) => {
            c.set_transform(cursor.scale, 0.0, 0.0, cursor.scale, 0.0, 0.0);
            c.clear_rect(b.x, b.y, b.w, b.h);
        }
        None => {
            c.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            c.clear_rect(0.0, 0.0, cursor.px.0 as f64, cursor.px.1 as f64);
        }
    }
}
