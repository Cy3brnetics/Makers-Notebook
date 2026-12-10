import { describe, expect, it } from "vitest";
import type { MindNode, MindTree } from "../plansapi";
import { isCollapsed, layoutMind, neighbours, NODE_H } from "./mindlayout";

const n = (id: string, depth: number, children: MindNode[] = [], extra: Partial<MindNode> = {}): MindNode => ({ id, title: `Node ${id}`, who: "human", state: "todo", side: null, depth, order: 0, collapsed: false, children, ...extra });
const tree: MindTree = {
  root: {
    ...n("goal", 0, [
      n("s1", 1, [n("s4", 2), n("s5", 2), n("s6", 2)], { side: "right" }),
      n("s2", 1, [n("s7", 2)], { side: "left" }),
      n("s3", 1, [], { side: "right" }),
    ]),
    who: null,
    state: null,
  },
};

const overlap = (a: { x: number; y: number; w: number; h: number }, b: typeof a) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

describe("mind map layout", () => {
  it("is deterministic", () => {
    expect(layoutMind(tree)).toEqual(layoutMind(structuredClone(tree)));
  });

  it("puts the goal in the middle and branches on their sides", () => {
    const l = layoutMind(tree);
    const at = (id: string) => l.nodes.find((x) => x.id === id)!;
    expect(at("goal").x + at("goal").w / 2).toBeCloseTo(0);
    expect(at("goal").y + NODE_H / 2).toBeCloseTo(0);
    expect(at("s1").x).toBeGreaterThan(0);
    expect(at("s2").x + at("s2").w).toBeLessThan(at("goal").x);
    expect(at("s4").x).toBeGreaterThan(at("s1").x + at("s1").w);
    expect(at("s7").x + at("s7").w).toBeLessThan(at("s2").x);
    // Siblings keep their order top to bottom.
    expect(at("s4").y).toBeLessThan(at("s5").y);
    expect(at("s1").y).toBeLessThan(at("s3").y);
    // A parent sits centred on its children.
    expect(at("s1").y).toBeCloseTo(at("s5").y);
  });

  it("never overlaps nodes", () => {
    const l = layoutMind(tree);
    for (let i = 0; i < l.nodes.length; i++) for (let j = i + 1; j < l.nodes.length; j++) expect(overlap(l.nodes[i], l.nodes[j])).toBe(false);
    expect(l.links).toHaveLength(l.nodes.length - 1);
    expect(l.bounds.w).toBeGreaterThan(0);
  });

  it("hides collapsed branches; the user's choice beats the hint", () => {
    const user = new Map([["s1", true]]);
    const l = layoutMind(tree, user);
    expect(l.nodes.some((x) => x.id === "s4")).toBe(false);
    expect(l.nodes.find((x) => x.id === "s1")?.collapsed).toBe(true);
    const hinted: MindNode = n("s9", 1, [n("s10", 2)], { collapsed: true });
    expect(isCollapsed(hinted, new Map())).toBe(true);
    expect(isCollapsed(hinted, new Map([["s9", false]]))).toBe(false);
    // Leaves and the root never collapse.
    expect(isCollapsed(n("x", 2, [], { collapsed: true }), new Map())).toBe(false);
  });

  it("alternates sides without a hint", () => {
    const t: MindTree = { root: n("goal", 0, [n("s1", 1), n("s2", 1), n("s3", 1)]) };
    const l = layoutMind(t);
    expect(l.nodes.filter((x) => x.side === "right").map((x) => x.id)).toEqual(["s1", "s3"]);
    expect(l.nodes.filter((x) => x.side === "left").map((x) => x.id)).toEqual(["s2"]);
  });

  it("finds neighbours for keyboard navigation", () => {
    const l = layoutMind(tree);
    expect(neighbours(l, "s5")).toEqual({ parent: "s1", firstChild: null, prev: "s4", next: "s6" });
    expect(neighbours(l, "s1").next).toBe("s3");
    expect(neighbours(l, "goal").firstChild).toBe("s1");
  });
});
