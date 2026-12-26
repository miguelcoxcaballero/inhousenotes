//! What is printed on the paper to write on: lines, squares or dots, of any page, a template, a PDF or a photo. It is
//! found in the picture of the page and nothing is known beforehand: rows of marks that come at even distances are
//! rules, and what the companion writes stands on them, as a hand would.

use crate::abi::Io;
use crate::doc::session;
use crate::editor::pages;
use crate::{App, Host, Mod};
use ihn_core::id::Id;
use ihn_core::jsmath;
use ihn_core::op::{Body, Tool};
use ihn_core::render::cmd::{Src as Pic, Surf};

/// Pixels of its picture for a unit of the page.
const K: f64 = 1.25;
const KEPT: usize = 8;
/// Distances between rules that are looked for, in units.
const NEAR: f64 = 9.0;
const FAR: f64 = 62.0;

/// Where something is printed.
pub struct Map {
    w: usize,
    h: usize,
    /// Pixels for a unit.
    k: f64,
    bits: Vec<bool>,
    /// Where something is printed that nobody writes over: a frame, a table, a heading, a text. Not the rules.
    solid: Vec<[f64; 4]>,
    /// The inside of a frame round the page.
    inside: Option<[f64; 4]>,
}

/// Rules: where one of them is, and the distance to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    pub at: f64,
    pub step: f64,
}

impl Rules {
    /// The rule nearest to `v`.
    pub fn near(&self, v: f64) -> f64 { self.at + jsmath::round((v - self.at) / self.step) * self.step }
}

#[derive(Default)]
pub struct State {
    maps: Vec<(Id, Map)>,
    asked: Option<(u32, Id, Surf)>,
}

impl State {
    pub fn of(&self, page: Id) -> Option<&Map> { self.maps.iter().find(|m| m.0 == page).map(|m| &m.1) }
}

impl Map {
    /// From the greys of a picture that is `w` pixels wide.
    pub fn new(gray: &[u8], w: usize, k: f64) -> Map {
        const TILE: usize = 24;
        let h = gray.len() / w.max(1);
        let mut bits = vec![false; w * h];
        for ty in (0..h).step_by(TILE) {
            for tx in (0..w).step_by(TILE) {
                let (x1, y1) = ((tx + TILE).min(w), (ty + TILE).min(h));
                // The paper is what there is most of, light or dark.
                let mut many = [0u32; 256];
                (ty..y1).for_each(|y| gray[y * w + tx..y * w + x1].iter().for_each(|v| many[*v as usize] += 1));
                let (mut left, mut paper) = (((x1 - tx) * (y1 - ty)) as u32 / 2, 0usize);
                while left >= many[paper] {
                    left -= many[paper];
                    paper += 1;
                }
                for y in ty..y1 {
                    for x in tx..x1 {
                        bits[y * w + x] = (gray[y * w + x] as i32 - paper as i32).abs() > 8;
                    }
                }
            }
        }
        Map { w, h, k, bits, solid: Vec::new(), inside: None }
    }

    /// The boxes that are printed on, each 8 units at most, and the inside of the frame of the page.
    pub fn print(&self) -> (&[[f64; 4]], Option<[f64; 4]>) { (&self.solid, self.inside) }

