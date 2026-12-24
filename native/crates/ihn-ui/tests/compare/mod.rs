//! Comparing computed values with recorded ones.
#![allow(dead_code)]
use ihn_ui::computed::Computed;
use ihn_ui::css::props::Prop;


/// Equal up to what printing with six digits loses.
pub fn close(p: Prop, a: &Computed, b: &Computed) -> bool {
    if p.same(a, b) { return true }
    // Compare the numbers inside the debug text.
    // An offset of 0% and one of 0 are the same.
    let zero = |s: String| if matches!(p, Prop::BackgroundImage | Prop::ObjectPosition | Prop::TransformOrigin | Prop::MarginTop | Prop::MarginRight | Prop::MarginBottom | Prop::MarginLeft) { s.replace("Pct(0.0)", "Px(0.0)") } else { s };
    let (x, y) = (numbers(&zero(whole(p, a))), numbers(&zero(whole(p, b))));
    x.0 == y.0 && x.1.len() == y.1.len() && x.1.iter().zip(&y.1).all(|(a, b)| (a - b).abs() <= 1e-4 * a.abs().max(1.0) + 1e-3)
}
/// The debug text of a style that has only `p` of `c`.
pub fn whole(p: Prop, c: &Computed) -> String { let mut only = Computed::default(); p.copy(c, &mut only); format!("{only:?}") }
pub fn show(p: Prop, c: &Computed) -> String {
    let mut only = Computed::default();
    p.copy(c, &mut only);
    let (a, b) = (format!("{only:?}"), format!("{:?}", Computed::default()));
    // The field that differs from the default.
    let i = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    let i = a[..i].rfind(", ").map_or(i, |x| x + 2);
    let j = a.bytes().rev().zip(b.bytes().rev()).take_while(|(x, y)| x == y).count().min(a.len() - i);
    let e = (a.len() - j + 24).min(a.len());
    let mut e = e; while !a.is_char_boundary(e) { e += 1 }
    a[i..e].to_string()
}
pub fn numbers(s: &str) -> (String, Vec<f64>) {
    let (mut t, mut v, mut cur) = (String::new(), vec![], String::new());
    for c in s.chars().chain([' ']) {
        if c.is_ascii_digit() || c == '.' || (c == '-' && (cur.is_empty() || cur.ends_with('e'))) || (c == 'e' && cur.ends_with(|d: char| d.is_ascii_digit())) { cur.push(c) } else { if !cur.is_empty() { match cur.parse() { Ok(n) => { v.push(n); t.push('#') } Err(_) => t += &cur } cur.clear() } t.push(c) }
    }
    (t, v)
}
