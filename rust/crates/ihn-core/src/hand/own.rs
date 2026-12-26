//! Somebody's own handwriting: cuts lines of their ink whose text is known into letters, keeps the ones that look like
//! what they should be, and gives them as glyphs of the same kind as `hand.txt`, so that [`super::write`] can use them.
//!
//! A line becomes small pieces (its strokes, cut where only one thread of ink goes on to the right). The text is laid
//! over them by dynamic programming: each letter takes a run of pieces, and costs how unlike it is to the known forms
//! of that letter, compared as a coarse picture of directions. What fits badly is left out: only a few good examples
//! of each letter are needed, not all of them.

use super::{alphabet, Glyph, X_HEIGHT};
use std::collections::BTreeMap;

type P = (f64, f64);

/// Heights of strokes that tell how large somebody writes, in page units.
pub const STROKE: std::ops::Range<f64> = 5.0..70.0;

/// One line of writing in page units (y downwards), its strokes in the order they were made.
#[derive(Clone, Debug, Default)]
pub struct Line {
    pub strokes: Vec<Vec<f64>>,
}

impl Line {
    /// To know it again.
    pub fn mark(&self) -> u32 {
        self.strokes.iter().flat_map(|s| s.iter().take(2)).fold(0x811c_9dc5, |h, v| (h ^ (v * 4.0) as i32 as u32).wrapping_mul(0x0100_0193))
    }
    /// Left, top, right and bottom.
    pub fn bounds(&self) -> [f64; 4] { self.strokes.iter().map(|s| bounds(s)).fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, o| [b[0].min(o[0]), b[1].min(o[1]), b[2].max(o[2]), b[3].max(o[3])]) }
}

fn bounds(s: &[f64]) -> [f64; 4] {
    s.chunks_exact(2).fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])])
}

/// The lines of text in the pen strokes of a page, in their order. What is too large, or alone, is not text.
pub fn lines(strokes: &[&[f64]]) -> Vec<Line> {
    let boxes: Vec<[f64; 4]> = strokes.iter().map(|s| bounds(s)).collect();
    let mut heights: Vec<f64> = boxes.iter().map(|b| b[3] - b[1]).filter(|h| (4.0..80.0).contains(h)).collect();
    if heights.len() < 4 {
        return Vec::new();
    }
    crate::sort::by(&mut heights, f64::total_cmp);
    let tall = heights[heights.len() * 3 / 4];
    let mut out: Vec<(Line, [f64; 4], bool)> = Vec::new();
    for (s, b) in strokes.iter().zip(&boxes) {
        if s.len() < 2 {
            continue;
        }
        let (w, h) = (b[2] - b[0], b[3] - b[1]);
        let large = h > tall * 3.2 || (w > tall * 9.0 && h < tall * 0.8);
        // The line they are on, or the one where a dot was forgotten.
        let at = out.iter().rev().take(3).position(|(_, l, _)| {
            let (middle, core) = ((b[1] + b[3]) / 2.0, (l[1] + l[3]) / 2.0);
            let near = b[0] < l[2] + tall * 4.0 && b[2] > l[0] - tall * 1.5;
            near && (middle - core).abs() < ((l[3] - l[1]) / 2.0).max(tall * 0.5) + tall * 0.12 && l[3].max(b[3]) - l[1].min(b[1]) < tall * 3.6
        });
        match at.map(|i| out.len() - 1 - i) {
            Some(_) if large => {}
            Some(i) => {
                let (line, l, _) = &mut out[i];
                line.strokes.push(s.to_vec());
                *l = [l[0].min(b[0]), l[1].min(b[1]), l[2].max(b[2]), l[3].max(b[3])];
            }
            None => out.push((Line { strokes: vec![s.to_vec()] }, *b, large)),
        }
    }
    // What began as another line, with a letter that stands out, but lies on the same one.
    let mut i = 0;
    while i < out.len() {
        let same = (0..i).rev().take(3).find(|&j| {
            let (a, b) = (&out[j].1, &out[i].1);
            let over = a[3].min(b[3]) - a[1].max(b[1]);
            !out[i].2 && !out[j].2 && over > 0.5 * (a[3] - a[1]).min(b[3] - b[1]).max(1.0) && a[3].max(b[3]) - a[1].min(b[1]) < tall * 3.6 && b[0] < a[2] + tall * 4.0 && b[2] > a[0] - tall * 4.0
        });
        let Some(j) = same else { i += 1; continue };
        let (line, b, _) = out.remove(i);
        out[j].0.strokes.extend(line.strokes);
        let a = &mut out[j].1;
        *a = [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
    }
    out.into_iter().filter(|(l, b, large)| !large && l.strokes.len() > 1 && b[2] - b[0] > tall * 1.2).map(|l| l.0).collect()
}

// ---- pieces -----------------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Piece {
    /// The part of a stroke, and the marks (dots, accents, bars) that go with it.
    ink: Vec<Vec<P>>,
    x: (f64, f64),
    stroke: usize,
    /// It was cut from what comes before and after it.
    cut: (bool, bool),
}

/// How a line lies: height of the baseline at x = 0 and its slope, height of an x, lean of the letters.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    base: f64,
    slope: f64,
    x: f64,
    slant: f64,
}

impl Frame {
    /// To units of the height of an x: upright, the baseline at 0, y upwards.
    fn at(&self, p: P) -> P {
        let y = (self.base + self.slope * p.0 - p.1) / self.x;
        (p.0 / self.x - self.slant * y, y)
    }
}

/// Points at most `step` apart.
fn even(s: &[P], step: f64) -> Vec<P> {
    let mut out = vec![s[0]];
    for q in s.windows(2) {
        let d = crate::jsmath::hypot(q[1].0 - q[0].0, q[1].1 - q[0].1);
        let n = (d / step).ceil().clamp(1.0, 400.0) as usize;
        if d > 0.0 {
            out.extend((1..=n).map(|i| { let t = i as f64 / n as f64; (q[0].0 + (q[1].0 - q[0].0) * t, q[0].1 + (q[1].1 - q[0].1) * t) }));
        }
    }
    out
}

fn span(s: &[P]) -> [f64; 4] { s.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)]) }