    /// Tells the print from the rules: dots are small, lines come at even distances all over the page, and what is left
    /// hangs together in larger pieces.
    pub fn study(&mut self) {
        /// The largest dot or cross of a pattern, in units.
        const DOT: f64 = 5.5;
        const CELL: f64 = 8.0;
        let (w, h, k) = (self.w, self.h, self.k);
        let mut left = self.bits.clone();
        for columns in [false, true] {
            let Some(r) = self.rules([0.0, 0.0, 1e4, 1e4], columns) else { continue };
            let (n, across) = if columns { (w, h) } else { (h, w) };
            let at = |i: usize, j: usize| if columns { j * w + i } else { i * w + j };
            let rows: Vec<usize> = (0..).map(|i| ((r.at.rem_euclid(r.step) + i as f64 * r.step) * k) as usize).take_while(|i| *i < n).collect();
            let near = |i: usize| i.saturating_sub(2)..(i + 3).min(n);
            let mut full: Vec<usize> = rows.iter().map(|i| (0..across).filter(|j| near(*i).any(|i| self.bits[at(i, *j)])).count()).collect();
            ihn_core::sort::ord(&mut full);
            // Rows of dots cover little of their length.
            if full.get(full.len() / 2).is_some_and(|m| *m * 5 > across * 2) {
                for i in rows {
                    for j in 0..across {
                        // A line that crosses the rule goes on.
                        if !(i >= 3 && i + 3 < n && left[at(i - 3, j)] && left[at(i + 3, j)]) {
                            near(i).for_each(|i| left[at(i, j)] = false);
                        }
                    }
                }
            }
        }
        let (cw, ch) = ((w as f64 / k / CELL).ceil() as usize, (h as f64 / k / CELL).ceil() as usize);
        let mut full = vec![false; cw * ch];
        let (mut todo, mut piece) = (Vec::new(), Vec::new());
        self.inside = None;
        for start in 0..left.len() {
            if !left[start] {
                continue;
            }
            left[start] = false;
            piece.clear();
            todo.push(start);
            let mut b = [w, h, 0, 0];
            while let Some(i) = todo.pop() {
                let (x, y) = (i % w, i / w);
                piece.push(i);
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                for ny in y.saturating_sub(1)..(y + 2).min(h) {
                    for nx in x.saturating_sub(1)..(x + 2).min(w) {
                        if std::mem::take(&mut left[ny * w + nx]) {
                            todo.push(ny * w + nx);
                        }
                    }
                }
            }
            let (pw, ph) = ((b[2] - b[0] + 1) as f64, (b[3] - b[1] + 1) as f64);
            if pw.max(ph) <= DOT * k {
                continue;
            }
            let mut cells: Vec<usize> = piece.iter().map(|i| ((i / w) as f64 / k / CELL) as usize * cw + ((i % w) as f64 / k / CELL) as usize).collect();
            ihn_core::sort::ord(&mut cells);
            cells.dedup();
            if pw > w as f64 * 0.6 && ph > h as f64 * 0.6 {
                // All over the page: a pattern that is not known, such as triangles.
                if cells.len() * 2 > cw * ch {
                    continue;
                }
                // Most of a frame is along its edges.
                let edge = piece.iter().filter(|i| { let (x, y) = (*i % w, *i / w); (x - b[0]).min(b[2] - x).min(y - b[1]).min(b[3] - y) as f64 <= 6.0 * k }).count();
                if edge * 10 > piece.len() * 6 {
                    self.inside = Some([b[0] as f64 / k + 6.0, b[1] as f64 / k + 6.0, b[2] as f64 / k - 6.0, b[3] as f64 / k - 6.0]);
                }
            }
            cells.iter().for_each(|c| full[*c] = true);
        }
        self.solid = (0..full.len()).filter(|i| full[*i]).map(|i| { let (x, y) = ((i % cw) as f64 * CELL, (i / cw) as f64 * CELL); [x, y, x + CELL, y + CELL] }).collect();
    }

    /// Takes a picture away that they put there.
    fn wipe(&mut self, b: [f64; 4]) {
        let px = |v: f64, max: usize| ((v * self.k).max(0.0) as usize).min(max);
        let (x0, x1) = (px(b[0] - 1.5, self.w), px(b[2] + 1.5, self.w));
        for y in px(b[1] - 1.5, self.h)..px(b[3] + 1.5, self.h) {
            self.bits[y * self.w + x0..y * self.w + x1].fill(false);
        }
    }

    /// Takes a stroke away: ink is not print.
    fn rub(&mut self, xy: &[f64], r: f64) {
        let r = (r * self.k).ceil() as i64;
        let mut dot = |x: f64, y: f64| {
            let (cx, cy) = ((x * self.k) as i64, (y * self.k) as i64);
            for y in (cy - r).max(0)..=(cy + r).min(self.h as i64 - 1) {
                for x in (cx - r).max(0)..=(cx + r).min(self.w as i64 - 1) {
                    self.bits[y as usize * self.w + x as usize] = false;
                }
            }
        };
        if let [x, y] = *xy {
            dot(x, y);
        }
        for q in xy.windows(4).step_by(2) {
            let n = (jsmath::hypot(q[2] - q[0], q[3] - q[1]) * self.k / r.max(1) as f64).ceil().clamp(1.0, 2000.0);
            for i in 0..=n as usize {
                let t = i as f64 / n;
                dot(q[0] + (q[2] - q[0]) * t, q[1] + (q[3] - q[1]) * t);
            }
        }
    }

