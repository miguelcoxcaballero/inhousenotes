//! Handwriting: turns text into pen strokes that look written by a person. The alphabet (`hand.txt`) was drawn for
//! this app as single-line skeletons, several per common letter. No two letters come out alike: each one picks a
//! skeleton, is bent by a smooth random field, and changes slightly in size, slant, height, spacing and pressure;
//! neighbouring letters are sometimes joined, and lines drift a little.
//!
//! `hand.txt`: one glyph per line, `<char> <advance>;<stroke>;…`, a stroke being `x,y` points (baseline 0, small
//! letters 100 high, y upwards) that a smooth curve passes through; `!` after a point makes it a corner.

pub mod formula;
pub mod own;
mod style;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::OnceLock;

/// Height of a small letter in glyph units.
const X_HEIGHT: f64 = 100.0;
/// Distance between baselines, in x-heights.
pub const LINE: f64 = 2.9;
/// Height of the ascenders above the baseline and depth of the descenders, in x-heights.
pub const ASCENT: f64 = 1.85;
pub const DESCENT: f64 = 0.78;

#[derive(Clone, Debug, PartialEq)]
struct Glyph {
    advance: f64,
    /// In somebody's own hand: the strokes that come from the letter before and go on to the next one.
    joins: (Option<usize>, Option<usize>),
    /// Points `(x, y, corner)` of each stroke.
    strokes: Vec<Vec<(f64, f64, bool)>>,
}

fn alphabet() -> &'static BTreeMap<char, Vec<Glyph>> {
    static ALPHABET: OnceLock<BTreeMap<char, Vec<Glyph>>> = OnceLock::new();
    ALPHABET.get_or_init(|| {
        let mut map: BTreeMap<char, Vec<Glyph>> = BTreeMap::new();
        for line in include_str!("hand.txt").lines() {
            let Some(c) = line.chars().next() else { continue };
            let mut parts = line[c.len_utf8()..].trim_start().split(';');
            let advance = parts.next().and_then(|a| a.parse().ok()).unwrap_or(X_HEIGHT);
            let point = |t: &str| {
                let (x, y) = t.trim_end_matches('!').split_once(',')?;
                Some((x.parse().ok()?, y.parse().ok()?, t.ends_with('!')))
            };
            let strokes = parts.map(|s| s.split(' ').filter_map(point).collect()).collect();
            map.entry(c).or_default().push(Glyph { advance, strokes, joins: (None, None) });
        }
        map
    })
}

thread_local! {
    static WORN: RefCell<Option<Rc<own::Hand>>> = const { RefCell::new(None) };
}

/// From now on everything is written with the letters of `hand`, made neat; those that it has not are of the drawn alphabet.
pub fn wear(hand: Option<own::Hand>) { WORN.with(|w| *w.borrow_mut() = hand.map(|h| Rc::new(style::neat(&h)))); }

/// How large they write, as a part of the usual height of their strokes, when their letters are worn.
pub fn size() -> Option<f64> { WORN.with(|w| w.borrow().as_ref().map(|h| h.size)).filter(|s| *s > 0.0) }

/// What is written with now.
struct Letters(Option<Rc<own::Hand>>);

impl Letters {
    fn now() -> Letters { Letters(WORN.with(|w| w.borrow().clone())) }
    fn own(&self, c: char) -> Option<&Vec<Glyph>> { self.0.as_ref().and_then(|h| h.glyphs.get(&c)) }
    fn get(&self, c: char) -> Option<&Vec<Glyph>> { self.own(c).or_else(|| alphabet().get(&c)) }
    /// Space between letters and between words.
    fn gap(&self) -> f64 { self.0.as_ref().map_or(GAP, |h| h.gap) }
    fn space(&self) -> f64 { self.0.as_ref().map_or(SPACE, |h| h.space) }
}

/// One pen stroke in the caller's units, with a pressure per point.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stroke {
    pub xy: Vec<f64>,
    pub p: Vec<f32>,
}

/// Written text: its strokes in writing order and the box it takes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Written {
    pub strokes: Vec<Stroke>,
    pub w: f64,
    pub h: f64,
    /// Down to the first line that it stands on.
    pub base: f64,
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    /// −1…1, small values more often.
    fn swing(&mut self) -> f64 { self.next() + self.next() - 1.0 }
}

