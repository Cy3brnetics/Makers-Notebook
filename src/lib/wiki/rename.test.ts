import { describe, expect, it } from "vitest";
import { diffSegments, summarize, targetPath, validateName } from "./rename";
import type { FileEdit, Plan } from "./types";

const edit = (source: string, project: string | null, path: string, links: number, allowed = true): FileEdit => ({
  source,
  source_name: source.toUpperCase(),
  project,
  path,
  allowed,
  links,
  changes: [{ line: 1, before: "[[Old]]", after: "[[New]]" }],
});

const plan = (edits: FileEdit[], blocked: FileEdit[] = []): Plan => ({
  kind: "rename",
  moves: [{ from: { source: "a", path: "Old.md" }, to: { source: "a", path: "New.md" }, stub: null }],
  creates: [],
  edits,
  blocked,
  warnings: [],
  summary: "",
  fingerprint: "f",
});

describe("rename preview", () => {
  it("builds the target path from a typed name", () => {
    expect(targetPath("guides/Old Page.md", "New Page", false)).toBe("guides/New Page.md");
    expect(targetPath("guides/Old-Page.md", "New Page", true)).toBe("guides/New-Page.md");
    expect(targetPath("guides/Old.md", "docs/Moved Here", true)).toBe("docs/Moved-Here.md");
    expect(targetPath("Old.md", "New.md", false)).toBe("New.md");
  });

  it("validates names", () => {
    expect(validateName("")).toBe("Enter a name");
    expect(validateName("a:b")).toMatch(/cannot contain/);
    expect(validateName("../x")).toMatch(/inside/);
    expect(validateName("/x")).toMatch(/inside/);
    expect(validateName("docs/Fine name")).toBeNull();
  });

  it("groups a multi-project plan, blocked sources last", () => {
    const s = summarize(plan([edit("a", "Robot", "Index.md", 2), edit("v", null, "Shared.md", 1), edit("a", "Robot", "B.md", 1)], [edit("b", "Rover", "Uses.md", 3, false)]));
    expect(s.groups.map((g) => [g.source, g.blocked, g.files.map((f) => f.path)])).toEqual([
      ["v", false, ["Shared.md"]],
      ["a", false, ["B.md", "Index.md"]],
      ["b", true, ["Uses.md"]],
    ]);
    expect([s.files, s.links, s.blockedFiles, s.blockedLinks, s.projects]).toEqual([3, 4, 1, 3, 3]);
    expect(s.canApply).toBe(true);
    expect(s.crossSource).toBe(true);
    const local = summarize(plan([edit("a", "Robot", "Index.md", 1)]));
    expect(local.crossSource).toBe(false);
  });

  it("splits changed lines into segments", () => {
    const d = diffSegments({ line: 3, before: "See [[Old Page|x]] here", after: "See [[New Page|x]] here" });
    expect(d.before).toEqual([
      { text: "See [[", kind: "same" },
      { text: "Old", kind: "del" },
      { text: " Page|x]] here", kind: "same" },
    ]);
    expect(d.after[1]).toEqual({ text: "New", kind: "add" });
    const same = diffSegments({ line: 1, before: "x", after: "x" });
    expect(same.before).toEqual([{ text: "x", kind: "same" }]);
  });
});
