//! Properties: the longhand table (copy, compare, interpolate, what a change invalidates) and the parser that applies
//! a declaration to a style being computed.
use super::token::{Tok, Unit};
use super::value::*;
use crate::computed::*;
use crate::tree::{dirty, Atom};
use std::rc::Rc;

/// How a property's value moves from one style to another.
pub trait Lerp: Sized + Clone + PartialEq {
    /// The value at `t` (may be outside 0..1); `None`: the pair has no intermediate values.
    fn lerp(&self, _to: &Self, _t: f64) -> Option<Self> { None }
}
macro_rules! discrete { ($($t:ty),*) => { $(impl Lerp for $t {})* } }
discrete!(Display, Position, Overflow, BoxSizing, FlexDirection, FlexWrap, Align, TextAlign, WhiteSpace, BorderStyle, ObjectFit, VAlign, Family, bool, u8,
    Vec<Track>, (GridLine, GridLine), Content, Vec<BgLayer>, Option<u32>, Option<Gradient>, (bool, bool));
pub fn mixf(a: f32, b: f32, t: f64) -> f32 { if a == b { a } else { (a as f64 + (b as f64 - a as f64) * t) as f32 } }
impl Lerp for f32 { fn lerp(&self, b: &f32, t: f64) -> Option<f32> { Some(mixf(*self, *b, t)) } }
impl Lerp for u16 { fn lerp(&self, b: &u16, t: f64) -> Option<u16> { Some(mixf(*self as f32, *b as f32, t).round() as u16) } }
impl Lerp for i32 { fn lerp(&self, b: &i32, t: f64) -> Option<i32> { Some((*self as f64 + (*b - *self) as f64 * t).round() as i32) } }
impl Lerp for Option<i32> { fn lerp(&self, b: &Option<i32>, t: f64) -> Option<Option<i32>> { self.as_ref()?.lerp(b.as_ref()?, t).map(Some) } }
impl Lerp for Option<f32> { fn lerp(&self, b: &Option<f32>, t: f64) -> Option<Option<f32>> { Some(Some(mixf((*self)?, (*b)?, t))) } }
impl Lerp for Rgba { fn lerp(&self, b: &Rgba, t: f64) -> Option<Rgba> { Some(mix(*self, *b, t.clamp(0.0, 1.0), 1.0)) } }
impl Lerp for Option<Rgba> { fn lerp(&self, b: &Option<Rgba>, t: f64) -> Option<Option<Rgba>> { Some(Some(mix((*self)?, (*b)?, t.clamp(0.0, 1.0), 1.0))) } }
impl Lerp for Visibility {
    fn lerp(&self, b: &Visibility, t: f64) -> Option<Visibility> {
        Some(if t <= 0.0 { *self } else if t >= 1.0 { *b } else { Visibility::Visible })
    }
}
fn calc(l: Len) -> Option<Calc> {
    Some(match l { Len::Px(px) => Calc::Linear { px, pct: 0.0 }, Len::Pct(pct) => Calc::Linear { px: 0.0, pct }, Len::Calc(c) => c.clone(), _ => return None })
}
impl Lerp for Len {
    fn lerp(&self, b: &Len, t: f64) -> Option<Len> {
        if self == b { return Some(*self) }
        Some(match (*self, *b) {
            (Len::Px(a), Len::Px(b)) => Len::Px(mixf(a, b, t)),
            (Len::Pct(a), Len::Pct(b)) => Len::Pct(mixf(a, b, t)),
            (a, b) => {
                let (k, t) = (1.0 - t as f32, t as f32);
                match (calc(a)?, calc(b)?) {
                    (Calc::Linear { px: x, pct: p }, Calc::Linear { px: y, pct: q }) => intern(Calc::Linear { px: x * k + y * t, pct: p * k + q * t }),
                    (a, b) => intern(Calc::Add(Box::new(Calc::Mul(Box::new(a), k)), Box::new(Calc::Mul(Box::new(b), t)))),
                }
            }
        })
    }
}
impl Lerp for (Len, Len) { fn lerp(&self, b: &Self, t: f64) -> Option<Self> { Some((self.0.lerp(&b.0, t)?, self.1.lerp(&b.1, t)?)) } }
impl Shadow {
    fn none(like: &Shadow) -> Shadow { Shadow { dx: 0.0, dy: 0.0, blur: 0.0, spread: 0.0, color: Rgba::TRANSPARENT, inset: like.inset } }
    fn mix(&self, b: &Shadow, t: f64) -> Option<Shadow> {
        (self.inset == b.inset).then(|| Shadow {
            dx: mixf(self.dx, b.dx, t), dy: mixf(self.dy, b.dy, t), blur: mixf(self.blur, b.blur, t).max(0.0), spread: mixf(self.spread, b.spread, t),
            color: mix(self.color, b.color, t.clamp(0.0, 1.0), 1.0), inset: self.inset,
        })
    }
}
impl Lerp for Vec<Shadow> {
    fn lerp(&self, b: &Self, t: f64) -> Option<Self> {
        (0..self.len().max(b.len())).map(|i| match (self.get(i), b.get(i)) {
            (Some(a), Some(b)) => a.mix(b, t),
            (Some(a), None) => a.mix(&Shadow::none(a), t),
            (None, Some(b)) => Shadow::none(b).mix(b, t),
            _ => None,
        }).collect()
    }
}
impl Lerp for Vec<f32> {
    fn lerp(&self, b: &Self, t: f64) -> Option<Self> { (self.len() == b.len()).then(|| self.iter().zip(b).map(|(a, b)| mixf(*a, *b, t)).collect()) }
}
impl Filter {
    fn identity(&self) -> Filter {
        match self {
            Filter::Blur(_) => Filter::Blur(0.0), Filter::Brightness(_) => Filter::Brightness(1.0), Filter::Saturate(_) => Filter::Saturate(1.0),
            Filter::Grayscale(_) => Filter::Grayscale(0.0), Filter::Opacity(_) => Filter::Opacity(1.0), Filter::DropShadow(s) => Filter::DropShadow(Shadow::none(s)),
        }
    }
}
impl Lerp for Vec<Filter> {
    fn lerp(&self, b: &Self, t: f64) -> Option<Self> {
        (0..self.len().max(b.len())).map(|i| {
            let (a, b) = match (self.get(i), b.get(i)) { (Some(a), Some(b)) => (a.clone(), b.clone()), (Some(a), None) => (a.clone(), a.identity()), (None, Some(b)) => (b.identity(), b.clone()), _ => return None };
            Some(match (a, b) {
                (Filter::Blur(a), Filter::Blur(b)) => Filter::Blur(mixf(a, b, t).max(0.0)),
                (Filter::Brightness(a), Filter::Brightness(b)) => Filter::Brightness(mixf(a, b, t).max(0.0)),
                (Filter::Saturate(a), Filter::Saturate(b)) => Filter::Saturate(mixf(a, b, t).max(0.0)),
                (Filter::Grayscale(a), Filter::Grayscale(b)) => Filter::Grayscale(mixf(a, b, t).clamp(0.0, 1.0)),
                (Filter::Opacity(a), Filter::Opacity(b)) => Filter::Opacity(mixf(a, b, t).clamp(0.0, 1.0)),
                (Filter::DropShadow(a), Filter::DropShadow(b)) => Filter::DropShadow(a.mix(&b, t)?),
                _ => return None,
            })
        }).collect()
    }
}
impl Lerp for Clip {
    fn lerp(&self, b: &Self, t: f64) -> Option<Self> {
        match (self, b) {
            (Clip::Polygon(a), Clip::Polygon(b)) if a.len() == b.len() => a.iter().zip(b).map(|(a, b)| a.lerp(b, t)).collect::<Option<_>>().map(Clip::Polygon),
            (Clip::Inset(a, r), Clip::Inset(b, s)) => Some(Clip::Inset(Sides { top: a.top.lerp(&b.top, t)?, right: a.right.lerp(&b.right, t)?, bottom: a.bottom.lerp(&b.bottom, t)?, left: a.left.lerp(&b.left, t)? }, mixf(*r, *s, t))),
            _ => None,
        }
    }
}
fn xf_identity(x: &Xf) -> Xf {
    match x {
        Xf::Translate(..) => Xf::Translate(Len::ZERO, Len::ZERO, 0.0), Xf::Scale(..) => Xf::Scale(1.0, 1.0), Xf::RotateX(_) => Xf::RotateX(0.0), Xf::RotateY(_) => Xf::RotateY(0.0),
        Xf::RotateZ(_) => Xf::RotateZ(0.0), Xf::Skew(..) => Xf::Skew(0.0, 0.0), Xf::Matrix(_) => Xf::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        Xf::Matrix3d(_) => Xf::Matrix3d(Box::new(crate::matrix::IDENTITY)), Xf::Perspective(_) => Xf::Perspective(f32::INFINITY),
    }
}
impl Lerp for Vec<Xf> {
    /// Pairwise while the functions match (a missing tail is the identity); the rest as interpolated matrices.
    fn lerp(&self, to: &Self, t: f64) -> Option<Self> {
        let n = self.len().max(to.len());
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let (a, b) = match (self.get(i), to.get(i)) { (Some(a), Some(b)) => (a.clone(), b.clone()), (Some(a), None) => (a.clone(), xf_identity(a)), (None, Some(b)) => (xf_identity(b), b.clone()), _ => return None };
            out.push(match (&a, &b) {
                (Xf::Translate(x, y, z), Xf::Translate(p, q, r)) => Xf::Translate(x.lerp(p, t)?, y.lerp(q, t)?, mixf(*z, *r, t)),
                (Xf::Scale(x, y), Xf::Scale(p, q)) => Xf::Scale(mixf(*x, *p, t), mixf(*y, *q, t)),
                (Xf::RotateX(x), Xf::RotateX(y)) => Xf::RotateX(mixf(*x, *y, t)),
                (Xf::RotateY(x), Xf::RotateY(y)) => Xf::RotateY(mixf(*x, *y, t)),
                (Xf::RotateZ(x), Xf::RotateZ(y)) => Xf::RotateZ(mixf(*x, *y, t)),
                (Xf::Skew(x, y), Xf::Skew(p, q)) => Xf::Skew(mixf(*x, *p, t), mixf(*y, *q, t)),
                (Xf::Perspective(x), Xf::Perspective(y)) => { let v = mixf(1.0 / x, 1.0 / y, t); if v == 0.0 { continue } Xf::Perspective(1.0 / v) }
                _ => {
                    let rest = |v: &[Xf]| crate::matrix::list(v.get(i..).unwrap_or(&[]), 0.0, 0.0);
                    out.push(Xf::Matrix3d(Box::new(super::decompose::mix(&rest(self), &rest(to), t)?)));
                    return Some(out);
                }
            });
        }
        Some(out)
    }
}

