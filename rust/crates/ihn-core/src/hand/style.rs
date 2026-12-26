//! Their letters, written well: of all the forms of a letter that were learnt, the ones that they have in common, on the
//! line and as tall as the others of its kind. It is measured how they write (how tall their long letters are, how deep
//! the tails, how wide), and that is kept; towards the drawn alphabet of this app a letter goes only as far as it takes
//! to read it well, and less the better it is known. What was not learnt yet is drawn with their proportions.

use super::own::{ink_of, look, other_drawn, unlike_drawn, Hand, Look};
use super::{alphabet, Glyph, ACCENTED, GAP, SPACE, X_HEIGHT};

type P = (f64, f64);
/// Points of a stroke while it is worked on.
const N: usize = 49;
/// How far the height goes towards that of their other letters, and the width to their usual one.
const LEVEL: f64 = 0.55;
const WIDE: f64 = 0.15;
/// How far the shape goes towards the drawn one, for a letter seen once, twice and so on.
const SHAPE: [f64; 4] = [0.26, 0.2, 0.14, 0.1];
/// How much of what makes each of their forms different stays.
const OWN: f64 = 0.55;
/// Unlike the drawn letter by more than this, it is hard to read; less strict with one that they always make so.
const CLEAR: f64 = 0.34;

/// How they write, next to the drawn alphabet: 1 is the same.
struct Manner {
    /// Small letters, what rises over them, what hangs, capitals, digits; and the width.
    small: f64,
    tall: f64,
    deep: f64,
    capital: f64,
    digit: f64,
    wide: f64,
}

impl Manner {
    fn of(hand: &Hand) -> Manner {
        let (mut small, mut tall, mut deep, mut capital, mut digit, mut wide) = (vec![], vec![], vec![], vec![], vec![], vec![]);
        for (&c, forms) in &hand.glyphs {
            let Some(d) = alphabet().get(&c).filter(|_| c.is_ascii_alphanumeric()).and_then(|d| d.first()).map(|g| span(ink_of(g).iter())) else { continue };
            for g in forms {
                let b = span(ink_of(g).iter());
                match c {
                    'A'..='Z' => capital.push(b[3] / d[3]),
                    '0'..='9' => digit.push(b[3] / d[3]),
                    'a' | 'c' | 'e' | 'm'..='o' | 'r' | 's' | 'u'..='x' | 'z' => small.push(b[3] / d[3]),
                    'b' | 'd' | 'h' | 'k' | 'l' | 'f' => tall.push(b[3] / d[3]),
                    _ => {}
                }
                if "gjpqy".contains(c) {
                    deep.push(b[1] / d[1]);
                }
                if d[2] - d[0] > 0.3 {
                    wide.push((b[2] - b[0]) / (d[2] - d[0]));
                }
            }
        }
        // A few letters do not say much yet.
        let usual = |v: &mut Vec<f64>, lo: f64, hi: f64| {
            crate::sort::by(v, f64::total_cmp);
            let n = v.len() as f64;
            if v.is_empty() { 1.0 } else { ((v[v.len() / 2] * n + 2.0) / (n + 2.0)).clamp(lo, hi) }
        };
        Manner { small: usual(&mut small, 0.85, 1.2), tall: usual(&mut tall, 0.65, 1.5), deep: usual(&mut deep, 0.45, 1.8), capital: usual(&mut capital, 0.6, 1.4), digit: usual(&mut digit, 0.6, 1.4), wide: usual(&mut wide, 0.6, 1.7) }
    }
    /// A height of the drawn letter `c` as they would write it.
    fn y(&self, c: char, y: f64) -> f64 {
        if y < 0.0 {
            return y * self.deep;
        }
        if c.is_ascii_digit() || c.is_uppercase() {
            return y * if c.is_uppercase() { self.capital } else { self.digit };
        }
        // From the top of the small letters to that of the long ones.
        if y <= 1.0 { y * self.small } else { self.small + (y - 1.0) * ((1.8 * self.tall - self.small) / 0.8).max(0.2) }
    }
    /// The drawn letter with their proportions.
    fn draw(&self, c: char, g: &Glyph) -> Glyph {
        let strokes = g.strokes.iter().map(|s| s.iter().map(|p| (p.0 * self.wide, self.y(c, p.1 / X_HEIGHT) * X_HEIGHT, p.2)).collect()).collect();
        Glyph { advance: g.advance * self.wide, strokes, joins: g.joins }
    }
}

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