/// The strokes of a line in the units of `f`, cut into pieces, from left to right.
fn pieces(line: &Line, f: &Frame) -> Vec<Piece> {
    const STEP: f64 = 0.07;
    let strokes: Vec<Vec<P>> = line.strokes.iter().map(|s| even(&s.chunks_exact(2).map(|p| f.at((p[0], p[1]))).collect::<Vec<_>>(), STEP)).collect();
    let boxes: Vec<[f64; 4]> = strokes.iter().map(|s| span(s)).collect();
    // Marks belong to the letter under, over or behind them.
    let mark = |i: usize| {
        let b = boxes[i];
        let (w, h) = (b[2] - b[0], b[3] - b[1]);
        let over = boxes.iter().enumerate().any(|(j, o)| j != i && (o[3] - o[1] > h * 1.3 || o[2] - o[0] > w * 1.3) && b[0] < o[2] + 0.12 && b[2] > o[0] - 0.12);
        let dot = w < 0.45 && h < 0.45;
        let above = b[1] > 1.02 && h < 0.8 && w < 1.0;
        let bar = h < 0.4 && w > h * 2.0 && w < 1.8 && boxes.iter().enumerate().any(|(j, o)| j != i && o[3] - o[1] > 0.75 && o[0] < b[2] && o[2] > b[0] && o[1] < b[1] && o[3] > b[3] - 0.25);
        over && (dot && b[1] > 0.9 || above || bar)
    };
    let marks: Vec<bool> = (0..strokes.len()).map(mark).collect();
    let mut out: Vec<Piece> = Vec::new();
    for (i, s) in strokes.iter().enumerate().filter(|(i, _)| !marks[*i]) {
        // How often the ink of this stroke passes each column.
        let b = boxes[i];
        let n = ((b[2] - b[0]) / STEP).ceil() as usize + 1;
        let column = |x: f64| (((x - b[0]) / STEP) as usize).min(n - 1);
        let mut passes = vec![0u8; n];
        let mut last = usize::MAX;
        for p in s {
            let c = column(p.0);
            if c != last {
                let (from, to) = if last == usize::MAX { (c, c) } else { (last.min(c), last.max(c)) };
                for k in from..=to {
                    if k != last {
                        passes[k] = passes[k].saturating_add(1);
                    }
                }
                last = c;
            }
        }
        // The middle of every run to the right where there is only this thread.
        let mut cuts = Vec::new();
        let mut run: Option<usize> = None;
        for k in 0..s.len() {
            let free = k + 1 < s.len() && s[k + 1].0 > s[k].0 && passes[column(s[k].0)] == 1 && s[k].0 > b[0] + 0.12 && s[k].0 < b[2] - 0.12;
            match (free, run) {
                (true, None) => run = Some(k),
                (false, Some(from)) => {
                    if s[k].0 - s[from].0 > 0.1 {
                        cuts.push((from + k) / 2);
                        // A long thread may hold a letter by itself, such as an r or an i.
                        if s[k].0 - s[from].0 > 0.7 {
                            let at = |x: f64| (from..k).find(|&q| s[q].0 >= x).unwrap_or(from);
                            let w = s[k].0 - s[from].0;
                            cuts.pop();
                            cuts.extend([at(s[from].0 + w * 0.2), at(s[from].0 + w * 0.5), at(s[from].0 + w * 0.8)]);
                        }
                    }
                    run = None;
                }
                _ => {}
            }
        }
        cuts.dedup();
        let mut from = 0;
        for (n, &to) in cuts.iter().chain([&(s.len() - 1)]).enumerate() {
            if to > from || s.len() == 1 {
                let ink = s[from..=to].to_vec();
                let b = span(&ink);
                out.push(Piece { ink: vec![ink], x: (b[0], b[2]), stroke: i, cut: (from > 0, n < cuts.len()) });
            }
            from = to;
        }
    }
    for (i, s) in strokes.iter().enumerate().filter(|(i, _)| marks[*i]) {
        let b = boxes[i];
        let middle = (b[0] + b[2]) / 2.0;
        let far = |p: &Piece| {
            let own = span(&p.ink[0]);
            // A bar goes with the stem that it crosses; a dot with what is under it.
            let bar = b[2] - b[0] > 2.0 * (b[3] - b[1]) && b[1] < 1.6;
            let tall = if bar && own[3] > b[3] { 0.0 } else if bar { 0.8 } else { 0.0 };
            (middle - (own[0] + own[2]) / 2.0).abs() * 0.5 + (own[0] - middle).max(middle - own[2]).max(0.0) + tall
        };
        if let Some(p) = out.iter_mut().min_by(|a, b| far(a).total_cmp(&far(b))) {
            p.ink.push(s.clone());
        }
    }
    crate::sort::by(&mut out, |a, b| (a.x.0 + a.x.1).total_cmp(&(b.x.0 + b.x.1)));
    out
}

// ---- likeness ---------------------------------------------------------------------------------------------------

const COLS: usize = 9;
const ROWS: usize = 11;
const DIRS: usize = 4;
const CELLS: usize = COLS * ROWS * DIRS;

/// A coarse picture of the directions of the ink around the middle of a letter, of length 1, and its box.
#[derive(Clone)]
pub struct Look {
    cells: Vec<f32>,
    b: [f64; 4],
}

pub(super) fn look<'a>(ink: impl Iterator<Item = &'a [P]> + Clone) -> Look {
    let b = ink.clone().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, s| { let o = span(s); [b[0].min(o[0]), b[1].min(o[1]), b[2].max(o[2]), b[3].max(o[3])] });
    let middle = (b[0] + b[2]) / 2.0;
    let mut cells = vec![0f32; CELLS];
    let mut put = |x: f64, y: f64, dir: f64, len: f64| {
        // Columns of 0.27 around the middle, rows of 0.3 from -1.
        let (u, v) = (((x - middle) / 0.27 + 4.0).clamp(0.0, COLS as f64 - 1.001), ((y + 1.0) / 0.3).clamp(0.0, ROWS as f64 - 1.001));
        let d = dir.rem_euclid(DIRS as f64);
        let (ui, vi, di) = (u as usize, v as usize, d as usize % DIRS);
        let (uf, vf, df) = (u - ui as f64, v - vi as f64, d - d.floor());
        for (cu, wu) in [(ui, 1.0 - uf), (ui + 1, uf)] {
            for (cv, wv) in [(vi, 1.0 - vf), (vi + 1, vf)] {
                for (cd, wd) in [(di, 1.0 - df), ((di + 1) % DIRS, df)] {
                    cells[(cv * COLS + cu) * DIRS + cd] += (len * wu * wv * wd) as f32;
                }
            }
        }
    };
    for s in ink {
        if s.len() < 2 || (span(s)[2] - span(s)[0]).max(span(s)[3] - span(s)[1]) < 0.12 {
            for d in 0..DIRS {
                put(s[0].0, s[0].1, d as f64, 0.05);
            }
            continue;
        }
        for q in s.windows(2) {
            let (dx, dy) = (q[1].0 - q[0].0, q[1].1 - q[0].1);
            put((q[0].0 + q[1].0) / 2.0, (q[0].1 + q[1].1) / 2.0, crate::jsmath::atan2(dy, dx) / std::f64::consts::PI * DIRS as f64, crate::jsmath::hypot(dx, dy));
        }
    }
    let n = cells.iter().sum::<f32>().max(1e-6);
    cells.iter_mut().for_each(|c| *c = (*c / n).sqrt()); // of length 1, as its squares add up to 1
    Look { cells, b }
}

impl Look {
    /// 0: the same; towards 1: nothing in common.
    pub fn unlike(&self, o: &Look) -> f64 {
        // Too far apart in height or size: there is no need to look closely, which is most of the work.
        let (h, k) = (self.b[3] - self.b[1], o.b[3] - o.b[1]);
        if (self.b[3] - o.b[3]).abs() > 0.95 || (self.b[1] - o.b[1]).abs() > 0.95 || h > k + 1.1 || k > h + 1.1 || self.b[2] - self.b[0] > (o.b[2] - o.b[0] + 0.3) * 2.6 {
            return 1.0;
        }
        // Four sums at a time: one alone waits for itself at every step.
        let mut sums = [0f32; 4];
        for (a, b) in self.cells.chunks_exact(4).zip(o.cells.chunks_exact(4)) {
            for i in 0..4 {
                sums[i] += a[i] * b[i];
            }
        }
        let same: f32 = sums.iter().sum();
        let (a, b) = (self.b[2] - self.b[0] + 0.25, o.b[2] - o.b[0] + 0.25);
        (1.0 - same as f64) + 0.1 * (a.max(b) / a.min(b) - 1.28).max(0.0)
    }
}

