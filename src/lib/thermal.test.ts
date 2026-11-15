import { describe, expect, it } from "vitest";
import { conv, fmtT, lut, profile, roiStats } from "./thermal";

describe("thermal helpers", () => {
  it("builds palettes", () => {
    const l = lut("white hot");
    expect([l[0], l[1], l[2]]).toEqual([0, 0, 0]);
    expect([l[765], l[766], l[767]]).toEqual([255, 255, 255]);
    expect(lut("ironbow").length).toBe(768);
  });

  it("converts units", () => {
    expect(conv(100, "F")).toBeCloseTo(212);
    expect(conv(0, "K")).toBeCloseTo(273.15);
    expect(fmtT(25, "C")).toBe("25.0 °C");
    expect(fmtT(25, "K")).toBe("298.1 K");
  });

  it("measures regions and lines", () => {
    // 4×3 frame with a ramp in x.
    const t = [0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 30];
    expect(roiStats(t, 4, 3, { x0: 1, y0: 0, x1: 2, y1: 1 })).toEqual({ min: 1, max: 2, mean: 1.5 });
    expect(roiStats(t, 4, 3, { x0: 3, y0: 2, x1: 9, y1: 9 })?.max).toBe(30);
    const p = profile(t, 4, 3, 0, 0, 3, 0);
    expect(p).toEqual([0, 1, 2, 3]);
  });
});