fn length(s: &[P]) -> f64 { s.windows(2).map(|q| crate::jsmath::hypot(q[1].0 - q[0].0, q[1].1 - q[0].1)).sum() }

/// Without the end of the letter before or the beginning of the one after: a bit of ink on the line beside it.
fn alone(c: char, g: &Glyph) -> Option<Glyph> {
    let ink = ink_of(g);
    let main = ink.iter().max_by(|a, b| length(a).total_cmp(&length(b)))?;
    let (long, m) = (length(main), span([main].into_iter()));
    let beside = |s: &Vec<P>| {
        let b = span([s].into_iter());
        let out = (m[0] - b[0]).max(0.0) + (b[2] - m[2]).max(0.0);
        length(s) < long * 0.3 && b[3] < 0.75 && out > (b[2] - b[0]) * 0.55 && out > 0.05
    };
    let most = alphabet().get(&c).map_or(9, |d| d.iter().map(|g| g.strokes.len()).max().unwrap_or(9));
    // The accent of another letter.
    let over = |s: &Vec<P>| { let b = span([s].into_iter()); !"ij".contains(c) && c.is_ascii_lowercase() && b[1] > 1.05 && length(s) < 0.7 && b[3] - b[1] > (b[2] - b[0]) * 0.4 };
    let keep: Vec<bool> = ink.iter().map(|s| !over(s) && (ink.len() <= most || !beside(s))).collect();
    let left = ink.iter().zip(&keep).filter(|k| *k.1).fold(f64::MAX, |l, k| l.min(span([k.0].into_iter())[0])) * X_HEIGHT;
    let join = |j: Option<usize>| j.filter(|&j| keep.get(j) == Some(&true)).map(|j| keep[..j].iter().filter(|k| **k).count());
    let kept = g.strokes.iter().filter(|s| !s.is_empty()).zip(&keep).filter(|k| *k.1).map(|(s, _)| s.iter().map(|p| (p.0 - left, p.1, p.2)).collect()).collect();
    let g = Glyph { advance: g.advance, strokes: kept, joins: (join(g.joins.0), join(g.joins.1)) };
    // A t or an f without its bar can be anything.
    let bar = || ink_of(&g).iter().flat_map(|s| s.windows(2)).filter(|q| { let (dx, dy) = (q[1].0 - q[0].0, q[1].1 - q[0].1); q[0].1 > 0.45 && q[0].1 < 1.5 && dy.abs() < dx.abs() * 0.6 }).map(|q| (q[1].0 - q[0].0).abs()).sum::<f64>() > 0.32;
    // Half a letter has fewer legs: how often the pen goes down and up through its middle.
    let legs = |down: bool| ink_of(&g).iter().map(|s| even(s).windows(2).filter(|q| if down { q[0].1 >= 0.42 && q[1].1 < 0.42 } else { q[0].1 < 0.42 && q[1].1 >= 0.42 }).count()).sum::<usize>();
    let whole = match c {
        'm' => legs(true) >= 3,
        'n' | 'h' | 'w' => legs(true) >= 2,
        'u' | 'v' => legs(true) + legs(false) >= 2,
        't' | 'f' => bar(),
        _ => true,
    };
    whole.then_some(g)
}

/// How hard it is to read as `c`: how unlike the drawn letter it is, and more if it is more like another one.
fn doubt(c: char, l: &Look) -> f64 {
    let own = unlike_drawn(c, l);
    own + (own - other_drawn(c, l)).max(0.0) * 1.5
}

