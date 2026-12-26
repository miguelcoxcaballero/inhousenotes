//! Pieces of an answer that can be touched: a drawing with values the person moves (or that move by themselves), and
//! an answer under a cover. The model only describes them. Its formulas are read and worked out here ([`Expr`]); it
//! never sends code. Like the rest of its ink they are drawn by hand and live only in memory.

use super::ink::Ghost;
use super::talk::Tint;
use ihn_core::hand;
use ihn_core::jsmath;
use std::f64::consts::{E, PI};

// ---- formulas ---------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fun { Sin, Cos, Tan, Asin, Acos, Atan, Sqrt, Abs, Exp, Ln, Log, Floor, Sign, Min, Max }

const FUNS: [(&str, Fun); 17] = [
    ("sin", Fun::Sin), ("cos", Fun::Cos), ("tan", Fun::Tan), ("asin", Fun::Asin), ("acos", Fun::Acos), ("atan", Fun::Atan), ("arctan", Fun::Atan), ("sqrt", Fun::Sqrt),
    ("abs", Fun::Abs), ("exp", Fun::Exp), ("ln", Fun::Ln), ("log", Fun::Log), ("log10", Fun::Log), ("floor", Fun::Floor), ("sign", Fun::Sign), ("min", Fun::Min), ("max", Fun::Max),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op { Num(f64), Var(u8), Add, Sub, Mul, Div, Pow, Neg, Call(Fun) }

/// A formula in the order it is worked out. The variables are places in the slice given to [`Expr::at`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Expr(Vec<Op>);

const DEEPEST: usize = 24;

impl Expr {
    /// `None`: not a formula, or it names something unknown.
    pub fn parse(text: &str, vars: &[&str]) -> Option<Expr> {
        let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).map(|c| match c { '−' | '–' => '-', '·' | '×' => '*', '÷' => '/', c => c }).collect();
        if chars.len() > 300 {
            return None;
        }
        let mut p = Parser { c: &chars, i: 0, vars, out: Vec::new(), deep: 0 };
        p.sum()?;
        (p.i == chars.len()).then_some(Expr(p.out))
    }

    pub fn number(v: f64) -> Expr { Expr(vec![Op::Num(v)]) }

    /// `NaN` where there is no value.
    pub fn at(&self, vars: &[f64]) -> f64 {
        let mut stack = [0.0f64; 64];
        let mut n = 0;
        for op in &self.0 {
            let (a, b) = (if n > 1 { stack[n - 2] } else { 0.0 }, if n > 0 { stack[n - 1] } else { 0.0 });
            let (takes, v) = match *op {
                Op::Num(v) => (0, v),
                Op::Var(i) => (0, vars.get(i as usize).copied().unwrap_or(f64::NAN)),
                Op::Add => (2, a + b),
                Op::Sub => (2, a - b),
                Op::Mul => (2, a * b),
                Op::Div => (2, a / b),
                Op::Pow => (2, jsmath::pow(a, b)),
                Op::Neg => (1, -b),
                Op::Call(Fun::Min) => (2, a.min(b)),
                Op::Call(Fun::Max) => (2, a.max(b)),
                Op::Call(f) => (1, call(f, b)),
            };
            if n < takes || n - takes >= stack.len() {
                return f64::NAN;
            }
            n -= takes;
            stack[n] = v;
            n += 1;
        }
        if n == 1 { stack[0] } else { f64::NAN }
    }
}

fn call(f: Fun, v: f64) -> f64 {
    match f {
        Fun::Sin => jsmath::sin(v),
        Fun::Cos => jsmath::cos(v),
        Fun::Tan => jsmath::sin(v) / jsmath::cos(v),
        Fun::Asin => if v.abs() > 1.0 { f64::NAN } else { jsmath::atan2(v, (1.0 - v * v).sqrt()) },
        Fun::Acos => if v.abs() > 1.0 { f64::NAN } else { jsmath::atan2((1.0 - v * v).sqrt(), v) },
        Fun::Atan => jsmath::atan2(v, 1.0),
        Fun::Sqrt => v.sqrt(),
        Fun::Abs => v.abs(),
        Fun::Exp => jsmath::exp(v),
        Fun::Ln => natural(v),
        Fun::Log => natural(v) / std::f64::consts::LN_10,
        Fun::Floor => v.floor(),
        Fun::Sign => if v > 0.0 { 1.0 } else if v < 0.0 { -1.0 } else { v },
        Fun::Min | Fun::Max => f64::NAN,
    }
}