/// Which changes a longhand causes.
const L: u8 = dirty::LAYOUT | dirty::PAINT;
const P: u8 = dirty::PAINT;
const T: u8 = dirty::PROPS;
/// A transform appearing or vanishing changes the stacking context and the containing block.
const S: u8 = dirty::STACK | dirty::PAINT;
const LS: u8 = dirty::LAYOUT | dirty::STACK | dirty::PAINT;
const X: u8 = dirty::PAINT | dirty::TEXT_PAINT;
const N: u8 = 0;

macro_rules! props {
    ($($id:ident $css:literal $bits:ident $inh:literal [$($f:tt)+];)*) => {
        /// A longhand property.
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum Prop { $($id),* }
        impl Prop {
            pub const ALL: &'static [Prop] = &[$(Prop::$id),*];
            pub fn css(self) -> &'static str { match self { $(Prop::$id => $css),* } }
            pub fn inherited(self) -> bool { match self { $(Prop::$id => $inh != 0),* } }
            /// Copies this property's value.
            pub fn copy(self, from: &Computed, to: &mut Computed) { match self { $(Prop::$id => to.$($f)+ = from.$($f)+.clone()),* } }
            pub fn same(self, a: &Computed, b: &Computed) -> bool { match self { $(Prop::$id => a.$($f)+ == b.$($f)+),* } }
            /// Writes the value between `a` and `b`; `false`: discrete.
            pub fn lerp(self, a: &Computed, b: &Computed, t: f64, to: &mut Computed) -> bool {
                match self { $(Prop::$id => match Lerp::lerp(&a.$($f)+, &b.$($f)+, t) { Some(v) => { to.$($f)+ = v; true } None => false }),* }
            }
        }
        /// The [`dirty`] bits of the difference between two styles.
        pub fn diff(a: &Computed, b: &Computed) -> u8 {
            let mut bits = 0;
            $(if a.$($f)+ != b.$($f)+ { bits |= $bits })*
            if bits & T != 0 {
                let ctx = |c: &Computed| (c.transform.is_empty(), c.opacity < 1.0, c.filter.is_empty(), c.backdrop.is_empty());
                let (x, y) = (ctx(a), ctx(b));
                if x != y { bits |= dirty::STACK }
                // A containing block for fixed and absolute descendants appears or vanishes.
                if x.0 != y.0 || x.2 != y.2 || x.3 != y.3 { bits |= dirty::LAYOUT }
            }
            bits
        }
        pub fn prop(name: &str) -> Option<Prop> { Some(match name { $($css => Prop::$id,)* _ => return None }) }
        /// Copies every inherited property.
        pub fn inherit_all(from: &Computed, to: &mut Computed) { $(if $inh != 0 { to.$($f)+ = from.$($f)+.clone() })* }
        pub fn inherited_same(a: &Computed, b: &Computed) -> bool { $(($inh == 0 || a.$($f)+ == b.$($f)+))&&* }
    };
}
props! {
    Display "display" LS 0 [display];
    Position "position" LS 0 [position];
    Top "top" L 0 [inset.top]; Right "right" L 0 [inset.right]; Bottom "bottom" L 0 [inset.bottom]; Left "left" L 0 [inset.left];
    Width "width" L 0 [width]; Height "height" L 0 [height];
    MinWidth "min-width" L 0 [min_width]; MinHeight "min-height" L 0 [min_height];
    MaxWidth "max-width" L 0 [max_width]; MaxHeight "max-height" L 0 [max_height];
    AspectRatio "aspect-ratio" L 0 [aspect_ratio];
    BoxSizing "box-sizing" L 0 [box_sizing];
    MarginTop "margin-top" L 0 [margin.top]; MarginRight "margin-right" L 0 [margin.right]; MarginBottom "margin-bottom" L 0 [margin.bottom]; MarginLeft "margin-left" L 0 [margin.left];
    PaddingTop "padding-top" L 0 [padding.top]; PaddingRight "padding-right" L 0 [padding.right]; PaddingBottom "padding-bottom" L 0 [padding.bottom]; PaddingLeft "padding-left" L 0 [padding.left];
    BorderTopWidth "border-top-width" L 0 [border.top]; BorderRightWidth "border-right-width" L 0 [border.right]; BorderBottomWidth "border-bottom-width" L 0 [border.bottom]; BorderLeftWidth "border-left-width" L 0 [border.left];
    BorderTopStyle "border-top-style" L 0 [border_style.top]; BorderRightStyle "border-right-style" L 0 [border_style.right]; BorderBottomStyle "border-bottom-style" L 0 [border_style.bottom]; BorderLeftStyle "border-left-style" L 0 [border_style.left];
    BorderTopColor "border-top-color" P 0 [border_color.top]; BorderRightColor "border-right-color" P 0 [border_color.right]; BorderBottomColor "border-bottom-color" P 0 [border_color.bottom]; BorderLeftColor "border-left-color" P 0 [border_color.left];
    BorderTopLeftRadius "border-top-left-radius" P 0 [radius[0]]; BorderTopRightRadius "border-top-right-radius" P 0 [radius[1]]; BorderBottomRightRadius "border-bottom-right-radius" P 0 [radius[2]]; BorderBottomLeftRadius "border-bottom-left-radius" P 0 [radius[3]];
    OverflowX "overflow-x" LS 0 [overflow_x]; OverflowY "overflow-y" LS 0 [overflow_y];
    ZIndex "z-index" S 0 [z_index];
    FlexDirection "flex-direction" L 0 [flex_direction]; FlexWrap "flex-wrap" L 0 [flex_wrap];
    FlexGrow "flex-grow" L 0 [flex_grow]; FlexShrink "flex-shrink" L 0 [flex_shrink]; FlexBasis "flex-basis" L 0 [flex_basis]; Order "order" LS 0 [order];
    AlignItems "align-items" L 0 [align_items]; AlignSelf "align-self" L 0 [align_self]; AlignContent "align-content" L 0 [align_content];
    JustifyContent "justify-content" L 0 [justify_content]; JustifyItems "justify-items" L 0 [justify_items]; JustifySelf "justify-self" L 0 [justify_self];
    RowGap "row-gap" L 0 [row_gap]; ColumnGap "column-gap" L 0 [column_gap];
    GridTemplateColumns "grid-template-columns" L 0 [grid_columns]; GridTemplateRows "grid-template-rows" L 0 [grid_rows]; GridAutoRows "grid-auto-rows" L 0 [grid_auto_rows];
    GridAutoFlow "grid-auto-flow" L 0 [grid_auto_column];
    GridColumn "grid-column" L 0 [grid_column]; GridRow "grid-row" L 0 [grid_row];
    FontFamily "font-family" L 1 [family]; FontSize "font-size" L 1 [font_size]; FontWeight "font-weight" L 1 [font_weight]; FontStyle "font-style" L 1 [italic];
    FontVariantNumeric "font-variant-numeric" L 1 [tabular_nums];
    LineHeight "line-height" L 1 [line_height]; LetterSpacing "letter-spacing" L 1 [letter_spacing];
    TextAlign "text-align" L 1 [text_align]; TextTransform "text-transform" L 1 [text_transform]; WhiteSpace "white-space" L 1 [white_space];
    BreakAnywhere "-ihn-break-anywhere" L 1 [break_anywhere]; BreakWord "overflow-wrap" L 1 [break_word]; BreakAll "word-break" L 1 [break_all];
    TextOverflow "text-overflow" L 0 [ellipsis]; LineClamp "-webkit-line-clamp" L 0 [line_clamp];
    VerticalAlign "vertical-align" L 0 [vertical_align]; Raise "-ihn-raise" L 0 [raise];
    TextDecorationLine "text-decoration-line" X 0 [underline]; LineThrough "-ihn-line-through" X 0 [line_through]; UnderlineOffset "text-underline-offset" X 1 [underline_offset];
    Color "color" X 1 [color];
    ListMarker "-ihn-list-marker" L 0 [list_marker];
    Visibility "visibility" X 1 [visibility];
    Opacity "opacity" T 0 [opacity];
    BackgroundColor "background-color" P 0 [bg_color]; BackgroundImage "background-image" P 0 [bg];
    BoxShadow "box-shadow" P 0 [shadows]; TextShadow "text-shadow" X 1 [text_shadows];
    OutlineWidth "outline-width" P 0 [outline.0]; OutlineStyle "outline-style" P 0 [outline.1]; OutlineColor "outline-color" P 0 [outline.2]; OutlineOffset "outline-offset" P 0 [outline.3];
    Transform "transform" T 0 [transform]; TransformOrigin "transform-origin" T 0 [transform_origin];
    Perspective "perspective" LS 0 [perspective]; PerspectiveOrigin "perspective-origin" S 0 [perspective_origin]; TransformStyle "transform-style" LS 0 [preserve_3d]; BackfaceVisibility "backface-visibility" S 0 [backface_hidden];
    Filter "filter" T 0 [filter]; BackdropFilter "backdrop-filter" T 0 [backdrop];
    ClipPath "clip-path" S 0 [clip]; MaskImage "mask-image" S 0 [mask];
    ObjectFit "object-fit" P 0 [object_fit]; ObjectPosition "object-position" P 0 [object_position];
    Isolation "isolation" S 0 [isolate]; WillChange "will-change" LS 0 [will_change]; Contain "contain" LS 0 [contain]; ContainerType "container-type" L 0 [container];
    Content "content" L 0 [content]; Appearance "appearance" L 0 [appearance_none];
    Fill "fill" P 1 [fill]; Stroke "stroke" P 1 [stroke]; StrokeWidth "stroke-width" P 1 [stroke_width]; StrokeLinecap "stroke-linecap" P 1 [stroke_cap]; StrokeLinejoin "stroke-linejoin" P 1 [stroke_join];
    StrokeDasharray "stroke-dasharray" P 1 [stroke_dash]; StrokeDashoffset "stroke-dashoffset" P 1 [stroke_dash_offset]; FillRule "fill-rule" P 1 [fill_rule_evenodd];
    PointerEvents "pointer-events" N 1 [pointer_events]; Cursor "cursor" N 1 [cursor]; TouchAction "touch-action" N 0 [touch_action]; UserSelect "user-select" N 1 [user_select];
    OverscrollBehavior "overscroll-behavior" N 0 [overscroll_contain]; ScrollSnapType "scroll-snap-type" N 0 [scroll_snap]; ScrollSnapAlign "scroll-snap-align" N 0 [scroll_snap_align];
}
impl Prop {
    /// `transition` never starts one of these (no intermediate values and no `allow-discrete` in the stylesheets).
    pub fn animatable(self) -> bool {
        use Prop::*;
        !matches!(self, Display | Position | BoxSizing | OverflowX | OverflowY | FlexDirection | FlexWrap | AlignItems | AlignSelf | AlignContent | JustifyContent
            | JustifyItems | JustifySelf | GridAutoFlow | GridColumn | GridRow | FontFamily | FontStyle | TextAlign | TextTransform | WhiteSpace | BreakAnywhere | BreakWord
            | BreakAll | TextOverflow | VerticalAlign | TextDecorationLine | LineThrough | ListMarker | BackfaceVisibility | TransformStyle | ObjectFit | Isolation | WillChange
            | Contain | ContainerType | Content | Appearance | StrokeLinecap | StrokeLinejoin | FillRule | PointerEvents | Cursor | TouchAction | UserSelect
            | OverscrollBehavior | ScrollSnapType | ScrollSnapAlign | BackgroundImage | BorderTopStyle | BorderRightStyle | BorderBottomStyle | BorderLeftStyle | OutlineStyle)
    }
}