/// The forms of a letter that are made in the same way, as their middle and what each one adds to it; and, when they make
/// it in two ways, those of the other.
fn letter(c: char, forms: &[Glyph], how: &Manner) -> Vec<Glyph> {
    let drawn = alphabet().get(&c).map_or(&[][..], Vec::as_slice);
    let models: Vec<Vec<Vec<P>>> = drawn.iter().map(|g| ink_of(&how.draw(c, g)).iter().map(|s| even(s)).collect()).collect();
    let mut good: Vec<Glyph> = forms.iter().filter_map(|g| alone(c, g)).collect();
    // Hardly ever whole: that is how they make it.
    if forms.len() > 3 && good.len() * 4 < forms.len() {
        good = forms.to_vec();
    }
    let mut best = f64::MAX;
    let mut left: Vec<(&Glyph, Vec<Vec<P>>)> = good.iter().map(|g| (g, ink_of(g).iter().map(|s| even(s)).collect::<Vec<_>>())).filter(|k| !k.1.is_empty()).collect();
    let mut out = Vec::new();
    while !left.is_empty() && (out.is_empty() || left.len() > 1 && left.len() * 3 >= forms.len()) {
        let looks: Vec<_> = left.iter().map(|k| look(k.1.iter().map(Vec::as_slice))).collect();
        // The most typical one, and those that are made as it is.
        // With enough of them, what they do most counts more than what is easy to read.
        let trust = if left.len() > 3 { 0.2 } else { 1.0 };
        let cost = |i: usize| looks.iter().map(|o| looks[i].unlike(o)).sum::<f64>() / looks.len() as f64 + doubt(c, &looks[i]) * trust;
        let first = (0..left.len()).min_by(|&a, &b| cost(a).total_cmp(&cost(b))).unwrap_or(0);
        let hard = doubt(c, &looks[first]);
        let (g, ink) = left.swap_remove(first);
        let box_ = span(ink.iter());
        let (mut all, mut boxes) = (vec![ink], vec![box_]);
        left.retain(|(_, k)| match pair(&all[0], &fit(k, box_)) {
            Some((o, d)) if d < 0.24 => {
                all.push(o);
                boxes.push(span(k.iter()));
                false
            }
            _ => true,
        });
        // The other way is theirs too if it is as clear as this one; if not, it may be half a letter.
        if out.is_empty() || all.len() > 1 && (hard < best + 0.05 || all.len() > 2) {
            best = best.min(hard);
            out.extend(finish(c, g, &all, &boxes, &models));
        }
    }
    out
}

fn finish(c: char, first: &Glyph, all: &[Vec<Vec<P>>], boxes: &[[f64; 4]], models: &[Vec<Vec<P>>]) -> Vec<Glyph> {
    let n = all.len() as f64;
    let mean: Vec<Vec<P>> = (0..all[0].len()).map(|s| (0..N).map(|p| {
        let sum = all.iter().fold((0.0, 0.0), |a, k| (a.0 + k[s][p].0, a.1 + k[s][p].1));
        (sum.0 / n, sum.1 / n)
    }).collect()).collect();
    // The drawn form that is made most like it.
    let Some(near) = models.iter().filter(|m| !m.is_empty()).map(|m| {
        let own = pair(&mean, &fit(m, span(mean.iter()))).filter(|p| p.1 < 0.3);
        let d = own.as_ref().map_or(1.0, |p| p.1);
        (m, own.map(|p| p.0), d)
    }).min_by(|a, b| a.2.total_cmp(&b.2)) else { return Vec::new() };
    // The usual box of theirs, a little towards that of the letters beside it.
    let usual = |i: usize| { let mut v: Vec<f64> = boxes.iter().map(|b| b[i] - if i == 2 { b[0] } else { 0.0 }).collect(); crate::sort::by(&mut v, f64::total_cmp); (v[v.len() / 2] + v[(v.len() - 1) / 2]) / 2.0 };
    let to = span(near.0.iter());
    let own = usual(2);
    let wide = (own + (to[2] - to[0] - own) * WIDE).clamp((to[2] - to[0]) * 0.55, ((to[2] - to[0]) * 1.7).max(0.2));
    // On the line they stand all.
    // What they always make in a way of their own is left as it is.
    let theirs = all.len() > 2 && near.1.is_none();
    let (foot, level) = if theirs { (if usual(1) < -0.2 { 0.0 } else { 0.5 }, 0.15) } else { (if to[1] > -0.2 { 0.75 } else { LEVEL }, LEVEL) };
    let wide = if theirs { own } else { wide };
    let target = [0.0, usual(1) + (to[1] - usual(1)) * foot, wide, usual(3) + (to[3] - usual(3)) * level];
    let done = |k: &[Vec<P>], by: f64| -> Vec<Vec<P>> {
        let k = match &near.1 { Some(m) => blend(k, m, by), None => k.to_vec() };
        fit(&k.iter().map(|s| smooth(s, 1)).collect::<Vec<_>>(), target)
    };
    // As much of theirs as can be read.
    let clear = CLEAR + 0.04 * (n - 1.0).min(3.0);
    let mut by = SHAPE[(all.len() - 1).min(3)];
    while all.len() < 3 && doubt(c, &look(done(&mean, by).iter().map(Vec::as_slice))) > clear {
        by += 0.12;
        if near.1.is_none() || by > 0.75 {
            return Vec::new();
        }
    }
    all.iter().map(|k| {
        let ink = done(&blend(&mean, k, OWN), by);
        let b = span(ink.iter());
        let strokes = ink.iter().map(|s| {
            let small = far(s, &vec![s[0]; N]) < 0.02;
            let s: Vec<P> = if small { vec![s[0], s[N - 1]] } else { s.iter().step_by(2).copied().collect() };
            s.iter().map(|p| ((p.0 - b[0]) * X_HEIGHT, p.1 * X_HEIGHT, false)).collect()
        }).collect();
        Glyph { advance: (b[2] - b[0]) * X_HEIGHT, strokes, joins: first.joins }
    }).collect()
}