/// Smooth noise along one axis: random values at a coarse lattice, eased between them.
struct Wave([f64; 6]);

impl Wave {
    fn new(r: &mut Rng) -> Wave { Wave(std::array::from_fn(|_| r.swing())) }
    fn at(&self, t: f64) -> f64 {
        let t = t.clamp(0.0, 4.999);
        let i = t.floor();
        let (f, i) = (t - i, i as usize);
        let e = f * f * (3.0 - 2.0 * f);
        self.0[i] + (self.0[i + 1] - self.0[i]) * e
    }
}

/// What a character is written with: a glyph, an accent above (or below) it, and a size and lift for super- and
/// subscripts.
struct Shape {
    glyph: char,
    accent: Option<char>,
    size: f64,
    lift: f64,
}

const SUPER: &str = "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁿⁱˣʸªº";
const SUPER_OF: &str = "0123456789+−=()nixyao";
const SUB: &str = "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₙₓₐₑᵢ";
const SUB_OF: &str = "0123456789+−=()nxaei";
const ACCENTED: &str = "áàâäãåéèêëẽíìîïĩóòôöõúùûüũñçýÿÁÀÂÄÃÅÉÈÊËÍÌÎÏÓÒÔÖÕÚÙÛÜÑÇÝ";
const ACCENT_OF: &str = "aaaaaaeeeeeıııııooooouuuuuncyyAAAAAAEEEEIIIIOOOOOUUUUNCY";
const ACCENT: &str = "´`^¨~o´`^¨~´`^¨~´`^¨~´`^¨~~,´¨´`^¨~o´`^¨´`^¨´`^¨~´`^¨~,´";
const SAME: &str = "’′″−‐‑…∙⋅●⟶➜⟵⇾∕⁄µ∆Σ∏ϕϵ✔√";
const SAME_AS: &str = "''\"−--.··•→→←→//μΔ∑πφε✓√";

fn shape(c: char) -> Option<Shape> {
    let of = |from: &str, to: &str| from.chars().position(|x| x == c).and_then(|i| to.chars().nth(i));
    if let Some(glyph) = of(SUPER, SUPER_OF) {
        return Some(Shape { glyph, accent: None, size: 0.6, lift: 92.0 });
    }
    if let Some(glyph) = of(SUB, SUB_OF) {
        return Some(Shape { glyph, accent: None, size: 0.6, lift: -34.0 });
    }
    let glyph = of(ACCENTED, ACCENT_OF).or_else(|| of(SAME, SAME_AS)).unwrap_or(c);
    let letters = Letters::now();
    if letters.own(c).is_some() {
        return Some(Shape { glyph: c, accent: None, size: 1.0, lift: 0.0 });
    }
    letters.get(glyph).is_some().then(|| Shape { glyph, accent: of(ACCENTED, ACCENT), size: 1.0, lift: 0.0 })
}

/// The strokes of an accent centred at `x` over a letter `top` units high.
fn accent(kind: char, x: f64, top: f64) -> Vec<Vec<(f64, f64, bool)>> {
    let y = top + 30.0;
    let at = |pts: &[(f64, f64)]| pts.iter().map(|p| (x + p.0, y + p.1, false)).collect::<Vec<_>>();
    match kind {
        '´' => vec![at(&[(14.0, 30.0), (-8.0, 0.0)])],
        '`' => vec![at(&[(-14.0, 30.0), (8.0, 0.0)])],
        '^' => vec![vec![(x - 22.0, y, false), (x, y + 26.0, true), (x + 22.0, y, false)]],
        '¨' => vec![at(&[(-18.0, 8.0), (-16.0, 12.0)]), at(&[(16.0, 9.0), (18.0, 13.0)])],
        '~' => vec![at(&[(-30.0, 4.0), (-14.0, 18.0), (8.0, 6.0), (28.0, 20.0)])],
        'o' => vec![at(&[(2.0, 28.0), (-12.0, 16.0), (0.0, 2.0), (12.0, 14.0), (0.0, 28.0)])],
        _ => vec![vec![(x, 0.0, false), (x + 9.0, -16.0, false), (x - 10.0, -32.0, false)]],
    }
}

