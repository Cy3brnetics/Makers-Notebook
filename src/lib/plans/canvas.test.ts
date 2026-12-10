import { describe, expect, it } from "vitest";
import type { CanvasNode } from "../plansapi";
import { simplify } from "../md/sketch";
import { borderPoint, drawOrder, edgeLine, finishStroke, fitView, hitTest, inkHex, inMarquee, stickyFill, toScreen, toWorld, wheelFactor, zoomAt, MAX_ZOOM, MIN_ZOOM } from "./canvas";

const node = (id: string, kind: CanvasNode["kind"], x: number, y: number, w = 100, h = 50, z = 0, data: unknown = null): CanvasNode => ({ id, kind, text: id, rect: { x, y, w, h }, z, color: null, group: null, auto: false, who: null, state: null, data });

describe("whiteboard viewport", () => {
  it("maps screen and world both ways with zoom and pan", () => {
    const vp = { panX: 30, panY: -20, zoom: 2 };
    expect(toScreen(vp, 10, 5)).toEqual([50, -10]);
    expect(toWorld(vp, 50, -10)).toEqual([10, 5]);
    const [wx, wy] = toWorld(vp, 123.4, 56.7);
    const [sx, sy] = toScreen(vp, wx, wy);
    expect(sx).toBeCloseTo(123.4);
    expect(sy).toBeCloseTo(56.7);
  });

  it("zooms about the pointer and clamps", () => {
    const vp = { panX: 10, panY: 20, zoom: 1 };
    const before = toWorld(vp, 200, 150);
    const z = zoomAt(vp, 200, 150, 2);
    expect(z.zoom).toBe(2);
    const after = toWorld(z, 200, 150);
    expect(after[0]).toBeCloseTo(before[0]);
    expect(after[1]).toBeCloseTo(before[1]);
    expect(zoomAt(vp, 0, 0, 1000).zoom).toBe(MAX_ZOOM);
    expect(zoomAt(vp, 0, 0, 0.0001).zoom).toBe(MIN_ZOOM);
    expect(wheelFactor(100) * wheelFactor(-100)).toBeCloseTo(1);
    expect(wheelFactor(100)).toBeLessThan(1);
  });

  it("fits content into the view", () => {
    const vp = fitView([{ x: 0, y: 0, w: 1000, h: 500 }], 540, 290, 20);
    expect(vp.zoom).toBeCloseTo(0.5);
    const [x0, y0] = toScreen(vp, 0, 0);
    const [x1, y1] = toScreen(vp, 1000, 500);
    expect(x0).toBeCloseTo(20);
    expect(x1).toBeCloseTo(520);
    expect((y0 + y1) / 2).toBeCloseTo(145);
    expect(fitView([{ x: 0, y: 0, w: 10, h: 10 }], 500, 500).zoom).toBe(1);
    expect(fitView([], 500, 500).zoom).toBe(1);
  });
});

describe("whiteboard strokes", () => {
  it("simplifies with the sketch pad's algorithm at about a pixel of tolerance", () => {
    const screen: [number, number][] = Array.from({ length: 50 }, (_, i) => [i * 2, 100 + (i % 2) * 0.2]);
    const vp = { panX: 0, panY: 0, zoom: 1 };
    const pts = finishStroke(screen, vp);
    expect(pts).toEqual(simplify(screen, 0.9).map(([x, y]) => [Math.round(x * 10) / 10, Math.round(y * 10) / 10]));
    expect(pts.length).toBe(2);
    // At zoom 2 the same screen path lands in world units, half the size.
    const z2 = finishStroke([[0, 0], [100, 0], [100, 100]], { panX: 0, panY: 0, zoom: 2 });
    expect(z2).toEqual([[0, 0], [50, 0], [50, 50]]);
  });

  it("hits strokes near their line only", () => {
    const s = node("b1", "stroke", 0, 0, 100, 100, 0, { points: [[0, 0], [100, 100]], width: 2 });
    expect(hitTest([s], 50, 51)?.id).toBe("b1");
    expect(hitTest([s], 90, 10)).toBeNull();
  });
});

describe("whiteboard hit tests and edges", () => {
  const frame = node("b9", "frame", -50, -50, 400, 300, -1);
  const step = node("s1", "step", 0, 0);
  const sticky = node("b2", "sticky", 50, 20, 100, 50, 3);
  it("picks the topmost node; frames only by title or border", () => {
    expect(hitTest([frame, step, sticky], 60, 30)?.id).toBe("s1");
    expect(hitTest([frame, sticky], 60, 30)?.id).toBe("b2");
    expect(hitTest([frame], 100, 100)).toBeNull();
    expect(hitTest([frame], 0, -40)?.id).toBe("b9");
    expect(drawOrder([sticky, step, frame]).map((n) => n.id)).toEqual(["b9", "b2", "s1"]);
  });

  it("selects nodes wholly inside a marquee in any drag direction", () => {
    expect(inMarquee([step, sticky], [200, 100], [-10, -10]).map((n) => n.id)).toEqual(["s1", "b2"]);
    expect(inMarquee([step, sticky], [-10, -10], [120, 60]).map((n) => n.id)).toEqual(["s1"]);
  });

  it("draws depends_on from the prerequisite to the waiting step", () => {
    const a = node("s1", "step", 0, 0, 100, 50);
    const b = node("s2", "step", 300, 0, 100, 50);
    const byId = new Map([a, b].map((n) => [n.id, n]));
    // s2 depends on s1: the arrow starts at s1's right edge and ends at s2's left edge.
    expect(edgeLine({ from: "s2", to: "s1", kind: "depends_on", label: "" }, byId)).toEqual({ x1: 100, y1: 25, x2: 300, y2: 25 });
    expect(edgeLine({ from: "s1", to: "s2", kind: "relates", label: "" }, byId)).toEqual({ x1: 100, y1: 25, x2: 300, y2: 25 });
    expect(edgeLine({ from: "s1", to: "s9", kind: "relates", label: "" }, byId)).toBeNull();
    expect(borderPoint({ x: 0, y: 0, w: 100, h: 50 }, 50, 500)).toEqual([50, 50]);
  });

  it("colours from the palette, legible in every design", () => {
    expect(inkHex("blue")).toBe("#0969da");
    expect(inkHex("black")).toBe("var(--fg)");
    expect(inkHex("javascript:alert(1)")).toBe("var(--fg)");
    expect(stickyFill("green")).toContain("var(--panel)");
  });
});