/// What a declaration sets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Name { Long(Prop), Short(Short), Custom(Atom), /** Understood, without effect here: the reason is in [`IGNORED`]. */ Ignored, Unknown }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Short {
    Margin, MarginInline, MarginBlock, Padding, PaddingInline, PaddingBlock, Inset, Border, BorderTop, BorderRight, BorderBottom, BorderLeft, BorderWidth, BorderStyle, BorderColor,
    BorderRadius, Outline, Background, BackgroundPosition, BackgroundSize, BackgroundRepeat, Font, Flex, FlexFlow, Gap, Overflow, OverscrollX, OverscrollY, PlaceItems, PlaceContent, PlaceSelf,
    TextDecoration, ListStyle, GridColumnStart, GridColumnEnd, GridRowStart, GridRowEnd, GridArea, Clip, Transition, TransitionProperty, TransitionDuration, TransitionDelay, TransitionTiming,
    Animation, AnimationName, AnimationDuration, AnimationDelay, AnimationTiming, AnimationIteration, AnimationDirection, AnimationFill, AnimationPlay, ScrollPaddingBottom, ScrollPaddingTop, BoxOrient, All,
}
/// Properties that need no work in this runtime, and why.
pub const IGNORED: &[(&str, &str)] = &[
    ("-webkit-tap-highlight-color", "nothing draws a tap highlight"),
    ("-webkit-overflow-scrolling", "every scroller has momentum"),
    ("-webkit-font-smoothing", "Android text rendering"), ("-moz-osx-font-smoothing", "Android text rendering"), ("text-rendering", "Android text rendering"),
    ("scrollbar-width", "Android scrollbars are overlays that take no space"), ("scrollbar-color", "Android scrollbars are overlays that take no space"), ("scrollbar-gutter", "Android scrollbars are overlays that take no space"),
    ("overflow-anchor", "there is no scroll anchoring"),
    ("scroll-behavior", "only `auto` is used"),
    ("font-display", "fonts are in the package"), ("src", "fonts are in the package"),
    ("-webkit-text-size-adjust", "there is no text autosizing"), ("text-size-adjust", "there is no text autosizing"), ("color-scheme", "form controls are styled"),
    ("resize", "there is no resize handle on touch"), ("font-synthesis", "every used weight is bundled"), ("-webkit-touch-callout", "iOS only"), ("speak", "aural"),
];

/// What a property name means; looked up once per name.
pub fn name(s: &str) -> Name {
    thread_local!(static SEEN: std::cell::RefCell<crate::hash::Map<Box<str>, Name>> = Default::default());
    SEEN.with_borrow_mut(|m| if let Some(n) = m.get(s) { *n } else { let n = read_name(s); m.insert(s.into(), n); n })
}
fn read_name(s: &str) -> Name {
    use Short::*;
    if let Some(p) = prop(s) { return Name::Long(p) }
    if s.starts_with("--") { return Name::Custom(Atom::new(s)) }
    let long = |p| Name::Long(p);
    Name::Short(match s {
        "-webkit-backdrop-filter" => return long(Prop::BackdropFilter),
        "-webkit-mask-image" => return long(Prop::MaskImage),
        "-webkit-user-select" => return long(Prop::UserSelect),
        "-webkit-appearance" | "-moz-appearance" => return long(Prop::Appearance),
        "-webkit-backface-visibility" => return long(Prop::BackfaceVisibility),
        "line-clamp" => return long(Prop::LineClamp),
        "word-wrap" => return long(Prop::BreakWord),
        "text-align-last" => return long(Prop::TextAlign), // only of selects, whose text is one line
        "-webkit-transform" => return long(Prop::Transform),
        "inset-inline-start" => return long(Prop::Left), "inset-inline-end" => return long(Prop::Right),
        "margin-inline-start" => return long(Prop::MarginLeft), "margin-inline-end" => return long(Prop::MarginRight),
        "padding-inline-start" => return long(Prop::PaddingLeft), "padding-inline-end" => return long(Prop::PaddingRight),
        "inline-size" => return long(Prop::Width), "block-size" => return long(Prop::Height),
        "grid-row-gap" => return long(Prop::RowGap), "grid-column-gap" => return long(Prop::ColumnGap),
        "margin" => Margin, "margin-inline" => MarginInline, "margin-block" => MarginBlock, "padding" => Padding, "padding-inline" => PaddingInline, "padding-block" => PaddingBlock, "inset" => Inset,
        "border" => Border, "border-top" => BorderTop, "border-right" => BorderRight, "border-bottom" => BorderBottom, "border-left" => BorderLeft,
        "border-width" => BorderWidth, "border-style" => BorderStyle, "border-color" => BorderColor, "border-radius" => BorderRadius, "outline" => Outline,
        "background" => Background, "background-position" => BackgroundPosition, "background-size" => BackgroundSize, "background-repeat" => BackgroundRepeat,
        "font" => Font, "flex" => Flex, "flex-flow" => FlexFlow, "gap" | "grid-gap" => Gap, "overflow" => Overflow,
        "overscroll-behavior-x" => OverscrollX, "overscroll-behavior-y" => OverscrollY,
        "place-items" => PlaceItems, "place-content" => PlaceContent, "place-self" => PlaceSelf, "text-decoration" => TextDecoration, "list-style" | "list-style-type" => ListStyle,
        "grid-column-start" => GridColumnStart, "grid-column-end" => GridColumnEnd, "grid-row-start" => GridRowStart, "grid-row-end" => GridRowEnd, "grid-area" => GridArea, "clip" => Clip,
        "transition" => Transition, "transition-property" => TransitionProperty, "transition-duration" => TransitionDuration, "transition-delay" => TransitionDelay, "transition-timing-function" => TransitionTiming,
        "animation" | "-webkit-animation" => Animation, "animation-name" => AnimationName, "animation-duration" => AnimationDuration, "animation-delay" => AnimationDelay, "animation-timing-function" => AnimationTiming,
        "animation-iteration-count" => AnimationIteration, "animation-direction" => AnimationDirection, "animation-fill-mode" => AnimationFill, "animation-play-state" => AnimationPlay,
        "scroll-padding-bottom" => ScrollPaddingBottom, "scroll-padding-top" => ScrollPaddingTop, "-webkit-box-orient" => BoxOrient, "all" => All,
        _ if IGNORED.iter().any(|i| i.0 == s) => return Name::Ignored,
        _ => return Name::Unknown,
    })
}

/// The property name of a shorthand.
pub fn short_name(s: Short) -> &'static str {
    const NAMES: &[&str] = &["margin", "margin-inline", "margin-block", "padding", "padding-inline", "padding-block", "inset", "border", "border-top", "border-right", "border-bottom", "border-left", "border-width", "border-style",
        "border-color", "border-radius", "outline", "background", "background-position", "background-size", "background-repeat", "font", "flex", "flex-flow", "gap", "overflow", "overscroll-behavior-x", "overscroll-behavior-y", "place-items",
        "place-content", "place-self", "text-decoration", "list-style", "grid-column-start", "grid-column-end", "grid-row-start", "grid-row-end", "grid-area", "clip", "transition", "transition-property", "transition-duration", "transition-delay",
        "transition-timing-function", "animation", "animation-name", "animation-duration", "animation-delay", "animation-timing-function", "animation-iteration-count", "animation-direction", "animation-fill-mode", "animation-play-state",
        "scroll-padding-bottom", "scroll-padding-top", "-webkit-box-orient", "all"];
    NAMES.iter().find(|n| name(n) == Name::Short(s)).copied().unwrap_or("")
}

/// One entry of `transition-property`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target { All, Prop(Prop), /** A shorthand: its longhands. */ Group(Short), Custom(Atom), /** Not animated here. */ Other }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Direction { Normal, Reverse, Alternate, AlternateReverse }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fill { None, Forwards, Backwards, Both }
/// `transition-*` and `animation-*`; shorter lists repeat.
#[derive(Clone, PartialEq, Debug)]
pub struct Motion {
    pub targets: Vec<Target>, pub durations: Vec<f64>, pub delays: Vec<f64>, pub easings: Vec<Easing>,
    pub names: Vec<Option<Atom>>, pub a_durations: Vec<f64>, pub a_delays: Vec<f64>, pub a_easings: Vec<Easing>, pub counts: Vec<f64>, pub directions: Vec<Direction>, pub fills: Vec<Fill>, pub paused: Vec<bool>,
}
impl Default for Motion {
    fn default() -> Motion {
        Motion {
            targets: vec![Target::All], durations: vec![0.0], delays: vec![0.0], easings: vec![Easing::EASE],
            names: vec![None], a_durations: vec![0.0], a_delays: vec![0.0], a_easings: vec![Easing::EASE], counts: vec![1.0], directions: vec![Direction::Normal], fills: vec![Fill::None], paused: vec![false],
        }
    }
}
/// `line-height` as specified (a number is inherited as the number).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum LineHeight { #[default] Normal, Times(f32), Px(f32) }

/// Computed values outside [`Computed`]: only the cascade, animations and scrolling use them.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Extra {
    pub line_height: LineHeight,
    /// 0 none, 1 disc, 2 decimal (inherited).
    pub list_type: u8,
    pub scroll_padding: (f32, f32),
    pub motion: Option<Rc<Motion>>,
}

