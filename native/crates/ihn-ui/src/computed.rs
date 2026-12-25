//! Computed style: the contract between the cascade (N1 writes it) and layout + paint (N2 reads it).
//!
//! Values are resolved as far as they can be without layout: `var()`, `em`, `rem`, `vw`, `vh`, `env()`, `calc()` of
//! absolute lengths and `currentColor` are gone; only percentages and layout keywords remain in [`Len`].

/// `0xAARRGGBB`, not premultiplied.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub struct Rgba(pub u32);

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba(0);
    pub const BLACK: Rgba = Rgba(0xff00_0000);
    pub fn alpha(self) -> u8 { (self.0 >> 24) as u8 }
}

/// A length that may depend on the containing block.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Len {
    Auto,
    Px(f32),
    /// Fraction of the reference size (`50%` = 0.5).
    Pct(f32),
    /// `calc()`, `min()`, `max()`, `clamp()` with percentages; interned for the life of the process.
    Calc(&'static Calc),
    MinContent,
    MaxContent,
    FitContent,
}

/// A percentage expression over px.
#[derive(Clone, PartialEq, Debug)]
pub enum Calc {
    /// `px + pct · reference`.
    Linear { px: f32, pct: f32 },
    Add(Box<Calc>, Box<Calc>),
    Mul(Box<Calc>, f32),
    Min(Vec<Calc>),
    Max(Vec<Calc>),
}

impl Calc {
    pub fn resolve(&self, reference: f32) -> f32 {
        match self {
            Calc::Linear { px, pct } => px + pct * reference,
            Calc::Add(a, b) => a.resolve(reference) + b.resolve(reference),
            Calc::Mul(a, k) => a.resolve(reference) * k,
            Calc::Min(v) => v.iter().map(|c| c.resolve(reference)).fold(f32::INFINITY, f32::min),
            Calc::Max(v) => v.iter().map(|c| c.resolve(reference)).fold(f32::NEG_INFINITY, f32::max),
        }
    }
}

impl Len {
    pub const ZERO: Len = Len::Px(0.0);
    /// The px value, or `None` for the layout keywords.
    pub fn resolve(self, reference: f32) -> Option<f32> {
        match self {
            Len::Px(v) => Some(v),
            Len::Pct(p) => Some(p * reference),
            Len::Calc(c) => Some(c.resolve(reference)),
            _ => None,
        }
    }
}

