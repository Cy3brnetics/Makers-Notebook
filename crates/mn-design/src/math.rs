//! The same small 3D maths as `src/lib/design/math.ts`: column-major 4×4
//! matrices, OpenSCAD rotation order (X, then Y, then Z: R = Rz·Ry·Rx).

pub type Vec3 = [f64; 3];
pub type Mat4 = [f64; 16];

/// A number as OpenSCAD source: 4 decimals, no exponent, no trailing zeros, never `-0`.
pub fn num(n: f64) -> String {
    if !n.is_finite() {
        return "0".into();
    }
    let r = (n * 1e4).round() / 1e4;
    if r == 0.0 {
        return "0".into();
    }
    let s = format!("{r:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

pub fn identity() -> Mat4 {
    [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.]
}

pub fn compose(p: Vec3, r: Vec3, s: Vec3) -> Mat4 {
    let (a, b, c) = (r[0].to_radians(), r[1].to_radians(), r[2].to_radians());
    let (ca, sa, cb, sb, cc, sc) = (a.cos(), a.sin(), b.cos(), b.sin(), c.cos(), c.sin());
    let (m00, m01, m02) = (cc * cb, cc * sb * sa - sc * ca, cc * sb * ca + sc * sa);
    let (m10, m11, m12) = (sc * cb, sc * sb * sa + cc * ca, sc * sb * ca - cc * sa);
    let (m20, m21, m22) = (-sb, cb * sa, cb * ca);
    [m00 * s[0], m10 * s[0], m20 * s[0], 0., m01 * s[1], m11 * s[1], m21 * s[1], 0., m02 * s[2], m12 * s[2], m22 * s[2], 0., p[0], p[1], p[2], 1.]
}

pub fn multiply(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            out[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    out
}

pub fn apply_point(m: &Mat4, v: Vec3) -> Vec3 {
    [
        m[0] * v[0] + m[4] * v[1] + m[8] * v[2] + m[12],
        m[1] * v[0] + m[5] * v[1] + m[9] * v[2] + m[13],
        m[2] * v[0] + m[6] * v[1] + m[10] * v[2] + m[14],
    ]
}

pub fn apply_dir(m: &Mat4, v: Vec3) -> Vec3 {
    [m[0] * v[0] + m[4] * v[1] + m[8] * v[2], m[1] * v[0] + m[5] * v[1] + m[9] * v[2], m[2] * v[0] + m[6] * v[1] + m[10] * v[2]]
}

pub fn invert(m: &Mat4) -> Mat4 {
    let [a00, a01, a02, a03, a10, a11, a12, a13, a20, a21, a22, a23, a30, a31, a32, a33] = *m;
    let b00 = a00 * a11 - a01 * a10;
    let b01 = a00 * a12 - a02 * a10;
    let b02 = a00 * a13 - a03 * a10;
    let b03 = a01 * a12 - a02 * a11;
    let b04 = a01 * a13 - a03 * a11;
    let b05 = a02 * a13 - a03 * a12;
    let b06 = a20 * a31 - a21 * a30;
    let b07 = a20 * a32 - a22 * a30;
    let b08 = a20 * a33 - a23 * a30;
    let b09 = a21 * a32 - a22 * a31;
    let b10 = a21 * a33 - a23 * a31;
    let b11 = a22 * a33 - a23 * a32;
    let det = b00 * b11 - b01 * b10 + b02 * b09 + b03 * b08 - b04 * b07 + b05 * b06;
    if det == 0.0 {
        return identity();
    }
    let d = 1.0 / det;
    [
        (a11 * b11 - a12 * b10 + a13 * b09) * d,
        (a02 * b10 - a01 * b11 - a03 * b09) * d,
        (a31 * b05 - a32 * b04 + a33 * b03) * d,
        (a22 * b04 - a21 * b05 - a23 * b03) * d,
        (a12 * b08 - a10 * b11 - a13 * b07) * d,
        (a00 * b11 - a02 * b08 + a03 * b07) * d,
        (a32 * b02 - a30 * b05 - a33 * b01) * d,
        (a20 * b05 - a22 * b02 + a23 * b01) * d,
        (a10 * b10 - a11 * b08 + a13 * b06) * d,
        (a01 * b08 - a00 * b10 - a03 * b06) * d,
        (a30 * b04 - a31 * b02 + a33 * b00) * d,
        (a21 * b02 - a20 * b04 - a23 * b00) * d,
        (a11 * b07 - a10 * b09 - a12 * b06) * d,
        (a00 * b09 - a01 * b07 + a02 * b06) * d,
        (a31 * b01 - a30 * b03 - a32 * b00) * d,
        (a20 * b03 - a21 * b01 + a22 * b00) * d,
    ]
}

fn clean(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        0.0
    } else {
        (x * 1e9).round() / 1e9
    }
}

pub fn euler(m: &Mat4) -> Vec3 {
    let sy = (-m[2]).clamp(-1.0, 1.0);
    let ry = sy.asin();
    let (rx, rz) = if sy.abs() < 0.999999 { (m[6].atan2(m[10]), m[1].atan2(m[0])) } else { (0.0, (-m[4]).atan2(m[5])) };
    [clean(rx.to_degrees()), clean(ry.to_degrees()), clean(rz.to_degrees())]
}

/// Position, rotation (degrees) and scale of an affine matrix without shear (a mirror goes into scale X).
pub fn decompose(m: &Mat4) -> (Vec3, Vec3, Vec3) {
    let mut sx = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
    let sy = (m[4] * m[4] + m[5] * m[5] + m[6] * m[6]).sqrt();
    let sz = (m[8] * m[8] + m[9] * m[9] + m[10] * m[10]).sqrt();
    let det = m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2]) + m[8] * (m[1] * m[6] - m[5] * m[2]);
    if det < 0.0 {
        sx = -sx;
    }
    let r = [m[0] / sx, m[1] / sx, m[2] / sx, 0., m[4] / sy, m[5] / sy, m[6] / sy, 0., m[8] / sz, m[9] / sz, m[10] / sz, 0., 0., 0., 0., 1.];
    ([clean(m[12]), clean(m[13]), clean(m[14])], euler(&r), [clean(sx), clean(sy), clean(sz)])
}

