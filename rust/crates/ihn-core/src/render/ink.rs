//! Pen ink as a filled outline whose width follows the pen pressure (W7).
//!
//! The centreline is the same centripetal Catmull–Rom spline as before (`pen::segment`). Each spline segment is
//! sampled, every sample gets a radius from the smoothed pressure, and the samples become one closed "ribbon"
//! (left edge forward, round end cap, right edge back, round start cap) filled with the nonzero rule. Every part
//! of a ribbon winds the same way, so where a stroke crosses itself the overlap adds up and never leaves a hole.
//! At very sharp turns the ribbon is split into two that share the turning sample, so the outer side gets a round
//! join instead of a spike or a notch.
//!
//! Strokes whose pressure does not vary (mouse, touch, old data with a constant value) keep exactly the chosen
//! width, so they look like the round-capped strokes drawn before.

use super::cmd::Cmds;
use crate::jsmath;
use std::f64::consts::PI;

type P = (f64, f64);

/// Width multiplier at pressure 0 (lightest touch).
/// 6.2.1: a very slight variation, as the owner asked: ×0.85 at the lightest touch, about ×1 at normal writing
/// pressure (p ≈ 0.35), ×1.15 at full pressure.
pub const MIN_FACTOR: f64 = 0.85;
/// Added to `MIN_FACTOR` at full pressure: the multiplier is `MIN_FACTOR + SPAN · p^GAMMA`.
pub const SPAN: f64 = 0.3;
/// < 1 lifts the light end of the range a little.
pub const GAMMA: f64 = 0.6;
/// Weight of each new pressure sample in the running average (lower = smoother width changes; 6.2.1: 0.12, so the
/// width changes gradually instead of in steps).
pub const PRESSURE_SMOOTHING: f64 = 0.12;
/// A stroke counts as pressure-sensitive when its pressure varies by more than this.
pub const PRESSURE_RANGE: f32 = 0.04;
/// Centreline sample spacing in page px (smaller = smoother outline, more path points).
pub const STEP: f64 = 1.5;
/// Outline samples closer than this (page px) to the line between their kept neighbours, in position and in
/// radius, are dropped (fewer vertices to fill, no visible change).
pub const SIMPLIFY: f64 = 0.05;
/// Turns sharper than about 100° split the ribbon: the cosine of the angle between the incoming and outgoing
/// direction below this value (cos 100° ≈ −0.17).
pub const SPLIT_COS: f64 = -0.17;

