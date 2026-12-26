//! From an answer to pen strokes on the page: the size and tone of the writing, where it fits, and the strokes.

use super::live::{Kind, Live, Piece};
use super::ruling::{Map, Rules};
use super::talk::{Fit, Item, Tint};
use ihn_core::doc::Doc;
use ihn_core::hand;
use ihn_core::id::Id;
use ihn_core::op::{Body, Color, Tool};

/// A stroke of the companion, in page units. It lives only in memory: never an item, an operation or a save.
#[derive(Clone, Debug, Default)]
pub struct Ghost {
    /// The item of the answer it belongs to: a word group or a drawing is rubbed out whole.
    pub group: usize,
    pub xy: Vec<f64>,
    pub p: Vec<f32>,
    pub width: f64,
    /// Its own colour, in full and as it is seen before it is on paper; `None`: their pen's.
    pub color: Option<(Color, Color)>,
    /// Points already written.
    pub shown: usize,
}

/// The two colours of a stroke that the model chose one for.
pub fn both(tint: Tint) -> Option<(Color, Color)> { tint.map(|c| (Color::Hex(c), tone(&Color::Hex(c)))) }

/// The pen's colour, half way to white.
pub fn tone(pen: &Color) -> Color {
    let Color::Hex(c) = *pen else { return Color::Hex(0x8c97b8) };
    let half = |shift: u32| (((c >> shift & 0xff) + 255 + 1) / 2) << shift;
    Color::Hex(half(16) | half(8) | half(0))
}

/// The height of an `x` for writing beside the person's own: from the heights of their last strokes on the page.
pub fn letter(doc: &Doc, page: Id) -> f64 {
    let mut heights: Vec<f64> = doc.draw_list(page).strokes.iter().rev().filter(|r| is_pen(doc, r.id)).map(|r| r.bounds[3] - r.bounds[1]).filter(|h| hand::own::STROKE.contains(h)).take(60).collect();
    if heights.len() < 4 {
        return 9.0;
    }
    ihn_core::sort::by(&mut heights, f64::total_cmp);
    let middle = heights[heights.len() / 2];
    hand::size().map_or((middle * 0.62).clamp(7.5, 14.0), |own| (middle * own).clamp(6.0, 20.0))
}

fn is_pen(doc: &Doc, id: Id) -> bool { matches!(doc.live(id).map(|i| &i.body.v), Some(Body::Stroke { tool: Tool::Pen, .. })) }

/// Where they go on writing: the rest of the line of their last strokes, and the lines below it. Nothing after a drawing.
pub fn next(doc: &Doc, page: Id, w: f64, size: f64) -> Vec<[f64; 4]> {
    let mut line: Option<[f64; 4]> = None;
    for b in doc.draw_list(page).strokes.iter().rev().filter(|r| is_pen(doc, r.id)).map(|r| r.bounds).take(60) {
        line = Some(match line {
            None => b,
            Some(l) => {
                let (middle, slack) = ((b[1] + b[3]) / 2.0, size * 1.2);
                if middle < l[1] - slack || middle > l[3] + slack || b[2] < l[0] - 70.0 || b[0] > l[2] + 70.0 {
                    break;
                }
                [l[0].min(b[0]), l[1].min(b[1]), l[2].max(b[2]), l[3].max(b[3])]
            }
        });
    }
    let Some([l, t, r, b]) = line.filter(|l| l[3] - l[1] < 110.0) else { return Vec::new() };
    let high = (b - t).clamp(size * hand::LINE, 60.0);
    vec![[r, t - 3.0, w, b + 3.0], [l - 10.0, b, r.max(l + w * 0.45).min(w), b + high * 3.2]]
}

const CELL: f64 = 8.0;

/// Which parts of the page are taken, as counts summed from the top left corner.
struct Taken {
    w: usize,
    h: usize,
    cells: Vec<bool>,
    sums: Vec<u32>,
}

impl Taken {
    fn new(w: f64, h: f64) -> Taken {
        let (w, h) = ((w / CELL).ceil().max(1.0) as usize, (h / CELL).ceil().max(1.0) as usize);
        Taken { w, h, cells: vec![false; w * h], sums: vec![0; (w + 1) * (h + 1)] }
    }
    fn mark(&mut self, x: f64, y: f64) {
        let (cx, cy) = ((x / CELL).floor(), (y / CELL).floor());
        if cx >= 0.0 && cy >= 0.0 && (cx as usize) < self.w && (cy as usize) < self.h {
            self.cells[cy as usize * self.w + cx as usize] = true;
        }
    }
    fn line(&mut self, xy: &[f64]) {
        if let [x, y, ..] = *xy {
            self.mark(x, y);
        }
        for q in xy.windows(4).step_by(2) {
            let n = ((q[2] - q[0]).abs().max((q[3] - q[1]).abs()) / CELL).ceil().min(400.0);
            for i in 1..=n as usize {
                let t = i as f64 / n;
                self.mark(q[0] + (q[2] - q[0]) * t, q[1] + (q[3] - q[1]) * t);
            }
        }
    }
    fn area(&mut self, b: [f64; 4]) {
        let mut y = b[1].max(0.0);
        while y < b[3].min(self.h as f64 * CELL) {
            let mut x = b[0].max(0.0);
            while x < b[2].min(self.w as f64 * CELL) {
                self.mark(x, y);
                x += CELL;
            }
            y += CELL;
        }
    }
    fn sum(&mut self) {
        let row = self.w + 1;
        for y in 0..self.h {
            let mut line = 0;
            for x in 0..self.w {
                line += self.cells[y * self.w + x] as u32;
                self.sums[(y + 1) * row + x + 1] = self.sums[y * row + x + 1] + line;
            }
        }
    }
    /// Taken cells under the box.
    fn count(&self, x: f64, y: f64, w: f64, h: f64) -> u32 {
        let at = |v: f64, max: usize| (v / CELL).clamp(0.0, max as f64);
        let (x0, y0) = (at(x, self.w).floor() as usize, at(y, self.h).floor() as usize);
        let (x1, y1) = (at(x + w, self.w).ceil() as usize, at(y + h, self.h).ceil() as usize);
        let row = self.w + 1;
        self.sums[y1 * row + x1] + self.sums[y0 * row + x0] - self.sums[y0 * row + x1] - self.sums[y1 * row + x0]
    }
}

/// The nearest place to `(x, y)` where a `w` × `h` block covers nothing, or covers least: its corner and the cost.
/// `area`: the part of the page to write in.
/// `next`: where they go on writing, which is better than on ink and worse than any other place.
/// `mark`: what it is about; the arrow from there should cross nothing either.
/// `after`: what a place costs because of the text before.
struct Want<'a> {
    taken: &'a Taken,
    next: &'a Taken,
    area: [f64; 4],
    mark: Option<(f64, f64)>,
    seen: Option<[f64; 4]>,
    on: &'a dyn Fn(f64) -> f64,
    after: &'a dyn Fn(f64, f64) -> f64,
}

/// How much of a box is off the screen.
fn off(seen: Option<[f64; 4]>, (x, y): (f64, f64), (w, h): (f64, f64)) -> f64 {
    seen.map_or(0.0, |s| (s[0] - x).max(0.0).min(w) + (x + w - s[2]).max(0.0).min(w) + (s[1] - y).max(0.0).min(h) + (y + h - s[3]).max(0.0).min(h))
}