/// The natural logarithm: the exponent of `v`, and the series of its fraction around one.
fn natural(v: f64) -> f64 {
    if v.is_nan() || v <= 0.0 {
        return if v == 0.0 { f64::NEG_INFINITY } else { f64::NAN };
    }
    if !v.is_normal() {
        return if v.is_infinite() { v } else { f64::NEG_INFINITY };
    }
    let bits = v.to_bits();
    let mut e = ((bits >> 52) & 0x7ff) as f64 - 1023.0;
    let mut m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    if m > std::f64::consts::SQRT_2 {
        m /= 2.0;
        e += 1.0;
    }
    let s = (m - 1.0) / (m + 1.0);
    let (mut sum, mut term) = (0.0, s);
    for k in 0..14 {
        sum += term / (2 * k + 1) as f64;
        term *= s * s;
    }
    e * std::f64::consts::LN_2 + 2.0 * sum
}

struct Parser<'a> {
    c: &'a [char],
    i: usize,
    vars: &'a [&'a str],
    out: Vec<Op>,
    deep: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> { self.c.get(self.i).copied() }
    fn eat(&mut self, c: char) -> bool {
        let yes = self.peek() == Some(c);
        self.i += yes as usize;
        yes
    }
    fn sum(&mut self) -> Option<()> {
        self.deep += 1;
        if self.deep > DEEPEST {
            return None;
        }
        self.product()?;
        loop {
            let op = if self.eat('+') { Op::Add } else if self.eat('-') { Op::Sub } else { break };
            self.product()?;
            self.out.push(op);
        }
        self.deep -= 1;
        Some(())
    }
    fn product(&mut self) -> Option<()> {
        self.signed()?;
        loop {
            let op = match self.peek() {
                Some('*') => {
                    self.i += 1;
                    if self.eat('*') { return None }
                    Op::Mul
                }
                Some('/') => { self.i += 1; Op::Div }
                // `2x`, `2(x + 1)`, `a sin(x)`
                Some(c) if c == '(' || c.is_ascii_digit() || c.is_alphabetic() => Op::Mul,
                _ => return Some(()),
            };
            self.signed()?;
            self.out.push(op);
        }
    }
    fn signed(&mut self) -> Option<()> {
        self.deep += 1;
        if self.deep > DEEPEST {
            return None;
        }
        if self.eat('-') {
            self.signed()?;
            self.out.push(Op::Neg);
        } else {
            self.eat('+');
            self.power()?;
        }
        self.deep -= 1;
        Some(())
    }
    fn power(&mut self) -> Option<()> {
        self.atom()?;
        if self.eat('²') {
            self.out.extend([Op::Num(2.0), Op::Pow]);
        } else if self.eat('^') {
            self.signed()?;
            self.out.push(Op::Pow);
        }
        Some(())
    }
    fn atom(&mut self) -> Option<()> {
        let c = self.peek()?;
        if self.eat('(') {
            self.sum()?;
            return self.eat(')').then_some(());
        }
        let from = self.i;
        if c.is_ascii_digit() || c == '.' {
            while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
                self.i += 1;
            }
            let v: f64 = self.c[from..self.i].iter().collect::<String>().parse().ok()?;
            self.out.push(Op::Num(v));
            return Some(());
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit() || c.is_alphabetic() || c == '_') {
            self.i += 1;
        }
        let word: String = self.c[from..self.i].iter().collect();
        if let Some(i) = self.vars.iter().position(|v| *v == word) {
            self.out.push(Op::Var(i as u8));
        } else if let Some((_, f)) = FUNS.iter().find(|f| f.0 == word.to_lowercase()) {
            if !self.eat('(') {
                return None;
            }
            self.sum()?;
            if matches!(f, Fun::Min | Fun::Max) {
                if !self.eat(',') {
                    return None;
                }
                self.sum()?;
            }
            if !self.eat(')') {
                return None;
            }
            self.out.push(Op::Call(*f));
        } else {
            self.out.push(Op::Num(match word.as_str() { "pi" | "π" | "PI" => PI, "e" => E, "tau" => 2.0 * PI, _ => return None }));
        }
        Some(())
    }
}