/// Top, right, bottom, left.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sides<T> {
    pub top: T,
    pub right: T,
    pub bottom: T,
    pub left: T,
}
impl<T: Copy> Sides<T> {
    pub const fn all(v: T) -> Sides<T> { Sides { top: v, right: v, bottom: v, left: v } }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Display { None, Block, Inline, InlineBlock, Flex, InlineFlex, Grid, InlineGrid, Contents, /** `-webkit-box` with line clamp. */ WebkitBox }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Position { Static, Relative, Absolute, Fixed, Sticky }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Overflow { Visible, Hidden, Clip, Auto, Scroll }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoxSizing { Content, Border }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlexDirection { Row, Column, RowReverse, ColumnReverse }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlexWrap { NoWrap, Wrap, WrapReverse }
/// `align-*`, `justify-*`, `place-*`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align { Auto, Normal, Start, End, FlexStart, FlexEnd, Center, Stretch, Baseline, SpaceBetween, SpaceAround, SpaceEvenly }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextAlign { Start, End, Left, Right, Center, Justify }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WhiteSpace { Normal, NoWrap, Pre, PreWrap, PreLine }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BorderStyle { None, Solid, Dashed, Dotted }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Visibility { Visible, Hidden }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ObjectFit { Fill, Contain, Cover, None, ScaleDown }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VAlign { Baseline, Middle, Top, Bottom, TextTop, TextBottom, Sub, Super }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family { Comfortaa = 0, DmSans = 1, /** The platform's default sans serif. */ System = 2, Mono = 3 }

/// One track of `grid-template-columns` / `-rows`.
#[derive(Clone, PartialEq, Debug)]
pub enum Track {
    Len(Len),
    Fr(f32),
    MinMax(Box<Track>, Box<Track>),
    Repeat(Repeat, Vec<Track>),
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Repeat { Count(u16), AutoFill, AutoFit }
/// `grid-column` / `grid-row`: line numbers or spans.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GridLine { Auto, Line(i16), Span(u16) }

#[derive(Clone, PartialEq, Debug)]
pub struct Shadow { pub dx: f32, pub dy: f32, pub blur: f32, pub spread: f32, pub color: Rgba, pub inset: bool }

#[derive(Clone, PartialEq, Debug)]
pub struct Gradient { pub angle: Angle, pub stops: Vec<Stop>, pub repeating: bool }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Angle { /** CSS degrees: 0 = to top, clockwise. */ Deg(f32), /** `to right top`: x, y in −1..1. */ Corner(i8, i8) }
#[derive(Clone, PartialEq, Debug)]
pub struct Stop { pub color: Rgba, /** `None`: spread evenly between its neighbours. */ pub at: Option<Len> }

#[derive(Clone, PartialEq, Debug)]
pub enum BgImage { Gradient(Gradient), Url(std::rc::Rc<str>) }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BgSize { Auto, Cover, Contain, Size(Len, Len) }
/// One background layer; the first is on top.
#[derive(Clone, PartialEq, Debug)]
pub struct BgLayer { pub image: BgImage, pub pos: (Len, Len), pub size: BgSize, pub repeat: (bool, bool) }

/// A transform function; percentages refer to the element's border box.
#[derive(Clone, PartialEq, Debug)]
pub enum Xf {
    Translate(Len, Len, f32),
    Scale(f32, f32),
    RotateX(f32),
    RotateY(f32),
    RotateZ(f32),
    Skew(f32, f32),
    Matrix([f32; 6]),
    Matrix3d(Box<[f32; 16]>),
    Perspective(f32),
}
#[derive(Clone, PartialEq, Debug)]
pub enum Filter { Blur(f32), Brightness(f32), Saturate(f32), Grayscale(f32), Opacity(f32), DropShadow(Shadow) }

#[derive(Clone, PartialEq, Debug)]
pub enum Clip { None, /** Points as x, y lengths of the border box. */ Polygon(Vec<(Len, Len)>), Inset(Sides<Len>, f32) }

/// `content` of `::before` / `::after`.
#[derive(Clone, PartialEq, Debug)]
pub enum Content { None, Text(std::rc::Rc<str>) }

#[derive(Clone, PartialEq, Debug)]
pub struct Computed {
    // box
    pub display: Display,
    pub position: Position,
    pub inset: Sides<Len>,
    pub width: Len, pub height: Len,
    pub min_width: Len, pub min_height: Len,
    /// `Auto` = `none`.
    pub max_width: Len, pub max_height: Len,
    pub aspect_ratio: Option<f32>,
    pub box_sizing: BoxSizing,
    pub margin: Sides<Len>,
    pub padding: Sides<Len>,
    /// Used widths: 0 when the style is `none`, floored to device px (min 1 device px).
    pub border: Sides<f32>,
    pub border_style: Sides<BorderStyle>,
    pub border_color: Sides<Rgba>,
    /// Top-left, top-right, bottom-right, bottom-left.
    pub radius: [Len; 4],
    pub overflow_x: Overflow, pub overflow_y: Overflow,
    pub z_index: Option<i32>,
    // flex / grid
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub flex_grow: f32, pub flex_shrink: f32, pub flex_basis: Len,
    pub order: i32,
    pub align_items: Align, pub align_self: Align, pub align_content: Align,
    pub justify_content: Align, pub justify_items: Align, pub justify_self: Align,
    pub row_gap: Len, pub column_gap: Len,
    pub grid_columns: Vec<Track>, pub grid_rows: Vec<Track>, pub grid_auto_rows: Vec<Track>,
    pub grid_column: (GridLine, GridLine), pub grid_row: (GridLine, GridLine),
    // text (inherited)
    pub family: Family,
    pub font_size: f32,
    pub font_weight: u16,
    pub italic: bool,
    pub tabular_nums: bool,
    /// px; `None` = `normal` (from the font metrics).
    pub line_height: Option<f32>,
    pub letter_spacing: f32,
    pub text_align: TextAlign,
    pub text_transform: u8, // 0 none, 1 uppercase, 2 lowercase, 3 capitalize
    pub white_space: WhiteSpace,
    pub break_anywhere: bool,
    pub ellipsis: bool,
    pub line_clamp: Option<u32>,
    pub vertical_align: VAlign,
    pub underline: bool,
    pub color: Rgba,
    pub list_marker: bool,
    // paint
    pub visibility: Visibility,
    pub opacity: f32,
    pub bg_color: Rgba,
    pub bg: Vec<BgLayer>,
    pub shadows: Vec<Shadow>,
    pub outline: (f32, BorderStyle, Rgba, f32), // width, style, colour, offset
    pub transform: Vec<Xf>,
    pub transform_origin: (Len, Len),
    pub perspective: Option<f32>,
    pub preserve_3d: bool,
    pub filter: Vec<Filter>,
    pub backdrop: Vec<Filter>,
    pub clip: Clip,
    /// `mask-image: linear-gradient(…)` (alpha only).
    pub mask: Option<Gradient>,
    pub object_fit: ObjectFit,
    pub isolate: bool,
    pub will_change: bool,
    /// `will-change: opacity` alone: what is inside does not move, only the whole of it.
    pub still: bool,
    pub content: Content,
    // SVG (inherited)
    pub fill: Option<Rgba>, pub stroke: Option<Rgba>, pub stroke_width: f32,
    pub stroke_cap: u8, pub stroke_join: u8, // cap 0 butt 1 round 2 square; join 0 miter 1 round 2 bevel
    // interaction
    pub pointer_events: bool,
    pub cursor: u8,
    pub touch_action: u8, // bits: 1 pan-x, 2 pan-y, 4 pinch-zoom; 7 = auto, 0 = none
    pub user_select: bool,
    pub overscroll_contain: (bool, bool),
    pub scroll_snap: u8, // container: 0 none, 1 x proximity, 2 x mandatory, 3 y proximity, 4 y mandatory
    pub scroll_snap_align: u8, // 0 none, 1 start, 2 center, 3 end
    // N2 additions (layout and paint read them)
    /// `grid-auto-flow: column`.
    pub grid_auto_column: bool,
    /// `overflow-wrap: break-word` / `word-break: break-word` (no effect on min-content; `anywhere` is `break_anywhere`).
    pub break_word: bool,
    /// `word-break: break-all`.
    pub break_all: bool,
    /// `vertical-align: <length>`: raise above the baseline, on top of `vertical_align` (Baseline).
    pub raise: f32,
    /// `appearance: none` (inputs, selects, ranges, checkboxes lose their UA look and padding).
    pub appearance_none: bool,
    /// `contain: layout paint` (any of them): containing block for fixed boxes, stacking context, clips.
    pub contain: bool,
    /// `container-type: inline-size`: its intrinsic inline size is 0; `cqi` units of descendants use its content width
    /// (`Layout::content_width`), so the cascade re-runs for the subtree when that changes.
    pub container: bool,
    pub perspective_origin: (Len, Len),
    pub backface_hidden: bool,
    pub text_shadows: Vec<Shadow>,
    pub object_position: (Len, Len),
    pub underline_offset: Option<f32>,
    pub line_through: bool,
    // SVG presentation attributes (`fill="none"`, `stroke-width="2"`…) are declarations of specificity 0: the cascade
    // writes them into fill/stroke/stroke_width/stroke_cap/stroke_join like CSS. The two below too when present.
    pub stroke_dash: Vec<f32>,
    pub stroke_dash_offset: f32,
    pub fill_rule_evenodd: bool,
}

impl Default for Computed {
    fn default() -> Computed {
        use Align::*;
        Computed {
            display: Display::Inline, position: Position::Static, inset: Sides::all(Len::Auto),
            width: Len::Auto, height: Len::Auto, min_width: Len::Auto, min_height: Len::Auto, max_width: Len::Auto, max_height: Len::Auto,
            aspect_ratio: None, box_sizing: BoxSizing::Content, margin: Sides::all(Len::ZERO), padding: Sides::all(Len::ZERO),
            border: Sides::all(0.0), border_style: Sides::all(BorderStyle::None), border_color: Sides::all(Rgba::BLACK), radius: [Len::ZERO; 4],
            overflow_x: Overflow::Visible, overflow_y: Overflow::Visible, z_index: None,
            flex_direction: FlexDirection::Row, flex_wrap: FlexWrap::NoWrap, flex_grow: 0.0, flex_shrink: 1.0, flex_basis: Len::Auto, order: 0,
            align_items: Normal, align_self: Auto, align_content: Normal, justify_content: Normal, justify_items: Normal, justify_self: Auto,
            row_gap: Len::ZERO, column_gap: Len::ZERO, grid_columns: vec![], grid_rows: vec![], grid_auto_rows: vec![],
            grid_column: (GridLine::Auto, GridLine::Auto), grid_row: (GridLine::Auto, GridLine::Auto),
            family: Family::System, font_size: 16.0, font_weight: 400, italic: false, tabular_nums: false, line_height: None, letter_spacing: 0.0,
            text_align: TextAlign::Start, text_transform: 0, white_space: WhiteSpace::Normal, break_anywhere: false, ellipsis: false,
            line_clamp: None, vertical_align: VAlign::Baseline, underline: false, color: Rgba::BLACK, list_marker: false,
            visibility: Visibility::Visible, opacity: 1.0, bg_color: Rgba::TRANSPARENT, bg: vec![], shadows: vec![],
            outline: (0.0, BorderStyle::None, Rgba::BLACK, 0.0), transform: vec![], transform_origin: (Len::Pct(0.5), Len::Pct(0.5)),
            perspective: None, preserve_3d: false, filter: vec![], backdrop: vec![], clip: Clip::None, mask: None, object_fit: ObjectFit::Fill,
            isolate: false, will_change: false, still: false, content: Content::None,
            fill: Some(Rgba::BLACK), stroke: None, stroke_width: 1.0, stroke_cap: 0, stroke_join: 0,
            pointer_events: true, cursor: 0, touch_action: 7, user_select: true, overscroll_contain: (false, false), scroll_snap: 0, scroll_snap_align: 0,
            grid_auto_column: false, break_word: false, break_all: false, raise: 0.0, appearance_none: false, contain: false, container: false,
            perspective_origin: (Len::Pct(0.5), Len::Pct(0.5)), backface_hidden: false, text_shadows: vec![], object_position: (Len::Pct(0.5), Len::Pct(0.5)),
            underline_offset: None, line_through: false, stroke_dash: vec![], stroke_dash_offset: 0.0, fill_rule_evenodd: false,
        }
    }
}
