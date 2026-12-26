//! Formulas by hand: LaTeX between `$…$` (or `$$…$$`, `\(…\)`, `\[…\]`) laid out in two dimensions and written with
//! the same letters as the text around it. Bars, roots, brackets and arrows are pen strokes of their own, sized to
//! what they cover. What is not understood is written as plain letters; nothing here fails.

use super::{curve, plain, pressure, trace, width_of, Rng, Stroke, Wave, Written, ASCENT, DESCENT, LINE, SPACE, X_HEIGHT};

/// Height of the line of fraction bars and minus signs above the baseline, in x-heights.
const AXIS: f64 = 0.72;
/// Nested deeper than this, a group is dropped.
const DEPTH: usize = 24;

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Sym(char),
    /// Letters written as one word; an operator name keeps a space from its argument.
    Word(String, bool),
    Space(f64),
    Row(Vec<Node>),
    /// Numerator, denominator, and whether there is a bar between them.
    Frac(Box<Node>, Box<Node>, bool),
    Root(Option<Box<Node>>, Box<Node>),
    /// What stands before the scripts, the raised one and the lowered one.
    Script(Box<Node>, Option<Box<Node>>, Option<Box<Node>>),
    /// The same, above and below.
    Stack(Box<Node>, Option<Box<Node>>, Option<Box<Node>>),
    /// A large sign: sum, product, integral.
    Big(char),
    Fence(char, Box<Node>, char),
    Grid(Vec<Vec<Node>>, Align),
    Mark(Mark, Box<Node>),
    /// An arrow as long as the text above it.
    Arrow(Box<Node>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Align { Center, Left, Equations }

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark { Vec, Hat, Tilde, Dot, Ddot, Over, Under, Box, Cancel, BraceOver, BraceUnder }

#[derive(Clone, Copy, Debug, PartialEq)]
enum Class { Ord, Bin, Rel, Open, Close, Punct, Op }

/// Commands that are one character.
const SIGNS: &str = "alpha α beta β gamma γ delta δ epsilon ε varepsilon ε zeta ζ eta η theta θ vartheta θ iota ı kappa κ lambda λ mu μ nu ν xi ξ pi π rho ρ varrho ρ sigma σ tau τ upsilon υ phi φ varphi φ chi χ psi ψ omega ω \
Gamma Γ Delta Δ Theta Θ Lambda Λ Xi Ξ Pi ∏ Sigma ∑ Upsilon Y Phi Φ Psi Ψ Omega Ω \
times × cdot · div ÷ pm ± mp ∓ ast * star * circ ∘ bullet • cup ∪ cap ∩ setminus \\ wedge ∧ land ∧ vee ∨ lor ∨ neg ¬ lnot ¬ \
leq ≤ le ≤ geq ≥ ge ≥ leqslant ≤ geqslant ≥ neq ≠ ne ≠ approx ≈ simeq ≈ sim ~ cong ≅ equiv ≡ propto ∝ ll ≪ gg ≫ in ∈ notin ∉ subset ⊂ supset ⊃ subseteq ⊆ supseteq ⊇ perp ⊥ parallel ∥ mid | \
to → rightarrow → longrightarrow → leftarrow ← longleftarrow ← gets ← uparrow ↑ downarrow ↓ leftrightarrow ↔ Rightarrow ⇒ implies ⇒ Longrightarrow ⇒ Leftarrow ⇐ Leftrightarrow ⇔ iff ⇔ mapsto ↦ \
infty ∞ partial ∂ nabla ∇ forall ∀ exists ∃ emptyset ∅ varnothing ∅ angle ∠ degree ° prime ' ell ℓ hbar ℏ therefore ∴ checkmark ✓ percent % \
ldots … dots … cdots ⋯ vdots ⋮ ddots ⋱ langle ⟨ rangle ⟩ lfloor ⌊ rfloor ⌋ lceil ⌈ rceil ⌉ lbrace { rbrace } lbrack [ rbrack ] vert | Vert ∥ lvert | rvert | lVert ∥ rVert ∥ backslash \\";

/// Names written as words; those of `LIMITS` take their scripts above and below.
const NAMES: &str = " sin cos tan cot sec csc sen tg arcsin arccos arctan arcsen arctg sinh cosh tanh log ln lg exp det dim ker deg arg gcd mcd mcm lim max min sup inf limsup liminf ";
const LIMITS: &str = " lim max min sup inf limsup liminf gcd ";
/// Everything else that [`command`] knows (the list is only used to tell a command from other text).
const OTHERS: &str = " frac dfrac tfrac cfrac sqrt sum prod int iint iiint oint binom dbinom tbinom left right begin end text textbf textit textrm mathrm mathbf mathit mathsf mathcal boldsymbol bm mathbb operatorname vec overrightarrow hat widehat tilde widetilde dot ddot bar overline underline boxed cancel overbrace underbrace overset underset stackrel xrightarrow quad qquad not big Big bigg Bigg bigl bigr Bigl Bigr limits nolimits displaystyle textstyle hline tag label ";

fn sign(name: &str) -> Option<char> {
    let mut words = SIGNS.split_whitespace();
    while let (Some(n), Some(c)) = (words.next(), words.next()) {
        if n == name {
            return c.chars().next();
        }
    }
    None
}

fn listed(list: &str, name: &str) -> bool { !name.is_empty() && list.split_whitespace().any(|n| n == name) }

/// Whether `\name` is a command this module writes.
pub fn is_command(name: &str) -> bool { sign(name).is_some() || listed(NAMES, name) || listed(OTHERS, name) }

fn class(c: char) -> Class {
    match c {
        '+' | '−' | '-' | '×' | '÷' | '±' | '∓' | '·' | '*' | '∪' | '∩' | '∧' | '∨' | '∘' | '•' => Class::Bin,
        '=' | '<' | '>' | '≤' | '≥' | '≠' | '≈' | '~' | '≅' | '≡' | '∝' | '≪' | '≫' | '∈' | '∉' | '⊂' | '⊃' | '⊆' | '⊇' | '⊥' | '∥' | '→' | '←' | '↔' | '⇒' | '⇐' | '⇔' | '↦' | ':' | '∴' => Class::Rel,
        '(' | '[' | '{' | '⟨' | '⌊' | '⌈' => Class::Open,
        ')' | ']' | '}' | '⟩' | '⌋' | '⌉' | '!' => Class::Close,
        ',' | ';' => Class::Punct,
        _ => Class::Ord,
    }
}

fn class_of(n: &Node) -> Class {
    match n {
        Node::Sym(c) => class(*c),
        Node::Word(_, true) | Node::Big(_) => Class::Op,
        Node::Script(b, ..) | Node::Stack(b, ..) => class_of(b),
        Node::Arrow(_) => Class::Rel,
        _ => Class::Ord,
    }
}

// ------------------------------------------------------------------------------------------------ reading LaTeX

struct Parser {
    s: Vec<char>,
    at: usize,
    depth: usize,
}

/// What ended a row.
#[derive(Clone, Copy, PartialEq)]
enum End { Input, Brace, Bracket, Cell, Line, Right, Env }

impl Parser {
    fn peek(&self) -> Option<char> { self.s.get(self.at).copied() }
    fn skip_spaces(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.at += 1;
        }
    }
    /// The name after a backslash: letters, or a single other character.
    fn name(&mut self) -> String {
        let from = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.at += 1;
        }
        if self.at == from && self.at < self.s.len() {
            self.at += 1;
        }
        self.s[from..self.at].iter().collect()
    }
    /// The raw text of a `{…}` group (or the next character).
    fn raw(&mut self) -> String {
        self.skip_spaces();
        if self.peek() != Some('{') {
            let c = self.peek();
            self.at += c.is_some() as usize;
            return c.into_iter().collect();
        }
        let (from, mut level) = (self.at + 1, 0);
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                '{' => level += 1,
                '}' if level == 1 => return self.s[from..self.at - 1].iter().collect(),
                '}' => level -= 1,
                _ => {}
            }
        }
        self.s[from.min(self.s.len())..].iter().collect()
    }
    /// An argument: a group, a command or one character.
    fn arg(&mut self) -> Box<Node> {
        self.skip_spaces();
        Box::new(match self.peek() {
            Some('{') => {
                self.at += 1;
                self.row(End::Brace).0
            }
            Some('}') | Some('&') | None => Node::Row(Vec::new()),
            _ => self.atom().unwrap_or(Node::Row(Vec::new())),
        })
    }
    /// Everything up to the end asked for (or an end that belongs to somebody further out).
    fn row(&mut self, until: End) -> (Node, End) {
        self.depth += 1;
        let mut out = Vec::new();
        let end = loop {
            self.skip_spaces();
            let Some(c) = self.peek() else { break End::Input };
            let next = self.s.get(self.at + 1).copied();
            match c {
                '}' => {
                    self.at += 1;
                    if until == End::Brace { break End::Brace }
                }
                ']' if until == End::Bracket => {
                    self.at += 1;
                    break End::Bracket;
                }
                '&' => {
                    if until == End::Env { self.at += 1; break End::Cell }
                    self.at += 1;
                }
                '\\' if next == Some('\\') => {
                    if until == End::Env { self.at += 2; break End::Line }
                    self.at += 2;
                    out.push(Node::Space(1.0));
                }
                '\\' if self.is_next("right") => {
                    if until == End::Right { self.at += 6; break End::Right }
                    if matches!(until, End::Brace | End::Bracket | End::Env) { break End::Right }
                    self.at += 6;
                    self.fence();
                }
                '\\' if self.is_next("end") => {
                    if until == End::Input {
                        self.at += 4;
                        self.raw();
                        continue;
                    }
                    if until == End::Env {
                        self.at += 4;
                        self.raw();
                    }
                    break End::Env;
                }
                '^' | '_' => self.scripts(&mut out),
                '\'' | '’' => {
                    self.at += 1;
                    out.push(Node::Sym('\''));
                }
                _ => {
                    if let Some(n) = self.atom() {
                        out.push(n);
                    }
                }
            }
        };
        self.depth -= 1;
        (if out.len() == 1 { out.remove(0) } else { Node::Row(out) }, end)
    }
    fn is_next(&self, name: &str) -> bool {
        let rest = &self.s[(self.at + 1).min(self.s.len())..];
        let n = name.chars().count();
        rest.iter().take(n).copied().eq(name.chars()) && !rest.get(n).is_some_and(|c| c.is_ascii_alphabetic())
    }
    /// `^…` and `_…` after what was read last.
    fn scripts(&mut self, out: &mut Vec<Node>) {
        let (mut sup, mut sub) = (None, None);
        loop {
            self.skip_spaces();
            match self.peek() {
                Some('^') if sup.is_none() => {
                    self.at += 1;
                    sup = Some(self.arg());
                }
                Some('_') if sub.is_none() => {
                    self.at += 1;
                    sub = Some(self.arg());
                }
                Some('^' | '_') => {
                    self.at += 1;
                    self.arg();
                }
                _ => break,
            }
        }
        let base = out.pop().unwrap_or(Node::Row(Vec::new()));
        out.push(match base {
            Node::Big(c) if !matches!(c, '∫' | '∮') => Node::Stack(Box::new(Node::Big(c)), sup, sub),
            Node::Word(w, true) if listed(LIMITS, &w) => Node::Stack(Box::new(Node::Word(w, true)), sup, sub),
            Node::Mark(m @ (Mark::BraceOver | Mark::BraceUnder), b) => Node::Stack(Box::new(Node::Mark(m, b)), sup, sub),
            Node::Stack(b, a, c) if a.is_none() && sup.is_some() || c.is_none() && sub.is_some() => Node::Stack(b, a.or(sup), c.or(sub)),
            b => Node::Script(Box::new(b), sup, sub),
        });
    }
    /// The bracket after `\left`, `\right` or `\big`: a space for none.
    fn fence(&mut self) -> char {
        self.skip_spaces();
        let c = self.peek().unwrap_or('.');
        self.at += (self.at < self.s.len()) as usize;
        match c {
            '.' => ' ',
            '<' => '⟨',
            '>' => '⟩',
            '\\' => {
                let n = self.name();
                match n.as_str() { "{" | "}" => n.chars().next().unwrap_or(' '), "|" => '∥', _ => sign(&n).unwrap_or(' ') }
            }
            c => c,
        }
    }
    fn atom(&mut self) -> Option<Node> {
        let c = self.peek()?;
        self.at += 1;
        if self.depth > DEPTH {
            return None;
        }
        match c {
            '{' => Some(self.row(End::Brace).0),
            '\\' => {
                let name = self.name();
                self.command(&name)
            }
            '-' => Some(Node::Sym('−')),
            '~' => Some(Node::Space(0.62)),
            '$' => None,
            '√' => Some(Node::Root(None, self.arg())),
            '∑' | '∏' | '∫' | '∮' => Some(Node::Big(c)),
            c if c.is_whitespace() => None,
            c => Some(Node::Sym(c)),
        }
    }
    fn mark(&mut self, m: Mark) -> Option<Node> { Some(Node::Mark(m, self.arg())) }
    fn command(&mut self, name: &str) -> Option<Node> {
        if let Some(c) = sign(name) {
            return Some(Node::Sym(c));
        }
        if listed(NAMES, name) {
            return Some(Node::Word(name.into(), true));
        }
        Some(match name {
            "frac" | "dfrac" | "tfrac" | "cfrac" => Node::Frac(self.arg(), self.arg(), true),
            "binom" | "dbinom" | "tbinom" => Node::Fence('(', Box::new(Node::Frac(self.arg(), self.arg(), false)), ')'),
            "sqrt" => {
                self.skip_spaces();
                let index = (self.peek() == Some('[')).then(|| {
                    self.at += 1;
                    Box::new(self.row(End::Bracket).0)
                });
                Node::Root(index, self.arg())
            }
            "sum" => Node::Big('∑'),
            "prod" => Node::Big('∏'),
            "int" => Node::Big('∫'),
            "oint" => Node::Big('∮'),
            "iint" | "iiint" => Node::Row(vec![Node::Big('∫'); name.len() - 2]),
            "left" => {
                let l = self.fence();
                let (body, end) = self.row(End::Right);
                let r = if end == End::Right { self.fence() } else { ' ' };
                Node::Fence(l, Box::new(body), r)
            }
            "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr" => match self.fence() { ' ' => return None, c => Node::Sym(c) },
            "begin" => {
                let env = self.raw();
                if env == "array" {
                    self.raw();
                }
                self.grid(&env)
            }
            "text" | "textbf" | "textit" | "textrm" => {
                let t = self.raw();
                let side = |on: bool| Node::Space(if on { 0.62 } else { 0.0 });
                Node::Row(vec![side(t.starts_with(' ')), Node::Word(t.trim().into(), false), side(t.ends_with(' '))])
            }
            "operatorname" => Node::Word(self.raw(), true),
            "mathrm" | "mathbf" | "mathit" | "mathsf" | "mathcal" | "boldsymbol" | "bm" => *self.arg(),
            "mathbb" => match self.raw().as_str() {
                "R" => Node::Sym('ℝ'), "N" => Node::Sym('ℕ'), "Z" => Node::Sym('ℤ'), "Q" => Node::Sym('ℚ'), "C" => Node::Sym('ℂ'),
                t => Node::Word(t.into(), false),
            },
            "vec" | "overrightarrow" => return self.mark(Mark::Vec),
            "hat" | "widehat" => return self.mark(Mark::Hat),
            "tilde" | "widetilde" => return self.mark(Mark::Tilde),
            "dot" => return self.mark(Mark::Dot),
            "ddot" => return self.mark(Mark::Ddot),
            "bar" | "overline" => return self.mark(Mark::Over),
            "underline" => return self.mark(Mark::Under),
            "boxed" => return self.mark(Mark::Box),
            "cancel" => return self.mark(Mark::Cancel),
            "overbrace" => return self.mark(Mark::BraceOver),
            "underbrace" => return self.mark(Mark::BraceUnder),
            "overset" | "stackrel" => { let over = self.arg(); Node::Stack(self.arg(), Some(over), None) }
            "underset" => { let under = self.arg(); Node::Stack(self.arg(), None, Some(under)) }
            "xrightarrow" => Node::Arrow(self.arg()),
            "not" => { self.arg(); Node::Sym('≠') }
            "tag" | "label" => { self.raw(); return None; }
            "limits" | "nolimits" | "displaystyle" | "textstyle" | "hline" => return None,
            "quad" => Node::Space(1.4),
            "qquad" => Node::Space(2.6),
            "," | ":" | ";" | " " | ">" => Node::Space(0.25),
            "!" => return None,
            "|" => Node::Sym('∥'),
            "{" | "}" | "%" | "$" | "&" | "#" | "_" => Node::Sym(name.chars().next()?),
            _ => Node::Word(name.into(), false),
        })
    }
    fn grid(&mut self, env: &str) -> Node {
        let mut rows = vec![Vec::new()];
        while rows.len() < 40 {
            let (cell, end) = self.row(End::Env);
            if let Some(r) = rows.last_mut() {
                r.push(cell);
            }
            match end {
                End::Cell => {}
                End::Line => rows.push(Vec::new()),
                _ => break,
            }
        }
        // `\\` before the end opens a row that holds nothing.
        rows.retain(|r| r.iter().any(|c| *c != Node::Row(Vec::new())));
        let fence = |l, a, r| Node::Fence(l, Box::new(Node::Grid(rows.clone(), a)), r);
        match env.trim_end_matches('*') {
            "pmatrix" => fence('(', Align::Center, ')'),
            "bmatrix" => fence('[', Align::Center, ']'),
            "Bmatrix" => fence('{', Align::Center, '}'),
            "vmatrix" => fence('|', Align::Center, '|'),
            "Vmatrix" => fence('∥', Align::Center, '∥'),
            "cases" => fence('{', Align::Left, ' '),
            "matrix" | "array" | "smallmatrix" => Node::Grid(rows, Align::Center),
            _ => Node::Grid(rows, Align::Equations),
        }
    }
}

