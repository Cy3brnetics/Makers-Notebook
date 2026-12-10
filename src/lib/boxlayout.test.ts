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
    expect(divs[1]).toMatchObject({ span: 50, fraction: 0.5 });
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

it("moves a nested divider by the model-space distance inside its parent", () => {
  const original: Layout = ["x", 0.4, [], ["x", 0.5, [], []]];
  const nested = walk(original, 2, 2, 100, 60, 2).divs[1];
  expect(nested).toMatchObject({path: [3], at: 72.5, span: 59});
  expect(move(original, nested.path, nested.fraction)).toBe(original);
  const moved = move(original, nested.path, nested.fraction + 5.9 / nested.span);
  const [parent, child] = walk(moved, 2, 2, 100, 60, 2).divs;
  expect(parent.at).toBe(42);
  expect(child.at).toBeCloseTo(nested.at + 5.9);
});