#[cfg(test)]
thread_local! {
    /// Tests that compare with call traces recorded from 5.18.0 draw pens the 5.18.0 way, so those traces still
    /// check everything else bit for bit; the outline has its own tests.
    pub static LEGACY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether pens are drawn as pressure outlines (always, outside the 5.18.0 trace tests).
pub fn enabled() -> bool {
    #[cfg(test)]
    if LEGACY.with(|l| l.get()) {
        return false;
    }
    true
}

/// The first samples of a stroke say whether it carries real pressure, so ink that is already on the page never
/// changes its shape because of a later sample. No window ends before that is known ([`window_end`]).
pub const DECIDE: usize = 8;
/// A stroke is drawn in windows, each with its own fill: a window ends at the first point that is this many points
/// or this long a way (page px) after its start. The ends depend only on the points before them, so the windows of a
/// stroke being written and of the same stroke repainted later are the same ones and give the same pixels.
pub const WINDOW_POINTS: usize = 16;
pub const WINDOW_LENGTH: f64 = 24.0;

/// The end of the window that starts at point `from`; `None` while the points do not reach it.
pub fn window_end(xy: &[f64], p: Option<&[f32]>, from: usize) -> Option<usize> {
    if !enabled() {
        return None;
    }
    let mut way = 0.0;
    for i in from + 1..xy.len() / 2 {
        let (a, b) = (pt(xy, i - 1), pt(xy, i));
        way += ((b.0 - a.0) * (b.0 - a.0) + (b.1 - a.1) * (b.1 - a.1)).sqrt();
        let known = || i >= DECIDE || p.is_some_and(|p| has_pressure(Some(&p[..p.len().min(i + 1)])));
        if (i - from >= WINDOW_POINTS || way >= WINDOW_LENGTH) && known() {
            return Some(i);
        }
    }
    None
}

/// Whether `p` carries real pen pressure (it changes at the start of the stroke).
pub fn has_pressure(p: Option<&[f32]>) -> bool {
    let Some(p) = p.map(|p| &p[..p.len().min(DECIDE)]) else { return false };
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for &v in p.iter().filter(|v| v.is_finite()) {
        lo = lo.min(v);
        hi = hi.max(v);
        if hi - lo > PRESSURE_RANGE { return true; }
    }
    false
}

/// The largest width multiplier (full pressure).
pub fn max_factor() -> f64 { MIN_FACTOR + SPAN }

/// Width multiplier for a (smoothed) pressure in 0..1.
pub fn factor(p: f64) -> f64 { MIN_FACTOR + SPAN * jsmath::pow(p.clamp(0.0, 1.0), GAMMA) }

/// Radius of every point: `width / 2`, scaled by the smoothed pressure when the stroke has real pressure.
/// The smoothing is causal (each value depends only on earlier samples), so a live stroke and the same stroke
/// once committed get the same radii.
pub fn radii(width: f64, n: usize, p: Option<&[f32]>) -> Vec<f64> {
    let half = width.max(0.0) * 0.5;
    if !has_pressure(p) {
        return vec![half; n];
    }
    let mut avg = f64::NAN;
    let p = p.unwrap_or(&[]);
    (0..n).map(|i| {
        avg = smooth(avg, p.get(i).copied().filter(|v| v.is_finite()));
        half * factor(avg)
    }).collect()
}

fn smooth(avg: f64, sample: Option<f32>) -> f64 {
    let v = sample.map(f64::from).unwrap_or(if avg.is_nan() { 0.5 } else { avg });
    if avg.is_nan() { v } else { avg + PRESSURE_SMOOTHING * (v - avg) }
}

/// The width and earlier samples are fixed for the duration of a pen
/// contact. Keep the causal filter state so a new frame costs only the new
/// samples, including the first frame that crosses the pressure threshold.
#[derive(Debug)]
pub(super) struct Pressure {
    lo: f32,
    hi: f32,
    avg: f64,
    radii: Vec<f64>,
}

impl Default for Pressure {
    fn default() -> Self {
        Self { lo: f32::INFINITY, hi: f32::NEG_INFINITY, avg: f64::NAN, radii: Vec::new() }
    }
}

impl Pressure {
    pub fn reset(&mut self) {
        self.radii.clear();
        *self = Self { radii: std::mem::take(&mut self.radii), ..Self::default() };
    }

    pub fn live(&mut self, s: &super::StrokeRef) -> Option<&[f64]> {
        if !enabled() || s.tool != crate::op::Tool::Pen { return None; }
        let p = s.p?;
        let half = s.width.max(0.0) * 0.5;
        for i in self.radii.len()..s.len() {
            let sample = p.get(i).copied().filter(|v| v.is_finite());
            if let (Some(raw), true) = (sample, i < DECIDE) {
                self.lo = self.lo.min(raw);
                self.hi = self.hi.max(raw);
            }
            self.avg = smooth(self.avg, sample);
            self.radii.push(half * factor(self.avg));
        }
        (self.hi - self.lo > PRESSURE_RANGE).then_some(&self.radii)
    }
}

fn pt(xy: &[f64], i: usize) -> P { (xy[2 * i], xy[2 * i + 1]) }

/// Control points of the spline segment p1→p2 (the same maths as `pen::segment`); `None` for a straight line.
fn controls(p0: P, p1: P, p2: P, p3: P) -> Option<(P, P)> {
    let (ax, ay) = (p2.0 - p1.0, p2.1 - p1.1);
    let length2 = ax * ax + ay * ay;
    if length2 < 4.0 {
        return None;
    }
    let (bx, by, cx, cy) = (p1.0 - p0.0, p1.1 - p0.1, p3.0 - p2.0, p3.1 - p2.1);
    let d1 = (bx * bx + by * by).sqrt().sqrt();
    let d2 = length2.sqrt().sqrt();
    let d3 = (cx * cx + cy * cy).sqrt().sqrt();
    let (mut c1, mut c2) = (p1, p2);
    if d1 >= 1e-3 {
        let (a, b) = (d1 * d1, d2 * d2);
        let (k, n) = (2.0 * a + 3.0 * d1 * d2 + b, 3.0 * d1 * (d1 + d2));
        c1 = ((a * p2.0 - b * p0.0 + k * p1.0) / n, (a * p2.1 - b * p0.1 + k * p1.1) / n);
    }
    if d3 >= 1e-3 {
        let (a, b) = (d3 * d3, d2 * d2);
        let (k, n) = (2.0 * a + 3.0 * d3 * d2 + b, 3.0 * d3 * (d3 + d2));
        c2 = ((a * p1.0 - b * p3.0 + k * p2.0) / n, (a * p1.1 - b * p3.1 + k * p2.1) / n);
    }
    Some((c1, c2))
}

/// A point of the sampled centreline with its radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub x: f64,
    pub y: f64,
    pub r: f64,
}

