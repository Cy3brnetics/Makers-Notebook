import { describe, expect, it } from "vitest";
import { DEFAULT_KEYMAP } from "./keymap";
import { BLOCKED_ACTIONS, SINGLETON_KINDS, actionProblem, describeColumns, findColumn, tidyText, type ColumnLike } from "./uiinspect";

const cols: ColumnLike[] = [
  { id: 1, kind: "editor", path: "src/App.svelte" },
  { id: 2, kind: "checks" },
  { id: 3, kind: "editor", path: "src/lib/keymap.ts", below: { id: 4, kind: "build" } },
  { id: 5, kind: "settings" },
];
const label = (c: ColumnLike): string => (c.path ? (c.path.split("/").pop() ?? c.path) : { checks: "Checks", build: "Build", settings: "Project settings" }[c.kind] ?? c.kind);

describe("describeColumns", () => {
  it("lists columns with focus, maximized and stacked ones", () => {
    expect(describeColumns(cols, 2, 3, label)).toEqual([
      { index: 0, kind: "editor", title: "App.svelte", path: "src/App.svelte", focused: false },
      { index: 1, kind: "checks", title: "Checks", focused: false },
      { index: 2, kind: "editor", title: "keymap.ts", path: "src/lib/keymap.ts", focused: true, maximized: true, below: { kind: "build", title: "Build" } },
      { index: 3, kind: "settings", title: "Project settings", focused: false },
    ]);
    expect(describeColumns([], 0, null, label)).toEqual([]);
  });
});

describe("findColumn", () => {
  const find = (q: string, focused = 0) => findColumn(cols, q, focused, label);

  it("by focus and index", () => {
    expect(find("focused", 3)).toEqual({ index: 3, part: "column" });
    expect(find("1")).toEqual({ index: 1, part: "column" });
    expect(find("9")).toBeNull();
    expect(findColumn([], "focused", 0, label)).toBeNull();
  });

  it("by kind, preferring the focused column, and into stacks", () => {
    expect(find("checks")).toEqual({ index: 1, part: "column" });
    expect(find("editor", 0)).toEqual({ index: 0, part: "column" });
    expect(find("editor", 2)).toEqual({ index: 2, part: "column" });
    expect(find("build")).toEqual({ index: 2, part: "below" });
  });

  it("by path and title", () => {
    expect(find("src/lib/keymap.ts")).toEqual({ index: 2, part: "column" });
    expect(find("App.svelte")).toEqual({ index: 0, part: "column" });
    expect(find("project settings")).toEqual({ index: 3, part: "column" });
    expect(find("keymap")).toEqual({ index: 2, part: "column" });
    // Ambiguous partial matches and unknown names find nothing.
    expect(find("src/")).toBeNull();
    expect(find("nope")).toBeNull();
    expect(find("  ")).toBeNull();
  });
});

describe("tidyText", () => {
  it("collapses blank runs and caps", () => {
    expect(tidyText("  Checks  \n\n\n\nnpm test   \npassed\n", 100)).toEqual({ text: "Checks\n\nnpm test\npassed", truncated: false });
    expect(tidyText("abcdefghij", 4)).toEqual({ text: "abcd", truncated: true });
  });
});

describe("actions a tool may send", () => {
  const known = Object.keys(DEFAULT_KEYMAP);

  it("accepts keymap actions and refuses the dangerous ones", () => {
    expect(actionProblem("checks.open", known)).toBeNull();
    expect(actionProblem("column.focusRight", known)).toBeNull();
    for (const a of BLOCKED_ACTIONS) {
      expect(known, `${a} is a real action`).toContain(a);
      expect(actionProblem(a, known)).toMatch(/cannot be triggered/);
    }
    // Self-upgrade has no action; its namespaces are refused even when "known".
    for (const a of ["upgrade.start", "app.restart"]) expect(actionProblem(a, [...known, a])).toMatch(/cannot be triggered/);
    const unknown = actionProblem("Ctrl+K V", known);
    expect(unknown).toMatch(/^unknown action/);
    expect(unknown).toContain("checks.open");
    expect(unknown).not.toContain("build.upload");
  });

  it("the Checks column is reachable by key, by kind and without a clash", () => {
    expect(DEFAULT_KEYMAP["checks.open"]).toBe("Ctrl+K /");
    expect(Object.values(DEFAULT_KEYMAP).filter((k) => k === "Ctrl+K /")).toHaveLength(1);
    expect(SINGLETON_KINDS).toContain("checks");
  });
});
