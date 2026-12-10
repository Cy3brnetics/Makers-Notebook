// Snapping maths for the design workspace: grid, angle steps, standing a
// part on a face, and the nearest edge.
import type { Box3, Vec3 } from "./math";
import { applyDir, axisAngle, composeTRS, cross, dot, eulerFromMatrix, normalize } from "./math";

const clean = (x: number) => (Math.abs(x) < 1e-12 ? 0 : x);

export function snapGrid(p: Vec3, step: number): Vec3 {
  if (!(step > 0)) return [...p];
  return p.map((x) => clean(Math.round(x / step) * step)) as Vec3;
}

export function snapValue(x: number, step: number): number {
  return step > 0 ? clean(Math.round(x / step) * step) : x;
}

export function snapAngle(deg: number, step: number): number {
  return step > 0 ? clean(Math.round(deg / step) * step) : deg;
}

/** Euler angles (OpenSCAD order) that turn the part's +Z onto `normal`. */
export function rotationForNormal(normal: Vec3): Vec3 {
  const n = normalize(normal);
  const z: Vec3 = [0, 0, 1];
  const c = dot(z, n);
  if (c > 1 - 1e-9) return [0, 0, 0];
  if (c < -1 + 1e-9) return [180, 0, 0];
  const axis = cross(z, n);
  const deg = (Math.acos(Math.max(-1, Math.min(1, c))) * 180) / Math.PI;
  return eulerFromMatrix(axisAngle(axis, deg)).map(clean) as Vec3;
}

/**
 * Where a dropped part goes: standing on the face (its +Z along the face
 * normal) with the centre of its bottom face on the hit point.
 */
export function dropOnFace(hit: Vec3, normal: Vec3, bounds: Box3 | null): { position: Vec3; rotation: Vec3 } {
  const rotation = rotationForNormal(normal);
  const anchor: Vec3 = bounds ? [(bounds.min[0] + bounds.max[0]) / 2, (bounds.min[1] + bounds.max[1]) / 2, bounds.min[2]] : [0, 0, 0];
  const r = applyDir(composeTRS([0, 0, 0], rotation, [1, 1, 1]), anchor);
  return { position: [clean(hit[0] - r[0]), clean(hit[1] - r[1]), clean(hit[2] - r[2])], rotation };
}

export function closestOnSegment(p: Vec3, a: Vec3, b: Vec3): Vec3 {
  const ab: Vec3 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
  const len2 = dot(ab, ab);
  const t = len2 ? Math.max(0, Math.min(1, ((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1] + (p[2] - a[2]) * ab[2]) / len2)) : 0;
  return [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t];
}

/** The nearest point on any edge (6 numbers each) within `threshold`, or null. */
export function snapToEdges(p: Vec3, edges: ArrayLike<number>[], threshold: number): { point: Vec3; edge: number } | null {
  let best: { point: Vec3; edge: number } | null = null;
  let bestD = threshold;
  edges.forEach((e, i) => {
    const q = closestOnSegment(p, [e[0], e[1], e[2]], [e[3], e[4], e[5]]);
    const d = Math.hypot(q[0] - p[0], q[1] - p[1], q[2] - p[2]);
    if (d <= bestD) {
      bestD = d;
      best = { point: q, edge: i };
    }
  });
  return best;
}
