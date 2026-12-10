import { describe, expect, it } from "vitest";
import { MeshCache, soupBounds } from "./meshcache";
import { newDesign } from "./doc";
import { addObject, booleanOp, setTransform } from "./ops";
import { subtreeScad } from "./compile";

const tri = new Float32Array([0, 0, 0, 10, 0, 0, 0, 5, 2]);

describe("mesh cache", () => {
  it("renders each source once, shares in-flight renders and evicts the oldest", async () => {
    const calls: string[] = [];
    const cache = new MeshCache(async (src) => {
      calls.push(src);
      return tri;
    }, 2);
    const [a, b] = await Promise.all([cache.get("k1", "cube(1);"), cache.get("k1", "cube(1);")]);
    expect(a).toBe(b);
    expect(calls).toEqual(["cube(1);"]);
    expect(a.triangles).toBe(1);
    expect(a.bounds).toEqual({ min: [0, 0, 0], max: [10, 5, 2] });
    expect(cache.peek("k1")).toBe(a);
    await cache.get("k2", "b");
    await cache.get("k3", "c");
    expect(cache.peek("k1")).toBeUndefined();
    expect(cache.size).toBe(2);
  });

  it("does not cache failures", async () => {
    let n = 0;
    const cache = new MeshCache(async () => {
      n++;
      if (n === 1) throw new Error("boom");
      return tri;
    });
    await expect(cache.get("k", "x")).rejects.toThrow("boom");
    expect((await cache.get("k", "x")).triangles).toBe(1);
  });

  it("measures soup bounds", () => {
    expect(soupBounds(new Float32Array())).toBeNull();
  });

  it("keys a boolean group by its subtree, not its own placement", () => {
    let d = newDesign("b");
    d = addObject(d, { source: { kind: "primitive", shape: "cube", params: { size: [10, 10, 10] } } }).doc;
    d = addObject(d, { source: { kind: "primitive", shape: "sphere", params: { r: 6 } } }).doc;
    const r = booleanOp(d, ["o1", "o2"], "difference");
    const a = subtreeScad(r.doc, r.id);
    expect(a).toContain("difference() {");
    expect(subtreeScad(setTransform(r.doc, r.id, { position: [50, 0, 0] }), r.id)).toBe(a);
    expect(subtreeScad(setTransform(r.doc, "o2", { position: [1, 0, 0] }), r.id)).not.toBe(a);
  });
});