// ---- a drawing with values --------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Var {
    pub name: String,
    pub from: f64,
    pub to: f64,
    /// 0: any value.
    pub step: f64,
    pub value: f64,
}

impl Var {
    fn set(&mut self, v: f64) {
        let v = if self.step > 0.0 { self.from + jsmath::round((v - self.from) / self.step) * self.step } else { v };
        self.value = v.clamp(self.from, self.to);
    }
}

/// Text with values in it: `"area = {a*b}"`.
#[derive(Clone, Debug, PartialEq)]
pub enum Part { Text(String), Value(Expr) }

pub fn parts(text: &str, vars: &[&str]) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    // Between `$` the braces are LaTeX's.
    let text = ihn_core::hand::settle(text);
    let last = text.matches('$').count();
    for (i, piece) in text.split('$').enumerate() {
        if i % 2 == 1 && i < last {
            out.push(Part::Text(format!("${piece}$")));
            continue;
        }
        let mut rest = piece;
        while let Some((before, after)) = rest.split_once('{') {
            let Some((inside, after)) = after.split_once('}') else { break };
            out.push(Part::Text(before.into()));
            out.push(Expr::parse(inside, vars).map_or_else(|| Part::Text(inside.into()), Part::Value));
            rest = after;
        }
        out.push(Part::Text(rest.into()));
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// `y` over the whole width, as a function of `x`.
    Plot(Expr),
    /// The way of a point for `s` between two values.
    Trace(Expr, Expr, f64, f64),
    Path { points: Vec<(Expr, Expr)>, smooth: bool, head: bool },
    /// Centre and radii.
    Circle([Expr; 4]),
    Text(Vec<Part>, Expr, Expr),
}

/// A drawing in its own units (`y` upwards), a row below it for each value.
#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    /// Its corner and the size of the drawing without the rows, in page units.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub xs: [f64; 2],
    pub ys: [f64; 2],
    pub axes: bool,
    pub vars: Vec<Var>,
    /// The value that moves by itself, and the seconds it takes from end to end.
    pub run: Option<usize>,
    pub seconds: f64,
    /// Room for the names and numbers beside the rows ([`Live::measure`]).
    pub names: f64,
    pub shapes: Vec<Shape>,
    /// The colour of all of it and those of its shapes, where they have another.
    pub tint: Tint,
    pub tints: Vec<Tint>,
}

/// Height of a value's row, and the space of its play sign and of its name.
const ROW: f64 = 28.0;
const SIGN: f64 = 24.0;

/// What is under the tip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit { Value(usize), Play }

fn label(v: &Var, value: f64) -> String { format!("{} = {}", v.name, short(value)) }

/// A small round mark. The hand's own ovals are for shapes: their sway is as large as this.
fn ring(x: f64, y: f64, rx: f64, ry: f64) -> hand::Stroke {
    let n = 26;
    let xy = (0..=n).flat_map(|i| {
        let t = (i as f64 / (n - 2) as f64) * 2.0 * PI - 2.2;
        let r = 1.0 + 0.05 * jsmath::sin(2.0 * t + 0.6);
        [x + rx * r * jsmath::cos(t), y + ry * r * jsmath::sin(t)]
    }).collect();
    hand::Stroke { xy, p: vec![0.5; n + 1] }
}

fn short(v: f64) -> String {
    let k = if v.abs() >= 100.0 { 1.0 } else if v.abs() >= 10.0 { 10.0 } else { 100.0 };
    if !v.is_finite() { "?".into() } else { ihn_core::jsfmt::num(jsmath::round(v * k) / k + 0.0) }
}