fn parse(latex: &str) -> Node { Parser { s: latex.chars().collect(), at: 0, depth: 0 }.row(End::Input).0 }

// ------------------------------------------------------------------------------------------------ laying it out

/// Written strokes around a baseline at 0 (y downwards): width, height above it and depth below it.
#[derive(Clone, Debug, Default)]
struct Ink {
    strokes: Vec<Stroke>,
    w: f64,
    up: f64,
    down: f64,
}

impl Ink {
    fn of(strokes: Vec<Stroke>, w: f64) -> Ink {
        let ys = || strokes.iter().flat_map(|s| s.xy.iter().skip(1).step_by(2));
        let (up, down) = (ys().fold(0.0, |a: f64, y| a.max(-y)), ys().fold(0.0, |a: f64, y| a.max(*y)));
        Ink { strokes, w, up, down }
    }
    /// Adds `b` with its origin at `(x, y)`.
    fn add(&mut self, b: Ink, x: f64, y: f64) {
        self.w = self.w.max(x + b.w);
        self.up = self.up.max(b.up - y);
        self.down = self.down.max(b.down + y);
        self.strokes.extend(b.strokes.into_iter().map(|mut s| {
            for q in s.xy.chunks_exact_mut(2) {
                q[0] += x;
                q[1] += y;
            }
            s
        }));
    }
    fn line(&mut self, pts: &[(f64, f64)], smooth: bool, hand: &mut Hand) {
        let s = trace(pts, smooth, hand.seed());
        let b = Ink::of(vec![s], 0.0);
        self.add(b, 0.0, 0.0);
    }
}

