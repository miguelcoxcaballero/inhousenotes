//! Absolutely and fixed positioned boxes (CSS 2.1 §10.3.7, §10.6.4 and flex/grid static positions).
use super::flow::{Flow, NONE};
use super::{Layout, What, B};
use crate::computed::{Align, FlexDirection, Len};
use crate::tree::{Id, Tree};
use taffy::prelude::*;
use taffy::{LayoutInput, Line, RequestedAxis, RunMode, SizingMode};

impl Layout {
    /// In-flow layout of the document, then every out-of-flow box, containing blocks first.
    pub(super) fn flow(&mut self, t: &Tree) {
        let vp = self.vp;
        let root = self.root;
        let outs = std::mem::take(&mut self.outs);
        let mut f = Flow { l: self, t };
        let size = Size { width: Some(vp.w), height: Some(vp.h) };
        let o = f.compute(root, LayoutInput {
            known_dimensions: Size { width: Some(vp.w), height: None }, parent_size: size, available_space: Size { width: AvailableSpace::Definite(vp.w), height: AvailableSpace::Definite(vp.h) },
            sizing_mode: SizingMode::InherentSize, run_mode: RunMode::PerformLayout, axis: RequestedAxis::Both, vertical_margins_are_collapsible: Line::FALSE,
        });
        let m = f.model(root, size);
        f.l.bx[root as usize].margin = crate::computed::Sides::all(0.0);
        set_edges(f.l, root, &m);
        let r = &mut f.l.bx[root as usize];
        (r.x, r.y, r.w, r.h) = (0.0, 0.0, o.size.width, o.size.height);
        for &b in &outs { f.position(b, vp.w, vp.h) }
        self.outs = outs;
    }
    /// Offset of a box's border box from that of an ancestor in the box tree (0: the viewport).
    fn offset_to(&self, mut b: B, stop: B) -> (f32, f32) {
        let (mut x, mut y) = (0.0, 0.0);
        while b != stop && b != 0 {
            let v = &self.bx[b as usize];
            x += v.x;
            y += v.y;
            b = if v.out != 0 { v.cb } else { v.parent };
        }
        (x, y)
    }
}

fn set_edges(l: &mut Layout, b: B, m: &super::flow::Model) {
    let side = |r: Rect<f32>| crate::computed::Sides { top: r.top, right: r.right, bottom: r.bottom, left: r.left };
    let x = &mut l.bx[b as usize];
    (x.border, x.padding) = (side(m.border), side(m.padding));
}