fn place(&Want { taken, next, area, mark, seen, on, after }: &Want, (x, y): (f64, f64), (w, h): (f64, f64)) -> (f64, f64, f64) {
    let clamp = |x: f64, y: f64| (x.min(area[2] - w).max(area[0]), y.min(area[3] - h).max(area[1]));
    // What is meant to stand elsewhere on the page does.
    let seen = seen.filter(|s| (s[0]..s[2]).contains(&x) && (s[1]..s[3]).contains(&y));
    let (x, y) = clamp(x, y);
    let mut best = (x, on(y), f64::INFINITY);
    let steps = |from: f64, to: f64| (from / CELL).floor() as i32..=(to / CELL).ceil().max(0.0) as i32;
    for dy in steps(area[1] - y, area[3] - h - y) {
        for dx in steps(area[0] - x, area[2] - w - x) {
            let (px, py) = clamp(x + dx as f64 * CELL, y + dy as f64 * CELL);
            let py = on(py);
            if py + h > area[3] + 6.0 && dy != 0 {
                continue;
            }
            let (ox, oy) = (px - x, py - y);
            // Going up or left reads worse than going down or right.
            let far = ox.abs() * if ox < 0.0 { 1.3 } else { 1.0 } + oy.abs() * if oy < 0.0 { 1.8 } else { 1.0 };
            if far >= best.2 {
                continue;
            }
            let mut cost = far + after(px, py) + off(seen, (px, py), (w, h)) * 3.0 + taken.count(px, py, w, h) as f64 * 60.0 + next.count(px, py, w, h) as f64 * 15.0;
            if let Some(m) = mark.filter(|_| cost < best.2) {
                let (tx, ty) = (m.0.clamp(px, px + w), m.1.clamp(py, py + h));
                let steps = ((tx - m.0).abs().max((ty - m.1).abs()) / CELL).ceil().clamp(1.0, 80.0);
                cost += (0..steps as i32).map(|i| i as f64 / steps).map(|k| taken.count(m.0 + (tx - m.0) * k, m.1 + (ty - m.1) * k, 0.5, 0.5)).sum::<u32>() as f64 * 14.0;
            }
            if cost < best.2 {
                best = (px, py, cost);
            }
        }
    }
    best
}

/// How a text is written on the rules around `(x, y)`: them, the size and the distance between its lines.
fn ruled(paper: &Paper, at: (f64, f64), w: f64) -> Option<(Rules, f64, f64)> { lined(paper.map?, paper.size, at, w) }

pub fn lined(map: &Map, size: f64, (x, y): (f64, f64), w: f64) -> Option<(Rules, f64, f64)> {
    // Where there is ink or a picture over them, as on the rest of the page.
    let r = map.rules([x - 10.0, y - 90.0, x + w.max(160.0), y + 230.0], false).or_else(|| map.rules([0.0, 0.0, 1e4, 1e4], false))?;
    // As many rules as their writing takes; a little smaller rather than leave half of them empty.
    let natural = size * hand::LINE;
    let step = r.step * ihn_core::jsmath::round(natural / r.step).max(1.0);
    let step = if step < size * 1.75 { step + r.step } else { step };
    Some((r, size.min(step / 2.3), step))
}

impl Paper<'_> {
    /// The part of the page to write in: inside its frame, or its margins.
    fn area(&self) -> [f64; 4] {
        let edge = if self.doc.is_some() { 20.0 } else { 10.0 };
        self.map.and_then(|m| m.print().1).filter(|_| !self.draft).unwrap_or([edge, edge, self.w - edge, self.h - edge])
    }

    /// What is taken on it, and where they go on writing.
    fn taken(&self) -> (Taken, Taken) {
        let (mut taken, mut next) = (Taken::new(self.w, self.h), Taken::new(self.w, self.h));
        if let Some((doc, page)) = self.doc {
            for b in if self.draft { Vec::new() } else { self::next(doc, page, self.w, self.size) } {
                next.area(b);
            }
            next.sum();
            let list = doc.draw_list(page);
            for r in list.strokes {
                if let Some(Body::Stroke { xy, tool, .. }) = doc.live(r.id).map(|i| &i.body.v) {
                    if *tool != Tool::LegacyEraseArea {
                        taken.line(xy);
                    }
                }
            }
            for r in list.images {
                taken.area(r.bounds);
            }
        }
        if let Some(m) = self.map {
            m.print().0.iter().for_each(|b| taken.area(*b));
        }
        (taken, next)
    }
}

