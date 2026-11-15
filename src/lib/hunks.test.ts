import { describe, expect, it } from "vitest";
import { applyHunks, diffLines, makeHunks, splitLines } from "./hunks";

const old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n";
const nu = "a\nB\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\nm\n";

describe("hunks", () => {
  it("splits trailing newline correctly", () => {
    expect(splitLines("a\nb\n")).toEqual(["a", "b"]);
    expect(splitLines("")).toEqual([]);
    expect(splitLines("a")).toEqual(["a"]);
  });
  it("diffs and groups into hunks with context", () => {
    const h = makeHunks(old, nu);
    expect(h).toHaveLength(2);
    expect(h[0].oldLines).toEqual(["b"]);
    expect(h[0].newLines).toEqual(["B"]);
    expect(h[0].before).toEqual(["a"]);
    expect(h[1].oldLines).toEqual([]);
    expect(h[1].newLines).toEqual(["m"]);
  });
  it("accept all yields the proposal, reject all yields the original", () => {
    const h = makeHunks(old, nu);
    expect(applyHunks(old, nu, h, new Set(h.map((x) => x.id)))).toBe(nu);
    expect(applyHunks(old, nu, h, new Set())).toBe(old);
  });
  it("applies a subset of hunks", () => {
    const h = makeHunks(old, nu);
    expect(applyHunks(old, nu, h, new Set([1]))).toBe(old + "m\n");
    expect(applyHunks(old, nu, h, new Set([0]))).toBe(old.replace("b", "B"));
  });
  it("handles new files and deletions", () => {
    const h = makeHunks("", "x\ny\n");
    expect(h).toHaveLength(1);
    expect(applyHunks("", "x\ny\n", h, new Set([0]))).toBe("x\ny\n");
    const d = makeHunks("x\ny\n", "x\n");
    expect(applyHunks("x\ny\n", "x\n", d, new Set([0]))).toBe("x\n");
  });
  it("no changes means no hunks", () => {
    expect(makeHunks(old, old)).toEqual([]);
    expect(diffLines(["a"], ["a"])).toEqual([{ kind: "eq", text: "a" }]);
  });
});