/// The known forms of every character.
#[derive(Clone, Default)]
struct Forms(BTreeMap<char, Vec<Look>>);

pub(super) fn ink_of(g: &Glyph) -> Vec<Vec<P>> {
    g.strokes.iter().filter(|s| !s.is_empty()).map(|s| {
        let xy = super::curve(s, 7.0);
        xy.chunks_exact(2).map(|q| (q[0] / X_HEIGHT, q[1] / X_HEIGHT)).collect()
    }).collect()
}

fn drawn() -> Forms {
    let mut map: BTreeMap<char, Vec<Look>> = BTreeMap::new();
    for (c, glyphs) in alphabet() {
        map.insert(*c, glyphs.iter().map(|g| { let ink = ink_of(g); look(ink.iter().map(Vec::as_slice)) }).collect());
    }
    for (c, of, kind) in super::ACCENTED.chars().zip(super::ACCENT_OF.chars()).zip(super::ACCENT.chars()).map(|((c, of), a)| (c, of, a)) {
        let looks = alphabet().get(&of).map_or(Vec::new(), |gs| gs.iter().map(|g| {
            let mut ink = ink_of(g);
            let top = if of.is_uppercase() { 172.0 } else { 96.0 };
            ink.extend(super::accent(kind, g.advance / 2.0, top).iter().map(|s| s.iter().map(|p| (p.0 / X_HEIGHT, p.1 / X_HEIGHT)).collect::<Vec<P>>()));
            look(ink.iter().map(Vec::as_slice))
        }).collect());
        map.entry(c).or_insert(looks);
    }
    Forms(map)
}

fn known() -> &'static Forms {
    static DRAWN: std::sync::OnceLock<Forms> = std::sync::OnceLock::new();
    DRAWN.get_or_init(drawn)
}

fn nearest(l: &Look, of: &[Look]) -> f64 { of.iter().map(|f| l.unlike(f)).fold(f64::MAX, f64::min) }

/// How unlike the drawn letter `c` it is.
pub(super) fn unlike_drawn(c: char, l: &Look) -> f64 { known().0.get(&c).map_or(1.0, |f| nearest(l, f)) }

/// The same for the most alike of the other letters and digits, without those that only their place tells apart.
pub(super) fn other_drawn(c: char, l: &Look) -> f64 {
    known().0.iter().filter(|(o, _)| o.is_ascii_alphanumeric() && **o != c && !alike(**o, c)).map(|(_, f)| nearest(l, f)).fold(1.0, f64::min)
}

// ---- laying the text over the ink -------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Hit {
    /// Index in the text without spaces, and the pieces it takes.
    c: usize,
    from: usize,
    to: usize,
    cost: f64,
}

const LONGEST: usize = 7;
/// What it costs to leave a letter or a piece out.
const SKIP: f64 = 0.62;

/// The best way to give each letter of `text` a run of `pieces`, with its mean cost.
fn lay(text: &[(char, bool)], pieces: &[Piece], forms: &Forms) -> (Vec<Hit>, f64) {
    let (n, m) = (pieces.len(), text.len());
    if n == 0 || m == 0 {
        return (Vec::new(), f64::MAX);
    }
    // The looks of all runs, made once.
    let runs: Vec<Vec<Look>> = (0..n).map(|i| {
        let mut all = Vec::new();
        let (mut l, mut r) = (f64::MAX, f64::MIN);
        for p in &pieces[i..(i + LONGEST).min(n)] {
            (l, r) = (l.min(p.x.0), r.max(p.x.1));
            if r - l > 2.9 && !all.is_empty() {
                break;
            }
            all.push(look(pieces[i..=i + all.len()].iter().flat_map(|p| p.ink.iter().map(Vec::as_slice))));
        }
        all
    }).collect();
    // Between two pieces: the price of ending a letter there, without and with a space after it.
    let border = |i: usize| -> (f64, f64) {
        if i == 0 || i >= n {
            return (0.0, 0.0);
        }
        let (a, b) = (&pieces[i - 1], &pieces[i]);
        let joined = a.stroke == b.stroke && a.cut.1 && b.cut.0;
        let gap = b.x.0 - a.x.1;
        if joined { (0.05, 0.6) } else { ((gap - 0.55).clamp(0.0, 1.0) * 0.5, (0.35 - gap).clamp(0.0, 0.6) * 0.8) }
    };
    let borders: Vec<(f64, f64)> = (0..=n).map(border).collect();
    let mut best = vec![f64::MAX; (n + 1) * (m + 1)];
    let mut from: Vec<(u8, u8)> = vec![(0, 0); (n + 1) * (m + 1)];
    // The price of each letter for each run, worked out once; the same letters come many times.
    let mut kinds: Vec<char> = Vec::new();
    let kind: Vec<usize> = text.iter().map(|t| kinds.iter().position(|k| *k == t.0).unwrap_or_else(|| { kinds.push(t.0); kinds.len() - 1 })).collect();
    let mut costs = vec![-1f32; n * LONGEST * kinds.len()];
    let place = |i: usize, len: usize, c: usize| (i * LONGEST + len) * kinds.len() + kind[c];
    best[0] = 0.0;
    for c in 0..=m {
        for i in 0..=n {
            let now = best[c * (n + 1) + i];
            if now == f64::MAX || (i as f64 / n as f64 - c as f64 / m as f64).abs() > 0.18 + 3.0 / m as f64 {
                continue;
            }
            let mut to = |c2: usize, i2: usize, cost: f64, how: (u8, u8)| {
                let k = c2 * (n + 1) + i2;
                if cost < best[k] {
                    (best[k], from[k]) = (cost, how);
                }
            };
            if i < n {
                to(c, i + 1, now + SKIP * 0.7, (0, 1));
            }
            if c < m {
                to(c + 1, i, now + SKIP, (1, 0));
                let (letter, space) = text[c];
                let Some(known) = forms.0.get(&letter) else { continue };
                for (len, run) in runs.get(i).map_or(&[][..], |r| r).iter().enumerate() {
                    let end = i + len + 1;
                    let k = &mut costs[place(i, len, c)];
                    if *k < 0.0 {
                        *k = known.iter().map(|f| run.unlike(f)).fold(f64::MAX, f64::min) as f32;
                    }
                    let cost = *k as f64;
                    let b = borders[end];
                    to(c + 1, end, now + cost + if space { b.1 } else { b.0 }, (1, len as u8 + 1));
                }
            }
        }
    }
    let total = best[m * (n + 1) + n];
    let (mut c, mut i, mut hits) = (m, n, Vec::new());
    while c > 0 || i > 0 {
        let (dc, di) = from[c * (n + 1) + i];
        if (dc, di) == (0, 0) {
            return (Vec::new(), f64::MAX);
        }
        (c, i) = (c - dc as usize, i - di as usize);
        if dc == 1 && di > 0 {
            hits.push(Hit { c, from: i, to: i + di as usize, cost: costs[place(i, di as usize - 1, c)] as f64 });
        }
    }
    hits.reverse();
    (hits, total / m as f64)
}

