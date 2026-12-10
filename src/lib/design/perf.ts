// Real-time rendering helpers for the design viewport (30 fps minimum):
// a fixed-ring frame meter, an adaptive quality controller (pixel ratio,
// then LOD), batch planning (instancing repeated parts, merging static
// ones), a frustum test and allocation-free matrix writers for instancing
// buffers. All pure, so the per-frame maths is benchmarked headless.
import { composeInto } from "./math";

/** Frame times in a fixed ring (no allocation per frame). */
export class FrameMeter {
  private stamps: Float64Array;
  private costs: Float64Array;
  private n = 0;
  private i = 0;
  triangles = 0;
  calls = 0;
  constructor(private size = 60) {
    this.stamps = new Float64Array(size);
    this.costs = new Float64Array(size);
  }
  /** `now`: frame start (ms); `cost`: time spent rendering it (ms). */
  frame(now: number, cost: number): void {
    this.stamps[this.i] = now;
    this.costs[this.i] = cost;
    this.i = (this.i + 1) % this.size;
    if (this.n < this.size) this.n++;
  }
  get count(): number {
    return this.n;
  }
  /** Frames per second over the ring (from frame start stamps). */
  get fps(): number {
    if (this.n < 2) return 0;
    const newest = this.stamps[(this.i - 1 + this.size) % this.size];
    const oldest = this.stamps[(this.i - this.n + this.size) % this.size];
    const span = newest - oldest;
    return span > 0 ? ((this.n - 1) * 1000) / span : 0;
  }
  /** Mean render cost per frame (ms). */
  get ms(): number {
    if (!this.n) return 0;
    let s = 0;
    for (let k = 0; k < this.n; k++) s += this.costs[k];
    return s / this.n;
  }
  /** Worst render cost in the ring (ms). */
  get worst(): number {
    let w = 0;
    for (let k = 0; k < this.n; k++) w = Math.max(w, this.costs[k]);
    return w;
  }
  reset(): void {
    this.n = 0;
    this.i = 0;
  }
}

export interface QualityOpts {
  maxRatio: number;
  /** Frames slower than this count against quality (33 ms = 30 fps). */
  slowMs: number;
  /** Frames faster than this count towards recovering quality. */
  fastMs: number;
  /** Consecutive frames before a step down (step up takes twice as many). */
  window: number;
}

/**
 * Pixel ratio ladder, then a simplified-mesh fallback. Steps down after
 * `window` consecutive slow frames and recovers after `2 * window` fast
 * ones, so it does not oscillate.
 */
export class AdaptiveQuality {
  private ladder: number[];
  private level = 0;
  private slow = 0;
  private fast = 0;
  lod = false;
  constructor(private o: QualityOpts = { maxRatio: 2, slowMs: 33, fastMs: 18, window: 8 }) {
    this.ladder = [o.maxRatio, 1.5, 1, 0.75].filter((r, i, a) => r <= o.maxRatio && a.indexOf(r) === i);
  }
  get ratio(): number {
    return this.ladder[this.level];
  }
  /** Feed one frame time; returns true when the ratio or LOD changed. */
  sample(ms: number): boolean {
    if (ms > this.o.slowMs) {
      this.fast = 0;
      if (++this.slow >= this.o.window) {
        this.slow = 0;
        if (this.level < this.ladder.length - 1) {
          this.level++;
          return true;
        }
        if (!this.lod) {
          this.lod = true;
          return true;
        }
      }
    } else if (ms < this.o.fastMs) {
      this.slow = 0;
      this.fast++;
      if (this.lod && this.fast >= this.o.window) {
        this.fast = 0;
        this.lod = false;
        return true;
      }
      if (!this.lod && this.fast >= this.o.window * 2) {
        this.fast = 0;
        if (this.level > 0) {
          this.level--;
          return true;
        }
      }
    } else {
      this.slow = 0;
      this.fast = 0;
    }
    return false;
  }
  reset(): void {
    this.level = 0;
    this.lod = false;
    this.slow = this.fast = 0;
  }
}

export interface BatchInput {
  id: string;
  /** Mesh cache key: equal keys share geometry. */
  key: string;
  /** Not selected, dragged or animated. */
  static: boolean;
}

export interface BatchPlan {
  instanced: { key: string; ids: string[] }[];
  merged: string[];
  single: string[];
}

/**
 * Parts with the same mesh `minInstances` or more times become one
 * InstancedMesh (moving ones included: only their matrix changes). The rest
 * merge into one static mesh, except the ones that move, which stay single.
 */
export function planBatches(objs: BatchInput[], minInstances = 2): BatchPlan {
  const byKey = new Map<string, string[]>();
  for (const o of objs) byKey.set(o.key, [...(byKey.get(o.key) ?? []), o.id]);
  const instanced: BatchPlan["instanced"] = [];
  const inInst = new Set<string>();
  for (const [key, ids] of byKey) {
    if (ids.length >= minInstances) {
      instanced.push({ key, ids });
      ids.forEach((i) => inInst.add(i));
    }
  }
  const merged: string[] = [];
  const single: string[] = [];
  for (const o of objs) {
    if (inInst.has(o.id)) continue;
    (o.static ? merged : single).push(o.id);
  }
  return { instanced, merged, single };
}

/** Sphere against six planes (nx, ny, nz, d per plane; inside when n·p + d >= 0). */
export function sphereInFrustum(planes: ArrayLike<number>, x: number, y: number, z: number, r: number): boolean {
  for (let p = 0; p < 24; p += 4) {
    if (planes[p] * x + planes[p + 1] * y + planes[p + 2] * z + planes[p + 3] < -r) return false;
  }
  return true;
}

/** Write one part matrix (T·R·S, degrees) into a Float32Array at slot `i`. */
export function writeMatrix(buf: Float32Array, i: number, px: number, py: number, pz: number, rx: number, ry: number, rz: number, sx: number, sy: number, sz: number): void {
  composeInto(buf, i * 16, px, py, pz, rx, ry, rz, sx, sy, sz);
}

/** Write one instance matrix (unit scale) into an instancing buffer at slot `i`. */
export function writeInstance(buf: Float32Array, i: number, px: number, py: number, pz: number, rx: number, ry: number, rz: number): void {
  composeInto(buf, i * 16, px, py, pz, rx, ry, rz, 1, 1, 1);
}
