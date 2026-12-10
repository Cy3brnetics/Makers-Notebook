// Force-directed layout for the wiki graph view. Deterministic for a given
// seed (no Math.random), with grid-binned repulsion so a tick stays roughly
// linear in the node count (1,000+ nodes stay smooth).

export interface Sim {
  n: number;
  x: Float64Array;
  y: Float64Array;
  vx: Float64Array;
  vy: Float64Array;
  /** Pinned nodes (dragged) keep their position. */
  pinned: Uint8Array;
  /** Cooling factor, 1 → 0. */
  alpha: number;
  edges: [number, number][];
  /** Ideal edge length. */
  k: number;
}

/** Small fast seeded PRNG (mulberry32). */
export function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** String → 32-bit hash (FNV-1a), for stable seeds and colours. */
export function hash(s: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}

export function createSim(n: number, edges: [number, number][], seed = 1, k = 40): Sim {
  const r = rng(seed);
  const x = new Float64Array(n);
  const y = new Float64Array(n);
  // Start on a jittered spiral so the first ticks are calm.
  for (let i = 0; i < n; i++) {
    const a = i * 2.399963 + r() * 0.5;
    const d = k * Math.sqrt(i + 1) * 0.9;
    x[i] = Math.cos(a) * d;
    y[i] = Math.sin(a) * d;
  }
  const valid = edges.filter(([a, b]) => a !== b && a >= 0 && b >= 0 && a < n && b < n);
  return { n, x, y, vx: new Float64Array(n), vy: new Float64Array(n), pinned: new Uint8Array(n), alpha: 1, edges: valid, k };
}

/** One simulation step. Returns the largest movement (for "settled" checks). */
export function tick(s: Sim): number {
  const { n, x, y, vx, vy, k } = s;
  if (n === 0) return 0;
  const cutoff = k * 4;
  const cell = cutoff;
  // Bin nodes into a grid.
  const bins = new Map<number, number[]>();
  const key = (cx: number, cy: number) => (cx + 32768) * 65536 + (cy + 32768);
  for (let i = 0; i < n; i++) {
    const kk = key(Math.floor(x[i] / cell), Math.floor(y[i] / cell));
    let b = bins.get(kk);
    if (!b) bins.set(kk, (b = []));
    b.push(i);
  }
  const fx = new Float64Array(n);
  const fy = new Float64Array(n);
  const k2 = k * k;
  // Repulsion within neighbouring cells only.
  for (let i = 0; i < n; i++) {
    const cx = Math.floor(x[i] / cell);
    const cy = Math.floor(y[i] / cell);
    for (let dx = -1; dx <= 1; dx++) {
      for (let dy = -1; dy <= 1; dy++) {
        const b = bins.get(key(cx + dx, cy + dy));
        if (!b) continue;
        for (const j of b) {
          if (j <= i) continue;
          let ddx = x[i] - x[j];
          let ddy = y[i] - y[j];
          let d2 = ddx * ddx + ddy * ddy;
          if (d2 > cutoff * cutoff) continue;
          if (d2 < 0.01) {
            // Coincident: nudge apart deterministically.
            ddx = ((i * 7 + j) % 5) - 2 || 1;
            ddy = ((i + j * 3) % 5) - 2 || 1;
            d2 = ddx * ddx + ddy * ddy;
          }
          const f = k2 / d2;
          fx[i] += ddx * f;
          fy[i] += ddy * f;
          fx[j] -= ddx * f;
          fy[j] -= ddy * f;
        }
      }
    }
  }
  // Springs along edges.
  for (const [a, b] of s.edges) {
    const ddx = x[b] - x[a];
    const ddy = y[b] - y[a];
    const d = Math.sqrt(ddx * ddx + ddy * ddy) || 0.01;
    const f = ((d - k) / d) * 0.5;
    fx[a] += ddx * f;
    fy[a] += ddy * f;
    fx[b] -= ddx * f;
    fy[b] -= ddy * f;
  }
  // Gravity towards the centre, damping, cooling.
  let maxMove = 0;
  const limit = k * 2 * s.alpha + 0.5;
  for (let i = 0; i < n; i++) {
    if (s.pinned[i]) {
      vx[i] = vy[i] = 0;
      continue;
    }
    fx[i] -= x[i] * 0.004;
    fy[i] -= y[i] * 0.004;
    vx[i] = (vx[i] + fx[i] * 0.1) * 0.6;
    vy[i] = (vy[i] + fy[i] * 0.1) * 0.6;
    const m = Math.hypot(vx[i], vy[i]);
    if (m > limit) {
      vx[i] *= limit / m;
      vy[i] *= limit / m;
    }
    x[i] += vx[i] * s.alpha;
    y[i] += vy[i] * s.alpha;
    maxMove = Math.max(maxMove, Math.hypot(vx[i], vy[i]) * s.alpha);
  }
  s.alpha = Math.max(0, s.alpha * 0.985 - 0.0005);
  return maxMove;
}

/** Run `iterations` ticks (or until settled). */
export function run(s: Sim, iterations: number): Sim {
  for (let i = 0; i < iterations && s.alpha > 0; i++) tick(s);
  return s;
}

/** Neighbour sets for highlighting. */
export function adjacency(n: number, edges: [number, number][]): Set<number>[] {
  const adj = Array.from({ length: n }, () => new Set<number>());
  for (const [a, b] of edges) {
    if (a < n && b < n && a !== b) {
      adj[a].add(b);
      adj[b].add(a);
    }
  }
  return adj;
}

/** Nearest node within `radius` of (px, py), or -1. */
export function hitTest(s: Sim, px: number, py: number, radius: number): number {
  let best = -1;
  let bd = radius * radius;
  for (let i = 0; i < s.n; i++) {
    const d = (s.x[i] - px) ** 2 + (s.y[i] - py) ** 2;
    if (d <= bd) {
      bd = d;
      best = i;
    }
  }
  return best;
}

/** Bounding box of the layout: [minX, minY, maxX, maxY]. */
export function bounds(s: Sim): [number, number, number, number] {
  if (s.n === 0) return [-1, -1, 1, 1];
  let a = Infinity, b = Infinity, c = -Infinity, d = -Infinity;
  for (let i = 0; i < s.n; i++) {
    a = Math.min(a, s.x[i]);
    b = Math.min(b, s.y[i]);
    c = Math.max(c, s.x[i]);
    d = Math.max(d, s.y[i]);
  }
  return [a, b, c, d];
}

/** A stable colour for a source/project key (HSL around the wheel). */
export function colorFor(key: string, dark: boolean): string {
  const h = hash(key) % 360;
  return `hsl(${h} ${dark ? 55 : 60}% ${dark ? 62 : 42}%)`;
}

/** Node radius from its degree. */
export function radiusFor(degree: number): number {
  return 3 + Math.min(9, Math.sqrt(degree) * 1.6);
}
