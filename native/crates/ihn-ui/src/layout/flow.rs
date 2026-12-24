//! Sizing of boxes: block flow, line containers, replaced elements and form controls; flex and grid by `taffy`.
use super::{Layout, Rep, What, B};
use crate::computed::{self as css, Align, BoxSizing, Calc, Computed, Display, GridLine, Len, Position, Repeat, Sides, Track};
use crate::text::{FontKey, TextMetrics};
use crate::tree::{Id, InputType, Tree};
use taffy::prelude::*;
use taffy::{
    CacheTree, CollapsibleMarginSet, Layout as TaffyLayout, LayoutBlockContainer, LayoutFlexboxContainer, LayoutGridContainer, LayoutInput, LayoutOutput,
    LayoutPartialTree, Line, MaxTrackSizingFunction, MinTrackSizingFunction, Overflow, Point, RequestedAxis, RunMode, SizingMode, Style, TrackSizingFunction,
};

type Pair = Size<Option<f32>>;

// ---- measurement cache ---------------------------------------------------------------------------------------------
#[derive(Clone, Copy)]
struct Entry { known: Pair, avail: Size<AvailableSpace>, parent: Pair, width_only: bool, out: LayoutOutput }
/// Results of earlier measurements of a box, valid until the box or its content changes.
#[derive(Clone, Default)]
pub(crate) struct Cache { last: Option<Entry>, sizes: [Option<Entry>; 8], next: u8 }
impl Cache {
    pub fn clear(&mut self) { self.last = None; self.sizes = [None; 8]; }
    fn matches(e: &Entry, known: Pair, avail: Size<AvailableSpace>, parent: Pair) -> bool {
        let dim = |known: Option<f32>, was: Option<f32>, size: f32, avail: AvailableSpace, had: AvailableSpace| (known == was || known == Some(size)) && (known.is_some() || avail == had);
        e.parent == parent && dim(known.width, e.known.width, e.out.size.width, avail.width, e.avail.width) && dim(known.height, e.known.height, e.out.size.height, avail.height, e.avail.height)
    }
}

/// Styles whose percentages make a box depend on more than its known size and available space.
fn relative(s: &Style) -> bool {
    let d = |v: Dimension| !v.is_auto() && v.tag() != taffy::CompactLength::LENGTH_TAG;
    let p = |v: LengthPercentage| v.into_raw().tag() != taffy::CompactLength::LENGTH_TAG;
    let a = |v: LengthPercentageAuto| !v.is_auto() && v.into_raw().tag() != taffy::CompactLength::LENGTH_TAG;
    [s.size, s.min_size, s.max_size].iter().any(|z| d(z.width) || d(z.height)) || p(s.padding.left) || p(s.padding.right) || p(s.padding.top) || p(s.padding.bottom)
        || a(s.margin.left) || a(s.margin.right) || a(s.margin.top) || a(s.margin.bottom)
}

// ---- styles --------------------------------------------------------------------------------------------------------
/// Chrome keeps lengths in 1/64 px and drops the rest.
pub(crate) fn unit(v: f32) -> f32 { (v * 64.0).trunc() / 64.0 }
fn dim(l: Len) -> Dimension {
    match l {
        Len::Px(v) => Dimension::length(unit(v)),
        Len::Pct(v) => Dimension::percent(v),
        Len::Calc(c) => Dimension::calc(c as *const Calc as *const ()),
        _ => Dimension::auto(),
    }
}
/// Percentages of margins and paddings go through [`calc`], which rounds like Chrome.
fn exact(v: f32) -> Len { if v == 0.0 { Len::Px(0.0) } else { crate::css::value::intern(Calc::Mul(Box::new(Calc::Linear { px: 0.0, pct: 1.0 }), v)) } }
fn lp(l: Len) -> LengthPercentage {
    match l {
        Len::Px(v) => LengthPercentage::length(unit(v)),
        Len::Pct(v) => lp(exact(v)),
        Len::Calc(c) => LengthPercentage::calc(c as *const Calc as *const ()),
        _ => LengthPercentage::length(0.0),
    }
}
fn lpa(l: Len) -> LengthPercentageAuto {
    match l {
        Len::Px(v) => LengthPercentageAuto::length(unit(v)),
        Len::Pct(v) => lpa(exact(v)),
        Len::Calc(c) => LengthPercentageAuto::calc(c as *const Calc as *const ()),
        _ => LengthPercentageAuto::auto(),
    }
}
/// SAFETY-free resolver of the pointers made above: they come from `&'static Calc`.
fn calc(p: *const (), basis: f32) -> f32 { unit(unsafe { &*(p as *const Calc) }.resolve(basis)) }

pub(crate) fn keyword(l: Len) -> bool { matches!(l, Len::MinContent | Len::MaxContent | Len::FitContent) }
/// Padding in px for a containing block of width `w`.
pub(crate) fn px_sides(s: &Sides<Len>, w: f32) -> Sides<f32> {
    let f = |l: Len| l.resolve(w).unwrap_or(0.0);
    Sides { top: f(s.top), right: f(s.right), bottom: f(s.bottom), left: f(s.left) }
}

