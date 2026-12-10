// LOD meshes by vertex clustering: snap every vertex to a grid cell, use the
// cell's mean position, and drop triangles that collapse. Crude but fast and
// predictable; the viewport swaps these in when frames run over 33 ms.

const OFF = 65536;
const SPAN = 131072;

function cellKey(ix: number, iy: number, iz: number): number {
  const c = (v: number) => Math.max(0, Math.min(SPAN - 1, v + OFF));
  return (c(ix) * SPAN + c(iy)) * SPAN + c(iz);
}

/** Simplify a triangle soup (9 floats per triangle) with cells of `cell` mm. */
export function simplify(pos: Float32Array, cell: number): Float32Array {
  if (!(cell > 0) || pos.length < 9) return pos;
  const inv = 1 / cell;
  const nv = pos.length / 3;
  const keys = new Float64Array(nv);
  const index = new Map<number, number>();
  const sums: number[] = [];
  const counts: number[] = [];
  for (let v = 0; v < nv; v++) {
    const k = cellKey(Math.floor(pos[v * 3] * inv), Math.floor(pos[v * 3 + 1] * inv), Math.floor(pos[v * 3 + 2] * inv));
    keys[v] = k;
    let c = index.get(k);
    if (c === undefined) {
      c = counts.length;
      index.set(k, c);
      counts.push(0);
      sums.push(0, 0, 0);
    }
    counts[c]++;
    sums[c * 3] += pos[v * 3];
    sums[c * 3 + 1] += pos[v * 3 + 1];
    sums[c * 3 + 2] += pos[v * 3 + 2];
  }
  const seen = new Set<string>();
  const out: number[] = [];
  for (let t = 0; t < nv; t += 3) {
    const a = index.get(keys[t])!;
    const b = index.get(keys[t + 1])!;
    const c = index.get(keys[t + 2])!;
    if (a === b || b === c || a === c) continue;
    const sorted = [a, b, c].sort((x, y) => x - y);
    // Keep the winding: same cells in the same cyclic order count as a duplicate.
    const rot = a === sorted[0] ? [a, b, c] : b === sorted[0] ? [b, c, a] : [c, a, b];
    const id = rot.join(",");
    if (seen.has(id)) continue;
    seen.add(id);
    for (const k of [a, b, c]) out.push(sums[k * 3] / counts[k], sums[k * 3 + 1] / counts[k], sums[k * 3 + 2] / counts[k]);
  }
  return new Float32Array(out);
}

/** A cell size that brings a mesh of `triangles` near `target` triangles for a box of diagonal `diag`. */
export function lodCell(diag: number, triangles: number, target = 20000): number {
  if (triangles <= target) return 0;
  return (diag / Math.sqrt(target / 2)) * 1.2;
}
