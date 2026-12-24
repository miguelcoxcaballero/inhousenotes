//! Parsers of component values: lengths with `calc()`, colours, gradients, shadows, transforms, times and easings.
use super::token::{Tok, Unit};
use crate::computed::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// What relative units and `currentColor` resolve against.
#[derive(Clone, Copy, Debug)]
pub struct Env {
    pub em: f64,
    pub rem: f64,
    pub vw: f64,
    pub vh: f64,
    /// Content width of the nearest `container-type: inline-size` ancestor; `None`: the small viewport.
    pub cq: Option<f64>,
    pub dpr: f64,
    pub color: Rgba,
}
impl Default for Env {
    fn default() -> Env { Env { em: 16.0, rem: 16.0, vw: 412.0, vh: 915.0, cq: None, dpr: 1.0, color: Rgba::BLACK } }
}
impl Env {
    fn px(&self, v: f64, u: Unit) -> Option<f64> {
        use Unit::*;
        Some(match u {
            Px => v, Em => v * self.em, Rem => v * self.rem, Ex | Ch => v * self.em * 0.5,
            Vw => v * self.vw / 100.0, Vh | Svh | Dvh => v * self.vh / 100.0,
            Vmin => v * self.vw.min(self.vh) / 100.0, Vmax => v * self.vw.max(self.vh) / 100.0,
            Cqi | Cqw => v * self.cq.unwrap_or(self.vw) / 100.0,
            Pt => v * 4.0 / 3.0, Pc => v * 16.0, In => v * 96.0, Cm => v * 96.0 / 2.54, Mm => v * 96.0 / 25.4,
            _ => return None,
        })
    }
}

/// A cursor over the tokens of one value.
#[derive(Clone, Copy)]
pub struct Cur<'a> { pub t: &'a [Tok], pub i: usize, pub env: &'a Env }

/// The type and value of a `calc()` expression.
#[derive(Clone, Debug, PartialEq)]
enum V { Num(f64), Len(Calc), Deg(f64), Ms(f64) }