fn align(a: Align) -> Option<AlignItems> {
    Some(match a {
        Align::Start => AlignItems::Start,
        Align::End => AlignItems::End,
        Align::FlexStart => AlignItems::FlexStart,
        Align::FlexEnd => AlignItems::FlexEnd,
        Align::Center => AlignItems::Center,
        Align::Baseline => AlignItems::Baseline,
        Align::Stretch => AlignItems::Stretch,
        _ => return None,
    })
}
fn content(a: Align) -> Option<AlignContent> {
    Some(match a {
        Align::Start => AlignContent::Start,
        Align::End => AlignContent::End,
        Align::FlexStart => AlignContent::FlexStart,
        Align::FlexEnd => AlignContent::FlexEnd,
        Align::Center => AlignContent::Center,
        Align::Stretch => AlignContent::Stretch,
        Align::SpaceBetween => AlignContent::SpaceBetween,
        Align::SpaceAround => AlignContent::SpaceAround,
        Align::SpaceEvenly => AlignContent::SpaceEvenly,
        _ => return None,
    })
}
fn min_track(t: &Track) -> MinTrackSizingFunction {
    match t {
        Track::Len(Len::Px(v)) => MinTrackSizingFunction::length(*v),
        Track::Len(Len::Pct(v)) => MinTrackSizingFunction::percent(*v),
        Track::Len(Len::Calc(c)) => MinTrackSizingFunction::calc(*c as *const Calc as *const ()),
        Track::Len(Len::MinContent) => MinTrackSizingFunction::min_content(),
        Track::Len(Len::MaxContent) => MinTrackSizingFunction::max_content(),
        Track::MinMax(a, _) => min_track(a),
        _ => MinTrackSizingFunction::auto(),
    }
}
fn max_track(t: &Track) -> MaxTrackSizingFunction {
    match t {
        Track::Len(Len::Px(v)) => MaxTrackSizingFunction::length(*v),
        Track::Len(Len::Pct(v)) => MaxTrackSizingFunction::percent(*v),
        Track::Len(Len::Calc(c)) => MaxTrackSizingFunction::calc(*c as *const Calc as *const ()),
        Track::Len(Len::MinContent) => MaxTrackSizingFunction::min_content(),
        Track::Len(Len::MaxContent) => MaxTrackSizingFunction::max_content(),
        Track::Fr(v) => MaxTrackSizingFunction::fr(*v),
        Track::MinMax(_, b) => max_track(b),
        _ => MaxTrackSizingFunction::auto(),
    }
}
fn track(t: &Track) -> TrackSizingFunction { minmax(min_track(t), max_track(t)) }
fn template(v: &[Track]) -> Vec<taffy::GridTemplateComponent<String>> {
    v.iter().map(|t| match t {
        Track::Repeat(n, inner) => {
            let count = match n { Repeat::Count(n) => RepetitionCount::Count(*n), Repeat::AutoFill => RepetitionCount::AutoFill, Repeat::AutoFit => RepetitionCount::AutoFit };
            taffy::GridTemplateComponent::Repeat(taffy::GridTemplateRepetition { count, tracks: inner.iter().map(track).collect(), line_names: vec![vec![]; inner.len() + 1] })
        }
        t => taffy::GridTemplateComponent::Single(track(t)),
    }).collect()
}
fn grid_line(l: GridLine) -> GridPlacement<String> {
    match l { GridLine::Auto => GridPlacement::Auto, GridLine::Line(n) => GridPlacement::from_line_index(n), GridLine::Span(n) => GridPlacement::from_span(n) }
}

/// The part of a computed style that takes part in layout.
pub(crate) fn style(c: &Computed) -> Style {
    let overflow = |o: css::Overflow| match o { css::Overflow::Visible => Overflow::Visible, css::Overflow::Clip => Overflow::Clip, css::Overflow::Hidden => Overflow::Hidden, _ => Overflow::Scroll };
    let placed = matches!(c.position, Position::Relative);
    let mut s = Style {
        display: match c.display { Display::Flex | Display::InlineFlex => taffy::Display::Flex, Display::Grid | Display::InlineGrid => taffy::Display::Grid, _ => taffy::Display::Block },
        box_sizing: if c.box_sizing == BoxSizing::Content { taffy::BoxSizing::ContentBox } else { taffy::BoxSizing::BorderBox },
        overflow: Point { x: overflow(c.overflow_x), y: overflow(c.overflow_y) },
        inset: if placed { Rect { left: lpa(c.inset.left), right: lpa(c.inset.right), top: lpa(c.inset.top), bottom: lpa(c.inset.bottom) } } else { Rect::auto() },
        size: Size { width: dim(c.width), height: dim(c.height) },
        min_size: Size { width: dim(c.min_width), height: dim(c.min_height) },
        max_size: Size { width: dim(c.max_width), height: dim(c.max_height) },
        aspect_ratio: c.aspect_ratio,
        margin: Rect { left: lpa(c.margin.left), right: lpa(c.margin.right), top: lpa(c.margin.top), bottom: lpa(c.margin.bottom) },
        padding: Rect { left: lp(c.padding.left), right: lp(c.padding.right), top: lp(c.padding.top), bottom: lp(c.padding.bottom) },
        border: Rect { left: LengthPercentage::length(c.border.left), right: LengthPercentage::length(c.border.right), top: LengthPercentage::length(c.border.top), bottom: LengthPercentage::length(c.border.bottom) },
        align_self: align(c.align_self),
        justify_self: align(c.justify_self),
        flex_basis: dim(c.flex_basis),
        flex_grow: c.flex_grow,
        flex_shrink: c.flex_shrink,
        ..Style::DEFAULT
    };
    match s.display {
        taffy::Display::Flex => {
            s.flex_direction = match c.flex_direction { css::FlexDirection::Row => FlexDirection::Row, css::FlexDirection::Column => FlexDirection::Column, css::FlexDirection::RowReverse => FlexDirection::RowReverse, css::FlexDirection::ColumnReverse => FlexDirection::ColumnReverse };
            s.flex_wrap = match c.flex_wrap { css::FlexWrap::NoWrap => FlexWrap::NoWrap, css::FlexWrap::Wrap => FlexWrap::Wrap, css::FlexWrap::WrapReverse => FlexWrap::WrapReverse };
        }
        taffy::Display::Grid => {
            s.grid_template_columns = template(&c.grid_columns);
            s.grid_template_rows = template(&c.grid_rows);
            s.grid_auto_rows = c.grid_auto_rows.iter().map(track).collect();
            s.grid_auto_flow = if c.grid_auto_column { GridAutoFlow::Column } else { GridAutoFlow::Row };
            s.justify_items = align(c.justify_items);
        }
        _ => {}
    }
    s.align_items = align(c.align_items);
    s.align_content = content(c.align_content);
    s.justify_content = content(c.justify_content);
    s.gap = Size { width: lp(c.column_gap), height: lp(c.row_gap) };
    if c.grid_column != (GridLine::Auto, GridLine::Auto) { s.grid_column = Line { start: grid_line(c.grid_column.0), end: grid_line(c.grid_column.1) } }
    if c.grid_row != (GridLine::Auto, GridLine::Auto) { s.grid_row = Line { start: grid_line(c.grid_row.0), end: grid_line(c.grid_row.1) } }
    s
}

// ---- taffy's view of the box tree ----------------------------------------------------------------------------------
/// The layout with the node tree at hand.
pub(super) struct Flow<'a> { pub l: &'a mut Layout, pub t: &'a Tree }

fn ix(n: NodeId) -> usize { u64::from(n) as usize }
fn nid(b: B) -> NodeId { NodeId::from(b as u64) }

pub(super) struct Kids<'a>(std::slice::Iter<'a, B>);
impl Iterator for Kids<'_> { type Item = NodeId; fn next(&mut self) -> Option<NodeId> { self.0.next().map(|b| nid(*b)) } }