/// A style being computed.
pub struct Work<'a> {
    pub c: Computed,
    pub x: Extra,
    pub parent: &'a Computed,
    pub parent_x: &'a Extra,
    pub env: Env,
    bw: Sides<f32>,
    ow: f32,
    list_item: bool,
    bg: (Vec<Option<BgImage>>, Vec<(Len, Len)>, Vec<BgSize>, Vec<(bool, bool)>),
    bg_inherit: bool,
    motion: Option<Motion>,
    /// A non-inherited property was explicitly inherited: changes of the parent matter to this node.
    pub inherits: bool,
}
type LenSides<'x> = (&'x mut Len, &'x mut Len, &'x mut Len, &'x mut Len);

impl<'a> Work<'a> {
    /// Starts from the initial values and the inherited ones of `parent`; `env.em` must be the parent's font size.
    pub fn new(parent: &'a Computed, parent_x: &'a Extra, env: Env) -> Work<'a> {
        let mut c = Computed::default();
        inherit_all(parent, &mut c);
        let x = Extra { line_height: parent_x.line_height, list_type: parent_x.list_type, ..Default::default() };
        Work {
            c, x, parent, parent_x, env, bw: Sides::all(3.0), ow: 3.0, list_item: false, bg: (vec![], vec![], vec![], vec![]), bg_inherit: false,
            motion: None, inherits: false,
        }
    }
    fn motion(&mut self) -> &mut Motion { self.motion.get_or_insert_with(Motion::default) }
    /// First pass: `font-size` and `color`, which other values depend on.
    pub fn early(&mut self, n: Name, t: &[Tok]) -> bool {
        match n {
            Name::Long(Prop::FontSize) => {
                if let Some(ok) = self.keyword(Prop::FontSize, t) { return ok }
                let env = self.env;
                let mut c = Cur::new(t, &env);
                match font_size(&mut c, self.parent.font_size) { Some(v) if c.done() => { self.c.font_size = v; true } _ => false }
            }
            Name::Short(Short::Font) => {
                if let [Tok::Ident("inherit" | "unset")] = t { self.c.font_size = self.parent.font_size; return true }
                let env = self.env;
                let mut c = Cur::new(t, &env);
                match font(&mut c, self.parent.font_size) { Some(f) if c.done() => { self.c.font_size = f.size; true } _ => false }
            }
            Name::Long(Prop::Color) => {
                if let Some(ok) = self.keyword(Prop::Color, t) { return ok }
                let env = Env { color: self.parent.color, ..self.env };
                let mut c = Cur::new(t, &env);
                match c.color() { Some(v) if c.done() => { self.c.color = v; true } _ => false }
            }
            _ => true,
        }
    }
    /// Between the passes.
    pub fn sized(&mut self) {
        self.env.em = self.c.font_size as f64;
        self.env.color = self.c.color;
        self.c.border_color = Sides::all(self.c.color);
        self.c.outline.2 = self.c.color;
    }
    /// `inherit`, `initial`, `unset`, `revert`.
    fn keyword(&mut self, p: Prop, t: &[Tok]) -> Option<bool> {
        let [Tok::Ident(k)] = t else { return None };
        match *k {
            "inherit" => self.inherit(p),
            "initial" => self.initial(p),
            "unset" | "revert" | "revert-layer" => self.unset(p),
            _ => return None,
        }
        Some(true)
    }
    pub fn unset(&mut self, p: Prop) { if p.inherited() { self.inherit(p) } else { self.initial(p) } }
    fn inherit(&mut self, p: Prop) {
        if !p.inherited() { self.inherits = true }
        p.copy(self.parent, &mut self.c);
        match p {
            Prop::LineHeight => self.x.line_height = self.parent_x.line_height,
            Prop::BorderTopWidth => self.bw.top = self.parent.border.top, Prop::BorderRightWidth => self.bw.right = self.parent.border.right,
            Prop::BorderBottomWidth => self.bw.bottom = self.parent.border.bottom, Prop::BorderLeftWidth => self.bw.left = self.parent.border.left,
            Prop::OutlineWidth => self.ow = self.parent.outline.0,
            Prop::BackgroundImage => {
                self.bg.0 = self.parent.bg.iter().map(|l| Some(l.image.clone())).collect();
                self.bg.1 = self.parent.bg.iter().map(|l| l.pos).collect();
                self.bg.2 = self.parent.bg.iter().map(|l| l.size).collect();
                self.bg.3 = self.parent.bg.iter().map(|l| l.repeat).collect();
                self.bg_inherit = true;
            }
            Prop::VerticalAlign => self.c.raise = self.parent.raise,
            _ => {}
        }
    }
    fn initial(&mut self, p: Prop) {
        thread_local!(static INITIAL: Computed = Computed::default());
        INITIAL.with(|i| p.copy(i, &mut self.c));
        let color = self.c.color;
        match p {
            Prop::LineHeight => self.x.line_height = LineHeight::Normal,
            Prop::BorderTopWidth => self.bw.top = 3.0, Prop::BorderRightWidth => self.bw.right = 3.0, Prop::BorderBottomWidth => self.bw.bottom = 3.0, Prop::BorderLeftWidth => self.bw.left = 3.0,
            Prop::BorderTopColor => self.c.border_color.top = color, Prop::BorderRightColor => self.c.border_color.right = color,
            Prop::BorderBottomColor => self.c.border_color.bottom = color, Prop::BorderLeftColor => self.c.border_color.left = color,
            Prop::OutlineColor => self.c.outline.2 = color, Prop::OutlineWidth => self.ow = 3.0,
            Prop::BackgroundImage => self.bg = (vec![], vec![], vec![], vec![]),
            Prop::VerticalAlign => self.c.raise = 0.0,
            _ => {}
        }
    }
    /// Second pass: everything else. `false`: the value is not valid here and nothing changed (for shorthands parts may have).
    pub fn apply(&mut self, n: Name, t: &[Tok]) -> bool {
        match n {
            Name::Long(Prop::FontSize | Prop::Color) | Name::Custom(_) | Name::Ignored => true,
            Name::Unknown => false,
            Name::Long(p) => {
                if let Some(ok) = self.keyword(p, t) { return ok }
                let env = self.env;
                let mut c = Cur::new(t, &env);
                self.long(p, &mut c).is_some() && c.done()
            }
            Name::Short(s) => {
                if let [Tok::Ident("inherit" | "initial" | "unset" | "revert")] = t {
                    for p in longhands(s) { self.keyword(*p, t); }
                    if matches!(s, Short::Transition) { let m = Motion::default(); let own = self.motion(); (own.targets, own.durations, own.delays) = (m.targets, m.durations, m.delays) }
                    if matches!(s, Short::Animation) { self.motion().names = vec![None] }
                    if matches!(s, Short::ListStyle) { self.x.list_type = if matches!(t, [Tok::Ident("initial")]) { 1 } else { self.parent_x.list_type } }
                    return true;
                }
                let env = self.env;
                let mut c = Cur::new(t, &env);
                self.short(s, &mut c).is_some() && c.done()
            }
        }
    }
    /// A declaration whose `var()` made it invalid: the property is unset.
    pub fn invalid(&mut self, n: Name) {
        match n { Name::Long(p) => self.unset(p), Name::Short(s) => for p in longhands(s) { self.unset(*p) }, _ => {} }
    }

    fn size(&self, c: &mut Cur, none: bool) -> Option<Len> {
        if let Some(k) = c.peek_ident() {
            let v = match k {
                "auto" if !none => Len::Auto, "none" if none => Len::Auto,
                "min-content" => Len::MinContent, "max-content" => Len::MaxContent, "fit-content" => Len::FitContent,
                "-webkit-fill-available" | "stretch" => Len::Pct(1.0), "content" => Len::Auto,
                _ => return None,
            };
            c.i += 1;
            return Some(v);
        }
        c.len()
    }
    fn auto(&self, c: &mut Cur) -> Option<Len> { if c.is("auto") { Some(Len::Auto) } else { c.len() } }
    fn line_width(&self, c: &mut Cur) -> Option<f32> {
        match c.peek_ident() { Some("thin") => { c.i += 1; Some(1.0) } Some("medium") => { c.i += 1; Some(3.0) } Some("thick") => { c.i += 1; Some(5.0) } _ => c.px().filter(|v| *v >= 0.0) }
    }

    fn long(&mut self, p: Prop, c: &mut Cur) -> Option<()> {
        use Prop as K;
        macro_rules! set { ($($f:tt)+) => { |s: &mut Self, v| s.c.$($f)+ = v } }
        match p {
            K::Display => {
                self.list_item = false;
                self.c.display = match c.ident()? {
                    "none" => Display::None, "block" | "flow-root" | "table" => Display::Block, "inline" => Display::Inline, "inline-block" => Display::InlineBlock,
                    "flex" => Display::Flex, "inline-flex" => Display::InlineFlex, "grid" => Display::Grid, "inline-grid" => Display::InlineGrid,
                    "contents" => Display::Contents, "-webkit-box" => Display::WebkitBox, "list-item" => { self.list_item = true; Display::Block }
                    _ => return None,
                }
            }
            K::Position => self.c.position = match c.ident()? { "static" => Position::Static, "relative" => Position::Relative, "absolute" => Position::Absolute, "fixed" => Position::Fixed, "sticky" => Position::Sticky, _ => return None },
            K::Top => set!(inset.top)(self, self.auto(c)?), K::Right => set!(inset.right)(self, self.auto(c)?), K::Bottom => set!(inset.bottom)(self, self.auto(c)?), K::Left => set!(inset.left)(self, self.auto(c)?),
            K::Width => self.c.width = self.size(c, false)?, K::Height => self.c.height = self.size(c, false)?,
            K::MinWidth => self.c.min_width = self.size(c, false)?, K::MinHeight => self.c.min_height = self.size(c, false)?,
            K::MaxWidth => self.c.max_width = self.size(c, true)?, K::MaxHeight => self.c.max_height = self.size(c, true)?,
            K::AspectRatio => {
                let auto = c.is("auto");
                self.c.aspect_ratio = if auto && c.done() { None } else { let w = c.num()?; let h = if c.eat(&Tok::Slash) { c.num()? } else { 1.0 }; c.is("auto"); (w > 0.0 && h > 0.0).then_some((w / h) as f32) }
            }
            K::BoxSizing => self.c.box_sizing = match c.ident()? { "border-box" => BoxSizing::Border, "content-box" => BoxSizing::Content, _ => return None },
            K::MarginTop => self.c.margin.top = self.auto(c)?, K::MarginRight => self.c.margin.right = self.auto(c)?, K::MarginBottom => self.c.margin.bottom = self.auto(c)?, K::MarginLeft => self.c.margin.left = self.auto(c)?,
            K::PaddingTop => self.c.padding.top = c.len()?, K::PaddingRight => self.c.padding.right = c.len()?, K::PaddingBottom => self.c.padding.bottom = c.len()?, K::PaddingLeft => self.c.padding.left = c.len()?,
            K::BorderTopWidth => self.bw.top = self.line_width(c)?, K::BorderRightWidth => self.bw.right = self.line_width(c)?, K::BorderBottomWidth => self.bw.bottom = self.line_width(c)?, K::BorderLeftWidth => self.bw.left = self.line_width(c)?,
            K::BorderTopStyle => self.c.border_style.top = line_style(c)?, K::BorderRightStyle => self.c.border_style.right = line_style(c)?, K::BorderBottomStyle => self.c.border_style.bottom = line_style(c)?, K::BorderLeftStyle => self.c.border_style.left = line_style(c)?,
            K::BorderTopColor => self.c.border_color.top = c.color()?, K::BorderRightColor => self.c.border_color.right = c.color()?, K::BorderBottomColor => self.c.border_color.bottom = c.color()?, K::BorderLeftColor => self.c.border_color.left = c.color()?,
            K::BorderTopLeftRadius => { self.c.radius[0] = c.len()?; c.len(); } K::BorderTopRightRadius => { self.c.radius[1] = c.len()?; c.len(); }
            K::BorderBottomRightRadius => { self.c.radius[2] = c.len()?; c.len(); } K::BorderBottomLeftRadius => { self.c.radius[3] = c.len()?; c.len(); }
            K::OverflowX => self.c.overflow_x = overflow(c)?, K::OverflowY => self.c.overflow_y = overflow(c)?,
            K::ZIndex => self.c.z_index = if c.is("auto") { None } else { Some(c.num()? as i32) },
            K::FlexDirection => self.c.flex_direction = match c.ident()? { "row" => FlexDirection::Row, "column" => FlexDirection::Column, "row-reverse" => FlexDirection::RowReverse, "column-reverse" => FlexDirection::ColumnReverse, _ => return None },
            K::FlexWrap => self.c.flex_wrap = match c.ident()? { "nowrap" => FlexWrap::NoWrap, "wrap" => FlexWrap::Wrap, "wrap-reverse" => FlexWrap::WrapReverse, _ => return None },
            K::FlexGrow => self.c.flex_grow = c.num()?.max(0.0) as f32, K::FlexShrink => self.c.flex_shrink = c.num()?.max(0.0) as f32, K::FlexBasis => self.c.flex_basis = self.size(c, false)?,
            K::Order => self.c.order = c.num()? as i32,
            K::AlignItems => self.c.align_items = align(c)?, K::AlignSelf => self.c.align_self = align(c)?, K::AlignContent => self.c.align_content = align(c)?,
            K::JustifyContent => self.c.justify_content = align(c)?, K::JustifyItems => self.c.justify_items = align(c)?, K::JustifySelf => self.c.justify_self = align(c)?,
            K::RowGap => self.c.row_gap = gap(c)?, K::ColumnGap => self.c.column_gap = gap(c)?,
            K::GridTemplateColumns => self.c.grid_columns = if c.is("none") { vec![] } else { tracks(c)? }, K::GridTemplateRows => self.c.grid_rows = if c.is("none") { vec![] } else { tracks(c)? },
            K::GridAutoRows => { let v = tracks(c)?; self.c.grid_auto_rows = if v == [Track::Len(Len::Auto)] { vec![] } else { v } }
            K::GridAutoFlow => { let v = match c.ident()? { "row" => false, "column" => true, _ => return None }; self.c.grid_auto_column = v }
            K::GridColumn => self.c.grid_column = grid_lines(c)?, K::GridRow => self.c.grid_row = grid_lines(c)?,
            K::FontFamily => self.c.family = family(c)?,
            K::FontSize | K::Color => {}
            K::FontWeight => self.c.font_weight = weight(c, self.parent.font_weight)?,
            K::FontStyle => self.c.italic = match c.ident()? { "normal" => false, "italic" | "oblique" => true, _ => return None },
            K::FontVariantNumeric => self.c.tabular_nums = match c.ident()? { "normal" => false, "tabular-nums" => true, _ => return None },
            K::LineHeight => self.x.line_height = line_height(c)?,
            K::LetterSpacing => self.c.letter_spacing = if c.is("normal") { 0.0 } else { c.px()? },
            K::TextAlign => self.c.text_align = match c.ident()? { "start" => TextAlign::Start, "end" => TextAlign::End, "left" => TextAlign::Left, "right" => TextAlign::Right, "center" | "-webkit-center" => TextAlign::Center, "justify" => TextAlign::Justify, _ => return None },
            K::TextTransform => self.c.text_transform = match c.ident()? { "none" => 0, "uppercase" => 1, "lowercase" => 2, "capitalize" => 3, _ => return None },
            K::WhiteSpace => self.c.white_space = match c.ident()? { "normal" => WhiteSpace::Normal, "nowrap" => WhiteSpace::NoWrap, "pre" => WhiteSpace::Pre, "pre-wrap" | "break-spaces" => WhiteSpace::PreWrap, "pre-line" => WhiteSpace::PreLine, _ => return None },
            K::BreakAnywhere | K::Raise | K::LineThrough | K::ListMarker => return None,
            // The two properties share `break_word` and `break_anywhere`; `word-break: break-word` means `overflow-wrap: anywhere`.
            K::BreakWord => { let v = match c.ident()? { "normal" => (false, false), "break-word" => (true, false), "anywhere" => (false, true), _ => return None }; (self.c.break_word, self.c.break_anywhere) = v; }
            K::BreakAll => match c.ident()? { "normal" | "keep-all" => self.c.break_all = false, "break-all" => self.c.break_all = true, "break-word" => self.c.break_anywhere = true, _ => return None },
            K::TextOverflow => self.c.ellipsis = match c.ident()? { "clip" => false, "ellipsis" => true, _ => return None },
            K::LineClamp => self.c.line_clamp = if c.is("none") { None } else { Some(c.num()?.max(1.0) as u32) },
            K::VerticalAlign => {
                let mut raise = 0.0;
                let v = if let Some(k) = c.ident() {
                    match k { "baseline" => VAlign::Baseline, "middle" => VAlign::Middle, "top" => VAlign::Top, "bottom" => VAlign::Bottom, "text-top" => VAlign::TextTop, "text-bottom" => VAlign::TextBottom, "sub" => VAlign::Sub, "super" => VAlign::Super, _ => return None }
                } else { raise = c.px()?; VAlign::Baseline };
                (self.c.vertical_align, self.c.raise) = (v, raise)
            }
            K::TextDecorationLine => return self.short(Short::TextDecoration, c),
            K::UnderlineOffset => self.c.underline_offset = if c.is("auto") { None } else { Some(c.px()?) },
            K::Visibility => self.c.visibility = match c.ident()? { "visible" => Visibility::Visible, "hidden" | "collapse" => Visibility::Hidden, _ => return None },
            K::Opacity => self.c.opacity = c.frac()?.clamp(0.0, 1.0) as f32,
            K::BackgroundColor => self.c.bg_color = c.color()?,
            K::BackgroundImage => { let mut v = vec![]; loop { v.push(if c.is("none") { None } else { Some(image(c)?) }); if !c.comma() { break } } self.bg.0 = v }
            K::BoxShadow => self.c.shadows = c.shadows(false)?, K::TextShadow => self.c.text_shadows = c.shadows(true)?,
            K::OutlineWidth => self.ow = self.line_width(c)?, K::OutlineStyle => self.c.outline.1 = line_style(c)?, K::OutlineColor => self.c.outline.2 = c.color()?, K::OutlineOffset => self.c.outline.3 = c.px()?,
            K::Transform => self.c.transform = c.transform()?, K::TransformOrigin => self.c.transform_origin = c.position()?,
            K::Perspective => self.c.perspective = if c.is("none") { None } else { Some(c.px()?) }, K::PerspectiveOrigin => self.c.perspective_origin = c.position()?,
            K::TransformStyle => self.c.preserve_3d = match c.ident()? { "flat" => false, "preserve-3d" => true, _ => return None },
            K::BackfaceVisibility => self.c.backface_hidden = match c.ident()? { "visible" => false, "hidden" => true, _ => return None },
            K::Filter => self.c.filter = c.filters()?, K::BackdropFilter => self.c.backdrop = c.filters()?,
            K::ClipPath => self.c.clip = clip_path(c)?,
            K::MaskImage => self.c.mask = if c.is("none") { None } else { Some(c.gradient()?) },
            K::ObjectFit => self.c.object_fit = match c.ident()? { "fill" => ObjectFit::Fill, "contain" => ObjectFit::Contain, "cover" => ObjectFit::Cover, "none" => ObjectFit::None, "scale-down" => ObjectFit::ScaleDown, _ => return None },
            K::ObjectPosition => self.c.object_position = c.position()?,
            K::Isolation => self.c.isolate = match c.ident()? { "auto" => false, "isolate" => true, _ => return None },
            K::WillChange => {
                let (mut on, mut still) = (false, true);
                loop {
                    let k = c.ident()?;
                    on |= matches!(k, "transform" | "opacity" | "filter" | "backdrop-filter" | "perspective" | "clip-path" | "mask-image");
                    still &= k == "opacity";
                    if !c.comma() { break }
                }
                (self.c.will_change, self.c.still) = (on, still)
            }
            K::Contain => { let mut on = false; while let Some(k) = c.ident() { on |= match k { "none" | "style" | "size" | "inline-size" => false, "layout" | "paint" | "content" | "strict" => true, _ => return None } } self.c.contain = on }
            K::ContainerType => self.c.container = match c.ident()? { "normal" => false, "inline-size" => true, _ => return None },
            K::Content => self.c.content = if c.is("none") || c.is("normal") { Content::None } else {
                let mut s = String::new();
                while let Some(Tok::Str(t)) = c.peek() { s.push_str(t); c.i += 1 }
                if c.i == 0 { return None }
                Content::Text(s.into())
            },
            K::Appearance => self.c.appearance_none = match c.ident()? { "none" => true, "auto" | "textfield" | "button" => false, _ => return None },
            K::Fill => self.c.fill = svg_paint(c)?, K::Stroke => self.c.stroke = svg_paint(c)?,
            K::StrokeWidth => self.c.stroke_width = c.px().or_else(|| c.num().map(|v| v as f32))?,
            K::StrokeLinecap => self.c.stroke_cap = match c.ident()? { "butt" => 0, "round" => 1, "square" => 2, _ => return None },
            K::StrokeLinejoin => self.c.stroke_join = match c.ident()? { "miter" => 0, "round" => 1, "bevel" => 2, _ => return None },
            K::StrokeDasharray => self.c.stroke_dash = if c.is("none") { vec![] } else { let mut v = vec![]; while !c.done() { v.push(c.px().or_else(|| c.num().map(|v| v as f32))?); c.comma(); } v },
            K::StrokeDashoffset => self.c.stroke_dash_offset = c.px().or_else(|| c.num().map(|v| v as f32))?,
            K::FillRule => self.c.fill_rule_evenodd = match c.ident()? { "nonzero" => false, "evenodd" => true, _ => return None },
            K::PointerEvents => self.c.pointer_events = match c.ident()? { "auto" | "all" | "visiblePainted" => true, "none" => false, _ => return None },
            K::Cursor => { while let Some(Tok::Url(_)) = c.peek() { c.i += 1; while c.num().is_some() {} c.comma(); } let k = c.ident()?; self.c.cursor = CURSORS.iter().position(|x| *x == k)? as u8 }
            K::TouchAction => {
                let mut v = 0;
                while let Some(k) = c.ident() { v |= match k { "auto" | "manipulation" => 7, "none" => 0, "pan-x" | "pan-left" | "pan-right" => 1, "pan-y" | "pan-up" | "pan-down" => 2, "pinch-zoom" => 4, _ => return None } }
                self.c.touch_action = v
            }
            K::UserSelect => self.c.user_select = match c.ident()? { "none" => false, "auto" | "text" | "all" => true, _ => return None },
            K::OverscrollBehavior => { let a = overscroll(c)?; let b = if c.done() { a } else { overscroll(c)? }; self.c.overscroll_contain = (a, b) }
            K::ScrollSnapType => self.c.scroll_snap = match c.ident()? { "none" => 0, "x" | "inline" => if c.is("mandatory") { 2 } else { c.is("proximity"); 1 }, "y" | "block" => if c.is("mandatory") { 4 } else { c.is("proximity"); 3 }, _ => return None },
            K::ScrollSnapAlign => { let v = match c.ident()? { "none" => 0, "start" => 1, "center" => 2, "end" => 3, _ => return None }; c.ident(); self.c.scroll_snap_align = v }
        }
        Some(())
    }

    fn four<T: Copy>(c: &mut Cur, mut f: impl FnMut(&mut Cur) -> Option<T>) -> Option<Sides<T>> {
        let top = f(c)?;
        let right = if c.done() { top } else { f(c)? };
        let bottom = if c.done() { top } else { f(c)? };
        let left = if c.done() { right } else { f(c)? };
        Some(Sides { top, right, bottom, left })
    }
    fn pair(&mut self, c: &mut Cur, at: impl Fn(&mut Computed) -> LenSides<'_>, inline: bool, auto: bool) -> Option<()> {
        let one = |c: &mut Cur| if auto { self.auto(c) } else { c.len() };
        let a = one(c)?;
        let b = if c.done() { a } else { one(c)? };
        let (t, r, bo, l) = at(&mut self.c);
        if inline { (*l, *r) = (a, b) } else { (*t, *bo) = (a, b) }
        Some(())
    }
    fn line(&self, c: &mut Cur) -> Option<(f32, BorderStyle, Rgba)> {
        let (mut w, mut s, mut k) = (3.0, BorderStyle::None, self.c.color);
        let start = c.i;
        while !c.done() {
            if let Some(v) = c.attempt(line_style) { s = v }
            else if let Some(v) = self.line_width(c) { w = v }
            else if let Some(v) = c.color() { k = v }
            else { return None }
        }
        (c.i > start).then_some((w, s, k))
    }

    fn short(&mut self, s: Short, c: &mut Cur) -> Option<()> {
        use Short as K;
        fn margin(c: &mut Computed) -> LenSides<'_> { let m = &mut c.margin; (&mut m.top, &mut m.right, &mut m.bottom, &mut m.left) }
        fn padding(c: &mut Computed) -> LenSides<'_> { let m = &mut c.padding; (&mut m.top, &mut m.right, &mut m.bottom, &mut m.left) }
        match s {
            K::Margin => self.c.margin = Self::four(c, |c| self.auto(c))?,
            K::MarginInline => self.pair(c, margin, true, true)?, K::MarginBlock => self.pair(c, margin, false, true)?,
            K::Padding => self.c.padding = Self::four(c, |c| c.len())?,
            K::PaddingInline => self.pair(c, padding, true, false)?, K::PaddingBlock => self.pair(c, padding, false, false)?,
            K::Inset => self.c.inset = Self::four(c, |c| self.auto(c))?,
            K::Border => { let (w, s, k) = self.line(c)?; self.bw = Sides::all(w); self.c.border_style = Sides::all(s); self.c.border_color = Sides::all(k) }
            K::BorderTop => { let v = self.line(c)?; (self.bw.top, self.c.border_style.top, self.c.border_color.top) = v }
            K::BorderRight => { let v = self.line(c)?; (self.bw.right, self.c.border_style.right, self.c.border_color.right) = v }
            K::BorderBottom => { let v = self.line(c)?; (self.bw.bottom, self.c.border_style.bottom, self.c.border_color.bottom) = v }
            K::BorderLeft => { let v = self.line(c)?; (self.bw.left, self.c.border_style.left, self.c.border_color.left) = v }
            K::BorderWidth => self.bw = Self::four(c, |c| self.line_width(c))?,
            K::BorderStyle => self.c.border_style = Self::four(c, line_style)?,
            K::BorderColor => self.c.border_color = Self::four(c, |c| c.color())?,
            K::BorderRadius => {
                let mut v = vec![c.len()?];
                while v.len() < 4 { match c.len() { Some(l) => v.push(l), None => break } }
                if c.eat(&Tok::Slash) { while c.len().is_some() {} }
                let g = |i: usize| v.get(i).copied();
                self.c.radius = [v[0], g(1).unwrap_or(v[0]), g(2).unwrap_or(v[0]), g(3).or(g(1)).unwrap_or(v[0])];
            }
            K::Outline => {
                // `outline: auto` draws the platform ring; a solid one is the nearest.
                let auto = c.t.iter().any(|t| matches!(t, Tok::Ident("auto")));
                if auto { (self.ow, self.c.outline.1) = (1.0, BorderStyle::Solid); c.i = c.t.len(); return Some(()) }
                let (w, s, k) = self.line(c)?;
                self.ow = w; self.c.outline.1 = s; self.c.outline.2 = k
            }
            K::Background => {
                let (mut img, mut pos, mut size, mut rep, mut color) = (vec![], vec![], vec![], vec![], Rgba::TRANSPARENT);
                loop {
                    let (mut i, mut p, mut z, mut r) = (None, (Len::ZERO, Len::ZERO), BgSize::Auto, (true, true));
                    while !c.done() && c.peek() != Some(&Tok::Comma) {
                        if c.is("none") { continue }
                        if let Some(v) = c.attempt(image) { i = Some(v) }
                        else if let Some(v) = c.attempt(repeat) { r = v }
                        else if let Some(k) = c.peek_ident().filter(|k| matches!(*k, "scroll" | "fixed" | "local" | "border-box" | "padding-box" | "content-box")) { if k == "padding-box" || k == "content-box" || k == "fixed" { return None } c.i += 1 }
                        else if let Some(v) = c.attempt(|c| c.position()) { p = v; if c.eat(&Tok::Slash) { z = bg_size(c)? } }
                        else { color = c.color()? }
                    }
                    img.push(i); pos.push(p); size.push(z); rep.push(r);
                    if !c.comma() { break }
                }
                self.bg = (img, pos, size, rep);
                self.c.bg_color = color;
            }
            K::BackgroundPosition => { let mut v = vec![]; loop { v.push(c.position()?); if !c.comma() { break } } self.bg.1 = v }
            K::BackgroundSize => { let mut v = vec![]; loop { v.push(bg_size(c)?); if !c.comma() { break } } self.bg.2 = v }
            K::BackgroundRepeat => { let mut v = vec![]; loop { v.push(repeat(c)?); if !c.comma() { break } } self.bg.3 = v }
            K::Font => {
                let f = font(c, self.parent.font_size)?;
                self.c.family = f.family;
                self.c.font_weight = f.weight.map_or(Some(400), |w| weight(&mut Cur::new(&[w], &self.env), self.parent.font_weight))?;
                self.c.italic = f.italic;
                self.c.tabular_nums = false;
                self.x.line_height = f.line;
            }
            K::Flex => {
                if c.is("none") { (self.c.flex_grow, self.c.flex_shrink, self.c.flex_basis) = (0.0, 0.0, Len::Auto); return Some(()) }
                if c.is("auto") { (self.c.flex_grow, self.c.flex_shrink, self.c.flex_basis) = (1.0, 1.0, Len::Auto); return Some(()) }
                let (mut nums, mut basis) = (vec![], None);
                while !c.done() {
                    // A unitless number is a factor before it is a basis (`flex: 0 0 0` is not used).
                    if nums.len() < 2 { if let Some(n) = c.num() { nums.push(n as f32); continue } }
                    if basis.is_some() { return None }
                    basis = Some(self.size(c, false)?);
                }
                self.c.flex_grow = nums.first().copied().unwrap_or(1.0);
                self.c.flex_shrink = nums.get(1).copied().unwrap_or(1.0);
                self.c.flex_basis = basis.unwrap_or(Len::Pct(0.0));
            }
            K::FlexFlow => while !c.done() { if c.attempt(|c| self.long(Prop::FlexDirection, c)).is_none() { self.long(Prop::FlexWrap, c)? } },
            K::Gap => { let a = gap(c)?; self.c.row_gap = a; self.c.column_gap = if c.done() { a } else { gap(c)? } }
            K::Overflow => { let a = overflow(c)?; self.c.overflow_x = a; self.c.overflow_y = if c.done() { a } else { overflow(c)? } }
            K::OverscrollX => self.c.overscroll_contain.0 = overscroll(c)?, K::OverscrollY => self.c.overscroll_contain.1 = overscroll(c)?,
            K::PlaceItems => { let a = align(c)?; self.c.align_items = a; self.c.justify_items = if c.done() { a } else { align(c)? } }
            K::PlaceContent => { let a = align(c)?; self.c.align_content = a; self.c.justify_content = if c.done() { a } else { align(c)? } }
            K::PlaceSelf => { let a = align(c)?; self.c.align_self = a; self.c.justify_self = if c.done() { a } else { align(c)? } }
            K::TextDecoration => {
                (self.c.underline, self.c.line_through) = (false, false);
                while let Some(k) = c.ident() { match k { "none" | "solid" | "auto" => {} "underline" => self.c.underline = true, "line-through" => self.c.line_through = true, _ => return None } }
            }
            K::ListStyle => while let Some(k) = c.ident() { match k { "none" => self.x.list_type = 0, "disc" => self.x.list_type = 1, "decimal" => self.x.list_type = 2, "inside" | "outside" => {} _ => return None } },
            K::GridColumnStart => self.c.grid_column.0 = grid_line(c)?, K::GridColumnEnd => self.c.grid_column.1 = grid_line(c)?, K::GridRowStart => self.c.grid_row.0 = grid_line(c)?, K::GridRowEnd => self.c.grid_row.1 = grid_line(c)?,
            K::GridArea => {
                let mut l = [GridLine::Auto; 4];
                for (i, x) in l.iter_mut().enumerate() { if i > 0 && !c.eat(&Tok::Slash) { break } *x = grid_line(c)? }
                (self.c.grid_row, self.c.grid_column) = ((l[0], l[2]), (l[1], l[3]))
            }
            // Only `rect(0 0 0 0)`, which hides a box visually.
            K::Clip => { if c.is("auto") { self.c.clip = Clip::None } else { let Some(Tok::Func("rect")) = c.next() else { return None }; let mut a = c.args(); while !a.done() { if a.px()? != 0.0 { return None } a.comma(); } self.c.clip = Clip::Inset(Sides { top: Len::ZERO, right: Len::Pct(1.0), bottom: Len::Pct(1.0), left: Len::ZERO }, 0.0) } }
            K::Transition => {
                let m = self.motion();
                (m.targets, m.durations, m.delays, m.easings) = (vec![], vec![], vec![], vec![]);
                loop {
                    let (mut target, mut times, mut ease) = (Target::All, vec![], Easing::EASE);
                    while !c.done() && c.peek() != Some(&Tok::Comma) {
                        if let Some(v) = c.ms() { times.push(v) } else if let Some(e) = c.easing() { ease = e }
                        else { target = transition_target(c.ident()?) }
                    }
                    m.targets.push(target); m.durations.push(times.first().copied().unwrap_or(0.0).max(0.0)); m.delays.push(times.get(1).copied().unwrap_or(0.0)); m.easings.push(ease);
                    if !c.comma() { break }
                }
            }
            K::TransitionProperty => self.motion().targets = list(c, |c| c.ident().map(transition_target))?,
            K::TransitionDuration => self.motion().durations = list(c, |c| c.ms())?, K::TransitionDelay => self.motion().delays = list(c, |c| c.ms())?, K::TransitionTiming => self.motion().easings = list(c, |c| c.easing())?,
            K::Animation => {
                let mut m = Motion { names: vec![], a_durations: vec![], a_delays: vec![], a_easings: vec![], counts: vec![], directions: vec![], fills: vec![], paused: vec![], ..self.motion().clone() };
                loop {
                    let (mut name, mut times, mut ease, mut count, mut dir, mut fill, mut paused) = (None, vec![], Easing::EASE, 1.0, Direction::Normal, Fill::None, false);
                    let mut named = false;
                    while !c.done() && c.peek() != Some(&Tok::Comma) {
                        if let Some(v) = c.ms() { times.push(v) } else if let Some(e) = c.easing() { ease = e } else if let Some(n) = c.num() { count = n }
                        else {
                            let k = c.ident()?;
                            match k {
                                "infinite" => count = f64::INFINITY, "paused" => paused = true, "running" => {}
                                "forwards" => fill = Fill::Forwards, "backwards" => fill = Fill::Backwards, "both" => fill = Fill::Both,
                                "normal" => {} "reverse" => dir = Direction::Reverse, "alternate" => dir = Direction::Alternate, "alternate-reverse" => dir = Direction::AlternateReverse,
                                "none" => {}
                                _ if !named => { named = true; name = Some(Atom::new(k)) }
                                _ => return None,
                            }
                        }
                    }
                    m.names.push(name); m.a_durations.push(times.first().copied().unwrap_or(0.0)); m.a_delays.push(times.get(1).copied().unwrap_or(0.0)); m.a_easings.push(ease);
                    m.counts.push(count); m.directions.push(dir); m.fills.push(fill); m.paused.push(paused);
                    if !c.comma() { break }
                }
                self.motion = Some(m);
            }
            K::AnimationName => self.motion().names = list(c, |c| c.ident().map(|k| (k != "none").then(|| Atom::new(k))))?,
            K::AnimationDuration => self.motion().a_durations = list(c, |c| c.ms())?, K::AnimationDelay => self.motion().a_delays = list(c, |c| c.ms())?, K::AnimationTiming => self.motion().a_easings = list(c, |c| c.easing())?,
            K::AnimationIteration => self.motion().counts = list(c, |c| if c.is("infinite") { Some(f64::INFINITY) } else { c.num() })?,
            K::AnimationDirection => self.motion().directions = list(c, |c| Some(match c.ident()? { "normal" => Direction::Normal, "reverse" => Direction::Reverse, "alternate" => Direction::Alternate, "alternate-reverse" => Direction::AlternateReverse, _ => return None }))?,
            K::AnimationFill => self.motion().fills = list(c, |c| Some(match c.ident()? { "none" => Fill::None, "forwards" => Fill::Forwards, "backwards" => Fill::Backwards, "both" => Fill::Both, _ => return None }))?,
            K::AnimationPlay => self.motion().paused = list(c, |c| Some(match c.ident()? { "running" => false, "paused" => true, _ => return None }))?,
            K::ScrollPaddingTop => self.x.scroll_padding.0 = if c.is("auto") { 0.0 } else { c.px()? }, K::ScrollPaddingBottom => self.x.scroll_padding.1 = if c.is("auto") { 0.0 } else { c.px()? },
            // Line clamping lays out a vertical box; the horizontal one is not used.
            K::BoxOrient => { if c.ident()? != "vertical" { return None } }
            K::All => return None,
        }
        Some(())
    }

    /// Computed-value fixups that need the whole style. `blockify`: a flex or grid item (or the root).
    pub fn finish(mut self, blockify: bool, root: bool) -> (Computed, Extra, bool) {
        let c = &mut self.c;
        if blockify || root || matches!(c.position, Position::Absolute | Position::Fixed) {
            c.display = match c.display { Display::Inline | Display::InlineBlock => Display::Block, Display::InlineFlex => Display::Flex, Display::InlineGrid => Display::Grid, d => d };
        }
        let vis = |o: Overflow| matches!(o, Overflow::Visible | Overflow::Clip);
        if vis(c.overflow_x) != vis(c.overflow_y) {
            let fix = |o: Overflow| match o { Overflow::Visible => Overflow::Auto, Overflow::Clip => Overflow::Hidden, o => o };
            (c.overflow_x, c.overflow_y) = (fix(c.overflow_x), fix(c.overflow_y));
        }
        let dpr = self.env.dpr as f32;
        let snap = |w: f32, s: BorderStyle| if s == BorderStyle::None || w <= 0.0 { 0.0 } else { (w * dpr + 1e-3).floor().max(1.0) / dpr };
        c.border = Sides { top: snap(self.bw.top, c.border_style.top), right: snap(self.bw.right, c.border_style.right), bottom: snap(self.bw.bottom, c.border_style.bottom), left: snap(self.bw.left, c.border_style.left) };
        c.outline.0 = snap(self.ow, c.outline.1);
        c.line_height = match self.x.line_height { LineHeight::Normal => None, LineHeight::Px(v) => Some(v), LineHeight::Times(k) => Some(k * c.font_size) };
        c.list_marker = self.list_item && self.x.list_type != 0;
        let (img, pos, size, rep) = self.bg;
        c.bg = img.into_iter().enumerate().filter_map(|(i, im)| Some(BgLayer {
            image: im?,
            pos: if pos.is_empty() { (Len::ZERO, Len::ZERO) } else { pos[i % pos.len()] },
            size: if size.is_empty() { BgSize::Auto } else { size[i % size.len()] },
            repeat: if rep.is_empty() { (true, true) } else { rep[i % rep.len()] },
        })).collect();
        self.x.motion = self.motion.filter(|m| *m != Motion::default()).map(Rc::new);
        (self.c, self.x, self.inherits || self.bg_inherit)
    }
}

