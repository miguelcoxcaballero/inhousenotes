//! Inline formatting contexts: the lines of a block container.
//!
//! Content is one sequence of characters (an atomic inline box is one character) plus the inline boxes that open and
//! close between them. White space is collapsed when the sequence is made, shaping happens once per text item, and
//! line breaking follows the pair table Blink uses for ASCII and simple rules for the rest.
use super::{Fragment, Layout, B};
use crate::computed::{Computed, Display, Overflow, Position, TextAlign, VAlign, WhiteSpace};
use crate::text::{unit_ceil, FontKey, LineMetrics, TextMetrics};
use crate::tree::{Id, Tree};
use std::cell::Cell;
use taffy::Size;

/// Stands for an atomic inline box in the text.
pub(crate) const ATOM: char = '\u{fffc}';
pub(crate) const ELLIPSIS: &str = "\u{2026}";

#[derive(Clone, Copy, PartialEq)]
struct Ch { c: char, at: u32, adv: f32, item: u32 }
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind { Text, Atom(B), Newline }
struct Item { node: Id, kind: Kind, level: u32, start: u32, end: u32, font: FontKey, spacing: f32, wrap: bool, collapse: bool, anywhere: bool, word: bool, all: bool }
/// An inline box (level 0 is the container itself).
struct Level {
    node: Id, parent: u32, font: FontKey, line_height: Option<f32>, valign: VAlign, raise: f32,
    /// Margin, border and padding on the left and right; vertical padding and border.
    left: f32, right: f32, ml: f32, mr: f32, top: f32, bottom: f32,
    rel: (f32, f32),
    // Computed by `shape`.
    m: LineMetrics, ascent: f32, descent: f32, shift: f32,
    open: u32, close: u32,
}
#[derive(Clone, Copy)]
enum Ev { Open(u32), Close(u32), Out(B, bool) }

#[derive(Clone, Copy, Debug)]
struct Row { start: u32, end: u32, /** Without hanging spaces. */ seen: u32, y: f32, h: f32, base: f32, w: f32, cut: Option<u32> }

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum FragKind { Text, Box }
/// One text item or inline box on one line, in the container's border box.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Frag {
    pub node: Id, pub kind: FragKind, pub x: f32, pub y: f32, pub w: f32, pub h: f32, pub base: f32,
    /// Bytes of `Ifc::text`.
    pub start: u32, pub end: u32,
    pub line: u32,
    /// Top of the line box.
    pub top: f32,
    /// Inline boxes: the box starts / ends in this fragment.
    pub first: bool, pub last: bool,
    /// Text cut by an ellipsis: bytes that stay visible, and where the ellipsis goes.
    pub cut: Option<(u32, f32)>,
    /// Behind an ellipsis or after a clamped line.
    pub hidden: bool,
}

pub(crate) struct Ifc {
    pub node: Id,
    pub text: String,
    ch: Vec<Ch>,
    items: Vec<Item>,
    levels: Vec<Level>,
    events: Vec<(u32, Ev)>,
    stack: Vec<u32>,
    /// Whether a break is possible before each char: 0 no, 1 yes, 2 forced.
    brk: Vec<u8>,
    lead: Vec<f32>, trail: Vec<f32>,
    space: bool,
    align: TextAlign,
    ellipsis: bool,
    root_wraps: bool,
    pub marker: bool,
    solid: bool,
    shaped: bool,
    pub min: Option<f32>, pub max: Option<f32>,
    rows: Vec<Row>,
    width: f32, height: f32, clamp: Option<u32>,
    pub frags: Vec<Frag>,
    statics: Vec<(B, f32, f32)>,
    origin: (f32, f32),
    pub relaid: Cell<bool>,
}

