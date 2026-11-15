import { describe, expect, it } from "vitest";
import { count, move, remove, split, walk, type Layout } from "./boxlayout";

describe("box layouts", () => {
  it("splits, moves and removes compartments", () => {
    let l: Layout = [];
    l = split(l, [], "x", 0.4);
    l = split(l, [3], "y");
    expect(l).toEqual(["x", 0.4, [], ["y", 0.5, [], []]]);
    expect(count(l)).toBe(3);
    const { cells, divs } = walk(l, 0, 0, 100, 50, 2);
    expect(cells).toHaveLength(3);
    expect(divs.map((d) => d.axis)).toEqual(["x", "y"]);
    expect(cells[0]).toMatchObject({ x: 0, w: 39 });
    l = move(l, [], 0.99);
    expect(l[1]).toBe(0.95);
    l = remove(l, [3, 2]);
    expect(l).toEqual(["x", 0.95, [], []]);
    l = remove(l, [2]);
    expect(l).toEqual([]);
    expect(remove([], [])).toEqual([]);
  });
});
