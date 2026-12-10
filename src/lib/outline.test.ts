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

import { contours, outlineFrom, type Pt } from "./outline";

function polyline(points: Pt[], closed = true) {
  return ["0","LWPOLYLINE","70",closed ? "1" : "0", ...points.flatMap(([x,y]) => ["10",x,"20",y])].join("\n");
}
const square = (lo: number, hi: number): Pt[] => [[lo,lo],[hi,lo],[hi,hi],[lo,hi]];
it("imports unordered DXF contours in shared bounds with alternating material", () => {
  const file = [square(4,6), square(0,10), square(2,8)].map(p => polyline(p)).join("\n");
  const rings = contours(outlineFrom("nested.dxf", file).points);
  expect(rings.map(r => Math.sign(area2(r)))).toEqual([1,-1,1]);
  expect(rings[2]).toContainEqual([0.4,0.4]);
});
it("rejects crossing, touching, disconnected and open outlines", () => {
  for (const bad of [square(9,11), square(0,4), square(12,14), [[2,2],[6,6],[2,7],[7,2]] as Pt[]]) {
    expect(() => outlineFrom("x.dxf", [polyline(square(0,10)),polyline(bad)].join("\n"))).toThrow();
  }
  expect(() => outlineFrom("x.dxf", polyline(square(0,10),false))).toThrow(/closed/);
});

it("ignores unused DXF block geometry and keeps a single outline flat", () => {
  const section = (name: string, body: string) => ["0", "SECTION", "2", name, body, "0", "ENDSEC"].join("\n");
  const file = [section("BLOCKS", polyline(square(12, 14))), section("ENTITIES", polyline(square(0, 10)))].join("\n");
  expect(outlineFrom("part.dxf", file).points).toEqual(square(0, 1));
});