struct Hand {
    r: Rng,
    /// Size of the text around: scripts of scripts do not go far below it.
    size: f64,
}

impl Hand {
    fn seed(&mut self) -> u64 { (self.r.next() * 9e15) as u64 }
    fn small(&self, s: f64, by: f64) -> f64 { (s * by).max(self.size * 0.56) }

    /// One sign of the alphabet, `sx` and `sy` high (per 100 glyph units).
    fn sign(&mut self, c: char, sx: f64, sy: f64) -> Ink {
        let letters = super::Letters::now();
        let Some(forms) = letters.get(c) else { return Ink::default() };
        let r = &mut self.r;
        let g = &forms[(r.next() * forms.len() as f64) as usize % forms.len()];
        let (wx, wy, lean) = (Wave::new(r), Wave::new(r), 0.05 + 0.03 * r.swing());
        let (kx, ky) = (sx / X_HEIGHT, sy / X_HEIGHT);
        let strokes = g.strokes.iter().map(|s| {
            let pts: Vec<(f64, f64, bool)> = s.iter().map(|p| {
                let (x, y) = (p.0 + 6.0 * wx.at((p.1 + 60.0) / 55.0), p.1 + 6.0 * wy.at((p.0 + 20.0) / 34.0));
                (x * kx + lean * y * ky.min(kx * 1.4), -y * ky, p.2)
            }).collect();
            let xy = curve(&pts, 1.1);
            let p = pressure(xy.len() / 2, r);
            Stroke { xy, p }
        }).collect();
        Ink::of(strokes, (g.advance + 10.0) * kx)
    }

    fn text(&mut self, t: &str, s: f64) -> Ink {
        let seed = self.seed();
        let w = plain(t, s, f64::INFINITY, seed, LINE);
        let mut out = Ink::default();
        out.add(Ink::of(w.strokes, w.w), 0.0, -ASCENT * s);
        // The box of the ink itself, not of the line it was written on.
        let w = out.w;
        Ink::of(out.strokes, w)
    }

    fn node(&mut self, n: &Node, s: f64) -> Ink {
        match n {
            Node::Row(nodes) => self.row(nodes, s),
            Node::Sym(_) | Node::Word(..) | Node::Space(_) => self.row(std::slice::from_ref(n), s),
            Node::Frac(a, b, bar) => self.frac(a, b, *bar, s),
            Node::Root(index, body) => self.root(index.as_deref(), body, s),
            Node::Script(base, sup, sub) => self.scripts(base, sup.as_deref(), sub.as_deref(), s),
            Node::Stack(base, over, under) => self.stack(base, over.as_deref(), under.as_deref(), s),
            Node::Big(c) => {
                let k = s * if matches!(c, '∫' | '∮') { 1.45 } else { 1.25 };
                let b = self.sign(*c, k * 0.95, k);
                let (w, mid) = (b.w, (b.up - b.down) / 2.0);
                let mut out = Ink::default();
                out.add(b, 0.0, mid - AXIS * s);
                Ink::of(out.strokes, w)
            }
            Node::Fence(l, body, r) => {
                let b = self.node(body, s);
                self.fence(*l, b, *r, s)
            }
            Node::Grid(rows, align) => self.grid(rows, *align, s),
            Node::Mark(m, body) => self.mark(*m, body, s),
            Node::Arrow(over) => {
                let a = self.node(over, self.small(s, 0.66));
                let (len, y) = (a.w.max(1.2 * s) + 0.7 * s, -AXIS * s);
                let mut out = Ink::default();
                out.line(&[(0.1 * s, y), (len, y + 0.05 * s * self.r.swing())], false, self);
                out.line(&[(len - 0.32 * s, y - 0.28 * s), (len, y), (len - 0.32 * s, y + 0.28 * s)], false, self);
                let (x, lift) = ((len - a.w) / 2.0, y - 0.3 * s - a.down);
                out.add(a, x, lift);
                out.w = len + 0.15 * s;
                out
            }
        }
    }

