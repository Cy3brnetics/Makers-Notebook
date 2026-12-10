import { describe, expect, it } from "vitest";
import { flatten, groupHits, highlight, move } from "./searchnav";
import type { Hit } from "./types";

const hit = (kind: "page" | "zim", source: string, project: string | null, title: string): Hit => ({
  kind,
  source,
  source_name: source,
  project,
  path: `${title}.md`,
  title,
  heading: null,
  line: null,
  snippet: "",
  score: 1,
  tier: 0,
  local_only: false,
  tags: [],
});

describe("cross-project search navigation", () => {
  it("groups by project/source in rank order", () => {
    const g = groupHits([hit("page", "a", "Robot", "A1"), hit("zim", "k", null, "Knot"), hit("page", "v", null, "V1"), hit("page", "a", "Robot", "A2")]);
    expect(g.map((x) => x.label)).toEqual(["Robot · a", "k (offline)", "v"]);
    expect(flatten(g).map((h) => h.title)).toEqual(["A1", "A2", "Knot", "V1"]);
  });

  it("moves the selection with arrows, pages, home and end", () => {
    expect(move(-1, "ArrowDown", 5)).toBe(0);
    expect(move(4, "ArrowDown", 5)).toBe(4);
    expect(move(0, "ArrowUp", 5)).toBe(0);
    expect(move(1, "PageDown", 20, 8)).toBe(9);
    expect(move(3, "Home", 5)).toBe(0);
    expect(move(0, "End", 5)).toBe(4);
    expect(move(2, "x", 0)).toBe(-1);
  });

  it("highlights query terms", () => {
    expect(highlight("The motor driver", "MOTOR")).toEqual([
      { text: "The ", hit: false },
      { text: "motor", hit: true },
      { text: " driver", hit: false },
    ]);
    expect(highlight("abc", "")).toEqual([{ text: "abc", hit: false }]);
    expect(highlight("a (bc)", "(bc")).toEqual([{ text: "a (", hit: false }, { text: "bc", hit: true }, { text: ")", hit: false }]);
  });
});
