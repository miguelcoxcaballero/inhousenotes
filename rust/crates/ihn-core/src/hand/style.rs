//! Their letters, written well: of all the forms of a letter that were learnt, the one that they have in common, on the
//! line and with even proportions, drawn a little towards the alphabet of this app. It stays their way of making the
//! letter; what a hurried hand spoils is gone. The forms differ as theirs do, by less.

use super::own::{ink_of, look, unlike_drawn, Hand};
use super::{alphabet, Glyph, ACCENTED, ACCENT_OF, GAP, SPACE, X_HEIGHT};

type P = (f64, f64);
/// Points of a stroke while it is worked on.
const N: usize = 28;
/// How far the height, the width and the shape go towards the drawn alphabet.
const LEVEL: f64 = 0.7;
const WIDE: f64 = 0.35;
const SHAPE: f64 = 0.38;
/// How much of what makes each of their forms different stays.
const OWN: f64 = 0.45;

/// `N` points of a stroke at even distances.
fn even(s: &[P]) -> Vec<P> {
    let d = |a: P, b: P| crate::jsmath::hypot(b.0 - a.0, b.1 - a.1);
    let all: f64 = s.windows(2).map(|q| d(q[0], q[1])).sum();
    if all < 1e-6 {
        return vec![s[0]; N];
    }
    let (mut out, mut i, mut run) = (Vec::with_capacity(N), 0, 0.0);
    for k in 0..N {
        let at = all * k as f64 / (N - 1) as f64;
        while i + 2 < s.len() && run + d(s[i], s[i + 1]) < at {
            run += d(s[i], s[i + 1]);
            i += 1;
        }
        let (a, b) = (s[i], s[(i + 1).min(s.len() - 1)]);
        let t = ((at - run) / d(a, b).max(1e-9)).clamp(0.0, 1.0);
        out.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
    }
    out
}

fn span<'a>(s: impl Iterator<Item = &'a Vec<P>>) -> [f64; 4] {
    s.flatten().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)])
}

/// Into the box `to`.
fn fit(ink: &[Vec<P>], to: [f64; 4]) -> Vec<Vec<P>> {
    let b = span(ink.iter());
    // What is thin stays thin.
    let k = |lo: f64, hi: f64, from: f64, till: f64| if hi - lo < 0.15 { (1.0, (from + till) / 2.0 - (lo + hi) / 2.0) } else { ((till - from) / (hi - lo), 0.0) };
    let ((kx, mx), (ky, my)) = (k(b[0], b[2], to[0], to[2]), k(b[1], b[3], to[1], to[3]));
    let one = |v: f64, k: f64, m: f64, lo: f64, from: f64| if k == 1.0 && m != 0.0 { v + m } else { from + (v - lo) * k };
    ink.iter().map(|s| s.iter().map(|p| (one(p.0, kx, mx, b[0], to[0]), one(p.1, ky, my, b[1], to[1]))).collect()).collect()
}

fn far(a: &[P], b: &[P]) -> f64 { a.iter().zip(b).map(|(p, q)| crate::jsmath::hypot(p.0 - q.0, p.1 - q.1)).sum::<f64>() / a.len().max(1) as f64 }

/// The strokes of `b` in the order and direction of those of `a`, and how far apart they are.
fn pair(a: &[Vec<P>], b: &[Vec<P>]) -> Option<(Vec<Vec<P>>, f64)> {
    if a.len() != b.len() {
        return None;
    }
    let mut left: Vec<&Vec<P>> = b.iter().collect();
    let (mut out, mut worst) = (Vec::new(), 0.0f64);
    for s in a {
        let (i, d, back) = left.iter().enumerate().flat_map(|(i, o)| {
            let turned: Vec<P> = o.iter().rev().copied().collect();
            [(i, far(s, o), false), (i, far(s, &turned), true)]
        }).min_by(|p, q| p.1.total_cmp(&q.1))?;
        let mut o = left.remove(i).clone();
        if back {
            o.reverse();
        }
        worst = worst.max(d);
        out.push(o);
    }
    Some((out, worst))
}

fn blend(a: &[Vec<P>], b: &[Vec<P>], k: f64) -> Vec<Vec<P>> {
    a.iter().zip(b).map(|(s, o)| s.iter().zip(o).map(|(p, q)| (p.0 + (q.0 - p.0) * k, p.1 + (q.1 - p.1) * k)).collect()).collect()
}

/// Without the tremble; the ends stay.
fn smooth(s: &[P], times: usize) -> Vec<P> {
    let mut v = s.to_vec();
    for _ in 0..times {
        let o = v.clone();
        for i in 1..v.len() - 1 {
            v[i] = ((o[i - 1].0 + 2.0 * o[i].0 + o[i + 1].0) / 4.0, (o[i - 1].1 + 2.0 * o[i].1 + o[i + 1].1) / 4.0);
        }
    }
    v
}

