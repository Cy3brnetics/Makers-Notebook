// Thermal image helpers: false-colour palettes, unit conversion, ROI and
// line-profile statistics.

type Stop = [number, number, number, number]; // position 0–1, r, g, b

const PALETTES: Record<string, Stop[]> = {
  ironbow: [[0, 0, 0, 10], [0.15, 35, 0, 90], [0.35, 150, 0, 140], [0.55, 220, 60, 50], [0.75, 250, 150, 0], [0.9, 255, 220, 60], [1, 255, 255, 230]],
  rainbow: [[0, 0, 0, 140], [0.2, 0, 90, 255], [0.4, 0, 220, 200], [0.6, 120, 240, 0], [0.8, 255, 180, 0], [1, 255, 20, 0]],
  inferno: [[0, 0, 0, 4], [0.25, 87, 16, 110], [0.5, 188, 55, 84], [0.75, 249, 142, 9], [1, 252, 255, 164]],
  "black hot": [[0, 255, 255, 255], [1, 0, 0, 0]],
  "white hot": [[0, 0, 0, 0], [1, 255, 255, 255]],
};
export const PALETTE_NAMES = Object.keys(PALETTES);

/** 256-entry RGB lookup for a palette. */
export function lut(name: string): Uint8ClampedArray {
  const stops = PALETTES[name] ?? PALETTES.ironbow;
  const out = new Uint8ClampedArray(256 * 3);
  for (let i = 0; i < 256; i++) {
    const t = i / 255;
    let k = 0;
    while (k < stops.length - 2 && t > stops[k + 1][0]) k++;
    const [p0, r0, g0, b0] = stops[k];
    const [p1, r1, g1, b1] = stops[k + 1];
    const f = p1 > p0 ? Math.min(1, Math.max(0, (t - p0) / (p1 - p0))) : 0;
    out[i * 3] = r0 + (r1 - r0) * f;
    out[i * 3 + 1] = g0 + (g1 - g0) * f;
    out[i * 3 + 2] = b0 + (b1 - b0) * f;
  }
  return out;
}

export type Unit = "C" | "F" | "K";
export function conv(c: number, u: Unit): number {
  return u === "F" ? c * 1.8 + 32 : u === "K" ? c + 273.15 : c;
}
export function fmtT(c: number, u: Unit): string {
  return `${conv(c, u).toFixed(1)} °${u === "K" ? "" : ""}${u}`.replace("°K", "K");
}

export interface Rect { x0: number; y0: number; x1: number; y1: number }

/** min/mean/max over a rectangle in frame pixels (inclusive corners, any order). */
export function roiStats(t: ArrayLike<number>, w: number, h: number, r: Rect): { min: number; max: number; mean: number } | null {
  const xa = Math.max(0, Math.min(r.x0, r.x1)), xb = Math.min(w - 1, Math.max(r.x0, r.x1));
  const ya = Math.max(0, Math.min(r.y0, r.y1)), yb = Math.min(h - 1, Math.max(r.y0, r.y1));
  if (xb < xa || yb < ya) return null;
  let min = Infinity, max = -Infinity, sum = 0, n = 0;
  for (let y = ya; y <= yb; y++) {
    for (let x = xa; x <= xb; x++) {
      const v = t[y * w + x];
      if (v < min) min = v;
      if (v > max) max = v;
      sum += v;
      n++;
    }
  }
  return { min, max, mean: sum / n };
}

/** Temperatures along a line (bilinear samples, one per pixel of length). */
export function profile(t: ArrayLike<number>, w: number, h: number, ax: number, ay: number, bx: number, by: number): number[] {
  const n = Math.max(2, Math.ceil(Math.hypot(bx - ax, by - ay)) + 1);
  const at = (x: number, y: number) => {
    const x0 = Math.max(0, Math.min(w - 1, Math.floor(x))), y0 = Math.max(0, Math.min(h - 1, Math.floor(y)));
    const x1 = Math.min(w - 1, x0 + 1), y1 = Math.min(h - 1, y0 + 1);
    const fx = Math.min(1, Math.max(0, x - x0)), fy = Math.min(1, Math.max(0, y - y0));
    const a = t[y0 * w + x0] * (1 - fx) + t[y0 * w + x1] * fx;
    const b = t[y1 * w + x0] * (1 - fx) + t[y1 * w + x1] * fx;
    return a * (1 - fy) + b * fy;
  };
  return Array.from({ length: n }, (_, i) => at(ax + ((bx - ax) * i) / (n - 1), ay + ((by - ay) * i) / (n - 1)));
}
