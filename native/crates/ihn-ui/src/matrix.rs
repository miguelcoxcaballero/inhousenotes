//! 4×4 matrices (column-major, like CSS `matrix3d`) and the matrix of a computed `transform`.
use crate::computed::{Computed, Len, Xf};

pub type M4 = [f32; 16];
pub const IDENTITY: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

/// `a · b`: `b` is applied first.
pub fn mul(a: &M4, b: &M4) -> M4 {
    let mut r = [0.0; 16];
    for c in 0..4 { for l in 0..4 { r[c * 4 + l] = (0..4).map(|k| a[k * 4 + l] * b[c * 4 + k]).sum() } }
    r
}
pub fn translate(x: f32, y: f32, z: f32) -> M4 { let mut m = IDENTITY; m[12] = x; m[13] = y; m[14] = z; m }
pub fn scale(x: f32, y: f32) -> M4 { let mut m = IDENTITY; m[0] = x; m[5] = y; m }
pub fn affine(v: &[f32; 6]) -> M4 { let mut m = IDENTITY; (m[0], m[1], m[4], m[5], m[12], m[13]) = (v[0], v[1], v[2], v[3], v[4], v[5]); m }
/// `perspective(d)`.
pub fn perspective(d: f32) -> M4 { let mut m = IDENTITY; if d > 0.0 { m[11] = -1.0 / d } m }
/// Rotation of `deg` degrees about an axis: 0 x, 1 y, 2 z.
pub fn rotate(axis: u8, deg: f32) -> M4 {
    let (s, c) = (deg as f64).to_radians().sin_cos();
    let (s, c) = (s as f32, c as f32);
    let mut m = IDENTITY;
    match axis {
        0 => (m[5], m[6], m[9], m[10]) = (c, s, -s, c),
        1 => (m[0], m[2], m[8], m[10]) = (c, -s, s, c),
        _ => (m[0], m[1], m[4], m[5]) = (c, s, -s, c),
    }
    m
}
/// Drops the z output and input: what a flat (`transform-style: flat`) box does with its content.
pub fn flatten(m: &M4) -> M4 { let mut r = *m; for i in [2, 6, 8, 9, 11, 14] { r[i] = 0.0 } r[10] = 1.0; (r[3], r[7], r[15]) = (m[3], m[7], m[15]); r }
/// Maps a point of the z = 0 plane.
pub fn map(m: &M4, x: f32, y: f32) -> (f32, f32) {
    let w = m[3] * x + m[7] * y + m[15];
    let w = if w.abs() < 1e-6 { 1e-6 } else { w };
    ((m[0] * x + m[4] * y + m[12]) / w, (m[1] * x + m[5] * y + m[13]) / w)
}
/// The point of the z = 0 plane that `m` maps to `x`, `y` (`None`: edge-on).
pub fn unmap(m: &M4, x: f32, y: f32) -> Option<(f32, f32)> {
    let (a, b, c) = (m[0] - x * m[3], m[4] - x * m[7], x * m[15] - m[12]);
    let (d, e, f) = (m[1] - y * m[3], m[5] - y * m[7], y * m[15] - m[13]);
    let det = a * e - b * d;
    (det.abs() > 1e-9).then(|| ((c * e - b * f) / det, (a * f - c * d) / det))
}

fn px(l: Len, r: f32) -> f32 { l.resolve(r).unwrap_or(0.0) }
/// The matrix of one transform function for a `w`×`h` border box.
pub fn function(x: &Xf, w: f32, h: f32) -> M4 {
    match x {
        Xf::Translate(a, b, z) => translate(px(*a, w), px(*b, h), *z),
        Xf::Scale(a, b) => scale(*a, *b),
        Xf::RotateX(d) => rotate(0, *d),
        Xf::RotateY(d) => rotate(1, *d),
        Xf::RotateZ(d) => rotate(2, *d),
        Xf::Skew(a, b) => affine(&[1.0, b.to_radians().tan(), a.to_radians().tan(), 1.0, 0.0, 0.0]),
        Xf::Matrix(v) => affine(v),
        Xf::Matrix3d(v) => **v,
        Xf::Perspective(d) => perspective(*d),
    }
}
pub fn list(xs: &[Xf], w: f32, h: f32) -> M4 { xs.iter().fold(IDENTITY, |m, x| mul(&m, &function(x, w, h))) }
/// The element's own matrix about its border-box origin: `transform` around `transform-origin`. `None`: no transform.
pub fn of(c: &Computed, w: f32, h: f32) -> Option<M4> {
    if c.transform.is_empty() { return None }
    let (ox, oy) = (px(c.transform_origin.0, w), px(c.transform_origin.1, h));
    Some(mul(&mul(&translate(ox, oy, 0.0), &list(&c.transform, w, h)), &translate(-ox, -oy, 0.0)))
}
/// The matrix `perspective` applies to the children of a box, about `perspective-origin`.
pub fn perspective_of(c: &Computed, w: f32, h: f32) -> Option<M4> {
    let d = c.perspective?;
    let (ox, oy) = (px(c.perspective_origin.0, w), px(c.perspective_origin.1, h));
    Some(mul(&mul(&translate(ox, oy, 0.0), &perspective(d)), &translate(-ox, -oy, 0.0)))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn map_and_unmap_are_inverse() {
        let c = Computed { transform: vec![Xf::Translate(Len::Pct(-0.5), Len::Px(8.0), 0.0), Xf::RotateY(30.0), Xf::Scale(1.2, 0.8)], ..Default::default() };
        let m = mul(&perspective(900.0), &of(&c, 100.0, 50.0).unwrap());
        let p = map(&m, 12.0, 34.0);
        let q = unmap(&m, p.0, p.1).unwrap();
        assert!((q.0 - 12.0).abs() < 1e-2 && (q.1 - 34.0).abs() < 1e-2, "{q:?}");
    }
    #[test]
    fn rotation_turns_clockwise_on_screen() {
        let (x, y) = map(&rotate(2, 90.0), 1.0, 0.0);
        assert!(x.abs() < 1e-6 && (y - 1.0).abs() < 1e-6);
    }
}
