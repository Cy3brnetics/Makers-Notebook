import { describe, expect, it } from "vitest";
import { headingLevel, linkAt, locate, setHeading, table, taskState, toggleTask, toggleWrap } from "./mdedit";

describe("markdown editing helpers", () => {
  it("wraps and unwraps", () => {
    expect(toggleWrap("word", "**")).toBe("**word**");
    expect(toggleWrap("**word**", "**")).toBe("word");
    expect(toggleWrap("", "`")).toBe("``");
  });

  it("toggles tasks", () => {
    expect(toggleTask("- [ ] solder")).toBe("- [x] solder");
    expect(toggleTask("  * [X] done")).toBe("  * [ ] done");
    expect(toggleTask("1. item")).toBe("1. [ ] item");
    expect(toggleTask("  plain")).toBe("  - [ ] plain");
    expect(taskState("- [x] a")).toBe("done");
    expect(taskState("- a")).toBeNull();
  });

  it("sets headings", () => {
    expect(setHeading("## Title", 1)).toBe("# Title");
    expect(setHeading("Title", 3)).toBe("### Title");
    expect(setHeading("### Title", 0)).toBe("Title");
    expect(headingLevel("#### x")).toBe(4);
    expect(headingLevel("#nope")).toBe(0);
  });

  it("finds links under the cursor", () => {
    const l = "See [[Power supply|psu]] and [docs](docs/a.md) or https://x.org/y.";
    expect(linkAt(l, 8)).toEqual({ kind: "wiki", target: "Power supply" });
    expect(linkAt(l, 32)).toEqual({ kind: "md", target: "docs/a.md" });
    expect(linkAt(l, 55)).toEqual({ kind: "url", target: "https://x.org/y." });
    expect(linkAt(l, 1)).toBeNull();
  });

  it("builds tables and locates double-clicked words", () => {
    expect(table(2, 1)).toBe("| Column 1 | Column 2 |\n| --- | --- |\n|     |     |");
    const lines = ["# Title", "", "- [ ] solder the regulator", "next"];
    expect(locate(lines, 2, 3, "regulator")).toEqual({ line: 2, col: 17 });
    expect(locate(lines, 0, 1, "")).toEqual({ line: 0, col: 2 });
    expect(locate(lines, 2, 3, "")).toEqual({ line: 2, col: 6 });
  });
});