/// The characters [`write`] can draw (others are left out).
pub fn known(c: char) -> bool { c == ' ' || c == '…' || shape(c).is_some() }

/// `x^2` and `x_1` as super- and subscripts, Markdown emphasis removed, tabs and odd spaces as spaces.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().filter(|c| *c != '`').peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') => { chars.next(); }
            '^' | '_' if chars.peek().is_some_and(|n| n.is_ascii_digit() || matches!(n, 'n' | 'x' | 'i' | '-' | '(' | '{')) => {
                let (from, to) = if c == '^' { (SUPER_OF, SUPER) } else { (SUB_OF, SUB) };
                let close = match chars.peek() { Some('(') => ')', Some('{') => '}', _ => ' ' };
                if close != ' ' { chars.next(); }
                while let Some(&n) = chars.peek() {
                    if n == close && close != ' ' { chars.next(); break; }
                    let n = if n == '-' { '−' } else { n };
                    let Some(up) = from.chars().position(|x| x == n).and_then(|i| to.chars().nth(i)) else { break };
                    out.push(up);
                    chars.next();
                    if close == ' ' && !up.is_numeric() && !matches!(up, '⁻' | '₋') { break; }
                }
            }
            '\t' | '\u{a0}' | '\u{202f}' | '\u{2009}' => out.push(' '),
            '…' => out.push_str("..."),
            c => out.push(c),
        }
    }
    out
}

fn width_of(word: &str) -> f64 {
    let (l, gap, space) = { let l = Letters::now(); let (g, s) = (l.gap(), l.space()); (l, g, s) };
    word.chars().map(|c| if c == ' ' { space } else { 0.0 } + shape(c).map_or(0.0, |s| (l.get(s.glyph).map_or(0.0, |g| g[0].advance) + gap) * s.size)).sum()
}

/// Space after a letter and between words, in glyph units.
const GAP: f64 = 17.0;
const SPACE: f64 = 62.0;

