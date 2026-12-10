import { describe, expect, it } from "vitest";
import { adjacency, bounds, colorFor, createSim, hash, hitTest, rng, run, tick } from "./graph";

function ring(n: number): [number, number][] {
  return Array.from({ length: n }, (_, i) => [i, (i + 1) % n] as [number, number]);
}

describe("graph layout", () => {
  it("is deterministic for a seed and differs across seeds", () => {
    const a = run(createSim(60, ring(60), 42), 150);
    const b = run(createSim(60, ring(60), 42), 150);
    const c = run(createSim(60, ring(60), 7), 150);
    expect(Array.from(a.x)).toEqual(Array.from(b.x));
    expect(Array.from(a.y)).toEqual(Array.from(b.y));
    expect(Array.from(a.x)).not.toEqual(Array.from(c.x));
  });

  it("seeded rng and hash are stable", () => {
    const r = rng(1);
    expect([r(), r()].map((x) => x.toFixed(6))).toEqual(["0.627074", "0.002736"]);
    expect(hash("alpha")).toBe(hash("alpha"));
    expect(hash("alpha")).not.toBe(hash("beta"));
    expect(colorFor("alpha", false)).toBe(colorFor("alpha", false));
  });

  it("keeps linked nodes closer than unlinked ones and spreads coincident nodes", () => {
    const edges: [number, number][] = [[0, 1], [2, 3]];
    const s = run(createSim(4, edges, 3), 300);
    const d = (i: number, j: number) => Math.hypot(s.x[i] - s.x[j], s.y[i] - s.y[j]);
    expect(d(0, 1)).toBeLessThan(d(0, 2));
    const t = createSim(3, [], 1);
    t.x.fill(0);
    t.y.fill(0);
    run(t, 50);
    expect(Math.hypot(t.x[0] - t.x[1], t.y[0] - t.y[1])).toBeGreaterThan(1);
    expect(t.x.every(Number.isFinite)).toBe(true);
  });

  it("pinned nodes stay put; bad edges are dropped", () => {
    const s = createSim(5, [[0, 1], [1, 9], [2, 2], [-1, 3]], 1);
    expect(s.edges).toEqual([[0, 1]]);
    s.pinned[0] = 1;
    s.x[0] = 123;
    s.y[0] = -45;
    run(s, 30);
    expect([s.x[0], s.y[0]]).toEqual([123, -45]);
  });

  it("cools down, and a tick over 1,000 nodes is fast", () => {
    const n = 1000;
    const edges: [number, number][] = [];
    const r = rng(9);
    for (let i = 0; i < n * 2; i++) edges.push([Math.floor(r() * n), Math.floor(r() * n)]);
    const s = createSim(n, edges, 5);
    const t0 = performance.now();
    for (let i = 0; i < 10; i++) tick(s);
    const per = (performance.now() - t0) / 10;
    expect(per).toBeLessThan(40); // ~60 fps budget with drawing; usually a few ms
    run(s, 2000);
    expect(s.alpha).toBe(0);
    const [x0, y0, x1, y1] = bounds(s);
    expect(x1 - x0).toBeGreaterThan(100);
    expect(y1 - y0).toBeGreaterThan(100);
  });

  it("adjacency and hit testing", () => {
    const adj = adjacency(4, [[0, 1], [1, 2], [1, 1]]);
    expect([...adj[1]].sort()).toEqual([0, 2]);
    expect(adj[3].size).toBe(0);
    const s = createSim(3, [], 1);
    s.x.set([0, 100, 200]);
    s.y.set([0, 0, 0]);
    expect(hitTest(s, 98, 2, 6)).toBe(1);
    expect(hitTest(s, 50, 50, 6)).toBe(-1);
  });
});
