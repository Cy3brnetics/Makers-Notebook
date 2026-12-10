import { describe, expect, it } from "vitest";
import { dropIndex, indicator, nudge, treeDrop, type Rect } from "./dnd";

const col: Rect[] = [0, 50, 100].map((top) => ({ left: 0, top, width: 200, height: 40 }));
const row: Rect[] = [0, 60, 120].map((left) => ({ left, top: 0, width: 50, height: 30 }));
// 2 columns x 2 rows
const grid: Rect[] = [
  { left: 0, top: 0, width: 100, height: 50 },
  { left: 110, top: 0, width: 100, height: 50 },
  { left: 0, top: 60, width: 100, height: 50 },
  { left: 110, top: 60, width: 100, height: 50 },
];

describe("ui builder drop index", () => {
  it("columns go by y against each child's middle", () => {
    expect(dropIndex("column", col, 10, 5)).toBe(0);
    expect(dropIndex("column", col, 10, 30)).toBe(1);
    expect(dropIndex("column", col, 10, 125)).toBe(3);
    expect(dropIndex("column", [], 0, 0)).toBe(0);
  });
  it("rows go by x", () => {
    expect(dropIndex("row", row, 10, 5)).toBe(0);
    expect(dropIndex("row", row, 90, 5)).toBe(2);
    expect(dropIndex("row", row, 500, 5)).toBe(3);
  });
  it("grids go row by row", () => {
    expect(dropIndex("grid", grid, 10, 10)).toBe(0);
    expect(dropIndex("grid", grid, 180, 10)).toBe(2);
    expect(dropIndex("grid", grid, 10, 55)).toBe(2);
    expect(dropIndex("grid", grid, 120, 80)).toBe(3);
    expect(dropIndex("grid", grid, 200, 100)).toBe(4);
  });
  it("places the indicator between children", () => {
    const box = { left: 0, top: 0, width: 200, height: 200 };
    expect(indicator("column", col, 1, box)).toEqual({ x: 4, y: 47, w: 192, h: 2 });
    expect(indicator("column", col, 3, box).y).toBe(141);
    expect(indicator("row", row, 0, box)).toMatchObject({ x: -3, w: 2, h: 30 });
    expect(indicator("column", [], 0, box)).toMatchObject({ y: 4, h: 2 });
  });
  it("tree drops and keyboard nudges", () => {
    expect(treeDrop(0, 20, 2, true)).toBe("before");
    expect(treeDrop(0, 20, 10, true)).toBe("inside");
    expect(treeDrop(0, 20, 10, false)).toBe("after");
    expect(treeDrop(0, 20, 18, true)).toBe("after");
    expect(nudge(0, 3, -1)).toBeNull();
    expect(nudge(0, 3, 1)).toBe(2);
    expect(nudge(2, 3, 1)).toBeNull();
    expect(nudge(2, 3, -1)).toBe(1);
  });
});