impl Live {
    pub fn size(&self) -> (f64, f64) { (self.w, self.h + if self.vars.is_empty() { 0.0 } else { 8.0 } + ROW * self.vars.len() as f64) }

    /// Leaves room for the widest name and number in letters `size` high.
    pub fn measure(&mut self, size: f64) {
        let widest = self.vars.iter().flat_map(|v| [0.0, 0.337, 0.683, 1.0].map(|t| hand::write(&label(v, v.from + (v.to - v.from) * t), size * 0.92, 1e4, 1).w)).fold(0.0, f64::max);
        self.names = widest * 1.06 + 16.0;
        self.w = self.w.max(self.names + SIGN + if self.vars.is_empty() { 0.0 } else { 90.0 });
    }

    /// Makes a unit as long upwards as sideways, so that circles stay round and angles true.
    pub fn even(&mut self) {
        let (ux, uy) = ((self.xs[1] - self.xs[0]) / self.w, (self.ys[1] - self.ys[0]) / self.h);
        let (r, k) = if ux < uy { (&mut self.xs, uy / ux) } else { (&mut self.ys, ux / uy) };
        let (mid, half) = ((r[0] + r[1]) / 2.0, (r[1] - r[0]) / 2.0 * k);
        *r = [mid - half, mid + half];
    }

    fn values(&self) -> Vec<f64> {
        // Two free places: `x` of a plot and `s` of a trace.
        [0.0, 0.0].into_iter().chain(self.vars.iter().map(|v| v.value)).collect()
    }
    fn px(&self, x: f64) -> f64 { self.x + (x - self.xs[0]) / (self.xs[1] - self.xs[0]) * self.w }
    fn py(&self, y: f64) -> f64 { self.y + (self.ys[1] - y) / (self.ys[1] - self.ys[0]) * self.h }
    /// On the page, never outside the drawing.
    fn point(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let (x, y) = (self.px(x), self.py(y));
        (!x.is_nan() && !y.is_nan()).then(|| (x.clamp(self.x, self.x + self.w), y.clamp(self.y, self.y + self.h)))
    }

    fn row(&self, i: usize) -> (f64, f64, f64) {
        let y = self.y + self.h + 8.0 + ROW * (i as f64 + 0.5);
        (self.x + if self.run == Some(i) { SIGN } else { 7.0 }, self.x + self.w - self.names, y)
    }

    pub fn hit(&self, x: f64, y: f64) -> Option<Hit> {
        if x < self.x - 10.0 || x > self.x + self.w {
            return None;
        }
        (0..self.vars.len()).find(|&i| (y - self.row(i).2).abs() <= ROW / 2.0).map(|i| {
            if self.run == Some(i) && x < self.x + SIGN - 4.0 { Hit::Play } else { Hit::Value(i) }
        })
    }

    /// Moves a value to where the tip is. Whether it changed.
    pub fn slide(&mut self, i: usize, x: f64) -> bool {
        let (a, b, _) = self.row(i);
        let Some(v) = self.vars.get_mut(i) else { return false };
        let old = v.value;
        v.set(v.from + ((x - a) / (b - a)).clamp(0.0, 1.0) * (v.to - v.from));
        v.value != old
    }

    /// Lets the running value go on for `ms`; it starts again at its end.
    pub fn advance(&mut self, ms: f64) {
        let Some(v) = self.run.and_then(|i| self.vars.get_mut(i)) else { return };
        let span = v.to - v.from;
        let mut at = v.value + span * ms / 1000.0 / self.seconds;
        if at > v.to {
            at = v.from + (at - v.to) % span;
        }
        v.value = at; // between steps too: it moves smoothly
    }