fn letter(c: char, forms: &[Glyph], drawn: &[Glyph]) -> Option<Vec<Glyph>> {
    let inks: Vec<Vec<Vec<P>>> = forms.iter().map(|g| ink_of(g).iter().map(|s| even(s)).collect()).collect();
    let models: Vec<Vec<Vec<P>>> = drawn.iter().map(|g| ink_of(g).iter().map(|s| even(s)).collect()).collect();
    let looks: Vec<_> = inks.iter().map(|k| look(k.iter().map(Vec::as_slice))).collect();
    // The most typical one, and those that are made in the same way.
    let first = (0..inks.len()).min_by(|&a, &b| {
        let cost = |i: usize| looks.iter().map(|o| looks[i].unlike(o)).sum::<f64>() / looks.len() as f64 + 0.6 * unlike_drawn(c, &looks[i]);
        cost(a).total_cmp(&cost(b))
    })?;
    if inks[first].is_empty() {
        return None;
    }
    let box_ = span(inks[first].iter());
    let alike: Vec<Vec<Vec<P>>> = inks.iter().enumerate().filter_map(|(i, k)| {
        let (o, d) = pair(&inks[first], &fit(k, box_))?;
        (i != first && d < 0.24).then_some(o)
    }).collect();
    let mut all = vec![inks[first].clone()];
    all.extend(alike);
    let n = all.len() as f64 + 1.0;
    let mean: Vec<Vec<P>> = (0..inks[first].len()).map(|s| (0..N).map(|p| {
        let sum = all.iter().fold((all[0][s][p].0, all[0][s][p].1), |a, k| (a.0 + k[s][p].0, a.1 + k[s][p].1));
        (sum.0 / n, sum.1 / n)
    }).collect()).collect();
    // The drawn form that is made most like it.
    let near = models.iter().filter(|m| !m.is_empty()).map(|m| {
        let own = pair(&mean, &fit(m, span(mean.iter()))).filter(|p| p.1 < 0.3);
        let d = own.as_ref().map_or(1.0, |p| p.1);
        (m, own.map(|p| p.0), d)
    }).min_by(|a, b| a.2.total_cmp(&b.2))?;
    let (own, to) = (span(mean.iter()), span(near.0.iter()));
    let wide = (own[2] - own[0]) * (1.0 - WIDE) + (to[2] - to[0]) * WIDE;
    let wide = wide.clamp((to[2] - to[0]) * 0.65, ((to[2] - to[0]) * 1.5).max(0.2));
    let target = [0.0, own[1] + (to[1] - own[1]) * LEVEL, wide, own[3] + (to[3] - own[3]) * LEVEL];
    let sharp = drawn.iter().any(|g| g.strokes.iter().flatten().any(|p| p.2));
    let finish = |k: &[Vec<P>]| -> Vec<Vec<P>> { fit(&k.iter().map(|s| smooth(s, if sharp { 1 } else { 3 })).collect::<Vec<_>>(), target) };
    let shaped = |k: &[Vec<P>]| match &near.1 { Some(m) => blend(k, m, SHAPE), None => k.to_vec() };
    // A form that is still hard to read is not worth having: the drawn letter takes its place.
    let mid = finish(&shaped(&mean));
    if unlike_drawn(c, &look(mid.iter().map(Vec::as_slice))) > 0.4 {
        return None;
    }
    let joins = forms[first].joins;
    Some(all.iter().map(|k| {
        let ink = finish(&shaped(&blend(&mean, k, OWN)));
        let b = span(ink.iter());
        let strokes = ink.iter().map(|s| {
            let small = far(s, &vec![s[0]; N]) < 0.02;
            let s: Vec<P> = if small { vec![s[0], s[N - 1]] } else { s.iter().step_by(3).copied().collect() };
            s.iter().map(|p| ((p.0 - b[0]) * X_HEIGHT, p.1 * X_HEIGHT, false)).collect()
        }).collect();
        Glyph { advance: (b[2] - b[0]) * X_HEIGHT, strokes, joins }
    }).collect())
}

/// What is written with when they want their own hand.
pub fn neat(hand: &Hand) -> Hand {
    let mut out = Hand { slant: (hand.slant * 0.75 + 0.02).clamp(-0.1, 0.4), gap: (hand.gap * 0.5 + GAP * 0.5).clamp(6.0, 34.0), space: (hand.space * 0.5 + SPACE * 0.5).clamp(45.0, 95.0), size: hand.size, ..Hand::default() };
    for (&c, forms) in &hand.glyphs {
        // An accent goes over their own letter, where it is clear.
        let bare = ACCENTED.chars().position(|a| a == c).and_then(|i| ACCENT_OF.chars().nth(i));
        if bare.is_some() {
            continue;
        }
        let Some(own) = alphabet().get(&c).and_then(|d| letter(c, forms, d)) else { continue };
        if c == 'i' {
            // Without its dot, for í.
            let bare: Vec<Glyph> = own.iter().filter(|g| g.strokes.len() == 2 && g.strokes[1].iter().all(|p| p.1 > 104.0)).map(|g| {
                let (l, r) = g.strokes[0].iter().fold((f64::MAX, f64::MIN), |b, p| (b.0.min(p.0), b.1.max(p.0)));
                Glyph { advance: r - l, joins: g.joins, strokes: vec![g.strokes[0].iter().map(|p| (p.0 - l, p.1, p.2)).collect()] }
            }).collect();
            if !bare.is_empty() {
                out.glyphs.insert('ı', bare);
            }
        }
        out.glyphs.insert(c, own);
    }
    out
}
