//! Scroll motion with the feel of Android: velocity tracking, the `OverScroller` fling, smooth scrolls and snapping.

/// `android.widget.OverScroller`'s spline at 160 dpi, which is what Chrome uses on Android (one CSS px is one dp).
const FRICTION: f64 = 0.015;
const INFLEXION: f64 = 0.35;
const P1: f64 = 0.5 * INFLEXION;
const P2: f64 = 1.0 - (1.0 - INFLEXION);
fn rate() -> f64 { 0.78f64.ln() / 0.9f64.ln() }
/// Gravity × inches per metre × px per inch × a tuning factor.
fn coefficient() -> f64 { 9.80665 * 39.37 * 160.0 * 0.84 }
fn spline_l(v: f64) -> f64 { (INFLEXION * v.abs() / (FRICTION * coefficient())).ln() }
/// Fling duration in ms for a velocity in px/s.
pub fn duration(v: f64) -> f64 { if v.abs() < 1.0 { 0.0 } else { 1000.0 * (spline_l(v) / (rate() - 1.0)).exp() } }
pub fn distance(v: f64) -> f64 { if v.abs() < 1.0 { 0.0 } else { FRICTION * coefficient() * (rate() / (rate() - 1.0) * spline_l(v)).exp() * v.signum() } }
/// The velocity whose fling covers `d`.
pub fn velocity_for(d: f64) -> f64 { let k = FRICTION * coefficient(); (((d.abs() / k).ln() * (rate() - 1.0) / rate()).exp() * k / INFLEXION).copysign(d) }
/// Fraction of the distance covered after fraction `t` of the time.
pub fn spline(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    // Solves the time curve for its parameter, as `OverScroller` does to fill its table.
    let (mut lo, mut hi) = (0.0, 1.0);
    let mut x = 0.5;
    for _ in 0..40 {
        x = lo + (hi - lo) / 2.0;
        let c = 3.0 * x * (1.0 - x);
        let tx = c * ((1.0 - x) * P1 + x * P2) + x * x * x;
        if (tx - t).abs() < 1e-7 { break }
        if tx > t { hi = x } else { lo = x }
    }
    let c = 3.0 * x * (1.0 - x);
    if t >= 1.0 { 1.0 } else { c * ((1.0 - x) * 0.5 + x) + x * x * x }
}
pub const MIN_FLING: f64 = 50.0;
pub const MAX_FLING: f64 = 8000.0;