/// Drawing a single pressure stroke can visit this code many times
/// per second. Reuse geometry buffers across paints on the same encoder.
/// Never keep an unusually large paste or import alive for the next dot.
#[derive(Default)]
pub(super) struct Scratch {
    samples: Vec<Sample>,
    keep: Vec<bool>,
    stack: Vec<(usize, usize)>,
    left: Vec<P>,
    right: Vec<P>,
}

const MAX_RETAINED: usize = 512;

/// Samples of the spline segments `from..to` (segment i joins points i and i + 1), including both ends.
pub fn samples(xy: &[f64], radii: &[f64], from: usize, to: usize) -> Vec<Sample> {
    let mut out = Vec::new();
    sample_into(&mut out, xy, radii, from, to);
    out
}

fn sample_into(out: &mut Vec<Sample>, xy: &[f64], radii: &[f64], from: usize, to: usize) {
    out.clear();
    let n = xy.len() / 2;
    if n == 0 || from >= to || to >= n {
        return;
    }
    let end = n - 1;
    let first = pt(xy, from);
    out.push(Sample { x: first.0, y: first.1, r: radii[from] });
    for i in from..to {
        let (p0, p1, p2, p3) = (pt(xy, i.saturating_sub(1)), pt(xy, i), pt(xy, i + 1), pt(xy, (i + 2).min(end)));
        let (r1, r2) = (radii[i], radii[i + 1]);
        let chord = ((p2.0 - p1.0) * (p2.0 - p1.0) + (p2.1 - p1.1) * (p2.1 - p1.1)).sqrt();
        let steps = ((chord / STEP).ceil() as usize).clamp(1, 32);
        let curve = controls(p0, p1, p2, p3);
        for k in 1..=steps {
            let t = k as f64 / steps as f64;
            let (x, y) = match curve {
                None => (p1.0 + (p2.0 - p1.0) * t, p1.1 + (p2.1 - p1.1) * t),
                Some((c1, c2)) => {
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    (a * p1.0 + b * c1.0 + c * c2.0 + d * p2.0, a * p1.1 + b * c1.1 + c * c2.1 + d * p2.1)
                }
            };
            out.push(Sample { x, y, r: r1 + (r2 - r1) * t });
        }
    }
}

