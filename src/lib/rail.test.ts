import { describe, expect, it } from "vitest";
import { DEFAULT_PINS, parsePins, railLayout, togglePin } from "./rail";

const items = [
  { action: "files.toggle", group: "Project" },
  { action: "plans.open", group: "Plan" },
  { action: "wiki.open", group: "Plan" },
  { action: "chat.open", group: "AI" },
  { action: "runs.open", group: "AI" },
  { action: "keys.open", group: "Keep" },
];
const known = items.map((i) => i.action);

describe("railLayout", () => {
  it("shows pins, then open unpinned tools, then groups in rail order", () => {
    const open = new Set(["runs.open", "plans.open"]);
    const l = railLayout(items, ["plans.open", "chat.open"], (it) => open.has(it.action));
    expect(l.pinned.map((i) => i.action)).toEqual(["plans.open", "chat.open"]);
    expect(l.open.map((i) => i.action)).toEqual(["runs.open"]);
    expect(l.groups.map((g) => [g.name, g.items.length, g.active])).toEqual([
      ["Project", 1, false],
      ["Plan", 2, true],
      ["AI", 2, true],
      ["Keep", 1, false],
    ]);
  });

  it("is much shorter than one key per tool", () => {
    const l = railLayout(items, [], () => false);
    expect(l.pinned.length + l.open.length + l.groups.length).toBeLessThan(items.length);
  });
});

describe("pins", () => {
  it("defaults when nothing is stored or the value is broken", () => {
    expect(parsePins(null, known)).toEqual(DEFAULT_PINS.filter((a) => known.includes(a)));
    expect(parsePins("{oops", known)).toEqual(parsePins(null, known));
  });
  it("drops unknown and duplicate actions", () => {
    expect(parsePins(JSON.stringify(["wiki.open", "gone.open", "wiki.open", 3]), known)).toEqual(["wiki.open"]);
  });
  it("toggles", () => {
    expect(togglePin(["a"], "b")).toEqual(["a", "b"]);
    expect(togglePin(["a", "b"], "a")).toEqual(["b"]);
  });
});
