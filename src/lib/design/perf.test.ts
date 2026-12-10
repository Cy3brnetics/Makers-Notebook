import { describe, expect, it } from "vitest";
import { AdaptiveQuality, FrameMeter, planBatches, sphereInFrustum, writeInstance, writeMatrix } from "./perf";
import { composeTRS } from "./math";
import { simplify } from "./simplify";

describe("frame meter", () => {
  it("reports fps and ms per frame from a fixed ring", () => {
    const m = new FrameMeter(10);
    for (let i = 0; i < 25; i++) m.frame(i * 20, 5);
    expect(m.fps).toBeCloseTo(50, 0);
    expect(m.ms).toBeCloseTo(5);
    expect(m.count).toBe(10);
  });
});

describe("adaptive quality", () => {
  it("steps the pixel ratio down, then turns on LOD, then recovers", () => {
    const q = new AdaptiveQuality({ maxRatio: 2, slowMs: 33, fastMs: 18, window: 5 });
    expect(q.ratio).toBe(2);
    for (let i = 0; i < 5; i++) q.sample(50);
    expect(q.ratio).toBe(1.5);
    for (let i = 0; i < 10; i++) q.sample(50);
    expect(q.ratio).toBe(0.75);
    expect(q.lod).toBe(false);
    for (let i = 0; i < 5; i++) q.sample(50);
    expect(q.lod).toBe(true);
    for (let i = 0; i < 5; i++) q.sample(8);
    expect(q.lod).toBe(false);
    for (let i = 0; i < 60; i++) q.sample(8);
    expect(q.ratio).toBe(2);
    // Mixed frames inside the band change nothing.
    for (let i = 0; i < 50; i++) q.sample(25);
    expect(q.ratio).toBe(2);
  });
});

describe("batching", () => {
  it("instances repeated parts, merges static ones and keeps moving ones separate", () => {
    const objs = [
      { id: "a", key: "screw", static: true },
      { id: "b", key: "screw", static: true },
      { id: "c", key: "screw", static: false },
      { id: "d", key: "plate", static: true },
      { id: "e", key: "bracket", static: true },
      { id: "f", key: "motor", static: false },
    ];
    const p = planBatches(objs, 2);
    expect(p.instanced).toEqual([{ key: "screw", ids: ["a", "b", "c"] }]);
    expect(p.merged).toEqual(["d", "e"]);
    expect(p.single).toEqual(["f"]);
  });
});

describe("frustum culling check", () => {
  it("keeps spheres inside all six planes", () => {
    // A unit cube frustum: planes (nx, ny, nz, d) with n·p + d >= 0 inside.
    const planes = new Float32Array([1, 0, 0, 1, -1, 0, 0, 1, 0, 1, 0, 1, 0, -1, 0, 1, 0, 0, 1, 1, 0, 0, -1, 1]);
    expect(sphereInFrustum(planes, 0, 0, 0, 0.1)).toBe(true);
    expect(sphereInFrustum(planes, 3, 0, 0, 1)).toBe(false);
    expect(sphereInFrustum(planes, 1.5, 0, 0, 0.6)).toBe(true);
  });
});

describe("per-frame update maths (benchmark)", () => {
  it("writes 50 part matrices and 2000 instance matrices per frame well inside the 33 ms budget", () => {
    const parts = new Float32Array(50 * 16);
    const inst = new Float32Array(2000 * 16);
    const frames = 300;
    const t0 = performance.now();
    for (let f = 0; f < frames; f++) {
      const a = f * 0.01;
      for (let i = 0; i < 50; i++) writeMatrix(parts, i, i, a, 0, 0, 0, a * 57, 1, 1, 1);
      for (let i = 0; i < 2000; i++) writeInstance(inst, i, i * 2, 0, 0, 0, 0, a * 57);
    }
    const perFrame = (performance.now() - t0) / frames;
    // Pure JS on a CI box: typically ~0.1 ms. The budget for everything is 33 ms.
    expect(perFrame).toBeLessThan(4);
    const ref = composeTRS([3, 0.01 * 299, 0], [0, 0, 0.01 * 299 * 57], [1, 1, 1]);
    for (let k = 0; k < 16; k++) expect(parts[3 * 16 + k]).toBeCloseTo(ref[k], 4);
  });
});

describe("LOD", () => {
  it("simplifies a dense mesh by vertex clustering and drops degenerate triangles", () => {
    // A 100x100 grid of quads on z=0: 20000 triangles.
    const n = 100;
    const tri: number[] = [];
    for (let i = 0; i < n; i++)
      for (let j = 0; j < n; j++) {
        tri.push(i, j, 0, i + 1, j, 0, i + 1, j + 1, 0, i, j, 0, i + 1, j + 1, 0, i, j + 1, 0);
      }
    const full = new Float32Array(tri);
    const lod = simplify(full, 10);
    expect(full.length / 9).toBe(20000);
    expect(lod.length / 9).toBeLessThan(400);
    expect(lod.length / 9).toBeGreaterThan(50);
    for (let k = 0; k < lod.length; k += 3) {
      expect(lod[k]).toBeGreaterThanOrEqual(0);
      expect(lod[k]).toBeLessThanOrEqual(100);
    }
  });
});
