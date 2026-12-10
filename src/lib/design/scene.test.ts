import { describe, expect, it } from "vitest";
import { newDesign } from "./doc";
import { addObject, booleanOp, group } from "./ops";
import { toRender, animatedIds, buildItems, inRect, needed, pivotOf } from "./scene";
import { partKey, hashText, subtreeScad } from "./compile";
import { rotateAbout } from "./presets";

const cube = { kind: "primitive" as const, shape: "cube" as const, params: { size: [10, 10, 10] } };

function doc() {
  let d = newDesign("s");
  for (let i = 0; i < 3; i++) d = addObject(d, { source: cube, transform: { position: [i * 20, 0, 0], rotation: [0, 0, 0], scale: [1, 1, 1] } }).doc;
  return d;
}

describe("scene items", () => {
  it("draws leaves with their mesh key, colour and selection; groups draw nothing themselves", () => {
    const d = group(doc(), ["o1", "o2"]).doc;
    const items = buildItems(d, { selection: ["o1"] });
    expect(items.map((i) => i.id)).toEqual(["o1", "o2", "o3"]);
    expect(items[0].key).toBe(partKey(d.objects.find((o) => o.id === "o1")!));
    expect(items[0].selected && items[0].dynamic).toBe(true);
    expect(items[1].dynamic).toBe(false);
  });

  it("hides, isolates and selects a group's children with the group", () => {
    const g = group(doc(), ["o1", "o2"]);
    const items = buildItems(g.doc, { selection: [g.id], hidden: new Set(["o3"]) });
    expect(items.find((i) => i.id === "o3")!.visible).toBe(false);
    expect(items.filter((i) => i.selected).map((i) => i.id)).toEqual(["o1", "o2"]);
    const iso = buildItems(g.doc, { selection: [], isolate: new Set(["o3"]) });
    expect(iso.filter((i) => i.visible).map((i) => i.id)).toEqual(["o3"]);
  });

  it("shows a boolean's result when ready, and its parts with ghost cutters while dragging", () => {
    const r = booleanOp(doc(), ["o1", "o2"], "difference");
    const key = hashText(subtreeScad(r.doc, r.id));
    const pending = buildItems(r.doc, { selection: [] });
    expect(pending.find((i) => i.id === "o2")!.ghost).toBe(true);
    expect(pending.find((i) => i.id === "o1")!.ghost).toBeFalsy();
    const ready = buildItems(r.doc, { selection: [], ready: new Set([key]) });
    expect(ready.map((i) => i.id)).toEqual([r.id, "o3"]);
    expect(ready[0].key).toBe(key);
    const drag = buildItems(r.doc, { selection: ["o2"], ready: new Set([key]), dragging: true });
    expect(drag.map((i) => i.id)).toContain("o2");
    // What to render: leaves and boolean results, each once.
    const n = needed(r.doc);
    expect(n.map((x) => x.key)).toContain(key);
    expect(new Set(n.map((x) => x.key)).size).toBe(n.length);
  });

  it("marks animated objects (tracks and joints, with their children) as moving", () => {
    const d = rotateAbout(group(doc(), ["o2"]).doc, "o4", { turns: 1 });
    expect([...animatedIds(d)].sort()).toEqual(["o2", "o4"]);
    expect(buildItems(d, { selection: [], playing: true }).find((i) => i.id === "o2")!.dynamic).toBe(true);
  });

  it("finds the gizmo pivot and box-selects by projected centre", () => {
    expect(pivotOf(doc(), ["o2"])).toEqual([20, 0, 0]);
    expect(pivotOf(doc(), [])).toBeNull();
    expect(inRect({ x: 5, y: 5 }, { x0: 10, y0: 10, x1: 0, y1: 0 })).toBe(true);
    expect(inRect({ x: 15, y: 5 }, { x0: 0, y0: 0, x1: 10, y1: 10 })).toBe(false);
  });
});

describe("toRender", () => {
  it("asks for each mesh once, however often the scene changes", () => {
    const want = [
      { key: "a", source: "cube(1);", id: "o1" },
      { key: "b", source: "sphere(1);", id: "o2" },
      { key: "c", source: "cylinder(1);", id: "o3" },
    ];
    const inflight = new Set<string>();
    const first = toRender(want, new Set(), new Map(), inflight);
    expect(first.map((n) => n.key)).toEqual(["a", "b", "c"]);
    for (const n of first) inflight.add(n.key);
    // A doc change (e.g. cached bounds) re-runs the scan: nothing is asked for twice.
    expect(toRender(want, new Set(), new Map(), inflight)).toEqual([]);
    inflight.delete("a");
    expect(toRender(want, new Set(["a"]), new Map([["b", "failed"]]), new Set(["c"]))).toEqual([]);
  });
});