/// What is written with when they want their own hand.
pub fn neat(hand: &Hand) -> Hand {
    let how = Manner::of(hand);
    let part = |own: f64, usual: f64| own * 0.8 + usual * 0.2;
    let mut out = Hand { slant: hand.slant.clamp(-0.3, 0.6), gap: part(hand.gap, GAP).clamp(4.0, 44.0), space: part(hand.space, SPACE).clamp(40.0, 120.0), size: hand.size, ..Hand::default() };
    // An accent goes over their own letter, where it is clear.
    for (&c, forms) in hand.glyphs.iter().filter(|(c, _)| !ACCENTED.contains(**c)) {
        let own = letter(c, forms, &how);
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
        if !own.is_empty() {
            out.glyphs.insert(c, own);
        }
    }
    for (&c, forms) in alphabet().iter().filter(|(c, _)| c.is_alphanumeric()) {
        out.glyphs.entry(c).or_insert_with(|| forms.iter().map(|g| how.draw(c, g)).collect());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Someone who writes the drawn letters wider, and with longer stems.
    fn someone() -> Hand {
        let how = Manner { small: 1.0, tall: 1.3, deep: 1.4, capital: 1.0, digit: 1.0, wide: 1.4 };
        let glyphs = alphabet().iter().filter(|(c, _)| "abdeghlmnopqstu".contains(**c)).map(|(c, d)| (*c, (0..4).map(|i| how.draw(*c, &d[i % d.len()])).collect())).collect();
        Hand { glyphs, slant: 0.2, gap: 30.0, space: 80.0, size: 1.0 }
    }

    fn size(h: &Hand, c: char) -> [f64; 4] { span(ink_of(&h.glyphs[&c][0]).iter()) }

    #[test]
    fn their_proportions_stay_also_in_the_letters_that_were_not_learnt() {
        let (theirs, own) = (someone(), Hand::default().styled());
        let made = theirs.styled();
        for c in ['l', 'd', 'h'] {
            assert!(size(&made, c)[3] > size(&own, c)[3] * 1.15, "{c}: {:?} {:?}", size(&made, c), size(&own, c));
        }
        assert!(size(&made, 'g')[1] < size(&own, 'g')[1] * 1.15);
        // Never learnt.
        assert!(size(&made, 'k')[3] > size(&own, 'k')[3] * 1.15 && size(&made, 'c')[2] > size(&own, 'c')[2] * 1.2);
        assert!((made.slant - 0.2).abs() < 1e-9 && made.gap > 25.0);
    }

    #[test]
    fn half_a_letter_and_the_ink_beside_it_are_left_out() {
        let mut h = someone();
        let half = Glyph { advance: 50.0, strokes: vec![vec![(0.0, 94.0, false), (0.0, 0.0, true), (20.0, 60.0, false), (40.0, 90.0, false), (52.0, 60.0, false), (52.0, 0.0, false)]], joins: (None, None) };
        h.glyphs.insert('m', vec![half]);
        let tail = |g: &Glyph| { let mut g = Glyph { advance: g.advance, strokes: g.strokes.clone(), joins: (None, None) }; g.strokes.push(vec![(-30.0, 10.0, false), (-14.0, 2.0, false)]); g };
        let e: Vec<Glyph> = h.glyphs[&'e'].iter().map(tail).collect();
        h.glyphs.insert('e', e);
        let made = h.styled();
        assert!(made.glyphs[&'m'].iter().all(|g| alone('m', g).is_some()));
        assert!(made.glyphs[&'e'].iter().all(|g| g.strokes.len() == 1));
    }
}
