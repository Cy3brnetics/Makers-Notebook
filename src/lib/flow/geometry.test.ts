import { describe, expect, it } from "vitest";
import { edgePath, edgePoints, inPortPos, nodeAt, nodeHeight, outPortPos, pointOnCubic, NODE_W } from "./geometry";
import type { FlowNode } from "./types";

const n = (id: string, type: string, x: number, y: number, params: FlowNode["params"] = {}): FlowNode => ({ id, type, position: [x, y], params });

describe("flow canvas geometry", () => {
  it("sizes nodes by their ports", () => {
    const iff = n("i", "logic.if", 0, 0);
    const sw = n("s", "logic.switch", 0, 0, { cases: ["a", "b", "c", "d"] });
    expect(nodeHeight(sw)).toBeGreaterThan(nodeHeight(iff));
  });

  it("places ports on the sides", () => {
    const a = n("a", "data.compute", 100, 50);
    const [ix, iy] = inPortPos(a, "in");
    const [ox, oy] = outPortPos(a, "out");
    expect(ix).toBe(100);
    expect(ox).toBe(100 + NODE_W);
    expect(iy).toBeGreaterThan(50);
    expect(oy).toBe(iy);
    const sw = n("s", "logic.switch", 0, 0, { cases: ["x", "y"] });
    expect(outPortPos(sw, "y")[1]).toBeGreaterThan(outPortPos(sw, "x")[1]);
    expect(outPortPos(sw, "default")[1]).toBeGreaterThan(outPortPos(sw, "y")[1]);
  });

  it("draws wires as Bezier curves and finds points along them", () => {
    const a = n("a", "data.compute", 0, 0);
    const b = n("b", "human.notify", 400, 100);
    const pts = edgePoints(a, "out", b, "in");
    const d = edgePath(pts);
    expect(d.startsWith(`M ${pts[0][0]} ${pts[0][1]} C`)).toBe(true);
    expect(d.endsWith(`${pts[3][0]} ${pts[3][1]}`)).toBe(true);
    expect(pointOnCubic(pts, 0)).toEqual(pts[0]);
    const end = pointOnCubic(pts, 1);
    expect(end[0]).toBeCloseTo(pts[3][0]);
    expect(end[1]).toBeCloseTo(pts[3][1]);
    // a loop-back wire bends out to the right and back
    const back = edgePoints(b, "out", a, "in");
    expect(back[1][0]).toBeGreaterThan(back[0][0]);
    expect(back[2][0]).toBeLessThan(back[3][0]);
  });

  it("hit-tests nodes, topmost last", () => {
    const nodes = [n("a", "data.compute", 0, 0), n("b", "data.compute", 50, 10)];
    expect(nodeAt(nodes, 60, 20)?.id).toBe("b");
    expect(nodeAt(nodes, 5, 5)?.id).toBe("a");
    expect(nodeAt(nodes, -50, -50)).toBeUndefined();
  });
});