impl Ifc {
    pub fn new(node: Id, c: &Computed) -> Ifc {
        let mut s = Ifc {
            node, text: String::new(), ch: vec![], items: vec![], levels: vec![], events: vec![], stack: vec![0], brk: vec![], lead: vec![], trail: vec![], space: true,
            align: c.text_align, ellipsis: c.ellipsis && c.overflow_x != Overflow::Visible, root_wraps: !matches!(c.white_space, WhiteSpace::NoWrap | WhiteSpace::Pre), marker: false, solid: false, shaped: false, min: None, max: None, rows: vec![],
            width: f32::NAN, height: 0.0, clamp: None, frags: vec![], statics: vec![], origin: (0.0, 0.0), relaid: Cell::new(false),
        };
        s.levels.push(level(node, 0, c, true));
        s
    }
    /// The text of a control: nothing collapses, only `\n` breaks (and lines wrap where the caller gives a width).
    pub fn plain(node: Id, text: &str, c: &Computed) -> Ifc {
        let mut i = Ifc::new(node, c);
        i.push_text(node, text, c, WhiteSpace::PreWrap);
        i
    }
    pub fn text(&mut self, node: Id, s: &str, c: &Computed) { self.push_text(node, s, c, c.white_space) }
    fn push_text(&mut self, node: Id, s: &str, c: &Computed, ws: WhiteSpace) {
        let collapse = matches!(ws, WhiteSpace::Normal | WhiteSpace::NoWrap | WhiteSpace::PreLine);
        let lines = matches!(ws, WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::PreLine);
        let start = self.ch.len() as u32;
        let item = self.items.len() as u32;
        let mut word_start = true;
        for c0 in s.chars() {
            let mut c1 = c0;
            if c1 == '\r' { continue }
            if matches!(c1, '\n' | '\t' | ' ' | '\x0c') {
                if c1 == '\n' && lines {
                    if collapse && self.space { self.drop_space() }
                    self.push('\n', item);
                    self.space = true;
                    self.solid = true;
                    word_start = true;
                    continue;
                }
                if collapse {
                    word_start = true;
                    if self.space { continue }
                    self.space = true;
                    self.push(' ', item);
                    continue;
                }
                c1 = if c1 == '\t' { '\t' } else { ' ' };
                self.push(c1, item);
                self.space = false;
                self.solid = true;
                continue;
            }
            self.space = false;
            self.solid = true;
            match c.text_transform {
                1 => { for u in c1.to_uppercase() { self.push(u, item) } }
                2 => { for u in c1.to_lowercase() { self.push(u, item) } }
                3 if word_start && c1.is_alphabetic() => { for u in c1.to_uppercase() { self.push(u, item) } }
                _ => self.push(c1, item),
            }
            word_start = false;
        }
        let end = self.ch.len() as u32;
        self.items.push(Item {
            node, kind: Kind::Text, level: *self.stack.last().unwrap(), start, end, font: FontKey::of(c), spacing: c.letter_spacing,
            wrap: matches!(ws, WhiteSpace::Normal | WhiteSpace::PreWrap | WhiteSpace::PreLine), collapse, anywhere: c.break_anywhere, word: c.break_word || c.break_anywhere, all: c.break_all,
        });
    }
    fn push(&mut self, c: char, item: u32) {
        self.ch.push(Ch { c, at: self.text.len() as u32, adv: 0.0, item });
        self.text.push(c);
    }
    /// Removes the collapsible space before a preserved newline.
    fn drop_space(&mut self) {
        if self.ch.last().is_some_and(|c| c.c == ' ') { let at = self.ch.pop().unwrap().at; self.text.truncate(at as usize) }
    }
    pub fn newline(&mut self, node: Id) {
        self.drop_space();
        let item = self.items.len() as u32;
        let start = self.ch.len() as u32;
        self.push('\n', item);
        self.space = true;
        self.solid = true;
        let level = *self.stack.last().unwrap();
        let font = self.levels[level as usize].font;
        self.items.push(Item { node, kind: Kind::Newline, level, start, end: start + 1, font, spacing: 0.0, wrap: true, collapse: true, anywhere: false, word: false, all: false });
    }
    pub fn atom(&mut self, node: Id, b: B) {
        let item = self.items.len() as u32;
        let start = self.ch.len() as u32;
        self.push(ATOM, item);
        self.space = false;
        self.solid = true;
        let level = *self.stack.last().unwrap();
        let font = self.levels[level as usize].font;
        self.items.push(Item { node, kind: Kind::Atom(b), level, start, end: start + 1, font, spacing: 0.0, wrap: true, collapse: false, anywhere: false, word: false, all: false });
    }
    pub fn out(&mut self, b: B, inline: bool) { self.events.push((self.ch.len() as u32, Ev::Out(b, inline))) }
    pub fn open(&mut self, node: Id, c: &Computed) {
        let mut l = level(node, *self.stack.last().unwrap(), c, false);
        l.open = self.ch.len() as u32;
        if l.left != 0.0 || l.right != 0.0 { self.solid = true }
        let i = self.levels.len() as u32;
        self.levels.push(l);
        self.events.push((self.ch.len() as u32, Ev::Open(i)));
        self.stack.push(i);
    }
    pub fn close(&mut self, _: Id, _: &Computed) {
        let i = self.stack.pop().unwrap();
        self.levels[i as usize].close = self.ch.len() as u32;
        self.events.push((self.ch.len() as u32, Ev::Close(i)));
    }
    /// Something that makes a line box.
    pub fn has_content(&self) -> bool { self.solid }
    pub fn outs(&self) -> impl Iterator<Item = B> + '_ { self.events.iter().filter_map(|(_, e)| if let Ev::Out(b, _) = e { Some(*b) } else { None }) }
    pub fn atoms(&self) -> impl Iterator<Item = B> + '_ { self.items.iter().filter_map(|i| if let Kind::Atom(b) = i.kind { Some(b) } else { None }) }
    /// Atomic and out-of-flow boxes of the lines.
    pub fn boxes(&self) -> Vec<B> { self.atoms().chain(self.outs()).collect() }
    pub fn boxes_with_inline_cb(&self, t: &Tree) -> Vec<(B, Id)> {
        let mut v: Vec<(B, Id)> = self.atoms().map(|b| (b, Id::NONE)).collect();
        let mut open: Vec<Id> = vec![];
        for (_, e) in &self.events {
            match e {
                Ev::Open(l) => open.push(self.levels[*l as usize].node),
                Ev::Close(_) => { open.pop(); }
                Ev::Out(b, _) => v.push((*b, open.iter().rev().copied().find(|n| t.style(*n).position != Position::Static).unwrap_or(Id::NONE))),
            }
        }
        v
    }
    /// The nodes whose geometry these lines define: text and inline elements.
    pub fn nodes(&self) -> impl Iterator<Item = Id> + '_ {
        self.items.iter().filter(|i| i.kind == Kind::Text).map(|i| i.node).chain(self.levels.iter().skip(1).map(|l| l.node))
    }
    pub fn forget(&mut self) { self.min = None; self.max = None; self.width = f32::NAN; self.shaped = false; }

    // ---- measuring -------------------------------------------------------------------------------------------------
    pub fn shape(&mut self, l: &mut Layout, _: &Tree) {
        if self.shaped { return }
        self.shaped = true;
        let mut adv: Vec<f32> = Vec::new();
        for i in &self.items {
            if i.kind != Kind::Text || i.start == i.end { continue }
            let (a, b) = (i.start as usize, i.end as usize);
            let bytes = self.ch[a].at as usize..self.ch.get(b).map_or(self.text.len(), |c| c.at as usize);
            adv.clear();
            l.fonts.advance(&i.font, &self.text[bytes], i.spacing != 0.0, &mut adv);
            for (c, w) in self.ch[a..b].iter_mut().zip(&adv) {
                c.adv = match c.c { '\n' => 0.0, '\t' => i.font.size * 0.25 * 8.0, _ if *w == 0.0 => 0.0, _ => w + i.spacing };
            }
        }
        for i in 0..self.levels.len() {
            let v = &self.levels[i];
            let m = l.fonts.line(&v.font);
            let h = v.line_height.unwrap_or(m.height);
            let half = l.fonts.floor((h - m.ascent - m.descent) / 2.0);
            let p = &self.levels[v.parent as usize];
            let shift = if i == 0 { 0.0 } else {
                p.shift - v.raise + match v.valign {
                    VAlign::Sub => p.font.size / 5.0 + 1.0 / l.vp.dpr,
                    VAlign::Super => -(p.font.size / 3.0 + 1.0 / l.vp.dpr),
                    VAlign::Middle => -p.m.x_height / 2.0 + (m.ascent - m.descent) / 2.0,
                    VAlign::TextTop => m.ascent - p.m.ascent,
                    VAlign::TextBottom => p.m.descent - m.descent,
                    _ => 0.0,
                }
            };
            let v = &mut self.levels[i];
            (v.m, v.ascent, v.descent, v.shift) = (m, half + m.ascent, h - half - m.ascent, shift);
        }
        self.breaks();
        self.edges();
    }
    fn edges(&mut self) {
        self.lead.clear();
        self.trail.clear();
        if self.levels.iter().all(|l| l.left == 0.0 && l.right == 0.0) { return }
        let n = self.ch.len();
        self.lead.resize(n + 1, 0.0);
        self.trail.resize(n + 1, 0.0);
        for l in self.levels.iter().skip(1) {
            self.lead[l.open as usize] += l.left;
            if l.close > l.open { self.trail[l.close as usize - 1] += l.right } else { self.lead[l.open as usize] += l.right }
        }
    }
    fn lead(&self, i: usize) -> f32 { self.lead.get(i).copied().unwrap_or(0.0) }
    fn trail(&self, i: usize) -> f32 { self.trail.get(i).copied().unwrap_or(0.0) }
    fn breaks(&mut self) {
        self.brk.clear();
        self.brk.resize(self.ch.len(), 0);
        for i in 1..self.ch.len() {
            let (p, c) = (self.ch[i - 1], self.ch[i]);
            let (pi, ci) = (&self.items[p.item as usize], &self.items[c.item as usize]);
            self.brk[i] = if p.c == '\n' { 2 }
            else if c.c == ' ' || c.c == '\n' || c.c == '\t' { 0 }
            else if p.c == ' ' || p.c == '\t' { pi.wrap as u8 }
            else if p.c == ATOM || c.c == ATOM {
                // Around an atomic box a line may break unless the text around it does not wrap.
                let glue = |c: char| c == '\u{a0}' || c == '\u{2060}';
                let wrap = |i: &Item| i.kind != Kind::Text || i.wrap;
                (wrap(pi) && wrap(ci) && self.root_wraps && !glue(p.c) && !glue(c.c)) as u8
            }
            else if !(pi.wrap && ci.wrap) { 0 }
            else if ci.all && !c.c.is_ascii_punctuation() { 1 }
            else { let before = if i >= 2 { self.ch[i - 2].c } else { ' ' }; can_break(before, p.c, c.c) as u8 };
        }
    }
    pub fn set_atom_widths(&mut self, w: &[f32]) {
        let mut k = 0;
        for i in &self.items { if let Kind::Atom(_) = i.kind { self.ch[i.start as usize].adv = w[k]; k += 1 } }
    }
    fn hangs(&self, i: usize) -> bool { let c = &self.ch[i]; c.c == ' ' && self.items[c.item as usize].wrap || c.c == ' ' && self.items[c.item as usize].collapse || c.c == '\n' }
    /// Width of chars `a..b` as Chrome adds it up: each text item rounded up to a layout unit.
    fn span(&self, a: usize, b: usize) -> f32 {
        let (mut total, mut run, mut item) = (0.0, 0.0, u32::MAX);
        for i in a..b {
            let c = &self.ch[i];
            if c.item != item { total += unit_ceil(run); run = 0.0; item = c.item }
            run += c.adv;
            total += self.lead(i) + self.trail(i);
        }
        total + unit_ceil(run)
    }
    fn trimmed(&self, a: usize, b: usize) -> usize { let mut e = b; while e > a && self.hangs(e - 1) { e -= 1 } e }
    pub fn min_content(&self) -> f32 {
        let (mut w, mut start) = (0.0f32, 0);
        for i in 1..=self.ch.len() {
            let any = i < self.ch.len() && { let it = &self.items[self.ch[i].item as usize]; (it.anywhere || it.all) && it.wrap && self.ch[i].adv > 0.0 };
            if i == self.ch.len() || self.brk[i] != 0 || any { w = w.max(self.span(start, self.trimmed(start, i))); start = i }
        }
        w
    }
    pub fn max_content(&self) -> f32 {
        let (mut w, mut start) = (0.0f32, 0);
        for i in 1..=self.ch.len() { if i == self.ch.len() || self.brk[i] == 2 { w = w.max(self.span(start, self.trimmed(start, i))); start = i } }
        w
    }

    pub fn break_lines(&mut self, width: f32) {
        self.rows.clear();
        let n = self.ch.len();
        let limit = width + 1.0 / 64.0;
        let mut start = 0;
        while start < n || self.rows.is_empty() {
            let mut end = n;
            let mut can: Option<usize> = None;
            // `w`: up to the last visible char, `t`: with everything (rounded per item like `span`).
            let (mut done, mut run, mut item) = (0.0f32, 0.0f32, u32::MAX);
            for i in start..n {
                let c = self.ch[i];
                if i > start {
                    if self.brk[i] == 2 { end = i; break }
                    if self.brk[i] == 1 { can = Some(i) }
                }
                if c.item != item { done += unit_ceil(run); run = 0.0; item = c.item }
                run += c.adv;
                let trail = self.trail(i);
                done += self.lead(i) + trail;
                if self.hangs(i) { continue }
                if done + unit_ceil(run) > limit {
                    if let Some(p) = can { end = p; break }
                    let it = &self.items[c.item as usize];
                    if i > start && it.word && it.wrap && c.adv > 0.0 { end = i; break }
                    // Too long and unbreakable: the line ends at the next opportunity.
                    end = (i + 1..n).find(|j| self.brk[*j] != 0).unwrap_or(n);
                    break;
                }
            }
            let seen = self.trimmed(start, end);
            self.rows.push(Row { start: start as u32, end: end as u32, seen: seen as u32, y: 0.0, h: 0.0, base: 0.0, w: 0.0, cut: None });
            if end == n { break }
            start = end;
        }
    }

    /// Breaks lines for `width` and stacks them; returns the height (of the first `clamp` lines).
    pub fn layout(&mut self, l: &mut Layout, t: &Tree, _: &Computed, width: f32, clamp: Option<u32>) -> f32 {
        let atoms = self.items.iter().any(|i| matches!(i.kind, Kind::Atom(_)));
        if self.width == width && !atoms && self.clamp == clamp { return self.height }
        self.width = width;
        self.clamp = clamp;
        self.break_lines(width);
        let mut y = 0.0;
        let mut rows = std::mem::take(&mut self.rows);
        let mut height = 0.0;
        for (k, r) in rows.iter_mut().enumerate() {
            let (asc, desc) = self.extent_of(l, t, r);
            (r.y, r.h, r.base) = (y, asc + desc, y + asc);
            y += r.h;
            if clamp.is_none_or(|c| (k as u32) < c) { height = y }
        }
        if !self.solid { height = 0.0 }
        self.rows = rows;
        self.height = height;
        height
    }
    fn extent_of(&self, l: &Layout, t: &Tree, r: &Row) -> (f32, f32) {
        let root = &self.levels[0];
        let (mut asc, mut desc) = (root.ascent, root.descent);
        let mut tall = 0.0f32;
        let mut seen = u32::MAX;
        // Inline boxes count even when they are empty.
        for v in self.levels.iter().skip(1) {
            if v.open < r.end.max(r.start + 1) && v.close >= r.start && !(v.close == r.start && v.open < r.start) {
                asc = asc.max(v.ascent - v.shift);
                desc = desc.max(v.descent + v.shift);
            }
        }
        for i in r.start..r.end {
            let it = self.ch[i as usize].item;
            if it == seen { continue }
            seen = it;
            let it = &self.items[it as usize];
            if let Kind::Atom(b) = it.kind {
                let p = &self.levels[it.level as usize];
                let h = outer_h(l, b);
                match t.style(it.node).vertical_align {
                    VAlign::Top | VAlign::Bottom => tall = tall.max(h),
                    _ => { let a = atom_ascent(l, t, it.node, b, p); asc = asc.max(a - p.shift); desc = desc.max(h - a + p.shift) }
                }
            }
        }
        if tall > asc + desc { desc = tall - asc }
        (asc, desc)
    }

    /// Positions everything on the broken lines. Returns the first and last baselines from the border box.
    pub fn place(&mut self, l: &mut Layout, t: &Tree, inner: Size<Option<f32>>, left: f32, top: f32) -> (Option<f32>, Option<f32>) {
        let width = inner.width.unwrap();
        self.origin = (left, top);
        let mut frags = Vec::with_capacity(self.items.len() + self.levels.len());
        self.statics.clear();
        let mut open: Vec<(u32, f32, bool)> = vec![]; // level, x of the border edge, starts here
        let mut ev = 0;
        let rows = std::mem::take(&mut self.rows);
        let mut out = Vec::with_capacity(rows.len());
        let count = rows.len();
        let limit = self.clamp.map_or(usize::MAX, |c| c as usize);
        let root = &self.levels[0];
        let (root_font, root_level) = (root.font, root.m);
        let _ = root_level;
        let mut dots = 0.0;
        if self.ellipsis || count > limit { let mut v = vec![]; l.fonts.advance(&root_font, ELLIPSIS, false, &mut v); dots = v.iter().sum() }
        for (k, mut r) in rows.into_iter().enumerate() {
            r.w = self.span(r.start as usize, r.seen as usize);
            let free = (width - r.w).max(0.0);
            let mut x = left + match self.align { TextAlign::Center => free / 2.0, TextAlign::Right | TextAlign::End => free, _ => 0.0 };
            for o in &mut open { o.1 = x; o.2 = false }
            let base = top + r.base;
            let cut = if k + 1 == limit && count > limit { Some(true) } else if self.ellipsis && r.w > width + 0.5 { Some(false) } else { None };
            let edge = left + width - dots;
            let mut cut_done = false;
            let hidden_line = k >= limit;
            let last_row = k + 1 == count;
            let mut i = r.start;
            loop {
                // Boxes that open, close or take their static position before char `i`.
                while ev < self.events.len() && self.events[ev].0 <= i && (self.events[ev].0 < r.end || last_row || matches!(self.events[ev].1, Ev::Close(_)) || (self.events[ev].0 == r.end && r.start == r.end)) {
                    match self.events[ev].1 {
                        Ev::Open(n) => { let v = &self.levels[n as usize]; open.push((n, x + v.ml, true)); x += v.left; }
                        Ev::Close(n) => {
                            let v = &self.levels[n as usize];
                            let p = open.iter().rposition(|o| o.0 == n);
                            if let Some(p) = p {
                                let o = open.remove(p);
                                x += v.right;
                                frags.push(self.box_frag(v, o.1, x - v.mr, base, k as u32, o.2, true, hidden_line));
                            }
                        }
                        Ev::Out(b, inline) => {
                            let blank = i == r.start;
                            self.statics.push(if inline { (b, x, top + r.y) } else { (b, left, top + r.y + if blank { 0.0 } else { r.h }) });
                        }
                    }
                    ev += 1;
                }
                if i >= r.end { break }
                let it = &self.items[self.ch[i as usize].item as usize];
                // The next event inside this item ends the fragment.
                let mut stop = it.end.min(r.end);
                if ev < self.events.len() { stop = stop.min(self.events[ev].0.max(i + 1)) }
                let v = &self.levels[it.level as usize];
                match it.kind {
                    Kind::Atom(b) => {
                        let bx = &l.bx[b as usize];
                        let h = bx.h + bx.margin.top + bx.margin.bottom;
                        let y = match t.style(it.node).vertical_align {
                            VAlign::Top => top + r.y,
                            VAlign::Bottom => top + r.y + r.h - h,
                            _ => base + v.shift - atom_ascent(l, t, it.node, b, v),
                        };
                        let (dx, dy) = super::flow::relative_offset(t.style(it.node), inner);
                        let w = self.ch[i as usize].adv;
                        let bx = &mut l.bx[b as usize];
                        (bx.x, bx.y) = (x + bx.margin.left + dx + v.rel.0, y + bx.margin.top + dy + v.rel.1);
                        x += w;
                    }
                    Kind::Newline => {}
                    Kind::Text => {
                        let vis = stop.min(r.seen).max(i);
                        let w: f32 = self.ch[i as usize..vis as usize].iter().map(|c| c.adv).sum();
                        let w = unit_ceil(w);
                        let at = |i: u32| self.ch.get(i as usize).map_or(self.text.len() as u32, |c| c.at);
                        let mut f = Frag { node: it.node, kind: FragKind::Text, x: x + v.rel.0, y: base + v.shift - v.m.ascent + v.rel.1, w, h: v.m.ascent + v.m.descent, base: base + v.shift + v.rel.1, start: at(i), end: at(vis), line: k as u32, top: top + r.y, first: false, last: false, cut: None, hidden: hidden_line || cut_done };
                        if let Some(clamped) = cut {
                            let end = x + w;
                            let is_last = vis >= r.seen;
                            if !cut_done && (end > edge + 0.01 && (!clamped || end > edge) || is_last && clamped || end > left + width) {
                                let mut px = x;
                                let mut e = i;
                                while e < vis && px + self.ch[e as usize].adv <= edge + 0.01 { px += self.ch[e as usize].adv; e += 1 }
                                // At least one character stays.
                                if e == i && frags.iter().all(|f: &Frag| f.line != k as u32) && vis > i { px += self.ch[e as usize].adv; e += 1 }
                                f.cut = Some((at(e), px));
                                cut_done = true;
                            }
                        }
                        if vis > i || i == r.start { frags.push(f) }
                        x += w;
                    }
                }
                i = stop;
            }
            for o in &open { let v = &self.levels[o.0 as usize]; frags.push(self.box_frag(v, o.1, x, base, k as u32, o.2, false, hidden_line)) }
            out.push(r);
        }
        self.rows = out;
        if self.frags != frags { self.relaid.set(true) }
        self.frags = frags;
        let vis = &self.rows[..self.rows.len().min(limit)];
        if !self.solid { return (None, None) }
        (vis.first().map(|r| top + r.base), vis.last().map(|r| top + r.base))
    }
    #[allow(clippy::too_many_arguments)]
    fn box_frag(&self, v: &Level, x0: f32, x1: f32, base: f32, line: u32, first: bool, last: bool, hidden: bool) -> Frag {
        Frag { node: v.node, kind: FragKind::Box, x: x0 + v.rel.0, y: base + v.shift - v.m.ascent - v.top + v.rel.1, w: (x1 - x0).max(0.0), h: v.m.ascent + v.m.descent + v.top + v.bottom, base: base + v.shift, start: 0, end: 0, line, top: 0.0, first, last, cut: None, hidden }
    }

    // ---- results ---------------------------------------------------------------------------------------------------
    pub fn static_of(&self, b: B) -> Option<(f32, f32)> { self.statics.iter().find(|s| s.0 == b).map(|s| (s.1, s.2)) }
    pub fn fragments(&self, id: Id) -> impl Iterator<Item = Fragment> + '_ { self.frags.iter().filter(move |f| f.node == id && f.w + f.h > 0.0).map(|f| Fragment { x: f.x, y: f.y, w: f.w, h: f.h }) }
    /// Union of the fragments of every node.
    pub fn unions(&self) -> Vec<(Id, Fragment)> {
        let mut v: Vec<(Id, Fragment)> = vec![];
        for f in &self.frags {
            match v.iter_mut().rev().find(|u| u.0 == f.node) {
                Some((_, u)) => { let (r, b) = ((u.x + u.w).max(f.x + f.w), (u.y + u.h).max(f.y + f.h)); u.x = u.x.min(f.x); u.y = u.y.min(f.y); u.w = r - u.x; u.h = b - u.y; }
                None => v.push((f.node, Fragment { x: f.x, y: f.y, w: f.w, h: f.h })),
            }
        }
        v
    }
    /// Right and bottom edges of the lines, from the border box.
    pub fn extent(&self) -> (f32, f32) {
        let r = self.frags.iter().map(|f| f.x + f.w).fold(self.rows.iter().map(|r| self.origin.0 + r.w).fold(0.0, f32::max), f32::max);
        (r, self.frags.iter().filter(|f| !f.hidden).map(|f| f.y + f.h).fold(self.rows.last().map_or(0.0, |r| self.origin.1 + r.y + r.h), f32::max))
    }
    /// Lines as (top, height, baseline) from the border box; for list markers and tests.
    pub fn line(&self, i: usize) -> Option<(f32, f32, f32)> { self.rows.get(i).map(|r| (self.origin.1 + r.y, r.h, self.origin.1 + r.base)) }
    pub fn line_count(&self) -> usize { self.rows.len() }
    /// Bytes and width of every row (after `break_lines`).
    pub fn rows_text(&self) -> Vec<(usize, usize, f32)> {
        let at = |i: u32| self.ch.get(i as usize).map_or(self.text.len(), |c| c.at as usize);
        self.rows.iter().map(|r| (at(r.start), at(r.seen), self.ch[r.start as usize..r.seen as usize].iter().map(|c| c.adv).sum())).collect()
    }
    /// Byte index nearest to `x` on a row (after `break_lines`).
    pub fn nearest(&self, row: usize, x: f32) -> usize {
        let Some(r) = self.rows.get(row.min(self.rows.len().saturating_sub(1))) else { return 0 };
        let mut at = 0.0;
        for i in r.start..r.end {
            let c = &self.ch[i as usize];
            if c.c == '\n' || x < at + c.adv / 2.0 { return c.at as usize }
            at += c.adv;
        }
        self.ch.get(r.end as usize).map_or(self.text.len(), |c| if (r.end as usize) < self.ch.len() && r.end > r.start { self.ch[r.end as usize - 1].at as usize } else { c.at as usize })
    }
    /// Prefix width of the first `bytes` bytes of a one-line control text.
    pub fn prefix(&self, bytes: usize) -> f32 { self.ch.iter().take_while(|c| (c.at as usize) < bytes).map(|c| c.adv).sum() }
}

