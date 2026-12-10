// Measure tool maths: distance between two picks, the angle at a vertex
// between three picks, and the angle between two directions (face normals).
import type { Vec3 } from "./math";

export const distance = (a: Vec3, b: Vec3): number => Math.hypot(b[0] - a[0], b[1] - a[1], b[2] - a[2]);

/** Angle between two directions in degrees (0 if either is zero). */
export function angleBetween(u: Vec3, v: Vec3): number {
  const lu = Math.hypot(...u);
  const lv = Math.hypot(...v);
  if (!lu || !lv) return 0;
  const c = (u[0] * v[0] + u[1] * v[1] + u[2] * v[2]) / (lu * lv);
  return (Math.acos(Math.max(-1, Math.min(1, c))) * 180) / Math.PI;
}

/** Angle a–vertex–b in degrees. */
export function angleAt(a: Vec3, vertex: Vec3, b: Vec3): number {
  return angleBetween([a[0] - vertex[0], a[1] - vertex[1], a[2] - vertex[2]], [b[0] - vertex[0], b[1] - vertex[1], b[2] - vertex[2]]);
}
