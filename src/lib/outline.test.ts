import { describe, expect, it } from "vitest";
import { area2, aspect, dedupe, dxfPoints, normalize } from "./outline";

describe("box outlines", () => {
  it("normalizes to 0..1, flips SVG y and winds counter-clockwise", () => {
    // A 40 x 20 rectangle in SVG coordinates (y down), clockwise on screen.
    const pts = normalize([[10, 10], [50, 10], [50, 30], [10, 30]], true);
    expect(pts).toEqual([[0, 0], [1, 0], [1, 1], [0, 1]]);
    expect(area2(pts)).toBeGreaterThan(0);
    expect(aspect([[10, 10], [50, 10], [50, 30], [10, 30]])).toBe(2);
  });

  it("rejects degenerate shapes and drops duplicates", () => {
    expect(() => normalize([[0, 0], [1, 1], [2, 2]], false)).toThrow(/area/);
    expect(() => normalize([[0, 0], [1, 0]], false)).toThrow(/3 points/);
    expect(dedupe([[0, 0], [0, 0], [1, 0], [1, 1], [0, 0]], 1e-6)).toEqual([[0, 0], [1, 0], [1, 1]]);
  });

  it("reads LWPOLYLINE vertices and bulges from a DXF", () => {
    const dxf = ["0", "SECTION", "2", "ENTITIES", "0", "LWPOLYLINE", "90", "4", "70", "1",
      "10", "0", "20", "0", "10", "30", "20", "0", "42", "1", "10", "30", "20", "20", "10", "0", "20", "20", "0", "ENDSEC"].join("\n");
    const pts = dxfPoints(dxf);
    // 4 vertices plus 7 arc points for the half-circle bulge on the second edge.
    expect(pts.length).toBe(11);
    expect(Math.max(...pts.map((p) => p[0]))).toBeGreaterThan(39);
    const n = normalize(pts, false);
    expect(area2(n)).toBeGreaterThan(0);
  });
});