/// Ramer–Douglas–Peucker over (x, y, r): keeps the samples that move the outline by more than `SIMPLIFY`.
fn simplify(s: &mut Vec<Sample>, keep: &mut Vec<bool>, stack: &mut Vec<(usize, usize)>) {
    if s.len() < 3 {
        return;
    }
    keep.clear();
    keep.resize(s.len(), false);
    keep[0] = true;
    keep[s.len() - 1] = true;
    stack.clear();
    stack.push((0, s.len() - 1));
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (p, q) = (s[a], s[b]);
        let (dx, dy, dr) = (q.x - p.x, q.y - p.y, q.r - p.r);
        let len2 = dx * dx + dy * dy;
        let (mut worst, mut at) = (0.0, a);
        for (i, m) in s.iter().enumerate().take(b).skip(a + 1) {
            // Parameter of the projection on the chord; distance in position plus the radius error there.
            let t = if len2 > 1e-12 { (((m.x - p.x) * dx + (m.y - p.y) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let (ex, ey) = (p.x + dx * t - m.x, p.y + dy * t - m.y);
            let e = (ex * ex + ey * ey).sqrt() + (p.r + dr * t - m.r).abs();
            if e > worst {
                (worst, at) = (e, i);
            }
        }
        if worst > SIMPLIFY {
            keep[at] = true;
            stack.push((a, at));
            stack.push((at, b));
        }
    }
    let mut flags = keep.iter().copied();
    s.retain(|_| flags.next().unwrap());
}

/// Compact in the sampler's own buffer. The earlier point keeps its
/// coordinates and the widest pressure when consecutive samples coincide.
fn distinct(samples: &mut Vec<Sample>) {
    samples.retain(|s| s.x.is_finite() && s.y.is_finite() && s.r.is_finite());
    samples.dedup_by(|next, prev| {
        let same = (next.x - prev.x).abs() < 1e-6 && (next.y - prev.y).abs() < 1e-6;
        if same { prev.r = prev.r.max(next.r); }
        same
    });
}

fn unit(dx: f64, dy: f64) -> P {
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-12 { (1.0, 0.0) } else { (dx / len, dy / len) }
}

/// One closed ribbon through `s` (≥ 2 distinct samples). With y pointing down, `arc` runs clockwise on screen.
fn ribbon(c: &mut Cmds, s: &[Sample], left: &mut Vec<P>, right: &mut Vec<P>) {
    let n = s.len();
    // Unit tangent at each sample: the chord through its neighbours.
    let tangent = |i: usize| {
        let (a, b) = (s[i.saturating_sub(1)], s[(i + 1).min(n - 1)]);
        unit(b.x - a.x, b.y - a.y)
    };
    // Normal on the "left" side: the tangent turned a quarter anticlockwise on screen.
    let normal = |t: P| (t.1, -t.0);
    left.clear();
    right.clear();
    left.reserve(n);
    right.reserve(n);
    for (i, p) in s.iter().enumerate() {
        let m = normal(tangent(i));
        left.push((p.x + m.0 * p.r, p.y + m.1 * p.r));
        right.push((p.x - m.0 * p.r, p.y - m.1 * p.r));
    }
    // 6.2.3: each edge is a smooth curve (quadratics through the midpoints between its points, the points as
    // control points), not a polyline, so no straight facets show however far the page is zoomed.
    let edge = |c: &mut Cmds, pts: &[P]| {
        for i in 1..pts.len() - 1 {
            c.quad_to(pts[i].0, pts[i].1, (pts[i].0 + pts[i + 1].0) / 2.0, (pts[i].1 + pts[i + 1].1) / 2.0);
        }
        let end = pts[pts.len() - 1];
        c.line_to(end.0, end.1);
    };
    c.move_to(left[0].0, left[0].1);
    edge(c, left);
    // End cap: from the left edge round the front to the right edge.
    let (last, m) = (s[n - 1], normal(tangent(n - 1)));
    let a = jsmath::atan2(m.1, m.0);
    c.arc(last.x, last.y, last.r, a, a + PI);
    right.reverse();
    edge(c, right);
    // Start cap: from the right edge round the back to the left edge.
    let (first, m) = (s[0], normal(tangent(0)));
    let a = jsmath::atan2(m.1, m.0);
    c.arc(first.x, first.y, first.r, a + PI, a + 2.0 * PI);
    c.close_path();
}

/// A filled circle (a stroke reduced to one place).
fn disc(c: &mut Cmds, s: Sample) {
    c.move_to(s.x + s.r, s.y);
    c.arc(s.x, s.y, s.r, 0.0, 2.0 * PI);
    c.close_path();
}

/// Appends the outline of `samples` to the current path: one ribbon per run between sharp turns.
pub fn outline(c: &mut Cmds, mut s: Vec<Sample>) {
    let mut scratch = std::mem::take(&mut c.ink);
    distinct(&mut s);
    simplify(&mut s, &mut scratch.keep, &mut scratch.stack);
    draw_outline(c, &s, &mut scratch);
    if s.capacity() <= MAX_RETAINED {
        scratch.samples = s;
        c.ink = scratch;
    }
}

fn draw_outline(c: &mut Cmds, s: &[Sample], scratch: &mut Scratch) {
    match s.len() {
        0 => return,
        1 => return disc(c, s[0]),
        _ => {}
    }
    let mut start = 0;
    for i in 1..s.len() - 1 {
        let (a, b) = (unit(s[i].x - s[i - 1].x, s[i].y - s[i - 1].y), unit(s[i + 1].x - s[i].x, s[i + 1].y - s[i].y));
        if a.0 * b.0 + a.1 * b.1 < SPLIT_COS {
            ribbon(c, &s[start..=i], &mut scratch.left, &mut scratch.right);
            start = i;
        }
    }
    ribbon(c, &s[start..], &mut scratch.left, &mut scratch.right);
}

pub(super) fn segment_outline(c: &mut Cmds, xy: &[f64], radii: &[f64], from: usize, to: usize) {
    let mut points = std::mem::take(&mut c.ink.samples);
    sample_into(&mut points, xy, radii, from, to);
    outline(c, points);
}

/// The whole stroke's outline (≥ 2 points).
pub fn stroke(c: &mut Cmds, xy: &[f64], width: f64, p: Option<&[f32]>) {
    let n = xy.len() / 2;
    if n < 2 {
        return;
    }
    let r = radii(width, n, p);
    segment_outline(c, xy, &r, 0, n - 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_reuse_preserves_commands_and_releases_large_batches() {
        let mut cmds = Cmds::new();
        let mut out = crate::codec::Writer::default();
        for n in [40, 4, 33, 2, 0, 900, 1, 21, 21] {
            let xy: Vec<f64> = (0..n).flat_map(|i| [i as f64, (i % 3) as f64 * 4.0]).collect();
            let radii = vec![1.5; n];
            let end = n.saturating_sub(1);
            let mut fresh = Cmds::new();
            outline(&mut fresh, samples(&xy, &radii, 0, end));
            segment_outline(&mut cmds, &xy, &radii, 0, end);
            let first = out.buf.len();
            cmds.flush_into(&mut out);
            assert!(cmds.is_empty());
            assert_eq!(out.buf[first..], fresh.take(), "at {n} points");
            if n == 900 {
                assert_eq!(cmds.ink.samples.capacity(), 0);
                assert_eq!(cmds.ink.left.capacity(), 0);
            } else if n >= 2 {
                assert!(cmds.ink.samples.capacity() >= n);
                assert!(cmds.w.buf.capacity() > 0);
            }
        }
        cmds.w.buf.resize(65_537, 7);
        cmds.flush_into(&mut out);
        assert_eq!(cmds.w.buf.capacity(), 0);
        assert!(out.buf.ends_with(&vec![7; 65_537]));
    }

    #[test]
    fn pressure_is_append_only_and_matches_a_full_repaint_after_reset() {
        use crate::op::{Color, Tool};
        use crate::render::StrokeRef;
        let mut profile = Pressure::default();
        for width in [2.4, 6.0] {
            profile.reset();
            let samples = [f32::NAN, 0.5, 0.5, 0.51, 0.4, 0.9, f32::NAN, 0.1];
            let xy = [0.0; 16];
            for n in [1, 2, 4, 5, 5, 7, 8] {
                let mut s = StrokeRef::new(Tool::Pen, &Color::Hex(0), width, &xy[..2 * n]);
                s.p = Some(&samples[..n]);
                let expected = has_pressure(s.p).then(|| radii(width, n, s.p));
                assert_eq!(profile.live(&s), expected.as_deref());
                assert_eq!(profile.radii.len(), n);
            }
        }
    }

    #[test]
    fn constant_pressure_keeps_the_chosen_width() {
        assert!(!has_pressure(None));
        assert!(!has_pressure(Some(&[0.5, 0.5, 0.5])));
        assert!(!has_pressure(Some(&[1.0, 1.0])));
        assert_eq!(radii(3.0, 3, Some(&[1.0, 1.0, 1.0])), vec![1.5; 3]);
        assert_eq!(radii(3.0, 2, None), vec![1.5; 2]);
    }

    #[test]
    fn pressure_scales_and_smooths_the_width() {
        let p = [0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        let r = radii(2.0, p.len(), Some(&p));
        assert!((r[0] - MIN_FACTOR).abs() < 1e-9, "lightest touch");
        // The running average climbs towards full pressure without jumping there at once.
        assert!(r.windows(2).all(|w| w[1] > w[0]));
        // Running average after k samples of full pressure: 1 − (1 − PRESSURE_SMOOTHING)^k.
        for k in [1usize, 7] {
            let avg = 1.0 - (0..k).fold(1.0, |acc, _| acc * (1.0 - PRESSURE_SMOOTHING));
            assert!((r[k] - factor(avg)).abs() < 1e-9, "{k}: {} vs {}", r[k], factor(avg));
        }
        assert!(r[7] < factor(1.0));
        // A live prefix gets the same radii as the whole stroke.
        assert_eq!(radii(2.0, 4, Some(&p[..4])), r[..4]);
        assert!((factor(0.0) - MIN_FACTOR).abs() < 1e-12 && (factor(1.0) - (MIN_FACTOR + SPAN)).abs() < 1e-12);
    }

    #[test]
    fn samples_follow_the_spline_and_interpolate_radii() {
        let xy = [0.0, 0.0, 10.0, 0.0, 20.0, 0.0];
        let s = samples(&xy, &[1.0, 2.0, 3.0], 0, 2);
        assert_eq!(s.first(), Some(&Sample { x: 0.0, y: 0.0, r: 1.0 }));
        assert_eq!(s.last(), Some(&Sample { x: 20.0, y: 0.0, r: 3.0 }));
        assert!(s.iter().all(|p| p.y.abs() < 1e-9));
        assert!(s.windows(2).all(|w| w[1].x > w[0].x && (w[1].x - w[0].x) <= 2.0 * STEP));
        // A live part (segment 1 only) starts where the previous part ended.
        let tail = samples(&xy, &[1.0, 2.0, 3.0], 1, 2);
        assert_eq!(tail[0], Sample { x: 10.0, y: 0.0, r: 2.0 });
        assert_eq!(tail.last(), s.last());
    }

    use super::super::cmd::op;

    /// Op codes of path-building commands (`move`, `line`, `arc`, `close`), decoded with their argument counts.
    fn codes(bytes: &[u8]) -> Vec<u8> {
        let (mut i, mut out) = (0, Vec::new());
        while i < bytes.len() {
            let code = bytes[i];
            i += 1 + 8 * match code {
                op::MOVE_TO | op::LINE_TO => 2,
                op::QUAD_TO => 4,
                op::ARC => 5,
                op::CLOSE_PATH => 0,
                _ => panic!("unexpected op {code}"),
            };
            out.push(code);
        }
        out
    }
    fn count(bytes: &[u8], code: u8) -> usize { codes(bytes).iter().filter(|&&c| c == code).count() }

    #[test]
    fn a_straight_stroke_is_one_closed_ribbon() {
        let mut c = Cmds::new();
        stroke(&mut c, &[0.0, 0.0, 10.0, 0.0], 2.0, None);
        let b = c.take();
        assert_eq!((count(&b, op::MOVE_TO), count(&b, op::ARC), count(&b, op::CLOSE_PATH)), (1, 2, 1));
    }

    #[test]
    fn a_hairpin_splits_into_two_ribbons() {
        let r = [1.0; 3];
        let mut c = Cmds::new();
        outline(&mut c, samples(&[0.0, 0.0, 10.0, 0.0, 0.0, 0.5], &r, 0, 2));
        let mut straight = Cmds::new();
        outline(&mut straight, samples(&[0.0, 0.0, 10.0, 0.0, 20.0, 0.0], &r, 0, 2));
        // Each ribbon has two caps.
        assert_eq!(count(&c.take(), op::ARC), 4);
        assert_eq!(count(&straight.take(), op::ARC), 2);
    }

    #[test]
    fn coincident_samples_keep_the_first_position_and_widest_pressure() {
        let start = Sample { x: 10.0, y: 1.0, r: 0.3 };
        let end = Sample { x: 20.0, ..start };
        let mut points = vec![
            start,
            Sample { y: f64::NAN, ..start },
            Sample { x: 10.0000005, r: 2.0, ..start },
            start,
            Sample { r: f64::INFINITY, ..end },
            end,
        ];
        distinct(&mut points);
        assert_eq!(points, [Sample { r: 2.0, ..start }, end]);
    }

    #[test]
    fn simplify_drops_samples_that_do_not_move_the_outline() {
        // A straight line of constant width keeps its two ends; a bend and a width change are kept.
        let line: Vec<Sample> = (0..50).map(|i| Sample { x: i as f64, y: 0.0, r: 1.0 }).collect();
        let mut straight = line.clone();
        simplify(&mut straight, &mut Vec::new(), &mut Vec::new());
        assert_eq!(straight.len(), 2);
        let mut bent = line.clone();
        bent[25].y = 1.0;
        simplify(&mut bent, &mut Vec::new(), &mut Vec::new());
        assert!(bent.len() <= 5 && bent.iter().any(|s| s.y == 1.0), "{bent:?}");
        let mut wider = line;
        wider[10].r = 1.5;
        simplify(&mut wider, &mut Vec::new(), &mut Vec::new());
        assert!(wider.iter().any(|s| s.r == 1.5));
    }

    #[test]
    fn repeated_points_make_a_dot() {
        let mut c = Cmds::new();
        stroke(&mut c, &[5.0, 5.0, 5.0, 5.0], 2.0, None);
        assert_eq!(count(&c.take(), op::ARC), 1);
    }
}
