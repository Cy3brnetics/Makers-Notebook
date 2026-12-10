import { describe, expect, it } from "vitest";
import type { OutlineNode } from "./api";
import { contains, layout, ROW_H } from "./mindmap";

const n = (line: number | null, text: string, children: OutlineNode[] = []): OutlineNode => ({
  line,
  text,
  kind: "heading",
  checked: null,
  children,
});

const tree = n(null, "", [n(0, "A", [n(1, "A1"), n(2, "A2")]), n(3, "B")]);

describe("mindmap layout", () => {
  it("gives leaves consecutive rows and centres parents", () => {
    const l = layout(tree, new Set());
    const by = (t: string) => l.nodes.find((x) => x.node.text === t)!;
    expect(by("A1").y).toBe(0);
    expect(by("A2").y).toBe(ROW_H);
    expect(by("B").y).toBe(2 * ROW_H);
    expect(by("A").y).toBe(ROW_H / 2);
    expect(l.edges).toHaveLength(4);
    expect(by("A1").x).toBeGreaterThan(by("A").x);
    expect(l.height).toBe(3 * ROW_H);
  });

  it("hides folded children and counts them", () => {
    const l = layout(tree, new Set([0]));
    expect(l.nodes.map((x) => x.node.text)).toEqual(["", "A", "B"]);
    expect(l.nodes[1].hiddenChildren).toBe(2);
  });

  it("detects containment for drag-and-drop", () => {
    expect(contains(tree.children[0], 2)).toBe(true);
    expect(contains(tree.children[0], 3)).toBe(false);
  });
});

it("lays out metadata and local thumbnails without altering source nodes", () => {
  const source = n(0, "Build @R-20 #blue [[Notes|spec]] ![front](img.png) ![[back.jpg]]");
  const node = layout(source, new Set()).nodes[0];
  expect(node.label).toBe("Build");
  expect(node.badges.map(({kind, label}) => [kind, label])).toEqual([
    ["part", "@R-20"], ["tag", "#blue"], ["wiki", "spec"], ["image", "front"], ["image", "back.jpg"],
  ]);
  expect(node.badges.at(-1)!.x + node.badges.at(-1)!.width).toBeLessThan(node.width);
  expect(source.text).toContain("[[Notes|spec]]");
  expect(layout(n(1, "![x](https://example.com/i.png)"), new Set()).nodes[0].badges).toEqual([]);
});