fn median(v: &mut [f64]) -> f64 {
    crate::sort::by(v, f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// A first guess at how the line lies, from its strokes alone.
fn guess(line: &Line) -> Frame {
    let (mut lean, mut down) = (0.0, 1e-6);
    let (mut tops, mut feet) = (Vec::new(), Vec::new());
    for s in &line.strokes {
        for q in s.windows(4).step_by(2) {
            let (dx, dy) = (q[2] - q[0], q[3] - q[1]);
            if dy.abs() > dx.abs() * 1.1 {
                lean += dx * -dy.signum();
                down += dy.abs();
            }
        }
        // Every turn of the pen from up to down is a top, and the other way round a foot.
        let mut way = 0.0;
        let ys: Vec<f64> = s.chunks_exact(2).map(|p| p[1]).collect();
        let (mut hi, mut lo) = (ys[0], ys[0]);
        for &y in &ys {
            (hi, lo) = (hi.max(y), lo.min(y));
            if way >= 0.0 && y < hi - 2.0 { feet.push(hi); way = -1.0; lo = y; }
            else if way <= 0.0 && y > lo + 2.0 { tops.push(lo); way = 1.0; hi = y; }
        }
        if way >= 0.0 { feet.push(hi) } else { tops.push(lo) }
    }
    let (top, foot) = (median(&mut tops), median(&mut feet));
    Frame { base: foot, slope: 0.0, x: (foot - top).max(3.0), slant: (lean / down).clamp(-0.5, 0.9) }
}

/// The same line, corrected by where the letters found should begin and end.
fn settle(f: &Frame, hits: &[Hit], text: &[(char, bool)], pieces: &[Piece], forms: &Forms) -> Frame {
    // (x and y in the frame, y where it should be)
    let mut pairs: Vec<(f64, f64, f64)> = Vec::new();
    for h in hits.iter().filter(|h| h.cost < 0.42) {
        let run = look(pieces[h.from..h.to].iter().flat_map(|p| p.ink.iter().map(Vec::as_slice)));
        let Some(form) = forms.0.get(&text[h.c].0).and_then(|k| k.iter().min_by(|a, b| run.unlike(a).total_cmp(&run.unlike(b)))) else { continue };
        let x = (run.b[0] + run.b[2]) / 2.0;
        pairs.extend([(x, run.b[1], form.b[1]), (x, run.b[3], form.b[3])]);
    }
    if pairs.len() < 6 {
        return *f;
    }
    // y = a + s·should + k·x, twice, without the worst the second time.
    let mut fit = (0.0, 1.0, 0.0);
    for round in 0..3 {
        let mut off: Vec<f64> = pairs.iter().map(|p| (p.1 - fit.0 - fit.1 * p.2 - fit.2 * p.0).abs()).collect();
        let limit = if round == 0 { f64::MAX } else { median(&mut off.clone()).max(0.03) * 2.5 };
        let (mut m, mut v) = ([[0.0; 3]; 3], [0.0; 3]);
        for (p, o) in pairs.iter().zip(off.drain(..)) {
            if o <= limit {
                let row = [1.0, p.2, p.0];
                for a in 0..3 {
                    v[a] += row[a] * p.1;
                    for b in 0..3 {
                        m[a][b] += row[a] * row[b];
                    }
                }
            }
        }
        // It keeps to a level line and the same size unless there is reason enough.
        (m[0][0], m[1][1], m[2][2]) = (m[0][0] + 0.01, m[1][1] + 0.5, m[2][2] + 40.0);
        v[1] += 0.5;
        let det = |m: &[[f64; 3]; 3]| m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
        let d = det(&m);
        if d.abs() < 1e-9 {
            return *f;
        }
        let with = |i: usize| { let mut q = m; (0..3).for_each(|r| q[r][i] = v[r]); det(&q) / d };
        fit = (with(0), with(1), with(2));
    }
    let (a, s, k) = (fit.0, fit.1.clamp(0.6, 1.6), fit.2.clamp(-0.06, 0.06));
    // In page units: the frame's y is (base + slope·X − Y)/x; the new one is (that − a − k·X/x)/s.
    Frame { base: f.base - a * f.x, slope: f.slope - k, x: f.x * s, slant: f.slant }
}

/// A letter cut from the ink.
#[derive(Clone)]
struct Sample {
    /// Its line, and its place there.
    id: (usize, usize),
    c: char,
    look: Look,
    /// Strokes in units of the height of an x; the parts of one stroke are one again.
    ink: Vec<Vec<P>>,
    /// It was joined to the letters beside it: the strokes that come in and go out.
    joins: (Option<usize>, Option<usize>),
    /// Space to the next letter of the word, when there was one.
    gap: Option<f64>,
    /// The letters at both sides are where they should be, so that this one is what the text says, whatever it looks like.
    sure: bool,
}

/// The text of a line without its spaces: each character, and whether a space follows.
fn letters(text: &str) -> Vec<(char, bool)> {
    let mut out: Vec<(char, bool)> = Vec::new();
    for c in text.chars() {
        if c.is_whitespace() {
            if let Some(l) = out.last_mut() {
                l.1 = true;
            }
        } else {
            out.push((super::SAME.chars().position(|x| x == c).and_then(|i| super::SAME_AS.chars().nth(i)).unwrap_or(c), false));
        }
    }
    out
}

struct Read {
    line: usize,
    frame: Frame,
    samples: Vec<Sample>,
    /// Space between words.
    spaces: Vec<f64>,
}

/// Reading a line: how it lies is not known, so that several guesses are tried, one at a time.
struct Reading {
    text: Vec<(char, bool)>,
    first: Frame,
    known: bool,
    /// The next one to try, and the frame that it led to.
    k: usize,
    f: Frame,
    best: Option<(f64, Frame, Vec<Hit>, Vec<Piece>)>,
}

/// Size of the letters and how far down the baseline is, beside the first guess.
const GUESSES: [(f64, f64); 6] = [(1.0, 0.0), (1.0, 0.25), (0.75, 0.0), (0.75, 0.25), (1.35, 0.0), (1.35, 0.25)];

impl Reading {
    /// `known`: how the line lies, from an earlier time.
    fn new(line: &Line, text: &str, known: Option<Frame>) -> Reading {
        let first = known.unwrap_or_else(|| guess(line));
        Reading { text: letters(text), first, known: known.is_some(), k: 0, f: first, best: None }
    }
    /// Tries the next guess, or again what the last one led to; false when that is enough.
    fn step(&mut self, line: &Line, forms: &Forms) -> bool {
        let (g, again) = (self.k / 2, self.k % 2 == 1);
        // It fits already, seen after each size.
        let fits = self.k % 4 == 0 && self.best.as_ref().is_some_and(|b| b.0 < 0.3);
        if g >= if self.known { 1 } else { GUESSES.len() } || fits || line.strokes.is_empty() {
            return false;
        }
        self.k += 1;
        if !again {
            let (size, low) = GUESSES[g];
            self.f = Frame { x: self.first.x * size, base: self.first.base - self.first.x * low, ..self.first };
        }
        let p = pieces(line, &self.f);
        let (hits, cost) = lay(&self.text, &p, forms);
        let next = settle(&self.f, &hits, &self.text, &p, forms);
        if self.best.as_ref().is_none_or(|b| cost < b.0) {
            self.best = Some((cost, self.f, hits, p));
        }
        self.f = next;
        true
    }
    fn done(self, line: &Line, forms: &Forms) -> Option<Read> {
        let (text, best) = (self.text, self.best);
        let (_, mut frame, mut hits, mut p) = best?;
        let next = settle(&frame, &hits, &text, &p, forms);
        let again = pieces(line, &next);
        let (better, cost) = lay(&text, &again, forms);
        if cost < f64::MAX && !better.is_empty() {
            (frame, hits, p) = (next, better, again);
        }
        let mut spaces = Vec::new();
        let samples = hits.iter().enumerate().map(|(i, h)| {
            let run = &p[h.from..h.to];
            let mut ink: Vec<Vec<P>> = Vec::new();
            let mut last: Option<(usize, usize)> = None; // (stroke, index in ink)
            let mut joins = (None, None);
            for q in run {
                match last {
                    Some((s, at)) if s == q.stroke && q.cut.0 && ink[at].last() == q.ink[0].first() => ink[at].extend_from_slice(&q.ink[0][1..]),
                    _ => {
                        ink.push(q.ink[0].clone());
                        last = Some((q.stroke, ink.len() - 1));
                        if q.cut.0 {
                            joins.0 = Some(ink.len() - 1);
                        }
                    }
                }
                if let Some((_, at)) = last {
                    joins.1 = q.cut.1.then_some(at);
                }
            }
            let own = ink.len();
            ink.extend(run.iter().flat_map(|q| q.ink[1..].iter().cloned()));
            debug_assert!(joins.0.is_none_or(|j| j < own));
            let look = look(ink.iter().map(Vec::as_slice));
            let next = hits.get(i + 1).filter(|n| n.from == h.to && n.c == h.c + 1).map(|n| p[n.from].x.0 - look.b[2]);
            if text[h.c].1 {
                spaces.extend(next);
            }
            let before = i.checked_sub(1).and_then(|i| hits.get(i)).filter(|b| b.to == h.from && b.c + 1 == h.c);
            let after = hits.get(i + 1).filter(|n| n.from == h.to && n.c == h.c + 1);
            let ends = (h.c == 0 && h.from == 0, h.c + 1 == text.len() && h.to == p.len());
            let sure = (ends.0 || before.is_some_and(|b| b.cost < BESIDE)) && (ends.1 || after.is_some_and(|n| n.cost < BESIDE)) && !(ends.0 && ends.1);
            Sample { id: (0, i), c: text[h.c].0, look, ink, joins, gap: next.filter(|_| !text[h.c].1), sure }
        }).collect();
        Some(Read { line: 0, frame, samples, spaces })
    }
}

// ---- the alphabet -----------------------------------------------------------------------------------------------

/// Forms kept of a letter.
const KEPT: usize = 8;
/// How unlike to the drawn alphabet a letter may be when there is only one of it.
const ALONE: f64 = 0.36;
/// The same when several of theirs are alike.
const TOGETHER: f64 = 0.5;
/// How unlike to theirs the letters beside one may be for it to be sure.
const BESIDE: f64 = 0.4;
/// So many alike, all sure, are how they make a letter, even if nobody else does.
const USUAL: usize = 3;

/// Their handwriting. [`Hand::text`] keeps it in the format of `hand.txt`, after a line with its measures.
#[derive(Default)]
pub struct Hand {
    pub(super) glyphs: BTreeMap<char, Vec<Glyph>>,
    /// Lean of the letters, space between letters and between words, in glyph units.
    pub(super) slant: f64,
    pub(super) gap: f64,
    pub(super) space: f64,
    /// Height of an x as a part of the usual height of a stroke, 0 if unknown: how large to write beside others.
    pub(super) size: f64,
}

/// Fewer points that give the same curve.
fn thin(s: &[P]) -> Vec<(f64, f64, bool)> {
    // The farthest point from the chord, again and again.
    fn go(s: &[P], keep: &mut [bool], a: usize, b: usize) {
        if b <= a + 1 {
            return;
        }
        let (p, q) = (s[a], s[b]);
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let n = crate::jsmath::hypot(dx, dy);
        let (mut far, mut at) = (0.0, a);
        for (i, r) in s.iter().enumerate().take(b).skip(a + 1) {
            let d = if n > 1e-6 { ((r.0 - p.0) * dy - (r.1 - p.1) * dx).abs() / n } else { crate::jsmath::hypot(r.0 - p.0, r.1 - p.1) };
            if d > far {
                (far, at) = (d, i);
            }
        }
        if far > 0.022 {
            keep[at] = true;
            go(s, keep, a, at);
            go(s, keep, at, b);
        }
    }
    if s.len() < 3 {
        return s.iter().map(|p| (p.0, p.1, false)).collect();
    }
    let mut keep = vec![false; s.len()];
    (keep[0], keep[s.len() - 1]) = (true, true);
    go(s, &mut keep, 0, s.len() - 1);
    let at: Vec<usize> = (0..s.len()).filter(|&i| keep[i]).collect();
    at.iter().enumerate().map(|(k, &i)| {
        // A corner turns sharply also when seen from near.
        let sharp = k > 0 && k + 1 < at.len() && {
            let (a, b) = (s[i.saturating_sub(2)], s[(i + 2).min(s.len() - 1)]);
            let (u, v) = ((s[i].0 - a.0, s[i].1 - a.1), (b.0 - s[i].0, b.1 - s[i].1));
            let n = crate::jsmath::hypot(u.0, u.1) * crate::jsmath::hypot(v.0, v.1);
            n > 1e-9 && (u.0 * v.0 + u.1 * v.1) / n < 0.1
        };
        (s[i].0, s[i].1, sharp)
    }).collect()
}

/// The tremble of a hand and of the digitiser, evened out.
fn calm(s: &[P]) -> Vec<P> {
    if s.len() < 5 {
        return s.to_vec();
    }
    let mut v = s.to_vec();
    for i in 1..s.len() - 1 {
        v[i] = ((s[i - 1].0 + 2.0 * s[i].0 + s[i + 1].0) / 4.0, (s[i - 1].1 + 2.0 * s[i].1 + s[i + 1].1) / 4.0);
    }
    v
}

/// A letter that was found: its line, what it is, from where to where, and whether it is one of the kept.
pub type Found = (usize, char, f64, f64, bool);

/// Learns the letters of `lines`, each with its text.
pub fn learn(lines: &[(Line, String)]) -> Hand { learn_with(lines).0 }

/// The same, and what was found where.
pub fn learn_with(lines: &[(Line, String)]) -> (Hand, Vec<Found>) {
    let mut l = Learner::new(lines.to_vec());
    while l.step() {}
    l.done()
}

/// Learns little by little: a step takes some milliseconds.
pub struct Learner {
    lines: Vec<(Line, String)>,
    drawn: Forms,
    forms: Forms,
    reads: Vec<Read>,
    frames: Vec<Option<Frame>>,
    at: usize,
    now: Option<Reading>,
}

impl Learner {
    pub fn new(lines: Vec<(Line, String)>) -> Learner {
        let drawn = drawn();
        Learner { forms: drawn.clone(), drawn, reads: Vec::new(), frames: vec![None; lines.len()], lines, at: 0, now: None }
    }
    /// With the letters that are known from before.
    pub fn knowing(lines: Vec<(Line, String)>, hand: &Hand) -> Learner {
        let mut l = Learner::new(lines);
        for (c, forms) in &hand.glyphs {
            l.forms.0.entry(*c).or_default().extend(forms.iter().map(|g| { let ink = ink_of(g); look(ink.iter().map(Vec::as_slice)) }));
        }
        l
    }
    /// How much is done, of 1.
    pub fn part(&self) -> f64 { self.at as f64 / (self.lines.len() * 2).max(1) as f64 }
    /// Reads a little more; false when there is nothing left. Everything is read twice: the second time what they really
    /// write counts as well.
    pub fn step(&mut self) -> bool {
        let n = self.lines.len();
        if self.at >= n * 2 {
            return false;
        }
        let i = self.at % n;
        let (line, text) = &self.lines[i];
        let Some(now) = self.now.as_mut() else {
            if self.at == n {
                for (c, own) in group(&self.reads, &self.drawn) {
                    self.forms.0.entry(c).or_default().extend(own.into_iter().map(|s| s.look));
                }
                self.reads.clear();
            }
            self.now = Some(Reading::new(line, text, self.frames[i]));
            return true;
        };
        if now.step(line, &self.forms) {
            return true;
        }
        if let Some(mut r) = self.now.take().and_then(|r| r.done(line, &self.forms)) {
            r.line = i;
            r.samples.iter_mut().for_each(|s| s.id.0 = i);
            self.frames[i] = Some(r.frame);
            self.reads.push(r);
        }
        self.at += 1;
        true
    }
    pub fn done(self) -> (Hand, Vec<Found>) {
        let mut heights: Vec<f64> = self.lines.iter().flat_map(|l| &l.0.strokes).map(|s| { let b = bounds(s); b[3] - b[1] }).filter(|h| STROKE.contains(h)).collect();
        let mut xs: Vec<f64> = self.reads.iter().map(|r| r.frame.x).collect();
        let (x, high) = (median(&mut xs), median(&mut heights));
        let mut all = finish(self.reads, &self.drawn);
        all.0.size = if x > 0.0 && high > 0.0 { (x / high).clamp(0.4, 1.4) } else { 0.0 };
        all
    }
}

fn finish(reads: Vec<Read>, drawn: &Forms) -> (Hand, Vec<Found>) {
    let mut slants: Vec<f64> = reads.iter().map(|r| r.frame.slant).collect();
    let mut gaps: Vec<f64> = reads.iter().flat_map(|r| r.samples.iter().filter(|s| s.joins.1.is_none()).filter_map(|s| s.gap)).filter(|g| *g > -0.5 && *g < 1.0).collect();
    let mut spaces: Vec<f64> = reads.iter().flat_map(|r| r.spaces.iter().copied()).filter(|g| *g > 0.2 && *g < 3.0).collect();
    let (gap, space) = (if gaps.len() > 3 { median(&mut gaps) } else { 0.17 }, if spaces.len() > 2 { median(&mut spaces) } else { 0.8 });
    let kept = group(&reads, drawn);
    let mut found = Vec::new();
    for r in &reads {
        for s in &r.samples {
            // Back to the page, at the middle height of the letter.
            let y = (s.look.b[1] + s.look.b[3]) / 2.0;
            let used = kept.get(&s.c).is_some_and(|k| k.iter().any(|o| o.id == (r.line, s.id.1)));
            found.push((r.line, s.c, (s.look.b[0] + r.frame.slant * y) * r.frame.x, (s.look.b[2] + r.frame.slant * y) * r.frame.x, used));
        }
    }
    let glyphs = kept.into_iter().map(|(c, own)| {
        (c, own.into_iter().map(|s| {
            let left = s.look.b[0];
            let strokes = s.ink.iter().map(|k| thin(&calm(&k.iter().map(|p| (p.0 - left, p.1)).collect::<Vec<_>>())).into_iter().map(|p| (p.0 * X_HEIGHT, p.1 * X_HEIGHT, p.2)).collect()).collect();
            Glyph { advance: (s.look.b[2] - left) * X_HEIGHT, strokes, joins: s.joins }
        }).collect())
    }).collect();
    (Hand { glyphs, slant: median(&mut slants), gap: gap.clamp(-0.1, 0.6) * X_HEIGHT, space: (space - gap).clamp(0.3, 1.6) * X_HEIGHT, size: 0.0 }, found)
}

/// The good examples of each letter, the most typical first.
fn group(reads: &[Read], drawn: &Forms) -> BTreeMap<char, Vec<Sample>> {
    let mut all: BTreeMap<char, Vec<&Sample>> = BTreeMap::new();
    for s in reads.iter().flat_map(|r| &r.samples) {
        all.entry(s.c).or_default().push(s);
    }
    let mut out = BTreeMap::new();
    for (c, list) in all {
        let Some(forms) = drawn.0.get(&c) else { continue };
        let plain = |s: &Sample| forms.iter().map(|f| s.look.unlike(f)).fold(f64::MAX, f64::min);
        // Another letter that it looks much more like means that the text or the cut was wrong.
        let own = |s: &Sample, d: f64| !drawn.0.iter().any(|(o, fs)| *o != c && !alike(*o, c) && fs.iter().any(|f| s.look.unlike(f) < d - 0.12));
        // A speck that the letter does not have is from something else.
        let specks = |ink: &[Vec<P>]| ink.iter().filter(|s| { let b = span(s); (b[2] - b[0]).max(b[3] - b[1]) < 0.3 }).count();
        let most = alphabet().get(&c).map_or(2, |gs| gs.iter().map(|g| specks(&ink_of(g))).max().unwrap_or(0));
        // Those that they make in a way of their own: sure ones that look like each other.
        let sure: Vec<&Sample> = list.iter().copied().filter(|s| s.sure).collect();
        let peculiar = |s: &Sample| s.sure && sure.iter().filter(|o| s.look.unlike(&o.look) < 0.27).count() >= USUAL;
        let (theirs, list): (Vec<&Sample>, Vec<&Sample>) = list.into_iter().partition(|s| peculiar(s));
        let list: Vec<(&Sample, f64)> = list.into_iter().filter(|s| specks(&s.ink) <= most).map(|s| (s, plain(s))).filter(|(s, d)| *d < TOGETHER && own(s, *d)).chain(theirs.iter().map(|s| (*s, plain(s)))).collect();
        let mut good: Vec<(&Sample, f64)> = list.iter().filter_map(|(s, d)| {
            let mut near: Vec<f64> = list.iter().filter(|o| !std::ptr::eq(o.0, *s)).map(|o| s.look.unlike(&o.0.look)).collect();
            crate::sort::by(&mut near, f64::total_cmp);
            let friends = near.iter().filter(|n| **n < 0.3).count();
            // Mean of the distance to its nearest and to the drawn form.
            let kin = near.iter().take(3).sum::<f64>() / near.len().clamp(1, 3) as f64;
            // What they do most comes first, and only then what is like the drawn one.
            let often = friends as f64 / list.len() as f64;
            (friends >= 1 || *d < ALONE).then(|| (*s, if near.is_empty() { *d } else { kin * 0.8 + d * 0.2 - often * 0.3 }))
        }).collect();
        crate::sort::by(&mut good, |a, b| a.1.total_cmp(&b.1));
        let own: Vec<Sample> = good.into_iter().take(KEPT).map(|g| g.0.clone()).collect();
        if !own.is_empty() {
            out.insert(c, own);
        }
    }
    out
}

/// Characters that only their size or place tells apart, or not even that.
fn alike(a: char, b: char) -> bool {
    a.to_lowercase().eq(b.to_lowercase()) || ["0oOº°Q", "1lI|/7ı", "2zZ", "5sS", "9gq", "6b", "uvUV", ",'’´`.", "-_−–~", "nr", "µu", "xX×", "·.•", "ce", "yYg"].iter().any(|g| g.contains(a) && g.contains(b))
}

/// Forms of a letter that are remembered.
const REMEMBERED: usize = 10;

impl Hand {
    /// Takes in what was learnt later: more forms of each letter, and its measures count as well.
    pub fn absorb(&mut self, new: Hand) {
        if self.glyphs.is_empty() {
            return *self = new;
        }
        let part = |old: f64, new: f64| old * 0.65 + new * 0.35;
        (self.slant, self.gap, self.space) = (part(self.slant, new.slant), part(self.gap, new.gap), part(self.space, new.space));
        self.size = if self.size > 0.0 && new.size > 0.0 { part(self.size, new.size) } else { self.size.max(new.size) };
        for (c, forms) in new.glyphs {
            let all = self.glyphs.entry(c).or_default();
            all.extend(forms);
            while all.len() > REMEMBERED {
                // The odd one goes, or else the oldest: how they write now counts more.
                let looks: Vec<Look> = all.iter().map(|g| { let ink = ink_of(g); look(ink.iter().map(Vec::as_slice)) }).collect();
                let odd = |i: usize| looks.iter().map(|o| looks[i].unlike(o)).sum::<f64>() / (looks.len() - 1) as f64;
                let worst = (0..looks.len()).filter(|&i| looks.iter().filter(|o| looks[i].unlike(o) < 0.3).count() < 1 + USUAL).map(|i| (i, odd(i))).fold((0, 0.3), |w, o| if o.1 > w.1 { o } else { w }).0;
                all.remove(worst);
            }
        }
    }
    pub fn lean(&self) -> f64 { self.slant }
    /// The ink of one form of a letter, in units of the height of an x: the baseline at 0, y upwards.
    pub fn ink(&self, c: char, form: usize) -> Vec<Vec<(f64, f64)>> { self.glyphs.get(&c).and_then(|g| g.get(form)).map(ink_of).unwrap_or_default() }
    /// As it is written with: see `style`.
    pub fn styled(&self) -> Hand { super::style::neat(self) }
    /// How each form of a letter looks, to compare them.
    pub fn looks(&self, c: char) -> Vec<Look> { self.glyphs.get(&c).map_or(Vec::new(), |g| g.iter().map(|g| look(ink_of(g).iter().map(Vec::as_slice))).collect()) }
    pub fn has(&self, c: char) -> bool { self.glyphs.contains_key(&c) }
    pub fn letters(&self) -> impl Iterator<Item = (char, usize)> + '_ { self.glyphs.iter().map(|(c, g)| (*c, g.len())) }
    /// Takes a form away; the last one goes with its letter.
    pub fn drop(&mut self, c: char, form: usize) {
        if let Some(g) = self.glyphs.get_mut(&c).filter(|g| form < g.len()) {
            g.remove(form);
            if g.is_empty() {
                self.glyphs.remove(&c);
            }
        }
    }
}

// ---- as text ----------------------------------------------------------------------------------------------------

impl Hand {
    /// One line with the measures, and then one for each form as in `hand.txt`; `<n` and `>n` are its joined strokes.
    pub fn text(&self) -> String {
        let r = |v: f64| crate::jsmath::round(v) as i64;
        let mut t = format!("{} {} {} {}", r(self.slant * 1000.0), r(self.gap), r(self.space), r(self.size * 1000.0));
        for (c, forms) in &self.glyphs {
            for g in forms {
                t += &format!("\n{c} {}", r(g.advance));
                for (i, s) in g.strokes.iter().enumerate() {
                    t.push(';');
                    if g.joins.0 == Some(i) { t.push('<'); }
                    if g.joins.1 == Some(i) { t.push('>'); }
                    for (n, p) in s.iter().enumerate() {
                        t += &format!("{}{},{}{}", if n > 0 { " " } else { "" }, r(p.0), r(p.1), if p.2 { "!" } else { "" });
                    }
                }
            }
        }
        t
    }
    pub fn parse(text: &str) -> Option<Hand> {
        let mut lines = text.lines();
        let mut head = lines.next()?.split(' ').map(|v| v.parse::<f64>().ok());
        let mut hand = Hand { slant: head.next()?? / 1000.0, gap: head.next()??, space: head.next()??, size: head.next().flatten().unwrap_or(0.0) / 1000.0, ..Hand::default() };
        for line in lines {
            let c = line.chars().next()?;
            let mut parts = line[c.len_utf8()..].trim_start().split(';');
            let advance = parts.next()?.parse().ok()?;
            let mut joins = (None, None);
            let mut strokes = Vec::new();
            for (i, s) in parts.enumerate() {
                let s = s.strip_prefix('<').inspect(|_| joins.0 = Some(i)).unwrap_or(s);
                let s = s.strip_prefix('>').inspect(|_| joins.1 = Some(i)).unwrap_or(s);
                strokes.push(s.split(' ').filter_map(|p| { let (x, y) = p.trim_end_matches('!').split_once(',')?; Some((x.parse().ok()?, y.parse().ok()?, p.ends_with('!'))) }).collect());
            }
            hand.glyphs.entry(c).or_default().push(Glyph { advance, strokes, joins });
        }
        Some(hand)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXTS: [&str; 10] = [
        "la derivada de la suma es", "la suma de las derivadas", "un cuerpo cae desde el tejado", "calcula el tiempo que tarda", "si no hay rozamiento",
        "la masa del bloque pequeño", "dos planos son paralelos", "cuando sus vectores normales", "son proporcionales entre", "todos los puntos medidos",
    ];

    /// The lines of a page written with the drawn alphabet, one below the other.
    fn page() -> Vec<Vec<f64>> {
        TEXTS.iter().enumerate().flat_map(|(i, t)| {
            let w = super::super::write(t, 9.0, 1e4, i as u64 * 77 + 5);
            w.strokes.into_iter().map(move |s| s.xy.chunks_exact(2).flat_map(|p| [p[0] + 40.0, p[1] + 60.0 + i as f64 * 34.0]).collect())
        }).collect()
    }

    #[test]
    fn a_page_is_cut_into_its_lines() {
        let page = page();
        let got = lines(&page.iter().map(Vec::as_slice).collect::<Vec<_>>());
        assert_eq!(got.len(), TEXTS.len(), "{:?}", got.iter().map(|l| l.bounds()).collect::<Vec<_>>());
        assert_eq!(got.iter().map(|l| l.strokes.len()).sum::<usize>(), page.len());
    }

    #[test]
    fn letters_are_learnt_kept_and_written_with() {
        let page = page();
        let all: Vec<(Line, String)> = lines(&page.iter().map(Vec::as_slice).collect::<Vec<_>>()).into_iter().zip(TEXTS.map(String::from)).collect();
        let (hand, found) = learn_with(&all);
        let common = "aeioursntldcmp".chars().filter(|c| hand.has(*c)).count();
        assert!(common >= 13, "{common}: {:?}", hand.letters().collect::<Vec<_>>());
        assert!(found.iter().filter(|f| f.4).count() > 30);
        assert!((0.5..1.2).contains(&hand.size), "{}", hand.size);
        // What is stored gives the same letters again.
        let again = Hand::parse(&hand.text()).unwrap();
        assert_eq!(again.text(), hand.text());
        assert!(hand.text().len() < 40_000);
        let plain = super::super::write("la suma", 9.0, 1e4, 3);
        super::super::wear(Some(again));
        let own = super::super::write("la suma", 9.0, 1e4, 3);
        // A character that they never wrote comes from the drawn alphabet.
        assert!(!super::super::write("Ж ∫ W", 9.0, 1e4, 3).strokes.is_empty());
        super::super::wear(None);
        assert!(!own.strokes.is_empty() && own != plain);
        assert_eq!(super::super::write("la suma", 9.0, 1e4, 3), plain);
    }

    #[test]
    fn a_letter_made_in_a_way_of_their_own_is_learnt_as_it_is() {
        // Their r is a tall hook, their e a small Greek one, and their s goes under the line.
        let g = |advance: f64, strokes: Vec<Vec<(f64, f64)>>| Glyph { advance, strokes: strokes.into_iter().map(|s| s.into_iter().map(|p| (p.0, p.1, false)).collect()).collect(), joins: (None, None) };
        let odd = [
            ('r', g(62.0, vec![vec![(0.0, 150.0), (30.0, 160.0), (58.0, 130.0), (30.0, 96.0), (6.0, 60.0), (30.0, 10.0), (62.0, 0.0)]])),
            ('e', g(58.0, vec![vec![(56.0, 86.0), (30.0, 100.0), (6.0, 80.0), (30.0, 54.0), (4.0, 28.0), (26.0, 0.0), (58.0, 14.0)]])),
            ('s', g(40.0, vec![vec![(40.0, 96.0), (12.0, 90.0), (20.0, 40.0), (24.0, -30.0), (0.0, -60.0)]])),
        ];
        let mut glyphs: BTreeMap<char, Vec<Glyph>> = alphabet().iter().map(|(c, g)| (*c, g.clone())).collect();
        for (c, o) in &odd {
            glyphs.insert(*c, vec![o.clone()]);
        }
        super::super::WORN.with(|w| *w.borrow_mut() = Some(std::rc::Rc::new(Hand { glyphs, slant: 0.1, gap: 24.0, space: 90.0, size: 1.0 })));
        let page = page();
        super::super::wear(None);
        let all: Vec<(Line, String)> = lines(&page.iter().map(Vec::as_slice).collect::<Vec<_>>()).into_iter().zip(TEXTS.map(String::from)).collect();
        let hand = learn(&all);
        let worn = hand.styled();
        for (c, o) in &odd {
            let real = look(ink_of(o).iter().map(Vec::as_slice));
            let far = |h: &Hand| { let l = h.looks(*c); l.iter().map(|l| l.unlike(&real)).sum::<f64>() / l.len().max(1) as f64 };
            assert!(hand.glyphs.get(c).is_some_and(|g| g.len() >= USUAL), "{c}: {:?}", hand.letters().collect::<Vec<_>>());
            assert!(far(&hand) < 0.3 && far(&worn) < 0.3, "{c}: learnt {} worn {} drawn {}", far(&hand), far(&worn), unlike_drawn(*c, &real));
        }
    }

    #[test]
    fn digits_are_learnt_from_sums() {
        const SUMS: [&str; 10] = ["12 + 47 = 59", "74 - 19 = 55", "3x + 2 = 17", "91 + 14 = 105", "7 + 4 = 11", "2x = 74", "x = 37", "49 - 17 = 32", "14 + 71 = 85", "19 + 27 = 46"];
        let g = |advance: f64, strokes: Vec<Vec<(f64, f64)>>| Glyph { advance, strokes: strokes.into_iter().map(|s| s.into_iter().map(|p| (p.0, p.1, true)).collect()).collect(), joins: (None, None) };
        // A 1 with a long flag, a crossed 7, an open 4, a 9 with a straight leg that begins at its top.
        let odd = [
            ('1', g(56.0, vec![vec![(0.0, 78.0), (50.0, 160.0), (50.0, 0.0)]])),
            ('7', g(80.0, vec![vec![(0.0, 160.0), (80.0, 160.0), (24.0, 0.0)], vec![(12.0, 84.0), (76.0, 84.0)]])),
            ('4', g(84.0, vec![vec![(14.0, 160.0), (0.0, 60.0), (84.0, 60.0)], vec![(58.0, 130.0), (58.0, 0.0)]])),
            ('9', g(70.0, vec![vec![(66.0, 160.0), (6.0, 150.0), (6.0, 96.0), (66.0, 90.0), (68.0, 160.0), (68.0, 0.0)]])),
        ];
        let mut glyphs: BTreeMap<char, Vec<Glyph>> = alphabet().iter().map(|(c, g)| (*c, g.clone())).collect();
        for (c, o) in &odd {
            glyphs.insert(*c, vec![o.clone()]);
        }
        super::super::WORN.with(|w| *w.borrow_mut() = Some(std::rc::Rc::new(Hand { glyphs, slant: 0.1, gap: 24.0, space: 90.0, size: 1.0 })));
        let ink: Vec<Vec<f64>> = SUMS.iter().enumerate().flat_map(|(i, t)| super::super::write(t, 9.0, 1e4, i as u64 * 31 + 7).strokes.into_iter().map(move |s| s.xy.chunks_exact(2).flat_map(|p| [p[0] + 40.0, p[1] + 60.0 + i as f64 * 40.0]).collect())).collect();
        super::super::wear(None);
        let found = lines(&ink.iter().map(Vec::as_slice).collect::<Vec<_>>());
        assert_eq!(found.len(), SUMS.len());
        let hand = learn(&found.into_iter().zip(SUMS.map(String::from)).collect::<Vec<_>>());
        let worn = hand.styled();
        for (c, o) in &odd {
            let real = look(ink_of(o).iter().map(Vec::as_slice));
            let far = |h: &Hand| { let l = h.looks(*c); l.iter().map(|l| l.unlike(&real)).sum::<f64>() / l.len().max(1) as f64 };
            assert!(hand.has(*c), "{c}: {:?}", hand.letters().collect::<Vec<_>>());
            println!("{c}: {} forms, learnt {:.2} worn {:.2} drawn {:.2}", hand.glyphs[c].len(), far(&hand), far(&worn), unlike_drawn(*c, &real));
            assert!(far(&hand) < 0.25 && far(&worn) < 0.25);
        }
    }

    #[test]
    fn a_wrong_text_teaches_nothing() {
        let page = page();
        let all: Vec<(Line, String)> = lines(&page.iter().map(Vec::as_slice).collect::<Vec<_>>()).into_iter().zip(["QWKZ XBGHF 48 KXWQ", "ZZXW 77 HKWB QXZ", "XKQW BBZ 9384 HWGF"].map(String::from)).collect();
        assert!(learn(&all).letters().map(|l| l.1).sum::<usize>() < 8);
    }

    #[test]
    fn a_form_can_be_dropped() {
        let page = page();
        let all: Vec<(Line, String)> = lines(&page.iter().map(Vec::as_slice).collect::<Vec<_>>()).into_iter().zip(TEXTS.map(String::from)).take(4).collect();
        let mut hand = learn(&all);
        let n = hand.letters().find(|l| l.0 == 'a').unwrap().1;
        (0..n).rev().for_each(|i| hand.drop('a', i));
        assert!(!hand.has('a'));
        assert!(hand.ink('e', 0).iter().all(|s| !s.is_empty()) && hand.ink('a', 0).is_empty());
    }

    #[test]
    fn odd_ink_does_no_harm() {
        assert!(lines(&[]).is_empty());
        let dot = [5.0, 5.0];
        assert!(lines(&[&dot, &dot, &dot]).is_empty());
        let l = Line { strokes: vec![vec![1.0, 1.0], vec![2.0, 2.0, 2.0, 2.0], vec![3.0, 3.0, 9.0, 3.0]] };
        learn(&[(l.clone(), "abc".into()), (l.clone(), String::new()), (Line::default(), "abc".into())]);
        assert!(Hand::parse("").is_none());
    }
}