pub const CURSORS: [&str; 20] = ["auto", "default", "pointer", "text", "crosshair", "grab", "grabbing", "not-allowed", "ew-resize", "ns-resize", "nesw-resize", "nwse-resize", "move", "none", "wait", "help", "col-resize", "row-resize", "progress", "zoom-in"];

fn list<T>(c: &mut Cur, mut f: impl FnMut(&mut Cur) -> Option<T>) -> Option<Vec<T>> { let mut v = vec![f(c)?]; while c.comma() { v.push(f(c)?) } Some(v) }
fn transition_target(k: &'static str) -> Target {
    if k == "all" { return Target::All }
    match name(k) { Name::Long(p) => Target::Prop(p), Name::Short(s) => Target::Group(s), Name::Custom(a) => Target::Custom(a), _ => Target::Other }
}
fn line_style(c: &mut Cur) -> Option<BorderStyle> { c.attempt(|c| Some(match c.ident()? { "none" | "hidden" => BorderStyle::None, "solid" | "auto" | "outset" | "inset" => BorderStyle::Solid, "dashed" => BorderStyle::Dashed, "dotted" => BorderStyle::Dotted, _ => return None })) }
fn overflow(c: &mut Cur) -> Option<Overflow> { Some(match c.ident()? { "visible" => Overflow::Visible, "hidden" => Overflow::Hidden, "clip" => Overflow::Clip, "auto" | "overlay" => Overflow::Auto, "scroll" => Overflow::Scroll, _ => return None }) }
fn overscroll(c: &mut Cur) -> Option<bool> { Some(match c.ident()? { "auto" => false, "contain" | "none" => true, _ => return None }) }
fn gap(c: &mut Cur) -> Option<Len> { if c.is("normal") { Some(Len::ZERO) } else { c.len() } }
fn align(c: &mut Cur) -> Option<Align> {
    if c.is("safe") || c.is("unsafe") {}
    Some(match c.ident()? {
        "auto" => Align::Auto, "normal" => Align::Normal, "start" | "self-start" | "left" => Align::Start, "end" | "self-end" | "right" => Align::End, "flex-start" | "flow-start" => Align::FlexStart, "flex-end" | "flow-end" => Align::FlexEnd,
        "center" => Align::Center, "stretch" => Align::Stretch, "baseline" => Align::Baseline, "space-between" => Align::SpaceBetween, "space-around" => Align::SpaceAround, "space-evenly" => Align::SpaceEvenly, _ => return None,
    })
}
fn track(c: &mut Cur) -> Option<Track> {
    match c.peek()? {
        Tok::Dim(v, Unit::Fr) => { c.i += 1; Some(Track::Fr(*v as f32)) }
        Tok::Ident(k) => { let l = match *k { "auto" => Len::Auto, "min-content" => Len::MinContent, "max-content" => Len::MaxContent, _ => return None }; c.i += 1; Some(Track::Len(l)) }
        Tok::Func("minmax") => { c.i += 1; let mut a = c.args(); let lo = track(&mut a)?; if !a.comma() { return None } let hi = track(&mut a)?; a.done().then(|| Track::MinMax(Box::new(lo), Box::new(hi))) }
        Tok::Func("fit-content") => { c.i += 1; c.args(); Some(Track::Len(Len::FitContent)) }
        _ => c.len().map(Track::Len),
    }
}
fn tracks(c: &mut Cur) -> Option<Vec<Track>> {
    let mut out = vec![];
    while !c.done() {
        if let Some(Tok::Func("repeat")) = c.peek() {
            c.i += 1;
            let mut a = c.args();
            let n = if a.is("auto-fill") { Repeat::AutoFill } else if a.is("auto-fit") { Repeat::AutoFit } else { Repeat::Count(a.num()? as u16) };
            if !a.comma() { return None }
            out.push(Track::Repeat(n, tracks(&mut a)?));
        } else { out.push(track(c)?) }
    }
    (!out.is_empty()).then_some(out)
}
fn grid_line(c: &mut Cur) -> Option<GridLine> { if c.is("auto") { Some(GridLine::Auto) } else if c.is("span") { Some(GridLine::Span(c.num()? as u16)) } else { Some(GridLine::Line(c.num()? as i16)) } }
fn grid_lines(c: &mut Cur) -> Option<(GridLine, GridLine)> { let a = grid_line(c)?; Some((a, if c.eat(&Tok::Slash) { grid_line(c)? } else { GridLine::Auto })) }
fn repeat(c: &mut Cur) -> Option<(bool, bool)> {
    Some(match c.ident()? {
        "repeat-x" => (true, false), "repeat-y" => (false, true),
        a @ ("repeat" | "no-repeat") => { let a = a == "repeat"; (a, if c.is("repeat") { true } else if c.is("no-repeat") { false } else { a }) }
        _ => return None,
    })
}
fn bg_size(c: &mut Cur) -> Option<BgSize> {
    if c.is("cover") { return Some(BgSize::Cover) }
    if c.is("contain") { return Some(BgSize::Contain) }
    let one = |c: &mut Cur| if c.is("auto") { Some(Len::Auto) } else { c.len() };
    let a = one(c)?;
    let b = one(c).unwrap_or(Len::Auto);
    Some(if a == Len::Auto && b == Len::Auto { BgSize::Auto } else { BgSize::Size(a, b) })
}
fn svg_paint(c: &mut Cur) -> Option<Option<Rgba>> { if c.is("none") { Some(None) } else { c.color().map(Some) } }
fn clip_path(c: &mut Cur) -> Option<Clip> {
    if c.is("none") { return Some(Clip::None) }
    match c.next()? {
        Tok::Func("polygon") => {
            let mut a = c.args();
            let mut v = vec![];
            loop { v.push((a.len()?, a.len()?)); if !a.comma() { break } }
            a.done().then_some(Clip::Polygon(v))
        }
        Tok::Func("inset") => {
            let mut a = c.args();
            let mut v = vec![a.len()?];
            while let Some(l) = a.len() { v.push(l) }
            let r = if a.is("round") { a.px()? } else { 0.0 };
            let g = |i: usize| v.get(i).copied();
            a.done().then(|| Clip::Inset(Sides { top: v[0], right: g(1).unwrap_or(v[0]), bottom: g(2).unwrap_or(v[0]), left: g(3).or(g(1)).unwrap_or(v[0]) }, r))
        }
        _ => None,
    }
}
/// The first family of the list that exists here; generic families are the platform's.
fn family(c: &mut Cur) -> Option<Family> {
    let mut found = None;
    loop {
        let mut s = String::new();
        if let Some(Tok::Str(t)) = c.peek() { s = t.to_string(); c.i += 1 } else { while let Some(k) = c.ident() { if !s.is_empty() { s.push(' ') } s.push_str(k) } }
        if s.is_empty() { return None }
        if found.is_none() {
            found = match s.to_ascii_lowercase().as_str() {
                "comfortaa" => Some(Family::Comfortaa), "dm sans" => Some(Family::DmSans), "monospace" | "ui-monospace" => Some(Family::Mono),
                "system-ui" | "sans-serif" | "serif" | "cursive" | "ui-sans-serif" => Some(Family::System), _ => None,
            }
        }
        if !c.comma() { return Some(found.unwrap_or(Family::System)) }
    }
}
fn font_size(c: &mut Cur, parent: f32) -> Option<f32> {
    if let Some(k) = c.peek_ident() {
        let v = match k { "xx-small" => 9.0, "x-small" => 10.0, "small" => 13.0, "medium" => 16.0, "large" => 18.0, "x-large" => 24.0, "xx-large" => 32.0, "smaller" => parent / 1.2, "larger" => parent * 1.2, _ => return None };
        c.i += 1;
        return Some(v);
    }
    c.len()?.resolve(parent).filter(|v| *v >= 0.0)
}
fn weight(c: &mut Cur, parent: u16) -> Option<u16> {
    Some(match c.peek()? {
        Tok::Ident(k) => {
            let v = match *k {
                "normal" => 400, "bold" => 700,
                "bolder" => if parent < 350 { 400 } else if parent < 550 { 700 } else { 900.max(parent) },
                "lighter" => if parent < 100 { parent } else if parent < 550 { 100 } else if parent < 750 { 400 } else { 700 },
                _ => return None,
            };
            c.i += 1;
            v
        }
        _ => c.num().filter(|v| (1.0..=1000.0).contains(v))? as u16,
    })
}
fn line_height(c: &mut Cur) -> Option<LineHeight> {
    if c.is("normal") { return Some(LineHeight::Normal) }
    if let Some(v) = c.num() { return Some(LineHeight::Times(v as f32)) }
    c.len()?.resolve(c.env.em as f32).map(LineHeight::Px)
}
struct Font { italic: bool, weight: Option<Tok>, size: f32, line: LineHeight, family: Family }
fn font(c: &mut Cur, parent: f32) -> Option<Font> {
    let (mut italic, mut w) = (false, None);
    loop {
        match c.peek()? {
            Tok::Ident("normal") => c.i += 1,
            Tok::Ident("italic" | "oblique") => { italic = true; c.i += 1 }
            t @ (Tok::Ident("bold" | "bolder" | "lighter") | Tok::Num(_)) => { w = Some(t.clone()); c.i += 1 }
            _ => break,
        }
    }
    let size = font_size(c, parent)?;
    let line = if c.eat(&Tok::Slash) { line_height(c)? } else { LineHeight::Normal };
    Some(Font { italic, weight: w, size, line, family: family(c)? })
}