/// `VelocityTracker`: least squares of degree 2 over the last 100 ms.
#[derive(Default, Clone)]
pub struct Tracker { list: Vec<(f64, f64, f64)> }
impl Tracker {
    pub fn add(&mut self, t: f64, x: f64, y: f64) {
        // A pointer that rested: what it did before does not count.
        if self.list.last().is_some_and(|l| t - l.0 > 40.0) { self.list.clear() }
        self.list.push((t, x, y));
        if self.list.len() > 20 { self.list.remove(0); }
    }
    /// px/s.
    pub fn velocity(&self, now: f64) -> (f64, f64) {
        let Some(last) = self.list.last() else { return (0.0, 0.0) };
        if now - last.0 > 40.0 { return (0.0, 0.0) }
        let v: Vec<_> = self.list.iter().filter(|s| last.0 - s.0 <= 100.0).collect();
        (fit(v.iter().map(|s| ((s.0 - last.0) / 1000.0, s.1 - last.1))), fit(v.iter().map(|s| ((s.0 - last.0) / 1000.0, s.2 - last.2))))
    }
}
/// The slope at t = 0 of the least-squares parabola (a line for two samples).
fn fit(p: impl Iterator<Item = (f64, f64)> + Clone) -> f64 {
    let n = p.clone().count();
    if n < 2 { return 0.0 }
    let s = |f: &dyn Fn(f64, f64) -> f64| p.clone().map(|(t, x)| f(t, x)).sum::<f64>();
    let c = n as f64;
    let (t1, t2, t3, t4) = (s(&|t, _| t), s(&|t, _| t * t), s(&|t, _| t * t * t), s(&|t, _| t * t * t * t));
    let (x0, x1, x2) = (s(&|_, x| x), s(&|t, x| t * x), s(&|t, x| t * t * x));
    let det = c * (t2 * t4 - t3 * t3) - t1 * (t1 * t4 - t3 * t2) + t2 * (t1 * t3 - t2 * t2);
    if n >= 3 && det.abs() > 1e-18 { return (c * (x1 * t4 - t3 * x2) - x0 * (t1 * t4 - t3 * t2) + t2 * (t1 * x2 - x1 * t2)) / det }
    let d = c * t2 - t1 * t1;
    if d.abs() < 1e-12 { 0.0 } else { (c * x1 - t1 * x0) / d }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve { /** The fling spline. */ Fling, /** `behavior: smooth`, wheel steps and snapping. */ Ease }
/// A running scroll of one box.
#[derive(Clone, Debug)]
pub struct Motion { pub start: Option<f64>, pub from: (f64, f64), pub to: (f64, f64), pub ms: f64, pub curve: Curve, pub velocity: (f64, f64) }
impl Motion {
    pub fn at(&self, now: f64) -> ((f64, f64), bool) {
        let t = if self.ms <= 0.0 { 1.0 } else { ((now - self.start.unwrap_or(now)) / self.ms).clamp(0.0, 1.0) };
        let k = match self.curve { Curve::Fling => spline(t), Curve::Ease => crate::css::value::Easing::Bezier(0.4, 0.0, 0.0, 1.0).at(t, false) };
        if t >= 1.0 { (self.to, true) } else { ((self.from.0 + (self.to.0 - self.from.0) * k, self.from.1 + (self.to.1 - self.from.1) * k), false) }
    }
    /// px/s at `now` (for boosting the next fling).
    pub fn speed(&self, now: f64) -> (f64, f64) { let (a, b) = (self.at(now), self.at(now + 8.0)); ((b.0 .0 - a.0 .0) * 125.0, (b.0 .1 - a.0 .1) * 125.0) }
    /// `scrollTo({behavior: "smooth"})`: `sqrt(distance) / 60` s, at most 0.7 s (curve and time measured in Chromium).
    pub fn ease(from: (f64, f64), to: (f64, f64)) -> Motion {
        let d = (to.0 - from.0).abs().max((to.1 - from.1).abs());
        Motion { start: None, from, to, ms: (d.sqrt() * 1000.0 / 60.0).min(700.0), curve: Curve::Ease, velocity: (0.0, 0.0) }
    }
}
/// The snap position for a scroll that would end at `end`: `points` are the positions where a child is aligned.
pub fn snap(end: f64, max: f64, view: f64, mandatory: bool, points: &[f64]) -> Option<f64> {
    let p = points.iter().map(|p| p.clamp(0.0, max)).min_by(|a, b| (a - end).abs().total_cmp(&(b - end).abs()))?;
    // Chrome's proximity range is a third of the scrollport.
    (mandatory || (p - end).abs() <= view / 3.0).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fling_matches_overscroller() {
        // OverScroller at 160 dpi: v = 1000 px/s → 0.68 s and about 161 px; 5000 px/s → 2.2 s and about 2.6 k px.
        let (d, s) = (duration(1000.0), distance(1000.0));
        assert!((500.0..900.0).contains(&d) && (150.0..350.0).contains(&s), "{d} {s}");
        assert!((velocity_for(s) - 1000.0).abs() < 1e-6 && (velocity_for(-s) + 1000.0).abs() < 1e-6);
        assert!(distance(-1000.0) == -s && duration(-1000.0) == d);
        assert_eq!((spline(0.0) < 1e-3, spline(1.0)), (true, 1.0));
        // Starts at the finger's speed: the slope at 0 times distance/duration is the velocity.
        let v = (spline(0.02) - spline(0.0)) / 0.02 * s / (d / 1000.0);
        assert!((v - 1000.0).abs() < 60.0, "{v}");
        let mut last = 0.0;
        for i in 1..=100 { let x = spline(i as f64 / 100.0); assert!(x >= last); last = x }
    }
    #[test]
    fn velocity_is_the_slope_at_the_last_sample() {
        let mut t = Tracker::default();
        for i in 0..10 { let s = i as f64 * 8.0; t.add(s, s * 2.0, 0.5 * s * s / 1000.0 * 100.0) }
        let v = t.velocity(72.0);
        assert!((v.0 - 2000.0).abs() < 1.0 && (v.1 - 7200.0).abs() < 1.0, "{v:?}");
        assert_eq!(t.velocity(200.0), (0.0, 0.0));
        let mut t = Tracker::default();
        t.add(0.0, 0.0, 0.0);
        assert_eq!(t.velocity(0.0), (0.0, 0.0));
        t.add(10.0, 5.0, 0.0);
        assert!((t.velocity(10.0).0 - 500.0).abs() < 1e-6);
    }
    #[test]
    fn snapping() {
        assert_eq!(snap(130.0, 500.0, 100.0, true, &[0.0, 100.0, 200.0]), Some(100.0));
        assert_eq!(snap(160.0, 500.0, 90.0, false, &[0.0, 100.0]), None);
        assert_eq!(snap(480.0, 450.0, 90.0, true, &[0.0, 500.0]), Some(450.0));
    }
}