    fn row(&mut self, nodes: &[Node], s: f64) -> Ink {
        // Inside scripts the signs stand closer.
        let tight = s < self.size * 0.8;
        let mut out = Ink::default();
        let (mut x, mut run) = (0.0, String::new());
        let mut prev = Class::Open;
        for (i, n) in nodes.iter().enumerate() {
            let mut c = class_of(n);
            if c == Class::Bin && matches!(prev, Class::Bin | Class::Rel | Class::Open | Class::Punct | Class::Op) {
                c = Class::Ord; // a sign in front of a number
            }
            let after = nodes.get(i + 1).map(class_of);
            let wide = matches!(c, Class::Bin | Class::Rel) && !tight;
            let before = wide || (c == Class::Op && matches!(prev, Class::Ord | Class::Close));
            let behind = wide || (c == Class::Punct && after.is_some()) || (c == Class::Op && !matches!(after, None | Some(Class::Open)));
            if before && !run.ends_with(' ') {
                run.push(' ');
            }
            match n {
                Node::Sym(ch) => run.push(*ch),
                Node::Word(w, _) => run.push_str(w),
                Node::Space(w) => {
                    x = self.flush(&mut out, &mut run, x, s) + w * s;
                    continue;
                }
                _ => {
                    x = self.flush(&mut out, &mut run, x, s);
                    let b = self.node(n, s);
                    let w = b.w;
                    out.add(b, x, 0.035 * s * self.r.swing());
                    x += w + 0.06 * s;
                }
            }
            if behind {
                run.push(' ');
            }
            prev = c;
        }
        x = self.flush(&mut out, &mut run, x, s);
        out.w = x;
        out
    }

    /// Writes the letters gathered so far; spaces around them only move the pen.
    fn flush(&mut self, out: &mut Ink, run: &mut String, mut x: f64, s: f64) -> f64 {
        let t = std::mem::take(run);
        let gap = SPACE / X_HEIGHT * s * 0.8;
        if t.starts_with(' ') && x > 0.0 {
            x += gap;
        }
        let word = t.trim();
        if !word.is_empty() {
            let b = self.text(word, s);
            let w = b.w;
            out.add(b, x, 0.0);
            x += w;
        }
        if !word.is_empty() && t.ends_with(' ') { x + gap } else { x }
    }

    fn frac(&mut self, a: &Node, b: &Node, bar: bool, s: f64) -> Ink {
        let inner = if s < self.size * 0.99 { self.small(s, 0.8) } else { s * 0.92 };
        let (a, b) = (self.node(a, inner), self.node(b, inner));
        let w = a.w.max(b.w).max(0.7 * s) + 0.5 * s;
        let (axis, gap) = (-AXIS * s, if bar { 0.32 * s } else { 0.2 * s });
        let mut out = Ink::default();
        let (ax, bx) = ((w - a.w) / 2.0 + 0.05 * s * self.r.swing(), (w - b.w) / 2.0 + 0.08 * s * self.r.swing());
        let (ay, by) = (axis - gap - a.down, axis + gap + b.up);
        out.add(a, ax, ay);
        if bar {
            let tilt = 0.045 * s * self.r.swing();
            out.line(&[(0.06 * s, axis + tilt), (w - 0.04 * s, axis - tilt)], false, self);
        }
        out.add(b, bx, by);
        out.w = w + 0.08 * s;
        out
    }

    /// The root sign and its bar are one stroke: a hook, down, up and over what it covers.
    fn root(&mut self, index: Option<&Node>, body: &Node, s: f64) -> Ink {
        let b = self.node(body, s);
        let (top, foot) = (-(b.up.max(1.3 * s) + 0.32 * s), b.down.max(0.04 * s) + 0.04 * s);
        let mut out = Ink::default();
        let mut x = 0.0;
        if let Some(i) = index {
            let i = self.node(i, self.small(s, 0.58));
            x = (i.w - 0.3 * s).max(0.0);
            let y = foot + (top - foot) * 0.5 - i.down - 0.12 * s;
            out.add(i, 0.0, y);
        }
        let rise = 0.42 * s + 0.09 * (foot - top);
        let from = x + 0.36 * s + rise;
        let mid = foot + (top - foot) * 0.36;
        let sag = 0.05 * s * self.r.swing();
        out.line(&[(x, mid + 0.08 * s), (x + 0.16 * s, mid - 0.06 * s), (x + 0.36 * s, foot), (from, top), (from + b.w + 0.12 * s, top + sag)], false, self);
        let w = b.w;
        out.add(b, from + 0.08 * s, 0.0);
        out.w = from + w + 0.24 * s;
        out
    }

    fn scripts(&mut self, base: &Node, sup: Option<&Node>, sub: Option<&Node>, s: f64) -> Ink {
        let mut out = self.node(base, s);
        let (up, down, x) = (out.up, out.down, out.w);
        let k = self.small(s, 0.66);
        let tall = matches!(base, Node::Big(_));
        let mut end = x;
        let mut floor = f64::INFINITY; // the lowest point of the raised script
        if let Some(n) = sup {
            let b = self.node(n, k);
            // Above the shoulder of the letter; a slanted hand carries it to the right.
            let y = -(up - 0.62 * s).max(0.98 * s).max(0.62 * s + b.down);
            floor = -(y + b.down);
            let dx = x - 0.04 * s + if tall { 0.12 * s } else { 0.03 * up };
            end = end.max(dx + b.w);
            out.add(b, dx, y);
        }
        if let Some(n) = sub {
            let b = self.node(n, k);
            let mut y = (down - 0.1 * s).max(0.42 * s);
            if floor.is_finite() {
                y = y.max(b.up - floor + 0.16 * s);
            }
            let dx = x - if tall { 0.34 * s } else { 0.08 * s };
            end = end.max(dx + b.w);
            out.add(b, dx, y);
        }
        out.w = end + 0.05 * s;
        out
    }

    fn stack(&mut self, base: &Node, over: Option<&Node>, under: Option<&Node>, s: f64) -> Ink {
        let b = self.node(base, s);
        let k = self.small(s, 0.64);
        let (over, under) = (over.map(|n| self.node(n, k)), under.map(|n| self.node(n, k)));
        let w = b.w.max(over.as_ref().map_or(0.0, |o| o.w)).max(under.as_ref().map_or(0.0, |u| u.w));
        let (up, down) = (b.up, b.down);
        let mut out = Ink::default();
        let x = (w - b.w) / 2.0;
        out.add(b, x, 0.0);
        if let Some(o) = over {
            let (x, y) = ((w - o.w) / 2.0 + 0.1 * s, -(up + 0.24 * s + o.down));
            out.add(o, x, y);
        }
        if let Some(u) = under {
            let (x, y) = ((w - u.w) / 2.0 - 0.05 * s, down + 0.24 * s + u.up);
            out.add(u, x, y);
        }
        out.w = w + 0.1 * s;
        out
    }

    fn fence(&mut self, l: char, body: Ink, r: char, s: f64) -> Ink {
        let axis = AXIS * s;
        let half = (body.up - axis).max(body.down + axis).max(0.95 * s) + 0.12 * s;
        let mut out = Ink::default();
        let mut x = 0.0;
        let side = |hand: &mut Hand, c: char, out: &mut Ink, x: f64| {
            if c == ' ' {
                return x;
            }
            // Glyphs reach from about −30 to 186.
            let ky = 2.0 * half / 2.16;
            let b = hand.sign(c, (s * 0.8 + ky * 0.2).min(s * 1.6), ky);
            let (w, mid) = (b.w, (b.up - b.down) / 2.0);
            out.add(b, x, mid - axis);
            x + w
        };
        x = side(self, l, &mut out, x) + 0.06 * s;
        let w = body.w;
        out.add(body, x, 0.0);
        x = side(self, r, &mut out, x + w + 0.02 * s);
        out.w = x + 0.06 * s;
        out
    }