fn linear(px: f64, pct: f64) -> V { V::Len(Calc::Linear { px: px as f32, pct: pct as f32 }) }
fn add(a: V, b: V, k: f64) -> Option<V> {
    Some(match (a, b) {
        (V::Num(a), V::Num(b)) => V::Num(a + b * k),
        (V::Deg(a), V::Deg(b)) => V::Deg(a + b * k),
        (V::Ms(a), V::Ms(b)) => V::Ms(a + b * k),
        (V::Len(a), V::Len(b)) => match (a, scale(b, k)) {
            (Calc::Linear { px, pct }, Calc::Linear { px: x, pct: p }) => V::Len(Calc::Linear { px: px + x, pct: pct + p }),
            (a, b) => V::Len(Calc::Add(Box::new(a), Box::new(b))),
        },
        _ => return None,
    })
}
fn scale(a: Calc, k: f64) -> Calc {
    match a {
        Calc::Linear { px, pct } => Calc::Linear { px: (px as f64 * k) as f32, pct: (pct as f64 * k) as f32 },
        a if k == 1.0 => a,
        a => Calc::Mul(Box::new(a), k as f32),
    }
}
fn times(a: V, k: f64) -> V {
    match a { V::Num(a) => V::Num(a * k), V::Deg(a) => V::Deg(a * k), V::Ms(a) => V::Ms(a * k), V::Len(a) => V::Len(scale(a, k)) }
}
fn pick(v: Vec<V>, max: bool) -> Option<V> {
    let fold = |it: &mut dyn Iterator<Item = f64>| it.reduce(|a, b| if max { a.max(b) } else { a.min(b) });
    Some(match v.first()? {
        V::Num(_) => V::Num(fold(&mut v.iter().filter_map(|x| if let V::Num(n) = x { Some(*n) } else { None }))?),
        V::Deg(_) => V::Deg(fold(&mut v.iter().filter_map(|x| if let V::Deg(n) = x { Some(*n) } else { None }))?),
        V::Ms(_) => V::Ms(fold(&mut v.iter().filter_map(|x| if let V::Ms(n) = x { Some(*n) } else { None }))?),
        V::Len(_) => {
            let c: Vec<Calc> = v.into_iter().filter_map(|x| if let V::Len(c) = x { Some(c) } else { None }).collect();
            if c.iter().all(|c| matches!(c, Calc::Linear { pct, .. } if *pct == 0.0)) {
                linear(fold(&mut c.iter().map(|c| c.resolve(0.0) as f64))?, 0.0)
            } else if c.iter().all(|c| matches!(c, Calc::Linear { px, .. } if *px == 0.0)) {
                // Only percentages: reference sizes are not negative.
                linear(0.0, fold(&mut c.iter().map(|c| c.resolve(1.0) as f64))?)
            } else { V::Len(if max { Calc::Max(c) } else { Calc::Min(c) }) }
        }
    })
}
/// `Calc` for the life of the process (the distinct expressions of the stylesheets, times the viewports seen).
pub fn intern(c: Calc) -> Len {
    if let Calc::Linear { px, pct } = c {
        if pct == 0.0 { return Len::Px(px) }
        if px == 0.0 { return Len::Pct(pct) }
    }
    thread_local!(static SEEN: RefCell<HashMap<Vec<u32>, &'static Calc>> = RefCell::default());
    fn key(c: &Calc, k: &mut Vec<u32>) {
        match c {
            Calc::Linear { px, pct } => k.extend([1, px.to_bits(), pct.to_bits()]),
            Calc::Add(a, b) => { k.push(2); key(a, k); key(b, k) }
            Calc::Mul(a, v) => { k.extend([3, v.to_bits()]); key(a, k) }
            Calc::Min(v) => { k.extend([4, v.len() as u32]); v.iter().for_each(|c| key(c, k)) }
            Calc::Max(v) => { k.extend([5, v.len() as u32]); v.iter().for_each(|c| key(c, k)) }
        }
    }
    let mut k = Vec::with_capacity(12);
    key(&c, &mut k);
    SEEN.with_borrow_mut(|m| Len::Calc(*m.entry(k).or_insert_with(|| Box::leak(Box::new(c)))))
}

impl<'a> Cur<'a> {
    pub fn new(t: &'a [Tok], env: &'a Env) -> Cur<'a> { Cur { t, i: 0, env } }
    pub fn peek(&self) -> Option<&'a Tok> { self.t.get(self.i) }
    pub fn next(&mut self) -> Option<&'a Tok> { let t = self.t.get(self.i); self.i += 1; t }
    pub fn done(&self) -> bool { self.i >= self.t.len() }
    pub fn eat(&mut self, t: &Tok) -> bool { let ok = self.peek() == Some(t); if ok { self.i += 1 } ok }
    pub fn comma(&mut self) -> bool { self.eat(&Tok::Comma) }
    /// The next token if it is an identifier.
    pub fn ident(&mut self) -> Option<&'static str> { if let Some(Tok::Ident(s)) = self.peek() { self.i += 1; Some(s) } else { None } }
    pub fn peek_ident(&self) -> Option<&'static str> { if let Some(Tok::Ident(s)) = self.peek() { Some(s) } else { None } }
    pub fn is(&mut self, s: &str) -> bool { let ok = self.peek_ident() == Some(s); if ok { self.i += 1 } ok }
    /// Runs `f` and restores the cursor when it fails.
    pub fn attempt<T>(&mut self, f: impl FnOnce(&mut Cur<'a>) -> Option<T>) -> Option<T> {
        let at = self.i;
        let r = f(self);
        if r.is_none() { self.i = at }
        r
    }
    /// The arguments of a function whose `Func` token was just read; the cursor moves past `)`.
    pub fn args(&mut self) -> Cur<'a> {
        let start = self.i;
        let mut depth = 1;
        while let Some(t) = self.t.get(self.i) {
            match t { Tok::Func(_) | Tok::Open => depth += 1, Tok::Close => depth -= 1, _ => {} }
            self.i += 1;
            if depth == 0 { return Cur { t: &self.t[start..self.i - 1], i: 0, env: self.env } }
        }
        Cur { t: &self.t[start..], i: 0, env: self.env }
    }

    fn sum(&mut self) -> Option<V> {
        let mut a = self.product()?;
        loop {
            let k = match self.peek() { Some(Tok::Delim('+')) => 1.0, Some(Tok::Delim('-')) => -1.0, _ => return Some(a) };
            self.i += 1;
            a = add(a, self.product()?, k)?;
        }
    }
    fn product(&mut self) -> Option<V> {
        let mut a = self.atom()?;
        loop {
            match self.peek() {
                Some(Tok::Delim('*')) => {
                    self.i += 1;
                    a = match (a, self.atom()?) { (V::Num(k), b) => times(b, k), (a, V::Num(k)) => times(a, k), _ => return None };
                }
                Some(Tok::Slash) => { self.i += 1; let V::Num(k) = self.atom()? else { return None }; a = times(a, 1.0 / k) }
                _ => return Some(a),
            }
        }
    }
    fn atom(&mut self) -> Option<V> {
        Some(match self.next()? {
            Tok::Num(v) => V::Num(*v),
            Tok::Pct(p) => linear(0.0, p / 100.0),
            Tok::Dim(v, u) => match u {
                Unit::Deg => V::Deg(*v), Unit::Rad => V::Deg(v.to_degrees()), Unit::Turn => V::Deg(v * 360.0), Unit::Grad => V::Deg(v * 0.9),
                Unit::S => V::Ms(v * 1000.0), Unit::Ms => V::Ms(*v),
                u => linear(self.env.px(*v, *u)?, 0.0),
            },
            Tok::Open => { let mut a = self.args(); let v = a.sum()?; if !a.done() { return None } v }
            Tok::Func(f) => {
                let mut a = self.args();
                let list = |a: &mut Cur| -> Option<Vec<V>> { let mut v = vec![a.sum()?]; while a.comma() { v.push(a.sum()?) } a.done().then_some(v) };
                match *f {
                    "calc" | "-webkit-calc" => { let v = a.sum()?; if !a.done() { return None } v }
                    "min" => pick(list(&mut a)?, false)?,
                    "max" => pick(list(&mut a)?, true)?,
                    "clamp" => { let v = list(&mut a)?; let [lo, v, hi] = <[V; 3]>::try_from(v).ok()?; pick(vec![lo, pick(vec![v, hi], false)?], true)? }
                    _ => return None,
                }
            }
            _ => return None,
        })
    }
    pub fn num(&mut self) -> Option<f64> { self.attempt(|c| if let V::Num(v) = c.atom()? { Some(v) } else { None }) }
    /// A number or a percentage as a fraction.
    pub fn frac(&mut self) -> Option<f64> {
        if let Some(Tok::Pct(p)) = self.peek() { self.i += 1; return Some(p / 100.0) }
        self.num()
    }
    pub fn deg(&mut self) -> Option<f64> { self.attempt(|c| match c.atom()? { V::Deg(v) => Some(v), V::Num(0.0) => Some(0.0), _ => None }) }
    pub fn ms(&mut self) -> Option<f64> { self.attempt(|c| if let V::Ms(v) = c.atom()? { Some(v) } else { None }) }
    /// `<length-percentage>`; `0` without a unit is a length.
    pub fn len(&mut self) -> Option<Len> {
        // `0%` stays a percentage: against an unknown height it is not zero.
        if let Some(Tok::Pct(p)) = self.peek() { self.i += 1; return Some(Len::Pct((*p / 100.0) as f32)) }
        self.attempt(|c| match c.atom()? { V::Len(v) => Some(intern(v)), V::Num(0.0) => Some(Len::ZERO), _ => None })
    }
    pub fn px(&mut self) -> Option<f32> { self.attempt(|c| if let Len::Px(v) = c.len()? { Some(v) } else { None }) }

    pub fn color(&mut self) -> Option<Rgba> { self.attempt(|c| c.color_()) }
    fn color_(&mut self) -> Option<Rgba> {
        match self.next()? {
            Tok::Hash(h) => hex(h),
            Tok::Ident(s) => if s.eq_ignore_ascii_case("currentcolor") { Some(self.env.color) } else { named(s) },
            Tok::Func(f) => {
                let mut a = self.args();
                match *f {
                    "rgb" | "rgba" => {
                        let mut v = [0.0; 3];
                        for (i, v) in v.iter_mut().enumerate() {
                            if i > 0 { a.comma(); }
                            *v = if let Some(Tok::Pct(p)) = a.peek() { a.i += 1; p * 2.55 } else { a.num()? };
                        }
                        let alpha = if a.comma() || a.eat(&Tok::Slash) { a.frac()? } else { 1.0 };
                        a.done().then(|| rgba(v[0], v[1], v[2], alpha))
                    }
                    "hsl" | "hsla" => {
                        let h = a.deg().or_else(|| a.num())?;
                        a.comma();
                        let s = a.frac()?;
                        a.comma();
                        let l = a.frac()?;
                        let alpha = if a.comma() || a.eat(&Tok::Slash) { a.frac()? } else { 1.0 };
                        let k = |n: f64| (n + h / 30.0).rem_euclid(12.0);
                        let m = s * l.min(1.0 - l);
                        let ch = |n: f64| (l - m * (k(n) - 3.0).min(9.0 - k(n)).clamp(-1.0, 1.0)) * 255.0;
                        a.done().then(|| rgba(ch(0.0), ch(8.0), ch(4.0), alpha))
                    }
                    // As `getComputedStyle` prints mixed colours.
                    "color" => {
                        if !a.is("srgb") { return None }
                        let v = [a.num()?, a.num()?, a.num()?];
                        let alpha = if a.eat(&Tok::Slash) { a.frac()? } else { 1.0 };
                        a.done().then(|| rgba(v[0] * 255.0, v[1] * 255.0, v[2] * 255.0, alpha))
                    }
                    "color-mix" => {
                        if !(a.is("in") && a.is("srgb") && a.comma()) { return None }
                        let part = |a: &mut Cur<'a>| -> Option<(Rgba, Option<f64>)> {
                            let pct = |a: &mut Cur| if let Some(Tok::Pct(p)) = a.peek() { a.i += 1; Some(p / 100.0) } else { None };
                            let p = pct(a);
                            let c = a.color()?;
                            Some((c, p.or_else(|| pct(a))))
                        };
                        let (c1, p1) = part(&mut a)?;
                        if !a.comma() { return None }
                        let (c2, p2) = part(&mut a)?;
                        if !a.done() { return None }
                        let (p1, p2) = match (p1, p2) { (None, None) => (0.5, 0.5), (Some(p), None) => (p, 1.0 - p), (None, Some(p)) => (1.0 - p, p), (Some(a), Some(b)) => (a, b) };
                        let sum = p1 + p2;
                        if sum <= 0.0 { return None }
                        Some(mix(c1, c2, p2 / sum, sum.min(1.0)))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// `none` or a comma-separated shadow list; `text`: no spread and no `inset`.
    pub fn shadows(&mut self, text: bool) -> Option<Vec<Shadow>> {
        if self.is("none") { return Some(vec![]) }
        let mut out = vec![];
        loop {
            let (mut inset, mut color, mut len) = (false, None, vec![]);
            while !self.done() && self.peek() != Some(&Tok::Comma) {
                if !text && self.is("inset") { inset = true }
                else if let Some(v) = self.px() { len.push(v) }
                else { color = Some(self.color()?) }
            }
            if len.len() < 2 || len.len() > if text { 3 } else { 4 } { return None }
            let g = |i: usize| len.get(i).copied().unwrap_or(0.0);
            out.push(Shadow { dx: g(0), dy: g(1), blur: g(2), spread: g(3), color: color.unwrap_or(self.env.color), inset });
            if !self.comma() { return Some(out) }
        }
    }

    pub fn gradient(&mut self) -> Option<Gradient> {
        self.attempt(|c| {
            let Tok::Func(f @ ("linear-gradient" | "-webkit-linear-gradient" | "repeating-linear-gradient")) = c.next()? else { return None };
            let mut a = c.args();
            let mut angle = Angle::Deg(180.0);
            if let Some(d) = a.deg() { angle = Angle::Deg(d as f32); if !a.comma() { return None } }
            else if a.is("to") {
                let (mut x, mut y) = (0i8, 0i8);
                while let Some(s) = a.ident() { match s { "left" => x = -1, "right" => x = 1, "top" => y = -1, "bottom" => y = 1, _ => return None } }
                angle = match (x, y) { (0, -1) => Angle::Deg(0.0), (1, 0) => Angle::Deg(90.0), (0, 1) => Angle::Deg(180.0), (-1, 0) => Angle::Deg(270.0), _ => Angle::Corner(x, y) };
                if !a.comma() { return None }
            }
            let mut stops = vec![];
            loop {
                let color = a.color()?;
                let at = a.len();
                stops.push(Stop { color, at });
                if let Some(at) = at.and_then(|_| a.len()) { stops.push(Stop { color, at: Some(at) }) }
                if !a.comma() { break }
            }
            (a.done() && stops.len() > 1).then_some(Gradient { angle, stops, repeating: f.starts_with("repeating") })
        })
    }

    pub fn transform(&mut self) -> Option<Vec<Xf>> {
        if self.is("none") { return Some(vec![]) }
        let mut out = vec![];
        while let Some(Tok::Func(f)) = self.peek() {
            self.i += 1;
            let mut a = self.args();
            let sep = |a: &mut Cur| a.comma();
            out.push(match *f {
                "translate" => { let x = a.len()?; Xf::Translate(x, if sep(&mut a) { a.len()? } else { Len::ZERO }, 0.0) }
                "translateX" | "translatex" => Xf::Translate(a.len()?, Len::ZERO, 0.0),
                "translateY" | "translatey" => Xf::Translate(Len::ZERO, a.len()?, 0.0),
                "translateZ" | "translatez" => Xf::Translate(Len::ZERO, Len::ZERO, a.px()?),
                "translate3d" => { let x = a.len()?; sep(&mut a); let y = a.len()?; sep(&mut a); Xf::Translate(x, y, a.px()?) }
                "scale" => { let x = a.frac()? as f32; Xf::Scale(x, if sep(&mut a) { a.frac()? as f32 } else { x }) }
                "scaleX" | "scalex" => Xf::Scale(a.frac()? as f32, 1.0),
                "scaleY" | "scaley" => Xf::Scale(1.0, a.frac()? as f32),
                "rotate" | "rotateZ" | "rotatez" => Xf::RotateZ(a.deg()? as f32),
                "rotateX" | "rotatex" => Xf::RotateX(a.deg()? as f32),
                "rotateY" | "rotatey" => Xf::RotateY(a.deg()? as f32),
                "rotate3d" => {
                    let mut v = [0.0; 3];
                    for v in &mut v { *v = a.num()?; sep(&mut a); }
                    let d = a.deg()? as f32;
                    match v { [x, 0.0, 0.0] if x != 0.0 => Xf::RotateX(d * x.signum() as f32), [0.0, y, 0.0] if y != 0.0 => Xf::RotateY(d * y.signum() as f32), [0.0, 0.0, z] if z != 0.0 => Xf::RotateZ(d * z.signum() as f32), _ => return None }
                }
                "skew" => { let x = a.deg()? as f32; Xf::Skew(x, if sep(&mut a) { a.deg()? as f32 } else { 0.0 }) }
                "skewX" | "skewx" => Xf::Skew(a.deg()? as f32, 0.0),
                "skewY" | "skewy" => Xf::Skew(0.0, a.deg()? as f32),
                "perspective" => Xf::Perspective(a.px()?),
                "matrix" => { let mut m = [0.0; 6]; for v in &mut m { *v = a.num()? as f32; sep(&mut a); } Xf::Matrix(m) }
                "matrix3d" => { let mut m = [0.0; 16]; for v in &mut m { *v = a.num()? as f32; sep(&mut a); } Xf::Matrix3d(Box::new(m)) }
                _ => return None,
            });
            if !a.done() { return None }
        }
        (!out.is_empty()).then_some(out)
    }

    pub fn filters(&mut self) -> Option<Vec<Filter>> {
        if self.is("none") { return Some(vec![]) }
        let mut out = vec![];
        while let Some(Tok::Func(f)) = self.peek() {
            self.i += 1;
            let mut a = self.args();
            let amount = |a: &mut Cur| if a.done() { Some(1.0) } else { a.frac().map(|v| v as f32) };
            out.push(match *f {
                "blur" => Filter::Blur(if a.done() { 0.0 } else { a.px()? }),
                "brightness" => Filter::Brightness(amount(&mut a)?),
                "saturate" => Filter::Saturate(amount(&mut a)?),
                "grayscale" => Filter::Grayscale(amount(&mut a)?.min(1.0)),
                "opacity" => Filter::Opacity(amount(&mut a)?.min(1.0)),
                "drop-shadow" => Filter::DropShadow(a.shadows(true)?.pop()?),
                _ => return None,
            });
            if !a.done() { return None }
        }
        (!out.is_empty()).then_some(out)
    }

    /// `background-position`, `object-position`, `transform-origin`: one or two components (a third, z, is dropped).
    pub fn position(&mut self) -> Option<(Len, Len)> {
        #[derive(Clone, Copy)]
        enum P { X(Len), Y(Len), Center, Any(Len) }
        let one = |c: &mut Cur| -> Option<P> {
            if let Some(s) = c.peek_ident() {
                let p = match s { "left" => P::X(Len::ZERO), "right" => P::X(Len::Pct(1.0)), "top" => P::Y(Len::ZERO), "bottom" => P::Y(Len::Pct(1.0)), "center" => P::Center, _ => return None };
                c.i += 1;
                return Some(p);
            }
            c.len().map(P::Any)
        };
        let half = Len::Pct(0.5);
        let mut v = vec![one(self)?];
        while v.len() < 4 { match one(self) { Some(p) => v.push(p), None => break } }
        let edge = |p: P| matches!(p, P::X(_) | P::Y(_));
        if v.len() > 2 && !v.iter().all(|p| matches!(p, P::Any(_))) {
            // `right 8px center`: offsets from the named edges.
            let from_end = |off: Len| Some(match off {
                Len::Px(p) => intern(Calc::Linear { px: -p, pct: 1.0 }), Len::Pct(p) => Len::Pct(1.0 - p),
                Len::Calc(c) => intern(Calc::Add(Box::new(Calc::Linear { px: 0.0, pct: 1.0 }), Box::new(Calc::Mul(Box::new(c.clone()), -1.0)))), _ => return None,
            });
            let (mut x, mut y, mut i) = (None, None, 0);
            while i < v.len() {
                let k = v[i];
                i += 1;
                let off = match v.get(i) { Some(P::Any(l)) if edge(k) => { i += 1; *l } _ => Len::ZERO };
                let at = |e: Len| if e == Len::ZERO { Some(off) } else { from_end(off) };
                match k {
                    P::X(e) => x = Some(at(e)?), P::Y(e) => y = Some(at(e)?),
                    P::Center => if x.is_none() && !v[i..].iter().any(|p| matches!(p, P::X(_))) { x = Some(half) } else { y = Some(half) },
                    P::Any(_) => return None,
                }
            }
            return Some((x.unwrap_or(half), y.unwrap_or(half)));
        }
        let one = |p: P| match p { P::X(l) | P::Y(l) | P::Any(l) => l, P::Center => half };
        Some(match (v[0], v.get(1).copied()) {
            (P::Y(l), None) => (half, l), (a, None) => (one(a), half),
            (a @ P::Y(_), Some(b)) | (a, Some(b @ P::X(_))) => (one(b), one(a)),
            (a, Some(b)) => (one(a), one(b)),
        })
    }

    pub fn easing(&mut self) -> Option<Easing> {
        self.attempt(|c| Some(match c.next()? {
            Tok::Ident(s) => match *s {
                "linear" => Easing::Linear,
                "ease" => Easing::EASE,
                "ease-in" => Easing::Bezier(0.42, 0.0, 1.0, 1.0),
                "ease-out" => Easing::Bezier(0.0, 0.0, 0.58, 1.0),
                "ease-in-out" => Easing::Bezier(0.42, 0.0, 0.58, 1.0),
                "step-start" => Easing::Steps(1, Jump::Start),
                "step-end" => Easing::Steps(1, Jump::End),
                _ => return None,
            },
            Tok::Func("cubic-bezier") => {
                let mut a = c.args();
                let mut v = [0.0; 4];
                for (i, v) in v.iter_mut().enumerate() { if i > 0 && !a.comma() { return None } *v = a.num()?; }
                Easing::Bezier(v[0].clamp(0.0, 1.0), v[1], v[2].clamp(0.0, 1.0), v[3])
            }
            Tok::Func("steps") => {
                let mut a = c.args();
                let n = a.num()? as u32;
                let j = if a.comma() { match a.ident()? { "start" | "jump-start" => Jump::Start, "end" | "jump-end" => Jump::End, "jump-none" => Jump::None, "jump-both" => Jump::Both, _ => return None } } else { Jump::End };
                Easing::Steps(n.max(1), j)
            }
            _ => return None,
        }))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Jump { Start, End, None, Both }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Easing { Linear, Bezier(f64, f64, f64, f64), Steps(u32, Jump) }
impl Easing {
    pub const EASE: Easing = Easing::Bezier(0.25, 0.1, 0.25, 1.0);
    /// `before`: the time is before the active interval (only matters to `steps`).
    pub fn at(&self, x: f64, before: bool) -> f64 {
        match *self {
            Easing::Linear => x,
            Easing::Bezier(x1, y1, x2, y2) => bezier(x1, y1, x2, y2, x),
            Easing::Steps(n, j) => {
                let n = n as f64;
                let mut s = (x * n).floor();
                if matches!(j, Jump::Start | Jump::Both) { s += 1.0 }
                if before && (x * n).fract() == 0.0 { s -= 1.0 }
                let jumps = match j { Jump::None => n - 1.0, Jump::Both => n + 1.0, _ => n };
                if x >= 0.0 { s = s.max(0.0) }
                if x <= 1.0 { s = s.min(jumps) }
                s / jumps
            }
        }
    }
}
/// `gfx::CubicBezier::Solve`, with its end-point gradients outside 0..1.
fn bezier(x1: f64, y1: f64, x2: f64, y2: f64, x: f64) -> f64 {
    let (cx, cy) = (3.0 * x1, 3.0 * y1);
    let (bx, by) = (3.0 * (x2 - x1) - cx, 3.0 * (y2 - y1) - cy);
    let (ax, ay) = (1.0 - cx - bx, 1.0 - cy - by);
    let sx = |t: f64| ((ax * t + bx) * t + cx) * t;
    let sy = |t: f64| ((ay * t + by) * t + cy) * t;
    if x < 0.0 { return x * if x1 > 0.0 { y1 / x1 } else if y1 == 0.0 && x2 > 0.0 { y2 / x2 } else { 0.0 } }
    if x > 1.0 { return 1.0 + (x - 1.0) * if x2 < 1.0 { (y2 - 1.0) / (x2 - 1.0) } else if y2 == 1.0 && x1 < 1.0 { (y1 - 1.0) / (x1 - 1.0) } else { 0.0 } }
    let mut t = x;
    for _ in 0..8 {
        let e = sx(t) - x;
        if e.abs() < 1e-7 { return sy(t) }
        let d = (3.0 * ax * t + 2.0 * bx) * t + cx;
        if d.abs() < 1e-6 { break }
        t -= e / d;
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    t = x;
    while hi - lo > 1e-7 { if sx(t) < x { lo = t } else { hi = t } t = (lo + hi) / 2.0; }
    sy(t)
}

fn byte(v: f64) -> u32 { v.round().clamp(0.0, 255.0) as u32 }
pub fn rgba(r: f64, g: f64, b: f64, a: f64) -> Rgba { Rgba(byte(a.clamp(0.0, 1.0) * 255.0) << 24 | byte(r) << 16 | byte(g) << 8 | byte(b)) }
pub fn parts(c: Rgba) -> [f64; 4] { [(c.0 >> 16 & 255) as f64, (c.0 >> 8 & 255) as f64, (c.0 & 255) as f64, (c.0 >> 24) as f64 / 255.0] }
/// Premultiplied interpolation from `a` to `b` at `t`; the alpha is multiplied by `alpha`.
pub fn mix(a: Rgba, b: Rgba, t: f64, alpha: f64) -> Rgba {
    let (x, y) = (parts(a), parts(b));
    let al = x[3] * (1.0 - t) + y[3] * t;
    if al <= 0.0 { return Rgba::TRANSPARENT }
    let ch = |i: usize| (x[i] * x[3] * (1.0 - t) + y[i] * y[3] * t) / al;
    rgba(ch(0), ch(1), ch(2), al * alpha)
}
fn hex(h: &str) -> Option<Rgba> {
    let v = u32::from_str_radix(h, 16).ok()?;
    let wide = |v: u32, n: u32| (0..n).fold(0, |r, i| r | (v >> (4 * i) & 15) * 17 << (8 * i));
    Some(Rgba(match h.len() {
        3 => 0xff00_0000 | wide(v, 3),
        4 => wide(v, 4).rotate_right(8),
        6 => 0xff00_0000 | v,
        8 => v.rotate_right(8),
        _ => return None,
    }))
}
fn named(s: &str) -> Option<Rgba> {
    if s == "transparent" { return Some(Rgba::TRANSPARENT) }
    let s = s.to_ascii_lowercase();
    NAMED.binary_search_by(|x| x.0.cmp(&s)).ok().map(|i| Rgba(0xff00_0000 | NAMED[i].1))
}
#[rustfmt::skip]
static NAMED: [(&str, u32); 148] = [("aliceblue",0xf0f8ff),("antiquewhite",0xfaebd7),("aqua",0x00ffff),("aquamarine",0x7fffd4),("azure",0xf0ffff),("beige",0xf5f5dc),("bisque",0xffe4c4),("black",0),("blanchedalmond",0xffebcd),("blue",0x0000ff),("blueviolet",0x8a2be2),("brown",0xa52a2a),("burlywood",0xdeb887),("cadetblue",0x5f9ea0),("chartreuse",0x7fff00),("chocolate",0xd2691e),("coral",0xff7f50),("cornflowerblue",0x6495ed),("cornsilk",0xfff8dc),("crimson",0xdc143c),("cyan",0x00ffff),("darkblue",0x00008b),("darkcyan",0x008b8b),("darkgoldenrod",0xb8860b),("darkgray",0xa9a9a9),("darkgreen",0x006400),("darkgrey",0xa9a9a9),("darkkhaki",0xbdb76b),("darkmagenta",0x8b008b),("darkolivegreen",0x556b2f),("darkorange",0xff8c00),("darkorchid",0x9932cc),("darkred",0x8b0000),("darksalmon",0xe9967a),("darkseagreen",0x8fbc8f),("darkslateblue",0x483d8b),("darkslategray",0x2f4f4f),("darkslategrey",0x2f4f4f),("darkturquoise",0x00ced1),("darkviolet",0x9400d3),("deeppink",0xff1493),("deepskyblue",0x00bfff),("dimgray",0x696969),("dimgrey",0x696969),("dodgerblue",0x1e90ff),("firebrick",0xb22222),("floralwhite",0xfffaf0),("forestgreen",0x228b22),("fuchsia",0xff00ff),("gainsboro",0xdcdcdc),("ghostwhite",0xf8f8ff),("gold",0xffd700),("goldenrod",0xdaa520),("gray",0x808080),("green",0x008000),("greenyellow",0xadff2f),("grey",0x808080),("honeydew",0xf0fff0),("hotpink",0xff69b4),("indianred",0xcd5c5c),("indigo",0x4b0082),("ivory",0xfffff0),("khaki",0xf0e68c),("lavender",0xe6e6fa),("lavenderblush",0xfff0f5),("lawngreen",0x7cfc00),("lemonchiffon",0xfffacd),("lightblue",0xadd8e6),("lightcoral",0xf08080),("lightcyan",0xe0ffff),("lightgoldenrodyellow",0xfafad2),("lightgray",0xd3d3d3),("lightgreen",0x90ee90),("lightgrey",0xd3d3d3),("lightpink",0xffb6c1),("lightsalmon",0xffa07a),("lightseagreen",0x20b2aa),("lightskyblue",0x87cefa),("lightslategray",0x778899),("lightslategrey",0x778899),("lightsteelblue",0xb0c4de),("lightyellow",0xffffe0),("lime",0x00ff00),("limegreen",0x32cd32),("linen",0xfaf0e6),("magenta",0xff00ff),("maroon",0x800000),("mediumaquamarine",0x66cdaa),("mediumblue",0x0000cd),("mediumorchid",0xba55d3),("mediumpurple",0x9370db),("mediumseagreen",0x3cb371),("mediumslateblue",0x7b68ee),("mediumspringgreen",0x00fa9a),("mediumturquoise",0x48d1cc),("mediumvioletred",0xc71585),("midnightblue",0x191970),("mintcream",0xf5fffa),("mistyrose",0xffe4e1),("moccasin",0xffe4b5),("navajowhite",0xffdead),("navy",0x000080),("oldlace",0xfdf5e6),("olive",0x808000),("olivedrab",0x6b8e23),("orange",0xffa500),("orangered",0xff4500),("orchid",0xda70d6),("palegoldenrod",0xeee8aa),("palegreen",0x98fb98),("paleturquoise",0xafeeee),("palevioletred",0xdb7093),("papayawhip",0xffefd5),("peachpuff",0xffdab9),("peru",0xcd853f),("pink",0xffc0cb),("plum",0xdda0dd),("powderblue",0xb0e0e6),("purple",0x800080),("rebeccapurple",0x663399),("red",0xff0000),("rosybrown",0xbc8f8f),("royalblue",0x4169e1),("saddlebrown",0x8b4513),("salmon",0xfa8072),("sandybrown",0xf4a460),("seagreen",0x2e8b57),("seashell",0xfff5ee),("sienna",0xa0522d),("silver",0xc0c0c0),("skyblue",0x87ceeb),("slateblue",0x6a5acd),("slategray",0x708090),("slategrey",0x708090),("snow",0xfffafa),("springgreen",0x00ff7f),("steelblue",0x4682b4),("tan",0xd2b48c),("teal",0x008080),("thistle",0xd8bfd8),("tomato",0xff6347),("turquoise",0x40e0d0),("violet",0xee82ee),("wheat",0xf5deb3),("white",0xffffff),("whitesmoke",0xf5f5f5),("yellow",0xffff00),("yellowgreen",0x9acd32)];

/// `format('…')`-free text of a URL value.
pub fn image(c: &mut Cur) -> Option<BgImage> {
    if let Some(Tok::Url(u)) = c.peek() { c.i += 1; return Some(BgImage::Url(Rc::clone(u))) }
    c.gradient().map(BgImage::Gradient)
}

#[cfg(test)]
mod tests {
    use super::super::token::tokenize;
    use super::*;
    fn with<T>(s: &str, f: impl Fn(&mut Cur) -> Option<T>) -> Option<T> {
        let env = Env { em: 10.0, vw: 400.0, vh: 800.0, ..Env::default() };
        let t = tokenize(s);
        let mut c = Cur::new(&t, &env);
        let r = f(&mut c);
        r.filter(|_| c.done())
    }
    #[test]
    fn lengths() {
        let l = |s: &str| with(s, |c| c.len());
        assert_eq!(l("2em"), Some(Len::Px(20.0)));
        assert_eq!(l("calc(1px * var)"), None);
        assert_eq!(l("5"), None);
        assert_eq!(l("clamp(4px, 1.2vw, 8px)"), Some(Len::Px(4.8)));
        assert_eq!(l("calc(-1px - (14px / 2))"), Some(Len::Px(-8.0)));
        assert_eq!(l("max(0%, (141.42% - 100% / 0.7071) / 2)").unwrap().resolve(100.0), Some(0.0));
        assert_eq!(l("min(100%, 141.42%)"), Some(Len::Pct(1.0)));
        assert!(matches!(l("max(10px, 50%)"), Some(Len::Calc(_))));
        assert_eq!(l("min(520px, 100%)").unwrap().resolve(300.0), Some(300.0));
        assert_eq!(l("calc(100% - 34px)").unwrap().resolve(300.0), Some(266.0));
        assert_eq!(l("calc(50% * 2)"), Some(Len::Pct(1.0)));
    }
    #[test]
    fn colors() {
        let c = |s: &str| with(s, |c| c.color()).map(|c| c.0);
        assert_eq!(c("#0005"), Some(0x5500_0000));
        assert_eq!(c("#abc"), Some(0xffaa_bbcc));
        assert_eq!(c("rgba(255, 255, 255, 0.92)"), Some(0xebff_ffff));
        assert_eq!(c("rgb(10 20 30 / 50%)"), Some(0x800a_141e));
        assert_eq!(c("color-mix(in srgb, #22a447 14%, transparent)"), Some(0x2422_a447));
        assert_eq!(c("color-mix(in srgb, #ffffff 25%, #000)"), Some(0xff40_4040));
        assert_eq!(c("hsl(120, 100%, 25%)"), Some(0xff00_8000));
        assert_eq!(c("CurrentColor"), Some(0xff00_0000));
        assert!(NAMED.windows(2).all(|w| w[0].0 < w[1].0));
    }
    #[test]
    fn easings_match_chromium() {
        let e = with("cubic-bezier(0.22, 1, 0.36, 1)", |c| c.easing()).unwrap();
        assert!((e.at(0.5, false) - 0.96138).abs() < 1e-4, "{}", e.at(0.5, false));
        assert!((Easing::EASE.at(0.25, false) - 0.4085).abs() < 1e-3);
        assert_eq!(Easing::Steps(4, Jump::End).at(0.49, false), 0.25);
        assert_eq!(Easing::Steps(4, Jump::Start).at(0.0, true), 0.0);
        assert!((with("cubic-bezier(.2,1.5,.4,1)", |c| c.easing()).unwrap().at(0.5, false)) > 1.0);
    }
    #[test]
    fn transforms_and_gradients() {
        let t = with("translate3d(-50%, calc(0px - 104%), 0) scale(0.84) rotateY(-12deg)", |c| c.transform()).unwrap();
        assert_eq!(t, [Xf::Translate(Len::Pct(-0.5), Len::Pct(-1.04), 0.0), Xf::Scale(0.84, 0.84), Xf::RotateY(-12.0)]);
        let g = with("linear-gradient(270deg, rgba(0,0,0,.12) 0, #0000 10%)", |c| c.gradient()).unwrap();
        assert_eq!((g.angle, g.stops[1].at), (Angle::Deg(270.0), Some(Len::Pct(0.1))));
        assert_eq!(with("top left", |c| c.position()), Some((Len::ZERO, Len::ZERO)));
        assert_eq!(with("0 50%", |c| c.position()), Some((Len::ZERO, Len::Pct(0.5))));
        assert_eq!(with("top", |c| c.position()), Some((Len::Pct(0.5), Len::ZERO)));
    }
}