fn outer_h(l: &Layout, b: B) -> f32 { let x = &l.bx[b as usize]; x.h + x.margin.top + x.margin.bottom }
/// Distance from an atomic box's top margin edge to the baseline of its parent inline box.
fn atom_ascent(l: &Layout, t: &Tree, id: Id, b: B, p: &Level) -> f32 {
    let x = &l.bx[b as usize];
    let c = t.style(id);
    let h = outer_h(l, b);
    match c.vertical_align {
        VAlign::Middle => h / 2.0 + p.m.x_height / 2.0,
        VAlign::TextTop => p.m.ascent,
        VAlign::TextBottom => h - p.m.descent,
        v => {
            let clipped = c.overflow_y != Overflow::Visible && matches!(c.display, Display::InlineBlock) && t.tag(id) != "button";
            let base = if clipped && !matches!(x.what, super::What::Replaced(_)) { h } else { x.base.1.map_or(h, |b| b + x.margin.top) };
            base + c.raise + match v { VAlign::Sub => -(p.font.size / 5.0 + 1.0 / l.vp.dpr), VAlign::Super => p.font.size / 3.0 + 1.0 / l.vp.dpr, _ => 0.0 }
        }
    }
}

fn level(node: Id, parent: u32, c: &Computed, root: bool) -> Level {
    let px = |l: crate::computed::Len| l.resolve(0.0).unwrap_or(0.0);
    let (ml, mr) = (px(c.margin.left), px(c.margin.right));
    let zero = LineMetrics::default();
    Level {
        node, parent, font: FontKey::of(c), line_height: c.line_height.map(super::flow::unit), valign: if root { VAlign::Baseline } else { c.vertical_align }, raise: if root { 0.0 } else { c.raise },
        left: if root { 0.0 } else { ml + c.border.left + px(c.padding.left) }, right: if root { 0.0 } else { mr + c.border.right + px(c.padding.right) }, ml, mr,
        top: if root { 0.0 } else { c.border.top + px(c.padding.top) }, bottom: if root { 0.0 } else { c.border.bottom + px(c.padding.bottom) },
        rel: if root { (0.0, 0.0) } else { super::flow::relative_offset(c, Size { width: None, height: None }) },
        m: zero, ascent: 0.0, descent: 0.0, shift: 0.0, open: 0, close: 0,
    }
}