    fn grid(&mut self, rows: &[Vec<Node>], align: Align, s: f64) -> Ink {
        let inner = if align == Align::Center { s * 0.94 } else { s };
        let cells: Vec<Vec<Ink>> = rows.iter().map(|r| r.iter().map(|c| self.node(c, inner)).collect()).collect();
        let cols = cells.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<f64> = (0..cols).map(|c| cells.iter().filter_map(|r| r.get(c)).map(|i| i.w).fold(0.0, f64::max)).collect();
        let gap = |c: usize| match align { Align::Center => 0.95 * s, Align::Left => 1.1 * s, Align::Equations => if c % 2 == 0 { 0.4 * s } else { 1.4 * s } };
        let between = if align == Align::Equations { 0.6 * s } else { 0.42 * s };
        let mut out = Ink::default();
        let mut y = 0.0;
        for (i, row) in cells.into_iter().enumerate() {
            let (up, down) = row.iter().fold((1.1 * s, 0.1 * s), |a, c| (a.0.max(c.up), a.1.max(c.down)));
            y += up + if i > 0 { between } else { 0.0 };
            let mut x = 0.0;
            for (c, cell) in row.into_iter().enumerate() {
                let slack = widths[c] - cell.w;
                let dx = match align {
                    Align::Center => slack / 2.0 + 0.07 * s * self.r.swing(),
                    Align::Left => 0.0,
                    Align::Equations => if c % 2 == 0 { slack } else { 0.0 },
                };
                out.add(cell, x + dx, y + 0.04 * s * self.r.swing());
                x += widths[c] + gap(c);
            }
            y += down;
        }
        let w = widths.iter().sum::<f64>() + (0..cols.saturating_sub(1)).map(gap).sum::<f64>();
        let mut centred = Ink::default();
        centred.add(out, 0.0, -AXIS * s - y / 2.0);
        let w = w.max(0.3 * s);
        Ink::of(centred.strokes, w)
    }

    fn mark(&mut self, m: Mark, body: &Node, s: f64) -> Ink {
        let mut out = self.node(body, s);
        let (w, up, down) = (out.w, out.up.max(0.9 * s), out.down);
        // The letters lean, so what goes over them starts a little to the right.
        let (l, r) = (0.05 * s + 0.08 * up, w - 0.12 * s + 0.08 * up);
        let (mid, top) = ((l + r) / 2.0, -up - 0.24 * s);
        let j = 0.04 * s * self.r.swing();
        match m {
            Mark::Vec => {
                let r = r.max(l + 0.7 * s);
                out.line(&[(l, top + j), (r, top - j)], false, self);
                out.line(&[(r - 0.24 * s, top - 0.2 * s), (r, top - j), (r - 0.26 * s, top + 0.18 * s)], false, self);
            }
            Mark::Hat => out.line(&[(mid - 0.3 * s, top + 0.02 * s), (mid + j, top - 0.28 * s), (mid + 0.3 * s, top + 0.04 * s)], false, self),
            Mark::Tilde => out.line(&[(mid - 0.34 * s, top), (mid - 0.14 * s, top - 0.18 * s), (mid + 0.12 * s, top - 0.02 * s), (mid + 0.34 * s, top - 0.2 * s)], true, self),
            Mark::Dot => out.line(&[(mid, top), (mid + 0.02 * s, top - 0.05 * s)], false, self),
            Mark::Ddot => {
                for x in [mid - 0.2 * s, mid + 0.18 * s] {
                    out.line(&[(x, top), (x + 0.02 * s, top - 0.05 * s)], false, self);
                }
            }
            Mark::Over => out.line(&[(l, top + j), (r, top - j)], false, self),
            Mark::Under => out.line(&[(0.0, down + 0.26 * s + j), (w, down + 0.24 * s - j)], false, self),
            Mark::Cancel => out.line(&[(0.0, down + 0.1 * s), (w + 0.05 * s, -up - 0.05 * s)], false, self),
            Mark::BraceOver | Mark::BraceUnder => {
                let (y, d) = if m == Mark::BraceOver { (-up - 0.2 * s, -0.24 * s) } else { (down + 0.2 * s, 0.24 * s) };
                let half = |a: f64, b: f64| [(a, y), (a + (b - a) * 0.12, y + d * 0.55), (a + (b - a) * 0.8, y + d * 0.5), (b, y + d * 1.4)];
                let (c, e) = ((l + r) / 2.0 + j, r.max(l + s));
                out.line(&half(l, c), true, self);
                let mut back = half(e, c);
                back.reverse();
                out.line(&back, true, self);
            }
            Mark::Box => {
                let pad = 0.38 * s;
                let mut framed = Ink::default();
                framed.add(out, pad, 0.0);
                let (t, b, r) = (-up - pad, down + pad, w + 2.0 * pad);
                framed.line(&[(j, t), (r, t + j), (r - j, b), (0.0, b - j), (j, t - 0.05 * s)], false, self);
                framed.w = r + 0.15 * s;
                return framed;
            }
        }
        out.w = w.max(if m == Mark::Vec { r } else { w });
        out
    }

    /// A formula on its own, at most `max` wide: broken before its equal signs, then written smaller.
    fn formula(&mut self, latex: &str, s: f64, max: f64) -> Ink {
        let node = parse(latex);
        let whole = self.node(&node, s);
        if whole.w <= max {
            return whole;
        }
        let mut out = Ink::default();
        match &node {
            Node::Row(nodes) if nodes.iter().skip(1).any(|n| class_of(n) == Class::Rel) => {
                let mut parts: Vec<Vec<Node>> = vec![Vec::new()];
                for n in nodes {
                    if class_of(n) == Class::Rel && parts.last().is_some_and(|p| !p.is_empty()) {
                        parts.push(Vec::new());
                    }
                    if let Some(p) = parts.last_mut() {
                        p.push(n.clone());
                    }
                }
                let (mut x, mut y, mut below) = (0.0, 0.0, 0.0);
                for (i, p) in parts.iter().enumerate() {
                    let b = self.row(p, s);
                    let (w, down) = (b.w, b.down);
                    if i > 0 && x + 0.5 * s + w > max {
                        y += below + 0.55 * s + b.up;
                        (x, below) = (0.7 * s, 0.0);
                    } else if i > 0 {
                        x += 0.5 * s;
                    }
                    out.add(b, x, y);
                    x += w;
                    below = f64::max(below, down);
                }
            }
            _ => out = whole,
        }
        if out.w > max {
            let k = max / out.w;
            for s in &mut out.strokes {
                s.xy.iter_mut().for_each(|v| *v *= k);
            }
            (out.w, out.up, out.down) = (max, out.up * k, out.down * k);
        }
        out
    }
}

// ------------------------------------------------------------------------------------------------ text with formulas

