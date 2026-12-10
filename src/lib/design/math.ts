// Small, allocation-light 3D maths for the design workspace. Matrices are
// 16 numbers, column-major (three.js order), so they can be copied straight
// into a Matrix4 or an instancing buffer. Rotations are degrees in OpenSCAD's
// order: rotate([x, y, z]) turns about X first, then Y, then Z, so
// R = Rz * Ry * Rx and a part's matrix is T * R * S.

export type Vec3 = [number, number, number];
export type Mat4 = number[];
export interface Box3 {
  min: Vec3;
  max: Vec3;
}

const D2R = Math.PI / 180;
const R2D = 180 / Math.PI;

/**
 * A number as OpenSCAD source: rounded to 4 decimals, no exponent, no
 * trailing zeros, never "-0". The Rust compiler (mn-design) formats the same
 * way, so both write byte-identical files.
 */
export function num(n: number): string {
  if (!Number.isFinite(n)) return "0";
  const r = (Math.sign(n) * Math.round(Math.abs(n) * 1e4)) / 1e4;
  if (r === 0) return "0";
  return r.toFixed(4).replace(/0+$/, "").replace(/\.$/, "");
}

export function identity(): Mat4 {
  return [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
}

/** Write T * Rz * Ry * Rx * S into `out` at `o` (16 floats). No allocation. */
export function composeInto(out: Mat4 | Float32Array, o: number, px: number, py: number, pz: number, rx: number, ry: number, rz: number, sx: number, sy: number, sz: number): void {
  const a = rx * D2R,
    b = ry * D2R,
    c = rz * D2R;
  const ca = Math.cos(a),
    sa = Math.sin(a),
    cb = Math.cos(b),
    sb = Math.sin(b),
    cc = Math.cos(c),
    sc = Math.sin(c);
  // R = Rz * Ry * Rx (row r, column k as m_rk)
  const m00 = cc * cb,
    m01 = cc * sb * sa - sc * ca,
    m02 = cc * sb * ca + sc * sa;
  const m10 = sc * cb,
    m11 = sc * sb * sa + cc * ca,
    m12 = sc * sb * ca - cc * sa;
  const m20 = -sb,
    m21 = cb * sa,
    m22 = cb * ca;
  out[o] = m00 * sx;
  out[o + 1] = m10 * sx;
  out[o + 2] = m20 * sx;
  out[o + 3] = 0;
  out[o + 4] = m01 * sy;
  out[o + 5] = m11 * sy;
  out[o + 6] = m21 * sy;
  out[o + 7] = 0;
  out[o + 8] = m02 * sz;
  out[o + 9] = m12 * sz;
  out[o + 10] = m22 * sz;
  out[o + 11] = 0;
  out[o + 12] = px;
  out[o + 13] = py;
  out[o + 14] = pz;
  out[o + 15] = 1;
}

export function composeTRS(p: Vec3, r: Vec3, s: Vec3): Mat4 {
  const m = new Array<number>(16);
  composeInto(m, 0, p[0], p[1], p[2], r[0], r[1], r[2], s[0], s[1], s[2]);
  return m;
}

export function multiply(a: Mat4, b: Mat4): Mat4 {
  const out = new Array<number>(16);
  for (let c = 0; c < 4; c++)
    for (let r = 0; r < 4; r++) {
      let s = 0;
      for (let k = 0; k < 4; k++) s += a[k * 4 + r] * b[c * 4 + k];
      out[c * 4 + r] = s;
    }
  return out;
}

export function applyPoint(m: Mat4, v: Vec3): Vec3 {
  const [x, y, z] = v;
  return [m[0] * x + m[4] * y + m[8] * z + m[12], m[1] * x + m[5] * y + m[9] * z + m[13], m[2] * x + m[6] * y + m[10] * z + m[14]];
}

export function applyDir(m: Mat4, v: Vec3): Vec3 {
  const [x, y, z] = v;
  return [m[0] * x + m[4] * y + m[8] * z, m[1] * x + m[5] * y + m[9] * z, m[2] * x + m[6] * y + m[10] * z];
}

export function invert(m: Mat4): Mat4 {
  const [a00, a01, a02, a03, a10, a11, a12, a13, a20, a21, a22, a23, a30, a31, a32, a33] = m;
  const b00 = a00 * a11 - a01 * a10,
    b01 = a00 * a12 - a02 * a10,
    b02 = a00 * a13 - a03 * a10,
    b03 = a01 * a12 - a02 * a11,
    b04 = a01 * a13 - a03 * a11,
    b05 = a02 * a13 - a03 * a12,
    b06 = a20 * a31 - a21 * a30,
    b07 = a20 * a32 - a22 * a30,
    b08 = a20 * a33 - a23 * a30,
    b09 = a21 * a32 - a22 * a31,
    b10 = a21 * a33 - a23 * a31,
    b11 = a22 * a33 - a23 * a32;
  let det = b00 * b11 - b01 * b10 + b02 * b09 + b03 * b08 - b04 * b07 + b05 * b06;
  if (!det) return identity();
  det = 1 / det;
  return [
    (a11 * b11 - a12 * b10 + a13 * b09) * det,
    (a02 * b10 - a01 * b11 - a03 * b09) * det,
    (a31 * b05 - a32 * b04 + a33 * b03) * det,
    (a22 * b04 - a21 * b05 - a23 * b03) * det,
    (a12 * b08 - a10 * b11 - a13 * b07) * det,
    (a00 * b11 - a02 * b08 + a03 * b07) * det,
    (a32 * b02 - a30 * b05 - a33 * b01) * det,
    (a20 * b05 - a22 * b02 + a23 * b01) * det,
    (a10 * b10 - a11 * b08 + a13 * b06) * det,
    (a01 * b08 - a00 * b10 - a03 * b06) * det,
    (a30 * b04 - a31 * b02 + a33 * b00) * det,
    (a21 * b02 - a20 * b04 - a23 * b00) * det,
    (a11 * b07 - a10 * b09 - a12 * b06) * det,
    (a00 * b09 - a01 * b07 + a02 * b06) * det,
    (a31 * b01 - a30 * b03 - a32 * b00) * det,
    (a20 * b03 - a21 * b01 + a22 * b00) * det,
  ];
}

/** Euler angles (degrees, OpenSCAD order) of a pure rotation matrix. */
export function eulerFromMatrix(m: Mat4): Vec3 {
  const m00 = m[0],
    m10 = m[1],
    m20 = m[2],
    m21 = m[6],
    m22 = m[10],
    m01 = m[4],
    m11 = m[5];
  const sy = Math.max(-1, Math.min(1, -m20));
  const ry = Math.asin(sy);
  let rx: number, rz: number;
  if (Math.abs(sy) < 0.999999) {
    rx = Math.atan2(m21, m22);
    rz = Math.atan2(m10, m00);
  } else {
    // Gimbal lock: put everything in Z.
    rx = 0;
    rz = Math.atan2(-m01, m11);
  }
  const clean = (d: number) => {
    const v = d * R2D;
    return Math.abs(v) < 1e-9 ? 0 : v;
  };
  return [clean(rx), clean(ry), clean(rz)];
}

/** Translation, rotation (degrees) and scale of an affine matrix without shear. A mirror goes into scale X. */
export function decompose(m: Mat4): { position: Vec3; rotation: Vec3; scale: Vec3 } {
  let sx = Math.hypot(m[0], m[1], m[2]);
  const sy = Math.hypot(m[4], m[5], m[6]);
  const sz = Math.hypot(m[8], m[9], m[10]);
  const det = m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2]) + m[8] * (m[1] * m[6] - m[5] * m[2]);
  if (det < 0) sx = -sx;
  const r = [m[0] / sx, m[1] / sx, m[2] / sx, 0, m[4] / sy, m[5] / sy, m[6] / sy, 0, m[8] / sz, m[9] / sz, m[10] / sz, 0, 0, 0, 0, 1];
  return { position: [m[12], m[13], m[14]], rotation: eulerFromMatrix(r), scale: [sx, sy, sz] };
}

