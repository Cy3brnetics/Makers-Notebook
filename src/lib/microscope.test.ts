import { describe, expect, it } from "vitest";
import { align, calibrate, diff, fmtLength, focusStack, sharpness, type Img } from "./microscope";

function img(w: number, h: number, f: (x: number, y: number) => number): Img {
  const d = new Uint8ClampedArray(w * h * 4);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const v = f(x, y);
    d.set([v, v, v, 255], (y * w + x) * 4);
  }
  return { width: w, height: h, data: d };
}

// A "PCB": pads (bright squares) on a dark board.
// Pads placed by a hash so the pattern never repeats (alignment must be unambiguous).
const pads = (x: number, y: number) => (((Math.imul((x >> 3) + 1000, 73856093) ^ Math.imul((y >> 3) + 1000, 19349663)) >>> 0) % 3 === 0 && ((x % 8) + 8) % 8 > 1 && ((y % 8) + 8) % 8 > 1 ? 220 : 30);

describe("microscope tools", () => {
  it("stacks the in-focus halves of two frames", () => {
    const sharp = img(64, 32, pads);
    // Frame A is sharp on the left, flat (blurred away) on the right; frame B the reverse.
    const a = img(64, 32, (x, y) => (x < 32 ? pads(x, y) : 125));
    const b = img(64, 32, (x, y) => (x >= 32 ? pads(x, y) : 125));
    const s = focusStack([a, b]);
    let same = 0;
    for (let i = 0; i < 64 * 32; i++) if (Math.abs(s.data[i * 4] - sharp.data[i * 4]) < 2) same++;
    expect(same / (64 * 32)).toBeGreaterThan(0.85);
    expect(Math.max(...sharpness(a).slice(0, 32))).toBeGreaterThan(0);
  });

  it("finds a translation and flags a missing pad", () => {
    const golden = img(128, 96, pads);
    const shifted = img(128, 96, (x, y) => pads(x - 5, y - 3));
    expect(align(golden, shifted, 16)).toEqual({ dx: 5, dy: 3 });
    // Same board, shifted, with one pad area missing.
    const broken = img(128, 96, (x, y) => (x - 5 >= 48 && x - 5 < 64 && y - 3 >= 48 && y - 3 < 64 ? 30 : pads(x - 5, y - 3)));
    const d = diff(golden, broken, 5, 3);
    expect(d.changed).toBeGreaterThan(20);
    expect(d.regions.length).toBeGreaterThanOrEqual(1);
    const r = d.regions[0];
    expect(r.x).toBeLessThanOrEqual(56);
    expect(r.x + r.w).toBeGreaterThanOrEqual(56);
    expect(diff(golden, shifted, 5, 3).changed).toBe(0);
  });

  it("calibrates lengths", () => {
    const k = calibrate(254, 1)!;
    expect(fmtLength(254, k)).toBe("1.000 mm · 39.4 mil");
    expect(fmtLength(127, k)).toBe("500 µm · 19.7 mil");
    expect(fmtLength(10, null)).toBe("10.0 px");
    expect(calibrate(0, 1)).toBeNull();
  });
});
