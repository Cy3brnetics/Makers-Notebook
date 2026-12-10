// Geometry for the easter-egg avatar: a dim subway car interior packed
// floor to ceiling with generic glossy consoles. Original art, one-point
// perspective in a 240x240 box, deterministic (seeded) so it is the same
// every time. No branding of any kind.

import { mulberry32 } from "../../assistant/avatar";

export const VB = 240;
const VPX = 120;
const VPY = 110;
/** Half-extents of the car cross-section at depth 0. */
const HALF_W = 124;
const UP = 112;
const DOWN = 132;
const K = 0.6;

export const scaleAt = (z: number) => 1 / (1 + z * K);
const r1 = (v: number) => Math.round(v * 10) / 10;

export interface Console {
  x: number;
  y: number;
  s: number; // scale (1 = 70x14 unit)
  depth: number; // layer index, 0 = far
  col: number; // column index along the car (for waves)
  led: { x: number; y: number; r: number; hue: 0 | 1 | 2; lit: boolean; delay: number } | null;
}

export interface Cable {
  d: string;
  w: number;
}

export interface Scene {
  far: { x: number; y: number; w: number; h: number };
  ceiling: string;
  floor: string;
  left: string;
  right: string;
  lights: { d: string; i: number }[];
  windows: string[];
  poles: { x: number; y1: number; y2: number; w: number }[];
  consoles: Console[];
  cables: Cable[];
}

const pt = (x: number, y: number) => `${x.toFixed(1)},${y.toFixed(1)}`;

function section(z: number) {
  const s = scaleAt(z);
  return { s, l: VPX - HALF_W * s, r: VPX + HALF_W * s, t: VPY - UP * s, b: VPY + DOWN * s };
}