/** Rotation by `deg` about a (not necessarily unit) axis through the origin. */
export function axisAngle(axis: Vec3, deg: number): Mat4 {
  const len = Math.hypot(...axis) || 1;
  const [x, y, z] = [axis[0] / len, axis[1] / len, axis[2] / len];
  const a = deg * D2R;
  const c = Math.cos(a),
    s = Math.sin(a),
    t = 1 - c;
  return [t * x * x + c, t * x * y + s * z, t * x * z - s * y, 0, t * x * y - s * z, t * y * y + c, t * y * z + s * x, 0, t * x * z + s * y, t * y * z - s * x, t * z * z + c, 0, 0, 0, 0, 1];
}

export function translation(v: Vec3): Mat4 {
  return [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, v[0], v[1], v[2], 1];
}

/** Rotation about an axis through `pivot`. */
export function rotateAboutPivot(pivot: Vec3, axis: Vec3, deg: number): Mat4 {
  return multiply(translation(pivot), multiply(axisAngle(axis, deg), translation([-pivot[0], -pivot[1], -pivot[2]])));
}

/** The axis-aligned box around a box transformed by `m`. */
export function transformBox(m: Mat4, b: Box3): Box3 {
  const min: Vec3 = [Infinity, Infinity, Infinity];
  const max: Vec3 = [-Infinity, -Infinity, -Infinity];
  for (let i = 0; i < 8; i++) {
    const p = applyPoint(m, [i & 1 ? b.max[0] : b.min[0], i & 2 ? b.max[1] : b.min[1], i & 4 ? b.max[2] : b.min[2]]);
    for (let k = 0; k < 3; k++) {
      if (p[k] < min[k]) min[k] = p[k];
      if (p[k] > max[k]) max[k] = p[k];
    }
  }
  return { min, max };
}

export function boxCenter(b: Box3): Vec3 {
  return [(b.min[0] + b.max[0]) / 2, (b.min[1] + b.max[1]) / 2, (b.min[2] + b.max[2]) / 2];
}

export function unionBoxes(boxes: Box3[]): Box3 | null {
  if (!boxes.length) return null;
  const min: Vec3 = [Infinity, Infinity, Infinity];
  const max: Vec3 = [-Infinity, -Infinity, -Infinity];
  for (const b of boxes)
    for (let k = 0; k < 3; k++) {
      min[k] = Math.min(min[k], b.min[k]);
      max[k] = Math.max(max[k], b.max[k]);
    }
  return { min, max };
}

export const sub = (a: Vec3, b: Vec3): Vec3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
export const add = (a: Vec3, b: Vec3): Vec3 => [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
export const scaleV = (a: Vec3, k: number): Vec3 => [a[0] * k, a[1] * k, a[2] * k];
export const dot = (a: Vec3, b: Vec3): number => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
export const cross = (a: Vec3, b: Vec3): Vec3 => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
export const length = (a: Vec3): number => Math.hypot(a[0], a[1], a[2]);
export const normalize = (a: Vec3): Vec3 => {
  const l = length(a) || 1;
  return [a[0] / l, a[1] / l, a[2] / l];
};