    /// The rows to write on in a part of the page, or the columns.
    pub fn rules(&self, [x0, y0, x1, y1]: [f64; 4], columns: bool) -> Option<Rules> {
        let px = |v: f64, max: usize| ((v * self.k).max(0.0) as usize).min(max);
        let (x0, x1, y0, y1) = (px(x0, self.w), px(x1, self.w), px(y0, self.h), px(y1, self.h));
        if x1 <= x0 + 8 || y1 <= y0 + 8 {
            return None;
        }
        let count = |i: usize| -> f64 {
            if columns { (y0..y1).filter(|y| self.bits[y * self.w + i]).count() as f64 } else { self.bits[i * self.w + x0..i * self.w + x1].iter().filter(|b| **b).count() as f64 }
        };
        let (from, to) = if columns { (x0, x1) } else { (y0, y1) };
        let marks: Vec<f64> = (from..to).map(count).collect();
        comb(&marks, self.k).map(|(at, step)| Rules { at: (from as f64 + at + 0.5) / self.k, step: step / self.k })
    }
}

/// The even distance at which `marks` has its peaks, and where the first one is.
fn comb(marks: &[f64], k: f64) -> Option<(f64, f64)> {
    let n = marks.len();
    // What is there all along, such as the lines that cross these, is no rule.
    let mut all = marks.to_vec();
    ihn_core::sort::by(&mut all, f64::total_cmp);
    let floor = all[n / 2];
    let mut v: Vec<f64> = marks.iter().map(|m| (m - floor).max(0.0)).collect();
    // Rules are thin, although a picture that was made larger spreads them: a band is a heading, a text or a picture.
    let mut from = None;
    for i in 0..=n {
        match (i < n && v[i] > 0.0, from) {
            (true, None) => from = Some(i),
            (false, Some(f)) => {
                if (i - f) as f64 > 6.4 * k {
                    v[f..i].fill(0.0);
                }
                from = None;
            }
            _ => {}
        }
    }
    let mut tops: Vec<f64> = (0..n).filter(|&i| v[i] > 0.0 && v[i] >= v[i.saturating_sub(1)] && v[i] >= v[(i + 1).min(n - 1)]).map(|i| v[i]).collect();
    if tops.len() < 3 {
        return None;
    }
    ihn_core::sort::by(&mut tops, f64::total_cmp);
    // A frame or a heading does not count for more than a rule.
    let cap = tops[tops.len() / 2] * 1.6;
    let v: Vec<f64> = v.iter().map(|m| m.min(cap)).collect();
    let sum: f64 = v.iter().sum();
    let score = |step: f64| {
        let a = std::f64::consts::TAU / step;
        let (c, s) = (jsmath::cos(a), jsmath::sin(a));
        let (mut re, mut im, mut x, mut y) = (0.0, 0.0, 1.0, 0.0);
        for m in &v {
            (re, im) = (re + m * x, im + m * y);
            (x, y) = (x * c - y * s, x * s + y * c);
        }
        (jsmath::hypot(re, im) / sum, jsmath::atan2(im, re) / a)
    };
    let mut best: Vec<(f64, f64, f64)> = Vec::new();
    let mut step = NEAR * k;
    let last = (FAR * k).min(n as f64 / 2.6);
    let mut before = (0.0, 0.0, 0.0);
    let mut rising = true;
    while step <= last {
        let (s, at) = score(step);
        if s < before.0 && rising && before.0 > 0.55 {
            best.push(before);
        }
        rising = s >= before.0;
        before = (s, step, at);
        // The last peak moves by an eighth of a step at most.
        step += 0.12 * step * step / n as f64;
    }
    if rising && before.0 > 0.55 {
        best.push(before);
    }
    let top = best.iter().map(|b| b.0).fold(0.0, f64::max);
    // Half the distance fits as well as the whole one: the widest at which nearly all the rules are there and nearly
    // nothing is between them.
    for &(s, step, at) in best.iter().rev() {
        if s < top * 0.82 {
            continue;
        }
        // Closer still, between the steps that were tried.
        let (_, step, at) = (-8..=8).map(|i| step + i as f64 * 0.015 * step * step / n as f64).map(|t| (t, score(t))).fold((0.0, step, at), |b, (t, s)| if s.0 > b.0 { (s.0, t, s.1) } else { b });
        let at = at.rem_euclid(step);
        let (mut seen, mut there, mut on) = (0, 0, 0.0);
        let mut p = at;
        while p < n as f64 - 0.5 {
            let i = jsmath::round(p) as usize;
            let near = v[i.saturating_sub(2)..(i + 3).min(n)].iter().sum::<f64>();
            seen += 1;
            there += (near > cap * 0.3) as usize;
            on += near;
            p += step;
        }
        if seen >= 3 && there as f64 >= seen as f64 * 0.72 && on >= sum * 0.55 {
            return Some((at, step));
        }
    }
    None
}

