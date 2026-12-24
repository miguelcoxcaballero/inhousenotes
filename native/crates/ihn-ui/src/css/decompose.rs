//! Interpolation of 4×4 matrices as CSS Transforms 2 defines it (decompose, slerp, recompose).
use crate::matrix::M4;

struct D { t: [f64; 3], s: [f64; 3], k: [f64; 3], p: [f64; 4], q: [f64; 4] }

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn len(a: [f64; 3]) -> f64 { dot(a, a).sqrt() }
fn comb(a: [f64; 3], b: [f64; 3], k: f64) -> [f64; 3] { [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k] }
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }

fn decompose(m: &M4) -> Option<D> {
    let w = m[15] as f64;
    if w == 0.0 { return None }
    let m: [f64; 16] = std::array::from_fn(|i| m[i] as f64 / w);
    // The matrices here have either no perspective or a plain `perspective()` row: solve for it with the inverse
    // transpose of the affine part, which for the last row (x, y, z, w) is row · A⁻¹.
    let rows = [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]];
    let det = dot(rows[0], cross(rows[1], rows[2]));
    if det.abs() < 1e-12 { return None }
    let r = [m[3], m[7], m[11]];
    let inv = [cross(rows[1], rows[2]), cross(rows[2], rows[0]), cross(rows[0], rows[1])];
    let p3: [f64; 3] = std::array::from_fn(|i| (inv[0][i] * r[0] + inv[1][i] * r[1] + inv[2][i] * r[2]) / det);
    let t = [m[12], m[13], m[14]];
    let p = [p3[0], p3[1], p3[2], 1.0 - dot(p3, t)];
    let mut row = rows;
    let mut s = [0.0; 3];
    let mut k = [0.0; 3];
    s[0] = len(row[0]);
    row[0] = row[0].map(|v| v / s[0]);
    k[0] = dot(row[0], row[1]);
    row[1] = comb(row[1], row[0], -k[0]);
    s[1] = len(row[1]);
    row[1] = row[1].map(|v| v / s[1]);
    k[0] /= s[1];
    k[1] = dot(row[0], row[2]);
    row[2] = comb(row[2], row[0], -k[1]);
    k[2] = dot(row[1], row[2]);
    row[2] = comb(row[2], row[1], -k[2]);
    s[2] = len(row[2]);
    row[2] = row[2].map(|v| v / s[2]);
    k[1] /= s[2];
    k[2] /= s[2];
    if dot(row[0], cross(row[1], row[2])) < 0.0 { for i in 0..3 { s[i] = -s[i]; row[i] = row[i].map(|v| -v) } }
    let q = [
        0.5 * (1.0 + row[0][0] - row[1][1] - row[2][2]).max(0.0).sqrt(),
        0.5 * (1.0 - row[0][0] + row[1][1] - row[2][2]).max(0.0).sqrt(),
        0.5 * (1.0 - row[0][0] - row[1][1] + row[2][2]).max(0.0).sqrt(),
        0.5 * (1.0 + row[0][0] + row[1][1] + row[2][2]).max(0.0).sqrt(),
    ];
    let q = [if row[2][1] > row[1][2] { -q[0] } else { q[0] }, if row[0][2] > row[2][0] { -q[1] } else { q[1] }, if row[1][0] > row[0][1] { -q[2] } else { q[2] }, q[3]];
    Some(D { t, s, k, p, q })
}

pub fn mix(a: &M4, b: &M4, t: f64) -> Option<M4> {
    let (a, b) = (decompose(a)?, decompose(b)?);
    let l = |x: f64, y: f64| x + (y - x) * t;
    let v3 = |x: [f64; 3], y: [f64; 3]| [l(x[0], y[0]), l(x[1], y[1]), l(x[2], y[2])];
    let (tr, s, k) = (v3(a.t, b.t), v3(a.s, b.s), v3(a.k, b.k));
    let p: [f64; 4] = std::array::from_fn(|i| l(a.p[i], b.p[i]));
    let mut d: f64 = (0..4).map(|i| a.q[i] * b.q[i]).sum();
    let mut bq = b.q;
    if d < 0.0 { bq = bq.map(|v| -v); d = -d }
    let q: [f64; 4] = if d > 0.999999 { std::array::from_fn(|i| l(a.q[i], bq[i])) } else {
        let th = d.min(1.0).acos();
        let w = (t * th).sin() / (1.0 - d * d).sqrt();
        std::array::from_fn(|i| a.q[i] * ((t * th).cos() - d * w) + bq[i] * w)
    };
    let [x, y, z, w] = q;
    // Rows of the rotation in the column-major layout.
    let r = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w)],
        [2.0 * (x * y - z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + x * w)],
        [2.0 * (x * z + y * w), 2.0 * (y * z - x * w), 1.0 - 2.0 * (x * x + y * y)],
    ];
    let c0 = r[0].map(|v| v * s[0]);
    let c1 = comb(r[1], r[0], k[0]).map(|v| v * s[1]);
    let c2 = comb(comb(r[2], r[1], k[2]), r[0], k[1]).map(|v| v * s[2]);
    let mut m = [0.0f64; 16];
    for i in 0..3 { m[i] = c0[i]; m[4 + i] = c1[i]; m[8 + i] = c2[i]; m[12 + i] = tr[i]; }
    let pr = [p[0], p[1], p[2]];
    m[3] = dot(c0, pr);
    m[7] = dot(c1, pr);
    m[11] = dot(c2, pr);
    m[15] = dot(tr, pr) + p[3];
    Some(m.map(|v| v as f32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matrix::*;
    fn near(a: &M4, b: &M4) { for i in 0..16 { assert!((a[i] - b[i]).abs() < 1e-3, "{a:?}\n{b:?}") } }
    #[test]
    fn end_points_and_middle() {
        let a = mul(&translate(10.0, 20.0, 0.0), &rotate(1, -12.0));
        let b = mul(&translate(30.0, 0.0, 0.0), &rotate(1, -100.0));
        near(&mix(&a, &b, 0.0).unwrap(), &a);
        near(&mix(&a, &b, 1.0).unwrap(), &b);
        near(&mix(&a, &b, 0.5).unwrap(), &mul(&translate(20.0, 10.0, 0.0), &rotate(1, -56.0)));
        let p = mul(&perspective(900.0), &rotate(1, 30.0));
        near(&mix(&p, &p, 0.3).unwrap(), &p);
        let k = mul(&affine(&[1.0, 0.2, 0.4, 1.5, 3.0, 4.0]), &rotate(0, 20.0));
        near(&mix(&k, &k, 0.7).unwrap(), &k);
    }
}