pub fn axis_angle(axis: Vec3, deg: f64) -> Mat4 {
    let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let len = if len == 0.0 { 1.0 } else { len };
    let (x, y, z) = (axis[0] / len, axis[1] / len, axis[2] / len);
    let a = deg.to_radians();
    let (c, s) = (a.cos(), a.sin());
    let t = 1.0 - c;
    [t * x * x + c, t * x * y + s * z, t * x * z - s * y, 0., t * x * y - s * z, t * y * y + c, t * y * z + s * x, 0., t * x * z + s * y, t * y * z - s * x, t * z * z + c, 0., 0., 0., 0., 1.]
}

pub fn translation(v: Vec3) -> Mat4 {
    [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., v[0], v[1], v[2], 1.]
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn center(&self) -> Vec3 {
        [(self.min[0] + self.max[0]) / 2.0, (self.min[1] + self.max[1]) / 2.0, (self.min[2] + self.max[2]) / 2.0]
    }
    pub fn union(boxes: &[Aabb]) -> Option<Aabb> {
        let first = boxes.first()?;
        let mut u = *first;
        for b in &boxes[1..] {
            for k in 0..3 {
                u.min[k] = u.min[k].min(b.min[k]);
                u.max[k] = u.max[k].max(b.max[k]);
            }
        }
        Some(u)
    }
}

pub fn transform_box(m: &Mat4, b: &Aabb) -> Aabb {
    let mut out = Aabb { min: [f64::INFINITY; 3], max: [f64::NEG_INFINITY; 3] };
    for i in 0..8 {
        let p = apply_point(m, [if i & 1 != 0 { b.max[0] } else { b.min[0] }, if i & 2 != 0 { b.max[1] } else { b.min[1] }, if i & 4 != 0 { b.max[2] } else { b.min[2] }]);
        for k in 0..3 {
            out.min[k] = out.min[k].min(p[k]);
            out.max[k] = out.max[k].max(p[k]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_match_the_ts_formatter() {
        assert_eq!(num(0.0), "0");
        assert_eq!(num(-0.0), "0");
        assert_eq!(num(1.0), "1");
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(1.0 / 3.0), "0.3333");
        assert_eq!(num(-2.00005), "-2.0001");
        assert_eq!(num(0.00004), "0");
        assert_eq!(num(123456.78), "123456.78");
        assert_eq!(num(f64::NAN), "0");
    }

    #[test]
    fn compose_decompose_round_trip() {
        for r in [[10., 20., 30.], [-45., 60., 170.], [120., -30., -90.]] {
            let m = compose([1., 2., 3.], r, [1., 2., 3.]);
            let (p, rr, s) = decompose(&m);
            let back = compose(p, rr, s);
            for (a, b) in back.iter().zip(m.iter()) {
                assert!((a - b).abs() < 1e-6);
            }
        }
        let p = apply_point(&compose([10., 0., 0.], [0., 0., 90.], [2., 1., 1.]), [1., 0., 0.]);
        assert!((p[0] - 10.).abs() < 1e-9 && (p[1] - 2.).abs() < 1e-9);
        let i = multiply(&m_sample(), &invert(&m_sample()));
        for (a, b) in i.iter().zip(identity().iter()) {
            assert!((a - b).abs() < 1e-9);
        }
    }

    fn m_sample() -> Mat4 {
        compose([5., -2., 7.], [30., 40., 50.], [2., 2., 2.])
    }
}