/// The largest empty parts of the page, those on the screen (`seen`) first, for the model to write in.
pub fn empty(paper: &Paper, seen: [f64; 4]) -> Vec<[f64; 4]> {
    let ([l, t, r, b], (mut taken, next)) = (paper.area(), paper.taken());
    taken.cells.iter_mut().zip(&next.cells).for_each(|(a, b)| *a |= b);
    let mut out = Vec::new();
    for area in [[l.max(seen[0]), t.max(seen[1]), r.min(seen[2]), b.min(seen[3])], [l, t, r, b]] {
        while out.len() < 3 {
            let Some(b) = largest(&taken, area) else { break };
            taken.area(b);
            out.push(b);
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

/// The largest rectangle of `area` with nothing in it, if a few words go in.
fn largest(taken: &Taken, area: [f64; 4]) -> Option<[f64; 4]> {
    let (x0, y0) = ((area[0] / CELL).ceil().max(0.0) as usize, (area[1] / CELL).ceil().max(0.0) as usize);
    let (x1, y1) = (((area[2] / CELL).floor().max(0.0) as usize).min(taken.w), ((area[3] / CELL).floor().max(0.0) as usize).min(taken.h));
    let (mut high, mut best) = (vec![0usize; taken.w], (0, [0usize; 4]));
    for y in y0..y1 {
        for x in x0..x1 {
            high[x] = if taken.cells[y * taken.w + x] { 0 } else { high[x] + 1 };
        }
        for x in x0..x1 {
            let mut low = high[x];
            for from in (x0..=x).rev() {
                low = low.min(high[from]);
                if low < 4 {
                    break;
                }
                let wide = x + 1 - from;
                if wide >= 14 && wide * low > best.0 {
                    best = (wide * low, [from, y + 1 - low, x + 1, y + 1]);
                }
            }
        }
    }
    (best.0 > 0).then(|| best.1.map(|v| v as f64 * CELL))
}

/// Where an answer is written.
pub struct Paper<'a> {
    /// The page of the notebook whose ink it keeps clear of.
    pub doc: Option<(&'a Doc, Id)>,
    pub w: f64,
    pub h: f64,
    /// Height of an `x` and width of the pen.
    pub size: f64,
    pub pen: f64,
    pub seed: u64,
    /// For the document itself: it may go where they write.
    pub draft: bool,
    /// The model saw how it looks and chose these places: nothing is moved off other ink.
    pub exact: bool,
    /// What is there already of the same answer: its first items, their strokes and the boxes of its parts.
    pub from: usize,
    /// The number of its first item among all that is there.
    pub base: usize,
    pub kept: (&'a [Ghost], Vec<[f64; 4]>),
    /// The part of it on their screen, where an answer is best.
    pub seen: Option<[f64; 4]>,
    /// What is printed on it.
    pub map: Option<&'a Map>,
}

/// The box of the strokes that are mostly inside `r`, or of the nearest one if it missed them by a little.
fn within(doc: &Doc, page: Id, r: [f64; 4]) -> Option<[f64; 4]> {
    const MISS: f64 = 24.0;
    let share = |lo: f64, hi: f64, from: f64, to: f64| (hi.min(to) - lo.max(from)).max(0.0) / (hi - lo);
    let apart = |lo: f64, hi: f64, from: f64, to: f64| (from - hi).max(lo - to).max(0.0);
    let (mut all, mut near): (Option<[f64; 4]>, (f64, Option<[f64; 4]>)) = (None, (MISS, None));
    for b in doc.draw_list(page).strokes.iter().filter(|s| is_pen(doc, s.id)).map(|s| s.bounds) {
        if share(b[0] - 1.0, b[2] + 1.0, r[0], r[2]) * share(b[1] - 1.0, b[3] + 1.0, r[1], r[3]) >= 0.5 {
            all = Some(all.map_or(b, |a| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]));
        }
        let d = apart(b[0], b[2], r[0], r[2]) + apart(b[1], b[3], r[1], r[3]);
        if d < near.0 {
            near = (d, Some(b));
        }
    }
    // What it touched and is far larger than the box, such as a long line, is not what it meant.
    all.or(near.1.filter(|b| b[2] - b[0] < 3.0 * (r[2] - r[0]) + 20.0 && b[3] - b[1] < 3.0 * (r[3] - r[1]) + 20.0))
}

/// The distance between lines where there is little room: as near to each other as they can be without touching.
fn near(size: f64, rule: f64) -> f64 { (size * 2.35 / rule).ceil().max(1.0) * rule }

/// How far the last line of a text reaches over the next one, with lines at `step`.
fn tight(size: f64, step: f64) -> f64 { if step > 0.0 { ((hand::ASCENT + hand::DESCENT) * size - step).max(0.0) } else { 0.0 } }

/// What a text takes: its box, whose last bit is the air above the next line.
fn under(b: [f64; 4]) -> [f64; 4] { [b[0], b[1], b[2], (b[3] - CELL - 6.0).max(b[1] + 1.0)] }

/// A text of the answer that is there: where it was wanted, its box and how much smaller than usual it is.
struct Last {
    want: (f64, f64),
    b: [f64; 4],
    small: f64,
    /// The width it had.
    room: f64,
}

/// The strokes of an answer whose coordinates are page units, and its parts that react to touch.
pub fn compose(paper: &Paper, items: &[Item]) -> (Vec<Ghost>, Vec<Piece>) {
    let (ghosts, pieces, ..) = compose_at(paper, items);
    (ghosts, pieces)
}

/// Also tells the corner that each text was given, and whether one found no room after the one before.
pub fn compose_at(paper: &Paper, items: &[Item]) -> (Vec<Ghost>, Vec<Piece>, Vec<(f64, f64)>, bool) {
    let mut crowded = false;
    let mut spots = Vec::new();
    let ((mut taken, next), area) = (paper.taken(), paper.area());
    let words = |g: usize| g >= paper.base && matches!(items.get(g - paper.base), Some(Item::Text { .. }));
    paper.kept.0.iter().filter(|g| !words(g.group)).for_each(|g| taken.line(&g.xy));
    paper.kept.1.iter().for_each(|b| taken.area(*b));
    let free = Taken::new(paper.w, paper.h);
    let mut out: Vec<Ghost> = Vec::new();
    let mut pieces: Vec<Piece> = Vec::new();
    let limit = |v: f64, max: f64| v.clamp(2.0, (max - 2.0).max(2.0));
    let drawn = items.iter().any(|i| matches!(i, Item::Path { .. } | Item::Circle(..) | Item::Live(_)));
    // A mark on their writing may have words that lead to it; those stand by themselves.
    let mark = |i: usize| match items.get(i + 1) { Some(Item::Link(r, _)) => Some(((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0)), _ => None };
    let pointed = |i: usize| i > 0 && matches!(&items[i - 1], Item::Path { head: true, .. });
    let label = |i: usize, text: &str| drawn && mark(i).is_none() && text.chars().count() < 14;
    // The text before, where it was wanted and where it is: those of an answer are one column in their order, and
    // nothing goes between their lines.
    let mut last: Option<Last> = None;
    for (i, item) in items.iter().enumerate().take(paper.from) {
        let Item::Text { text, x, y, .. } = item else { continue };
        let mut own = paper.kept.0.iter().filter(|g| g.group == paper.base + i).peekable();
        let Some(pen) = own.peek().map(|g| g.width) else { continue };
        let b = bounds(&own.cloned().collect::<Vec<_>>());
        let small = pen / paper.pen;
        // The strokes end at the feet of the letters or at what hangs below them; the box is the whole last line.
        let size = paper.size * small;
        let bottom = match paper.map.and_then(|m| m.rules([b[0], b[3] - 90.0, b[2].max(b[0] + 160.0), b[3] + 90.0], false)) {
            Some(r) => { let near = r.near(b[3] - 2.0); near - if near > b[3] { r.step } else { 0.0 } + hand::DESCENT * size - if small < 0.99 { tight(size, self::near(size, r.step)) } else { 0.0 } }
            None => b[3] - 4.0 + 0.4 * size,
        };
        let b = [b[0] + 4.0, b[1] + 4.0, b[2] - 4.0, bottom.max(b[3] - 4.0)];
        taken.area(under(b));
        if mark(i).is_none() && !pointed(i) && !label(i, text) {
            last = Some(Last { want: (*x, *y), b, small, room: f64::INFINITY });
        }
    }
    for (i, item) in items.iter().enumerate().skip(paper.from) {
        let group = paper.base + i;
        let seed = paper.seed.wrapping_add(i as u64 * 7919);
        let piece = |kind: Kind, area: [f64; 4]| Piece { group, kind, area, size: paper.size, pen: paper.pen, seed, left: 0.0 };
        let color = both(match item {
            Item::Text { tint, .. } | Item::Path { tint, .. } | Item::Circle(_, tint) | Item::Around(_, tint) | Item::Under(_, tint) | Item::Link(_, tint) | Item::Cover { tint, .. } => *tint,
            Item::Live(l) => l.tint,
        });
        let mut push = |s: hand::Stroke| {
            if s.xy.len() >= 4 {
                out.push(Ghost { group, xy: s.xy, p: s.p, width: paper.pen, color: color.clone(), shown: 0 });
            }
        };
        match item {
            Item::Text { text, x, y, fit: Some(f), .. } if !(f.step == 0.0 && f.w > 110.0 && flows(paper, text, (*x, *y), f)) => {
                spots.push((*x, *y));
                let (strokes, width) = fitted(text, (*x, *y), f, paper, seed);
                for s in strokes {
                    taken.line(&s.xy);
                    out.push(Ghost { group, xy: s.xy, p: s.p, width, color: color.clone(), shown: 0 });
                }
            }
            Item::Text { text, x, y, fit, .. } => {
                taken.sum();
                let (x0, y0) = (*x, *y);
                let exact = paper.exact || fit.is_some();
                let (mark, label, pointed) = (mark(i), label(i, text), pointed(i));
                let alone = mark.is_some() || label || pointed;
                // In a drawing a text can be meant to stand above the one before.
                let before = last.as_ref().filter(|l| !alone && !exact && !(drawn && y0 < l.want.1 - 2.0));
                let (mut x, mut y) = (limit(x0, paper.w), limit(y0, paper.h));
                if let Some(l) = before {
                    // The answer moves as a whole.
                    (x, y) = (x + l.b[0] - l.want.0, y + l.b[1] - l.want.1);
                    if (x - l.b[0]).abs() < 60.0 {
                        x = l.b[0];
                    }
                    if x < l.b[2] {
                        y = y.max(l.b[3]);
                    }
                }
                if !exact {
                    (x, y) = (x.min(area[2] - 40.0).max(area[0]), y.min(area[3] - 10.0).max(area[1]));
                }
                let room = fit.map_or((area[2] - x).max((area[2] - area[0]).min(170.0)), |f| f.w).min(before.map_or(f64::INFINITY, |l| l.room));
                let after = |px: f64, py: f64| before.map_or(0.0, |l| (px - x).abs() * 2.0 + if py < l.b[3] - 6.0 && px < l.b[2] + 8.0 { 600.0 } else { 0.0 });
                let mut best: Option<(hand::Written, (f64, f64, f64), f64)> = None;
                let mut tighter = 0.0;
                // What is still to come of the answer stands below the first of its texts.
                let rest: Vec<&str> = if last.is_some() || alone || exact || drawn { Vec::new() } else {
                    items.iter().enumerate().skip(i + 1).filter(|(j, _)| !matches!(items.get(j + 1), Some(Item::Link(..)))).filter_map(|(_, t)| if let Item::Text { text, fit: None, .. } = t { Some(text.as_str()) } else { None }).collect()
                };
                let (mut free_there, mut wide) = (false, room);
                // Smaller only when there is no room, and then the rest of the answer too.
                for small in [1.0, 0.85, 0.7] {
                    if before.is_some_and(|l| small > l.small + 0.02) && small > 0.7 {
                        continue;
                    }
                    if best.is_some() && (exact || label || free_there) {
                        break;
                    }
                    let rules = paper.map.filter(|_| !label).and_then(|m| lined(m, paper.size * small, (x, y), room)).map(|(r, size, step)| {
                        let step = if small < 1.0 { step.min(near(size, r.step)) } else { step };
                        (r, size, step)
                    });
                    let (size, step) = rules.map_or((paper.size * small, 0.0), |r| (r.1, r.2));
                    for share in [1.0, 0.7, 0.45] {
                        let max = room * share;
                        if best.as_ref().is_some_and(|b| b.2 == small && b.0.w <= max || b.1 .2 < 12.0) || (share < 1.0 && max < 110.0) {
                            continue;
                        }
                        let written = hand::write_on(text, size, max, seed, step);
                        // It stands a hair over the rule.
                        let on = |y: f64| rules.map_or(y, |r| r.0.near(y + written.base) - 0.8 - written.base);
                        let want = Want { taken: &taken, next: if pointed { &free } else { &next }, area, mark, seen: paper.seen, on: &on, after: &after };
                        let block = rest.iter().map(|t| hand::write_on(t, size, max, seed, step)).fold((written.w, written.h), |b, r| (b.0.max(r.w), b.1 + rules.map_or(r.h, |u| ((r.h - tight(size, step)) / u.0.step - 0.1).ceil().max(1.0) * u.0.step)));
                        // A narrower block costs its extra lines.
                        let at = if exact { (x.min(paper.w - written.w - 4.0).max(4.0), on(y.min(paper.h - written.h - 4.0).max(4.0)), 0.0) } else { place(&want, (x, y), block) };
                        let cost = at.2 + (1.0 - share) * 40.0 + (1.0 - small) * 200.0;
                        if best.as_ref().is_none_or(|b| cost < b.1 .2) {
                            free_there = taken.count(at.0, at.1, block.0, block.1) + if pointed { 0 } else { next.count(at.0, at.1, block.0, block.1) } == 0 && after(at.0, at.1) < 600.0 && (before.is_some() || off(paper.seen, (at.0, at.1), block) < 12.0);
                            wide = max;
                            tighter = tight(size, step);
                            best = Some((written, (at.0, at.1, cost), small));
                        }
                    }
                }
                let Some((written, (px, mut py, _), small)) = best else { continue };
                if let Some(r) = paper.map.filter(|_| !label).and_then(|m| m.rules([px - 10.0, py - 60.0, px + written.w.max(160.0), py + written.h + 90.0], false)) {
                    // Seen from where it went, which may be far from where it was looked at first.
                    py = r.near(py + written.base) - 0.8 - written.base;
                }
                // Far from the one before counts as no room too.
                crowded |= before.is_some_and(|l| !free_there || small + 0.02 < l.small || (px - x).abs() > 60.0 || py - y > 2.2 * hand::LINE * paper.size);
                let b = [px, py, px + written.w, py + written.h - tighter];
                spots.push((px, py));
                for mut s in written.strokes.into_iter().filter(|s| s.xy.len() >= 4) {
                    for q in s.xy.chunks_exact_mut(2) {
                        q[0] += px;
                        q[1] += py;
                    }
                    if label {
                        taken.line(&s.xy);
                    }
                    out.push(Ghost { group, xy: s.xy, p: s.p, width: paper.pen * small, color: color.clone(), shown: 0 });
                }
                if !label {
                    taken.area(under(b));
                }
                if !alone {
                    last = Some(Last { want: (x0, y0), b, small, room: wide });
                }
            }
            Item::Path { points, smooth, head, .. } => {
                let points: Vec<(f64, f64)> = points.iter().map(|p| (limit(p.0, paper.w), limit(p.1, paper.h))).collect();
                shaft(&points, *smooth, *head, paper.size, seed).into_iter().for_each(push);
            }
            Item::Live(live) => {
                let mut l: Live = live.clone();
                let rows = l.size().1 - l.h;
                let k = (l.w.min(area[2] - area[0]).max(170.0) / l.w).min((paper.h - 24.0 - rows) / l.h);
                (l.w, l.h) = (l.w * k, (l.h * k).max(90.0));
                l.measure(paper.size);
                taken.sum();
                let (w, h) = l.size();
                let at = place(&Want { taken: &taken, next: &next, area, mark: None, seen: paper.seen, on: &|y| y, after: &|_, _| 0.0 }, (limit(l.x, paper.w), limit(l.y, paper.h)), (w, h));
                (l.x, l.y) = (at.0, at.1);
                let area = [l.x, l.y, l.x + w, l.y + h];
                taken.area(area);
                let p = piece(Kind::Live(l), area);
                out.extend(p.strokes());
                pieces.push(p);
            }
            Item::Cover { label, text, x, y, .. } => {
                let (x, y) = (limit(*x, paper.w), limit(*y, paper.h));
                let room = (area[2] - x).max((area[2] - area[0]).min(200.0));
                let (under, over) = (hand::write(text, paper.size, room - 12.0, seed), hand::write(label, paper.size, room - 24.0, seed ^ 11));
                let (bw, bh) = (over.w + 18.0, over.h + 6.0);
                taken.sum();
                let at = place(&Want { taken: &taken, next: &next, area, mark: None, seen: paper.seen, on: &|y| y, after: &|_, _| 0.0 }, (x, y), (under.w.max(bw), under.h.max(bh)));
                let move_to = |written: hand::Written, dx: f64, dy: f64| -> Vec<Ghost> {
                    written.strokes.into_iter().filter(|s| s.xy.len() >= 4).map(|mut s| {
                        for q in s.xy.chunks_exact_mut(2) {
                            q[0] += dx;
                            q[1] += dy;
                        }
                        Ghost { group, xy: s.xy, p: s.p, width: paper.pen, color: color.clone(), shown: 0 }
                    }).collect()
                };
                taken.area([at.0, at.1, at.0 + under.w.max(bw), at.1 + under.h.max(bh)]);
                let (x0, y0, x1, y1) = (at.0 + 1.0, at.1 + 1.0, at.0 + bw, at.1 + bh);
                push(hand::trace(&[(x0 + 6.0, y0), (x1 - 6.0, y0), (x1, y0 + 6.0), (x1, y1 - 6.0), (x1 - 6.0, y1), (x0 + 6.0, y1), (x0, y1 - 6.0), (x0, y0 + 6.0), (x0 + 6.0, y0)], false, seed ^ 7));
                out.extend(move_to(over, at.0 + 9.0, at.1 + 3.0));
                pieces.push(piece(Kind::Cover(move_to(under, at.0, at.1)), [x0, y0, x1, y1]));
            }
            Item::Around(r, _) => {
                let [l, t, r, b] = paper.doc.and_then(|(doc, page)| within(doc, page, *r)).unwrap_or(*r);
                let room = paper.size * 0.55;
                let ring = hand::oval(limit((l + r) / 2.0, paper.w), limit((t + b) / 2.0, paper.h), ((r - l) * 0.58 + room).min(paper.w / 2.0), ((b - t) * 0.58 + room).min(paper.h / 2.0), seed);
                taken.line(&ring.xy);
                push(ring);
            }
            Item::Under(r, _) => {
                let [l, _, r, b] = paper.doc.and_then(|(doc, page)| within(doc, page, *r)).unwrap_or(*r);
                let (l, r, y) = (limit(l - 2.0, paper.w), limit(r + 2.0, paper.w), limit(b + paper.size * 0.4, paper.h));
                let line = hand::trace(&[(l, y), ((l + r) / 2.0, y + 0.8), (r, y - 0.6)], true, seed);
                taken.line(&line.xy);
                push(line);
            }
            Item::Link(r, _) => {
                // The arrow is drawn before the words it leads to.
                let mut first = out.len();
                while first > 0 && out[first - 1].group + 1 == group {
                    first -= 1;
                }
                let words = if first < out.len() { bounds(&out[first..]) } else { bounds(&paper.kept.0.iter().filter(|g| g.group + 1 == group).cloned().collect::<Vec<_>>()) };
                let b = paper.doc.and_then(|(doc, page)| within(doc, page, *r)).unwrap_or(*r);
                let ring = !matches!(i.checked_sub(2).and_then(|k| items.get(k)), Some(Item::Under(..)));
                taken.sum();
                if let Some(points) = leads(&taken, b, words, ring, paper.size) {
                    let lines: Vec<Ghost> = shaft(&points, true, true, paper.size, seed).into_iter().filter(|s| s.xy.len() >= 4).map(|s| Ghost { group, xy: s.xy, p: s.p, width: paper.pen, color: color.clone(), shown: 0 }).collect();
                    lines.iter().for_each(|g| taken.line(&g.xy));
                    out.splice(first..first, lines);
                }
            }
            Item::Circle([x, y, a, b], _) => push(hand::oval(limit(*x, paper.w), limit(*y, paper.h), a.min(paper.w / 2.0), b.min(paper.h / 2.0), seed)),
        }
    }
    (out, pieces, spots, crowded)
}

/// A line through the points, with a head at its end or not.
fn shaft(points: &[(f64, f64)], smooth: bool, head: bool, size: f64, seed: u64) -> Vec<hand::Stroke> {
    let line = hand::trace(points, smooth, seed);
    let n = line.xy.len();
    let tip = (line.xy.get(n.wrapping_sub(2)).copied().unwrap_or(0.0), line.xy.get(n.wrapping_sub(1)).copied().unwrap_or(0.0));
    // The direction over the last few units of the shaft.
    let from = line.xy.chunks_exact(2).rev().map(|q| (tip.0 - q[0], tip.1 - q[1])).find(|d| (d.0 * d.0 + d.1 * d.1).sqrt() > 9.0);
    let mut out = vec![line];
    if let (true, Some((dx, dy))) = (head, from) {
        let k = size * 1.05 / (dx * dx + dy * dy).sqrt();
        let (dx, dy) = (dx * k, dy * k);
        let (a, b) = ((tip.0 - dx * 0.85 - dy * 0.55, tip.1 - dy * 0.85 + dx * 0.55), (tip.0 - dx * 0.85 + dy * 0.55, tip.1 - dy * 0.85 - dx * 0.55));
        out.push(hand::trace(&[a, tip, b], false, seed ^ 3));
    }
    out
}

/// The way of an arrow from what is marked on the page (`ring`: with a circle round it) to the words about it, bent
/// away from other ink. `None`: they are side by side.
fn leads(taken: &Taken, mark: [f64; 4], words: [f64; 4], ring: bool, size: f64) -> Option<Vec<(f64, f64)>> {
    let (cx, cy) = ((mark[0] + mark[2]) / 2.0, (mark[1] + mark[3]) / 2.0);
    let near = |v: f64, lo: f64, hi: f64| { let edge = 14.0f64.min((hi - lo) / 2.0); v.clamp(lo + edge, hi - edge) };
    let (tx, ty) = (near(cx, words[0], words[2]), near(cy, words[1], words[3]));
    // Out of the mark, towards the words.
    let (dx, dy) = (tx - cx, ty - cy);
    let far = ihn_core::jsmath::hypot(dx, dy);
    if far.is_nan() || far < 1.0 {
        return None;
    }
    let (rx, ry) = ((mark[2] - mark[0]) * 0.58 + size * 0.55, (mark[3] - mark[1]) * 0.58 + size * 0.55);
    let out = if ring { 1.0 / ihn_core::jsmath::hypot(dx / rx, dy / ry) } else { (rx / dx.abs()).min((ry + size * 0.3) / dy.abs()) };
    let from = (cx + dx * out, cy + dy * out);
    // To the edge of the words, with a little air.
    let air = size * 0.45;
    let edge = [words[0] - air, words[1] - air, words[2] + air, words[3] + air];
    let enters = |lo: f64, hi: f64, p: f64, d: f64| if d.abs() < 1e-6 { f64::NEG_INFINITY } else { ((lo - p) / d).min((hi - p) / d) };
    let into = enters(edge[0], edge[2], from.0, dx).max(enters(edge[1], edge[3], from.1, dy));
    let to = (from.0 + dx * into, from.1 + dy * into);
    let long = into * far;
    if !into.is_finite() || long < size * 1.3 {
        return None;
    }
    let (nx, ny) = (-dy / far, dx / far);
    let bent = |k: f64| {
        let m = (from.0 + (to.0 - from.0) / 2.0 + nx * long * k, from.1 + (to.1 - from.1) / 2.0 + ny * long * k);
        vec![from, m, to]
    };
    let cost = |k: f64| {
        let p = bent(k);
        let at = |t: f64| { let (a, b, c) = ((1.0 - t) * (1.0 - 2.0 * t), 4.0 * t * (1.0 - t), t * (2.0 * t - 1.0)); (p[0].0 * a + p[1].0 * b + p[2].0 * c, p[0].1 * a + p[1].1 * b + p[2].1 * c) };
        (2..=22).map(|i| at(i as f64 / 24.0)).map(|q| taken.count(q.0 - 2.0, q.1 - 2.0, 4.0, 4.0) as f64).sum::<f64>() + k.abs() * 3.0
    };
    [0.12, -0.12, 0.24, -0.24, 0.4, -0.4].into_iter().map(|k| (cost(k), k)).min_by(|a, b| a.0.total_cmp(&b.0)).map(|b| bent(b.1))
}

/// A text for a box with several rules is written on them from the top, if it goes in.
fn flows(paper: &Paper, text: &str, at: (f64, f64), f: &Fit) -> bool {
    ruled(paper, at, f.w).is_some_and(|(_, size, step)| f.h > step * 1.9 && hand::write_on(text, size, f.w, 1, step).h < f.h + step * 0.6)
}

/// `text` in the middle of a box whose corner is `at`: as large as usual, or as large as it goes in. Also its pen.
#[inline(never)]
pub fn fitted(text: &str, at: (f64, f64), f: &Fit, paper: &Paper, seed: u64) -> (Vec<hand::Stroke>, f64) {
    const FULL: f64 = 0.86;
    let of = |s: &[hand::Stroke]| s.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, s| {
        let o = ihn_core::geom::bounds(&s.xy);
        [b[0].min(o[0]), b[1].min(o[1]), b[2].max(o[2]), b[3].max(o[3])]
    });
    // Characters at even distances are written one by one, and all as large as the widest allows.
    let even = f.step > 0.0;
    let parts: Vec<(usize, String)> = if even { text.chars().enumerate().filter(|c| !c.1.is_whitespace()).map(|(i, c)| (i, c.to_string())).collect() } else { vec![(0, text.into())] };
    let room = (if even { f.step } else { f.w } * FULL, f.h * FULL);
    let mut size = paper.size;
    let mut written: Vec<(usize, Vec<hand::Stroke>, [f64; 4])> = Vec::new();
    for _ in 0..6 {
        written = parts.iter().map(|(i, t)| {
            let s: Vec<_> = hand::write(t, size, if even { 1e4 } else { room.0.max(size) }, seed ^ (*i as u64 * 31)).strokes.into_iter().filter(|s| s.xy.len() >= 4).collect();
            let b = of(&s);
            (*i, s, b)
        }).filter(|p| !p.1.is_empty()).collect();
        let (w, top, bottom) = written.iter().fold((0.0f64, f64::INFINITY, f64::NEG_INFINITY), |m, p| (m.0.max(p.2[2] - p.2[0]), m.1.min(p.2[1]), m.2.max(p.2[3])));
        let over = (w / room.0).max((bottom - top) / room.1);
        if written.is_empty() || over <= 1.0 || size <= 1.5 {
            break;
        }
        // Several lines take less width when they are smaller: a little at a time.
        size = (size / if even { over * 1.01 } else { over.min(1.25) * 1.01 }).max(1.5);
    }
    let (top, bottom) = written.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |m, p| (m.0.min(p.2[1]), m.1.max(p.2[3])));
    let dy = at.1 + f.h / 2.0 - (top + bottom) / 2.0;
    let strokes = written.into_iter().flat_map(|(i, s, b)| {
        let middle = at.0 + if even { (i as f64 + 0.5) * f.step } else { f.w / 2.0 };
        let dx = middle - (b[0] + b[2]) / 2.0;
        s.into_iter().map(move |mut s| {
            for q in s.xy.chunks_exact_mut(2) {
                q[0] += dx;
                q[1] += dy;
            }
            s
        })
    }).collect();
    (strokes, paper.pen * (size / paper.size).clamp(0.3, 1.0))
}

/// The box around the strokes, with room for the pen.
pub fn bounds(ghosts: &[Ghost]) -> [f64; 4] {
    ghosts.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, g| {
        let (s, pad) = (ihn_core::geom::bounds(&g.xy), g.width + 2.0);
        [b[0].min(s[0] - pad), b[1].min(s[1] - pad), b[2].max(s[2] + pad), b[3].max(s[3] + pad)]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paper(doc: &Doc) -> Paper<'_> { Paper { doc: Some((doc, Id(1))), w: 794.0, h: 1123.0, size: 9.0, pen: 2.0, seed: 5, draft: false, exact: false, from: 0, base: 0, kept: Default::default(), seen: None, map: None } }

    #[test]
    fn a_text_with_a_box_goes_in_its_middle_and_nowhere_else() {
        let doc = Doc::default();
        let of = |text: &str, x: f64, y: f64, fit: Fit| compose(&paper(&doc), &[Item::Text { text: text.into(), x, y, fit: Some(fit), tint: None }]).0;
        let ink = |g: &[Ghost]| { let b = bounds(g); let pad = g[0].width + 2.0; [b[0] + pad, b[1] + pad, b[2] - pad, b[3] - pad] };
        for (text, w, h) in [("7", 19.0, 19.0), ("Física", 60.0, 18.0), ("una frase que necesita varias líneas", 90.0, 60.0), ("$\\frac{1}{2}$", 24.0, 24.0), ("W", 5.0, 5.0)] {
            let b = ink(&of(text, 300.0, 700.0, Fit { w, h, step: 0.0 }));
            assert!(b[0] >= 299.5 && b[1] >= 699.5 && b[2] <= 300.5 + w && b[3] <= 700.5 + h, "{text}: {b:?}");
            assert!(((b[0] + b[2]) / 2.0 - 300.0 - w / 2.0).abs() < 0.6 && ((b[1] + b[3]) / 2.0 - 700.0 - h / 2.0).abs() < 0.6, "{text}: {b:?}");
        }
        // At even distances every character is in its own stretch, all of one size, and a space leaves one empty.
        let g = of("24 mWi", 100.0, 1000.0, Fit { w: 114.0, h: 19.0, step: 19.0 });
        let mut full = [false; 6];
        for s in &g {
            let b = ihn_core::geom::bounds(&s.xy);
            let i = (((b[0] + b[2]) / 2.0 - 100.0) / 19.0).floor();
            assert!(b[0] > 100.0 + i * 19.0 && b[2] < 100.0 + (i + 1.0) * 19.0, "{b:?}");
            full[i as usize] = true;
        }
        assert_eq!(full, [true, true, false, true, true, true]);
    }

    #[test]
    fn an_arrow_goes_from_what_is_marked_to_the_words_wherever_they_are() {
        let doc = Doc::default();
        let mark = [300.0, 400.0, 340.0, 420.0];
        for (x, y, n) in [(480.0, 400.0, 4), (300.0, 520.0, 4), (90.0, 300.0, 4), (420.0, 250.0, 4)] {
            let items = [Item::Around(mark, None), Item::Text { text: "sale de aquí".into(), x, y, fit: None, tint: None }, Item::Link(mark, None)];
            let g = compose(&paper(&doc), &items).0;
            let words = bounds(&g.iter().filter(|s| s.group == 1).cloned().collect::<Vec<_>>());
            let arrow: Vec<&Ghost> = g.iter().filter(|s| s.group == 2).collect();
            assert_eq!(arrow.len(), 2, "a shaft and its head for {x}, {y}");
            // It is drawn between the circle and the words.
            let order: Vec<usize> = g.iter().map(|s| s.group).collect();
            assert_eq!(order[..n], [0, 2, 2, 1]);
            let xy = &arrow[0].xy;
            let apart = |b: [f64; 4], x: f64, y: f64| ihn_core::jsmath::hypot((b[0] - x).max(x - b[2]).max(0.0), (b[1] - y).max(y - b[3]).max(0.0));
            assert!((1.0..22.0).contains(&apart(mark, xy[0], xy[1])), "it starts at the circle: {:?}", &xy[..2]);
            let end = &xy[xy.len() - 2..];
            assert!(apart(words, end[0], end[1]) < 9.0, "it ends at the words: {end:?} {words:?}");
            assert!(apart(words, end[0], end[1]) > 0.0 || apart(words, xy[0], xy[1]) > 10.0);
        }
        // Side by side they need none.
        let items = [Item::Around(mark, None), Item::Text { text: "no".into(), x: 356.0, y: 402.0, fit: None, tint: None }, Item::Link(mark, None)];
        let g = compose(&paper(&doc), &items).0;
        assert!(g.iter().filter(|s| s.group == 2).count() == 0 || bounds(&g.iter().filter(|s| s.group == 1).cloned().collect::<Vec<_>>())[0] > 370.0);
    }

    #[test]
    fn the_tone_is_lighter_than_the_pen() {
        assert_eq!(tone(&Color::Hex(0x002fd9)), Color::Hex(0x8097ec));
        assert_eq!(tone(&Color::Hex(0x000000)), Color::Hex(0x808080));
    }

    #[test]
    fn text_stays_on_the_page_and_off_other_text() {
        let doc = Doc::default();
        let text = |x, y| Item::Text { text: "Restas 12 en los dos lados y divides entre tres".into(), x, y, fit: None, tint: None };
        let g = compose(&paper(&doc), &[text(700.0, 1110.0), text(700.0, 1110.0), Item::Path { points: vec![(10.0, 10.0), (100.0, 40.0)], smooth: true, head: true, tint: None }, Item::Circle([100.0, 100.0, 40.0, 20.0], None)]).0;
        for s in &g {
            let b = ihn_core::geom::bounds(&s.xy);
            assert!(b[0] > -2.0 && b[1] > -4.0 && b[2] < 796.0 && b[3] < 1127.0, "{b:?}");
        }
        let of = |n| bounds(&g.iter().filter(|s| s.group == n).cloned().collect::<Vec<_>>());
        let (a, b) = (of(0), of(1));
        // Both boxes have 4 units around the ink.
        assert!(a[3] - 8.0 < b[1] || b[3] - 8.0 < a[1] || a[2] - 8.0 < b[0] || b[2] - 8.0 < a[0], "{a:?} {b:?}");
        assert_eq!(g.iter().filter(|s| s.group == 2).count(), 2);
    }

    #[test]
    fn an_answer_leaves_free_where_they_go_on_writing() {
        use ihn_core::doc::{Author, Tx};
        use ihn_core::id::{ActorId, IdGen};
        use ihn_core::op::{Background, Template};
        let mut doc = Doc::default();
        let mut author = Author::new(IdGen::new(ActorId::tab(0x1000_0000, 0), 0), 0);
        let mut tx = Tx::new(&doc, &mut author, 1_793_354_400_000);
        let page = tx.page_new(None, Template::Default, (794, 1123), Background::Template);
        // Two lines of eight letters each.
        for (y, n) in [(300.0, 8), (330.0, 8)] {
            for i in 0..n {
                let x = 80.0 + 16.0 * i as f64;
                tx.add_stroke(page, Body::Stroke { tool: Tool::Pen, color: Color::Hex(0), width: 2.0, xy: vec![x, y, x + 6.0, y + 14.0, x + 10.0, y], p: None });
            }
        }
        let batch = tx.commit();
        doc.apply(&batch);
        let next = next(&doc, page, 794.0, 9.0);
        assert_eq!(next.len(), 2);
        assert!(next[0][0] > 195.0 && next[0][1] > 310.0 && next[0][3] < 360.0 && next[1][3] > 420.0, "{next:?}");
        let paper = Paper { doc: Some((&doc, page)), w: 794.0, h: 1123.0, size: 9.0, pen: 2.0, seed: 5, draft: false, exact: false, from: 0, base: 0, kept: Default::default(), seen: None, map: None };
        // Right after the line and just below it, where a model likes to write.
        for (x, y) in [(215.0, 325.0), (80.0, 352.0), (120.0, 380.0)] {
            let b = bounds(&compose(&paper, &[Item::Text { text: "¿Y si divides los dos lados entre 3?".into(), x, y, fit: None, tint: None }]).0);
            for n in &next {
                assert!(b[0] + 6.0 > n[2] || b[2] - 6.0 < n[0] || b[1] + 6.0 > n[3] || b[3] - 6.0 < n[1], "{b:?} in {n:?}");
            }
        }
    }

    #[test]
    fn an_answer_is_one_column_inside_the_frame_and_off_the_print() {
        use super::super::ruling::Map;
        // The page of the notebook: dots, a frame, and a strip of boxes near its foot.
        let (w, h, k, d) = (992usize, 1403usize, 1.25, 18.9);
        let on = |v: f64, at: f64| (v - at + 0.8).rem_euclid(d) < 1.6;
        let gray: Vec<u8> = (0..w * h).map(|i| ((i % w) as f64 / k, (i / w) as f64 / k)).map(|(x, y)| {
            let edge = (56.0..738.0).contains(&x) && (30.0..1076.0).contains(&y) && !((58.0..736.0).contains(&x) && (32.0..1074.0).contains(&y));
            let strip = (75.6..378.0).contains(&x) && (1036.0..1056.5).contains(&y) && (on(x, 75.6) || on(y, 1036.8));
            if edge || strip { 215 } else if on(x, 75.6) && on(y, 1036.8) { 190 } else { 255 }
        }).collect();
        let mut map = Map::new(&gray, w, k);
        map.study();
        let text = |t: &str, x: f64, y: f64| Item::Text { text: t.into(), x, y, fit: None, tint: None };
        let all = [
            Item::Around([200.0, 700.0, 240.0, 720.0], None),
            text("Imagina y fija, por ejemplo y = 2:\nla integral es un cubo más dos equis más cte\nEsa constante puede ser cualquier función de y, y a eso le llamamos g(y).", 95.0, 900.0),
            text("Deriva F en y, término a término:", 95.0, 960.0),
            text("el cubo da 0, la equis queda sola", 95.0, 990.0),
            text("Y eso debe ser N = x + 4y;", 95.0, 1015.0),
            text("g(y) = 2y", 95.0, 1040.0),
        ];
        // At once, and one by one as they arrive.
        for parts in [false, true] {
            let mut there: Vec<Ghost> = Vec::new();
            for n in if parts { 1..=all.len() } else { all.len()..=all.len() } {
                let of = |from: usize, there: &[Ghost]| compose_at(&Paper { doc: None, w: 794.0, h: 1123.0, size: 13.0, pen: 2.0, seed: 5, draft: false, exact: false, from, base: 0, kept: (there, Vec::new()), seen: None, map: Some(&map) }, &all[..n]);
                let new = of(if parts { n - 1 } else { 0 }, &there);
                if new.3 && parts {
                    // As `write` does: all of it anew.
                    there = of(0, &[]).0;
                } else {
                    there.extend(new.0);
                }
            }
            let boxes: Vec<[f64; 4]> = (1..all.len()).map(|n| bounds(&there.iter().filter(|s| s.group == n).cloned().collect::<Vec<_>>())).collect();
            for (i, b) in boxes.iter().enumerate() {
                assert!(b[0] > 56.0 && b[1] > 30.0 && b[2] < 740.0 && b[3] < 1040.0, "{parts} {i} in the frame and above the strip: {boxes:?}");
                for c in &boxes[..i] {
                    // Below what came before, or in a column to its right.
                    assert!(b[1] + 14.0 > c[3] || b[0] + 8.0 > c[2], "{parts} {i} in its turn: {boxes:?}");
                }
            }
            assert!(boxes.iter().filter(|b| (b[0] - boxes[0][0]).abs() < 12.0).count() >= 4, "{parts}, one column: {boxes:?}");
        }
        // With their line in the middle of the screen: above or below it, whole, and seen.
        {
            use ihn_core::doc::{Author, Tx};
            use ihn_core::id::{ActorId, IdGen};
            use ihn_core::op::{Background, Template};
            let mut doc = Doc::default();
            let mut author = Author::new(IdGen::new(ActorId::tab(0x1000_0000, 0), 0), 0);
            let mut tx = Tx::new(&doc, &mut author, 1_793_354_400_000);
            let page = tx.page_new(None, Template::Default, (794, 1123), Background::Template);
            for i in 0..6 {
                let x = 236.0 + 16.0 * i as f64;
                tx.add_stroke(page, Body::Stroke { tool: Tool::Pen, color: Color::Hex(0), width: 2.0, xy: vec![x, 740.0, x + 6.0, 766.0, x + 10.0, 740.0], p: None });
            }
            let batch = tx.commit();
            doc.apply(&batch);
            // The same on the screen of a computer, with their line in the way and a circle before the text.
            let tx = |t: &str, y: f64| Item::Text { text: t.into(), x: 92.0, y, fit: None, tint: None };
            let items = [
                Item::Around([202.0, 534.0, 220.0, 552.0], None),
                tx("Imagina y fija, por ejemplo $y = 2$:\n$\\int (3x^2 + 2) dx = x^3 + 2x + cte$\nEsa constante no es un número: puede ser cualquier función de y, y a eso le llamamos $g(y)$.", 723.0),
                tx("Deriva $F = x^3 + xy + g(y)$ en y, término a término:", 772.0),
                tx("$x^3$ → 0, $xy$ → x, $g(y)$ → $g'(y)$", 790.0),
                tx("Y eso debe ser $N = x + 4y$:", 808.0),
                tx("$x + g'(y) = x + 4y$", 827.0),
            ];
            let mut bad = Vec::new();
            for size in [10.0, 11.0, 12.0, 13.0, 13.5, 14.0, 14.5, 15.0, 16.0, 17.0, 18.0] {
                let of = |from: usize, n: usize, there: &[Ghost]| compose_at(&Paper { doc: Some((&doc, page)), w: 794.0, h: 1123.0, size, pen: 2.0, seed: 5, draft: false, exact: false, from, base: 0, kept: (there, Vec::new()), seen: Some([0.0, 387.0, 794.0, 1123.0]), map: Some(&map) }, &items[..n]);
                let mut there: Vec<Ghost> = Vec::new();
                for n in 1..=items.len() {
                    let new = of(n - 1, n, &there);
                    if new.3 { there = of(0, n, &[]).0 } else { there.extend(new.0) }
                }
                let boxes: Vec<[f64; 4]> = (1..items.len()).map(|n| bounds(&there.iter().filter(|s| s.group == n).cloned().collect::<Vec<_>>())).collect();
                bad.push((size, boxes.iter().all(|b| b[1] > 330.0 && b[3] < 1040.0), boxes.windows(2).all(|b| b[1][1] > b[0][3] - 13.0 && b[1][1] < b[0][3] + 30.0), boxes.iter().all(|b| b[3] < 740.0 || b[1] > 764.0 || b[0] > 332.0)));
            }
            bad.retain(|b| !(b.1 && b.2 && b.3));
            assert!(bad.is_empty(), "in the page, in one piece, off their line: {bad:?}");
            for (y, size) in [430.0, 560.0, 700.0, 900.0].into_iter().flat_map(|y| [(y, 11.0), (y, 14.0)]) {
                let items: Vec<Item> = all.iter().enumerate().map(|(i, t)| if let Item::Text { text, .. } = t { Item::Text { text: text.clone(), x: 228.0, y: y + 25.0 * i as f64, fit: None, tint: None } } else { t.clone() }).collect();
                let of = |from: usize, n: usize, there: &[Ghost]| compose_at(&Paper { doc: Some((&doc, page)), w: 794.0, h: 1123.0, size, pen: 2.0, seed: 5, draft: false, exact: false, from, base: 0, kept: (there, Vec::new()), seen: Some([0.0, 420.0, 794.0, 1123.0]), map: Some(&map) }, &items[..n]);
                let mut there: Vec<Ghost> = Vec::new();
                for n in 1..=items.len() {
                    let new = of(n - 1, n, &there);
                    if new.3 { there = of(0, n, &[]).0 } else { there.extend(new.0) }
                }
                let boxes: Vec<[f64; 4]> = (1..items.len()).map(|n| bounds(&there.iter().filter(|s| s.group == n).cloned().collect::<Vec<_>>())).collect();
                assert!(boxes.iter().all(|b| b[1] > 410.0 && b[3] < 1040.0), "{y} {size}: {boxes:?}");
                assert!(boxes.windows(2).all(|b| b[1][1] > b[0][3] - 14.0 && b[1][1] < b[0][3] + 30.0), "{y} {size}, in one piece: {boxes:?}");
            }
        }
        // What the model is told is empty is so.
        let paper = Paper { doc: None, w: 794.0, h: 1123.0, size: 13.0, pen: 2.0, seed: 5, draft: false, exact: false, from: 0, base: 0, kept: Default::default(), seen: None, map: Some(&map) };
        let free = empty(&paper, [0.0, 600.0, 794.0, 1123.0]);
        assert!(free[0][0] >= 58.0 && free[0][1] >= 600.0 && free[0][2] <= 736.0 && free[0][3] <= 1037.0 && free[0][2] - free[0][0] > 600.0 && free[0][3] - free[0][1] > 380.0, "{free:?}");
    }

    #[test]
    fn a_text_stands_on_the_rules_of_the_paper() {
        // Dots every 18.9 units, from 5.
        let (w, h, k) = (992usize, 1403usize, 1.25);
        let on = |v: f64| { let d = (v - 5.0).rem_euclid(18.9); !(0.9..=18.0).contains(&d) };
        let gray: Vec<u8> = (0..w * h).map(|i| if on((i % w) as f64 / k) && on((i / w) as f64 / k) { 190 } else { 255 }).collect();
        let map = Map::new(&gray, w, k);
        let paper = |exact: bool| Paper { doc: None, w: 794.0, h: 1123.0, size: 9.0, pen: 1.0, seed: 5, draft: exact, exact, from: 0, base: 0, kept: Default::default(), seen: None, map: Some(&map) };
        let text = "nueve vasos rosas en una mesa con vino moscovi en un arca";
        for (exact, y, fit) in [(false, 300.0, None), (true, 311.0, None), (true, 402.0, Some(Fit { w: 260.0, h: 90.0, step: 0.0 }))] {
            let ghosts = compose(&paper(exact), &[Item::Text { text: text.into(), x: 100.0, y, fit, tint: None }]).0;
            // The feet of the letters, without what hangs below.
            let mut off: Vec<f64> = ghosts.iter().map(|g| ihn_core::geom::bounds(&g.xy)).filter(|b| b[3] - b[1] > 4.0).map(|b| { let d = (b[3] - 5.0).rem_euclid(18.9); if d > 9.45 { d - 18.9 } else { d } }).collect();
            ihn_core::sort::by(&mut off, f64::total_cmp);
            let middle = off[off.len() / 2];
            assert!((-2.5..1.2).contains(&middle), "{exact} {y}: {middle} {off:?}");
            assert!(off.iter().filter(|d| d.abs() < 3.0).count() * 10 > off.len() * 7, "{off:?}");
        }
    }
}