export function buildScene(seed = 0x5ab3): Scene {
  const rnd = mulberry32(seed);
  const near = section(0);
  const farZ = 4;
  const far = section(farZ);

  const ceiling = `M${pt(near.l, near.t)}L${pt(near.r, near.t)}L${pt(far.r, far.t)}L${pt(far.l, far.t)}Z`;
  const floor = `M${pt(near.l, near.b)}L${pt(near.r, near.b)}L${pt(far.r, far.b)}L${pt(far.l, far.b)}Z`;
  const left = `M${pt(near.l, near.t)}L${pt(far.l, far.t)}L${pt(far.l, far.b)}L${pt(near.l, near.b)}Z`;
  const right = `M${pt(near.r, near.t)}L${pt(far.r, far.t)}L${pt(far.r, far.b)}L${pt(near.r, near.b)}Z`;

  // Ceiling light panels: quads down the middle of the ceiling.
  const lights: Scene["lights"] = [];
  for (let i = 0; i < 6; i++) {
    const z1 = 0.15 + i * 0.62;
    const z2 = z1 + 0.32;
    const a = section(z1);
    const b = section(z2);
    const hw = (s: number) => 9 * s;
    const ya = a.t + 3 * a.s;
    const yb = b.t + 3 * b.s;
    lights.push({ d: `M${pt(VPX - hw(a.s), ya)}L${pt(VPX + hw(a.s), ya)}L${pt(VPX + hw(b.s), yb)}L${pt(VPX - hw(b.s), yb)}Z`, i });
  }

  // Dark windows high on the walls, mostly hidden behind stacks.
  const windows: string[] = [];
  for (let i = 0; i < 4; i++) {
    const a = section(0.4 + i * 0.9);
    const b = section(0.4 + i * 0.9 + 0.5);
    for (const side of [-1, 1]) {
      const xa = VPX + side * HALF_W * a.s;
      const xb = VPX + side * HALF_W * b.s;
      windows.push(`M${pt(xa, a.t + 26 * a.s)}L${pt(xb, b.t + 26 * b.s)}L${pt(xb, b.t + 70 * b.s)}L${pt(xa, a.t + 70 * a.s)}Z`);
    }
  }

  // Stacks along both walls at several depths, drawn far to near.
  const consoles: Console[] = [];
  const depths = [3.4, 2.7, 2.05, 1.45, 0.92, 0.45, 0.08];
  depths.forEach((z, di) => {
    const sec = section(z);
    const s = Math.round(sec.s * 100) / 100;
    const w = 70 * s;
    const h = 14 * s;
    for (const side of [-1, 1]) {
      // Columns hug the wall, with a little jitter so stacks look hand-built.
      const x0 = side < 0 ? sec.l + 2 * s : sec.r - 2 * s - w;
      const rows = Math.floor((sec.b - sec.t) / (h + 1.4 * s));
      for (let r = 0; r < rows; r++) {
        const jitter = (rnd() - 0.5) * 3 * s;
        const y = sec.b - (r + 1) * (h + 1.4 * s);
        const lit = rnd() < 0.58;
        consoles.push({
          x: r1(x0 + jitter),
          y: r1(y),
          s,
          depth: di,
          col: di * 2 + (side > 0 ? 1 : 0),
          led: {
            x: r1(x0 + jitter + (side < 0 ? w * 0.86 : w * 0.14)),
            y: r1(y + h * 0.62),
            r: r1(Math.max(0.5, 1.1 * s)),
            hue: (rnd() < 0.62 ? 0 : rnd() < 0.6 ? 1 : 2) as 0 | 1 | 2,
            lit,
            // Pattern: a wave travelling toward the viewer, rows offset.
            delay: +(((depths.length - di) * 0.28 + r * 0.09 + (side > 0 ? 0.14 : 0) + rnd() * 0.25) % 3.2).toFixed(2),
          },
        });
      }
    }
    // A low pile in the aisle every other layer.
    if (di % 2 === 1 && di < depths.length - 1) {
      const piles = 3 + Math.floor(rnd() * 3);
      for (let r = 0; r < piles; r++) {
        const y = sec.b - (r + 1) * (h + 1.4 * s);
        const x = VPX - w / 2 + (rnd() - 0.5) * 10 * s;
        consoles.push({
          x: r1(x),
          y: r1(y),
          s,
          depth: di,
          col: di * 2,
          led: rnd() < 0.7 ? { x: r1(x + w * 0.86), y: r1(y + h * 0.62), r: r1(Math.max(0.5, 1.1 * s)), hue: 0, lit: true, delay: +((r * 0.2 + di * 0.3) % 3.2).toFixed(2) } : null,
        });
      }
    }
  });

  // Grab poles in the aisle between the layers.
  const poles = [1.1, 2.4].map((z) => {
    const sec = section(z);
    return { x: VPX + (z > 2 ? 9 : -14) * sec.s, y1: sec.t, y2: sec.b, w: Math.max(0.6, 2.2 * sec.s) };
  });

  // Cables: sagging runs across the ceiling between stacks, plus floor runs.
  const cables: Cable[] = [];
  for (let i = 0; i < 9; i++) {
    const z = 0.2 + rnd() * 3;
    const sec = section(z);
    const y = sec.t + (6 + rnd() * 14) * sec.s;
    const x1 = sec.l + 60 * sec.s;
    const x2 = sec.r - 60 * sec.s;
    const sag = (18 + rnd() * 30) * sec.s;
    cables.push({ d: `M${pt(x1, y)}Q${pt(VPX + (rnd() - 0.5) * 20 * sec.s, y + sag)} ${pt(x2, y + rnd() * 6 * sec.s)}`, w: r1(Math.max(0.5, (1 + rnd()) * sec.s)) });
  }
  for (let i = 0; i < 5; i++) {
    const za = rnd() * 0.6;
    const zb = 2 + rnd() * 1.6;
    const a = section(za);
    const b = section(zb);
    const xa = VPX + (rnd() - 0.5) * 70 * a.s;
    const xb = VPX + (rnd() - 0.5) * 30 * b.s;
    cables.push({ d: `M${pt(xa, a.b - 1)}C${pt(xa + 12, (a.b + b.b) / 2 + 6)} ${pt(xb - 10, b.b + 4)} ${pt(xb, b.b - 1)}`, w: r1(Math.max(0.6, 1.6 * a.s)) });
  }
  // Dangling drops from the ceiling.
  for (let i = 0; i < 4; i++) {
    const sec = section(0.5 + i * 0.8);
    const x = VPX + (rnd() - 0.5) * 50 * sec.s;
    const len = (30 + rnd() * 40) * sec.s;
    cables.push({ d: `M${pt(x, sec.t)}C${pt(x + 3 * sec.s, sec.t + len * 0.5)} ${pt(x - 4 * sec.s, sec.t + len * 0.8)} ${pt(x + 2 * sec.s, sec.t + len)}`, w: r1(Math.max(0.5, 1.2 * sec.s)) });
  }

  return { far: { x: far.l, y: far.t, w: far.r - far.l, h: far.b - far.t }, ceiling, floor, left, right, lights, windows, poles, consoles, cables };
}