impl Flow<'_> {
    fn position(&mut self, b: B, vw: f32, vh: f32) {
        let x = &self.l.bx[b as usize];
        let (cb, parent, id) = (x.cb, x.parent, x.node);
        let t: &Tree = self.t;
        let c = t.style(id);
        // Padding box of the containing block.
        let (cw, ch, ox, oy) = if cb == 0 { (vw, vh, 0.0, 0.0) } else {
            let v = &self.l.bx[cb as usize];
            (v.w - v.border.left - v.border.right, v.h - v.border.top - v.border.bottom, v.border.left, v.border.top)
        };
        let area = Size { width: Some(cw), height: Some(ch) };
        let m = self.model(b, area);
        let r = |l: Len, d: f32| l.resolve(d);
        let (left, right, top, bottom) = (r(c.inset.left, cw), r(c.inset.right, cw), r(c.inset.top, ch), r(c.inset.bottom, ch));
        let (ml, mr, mt, mb) = (m.margin.left, m.margin.right, m.margin.top, m.margin.bottom);
        let sum = |a: Option<f32>, b: Option<f32>| a.unwrap_or(0.0) + b.unwrap_or(0.0);
        let clamp = |v: f32, min: Option<f32>, max: Option<f32>| { let v = max.map_or(v, |m| v.min(m)); min.map_or(v, |m| v.max(m)) };
        let replaced = matches!(self.l.bx[b as usize].what, What::Replaced(_));
        let shrink = self.l.bx[b as usize].shrink;

        // The static position comes first: it also bounds shrink-to-fit widths.
        let stat = if (left.is_none() && right.is_none()) || (top.is_none() && bottom.is_none()) { self.static_position(b, parent, cb, ox, oy) } else { Static::default() };
        let space_w = cw - sum(ml, mr);
        let mut width = m.size.width.map(|w| clamp(w, m.min.width, m.max.width).max(m.pb.width));
        let mut height = m.size.height.map(|h| clamp(h, m.min.height, m.max.height).max(m.pb.height));
        let ratio = self.l.bx[b as usize].style.aspect_ratio;
        if !replaced {
            if width.is_none() {
                if let (Some(l), Some(r), false) = (left, right, shrink) { width = Some(clamp((space_w - l - r).max(m.pb.width), m.min.width, m.max.width)) }
                else if let (Some(h), Some(r)) = (height, ratio) { width = Some(clamp(h * r, m.min.width, m.max.width)) }
                else {
                    let taken = match (left, right) { (Some(l), Some(r)) => l + r, (Some(v), None) | (None, Some(v)) => v, _ => if stat.end_x { cw - stat.x } else { stat.x } };
                    width = Some(self.fit(b, NONE, (space_w - taken).max(0.0), &m).max(m.pb.width));
                }
            }
            if height.is_none() {
                if let (Some(tp), Some(bt), false) = (top, bottom, matches!(c.height, Len::FitContent | Len::MaxContent | Len::MinContent)) { height = Some(clamp((ch - sum(mt, mb) - tp - bt).max(m.pb.height), m.min.height, m.max.height)) }
            }
        }
        let o = self.compute(b, LayoutInput {
            known_dimensions: Size { width, height }, parent_size: area, available_space: Size { width: AvailableSpace::Definite(cw), height: AvailableSpace::Definite(ch) },
            sizing_mode: SizingMode::InherentSize, run_mode: RunMode::PerformLayout, axis: RequestedAxis::Both, vertical_margins_are_collapsible: Line::FALSE,
        });
        let (w, h) = (o.size.width, o.size.height);
        // One axis: auto margins centre a box between two insets.
        let axis = |start: Option<f32>, end: Option<f32>, m0: Option<f32>, m1: Option<f32>, size: f32, area: f32, stat: f32, stat_end: bool, centre: bool| -> f32 {
            match (start, end) {
                (Some(s), Some(e)) => match (m0, m1) {
                    (None, None) => { let free = area - s - e - size; s + if free >= 0.0 { free / 2.0 } else { 0.0 } }
                    (None, Some(m)) => area - e - m - size,
                    (m, _) => s + m.unwrap_or(0.0),
                },
                (Some(s), None) => s + m0.unwrap_or(0.0),
                (None, Some(e)) => area - e - m1.unwrap_or(0.0) - size,
                (None, None) => if centre { stat - (size + sum(m0, m1)) / 2.0 + m0.unwrap_or(0.0) } else if stat_end { stat - size - m1.unwrap_or(0.0) } else { stat + m0.unwrap_or(0.0) },
            }
        };
        let px = axis(left, right, ml, mr, w, cw, stat.x, stat.end_x, stat.centre_x);
        let py = axis(top, bottom, mt, mb, h, ch, stat.y, stat.end_y, stat.centre_y);
        set_edges(self.l, b, &m);
        let v = &mut self.l.bx[b as usize];
        (v.x, v.y, v.w, v.h) = (px + ox, py + oy, w, h);
    }

    /// Where the box would have been in the flow, from the padding box of the containing block.
    fn static_position(&self, b: B, parent: B, cb: B, ox: f32, oy: f32) -> Static {
        let l = &*self.l;
        let p = &l.bx[parent as usize];
        let (px, py) = l.offset_to(parent, cb);
        let mut s = Static::default();
        let (cx, cy) = (p.border.left + p.padding.left, p.border.top + p.padding.top);
        let (iw, ih) = (p.w - cx - p.border.right - p.padding.right, p.h - cy - p.border.bottom - p.padding.bottom);
        if let Some((x, y)) = p.ifc.as_ref().and_then(|i| i.static_of(b)) { (s.x, s.y) = (x, y) }
        else if matches!(p.what, What::Flex | What::Grid) && !p.anon {
            let (c, own) = (self.t.style(p.node), self.t.style(l.bx[b as usize].node));
            let pick = |own: Align, items: Align| if own == Align::Auto { items } else { own };
            let cross = pick(own.align_self, c.align_items);
            let (main, row) = if p.what == What::Grid { (pick(own.justify_self, c.justify_items), true) } else { (c.justify_content, matches!(c.flex_direction, FlexDirection::Row | FlexDirection::RowReverse)) };
            let reverse = p.what == What::Flex && matches!(c.flex_direction, FlexDirection::RowReverse | FlexDirection::ColumnReverse);
            // 0 start, 1 centre, 2 end.
            let side = |a: Align, reverse: bool| match a { Align::Center | Align::SpaceAround | Align::SpaceEvenly => 1, Align::End | Align::FlexEnd => if reverse { 0 } else { 2 }, _ => if reverse { 2 } else { 0 } };
            let (h, v) = if row { (side(main, reverse), side(cross, false)) } else { (side(cross, false), side(main, reverse)) };
            s.x = cx + iw * h as f32 / 2.0;
            s.y = cy + ih * v as f32 / 2.0;
            (s.centre_x, s.end_x, s.centre_y, s.end_y) = (h == 1, h == 2, v == 1, v == 2);
        } else {
            let after = l.bx[b as usize].after;
            s.x = cx;
            s.y = if after != 0 && l.bx[after as usize].parent == parent { let a = &l.bx[after as usize]; a.y + a.h + a.margin.bottom } else { cy };
        }
        s.x += px - ox;
        s.y += py - oy;
        s
    }
}
#[derive(Default, Clone, Copy)]
struct Static { x: f32, y: f32, centre_x: bool, end_x: bool, centre_y: bool, end_y: bool }
#[allow(dead_code)]
fn _used(_: Id) {}