/// A piece of a paragraph, and whether it touches the one before.
enum Piece<'a> {
    Word(&'a str, bool),
    Math(&'a str, bool),
    /// On a line of its own.
    Display(&'a str),
}

/// The formula that starts at the head of `t`: what is inside, whether it stands alone, and the bytes it takes.
fn formula_at(t: &str) -> Option<(&str, bool, usize)> {
    for (open, close, display) in [("$$", "$$", true), ("\\[", "\\]", true), ("\\(", "\\)", false)] {
        if let Some(rest) = t.strip_prefix(open) {
            let n = rest.find(close)?;
            return Some((&rest[..n], display, open.len() + n + close.len()));
        }
    }
    let rest = t.strip_prefix('$')?;
    // As in most Markdown: `$5 y $6` are prices.
    let inner = &rest[..closing(rest)?];
    (!inner.trim().is_empty() && !price(inner)).then_some((inner, false, inner.len() + 2))
}

/// Where the next `$` that is not escaped is.
fn closing(rest: &str) -> Option<usize> { rest.char_indices().find(|&(i, c)| c == '$' && !rest[..i].ends_with('\\')).map(|(i, _)| i) }

fn price(inner: &str) -> bool { inner.starts_with(|c: char| c.is_ascii_digit()) && inner.ends_with(char::is_whitespace) }

/// Text as models send it, with its formulas in one piece: one that goes over several lines comes on a single one, an
/// environment without marks gets them, and a mark without its other half goes. What is left of `$` is money.
pub fn settle(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(['$', '\\']) {
        return found(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut at = 0;
    let add = |open: &str, inner: &str, close: &str, out: &mut String| {
        let mut inner = inner.split_whitespace().collect::<Vec<_>>().join(" ");
        if !inner.contains(['\\', '{', '}']) {
            inner = Loose::latex(&inner, true).unwrap_or(inner);
        }
        if !inner.is_empty() {
            out.extend([open, &inner, close]);
        }
    };
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        if let Some((open, close)) = [("$$", "$$"), ("\\[", "\\]"), ("\\(", "\\)")].into_iter().find(|m| rest.starts_with(m.0)) {
            let inner = &rest[2..];
            at += 2;
            if let Some(n) = inner.find(close) {
                add(open, &inner[..n], close, &mut out);
                at += n + 2;
            }
        } else if rest.starts_with("\\]") || rest.starts_with("\\)") {
            at += 2;
        } else if rest.starts_with("\\$") {
            out.push('$');
            at += 2;
        } else if let Some(env) = rest.strip_prefix("\\begin{").and_then(|r| r.split_once('}')).map(|r| r.0) {
            let end = format!("\\end{{{env}}}");
            let n = rest.find(&end).map_or(rest.len(), |n| n + end.len());
            add("$$", &rest[..n], "$$", &mut out);
            at += n;
        } else if c == '$' {
            let inner = &rest[1..];
            at += 1;
            match closing(inner) {
                Some(n) if !price(&inner[..n]) => {
                    add("$", &inner[..n], "$", &mut out);
                    at += n + 1;
                }
                _ if inner.starts_with(|c: char| c.is_ascii_digit()) => out.push('$'),
                _ => {}
            }
        } else {
            out.push(c);
            at += c.len_utf8();
        }
    }
    out.into()
}

/// Text without any LaTeX, its formulas put in it: `x = (a + 1)/2` is written with a bar and `sqrt(x)` with its sign.
/// Dates, units (`20 m/s`) and words (`y/o`) stay as they are.
fn found(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(['/', '^', '_', '√', '²', '³']) && !text.contains("sqrt") {
        return text.into();
    }
    let (mut out, mut any) = (String::with_capacity(text.len() + 24), false);
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let words: Vec<&str> = line.split(' ').collect();
        let math: Vec<bool> = (0..words.len()).map(|i| mathy(&words, i)).collect();
        let mut i = 0;
        while i < words.len() {
            let n = math[i..].iter().take_while(|m| **m).count();
            let run = words[i..i + n.max(1)].join(" ");
            let whole = run.trim_end_matches([',', '.', ';', ':', '?', '!']);
            match if n > 0 { Loose::latex(whole, false) } else { None } {
                Some(f) => {
                    any = true;
                    out.extend(["$", &f, "$", &run[whole.len()..]]);
                }
                None => out.push_str(&run),
            }
            i += n.max(1);
            if i < words.len() {
                out.push(' ');
            }
        }
    }
    if any { out.into() } else { text.into() }
}

const SIGNS_OF: &str = "=+-−–×÷*·/≈≠≤≥<>±→⇒";

/// Whether the word is part of a formula: no longer names than `ab`, and a lone name only beside a sign.
fn mathy(words: &[&str], i: usize) -> bool {
    let w = words[i];
    if w.is_empty() || !w.chars().all(|c| c.is_alphanumeric() || SIGNS_OF.contains(c) || "()[]|,.;:?!'^_√".contains(c)) {
        return false;
    }
    if w.split(|c: char| !c.is_alphabetic()).any(|n| n.chars().count() > 2 && !listed(NAMES, n) && n != "sqrt" || n.contains(['á', 'é', 'í', 'ó', 'ú', 'ñ'])) {
        return false;
    }
    let sign = |i: Option<usize>, last: bool| i.and_then(|i| words.get(i)).and_then(|w| if last { w.chars().last() } else { w.chars().next() }).is_some_and(|c| SIGNS_OF.contains(c));
    !w.chars().all(char::is_alphabetic) || sign(i.checked_sub(1), true) || sign(Some(i + 1), false)
}

/// Reads a formula as it is typed without LaTeX.
struct Loose {
    s: Vec<char>,
    at: usize,
    /// Its fractions are fractions for certain.
    sure: bool,
    equal: bool,
    /// It has something that plain text cannot show.
    rich: bool,
}

impl Loose {
    fn latex(t: &str, sure: bool) -> Option<String> {
        let s: Vec<char> = t.chars().collect();
        let sign = s.iter().skip(1).any(|c| "=+-−–×÷*·≈≠≤≥<>±".contains(*c));
        let mut l = Loose { s, at: 0, sure: sure || sign, equal: sure || t.contains(['=', '≈', '<', '>', '≤', '≥']), rich: false };
        let out = l.row(0);
        (l.rich && l.at == l.s.len()).then(|| out.trim().to_string())
    }
    fn peek(&self) -> Option<char> { self.s.get(self.at).copied() }
    fn spaces(&mut self) {
        while self.peek() == Some(' ') {
            self.at += 1;
        }
    }
    /// Up to the bracket that closes it, or the end.
    fn row(&mut self, depth: usize) -> String {
        let mut parts: Vec<String> = Vec::new();
        while let Some(c) = self.peek() {
            if matches!(c, ')' | ']') && depth > 0 {
                break;
            }
            if c == ' ' {
                self.at += 1;
                continue;
            }
            if c == '/' {
                let from = self.at;
                self.at += 1;
                self.spaces();
                let under = self.atom(depth);
                // A unit after its number, a word such as y/o, a date.
                let names = |t: &str| t.chars().next().is_some_and(char::is_alphabetic) && !t.contains('(');
                let number = |t: &str| t.starts_with(|c: char| c.is_ascii_digit());
                let n = parts.len();
                let over = parts.last().filter(|o| !SIGNS_OF.contains(o.as_str()));
                match (over, under) {
                    (Some(o), Some(u)) if if names(o) && names(&u) { self.equal && !(n > 1 && number(&parts[n - 2])) } else { self.sure || !(number(o) && number(&u)) } => {
                        let f = format!("\\frac{{{}}}{{{}}}", open(o), open(&u));
                        parts.pop();
                        parts.push(f);
                        self.rich = true;
                    }
                    _ => {
                        self.at = from + 1;
                        parts.push("/".into());
                    }
                }
                continue;
            }
            match self.atom(depth) {
                Some(a) => parts.push(a),
                None => {
                    self.at += 1;
                    parts.push(if c == '*' && !parts.is_empty() { "\\cdot".into() } else { c.to_string() });
                }
            }
        }
        parts.join(" ")
    }
    /// A number with its letters, a function of something, a bracket or a root, each with its powers and indices.
    fn atom(&mut self, depth: usize) -> Option<String> {
        let c = self.peek()?;
        let mut a = if matches!(c, '(' | '[') {
            if depth > 12 {
                return None;
            }
            self.at += 1;
            let inner = self.row(depth + 1);
            let end = self.peek().unwrap_or(if c == '(' { ')' } else { ']' });
            self.at += (self.at < self.s.len()) as usize;
            format!("{c}{inner}{end}")
        } else if c == '√' {
            self.at += 1;
            self.root(depth)
        } else if c.is_alphanumeric() && raised(c).is_none() {
            let from = self.at;
            let part = |s: &[char], i: usize| s.get(i).is_some_and(|c| c.is_alphanumeric() && raised(*c).is_none() || matches!(c, '.' | ',') && s.get(i + 1).is_some_and(char::is_ascii_digit) && s[i - 1].is_ascii_digit());
            self.at += 1;
            while part(&self.s, self.at) {
                self.at += 1;
            }
            let word: String = self.s[from..self.at].iter().collect();
            if word == "sqrt" {
                self.spaces();
                self.root(depth)
            } else {
                let name = if listed(NAMES, &word) { format!("\\{word} ") } else { word };
                // f(x)
                if self.peek() == Some('(') && name.chars().any(char::is_alphabetic) { format!("{name}{}", self.atom(depth)?) } else { name }
            }
        } else {
            return None;
        };
        loop {
            match self.peek() {
                Some(m @ ('^' | '_')) => {
                    self.at += 1;
                    let minus = matches!(self.peek(), Some('-' | '−' | '+'));
                    self.at += minus as usize;
                    let Some(up) = self.atom(depth) else { self.at -= 1 + minus as usize; return Some(a).filter(|_| { self.at += 1; true }) };
                    a += &format!("{m}{{{}{}}}", if minus { "-" } else { "" }, open(&up));
                    self.rich = true;
                }
                Some(c) if raised(c).is_some() => {
                    let mut up = String::new();
                    while let Some(d) = self.peek().and_then(raised) {
                        up.push(d);
                        self.at += 1;
                    }
                    a += &format!("^{{{up}}}");
                    self.rich = true;
                }
                _ => return Some(a),
            }
        }
    }
    fn root(&mut self, depth: usize) -> String {
        self.rich = true;
        format!("\\sqrt{{{}}}", self.atom(depth).map_or(String::new(), |a| open(&a).to_string()))
    }
}

fn raised(c: char) -> Option<char> { "⁰¹²³⁴⁵⁶⁷⁸⁹ⁿ⁻".chars().zip("0123456789n-".chars()).find(|p| p.0 == c).map(|p| p.1) }

/// Without the brackets that only a line of text needs.
fn open(t: &str) -> &str {
    let Some(inner) = t.strip_prefix('(').and_then(|t| t.strip_suffix(')')) else { return t };
    let mut level = 0;
    let whole = inner.chars().all(|c| { level += (c == '(') as i32 - (c == ')') as i32; level >= 0 });
    if whole { inner } else { t }
}

/// Whether `text` holds a formula.
pub fn has(text: &str) -> bool {
    text.char_indices().any(|(i, c)| match c {
        '$' => formula_at(&text[i..]).is_some(),
        '\\' => formula_at(&text[i..]).is_some() || command_at(&text[i..]),
        _ => false,
    })
}

fn command_at(t: &str) -> bool {
    let name = &t[1..];
    let n = name.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(name.len());
    is_command(&name[..n])
}

/// The end of a formula that was written without its marks: it goes on until a plain word.
fn bare(t: &str) -> usize {
    let (mut level, mut end) = (0i32, 0);
    let mut at = 0;
    for word in t.split_inclusive(' ') {
        let plain_word = level <= 0 && !word.contains(['\\', '^', '_', '{', '}']) && word.chars().filter(|c| c.is_alphabetic()).count() > 2;
        if plain_word {
            break;
        }
        level += word.matches('{').count() as i32 - word.matches('}').count() as i32;
        at += word.len();
        end = at - (word.len() - word.trim_end().len());
    }
    end
}

/// Cuts a paragraph into words and formulas.
fn pieces(paragraph: &str) -> Vec<Piece<'_>> {
    fn words<'a>(out: &mut Vec<Piece<'a>>, t: &'a str) {
        let mut touches = !out.is_empty() && !t.starts_with(' ');
        for w in t.split(' ').filter(|w| !w.is_empty()) {
            out.push(Piece::Word(w, std::mem::take(&mut touches)));
        }
    }
    let mut out = Vec::new();
    let (mut at, mut from) = (0, 0);
    while let Some(c) = paragraph[at..].chars().next() {
        let rest = &paragraph[at..];
        if let Some((inner, display, len)) = formula_at(rest) {
            words(&mut out, &paragraph[from..at]);
            let touches = !out.is_empty() && !paragraph[..at].ends_with(' ');
            out.push(if display { Piece::Display(inner) } else { Piece::Math(inner, touches) });
            at += len;
            from = at;
        } else if c == '\\' && command_at(rest) {
            // The formula may have begun a few signs earlier in the same word.
            let start = paragraph[from..at].rfind(' ').map_or(from, |i| from + i + 1);
            words(&mut out, &paragraph[from..start]);
            let touches = !out.is_empty() && !paragraph[..start].ends_with(' ');
            let len = bare(&paragraph[start..]).max(at + c.len_utf8() - start);
            out.push(Piece::Math(&paragraph[start..start + len], touches));
            at = start + len;
            from = at;
        } else {
            at += c.len_utf8();
        }
    }
    words(&mut out, &paragraph[from..]);
    out
}

