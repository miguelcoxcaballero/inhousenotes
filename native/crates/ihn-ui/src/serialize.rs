//! Resolved values as text: what `getComputedStyle` answers for the properties `ihn-app` and the platform code read.
use crate::computed::{BoxSizing, Display, Len, Position, Rgba, Visibility};
use crate::css::value::parts;
use crate::hit;
use crate::matrix;
use crate::style::Styled;
use crate::tree::Geom;

/// Numbers with at most six significant digits, as Chromium prints them.
pub fn num(v: f64) -> String {
    let v = if v == 0.0 || v.abs() < 1e-7 { 0.0 } else { v };
    let digits = if v == 0.0 { 0 } else { (5 - v.abs().log10().floor() as i32).clamp(0, 12) as usize };
    let s = format!("{v:.digits$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}
fn px(v: f32) -> String { format!("{}px", num(v as f64)) }
fn len(l: Len, auto: &str) -> String {
    match l {
        Len::Auto => auto.into(), Len::Px(v) => px(v), Len::Pct(p) => format!("{}%", num(p as f64 * 100.0)), Len::MinContent => "min-content".into(), Len::MaxContent => "max-content".into(), Len::FitContent => "fit-content".into(),
        Len::Calc(c) => { let (a, b) = (c.resolve(0.0), c.resolve(1.0) - c.resolve(0.0)); format!("calc({}% {} {})", num(b as f64 * 100.0), if a < 0.0 { "-" } else { "+" }, px(a.abs())) }
    }
}
pub fn color(c: Rgba) -> String {
    let p = parts(c);
    if c.alpha() == 255 { format!("rgb({}, {}, {})", p[0], p[1], p[2]) } else {
        // Two decimals when they are enough to give the byte back.
        let a = c.alpha() as f64;
        let two = (a / 255.0 * 100.0).round() / 100.0;
        format!("rgba({}, {}, {}, {})", p[0], p[1], p[2], num(if (two * 255.0).round() == a { two } else { (a / 255.0 * 1000.0).round() / 1000.0 }))
    }
}
/// `matrix(…)` or `matrix3d(…)`.
pub fn transform(m: &matrix::M4) -> String {
    let flat = m[2] == 0.0 && m[3] == 0.0 && m[6] == 0.0 && m[7] == 0.0 && m[8] == 0.0 && m[9] == 0.0 && m[10] == 1.0 && m[11] == 0.0 && m[14] == 0.0 && m[15] == 1.0;
    let join = |v: &[f32]| v.iter().map(|x| num(*x as f64)).collect::<Vec<_>>().join(", ");
    if flat { format!("matrix({})", join(&[m[0], m[1], m[4], m[5], m[12], m[13]])) } else { format!("matrix3d({})", join(m)) }
}
/// The resolved value of `name`; `g`: the box, when there is one. `None`: not answered here.
pub fn property(s: &Styled, name: &str, g: Option<&Geom>, tracks: Option<&(Vec<f32>, Vec<f32>)>) -> Option<String> {
    let c = &*s.c;
    let used = g.map(|g| hit::used_size(c, g));
    let list = |v: &Vec<f32>| v.iter().map(|x| px(*x)).collect::<Vec<_>>().join(" ");
    Some(match name {
        "display" => match c.display { Display::None => "none", Display::Block => "block", Display::Inline => "inline", Display::InlineBlock => "inline-block", Display::Flex => "flex", Display::InlineFlex => "inline-flex", Display::Grid => "grid", Display::InlineGrid => "inline-grid", Display::Contents => "contents", Display::WebkitBox => "-webkit-box" }.into(),
        "position" => match c.position { Position::Static => "static", Position::Relative => "relative", Position::Absolute => "absolute", Position::Fixed => "fixed", Position::Sticky => "sticky" }.into(),
        "visibility" => if c.visibility == Visibility::Visible { "visible" } else { "hidden" }.into(),
        "pointer-events" => if c.pointer_events { "auto" } else { "none" }.into(),
        "box-sizing" => if c.box_sizing == BoxSizing::Border { "border-box" } else { "content-box" }.into(),
        "opacity" => num(c.opacity as f64), "z-index" => c.z_index.map_or("auto".into(), |z| z.to_string()),
        "width" => match used { Some(u) if c.display != Display::Inline => px(u.0), _ => len(c.width, "auto") },
        "height" => match used { Some(u) if c.display != Display::Inline => px(u.1), _ => len(c.height, "auto") },
        "max-width" => len(c.max_width, "none"), "max-height" => len(c.max_height, "none"), "min-width" => len(c.min_width, "auto"), "min-height" => len(c.min_height, "auto"),
        "row-gap" => len(c.row_gap, "normal"), "column-gap" => len(c.column_gap, "normal"),
        "padding-top" => g.map_or_else(|| len(c.padding.top, "0px"), |g| px(g.padding.top)), "padding-right" => g.map_or_else(|| len(c.padding.right, "0px"), |g| px(g.padding.right)),
        "padding-bottom" => g.map_or_else(|| len(c.padding.bottom, "0px"), |g| px(g.padding.bottom)), "padding-left" => g.map_or_else(|| len(c.padding.left, "0px"), |g| px(g.padding.left)),
        "margin-top" => len(c.margin.top, "auto"), "margin-right" => len(c.margin.right, "auto"), "margin-bottom" => len(c.margin.bottom, "auto"), "margin-left" => len(c.margin.left, "auto"),
        "border-top-width" => px(c.border.top), "border-right-width" => px(c.border.right), "border-bottom-width" => px(c.border.bottom), "border-left-width" => px(c.border.left),
        "top" => len(c.inset.top, "auto"), "right" => len(c.inset.right, "auto"), "bottom" => len(c.inset.bottom, "auto"), "left" => len(c.inset.left, "auto"),
        "color" => color(c.color), "background-color" => color(c.bg_color), "fill" => c.fill.map_or("none".into(), color), "stroke" => c.stroke.map_or("none".into(), color),
        "font-size" => px(c.font_size), "font-weight" => c.font_weight.to_string(), "line-height" => c.line_height.map_or("normal".into(), px),
        "transform" => match matrix_of(s, g) { Some(m) => transform(&m), None => "none".into() },
        "grid-template-columns" => tracks.map_or("none".into(), |t| list(&t.0)), "grid-template-rows" => tracks.map_or("none".into(), |t| list(&t.1)),
        _ => return None,
    })
}
fn matrix_of(s: &Styled, g: Option<&Geom>) -> Option<matrix::M4> {
    if s.c.transform.is_empty() { return None }
    let (w, h) = g.map_or((0.0, 0.0), |g| (g.w, g.h));
    Some(matrix::list(&s.c.transform, w, h))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_like_chromium() {
        assert_eq!([num(0.1), num(12.0), num(1.0 / 3.0), num(123.456789), num(-0.00000001), num(100000.5)], ["0.1", "12", "0.333333", "123.457", "0", "100000"].map(String::from));
        assert_eq!(color(Rgba(0xff010203)), "rgb(1, 2, 3)");
        assert_eq!(color(Rgba(0x80010203)), "rgba(1, 2, 3, 0.5)");
        assert_eq!(transform(&matrix::translate(4.0, -2.5, 0.0)), "matrix(1, 0, 0, 1, 4, -2.5)");
        assert!(transform(&matrix::rotate(1, 30.0)).starts_with("matrix3d(0.866025, 0, -0.5, 0"));
    }
}