/// The longhands a shorthand resets.
pub fn longhands(s: Short) -> &'static [Prop] {
    use Prop::*;
    match s {
        Short::Margin => &[MarginTop, MarginRight, MarginBottom, MarginLeft], Short::MarginInline => &[MarginLeft, MarginRight], Short::MarginBlock => &[MarginTop, MarginBottom],
        Short::Padding => &[PaddingTop, PaddingRight, PaddingBottom, PaddingLeft], Short::PaddingInline => &[PaddingLeft, PaddingRight], Short::PaddingBlock => &[PaddingTop, PaddingBottom],
        Short::Inset => &[Top, Right, Bottom, Left],
        Short::Border => &[BorderTopWidth, BorderRightWidth, BorderBottomWidth, BorderLeftWidth, BorderTopStyle, BorderRightStyle, BorderBottomStyle, BorderLeftStyle, BorderTopColor, BorderRightColor, BorderBottomColor, BorderLeftColor],
        Short::BorderTop => &[BorderTopWidth, BorderTopStyle, BorderTopColor], Short::BorderRight => &[BorderRightWidth, BorderRightStyle, BorderRightColor],
        Short::BorderBottom => &[BorderBottomWidth, BorderBottomStyle, BorderBottomColor], Short::BorderLeft => &[BorderLeftWidth, BorderLeftStyle, BorderLeftColor],
        Short::BorderWidth => &[BorderTopWidth, BorderRightWidth, BorderBottomWidth, BorderLeftWidth], Short::BorderStyle => &[BorderTopStyle, BorderRightStyle, BorderBottomStyle, BorderLeftStyle],
        Short::BorderColor => &[BorderTopColor, BorderRightColor, BorderBottomColor, BorderLeftColor],
        Short::BorderRadius => &[BorderTopLeftRadius, BorderTopRightRadius, BorderBottomRightRadius, BorderBottomLeftRadius],
        Short::Outline => &[OutlineWidth, OutlineStyle, OutlineColor], Short::Background => &[BackgroundImage, BackgroundColor],
        // Position, size and repeat live in the layers of `background-image`.
        Short::BackgroundPosition | Short::BackgroundSize | Short::BackgroundRepeat => &[],
        Short::Font => &[FontFamily, FontWeight, FontStyle, FontVariantNumeric, LineHeight], Short::Flex => &[FlexGrow, FlexShrink, FlexBasis], Short::FlexFlow => &[FlexDirection, FlexWrap],
        Short::Gap => &[RowGap, ColumnGap], Short::Overflow => &[OverflowX, OverflowY], Short::OverscrollX | Short::OverscrollY => &[OverscrollBehavior],
        Short::PlaceItems => &[AlignItems, JustifyItems], Short::PlaceContent => &[AlignContent, JustifyContent], Short::PlaceSelf => &[AlignSelf, JustifySelf], Short::TextDecoration => &[TextDecorationLine, LineThrough],
        Short::GridColumnStart | Short::GridColumnEnd => &[GridColumn], Short::GridRowStart | Short::GridRowEnd => &[GridRow], Short::GridArea => &[GridRow, GridColumn], Short::Clip => &[ClipPath],
        _ => &[],
    }
}