/// Has a look at what is printed on `page`, once.
pub fn see(app: &mut App, host: &mut dyn Host, page: Id) {
    let st = &app.st.agent.ruling;
    if st.asked.is_some() || st.of(page).is_some() {
        return;
    }
    let Some((w, h)) = app.st.editor_pages.rows.iter().find(|r| r.id == page).map(|r| (r.w, r.h)) else { return };
    let Some((surf, px)) = pages::active(app, page).filter(|a| a.drawn).map(|a| (a.surf, a.px)) else { return };
    let req = app.req(Mod::Agent);
    let s = pages::with_gfx(app, |_, g| {
        let c = &mut g.cmds;
        let s = c.canvas();
        let (pw, ph) = ((w * K).floor().max(1.0), (h * K).floor().max(1.0));
        c.size(s, pw as u32, ph as u32);
        c.ctx(s, true);
        c.fill_style("#ffffff");
        c.fill_rect(0.0, 0.0, pw, ph);
        c.draw_image(Pic::Surf(surf), &[0.0, 0.0, px.0 as f64, px.1 as f64, 0.0, 0.0, pw, ph]);
        c.async_data_url(s, req, "image/png", 1.0);
        s
    });
    pages::flush(app, host);
    app.st.agent.ruling.asked = Some((req, page, s));
}