/// Whether a line may break between `a` and `b` (neither a space); `z` is the character before `a`.
fn can_break(z: char, a: char, b: char) -> bool {
    if a.is_ascii() && b.is_ascii() {
        // Blink's ASCII pair table: before opening brackets after punctuation, and after `-` and `?`.
        return match a {
            '-' => if b.is_ascii_digit() { z.is_ascii_alphanumeric() } else { b.is_ascii_alphanumeric() || "#%&(*+-<=>@[\\^_`{|~".contains(b) },
            '?' => b.is_ascii_alphanumeric() || "#$%&(*+-<=>@[\\^_`{|~".contains(b),
            '$' | '\'' | '(' | '/' | '<' | '@' | '[' | '^' | '_' | '`' | '{' => false,
            _ if a.is_ascii_alphanumeric() => false,
            _ => matches!(b, '(' | '<' | '[' | '{'),
        };
    }
    if matches!(a, '\u{a0}' | '\u{2060}' | '\u{202f}' | '\u{200d}' | '\u{feff}') || matches!(b, '\u{a0}' | '\u{2060}' | '\u{202f}' | '\u{200d}' | '\u{feff}') { return false }
    if a == '\u{200b}' { return true }
    if matches!(b, '\u{fe00}'..='\u{fe0f}' | '\u{300}'..='\u{36f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{2026}' | '\u{2025}') { return false }
    let closes = |c: char| matches!(c, ')' | ']' | '}' | '!' | '?' | '.' | ',' | ':' | ';' | '%' | '\u{3001}' | '\u{3002}' | '\u{300d}' | '\u{300f}' | '\u{3011}' | '\u{3015}' | '\u{3009}' | '\u{300b}' | '\u{ff01}' | '\u{ff09}' | '\u{ff0c}' | '\u{ff0e}' | '\u{ff1a}' | '\u{ff1b}' | '\u{ff1f}' | '\u{3005}' | '\u{201d}' | '\u{2019}' | '\u{bb}');
    let opens = |c: char| matches!(c, '(' | '[' | '{' | '\u{300c}' | '\u{300e}' | '\u{3010}' | '\u{3014}' | '\u{3008}' | '\u{300a}' | '\u{ff08}' | '\u{201c}' | '\u{2018}' | '\u{ab}' | '\u{bf}' | '\u{a1}');
    if closes(b) || opens(a) { return false }
    if matches!(a, '\u{2014}' | '\u{2013}' | '\u{2010}' | '\u{2026}' | '\u{ad}') { return true }
    if b == '\u{2014}' { return true }
    if a == '-' { return b.is_alphabetic() }
    ideographic(a) || ideographic(b)
}
fn ideographic(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{2fff}' | '\u{3040}'..='\u{31ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}' | '\u{f900}'..='\u{faff}' | '\u{ff66}'..='\u{ff9d}' | '\u{1f000}'..='\u{1faff}' | '\u{20000}'..='\u{3ffff}' | '\u{3000}'..='\u{303f}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Fonts;
    fn lines(s: &str, width: f32, f: impl FnOnce(&mut Computed)) -> Vec<String> {
        let mut c = Computed { family: crate::computed::Family::DmSans, font_size: 16.0, ..Default::default() };
        f(&mut c);
        let (mut l, t) = (Layout::new(Fonts::bundled()), Tree::new());
        let mut i = Ifc::new(Id::BODY, &c);
        i.text(Id::BODY, s, &c);
        i.shape(&mut l, &t);
        i.break_lines(width);
        i.rows.iter().map(|r| i.ch[r.start as usize..r.seen as usize].iter().map(|c| c.c).collect()).collect()
    }
    #[test]
    fn wraps_and_collapses() {
        assert_eq!(lines("  Real   notebooks\n in your  own hand ", 100.0, |_| {}), ["Real", "notebooks in", "your own", "hand"]);
        assert_eq!(lines("a well-known fact", 60.0, |_| {}), ["a well-", "known", "fact"]);
        assert_eq!(lines("one two", 10.0, |c| c.white_space = WhiteSpace::NoWrap), ["one two"]);
        assert_eq!(lines("a \n b", 100.0, |c| c.white_space = WhiteSpace::PreLine), ["a", "b"]);
        assert_eq!(lines("a \n  b", 100.0, |c| c.white_space = WhiteSpace::PreWrap), ["a", "  b"]);
        assert_eq!(lines("abcdefgh", 30.0, |c| c.break_anywhere = true).len(), 3);
        assert_eq!(lines("\u{65e5}\u{672c}\u{8a9e}\u{3002}", 20.0, |_| {}), ["\u{65e5}", "\u{672c}", "\u{8a9e}\u{3002}"]);
    }
}
