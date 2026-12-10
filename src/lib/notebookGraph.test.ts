import { describe, expect, it } from "vitest";
import { executionOrder } from "./notebookGraph";

describe("notebook dependency order", () => {
  const cells = [
    { id: "chart", deps: ["sum"] },
    { id: "source", deps: [] },
    { id: "independent", deps: [] },
    { id: "sum", deps: ["source"] },
  ];

  it("runs prerequisites before consumers regardless of document order", () => {
    expect(executionOrder(cells)).toEqual([1, 3, 0, 2]);
  });

  it("reruns only the changed widget and its downstream cells", () => {
    expect(executionOrder(cells, 1)).toEqual([1, 3, 0]);
    expect(executionOrder(cells, 0)).toEqual([0]);
  });

  it("rejects invalid graphs before running any cells", () => {
    expect(() => executionOrder([...cells, cells[0]])).toThrow(/Duplicate/);
    expect(() => executionOrder([{ id: "a", deps: ["missing"] }])).toThrow(/Unknown dependency/);
    expect(() => executionOrder([{ id: "a", deps: ["b"] }, { id: "b", deps: ["a"] }])).toThrow(/cycle/);
  });
});