/// [`super::write`] for text with formulas.
pub fn write(text: &str, size: f64, max_w: f64, seed: u64, step: f64) -> Written {
    let mut hand = Hand { r: Rng(seed), size };
    let k = size / X_HEIGHT;
    let mut out = Written::default();
    let gap = (LINE - ASCENT - DESCENT) * size;
    let mut top = 0.0;
    let mut end_line = |hand: &mut Hand, line: &mut Ink, out: &mut Written, space: f64| {
        let line = std::mem::take(line);
        if line.strokes.is_empty() {
            return;
        }
        let (up, down) = (line.up.max(ASCENT * size), line.down.max(DESCENT * size));
        let mut y = top + up;
        if step > 0.0 && out.base > 0.0 {
            // Its long letters may reach a little into the line above.
            y = out.base + ((y - gap - 0.5 * size - out.base) / step).ceil().max(1.0) * step;
        } else if out.base == 0.0 {
            out.base = y;
        }
        out.w = out.w.max(line.w);
        let mut moved = Ink::default();
        moved.add(line, 0.0, y + 0.03 * size * hand.r.swing());
        out.strokes.extend(moved.strokes);
        out.h = y + down;
        top = out.h + space;
    };
    for paragraph in text.split('\n') {
        let mut line = Ink::default();
        // Words waiting to be written together, and their width.
        let (mut run, mut run_w) = (String::new(), 0.0);
        let mut x = 0.0;
        let space = SPACE * k;
        let flush = |hand: &mut Hand, line: &mut Ink, run: &mut String, run_w: &mut f64, x: &mut f64| {
            if !run.is_empty() {
                let b = hand.text(&std::mem::take(run), size);
                let w = b.w;
                line.add(b, *x, 0.0);
                *x += w;
            }
            *run_w = 0.0;
        };
        for piece in pieces(paragraph) {
            match piece {
                Piece::Word(w, touches) => {
                    let ww = width_of(w) * k;
                    let before = if touches || (run.is_empty() && x == 0.0) { 0.0 } else { space };
                    if !touches && x + run_w + before + ww > max_w && (x > 0.0 || !run.is_empty()) {
                        flush(&mut hand, &mut line, &mut run, &mut run_w, &mut x);
                        end_line(&mut hand, &mut line, &mut out, gap);
                        x = 0.0;
                    } else if run.is_empty() {
                        x += before;
                    } else if before > 0.0 {
                        run.push(' ');
                        run_w += before;
                    }
                    run.push_str(w);
                    run_w += ww;
                }
                Piece::Math(latex, touches) => {
                    flush(&mut hand, &mut line, &mut run, &mut run_w, &mut x);
                    let b = hand.formula(latex, size, max_w);
                    let before = if touches || x == 0.0 { 0.0 } else { space };
                    if x > 0.0 && x + before + b.w > max_w {
                        end_line(&mut hand, &mut line, &mut out, gap);
                        x = 0.0;
                    } else {
                        x += before;
                    }
                    let w = b.w;
                    line.add(b, x, 0.0);
                    x += w;
                }
                Piece::Display(latex) => {
                    flush(&mut hand, &mut line, &mut run, &mut run_w, &mut x);
                    end_line(&mut hand, &mut line, &mut out, gap);
                    line = hand.formula(latex, size, max_w);
                    end_line(&mut hand, &mut line, &mut out, gap + 0.2 * size);
                    x = 0.0;
                }
            }
        }
        flush(&mut hand, &mut line, &mut run, &mut run_w, &mut x);
        end_line(&mut hand, &mut line, &mut out, gap);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_formula_typed_as_text_is_written_as_one() {
        for (from, to) in [
            ("x = 3/4", "$x = \\frac{3}{4}$"),
            ("x = (-b + sqrt(b^2 - 4ac))/(2a)", "$x = \\frac{- b + \\sqrt{b^{2} - 4ac}}{2a}$"),
            ("Entonces x = (a + 1)/2, y ya está", "Entonces $x = \\frac{a + 1}{2}$, y ya está"),
            ("v = d/t", "$v = \\frac{d}{t}$"),
            ("E = mc²", "$E = mc^{2}$"),
            ("√12 = 2√3", "$\\sqrt{12} = 2 \\sqrt{3}$"),
            ("x^2 + y^2 = r^2", "$x^{2} + y^{2} = r^{2}$"),
            ("f(x) = sin(x)/x", "$f(x) = \\frac{\\sin (x)}{x}$"),
            ("e^(-x) y x_1 = 2", "$e^{- x}$ y $x_{1} = 2$"),
            ("deriva x^3 y luego suma", "deriva $x^{3}$ y luego suma"),
            ("10^-3", "$10^{-3}$"),
            ("$x = 3/4$", "$x = \\frac{3}{4}$"),
            ("$3/4$", "$\\frac{3}{4}$"),
            ("a = 9,8 m/s²", "$a = 9,8 m / s^{2}$"),
        ] {
            assert_eq!(settle(from), to, "{from}");
        }
        for same in ["2x = 8", "v = 20 m/s", "80 km/h", "y/o", "él/ella", "26/12/2026", "24/12", "la 3/4 parte", "https://a.b/c_d", "a/", "/", "^", "x^", "sqrt", "tu_nombre", "3 + 4 = 7"] {
            assert_eq!(settle(same), same);
        }
        // Whatever comes, it is written.
        for odd in ["((((", "x = ((1/2", "^^2/_)", "√/√", "1//2 = 3", ")/2 = x^", "x = [1/2)"] {
            super::super::write(odd, 9.0, 400.0, 1);
        }
    }

    #[test]
    fn no_mark_is_left_in_the_writing() {
        for (from, to) in [
            ("Queda:\n$$\nx = \\frac{1}{2}\n$$\nya", "Queda:\n$$x = \\frac{1}{2}$$\nya"),
            ("sale $ x = 3 $ y $y$2", "sale $x = 3$ y $y$2"),
            ("\\[\na+b\n\\] y \\( c \\)", "\\[a+b\\] y \\(c\\)"),
            ("falta $x^2 = 4", "falta x^2 = 4"),
            ("falta $$x = 4", "falta x = 4"),
            ("$$ $$ nada $$", " nada "),
            ("vale $5 o $6, y $x$ es \\$7", "vale $5 o $6, y $x$ es $7"),
            ("\\begin{cases}\na \\\\\nb\n\\end{cases}", "$$\\begin{cases} a \\\\ b \\end{cases}$$"),
            ("de $2x$ a $3x$", "de $2x$ a $3x$"),
        ] {
            assert_eq!(settle(from), to, "{from}");
            let marks: String = to.split('\n').flat_map(pieces).map(|p| match p { Piece::Word(w, _) => w, _ => "" }).collect();
            assert_eq!(marks.matches('$').count(), if to.contains("$5") { 3 } else { 0 }, "{to}: {marks}");
        }
    }

    fn width(latex: &str) -> Ink { Hand { r: Rng(3), size: 10.0 }.formula(latex, 10.0, 1e4) }

    #[test]
    fn every_sign_can_be_written() {
        let mut w = SIGNS.split_whitespace();
        while let (Some(name), Some(c)) = (w.next(), w.next()) {
            assert_eq!(c.chars().count(), 1, "{name}");
            assert!(super::super::known(c.chars().next().unwrap()), "{name} {c}");
        }
        for name in NAMES.split_whitespace().chain(OTHERS.split_whitespace()) {
            // Known commands never come out as their own name.
            if listed(OTHERS, name) && !matches!(name, "right" | "end") {
                assert_ne!(parse(&format!("\\{name}{{a}}{{b}}")), Node::Row(vec![Node::Word(name.into(), false), Node::Sym('a'), Node::Sym('b')]), "{name}");
            }
        }
    }

    #[test]
    fn a_fraction_is_taller_than_its_parts_and_a_script_stands_higher() {
        let (x, f, s) = (width("x"), width("\\frac{a+b}{c}"), width("x^{2}"));
        assert!(f.up > 1.8 * x.up && f.down > 4.0, "{} {} {}", x.up, f.up, f.down);
        assert!(s.up > x.up + 5.0);
        let sum = width("\\sum_{i=1}^{n} i");
        assert!(sum.up > 25.0 && sum.down > 15.0);
        assert!(width("\\left(\\frac{\\frac{a}{b}}{c}\\right)").up > width("(a)").up * 1.5);
        assert!(width("\\begin{pmatrix}1&0&0\\\\0&1&0\\\\0&0&1\\end{pmatrix}").down > 15.0);
    }

    #[test]
    fn formulas_are_told_from_text() {
        assert!(has("Así: $\\frac{1}{2}$") && has("\\[x\\]") && has("la raíz \\sqrt{2} vale"));
        assert!(!has("cuesta $5 y luego $6") && !has("a\\b") && !has("x = 2"));
        let kinds: Vec<u8> = pieces("De $x^2$, sale \\sqrt{a + b} = 3 siempre $$y$$").iter().map(|p| match p { Piece::Word(_, false) => 0, Piece::Word(..) => 1, Piece::Math(..) => 2, Piece::Display(_) => 3 }).collect();
        assert_eq!(kinds, [0, 2, 1, 0, 2, 0, 3]);
    }

    #[test]
    fn it_fits_the_width_and_never_fails() {
        for t in ["$$x = \\frac{-b \\pm \\sqrt{b^2-4ac}}{2a} = \\frac{12345678}{2} = 3$$", "texto largo con $a+b+c+d+e+f+g+h+i+j+k+l$ dentro de la frase"] {
            let w = write(t, 9.0, 150.0, 4, 0.0);
            assert!(w.w < 165.0 && w.h > 20.0, "{t} {} {}", w.w, w.h);
            assert!(w.strokes.iter().all(|s| s.xy.len() == 2 * s.p.len() && s.xy.iter().all(|v| v.is_finite())));
        }
        // Torn and nested input.
        let parts = ["\\frac", "{", "}", "^", "_", "\\left", "(", "\\right", "\\begin{cases}", "\\end{cases}", "&", "\\\\", "\\sqrt", "[", "]", "x", "é", "\\", "$", "\\sum", " ", "\\vec", "日"];
        let mut r = Rng(9);
        for _ in 0..3000 {
            let t: String = (0..12).map(|_| parts[(r.next() * parts.len() as f64) as usize]).collect();
            write(&format!("${t}$ {t}"), 9.0, 120.0, 1, 0.0);
        }
        write(&"{".repeat(5000), 9.0, 100.0, 1, 0.0);
        write(&format!("${}$", "\\frac{".repeat(3000)), 9.0, 100.0, 1, 0.0);
    }
}