/// Breaks `text` into lines at most `max` glyph units wide (a longer word keeps a line of its own).
fn lines(text: &str, max: f64) -> Vec<String> {
    let space = Letters::now().space();
    // A formula stays on one line when it fits: its operators hold on to both neighbours.
    let binds = |w: &str| w.chars().count() <= 2 && w.chars().all(|c| "=+-−–×÷*/·≈≠≤≥<>±→⇒∈".contains(c));
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        let mut words: Vec<String> = Vec::new();
        let mut held = false;
        for word in paragraph.split(' ').filter(|w| !w.is_empty()) {
            let binding = binds(word);
            match words.last_mut() {
                Some(last) if (held || binding) && width_of(last) + 2.0 * space + width_of(word) < max * 0.8 => {
                    last.push(' ');
                    last.push_str(word);
                }
                _ => words.push(word.into()),
            }
            held = binding;
        }
        let (mut line, mut w) = (String::new(), 0.0);
        for word in &words {
            let ww = width_of(word);
            if !line.is_empty() && w + space + ww > max {
                out.push(std::mem::take(&mut line));
                w = 0.0;
            }
            if !line.is_empty() {
                line.push(' ');
                w += space;
            }
            line.push_str(word);
            w += ww;
        }
        out.push(line);
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

/// Samples of the smooth curve through `pts` (centripetal Catmull–Rom, broken at corners), about `step` apart.
fn curve(pts: &[(f64, f64, bool)], step: f64) -> Vec<f64> {
    let mut xy = Vec::new();
    let Some(first) = pts.first() else { return xy };
    xy.extend_from_slice(&[first.0, first.1]);
    let dist = |a: (f64, f64), b: (f64, f64)| ((b.0 - a.0) * (b.0 - a.0) + (b.1 - a.1) * (b.1 - a.1)).sqrt();
    for i in 0..pts.len().saturating_sub(1) {
        let (p1, p2) = ((pts[i].0, pts[i].1), (pts[i + 1].0, pts[i + 1].1));
        // Past an end or a corner the curve leaves straight.
        let p0 = if i == 0 || pts[i].2 { (2.0 * p1.0 - p2.0, 2.0 * p1.1 - p2.1) } else { (pts[i - 1].0, pts[i - 1].1) };
        let p3 = if i + 2 >= pts.len() || pts[i + 1].2 { (2.0 * p2.0 - p1.0, 2.0 * p2.1 - p1.1) } else { (pts[i + 2].0, pts[i + 2].1) };
        let (d1, d2, d3) = (dist(p0, p1).max(1e-6).sqrt(), dist(p1, p2).max(1e-6).sqrt(), dist(p2, p3).max(1e-6).sqrt());
        let tangent = |a: f64, b: f64, c: f64, da: f64, db: f64| ((b - a) / da - (c - a) / (da + db) + (c - b) / db) * d2;
        let m1 = (tangent(p0.0, p1.0, p2.0, d1, d2), tangent(p0.1, p1.1, p2.1, d1, d2));
        let m2 = (tangent(p1.0, p2.0, p3.0, d2, d3), tangent(p1.1, p2.1, p3.1, d2, d3));
        let n = (dist(p1, p2) / step).ceil().clamp(1.0, 64.0) as usize;
        for k in 1..=n {
            let t = k as f64 / n as f64;
            let (t2, t3) = (t * t, t * t * t);
            let h = |a: f64, b: f64, ma: f64, mb: f64| (2.0 * t3 - 3.0 * t2 + 1.0) * a + (t3 - 2.0 * t2 + t) * ma + (3.0 * t2 - 2.0 * t3) * b + (t3 - t2) * mb;
            xy.extend_from_slice(&[h(p1.0, p2.0, m1.0, m2.0), h(p1.1, p2.1, m1.1, m2.1)]);
        }
    }
    xy
}

/// The pressure along a stroke of `n` points: a soft start, a lighter end and a slow swell between.
fn pressure(n: usize, r: &mut Rng) -> Vec<f32> {
    if n < 5 {
        return vec![(0.72 + 0.1 * r.swing()) as f32; n]; // a dot is pressed
    }
    let (wave, base) = (Wave::new(r), 0.52 + 0.07 * r.swing());
    (0..n).map(|i| {
        let t = if n > 1 { i as f64 / (n - 1) as f64 } else { 0.5 };
        let ends = (t / 0.12).min((1.0 - t) / 0.22).min(1.0);
        (base * (0.62 + 0.38 * ends) + 0.1 * wave.at(t * 4.9)) as f32
    }).collect()
}

/// No line of a hand is quite straight, and few of its corners are sharp.
fn supple(pts: &mut Vec<(f64, f64, bool)>, r: &mut Rng) {
    for i in (1..pts.len()).rev() {
        let (a, b) = (pts[i - 1], pts[i]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let d = (dx * dx + dy * dy).sqrt();
        // Only between two ends or corners: elsewhere the curve bends already.
        if d > 45.0 && (i == 1 || a.2) && (i + 1 == pts.len() || b.2) {
            let k = (0.035 + 0.045 * r.next()) * if r.next() < 0.8 { 1.0 } else { -1.0 };
            pts.insert(i, ((a.0 + b.0) / 2.0 + dy * k, (a.1 + b.1) / 2.0 - dx * k, false));
        }
    }
    let n = pts.len();
    for p in pts.iter_mut().take(n.saturating_sub(1)).skip(1) {
        p.2 = p.2 && r.next() > 0.4;
    }
}

/// Small letters whose last stroke leaves to the right on the baseline, and those that can be entered from there.
const LEAVES: &str = "acdehikmnuı";
const ENTERS: &str = "ceijmnprsuvwxyı";

/// Writes `text` from the origin (top left of its first line) in letters `size` high (the height of an `x`), in
/// lines at most `max_w` wide. The same `seed` gives the same writing. LaTeX between `$…$` is written as a formula.
pub fn write(text: &str, size: f64, max_w: f64, seed: u64) -> Written { write_on(text, size, max_w, seed, 0.0) }

/// The same on ruled paper: every line stands `step` below the one before, or a whole number of steps when it is tall.
pub fn write_on(text: &str, size: f64, max_w: f64, seed: u64, step: f64) -> Written {
    let text = &formula::settle(text);
    if formula::has(text) { formula::write(text, size, max_w, seed, step) } else { plain(text, size, max_w, seed, if step > 0.0 { step / size } else { LINE }) }
}

pub use formula::settle;

fn plain(text: &str, size: f64, max_w: f64, seed: u64, apart: f64) -> Written {
    let r = &mut Rng(seed);
    let k = size / X_HEIGHT;
    let mut out = Written { base: ASCENT * size, ..Written::default() };
    let mut last: BTreeMap<char, usize> = BTreeMap::new();
    let letters = Letters::now();
    let (gap, space) = (letters.gap(), letters.space());
    // Real letters vary by themselves: little is added.
    let (slant, tidy_text) = (letters.0.as_ref().map_or(0.1, |h| h.slant) + 0.03 * r.swing(), tidy(text));
    // The end of the letter before, when it goes on into the next: the stroke and the lowest place for that.
    let mut tail: Option<usize> = None;
    for (row, line) in lines(&tidy_text, max_w / k).iter().enumerate() {
        let base = -(ASCENT + apart * row as f64) * X_HEIGHT + 3.0 * r.swing();
        let (drift, slope) = (Wave::new(r), 0.008 * r.swing());
        let mut x = 6.0 + 8.0 * r.next();
        // A root sign's bar covers what follows it: the bar's start, and the sign itself (or an open bracket).
        let mut root: Option<(f64, i32)> = None;
        let mut open: Option<char> = None;
        for c in line.chars().chain([' ']) {
            let depth = match c { '(' => 1, ')' => -1, _ => 0 };
            if let Some((from, d)) = root {
                let ends = (c == ' ' && d == 0) || (d == 0 && !(c.is_alphanumeric() || c == '(' || c == ',' || c == '.'));
                if ends || (d + depth == 0 && c == ')') {
                    let to = if c == ')' { x + 44.0 } else { x - 6.0 };
                    bar(&mut out, r, k, (from, to), base, slant);
                    root = None;
                } else {
                    root = Some((from, d + depth));
                }
            }
            if c == ' ' {
                x += space * (1.0 + 0.22 * r.swing());
                (open, tail) = (None, None);
                continue;
            }
            let Some(s) = shape(c) else { continue };
            let Some(forms) = letters.get(s.glyph) else { continue };
            let theirs = letters.own(s.glyph).is_some();
            let v = if theirs { 0.7 } else { 1.0 };
            // Never the same form twice running.
            let mut form = (r.next() * forms.len() as f64) as usize % forms.len();
            if forms.len() > 1 && last.get(&s.glyph) == Some(&form) {
                form = (form + 1) % forms.len();
            }
            last.insert(s.glyph, form);
            let g = &forms[form];
            let (sx, sy) = (s.size * (1.0 + 0.07 * v * r.swing()), s.size * (1.0 + 0.06 * v * r.swing()));
            let (lean, turn) = (slant + 0.045 * v * r.swing(), 0.03 * v * r.swing());
            let (wx, wy) = ([Wave::new(r), Wave::new(r)], [Wave::new(r), Wave::new(r)]);
            let y0 = base + s.lift + 5.0 * drift.at(x / 420.0 % 4.9) + slope * x + 2.0 * r.swing();
            let bend = v;
            let place = |px: f64, py: f64| {
                let (u, v) = ((px + 20.0) / 38.0, (py + 80.0) / 60.0);
                let (px, py) = (px + bend * (5.0 * wx[0].at(u) + 4.0 * wx[1].at(v)), py + bend * (5.0 * wy[0].at(u) + 4.0 * wy[1].at(v)));
                ((px + turn * -py) * sx + lean * (py * sy + s.lift), y0 + (py + turn * px) * sy)
            };
            let accents = s.accent.map(|a| {
                let top = if s.glyph.is_uppercase() { 172.0 } else { 96.0 };
                accent(a, g.advance / 2.0 + if s.glyph == 'ı' { 2.0 } else { 0.0 }, top)
            });
            // What was cut from a joined word is joined again: the thread that comes in starts where the last one ended.
            let entry = g.joins.0.and_then(|j| Some((j, g.strokes.get(j)?.first()?)));
            if let (Some(t), Some((_, p))) = (tail, entry) {
                let e = &out.strokes[t].xy;
                let ex = e[e.len() - 2] / k;
                x += (ex + 4.0 - x - place(p.0, p.1).0).clamp(-40.0, 40.0);
            }
            let place = |px: f64, py: f64| { let q = place(px, py); (x + q.0, q.1) };
            let (came, mut goes) = (tail.take(), None);
            for (i, stroke) in g.strokes.iter().chain(accents.iter().flatten()).enumerate() {
                let mut pts: Vec<(f64, f64, bool)> = stroke.iter().map(|p| { let q = place(p.0, p.1); (q.0, q.1, p.2) }).collect();
                if !theirs {
                    supple(&mut pts, r);
                }
                // Now and then the pen does not lift between two letters.
                if i == 0 && !theirs && s.size == 1.0 && ENTERS.contains(s.glyph) && open.is_some() && r.next() < 0.42 {
                    if let Some(prev) = out.strokes.iter_mut().rev().find(|p| p.xy.len() > 4) {
                        let n = prev.xy.len();
                        let (ex, ey) = (prev.xy[n - 2] / k, -prev.xy[n - 1] / k);
                        let near = pts.first().is_some_and(|p| p.0 > ex + 4.0 && p.0 - ex < 60.0 && ey < y0 + 40.0);
                        if near {
                            let (bx, by) = ((prev.xy[n - 6] / k), -prev.xy[n - 5] / k);
                            let from = (ex, ey, false);
                            let head = [(bx, by, false), from, pts[0]];
                            let link = curve(&head, 6.0);
                            let skip = curve(&head[..2], 6.0).len();
                            for q in link[skip..].chunks_exact(2) {
                                prev.xy.extend_from_slice(&[q[0] * k, -q[1] * k]);
                            }
                            pts[0].2 = true;
                            let body = curve(&pts, 1.1 / k);
                            for q in body[2..].chunks_exact(2) {
                                prev.xy.extend_from_slice(&[q[0] * k, -q[1] * k]);
                            }
                            prev.p = pressure(prev.xy.len() / 2, r);
                            continue;
                        }
                    }
                }
                if let Some(t) = came.filter(|_| entry.is_some_and(|e| e.0 == i)) {
                    if join(&mut out.strokes[t], &pts, k) {
                        out.strokes[t].p = pressure(out.strokes[t].xy.len() / 2, r);
                        goes = (g.joins.1 == Some(i)).then_some(t).or(goes);
                        continue;
                    }
                }
                let xy: Vec<f64> = curve(&pts, 1.1 / k).chunks_exact(2).flat_map(|q| [q[0] * k, -q[1] * k]).collect();
                let p = pressure(xy.len() / 2, r);
                out.strokes.push(Stroke { xy, p });
                if g.joins.1 == Some(i) {
                    goes = Some(out.strokes.len() - 1);
                }
            }
            tail = goes;
            if s.glyph == '√' {
                root = Some((x + 70.0 + slant * 180.0, 0));
            }
            open = (!theirs && g.strokes.len() == 1 && s.accent.is_none() && s.size == 1.0 && LEAVES.contains(s.glyph)).then_some(s.glyph);
            x += (g.advance + gap * (1.0 + 0.55 * v * r.swing())) * sx;
        }
        out.w = out.w.max((x - space) * k);
        out.h = (ASCENT + DESCENT + apart * row as f64) * size;
    }
    out
}

/// A stroke drawn by hand through `pts` (y downwards): `smooth` or with a corner at every point.
pub fn trace(pts: &[(f64, f64)], smooth: bool, seed: u64) -> Stroke {
    let r = &mut Rng(seed);
    let (wx, wy) = (Wave::new(r), Wave::new(r));
    let mut run = 0.0;
    let mut prev = pts.first().copied().unwrap_or_default();
    // A long straight side bows a little: a point in its middle carries the hand's sway.
    let mut full = Vec::with_capacity(pts.len() * 2);
    for (i, &(x, y)) in pts.iter().enumerate() {
        let d = ((x - prev.0) * (x - prev.0) + (y - prev.1) * (y - prev.1)).sqrt();
        let sway = |t: f64| ((d / 60.0).min(1.6) * wx.at(t), (d / 60.0).min(1.6) * wy.at(t));
        if i > 0 && !smooth && d > 24.0 {
            let s = sway((run + d / 2.0) / 90.0 % 4.9);
            full.push(((x + prev.0) / 2.0 + s.0, (y + prev.1) / 2.0 + s.1, false));
        }
        run += d;
        let s = sway(run / 90.0 % 4.9);
        full.push((x + s.0 * 0.6, y + s.1 * 0.6, !smooth));
        prev = (x, y);
    }
    let xy = curve(&full, 1.5);
    let p = pressure(xy.len() / 2, r);
    Stroke { xy, p }
}

/// A circle or an oval as a hand draws it: not quite round, its end passing its start.
pub fn oval(cx: f64, cy: f64, rx: f64, ry: f64, seed: u64) -> Stroke {
    // Sixteen steps round, from the top left and anticlockwise, and one more past the start.
    const Q: [f64; 5] = [0.0, 0.382_683, 0.707_107, 0.923_880, 1.0];
    let sin = |i: usize| match i % 16 { i @ 0..=4 => Q[i], i @ 5..=8 => Q[8 - i], i @ 9..=12 => -Q[i - 8], i => -Q[16 - i] };
    let r = &mut Rng(seed);
    let wave = Wave::new(r);
    let pts: Vec<(f64, f64)> = (0..18).map(|i| {
        let grow = 0.985 + 0.0025 * i as f64 + 0.02 * wave.at(i as f64 / 3.6);
        (cx - rx * grow * sin(2 + i), cy - ry * grow * sin(6 + i))
    }).collect();
    trace(&pts, true, seed ^ 0x51)
}

/// The bar of a root sign, from the sign's top to the end of what it covers.
/// Goes on with `s` along `pts` (in glyph units), which begin near its end: the step between them is spread over both.
fn join(s: &mut Stroke, pts: &[(f64, f64, bool)], k: f64) -> bool {
    let n = s.xy.len();
    let body = curve(pts, 1.1 / k);
    if n < 6 || body.len() < 6 {
        return false;
    }
    let (dx, dy) = (body[0] * k - s.xy[n - 2], -body[1] * k - s.xy[n - 1]);
    let far = crate::jsmath::hypot(dx, dy);
    if far > 75.0 * k {
        return false;
    }
    // Along this many points on each side, eased.
    let soft = |m: usize| ((far * 1.6 / 1.1) as usize + 3).min(m / 4).max(1);
    let (a, b) = (soft(n), soft(body.len()));
    for i in 0..a {
        let t = 1.0 - i as f64 / a as f64;
        let e = t * t * (3.0 - 2.0 * t) * 0.5;
        s.xy[n - 2 - 2 * i] += dx * e;
        s.xy[n - 1 - 2 * i] += dy * e;
    }
    for (i, q) in body.chunks_exact(2).enumerate().skip(1) {
        let t = if i < b { 1.0 - i as f64 / b as f64 } else { 0.0 };
        let e = t * t * (3.0 - 2.0 * t) * 0.5;
        s.xy.extend_from_slice(&[q[0] * k - dx * e, -q[1] * k - dy * e]);
    }
    true
}

fn bar(out: &mut Written, r: &mut Rng, k: f64, (from, to): (f64, f64), base: f64, slant: f64) {
    let y = base + 180.0;
    let pts = [(from, y, false), ((from + to) / 2.0, y + 3.0 * r.swing(), false), (to.max(from + 30.0) + slant * 60.0, y + 4.0 * r.swing(), false)];
    let xy: Vec<f64> = curve(&pts, 1.1 / k).chunks_exact(2).flat_map(|q| [q[0] * k, -q[1] * k]).collect();
    let p = pressure(xy.len() / 2, r);
    out.strokes.push(Stroke { xy, p });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_oval_goes_round() {
        for seed in 0..40 {
            let s = oval(100.0, 200.0, 40.0, 20.0, seed);
            let (mut quarters, mut worst) = ([0; 4], 0.0f64);
            for q in s.xy.chunks_exact(2) {
                let (x, y) = ((q[0] - 100.0) / 40.0, (q[1] - 200.0) / 20.0);
                quarters[(x > 0.0) as usize * 2 + (y > 0.0) as usize] += 1;
                worst = worst.max(((x * x + y * y).sqrt() - 1.0).abs());
            }
            assert!(quarters.iter().all(|n| *n > 8) && worst < 0.16, "{seed}: {quarters:?} {worst}");
        }
    }

    #[test]
    fn every_glyph_is_drawn_and_no_two_letters_are_alike() {
        for (c, forms) in alphabet() {
            for g in forms {
                assert!(g.advance > 0.0 && !g.strokes.is_empty() && g.strokes.iter().all(|s| s.len() > 1), "{c}");
            }
        }
        for c in ACCENTED.chars().chain(SUPER.chars()).chain(SUB.chars()).chain(SAME.chars()) {
            assert!(known(c), "{c}");
        }
        for (a, b) in [(SUPER, SUPER_OF), (SUB, SUB_OF), (ACCENTED, ACCENT_OF), (ACCENTED, ACCENT), (SAME, SAME_AS)] {
            assert_eq!(a.chars().count(), b.chars().count(), "{a}");
        }
        let w = write("oooo", 10.0, 1e4, 7);
        let shapes: Vec<Vec<i64>> = w.strokes.iter().map(|s| s.xy.iter().step_by(2).map(|x| ((x - s.xy[0]) * 100.0) as i64).collect()).collect();
        assert_eq!(shapes.len(), 4);
        assert!((0..4).all(|i| (0..i).all(|j| shapes[i] != shapes[j])));
        assert_eq!(write("Hola, ¿qué tal?", 9.0, 300.0, 3), write("Hola, ¿qué tal?", 9.0, 300.0, 3));
    }

    #[test]
    fn lines_wrap_and_stay_in_their_box() {
        let w = write("Restas 12 en los dos lados y despues divides entre tres", 9.0, 160.0, 5);
        let rows = (w.h / 9.0 - ASCENT - DESCENT) / LINE;
        assert!(rows > 1.5, "{rows}");
        for s in &w.strokes {
            assert_eq!(s.xy.len(), 2 * s.p.len());
            assert!(s.p.iter().all(|p| (0.05..=1.0).contains(p)));
            for q in s.xy.chunks_exact(2) {
                assert!(q[0] > -12.0 && q[0] < 185.0 && q[1] > -8.0 && q[1] < w.h + 8.0, "{q:?} {}", w.h);
            }
        }
    }

    #[test]
    fn powers_and_markdown() {
        assert_eq!(tidy("x^2 + **y**_1 = 2^(n+1) `ok` 10^-3"), "x² + y₁ = 2ⁿ⁺¹ ok 10⁻³");
        assert_eq!(lines("la solución es x = ±√12", 1250.0), ["la solución es", "x = ±√12"]);
        assert!(write("日本", 9.0, 100.0, 1).strokes.is_empty());
    }

    /// `IHN_HAND_SVG=<file> cargo test -p ihn-core hand::tests::sheet` writes a sample to look at.
    #[test]
    fn sheet() {
        let Some(path) = std::env::var_os("IHN_HAND_SVG") else { return };
        let text = std::env::var("IHN_HAND_TEXT").unwrap_or_default();
        let mut svg = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1300\" height=\"1500\"><rect width=\"1300\" height=\"1500\" fill=\"#fff\"/>");
        let mut y = 20.0;
        for (i, block) in text.split('|').enumerate() {
            let size = if i == 0 { 11.0 } else { 20.0 };
            let w = write(block, size, 1240.0, i as u64 + 1);
            for s in &w.strokes {
                for (q, p) in s.xy.windows(4).step_by(2).zip(&s.p) {
                    svg += &format!("<path d=\"M{:.2} {:.2}L{:.2} {:.2}\" stroke=\"#7f97ec\" stroke-width=\"{:.2}\" stroke-linecap=\"round\"/>", q[0] + 20.0, q[1] + y, q[2] + 20.0, q[3] + y, size * 0.15 * (0.6 + 0.8 * *p as f64));
                }
            }
            y += w.h + 18.0;
        }
        std::fs::write(path, svg + "</svg>").unwrap();
    }
}