pub fn io(app: &mut App, host: &mut dyn Host, io: &Io) -> bool {
    let Some((_, page, surf)) = app.st.agent.ruling.asked.take_if(|a| a.0 == io.req) else { return false };
    pages::with_gfx(app, |_, g| g.cmds.drop_surf(surf));
    pages::flush(app, host);
    let bytes = std::str::from_utf8(io.data).ok().filter(|_| io.status == 0).and_then(|u| u.split_once(',')).and_then(|u| ihn_core::codec::b64_decode(u.1.as_bytes()));
    let Some((w, _, gray)) = bytes.and_then(|b| ihn_pdf::gray(&b)) else { return true };
    let mut map = Map::new(&gray, w as usize, K);
    if let Some(s) = session::get(app) {
        for r in s.doc.draw_list(page).strokes {
            if let Some(Body::Stroke { xy, width, tool, .. }) = s.doc.live(r.id).map(|i| &i.body.v) {
                if !matches!(tool, Tool::LegacyEraseArea) {
                    map.rub(xy, width / 2.0 + 1.2);
                }
            }
        }
    }
    if let Some(s) = session::get(app) {
        s.doc.draw_list(page).images.iter().for_each(|r| map.wipe(r.bounds));
    }
    map.study();
    let maps = &mut app.st.agent.ruling.maps;
    if maps.len() >= KEPT {
        maps.remove(0);
    }
    maps.push((page, map));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 992;
    const H: usize = 1403;

    fn paper(paint: impl Fn(f64, f64) -> u8) -> Map {
        let gray: Vec<u8> = (0..W * H).map(|i| paint((i % W) as f64 / K, (i / W) as f64 / K)).collect();
        Map::new(&gray, W, K)
    }
    /// Within `r` of a multiple of `step`, from `at`.
    fn on(v: f64, at: f64, step: f64, r: f64) -> bool { let d = (v - at).rem_euclid(step); d < r || d > step - r }
    fn close(r: Option<Rules>, at: f64, step: f64) {
        let r = r.expect("no rules");
        assert!((r.step - step).abs() < 0.12, "{r:?}");
        for y in [150.0, 300.0] {
            let off = (r.near(y) - at).rem_euclid(step);
            assert!(off < 1.4 || off > step - 1.4, "{r:?}: {off}");
        }
    }

    #[test]
    fn lines_squares_and_dots_are_found() {
        let part = [100.0, 100.0, 400.0, 380.0];
        // Light lines, squares, dots, and white lines on a dark page.
        close(paper(|_, y| if on(y, 12.0, 26.5, 0.5) { 224 } else { 255 }).rules(part, false), 12.0, 26.5);
        let squares = paper(|x, y| if on(x, 5.0, 18.9, 0.5) || on(y, 7.0, 18.9, 0.5) { 215 } else { 252 });
        close(squares.rules(part, false), 7.0, 18.9);
        close(squares.rules(part, true), 5.0, 18.9);
        let dots = paper(|x, y| if on(x, 9.0, 18.9, 0.9) && on(y, 3.0, 18.9, 0.9) { 200 } else { 255 });
        close(dots.rules(part, false), 3.0, 18.9);
        close(dots.rules([300.0, 200.0, 420.0, 360.0], false), 3.0, 18.9);
        close(paper(|_, y| if on(y, 12.0, 30.0, 0.5) { 90 } else { 30 }).rules(part, false), 12.0, 30.0);
        // A frame and a heading on the same paper change nothing.
        close(paper(|x, y| if on(x, 9.0, 18.9, 0.9) && on(y, 3.0, 18.9, 0.9) { 200 } else if (180.0..182.0).contains(&y) || (110.0..160.0).contains(&x) && (220.0..229.0).contains(&y) { 40 } else { 255 }).rules(part, false), 3.0, 18.9);
    }

    #[test]
    fn a_plain_page_or_a_text_has_none() {
        let part = [100.0, 100.0, 400.0, 380.0];
        assert_eq!(paper(|_, _| 255).rules(part, false), None);
        // Three paragraphs at odd distances.
        assert_eq!(paper(|x, y| if [110.0, 131.0, 190.0, 223.0, 300.0, 311.0, 352.0].iter().any(|t| (*t..t + 7.0).contains(&y)) && (x * 3.7) as i64 % 3 == 0 { 20 } else { 255 }).rules(part, false), None);
        assert_eq!(paper(|_, y| if (200.0..202.0).contains(&y) { 0 } else { 255 }).rules(part, false), None);
    }

    #[test]
    fn frames_and_tables_are_told_from_the_rules() {
        // A frame, and a strip of boxes at the foot whose lines are on the rules.
        let frame = |x: f64, y: f64| (40.0..754.0).contains(&x) && (30.0..1090.0).contains(&y) && !((42.0..752.0).contains(&x) && (32.0..1088.0).contains(&y));
        let strip = |x: f64, y: f64| (80.0..382.4).contains(&x) && (1039.0..1059.0).contains(&y) && (on(x, 80.0, 18.9, 0.8) || on(y, 1039.7, 18.9, 0.8));
        let dots = |x: f64, y: f64| on(x, 80.0, 18.9, 0.9) && on(y, 1039.7, 18.9, 0.9);
        let lines = |_: f64, y: f64| on(y, 1039.7, 18.9, 0.6);
        let squares = |x: f64, y: f64| on(y, 1039.7, 18.9, 0.6) || on(x, 80.0, 18.9, 0.6);
        let patterns: [&dyn Fn(f64, f64) -> bool; 4] = [&dots, &lines, &squares, &|_, _| false];
        for (i, rules) in patterns.iter().enumerate() {
            let mut m = paper(|x, y| if frame(x, y) { 215 } else if strip(x, y) { 190 } else if rules(x, y) { 205 } else { 255 });
            m.study();
            let (solid, inside) = m.print();
            let b = inside.unwrap_or_else(|| panic!("no frame on {i}"));
            assert!((b[0] - 46.0).abs() < 2.5 && (b[1] - 36.0).abs() < 2.5 && (b[2] - 748.0).abs() < 2.5 && (b[3] - 1084.0).abs() < 2.5, "{i}: {b:?}");
            let over = |r: [f64; 4]| solid.iter().filter(|s| s[0] < r[2] && s[2] > r[0] && s[1] < r[3] && s[3] > r[1]).count();
            assert_eq!(over([60.0, 60.0, 730.0, 1020.0]), 0, "the rules of {i} are not print");
            // On squares the strip is just some more of them.
            assert!(i == 2 || over([80.0, 1036.0, 380.0, 1062.0]) > 40, "{i}");
        }
        // A pattern that covers all is no frame, and stops nobody.
        let mut m = paper(|x, y| if on(x + y, 0.0, 15.0, 0.8) || on(x - y, 0.0, 15.0, 0.8) { 200 } else { 255 });
        m.study();
        assert!(m.print().0.len() < 200 && m.print().1.is_none());
    }

    #[test]
    fn ink_is_not_print() {
        let mut m = paper(|_, y| if (200.0..202.0).contains(&y) { 0 } else { 255 });
        m.rub(&[0.0, 201.0, 793.0, 201.0], 2.5);
        assert!(m.bits.iter().filter(|b| **b).count() < 12);
    }
}