    /// Its strokes on the page.
    pub fn strokes(&self, group: usize, size: f64, pen: f64, seed: u64, playing: bool) -> Vec<Ghost> {
        let mut out: Vec<Ghost> = Vec::new();
        let mut n = 0u64;
        let color = std::cell::RefCell::new(super::ink::both(self.tint));
        let mut push = |s: hand::Stroke, width: f64| {
            if s.xy.len() >= 4 {
                out.push(Ghost { group, xy: s.xy, p: s.p, width, color: color.borrow().clone(), shown: 0 });
            }
        };
        let mut next = || {
            n += 1;
            seed.wrapping_add(n * 104_729)
        };
        let text = |t: &str, x: f64, y: f64, seed: u64, push: &mut dyn FnMut(hand::Stroke, f64)| {
            let w = hand::write(t, size * 0.92, 1e4, seed);
            // Beside the point, and inside the drawing.
            let (x, y) = (x.min(self.x + self.w - w.w).max(self.x), y.min(self.y + self.size().1 - w.h).max(self.y));
            for mut s in w.strokes {
                for q in s.xy.chunks_exact_mut(2) {
                    q[0] += x;
                    q[1] += y;
                }
                push(s, pen);
            }
        };
        let arrow = |tip: (f64, f64), from: (f64, f64), k: f64, seed: u64| {
            let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
            let d = jsmath::hypot(dx, dy);
            (d > 0.5).then(|| {
                let (dx, dy) = (dx / d * k, dy / d * k);
                hand::trace(&[(tip.0 - dx * 0.85 - dy * 0.5, tip.1 - dy * 0.85 + dx * 0.5), tip, (tip.0 - dx * 0.85 + dy * 0.5, tip.1 - dy * 0.85 - dx * 0.5)], false, seed)
            })
        };
        if self.axes {
            let thin = pen * 0.6;
            let (x0, y0) = (self.px(0.0_f64.clamp(self.xs[0], self.xs[1])), self.py(0.0_f64.clamp(self.ys[0], self.ys[1])));
            let (right, top) = ((self.x + self.w, y0), (x0, self.y));
            push(hand::trace(&[(self.x, y0), right], false, next()), thin);
            push(hand::trace(&[(x0, self.y + self.h), top], false, next()), thin);
            for (tip, from) in [(right, (self.x, y0)), (top, (x0, self.y + self.h))] {
                if let Some(s) = arrow(tip, from, size * 0.8, next()) {
                    push(s, thin);
                }
            }
            // A mark and a number at two or three round values of each axis.
            for (range, across) in [(self.xs, true), (self.ys, false)] {
                let step = round_step((range[1] - range[0]) / 3.2);
                let mut v = (range[0] / step).ceil() * step;
                while v < range[1] - step * 0.35 {
                    if v.abs() > step * 0.01 && v > range[0] + step * 0.1 {
                        let (x, y) = if across { (self.px(v), y0) } else { (x0, self.py(v)) };
                        push(hand::trace(&if across { [(x, y - 3.0), (x, y + 3.0)] } else { [(x - 3.0, y), (x + 3.0, y)] }, false, next()), thin);
                        let w = hand::write(&short(v), size * 0.62, 1e4, next());
                        let (dx, dy) = if across { (x - w.w / 2.0, y + 3.0) } else { (x + 5.0, y - w.h / 2.0) };
                        for mut s in w.strokes {
                            for q in s.xy.chunks_exact_mut(2) {
                                q[0] += dx;
                                q[1] += dy;
                            }
                            push(s, thin);
                        }
                    }
                    v += step;
                }
            }
        }
        let mut vals = self.values();
        for (i, shape) in self.shapes.iter().enumerate() {
            *color.borrow_mut() = super::ink::both(self.tints.get(i).copied().flatten().or(self.tint));
            match shape {
                Shape::Plot(f) => {
                    let steps = (self.w / 2.5).clamp(20.0, 400.0) as usize;
                    let pts: Vec<(f64, f64)> = (0..=steps).map(|i| {
                        let x = self.xs[0] + (self.xs[1] - self.xs[0]) * i as f64 / steps as f64;
                        vals[0] = x;
                        (self.px(x), self.py(f.at(&vals)))
                    }).collect();
                    for run in self.runs(&pts) {
                        push(hand::trace(&run, true, next()), pen * 1.15);
                    }
                }
                Shape::Trace(fx, fy, a, b) => {
                    let pts: Vec<(f64, f64)> = (0..=160).map(|i| {
                        vals[1] = a + (b - a) * i as f64 / 160.0;
                        (self.px(fx.at(&vals)), self.py(fy.at(&vals)))
                    }).collect();
                    for run in self.runs(&pts) {
                        push(hand::trace(&run, true, next()), pen * 1.15);
                    }
                }
                Shape::Path { points, smooth, head } => {
                    let pts: Vec<(f64, f64)> = points.iter().filter_map(|p| self.point(p.0.at(&vals), p.1.at(&vals))).collect();
                    let seed = next();
                    if pts.len() < 2 || pts.windows(2).all(|q| q[0] == q[1]) {
                        continue;
                    }
                    push(hand::trace(&pts, *smooth, seed), pen);
                    if *head {
                        if let Some(s) = arrow(pts[pts.len() - 1], pts[pts.len() - 2], size, seed ^ 3) {
                            push(s, pen);
                        }
                    }
                }
                Shape::Circle(c) => {
                    let v = [c[0].at(&vals), c[1].at(&vals), c[2].at(&vals).abs(), c[3].at(&vals).abs()];
                    let seed = next();
                    let (x, y) = (self.px(v[0]), self.py(v[1]));
                    let (rx, ry) = (v[2] * self.w / (self.xs[1] - self.xs[0]), v[3] * self.h / (self.ys[1] - self.ys[0]));
                    if ![x, y, rx, ry].iter().all(|v| v.is_finite()) {
                        continue;
                    }
                    // A dot is still a dot.
                    let (rx, ry) = (rx.max(1.2), ry.max(1.2));
                    if x - rx >= self.x && x + rx <= self.x + self.w && y - ry >= self.y && y + ry <= self.y + self.h {
                        push(if rx.max(ry) < 14.0 { ring(x, y, rx, ry) } else { hand::oval(x, y, rx, ry, seed) }, pen);
                    } else {
                        let pts: Vec<(f64, f64)> = (0..=96).map(|i| i as f64 * PI / 48.0).map(|t| (x + rx * jsmath::cos(t), y + ry * jsmath::sin(t))).collect();
                        for run in self.runs(&pts) {
                            push(hand::trace(&run, true, seed), pen);
                        }
                    }
                }
                Shape::Text(parts, x, y) => {
                    let t: String = parts.iter().map(|p| match p { Part::Text(t) => t.clone(), Part::Value(e) => short(e.at(&vals)) }).collect();
                    let seed = next();
                    if let Some((x, y)) = self.point(x.at(&vals), y.at(&vals)) {
                        text(&t, x, y, seed, &mut push);
                    }
                }
            }
        }
        *color.borrow_mut() = super::ink::both(self.tint);
        for (i, v) in self.vars.iter().enumerate() {
            let (a, b, y) = self.row(i);
            push(hand::trace(&[(a, y), (b, y)], false, next()), pen * 0.7);
            let at = a + (v.value - v.from) / (v.to - v.from) * (b - a);
            push(ring(at, y, 6.0, 6.0), pen);
            push(ring(at, y, 2.2, 2.2), pen * 1.6);
            text(&label(v, v.value), b + 12.0, y - size * 1.25, next(), &mut push);
            let seed = next();
            if self.run == Some(i) {
                let x = self.x + 2.0;
                if playing {
                    push(hand::trace(&[(x + 2.0, y - 6.0), (x + 2.0, y + 6.0)], false, seed), pen);
                    push(hand::trace(&[(x + 9.0, y - 6.0), (x + 9.0, y + 6.0)], false, seed ^ 5), pen);
                } else {
                    push(hand::trace(&[(x, y - 7.0), (x + 12.0, y), (x, y + 7.0), (x, y - 7.0)], false, seed), pen);
                }
            }
        }
        out
    }