impl taffy::TraversePartialTree for Flow<'_> {
    type ChildIter<'b> = Kids<'b> where Self: 'b;
    fn child_ids(&self, n: NodeId) -> Kids<'_> { Kids(self.l.bx[ix(n)].kids.iter()) }
    fn child_count(&self, n: NodeId) -> usize { self.l.bx[ix(n)].kids.len() }
    fn get_child_id(&self, n: NodeId, i: usize) -> NodeId { nid(self.l.bx[ix(n)].kids[i]) }
}
impl LayoutPartialTree for Flow<'_> {
    type CoreContainerStyle<'b> = &'b Style where Self: 'b;
    type CustomIdent = String;
    fn get_core_container_style(&self, n: NodeId) -> &Style { &self.l.bx[ix(n)].style }
    fn resolve_calc_value(&self, p: *const (), basis: f32) -> f32 { calc(p, basis) }
    fn set_unrounded_layout(&mut self, n: NodeId, v: &TaffyLayout) {
        self.l.performs += 1;
        let b = &mut self.l.bx[ix(n)];
        let side = |r: Rect<f32>| Sides { top: r.top, right: r.right, bottom: r.bottom, left: r.left };
        (b.x, b.y, b.w, b.h) = (v.location.x, v.location.y, v.size.width, v.size.height);
        (b.border, b.padding, b.margin) = (side(v.border), side(v.padding), side(v.margin));
    }
    fn compute_child_layout(&mut self, n: NodeId, i: LayoutInput) -> LayoutOutput { self.compute(ix(n) as B, i) }
}
impl CacheTree for Flow<'_> {
    fn cache_get(&self, _: NodeId, _: Pair, _: Size<AvailableSpace>, _: RunMode) -> Option<LayoutOutput> { None }
    fn cache_store(&mut self, _: NodeId, _: Pair, _: Size<AvailableSpace>, _: RunMode, _: LayoutOutput) {}
    fn cache_clear(&mut self, _: NodeId) {}
}
impl LayoutFlexboxContainer for Flow<'_> {
    type FlexboxContainerStyle<'b> = &'b Style where Self: 'b;
    type FlexboxItemStyle<'b> = &'b Style where Self: 'b;
    fn get_flexbox_container_style(&self, n: NodeId) -> &Style { &self.l.bx[ix(n)].style }
    fn get_flexbox_child_style(&self, n: NodeId) -> &Style { &self.l.bx[ix(n)].style }
}
impl LayoutGridContainer for Flow<'_> {
    type GridContainerStyle<'b> = &'b Style where Self: 'b;
    type GridItemStyle<'b> = &'b Style where Self: 'b;
    fn get_grid_container_style(&self, n: NodeId) -> &Style { &self.l.bx[ix(n)].style }
    fn get_grid_child_style(&self, n: NodeId) -> &Style { &self.l.bx[ix(n)].style }
    fn set_detailed_grid_info(&mut self, n: NodeId, i: taffy::DetailedGridInfo) { self.l.tracks.insert(ix(n) as B, (i.columns.sizes, i.rows.sizes)); }
}
impl LayoutBlockContainer for Flow<'_> {
    type BlockContainerStyle<'b> = &'b Style where Self: 'b;
    type BlockItemStyle<'b> = &'b Style where Self: 'b;
    fn get_block_container_style(&self, n: NodeId) -> &Style { &self.l.bx[ix(n)].style }
    fn get_block_child_style(&self, n: NodeId) -> &Style { &self.l.bx[ix(n)].style }
}

/// Used box model of a box for a containing block.
#[derive(Clone, Copy)]
pub(super) struct Model { pub margin: Rect<Option<f32>>, pub padding: Rect<f32>, pub border: Rect<f32>, pub pb: Size<f32>, pub size: Pair, pub min: Pair, pub max: Pair }

fn clamp(v: f32, min: Option<f32>, max: Option<f32>) -> f32 { let v = max.map_or(v, |m| v.min(m)); min.map_or(v, |m| v.max(m)) }
fn definite(a: AvailableSpace) -> Option<f32> { if let AvailableSpace::Definite(v) = a { Some(v) } else { None } }
pub(super) const NONE: Pair = Size { width: None, height: None };

