// Per-part meshes, cached by content hash. Each part renders once through
// the OpenSCAD worker; moving, rotating or animating a part never renders
// again, only changing its source or parameters does.
import type { Box3 } from "./math";
import { lodCell, simplify } from "./simplify";

export interface MeshEntry {
  positions: Float32Array;
  bounds: Box3;
  triangles: number;
  /** A simplified mesh for slow frames (only for dense parts). */
  lod: Float32Array | null;
}

export function soupBounds(p: Float32Array): Box3 | null {
  if (p.length < 3) return null;
  const min: [number, number, number] = [Infinity, Infinity, Infinity];
  const max: [number, number, number] = [-Infinity, -Infinity, -Infinity];
  for (let i = 0; i < p.length; i += 3)
    for (let k = 0; k < 3; k++) {
      const v = p[i + k];
      if (v < min[k]) min[k] = v;
      if (v > max[k]) max[k] = v;
    }
  return { min, max };
}

export function makeEntry(positions: Float32Array): MeshEntry {
  const bounds = soupBounds(positions) ?? { min: [0, 0, 0], max: [0, 0, 0] };
  const triangles = Math.floor(positions.length / 9);
  const diag = Math.hypot(bounds.max[0] - bounds.min[0], bounds.max[1] - bounds.min[1], bounds.max[2] - bounds.min[2]);
  const cell = lodCell(diag, triangles);
  return { positions, bounds, triangles, lod: cell > 0 ? simplify(positions, cell) : null };
}

export class MeshCache {
  private done = new Map<string, MeshEntry>();
  private pending = new Map<string, Promise<MeshEntry>>();
  constructor(
    private render: (source: string, key: string) => Promise<Float32Array>,
    private limit = 300,
  ) {}

  get size(): number {
    return this.done.size;
  }

  peek(key: string): MeshEntry | undefined {
    const e = this.done.get(key);
    if (e) {
      // Refresh its place in the LRU order.
      this.done.delete(key);
      this.done.set(key, e);
    }
    return e;
  }

  get(key: string, source: string): Promise<MeshEntry> {
    const hit = this.peek(key);
    if (hit) return Promise.resolve(hit);
    const inflight = this.pending.get(key);
    if (inflight) return inflight;
    const p = this.render(source, key)
      .then((pos) => {
        const e = makeEntry(pos);
        this.done.set(key, e);
        while (this.done.size > this.limit) this.done.delete(this.done.keys().next().value as string);
        return e;
      })
      .finally(() => this.pending.delete(key));
    this.pending.set(key, p);
    return p;
  }
}