    /// The parts of a line of points that are inside the drawing, cut at its edge, at gaps and at jumps.
    fn runs(&self, pts: &[(f64, f64)]) -> Vec<Vec<(f64, f64)>> {
        let (x0, x1, y0, y1) = (self.x, self.x + self.w, self.y, self.y + self.h);
        let inside = |p: &(f64, f64)| p.0 >= x0 - 0.01 && p.0 <= x1 + 0.01 && p.1 >= y0 && p.1 <= y1;
        // Where the way from `a` (inside) to `b` (outside) leaves.
        let edge = |a: (f64, f64), b: (f64, f64)| {
            let mut t = 1.0f64;
            for (p, q, lo, hi) in [(a.0, b.0, x0, x1), (a.1, b.1, y0, y1)] {
                if q > hi { t = t.min((hi - p) / (q - p)) }
                if q < lo { t = t.min((lo - p) / (q - p)) }
            }
            (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
        };
        let good = |p: &(f64, f64)| p.0.is_finite() && p.1.is_finite();
        let mut out: Vec<Vec<(f64, f64)>> = Vec::new();
        let mut run: Vec<(f64, f64)> = Vec::new();
        let mut last: Option<(f64, f64)> = None;
        for p in pts {
            let jump = last.is_some_and(|l| (l.1 - p.1).abs() > self.h * 1.5 || (l.0 - p.0).abs() > self.w);
            if !good(p) || jump {
                out.push(std::mem::take(&mut run));
                last = None;
            }
            if !good(p) {
                continue;
            }
            match (inside(p), last) {
                (true, Some(l)) if !inside(&l) => run.extend([edge(*p, l), *p]),
                (true, _) => run.push(*p),
                (false, Some(l)) if inside(&l) => {
                    run.push(edge(l, *p));
                    out.push(std::mem::take(&mut run));
                }
                _ => {}
            }
            last = Some(*p);
        }
        out.push(run);
        out.retain(|r| r.len() > 1);
        out
    }
}

/// 1, 2 or 5 times a power of ten, near `v`.
fn round_step(v: f64) -> f64 {
    let mut p = 1.0;
    while p > v && p > 1e-9 { p /= 10.0 }
    while p * 10.0 <= v { p *= 10.0 }
    p * if v / p >= 5.0 { 5.0 } else if v / p >= 2.0 { 2.0 } else { 1.0 }
}

// ---- a piece on the page ----------------------------------------------------------------------------------------

pub enum Kind {
    Live(Live),
    /// What appears when it is touched.
    Cover(Vec<Ghost>),
}

/// A part of the answer that reacts to touch; `group` is its item, whose strokes it owns.
pub struct Piece {
    pub group: usize,
    pub kind: Kind,
    /// Its box on the page.
    pub area: [f64; 4],
    pub size: f64,
    pub pen: f64,
    pub seed: u64,
    /// Milliseconds it goes on moving by itself.
    pub left: f64,
}

impl Piece {
    pub fn strokes(&self) -> Vec<Ghost> {
        match &self.kind {
            Kind::Live(l) => l.strokes(self.group, self.size, self.pen, self.seed, self.left > 0.0),
            Kind::Cover(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(t: &str, x: f64) -> f64 { Expr::parse(t, &["x", "s", "a"]).map_or(f64::INFINITY, |e| e.at(&[x, 0.0, 3.0])) }

    #[test]
    fn formulas() {
        for (t, x, want) in [
            ("2x + 1", 3.0, 7.0), ("-x^2", 3.0, -9.0), ("2^-1", 0.0, 0.5), ("2^3^2", 0.0, 512.0), ("a(x+1)", 1.0, 6.0), ("(x-1)(x+1)", 3.0, 8.0), ("6/2*3", 0.0, 9.0), ("1-2-3", 0.0, -4.0),
            ("sin(pi/2)", 0.0, 1.0), ("2 sin(x)", PI / 6.0, 1.0), ("cos(π)", 0.0, -1.0), ("sqrt(x)", 16.0, 4.0), ("ln(e)", 0.0, 1.0), ("log(1000)", 0.0, 3.0), ("ln(0.001)", 0.0, -6.907755278982137),
            ("asin(1)", 0.0, PI / 2.0), ("acos(-1)", 0.0, PI), ("tan(pi/4)", 0.0, 1.0), ("max(x, a)", 1.0, 3.0), ("min(x,a)", 1.0, 1.0), ("abs(−x)", 2.0, 2.0), ("x²", 5.0, 25.0), ("3·x", 2.0, 6.0), ("exp(1)", 0.0, E),
        ] {
            assert!((eval(t, x) - want).abs() < 1e-12, "{t} = {}", eval(t, x));
        }
        for t in ["", "2+", "foo", "sin x", "sin()", "(1", "1)", "x**2", "alert(1)", "max(1)", "1..2", "x;1"] {
            assert_eq!(Expr::parse(t, &["x"]), None, "{t}");
        }
        assert_eq!(Expr::parse(&"(".repeat(200), &[]), None);
        assert_eq!(Expr::parse(&"-".repeat(200), &[]), None);
        assert!(eval("ln(-1)", 0.0).is_nan() && eval("sqrt(-1)", 0.0).is_nan());
    }

    fn live() -> Live {
        let e = |t: &str| Expr::parse(t, &["x", "s", "a"]).unwrap();
        Live {
            x: 100.0, y: 200.0, w: 300.0, h: 200.0, xs: [-5.0, 5.0], ys: [-3.0, 3.0], axes: true,
            vars: vec![Var { name: "a".into(), from: -2.0, to: 2.0, step: 0.5, value: 1.0 }], run: Some(0), seconds: 4.0, names: 78.0,
            shapes: vec![
                Shape::Plot(e("a*x^2")), Shape::Plot(e("1/x")), Shape::Trace(e("cos(s)"), e("sin(s)"), 0.0, 6.3), Shape::Circle([e("a"), e("9"), e("1"), e("1")]),
                Shape::Path { points: vec![(e("0"), e("0")), (e("a"), e("99"))], smooth: false, head: true }, Shape::Text(parts("area {a*2} {zzz}", &["x", "s", "a"]), e("4.9"), e("a")),
            ],
            tint: None,
            tints: Vec::new(),
        }
    }

    #[test]
    fn everything_stays_in_its_box_at_every_value() {
        let mut l = live();
        let (w, h) = l.size();
        for i in 0..=40 {
            l.slide(0, 100.0 + i as f64 * 8.0);
            for g in l.strokes(3, 9.0, 2.0, 77, i % 2 == 0) {
                let b = ihn_core::geom::bounds(&g.xy);
                assert!(b[0] > 100.0 - 12.0 && b[1] > 200.0 - 12.0 && b[2] < 100.0 + w + 12.0 && b[3] < 200.0 + h + 12.0, "{b:?} at {i}");
                assert!(g.group == 3 && g.p.len() * 2 == g.xy.len() && g.xy.iter().all(|v| v.is_finite()));
            }
        }
    }

    #[test]
    fn values_move_under_the_tip_and_by_themselves() {
        let mut l = live();
        let (a, b, y) = l.row(0);
        assert_eq!((l.hit(a + 50.0, y), l.hit(103.0, y), l.hit(200.0, 300.0), l.hit(500.0, y)), (Some(Hit::Value(0)), Some(Hit::Play), None, None));
        assert!(l.slide(0, a) && l.vars[0].value == -2.0);
        assert!(l.slide(0, b + 90.0) && l.vars[0].value == 2.0 && !l.slide(0, b));
        l.slide(0, a + (b - a) * 0.6);
        assert_eq!(l.vars[0].value, 0.5, "to its steps");
        l.advance(1000.0);
        assert_eq!(l.vars[0].value, 1.5);
        l.advance(1000.0);
        assert_eq!(l.vars[0].value, -1.5, "round again");
    }

    #[test]
    fn units_even_out() {
        let mut l = live();
        l.even();
        assert_eq!((l.xs, l.ys), ([-5.0, 5.0], [-10.0 / 3.0, 10.0 / 3.0]));
        assert_eq!([0.7, 3.0, 26.0, 0.03].map(round_step), [0.5, 2.0, 20.0, 0.02]);
        assert_eq!(parts("a {1+1} $\\frac{1}{2}$", &[]).len(), 5);
        assert_eq!(parts("v = $ {1+1}", &[]).len(), 3);
    }
}