impl Flow<'_> {
    pub fn model(&self, b: B, parent: Pair) -> Model {
        let s = &self.l.bx[b as usize].style;
        let w = parent.width.unwrap_or(0.0);
        let lp = |v: LengthPercentage, basis: f32| { let r = v.into_raw(); match r.tag() { taffy::CompactLength::LENGTH_TAG => r.value(), taffy::CompactLength::PERCENT_TAG => unit(r.value() * basis), _ => calc(r.calc_value(), basis) } };
        let lpa = |v: LengthPercentageAuto| v.resolve_to_option(w, calc);
        let dim = |v: Dimension, basis: Option<f32>| {
            let r = v.into_raw();
            match r.tag() {
                taffy::CompactLength::LENGTH_TAG => Some(r.value()),
                taffy::CompactLength::PERCENT_TAG => basis.map(|b| unit(b * r.value())),
                taffy::CompactLength::AUTO_TAG => None,
                _ => basis.map(|b| calc(r.calc_value(), b)),
            }
        };
        let padding = Rect { left: lp(s.padding.left, w), right: lp(s.padding.right, w), top: lp(s.padding.top, w), bottom: lp(s.padding.bottom, w) };
        let border = Rect { left: lp(s.border.left, w), right: lp(s.border.right, w), top: lp(s.border.top, w), bottom: lp(s.border.bottom, w) };
        let pb = Size { width: padding.left + padding.right + border.left + border.right, height: padding.top + padding.bottom + border.top + border.bottom };
        let add = if s.box_sizing == taffy::BoxSizing::ContentBox { pb } else { Size::ZERO };
        let fix = |z: Size<Dimension>| Size { width: dim(z.width, parent.width).map(|v| (v + add.width).max(pb.width)), height: dim(z.height, parent.height).map(|v| (v + add.height).max(pb.height)) };
        Model { margin: Rect { left: lpa(s.margin.left), right: lpa(s.margin.right), top: lpa(s.margin.top), bottom: lpa(s.margin.bottom) }, padding, border, pb, size: fix(s.size), min: fix(s.min_size), max: fix(s.max_size) }
    }

    /// Sizes a box and, for `PerformLayout`, positions its content.
    pub fn compute(&mut self, b: B, mut i: LayoutInput) -> LayoutOutput {
        let bi = b as usize;
        if i.run_mode == RunMode::PerformHiddenLayout { return LayoutOutput::HIDDEN }
        let key = if relative(&self.l.bx[bi].style) { i.parent_size } else { NONE };
        let perform = i.run_mode == RunMode::PerformLayout;
        let width_only = !perform && i.axis == RequestedAxis::Horizontal;
        {
            let c = &self.l.bx[bi].cache;
            if perform {
                if let Some(e) = &c.last { if Cache::matches(e, i.known_dimensions, i.available_space, key) { return e.out } }
            } else {
                for e in c.sizes.iter().flatten() { if (!e.width_only || width_only) && Cache::matches(e, i.known_dimensions, i.available_space, key) { return e.out } }
                if let Some(e) = &c.last { if Cache::matches(e, i.known_dimensions, i.available_space, key) { return e.out } }
            }
        }
        self.l.stats.computed += 1;
        let (known, avail) = (i.known_dimensions, i.available_space);
        let performs = self.l.performs;
        // CSS sizes `auto` widths in finite space as fit-content; containers that stretch pass a known width.
        let what = self.l.bx[bi].what;
        if known.width.is_none() && !matches!(what, What::Replaced(_)) {
            if let AvailableSpace::Definite(w) = avail.width {
                let m = self.model(b, i.parent_size);
                if m.size.width.is_none() || i.sizing_mode == SizingMode::ContentSize {
                    let in_grid = self.l.bx[self.l.bx[bi].parent as usize].what == What::Grid;
                    let space = if in_grid { w } else { w - m.margin.left.unwrap_or(0.0) - m.margin.right.unwrap_or(0.0) };
                    i.known_dimensions.width = Some(self.fit(b, i.parent_size, space, &m));
                }
            }
        }
        let mut out = match what {
            What::Flex => self.flex(b, i),
            What::Grid => self.grid(b, i),
            What::Block => self.block(b, i),
            What::Lines => self.lines(b, i),
            What::Replaced(r) => self.replaced(b, r, i),
        };
        if perform {
            let first = if what == What::Flex { self.item_baseline(b) } else { out.first_baselines.y };
            let x = &mut self.l.bx[bi];
            if matches!(what, What::Flex | What::Grid) { x.base = (first, first) }
            out.first_baselines.y = x.base.0;
        }
        let e = Entry { known, avail, parent: key, width_only, out };
        let changed = self.l.performs != performs;
        let c = &mut self.l.bx[bi].cache;
        if perform { c.last = Some(e) } else {
            // Measuring may have moved descendants of a box whose final layout is cached: lay it out again when asked.
            if changed { c.last = None }
            let slot = c.sizes.iter().position(|s| s.is_none()).unwrap_or_else(|| { c.next = (c.next + 1) % 8; c.next as usize });
            c.sizes[slot] = Some(e);
        }
        if perform { self.l.performs += 1 }
        out
    }

    fn flex(&mut self, b: B, mut i: LayoutInput) -> LayoutOutput {
        self.keywords(b, i.parent_size);
        if i.known_dimensions.width.is_none() && definite(i.available_space.width).is_none() {
            let m = self.model(b, i.parent_size);
            if self.outer(b, &i, &m).width.is_none() {
                let w = clamp(self.flex_content(b, i.available_space.width) + m.pb.width, m.min.width, m.max.width).max(m.pb.width);
                i.known_dimensions.width = Some(w);
            }
        }
        if i.run_mode == RunMode::ComputeSize && i.axis == RequestedAxis::Horizontal { if let Some(w) = i.known_dimensions.width { return LayoutOutput::from_outer_size(Size { width: w, height: i.known_dimensions.height.unwrap_or(0.0) }) } }
        let o = taffy::compute_flexbox_layout(self, nid(b), i);
        if i.run_mode == RunMode::PerformLayout { self.auto_margins(b) }
        o
    }
    /// `taffy` forgets the gaps of a line whose free space goes to `auto` margins.
    fn auto_margins(&mut self, b: B) {
        let x = &self.l.bx[b as usize];
        if x.anon { return }
        let c = self.t.style(x.node);
        let row = matches!(c.flex_direction, css::FlexDirection::Row | css::FlexDirection::RowReverse);
        let Some(gap) = (if row { c.column_gap } else { c.row_gap }).resolve(0.0).filter(|g| *g > 0.0) else { return };
        let auto = |l: &Layout, k: B| { let (s, x) = (&l.bx[k as usize].style.margin, &l.bx[k as usize].margin); if row { s.left.is_auto() && x.left > 0.0 || s.right.is_auto() && x.right > 0.0 } else { s.top.is_auto() && x.top > 0.0 || s.bottom.is_auto() && x.bottom > 0.0 } };
        let kids = std::mem::take(&mut self.l.bx[b as usize].kids);
        let mut line = 0;
        while line < kids.len() {
            // Items of one line follow each other along the main axis.
            let pos = |l: &Layout, i: usize| { let k = &l.bx[kids[i] as usize]; if row { k.x } else { k.y } };
            let mut end = line + 1;
            while end < kids.len() && (c.flex_wrap == css::FlexWrap::NoWrap || pos(self.l, end) >= pos(self.l, end - 1)) { end += 1 }
            if kids[line..end].iter().any(|k| auto(self.l, *k)) {
                let back = matches!(c.flex_direction, css::FlexDirection::RowReverse | css::FlexDirection::ColumnReverse);
                for n in line..end { let d = gap * if back { end - 1 - n } else { n - line } as f32; let k = &mut self.l.bx[kids[n] as usize]; if row { k.x += d } else { k.y += d } }
            }
            line = end;
        }
        self.l.bx[b as usize].kids = kids;
    }
    /// Min- or max-content width of a flex container as Chrome defines it: the items' contributions, whatever their
    /// flex basis. (`taffy` raises every item to the container's own padding.)
    fn flex_content(&mut self, b: B, a: AvailableSpace) -> f32 {
        let node = self.l.bx[b as usize].node;
        let c = self.t.style(node);
        if c.container { return 0.0 }
        let row = matches!(c.flex_direction, css::FlexDirection::Row | css::FlexDirection::RowReverse);
        let wrap = c.flex_wrap != css::FlexWrap::NoWrap && a == AvailableSpace::MinContent;
        let gap = c.column_gap.resolve(0.0).unwrap_or(0.0);
        let (mut sum, mut max) = (0.0f32, 0.0f32);
        let kids = std::mem::take(&mut self.l.bx[b as usize].kids);
        for (n, &k) in kids.iter().enumerate() {
            let km = self.model(k, NONE);
            let w = self.contribution(k, a, &km) + km.margin.left.unwrap_or(0.0) + km.margin.right.unwrap_or(0.0);
            sum += w + if n > 0 { gap } else { 0.0 };
            max = max.max(w);
        }
        self.l.bx[b as usize].kids = kids;
        if row && !wrap { sum } else { max }
    }
    /// The baseline of a laid out flex box (`taffy` counts the item's offset twice).
    fn item_baseline(&self, b: B) -> Option<f32> {
        let x = &self.l.bx[b as usize];
        let common = align(self.t.style(x.node).align_items);
        let aligned = |k: &&B| { let s = &self.l.bx[**k as usize].style; s.align_self.or(common) == Some(AlignItems::Baseline) };
        let first = x.kids.first()?;
        let k = if matches!(x.style.flex_direction, FlexDirection::Row | FlexDirection::RowReverse) { x.kids.iter().take_while(|k| self.l.bx[**k as usize].y < self.l.bx[*first as usize].y + self.l.bx[*first as usize].h).find(aligned).unwrap_or(first) } else { first };
        let k = &self.l.bx[*k as usize];
        Some(k.y + k.base.0.unwrap_or(k.h))
    }
    fn grid(&mut self, b: B, mut i: LayoutInput) -> LayoutOutput {
        self.keywords(b, i.parent_size);
        // `taffy` takes the ratio of `width: 100%` from the whole grid when it sizes the row: stretching is the same width.
        for k in 0..self.l.bx[b as usize].kids.len() {
            let k = self.l.bx[b as usize].kids[k] as usize;
            let s = &mut self.l.bx[k].style;
            if s.aspect_ratio.is_some() && s.size.width == Dimension::percent(1.0) && s.size.height.is_auto() && s.margin == Rect::zero() && s.justify_self.is_none() { s.size.width = Dimension::auto() }
        }
        // `taffy` stretches `auto` rows to `min-height` without subtracting the padding: find the height first.
        if i.known_dimensions.height.is_none() {
            let m = self.model(b, i.parent_size);
            if let (Some(min), None) = (m.min.height.filter(|v| *v > m.pb.height), m.size.height) {
                let old = std::mem::replace(&mut self.l.bx[b as usize].style.min_size.height, Dimension::auto());
                let o = taffy::compute_grid_layout(self, nid(b), LayoutInput { run_mode: RunMode::ComputeSize, axis: RequestedAxis::Both, ..i });
                if o.size.height < min { i.known_dimensions.height = Some(min) }
                let o = taffy::compute_grid_layout(self, nid(b), i);
                self.l.bx[b as usize].style.min_size.height = old;
                return o;
            }
        }
        taffy::compute_grid_layout(self, nid(b), i)
    }

    fn measure(&mut self, b: B, parent: Pair, w: AvailableSpace, axis: RequestedAxis) -> Size<f32> {
        self.compute(b, LayoutInput {
            known_dimensions: NONE, parent_size: Size { width: None, height: parent.height }, available_space: Size { width: w, height: AvailableSpace::MaxContent }, sizing_mode: SizingMode::InherentSize,
            run_mode: RunMode::ComputeSize, axis, vertical_margins_are_collapsible: Line::FALSE,
        }).size
    }
    /// Border-box shrink-to-fit width in `space` (margins excluded).
    pub fn fit(&mut self, b: B, parent: Pair, space: f32, m: &Model) -> f32 {
        let max = self.measure(b, parent, AvailableSpace::MaxContent, RequestedAxis::Horizontal).width;
        let w = if max <= space { max } else { self.measure(b, parent, AvailableSpace::MinContent, RequestedAxis::Horizontal).width.max(space) };
        clamp(w, m.min.width, m.max.width)
    }
    /// `max-content` and friends on the items of a flex or grid box become lengths before `taffy` sees them.
    fn keywords(&mut self, b: B, parent: Pair) {
        for k in 0..self.l.bx[b as usize].kids.len() {
            let k = self.l.bx[b as usize].kids[k];
            if self.l.bx[k as usize].anon { continue }
            let c = self.t.style(self.l.bx[k as usize].node);
            let (w, mw) = (c.width, c.min_width);
            if !keyword(w) && !keyword(mw) { continue }
            let of = |f: &mut Self, l: Len| {
                let (s, m) = { let s = &mut f.l.bx[k as usize].style; (s.size.width, s.min_size.width) };
                f.l.bx[k as usize].style.size.width = Dimension::auto();
                f.l.bx[k as usize].style.min_size.width = Dimension::auto();
                let v = f.measure(k, parent, if l == Len::MinContent { AvailableSpace::MinContent } else { AvailableSpace::MaxContent }, RequestedAxis::Horizontal).width;
                (f.l.bx[k as usize].style.size.width, f.l.bx[k as usize].style.min_size.width) = (s, m);
                let content = f.l.bx[k as usize].style.box_sizing == taffy::BoxSizing::ContentBox;
                Dimension::length(if content { v - f.model(k, parent).pb.width } else { v })
            };
            if matches!(w, Len::MaxContent | Len::MinContent) { let v = of(self, w); self.l.bx[k as usize].style.size.width = v }
            if keyword(mw) { let v = of(self, mw); self.l.bx[k as usize].style.min_size.width = v }
        }
    }

    /// Outer sizes both algorithms below share: known, styled or `None`.
    fn outer(&self, b: B, i: &LayoutInput, m: &Model) -> Pair {
        let ratio = self.l.bx[b as usize].style.aspect_ratio;
        let style = if i.sizing_mode == SizingMode::InherentSize { m.size } else { NONE };
        let mut w = i.known_dimensions.width.or(style.width.map(|v| clamp(v, m.min.width, m.max.width)));
        let mut h = i.known_dimensions.height.or(style.height.map(|v| clamp(v, m.min.height, m.max.height)));
        if let Some(r) = ratio {
            // The ratio applies to the box `box-sizing` names.
            let add = if self.l.bx[b as usize].style.box_sizing == taffy::BoxSizing::ContentBox { m.pb } else { Size::ZERO };
            if h.is_none() { if let Some(w) = w { h = Some(clamp(unit((w - add.width) / r) + add.height, m.min.height, m.max.height)) } }
            else if w.is_none() { w = h.map(|h| clamp(unit((h - add.height) * r) + add.width, m.min.width, m.max.width)) }
        }
        Size { width: w.map(|v| v.max(m.pb.width)), height: h.map(|v| v.max(m.pb.height)) }
    }
    fn keep(&mut self, b: B, m: &Model) {
        let x = &mut self.l.bx[b as usize];
        let side = |r: Rect<f32>| Sides { top: r.top, right: r.right, bottom: r.bottom, left: r.left };
        (x.border, x.padding) = (side(m.border), side(m.padding));
    }

    // ---- block containers ----------------------------------------------------------------------------------------
    fn block(&mut self, b: B, i: LayoutInput) -> LayoutOutput {
        let m = self.model(b, i.parent_size);
        let outer = self.outer(b, &i, &m);
        let perform = i.run_mode == RunMode::PerformLayout;
        let kids = std::mem::take(&mut self.l.bx[b as usize].kids);
        let out = (|| {
            let width = match outer.width {
                Some(w) => w,
                None => {
                    // Intrinsic width (finite space was turned into a known width by `compute`).
                    let mut w = 0.0f32;
                    for &k in &kids {
                        let km = self.model(k, NONE);
                        let inner = self.contribution(k, i.available_space.width, &km);
                        w = w.max(inner + km.margin.left.unwrap_or(0.0) + km.margin.right.unwrap_or(0.0));
                    }
                    if !self.l.bx[b as usize].anon && self.t.style(self.l.bx[b as usize].node).container { w = 0.0 }
                    clamp(w + m.pb.width, m.min.width, m.max.width).max(m.pb.width)
                }
            };
            if !perform && (i.axis == RequestedAxis::Horizontal || outer.height.is_some()) {
                if let Some(h) = outer.height { return LayoutOutput::from_outer_size(Size { width, height: h }) }
                if i.axis == RequestedAxis::Horizontal { return LayoutOutput::from_outer_size(Size { width, height: 0.0 }) }
            }
            let x = &self.l.bx[b as usize];
            let scrolls = |o: Overflow| matches!(o, Overflow::Hidden | Overflow::Scroll);
            let bfc = scrolls(x.style.overflow.x) || scrolls(x.style.overflow.y) || x.out != 0 || x.centre;
            let collapse = Line {
                start: i.vertical_margins_are_collapsible.start && !bfc && m.padding.top == 0.0 && m.border.top == 0.0,
                end: i.vertical_margins_are_collapsible.end && !bfc && m.padding.bottom == 0.0 && m.border.bottom == 0.0 && outer.height.is_none() && m.min.height.is_none_or(|h| h == 0.0),
            };
            let (left, top) = (m.border.left + m.padding.left, m.border.top + m.padding.top);
            let inner = Size { width: Some((width - m.pb.width).max(0.0)), height: outer.height.map(|h| (h - m.pb.height).max(0.0)) };
            let iw = inner.width.unwrap();
            let mut y = top;
            let mut first = CollapsibleMarginSet::ZERO;
            let mut active = CollapsibleMarginSet::ZERO;
            let mut at_start = true;
            let mut base = (None, None);
            let mut placed: Vec<(B, f32)> = vec![];
            for &k in &kids {
                let km = self.model(k, inner);
                let (ml, mr) = (km.margin.left.unwrap_or(0.0), km.margin.right.unwrap_or(0.0));
                let kx = &self.l.bx[k as usize];
                let replaced = matches!(kx.what, What::Replaced(_));
                let shrink = kx.shrink;
                let ratio = kx.style.aspect_ratio.is_some() && km.size.height.is_some();
                let known = Size {
                    width: if replaced || shrink || ratio { None } else { Some(clamp(km.size.width.unwrap_or(iw - ml - mr), km.min.width, km.max.width).max(km.pb.width)) },
                    height: None,
                };
                let blockish = matches!(kx.what, What::Block | What::Lines);
                let o = self.compute(k, LayoutInput {
                    known_dimensions: known, parent_size: inner, available_space: Size { width: AvailableSpace::Definite(iw), height: AvailableSpace::MaxContent },
                    sizing_mode: SizingMode::InherentSize, run_mode: i.run_mode, axis: RequestedAxis::Both, vertical_margins_are_collapsible: if blockish { Line::TRUE } else { Line::FALSE },
                });
                let ts = CollapsibleMarginSet::from_margin(km.margin.top.unwrap_or(0.0)).collapse_with_set(o.top_margin);
                let bs = o.bottom_margin.collapse_with_margin(km.margin.bottom.unwrap_or(0.0));
                let gap = if at_start && collapse.start { 0.0 } else { active.collapse_with_set(ts).resolve() };
                let free = iw - o.size.width - ml - mr;
                let auto = free.max(0.0);
                let kx0 = left + ml + match (km.margin.left, km.margin.right) { (None, None) => auto / 2.0, (None, _) => auto, _ => 0.0 };
                let ky = y + gap;
                if perform {
                    let (dx, dy) = self.shift(k, inner);
                    let kb = &mut self.l.bx[k as usize];
                    (kb.x, kb.y, kb.w, kb.h) = (kx0 + dx, ky + dy, o.size.width, o.size.height);
                    kb.margin = Sides { top: km.margin.top.unwrap_or(0.0), right: mr, bottom: km.margin.bottom.unwrap_or(0.0), left: ml };
                    self.keep(k, &km);
                    let kb = &self.l.bx[k as usize];
                    if let Some(v) = kb.base.0 { if base.0.is_none() { base.0 = Some(ky + v) } }
                    if let Some(v) = kb.base.1 { base.1 = Some(ky + v) }
                    placed.push((k, ky));
                }
                if at_start {
                    first = first.collapse_with_set(ts);
                    if o.margins_can_collapse_through { first = first.collapse_with_set(bs) } else { at_start = false }
                }
                if o.margins_can_collapse_through { active = active.collapse_with_set(ts).collapse_with_set(bs) } else { y += o.size.height + gap; active = bs }
            }
            let through = at_start && collapse.start && outer.height.is_none_or(|h| h == 0.0) && m.min.height.is_none_or(|h| h == 0.0) && m.padding.bottom == 0.0 && m.border.bottom == 0.0 && !bfc;
            let content = y - top + if collapse.end || through { 0.0 } else { active.resolve().max(if at_start && collapse.start { 0.0 } else { f32::MIN }) };
            let mut height = outer.height.unwrap_or_else(|| clamp(content.max(0.0) + m.pb.height, m.min.height, m.max.height)).max(m.pb.height);
            if let (Some(r), None) = (self.l.bx[b as usize].style.aspect_ratio, m.size.height) {
                // The automatic minimum of a box with a ratio is its content.
                let _ = r;
                if i.known_dimensions.height.is_none() && m.min.height.is_none() && !bfc { height = height.max(content + m.pb.height) }
            }
            if perform {
                if self.l.bx[b as usize].centre {
                    let d = (height - m.pb.height - content) / 2.0;
                    if d > 0.0 { for (k, _) in &placed { self.l.bx[*k as usize].y += d } base = (base.0.map(|v| v + d), base.1.map(|v| v + d)) }
                }
                self.l.bx[b as usize].base = base;
            }
            LayoutOutput {
                size: Size { width, height }, content_size: Size { width, height }, first_baselines: Point { x: None, y: base.0 },
                top_margin: if collapse.start { first } else { CollapsibleMarginSet::ZERO }, bottom_margin: if collapse.end { active } else { CollapsibleMarginSet::ZERO }, margins_can_collapse_through: through,
            }
        })();
        self.l.bx[b as usize].kids = kids;
        out
    }
    /// Border-box width a child adds to its container's min- or max-content width.
    fn contribution(&mut self, k: B, a: AvailableSpace, km: &Model) -> f32 {
        if let Some(w) = km.size.width { return clamp(w, km.min.width, km.max.width) }
        let w = self.measure(k, NONE, a, RequestedAxis::Horizontal).width;
        clamp(w, km.min.width, km.max.width)
    }
    /// Offset of a relatively positioned box.
    pub fn shift(&self, k: B, inner: Pair) -> (f32, f32) {
        let x = &self.l.bx[k as usize];
        if x.anon || x.out != 0 { return (0.0, 0.0) }
        relative_offset(self.t.style(x.node), inner)
    }

    /// A block container with inline content.
    fn lines(&mut self, b: B, i: LayoutInput) -> LayoutOutput {
        let m = self.model(b, i.parent_size);
        let outer = self.outer(b, &i, &m);
        let perform = i.run_mode == RunMode::PerformLayout;
        let mut ifc = self.l.bx[b as usize].ifc.take().expect("line box without content");
        ifc.shape(self.l, self.t);
        let out = (|| {
            let width = match outer.width {
                Some(w) => w,
                None => {
                    let min = matches!(i.available_space.width, AvailableSpace::MinContent);
                    let mut w = self.intrinsic(&mut ifc, min);
                    if !self.l.bx[b as usize].anon && self.t.style(self.l.bx[b as usize].node).container { w = 0.0 }
                    clamp(w + m.pb.width, m.min.width, m.max.width).max(m.pb.width)
                }
            };
            if !perform {
                if let Some(h) = outer.height { return LayoutOutput::from_outer_size(Size { width, height: h }) }
                if i.axis == RequestedAxis::Horizontal { return LayoutOutput::from_outer_size(Size { width, height: 0.0 }) }
            }
            let inner = Size { width: Some((width - m.pb.width).max(0.0)), height: outer.height.map(|h| (h - m.pb.height).max(0.0)) };
            self.atoms(&mut ifc, inner, i.run_mode);
            let clamp_to = self.l.bx[b as usize].clamp;
            let style = self.t.style(ifc.node);
            let content = ifc.layout(self.l, self.t, style, inner.width.unwrap(), clamp_to);
            let height = outer.height.unwrap_or_else(|| clamp(content + m.pb.height, m.min.height, m.max.height)).max(m.pb.height);
            if perform {
                let mut dy = m.border.top + m.padding.top;
                if self.l.bx[b as usize].centre { dy += ((height - m.pb.height - content) / 2.0).max(0.0) }
                let base = ifc.place(self.l, self.t, inner, m.border.left + m.padding.left, dy);
                self.l.bx[b as usize].base = base;
            }
            let x = &self.l.bx[b as usize];
            let empty = height == 0.0 && content == 0.0;
            LayoutOutput { first_baselines: Point { x: None, y: x.base.0 }, margins_can_collapse_through: empty && i.vertical_margins_are_collapsible.start, ..LayoutOutput::from_outer_size(Size { width, height }) }
        })();
        self.l.bx[b as usize].ifc = Some(ifc);
        out
    }
    fn intrinsic(&mut self, ifc: &mut super::inline::Ifc, min: bool) -> f32 {
        if let Some(v) = if min { ifc.min } else { ifc.max } { return v }
        let a = if min { AvailableSpace::MinContent } else { AvailableSpace::MaxContent };
        let widths: Vec<f32> = ifc.atoms().map(|k| { let km = self.model(k, NONE); self.contribution(k, a, &km) + km.margin.left.unwrap_or(0.0) + km.margin.right.unwrap_or(0.0) }).collect();
        ifc.set_atom_widths(&widths);
        let v = if min { ifc.min_content() } else { ifc.max_content() };
        if min { ifc.min = Some(v) } else { ifc.max = Some(v) }
        v
    }
    /// Sizes the atomic inline boxes of a line container.
    fn atoms(&mut self, ifc: &mut super::inline::Ifc, inner: Pair, run_mode: RunMode) {
        let ks: Vec<B> = ifc.atoms().collect();
        let mut sizes = vec![];
        for k in ks {
            let km = self.model(k, inner);
            let known = Size { width: km.size.width.map(|w| clamp(w, km.min.width, km.max.width)), height: None };
            let o = self.compute(k, LayoutInput {
                known_dimensions: if matches!(self.l.bx[k as usize].what, What::Replaced(_)) { NONE } else { known }, parent_size: inner,
                available_space: Size { width: AvailableSpace::Definite(inner.width.unwrap()), height: AvailableSpace::MaxContent },
                sizing_mode: SizingMode::InherentSize, run_mode: RunMode::PerformLayout, axis: RequestedAxis::Both, vertical_margins_are_collapsible: Line::FALSE,
            });
            let _ = run_mode;
            let margin = Sides { top: km.margin.top.unwrap_or(0.0), right: km.margin.right.unwrap_or(0.0), bottom: km.margin.bottom.unwrap_or(0.0), left: km.margin.left.unwrap_or(0.0) };
            let x = &mut self.l.bx[k as usize];
            (x.w, x.h, x.margin) = (o.size.width, o.size.height, margin);
            self.keep(k, &km);
            sizes.push(o.size.width + margin.left + margin.right);
        }
        ifc.set_atom_widths(&sizes);
    }

    // ---- replaced elements and controls --------------------------------------------------------------------------
    fn replaced(&mut self, b: B, r: Rep, i: LayoutInput) -> LayoutOutput {
        let m = self.model(b, i.parent_size);
        let id = self.l.bx[b as usize].node;
        let n = self.natural(id, r);
        let style = if i.sizing_mode == SizingMode::InherentSize { m.size } else { NONE };
        // Percentages without a reference behave as auto (and as 0 for min-content contributions of images).
        let mut w = i.known_dimensions.width.or(style.width).map(|v| (v - m.pb.width).max(0.0));
        let mut h = i.known_dimensions.height.or(style.height).map(|v| (v - m.pb.height).max(0.0));
        let ratio = self.l.bx[b as usize].style.aspect_ratio.or(n.ratio);
        let cut = |v: Option<f32>, p: f32| v.map(|v| (v - p).max(0.0));
        let (minw, maxw, minh, maxh) = (cut(m.min.width, m.pb.width), cut(m.max.width, m.pb.width), cut(m.min.height, m.pb.height), cut(m.max.height, m.pb.height));
        let (kw, kh) = (i.known_dimensions.width.is_some(), i.known_dimensions.height.is_some());
        match (w, h, ratio) {
            (Some(a), None, Some(r)) => { let a = if kw { a } else { clamp(a, minw, maxw) }; w = Some(a); h = Some(unit(a / r)) }
            (None, Some(a), Some(r)) => { let a = if kh { a } else { clamp(a, minh, maxh) }; h = Some(a); w = Some(unit(a * r)) }
            (None, None, r) => {
                let (nw, nh) = match (n.size.width, n.size.height, r) {
                    (Some(a), Some(b), _) => (a, b),
                    (None, None, Some(r)) => { let a = definite(i.available_space.width).map_or(300.0, |v| (v - m.pb.width - m.margin.left.unwrap_or(0.0) - m.margin.right.unwrap_or(0.0)).max(0.0)); (a, unit(a / r)) }
                    (a, b, _) => (a.unwrap_or(300.0), b.unwrap_or(150.0)),
                };
                // The constraint violation table of CSS 2.1 §10.4 for elements with a ratio.
                if r.is_some() && nw > 0.0 && nh > 0.0 {
                    let (minw, maxw, minh, maxh) = (minw.unwrap_or(0.0), maxw.unwrap_or(f32::INFINITY), minh.unwrap_or(0.0), maxh.unwrap_or(f32::INFINITY));
                    let (maxw, maxh) = (maxw.max(minw), maxh.max(minh));
                    let (mut a, mut b) = (nw, nh);
                    if a > maxw || b > maxh { let k = (maxw / a).min(maxh / b); (a, b) = (a * k, b * k); if a < minw { a = minw } if b < minh { b = minh } }
                    if a < minw || b < minh { let k = (minw / a).max(minh / b).max(1.0); (a, b) = ((a * k).min(maxw), (b * k).min(maxh)) }
                    (w, h) = (Some(unit(a)), Some(unit(b)));
                } else { (w, h) = (Some(nw), Some(nh)) }
            }
            _ => {}
        }
        let w = w.or(n.size.width).unwrap_or(300.0);
        let h = h.or(n.size.height).unwrap_or(150.0);
        let w = if kw { w } else { clamp(w, minw, maxw) };
        let h = if kh { h } else { clamp(h, minh, maxh) };
        let size = Size { width: w + m.pb.width, height: h + m.pb.height };
        if i.run_mode == RunMode::PerformLayout {
            let base = n.base.map(|v| m.border.top + m.padding.top + v + if n.centred { (h - n.size.height.unwrap_or(h)) / 2.0 } else { 0.0 });
            self.l.bx[b as usize].base = (base, base);
            self.keep(b, &m);
        }
        LayoutOutput::from_outer_size(size)
    }

    /// Chrome's intrinsic size of an element whose content is not CSS boxes.
    fn natural(&mut self, id: Id, r: Rep) -> Natural {
        let t = self.t;
        let c = t.style(id);
        let e = t.element(id).expect("replaced element");
        let num = |n: &str| e.attr(n).and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok());
        let line = |l: &mut Layout| { let m = l.fonts.line(&FontKey::of(c)); let h = c.line_height.map_or(m.height, unit); (h, l.fonts.floor((h - m.ascent - m.descent) / 2.0) + m.ascent) };
        let size = |w: f32, h: f32| Size { width: Some(w), height: Some(h) };
        match r {
            Rep::Image => {
                let (aw, ah) = (num("width"), num("height"));
                match t.images.size(e.image) {
                    // Natural sizes are whole px; a vector picture keeps its exact proportions.
                    Some(_) if t.images.get(e.image).is_some_and(|i| self.l.docs.get(&i.url).is_some()) => { let d = self.l.docs.get(&t.images.get(e.image).unwrap().url).unwrap(); let ratio = d.size.0 / d.size.1; Natural { size: if d.sized() { size(d.size.0, d.size.1) } else { size(300.0, 300.0 / ratio) }, ratio: Some(ratio), ..Default::default() } }
                    Some((w, h)) => Natural { size: size(w as f32, h as f32), ratio: (h > 0).then(|| w as f32 / h as f32), ..Default::default() },
                    None => Natural { size: size(0.0, 0.0), ratio: aw.zip(ah).filter(|x| x.1 > 0.0).map(|(w, h)| w / h), ..Default::default() },
                }
            }
            Rep::Canvas => { let (w, h) = (e.canvas.0 as f32, e.canvas.1 as f32); Natural { size: size(w, h), ratio: (h > 0.0).then_some(w / h), ..Default::default() } }
            Rep::Svg => {
                let vb = e.attr("viewBox").and_then(crate::svg::view_box);
                let ratio = match num("width").zip(num("height")) { Some((w, h)) if h > 0.0 => Some(w / h), _ => vb.filter(|v| v[3] > 0.0).map(|v| v[2] / v[3]) };
                Natural { size: if ratio.is_some() { NONE } else { size(300.0, 150.0) }, ratio, ..Default::default() }
            }
            Rep::Frame => Natural { size: size(300.0, 150.0), ..Default::default() },
            Rep::Check => Natural { size: size(13.0, 13.0), ..Default::default() },
            Rep::Range => Natural { size: size(129.0, 16.0), ..Default::default() },
            Rep::Field => {
                let (h, base) = line(self.l);
                if e.form.as_ref().is_some_and(|f| f.ty == InputType::File) { return Natural { size: size(238.0, 21.0), ..Default::default() } }
                // 20 characters of average width.
                let key = FontKey::of(c);
                let mut v = vec![];
                self.l.fonts.advance(&key, "0", false, &mut v);
                let cols = num("size").unwrap_or(20.0);
                Natural { size: size(self.l.fonts.ceil(v[0] * cols), h), base: Some(base), centred: true, ..Default::default() }
            }
            Rep::Area => {
                let (h, base) = line(self.l);
                let mut v = vec![];
                self.l.fonts.advance(&FontKey::of(c), "0", false, &mut v);
                Natural { size: size(v[0] * num("cols").unwrap_or(20.0), h * num("rows").unwrap_or(2.0)), base: Some(base), ..Default::default() }
            }
            Rep::Select => {
                let (h, base) = line(self.l);
                let mut w = 0.0f32;
                for o in t.options(id) {
                    let mut v = vec![];
                    self.l.fonts.advance(&FontKey::of(c), &t.label(o), c.letter_spacing != 0.0, &mut v);
                    w = w.max(v.iter().map(|a| a + c.letter_spacing).sum());
                }
                // The native look reserves room for its arrow and insets the text.
                let extra = if c.appearance_none { 0.0 } else { 20.0 };
                Natural { size: size(self.l.fonts.ceil(w) + extra, h), base: Some(base), centred: true, ..Default::default() }
            }
        }
    }
}

/// Intrinsic dimensions of replaced content.
#[derive(Clone, Copy)]
struct Natural { size: Pair, ratio: Option<f32>, base: Option<f32>, centred: bool }
impl Default for Natural { fn default() -> Natural { Natural { size: NONE, ratio: None, base: None, centred: false } } }

pub(super) fn relative_offset(c: &Computed, inner: Pair) -> (f32, f32) {
    if c.position != Position::Relative { return (0.0, 0.0) }
    let r = |l: Len, b: Option<f32>| if let Len::Px(v) = l { Some(v) } else { b.and_then(|b| l.resolve(b)) };
    let x = r(c.inset.left, inner.width).or_else(|| r(c.inset.right, inner.width).map(|v| -v)).unwrap_or(0.0);
    let y = r(c.inset.top, inner.height).or_else(|| r(c.inset.bottom, inner.height).map(|v| -v)).unwrap_or(0.0);
    (x, y)
}
