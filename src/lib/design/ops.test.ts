import { describe, expect, it } from "vitest";
import { newDesign, type DesignDoc, type Vec3 } from "./doc";
import {
  addObject,
  align,
  arrayLinear,
  arrayPolar,
  booleanOp,
  descendants,
  distribute,
  duplicate,
  group,
  History,
  mirror,
  removeObjects,
  reparent,
  setCallArg,
  setParam,
  setTransform,
  translate,
  ungroup,
  worldBounds,
  worldMatrix,
} from "./ops";
import { applyPoint } from "./math";

const close = (a: number[], b: number[], eps = 1e-6) => a.forEach((x, i) => expect(Math.abs(x - b[i])).toBeLessThan(eps));
const cube = (size: Vec3 = [10, 10, 10]) => ({ kind: "primitive" as const, shape: "cube" as const, params: { size, center: false } });

function three(): DesignDoc {
  let d = newDesign("t");
  for (const x of [0, 30, 100]) d = addObject(d, { source: cube(), transform: { position: [x, 0, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }, bounds: { min: [0, 0, 0], max: [10, 10, 10] } }).doc;
  return d;
}

describe("design ops", () => {
  it("adds objects with stable sequential ids and never mutates the input", () => {
    const d0 = newDesign("x");
    const { doc, id } = addObject(d0, { source: cube() });
    expect(id).toBe("o1");
    expect(d0.objects).toHaveLength(0);
    expect(addObject(doc, { source: cube() }).id).toBe("o2");
    expect(doc.objects[0].origin).toBe("manual");
  });

  it("moves, respecting move locks", () => {
    let d = three();
    d = setTransform(d, "o2", { locks: undefined });
    d = { ...d, objects: d.objects.map((o) => (o.id === "o2" ? { ...o, locks: { move: true } } : o)) };
    d = translate(d, ["o1", "o2"], [1, 2, 3]);
    expect(d.objects[0].transform.position).toEqual([1, 2, 3]);
    expect(d.objects[1].transform.position).toEqual([30, 0, 0]);
  });

  it("duplicates with descendants and fresh ids", () => {
    let d = three();
    const g = group(d, ["o1", "o2"], "pair");
    d = g.doc;
    const dup = duplicate(d, [g.id], [0, 20, 0]);
    expect(dup.ids).toHaveLength(1);
    const copy = dup.doc.objects.find((o) => o.id === dup.ids[0])!;
    expect(copy.transform.position).toEqual([0, 20, 0]);
    expect(descendants(dup.doc, copy.id)).toHaveLength(2);
    expect(new Set(dup.doc.objects.map((o) => o.id)).size).toBe(dup.doc.objects.length);
  });

  it("removes objects with their children, unless delete-locked", () => {
    let d = group(three(), ["o1", "o2"]).doc;
    const gid = d.objects.find((o) => o.source.kind === "group")!.id;
    expect(removeObjects(d, [gid]).objects.map((o) => o.id)).toEqual(["o3"]);
    d = { ...d, objects: d.objects.map((o) => (o.id === "o3" ? { ...o, locks: { delete: true } } : o)) };
    expect(removeObjects(d, ["o3"]).objects.some((o) => o.id === "o3")).toBe(true);
  });

  it("groups and ungroups keeping world positions", () => {
    let d = three();
    d = setTransform(d, "o1", { rotation: [0, 0, 30] });
    const before = applyPoint(worldMatrix(d, "o1"), [1, 2, 3]);
    const g = group(d, ["o1", "o2"]);
    // Grouping alone changes nothing in the world.
    close(applyPoint(worldMatrix(g.doc, "o1"), [1, 2, 3]), before);
    d = setTransform(g.doc, g.id, { position: [5, 5, 5], rotation: [0, 0, 90] });
    const moved = applyPoint(worldMatrix(d, "o1"), [1, 2, 3]);
    d = ungroup(d, g.id);
    expect(d.objects.some((o) => o.id === g.id)).toBe(false);
    // Ungroup bakes the group's transform into the children.
    close(applyPoint(worldMatrix(d, "o1"), [1, 2, 3]), moved);
    expect(d.objects.find((o) => o.id === "o1")!.parent).toBeUndefined();
  });

  it("reparents keeping the world pose and refuses cycles", () => {
    let d = three();
    const g = group(d, ["o2"]);
    d = setTransform(g.doc, g.id, { position: [100, 0, 0], rotation: [0, 0, 45] });
    const w = applyPoint(worldMatrix(d, "o1"), [0, 0, 0]);
    d = reparent(d, "o1", g.id);
    expect(d.objects.find((o) => o.id === "o1")!.parent).toBe(g.id);
    close(applyPoint(worldMatrix(d, "o1"), [0, 0, 0]), w);
    expect(reparent(d, g.id, "o1").objects.find((o) => o.id === g.id)!.parent).toBeUndefined();
  });

  it("aligns min, centre and max using bounds", () => {
    const d = three();
    const mins = align(d, ["o1", "o2", "o3"], "x", "max");
    for (const id of ["o1", "o2", "o3"]) expect(worldBounds(mins, id).max[0]).toBeCloseTo(110);
    const c = align(d, ["o1", "o2", "o3"], "y", "center");
    for (const id of ["o1", "o2", "o3"]) expect(worldBounds(c, id).min[1]).toBeCloseTo(0);
  });

  it("distributes centres evenly between the outer two", () => {
    const d = distribute(three(), ["o1", "o2", "o3"], "x");
    expect(d.objects[1].transform.position[0]).toBeCloseTo(50);
    expect(d.objects[0].transform.position[0]).toBe(0);
    expect(d.objects[2].transform.position[0]).toBe(100);
  });

  it("mirrors exactly, as a copy by default", () => {
    let d = three();
    d = setTransform(d, "o1", { position: [10, 2, 3], rotation: [10, 20, 30] });
    const m = mirror(d, ["o1"], "x", 0);
    expect(m.ids).toHaveLength(1);
    const a = m.doc.objects.find((o) => o.id === "o1")!;
    const b = m.doc.objects.find((o) => o.id === m.ids[0])!;
    const p = [1, 2, 3] as Vec3;
    const pa = applyPoint(worldMatrix(m.doc, a.id), p);
    const pb = applyPoint(worldMatrix(m.doc, b.id), p);
    close(pb, [-pa[0], pa[1], pa[2]]);
  });

  it("makes linear and polar arrays", () => {
    const lin = arrayLinear(three(), "o1", 4, [0, 15, 0]);
    expect(lin.ids).toHaveLength(3);
    expect(lin.doc.objects.find((o) => o.id === lin.ids[2])!.transform.position).toEqual([0, 45, 0]);
    let d = setTransform(three(), "o1", { position: [20, 0, 0] });
    const pol = arrayPolar(d, "o1", 4, { center: [0, 0, 0], axis: "z" });
    expect(pol.ids).toHaveLength(3);
    const second = pol.doc.objects.find((o) => o.id === pol.ids[0])!;
    close(second.transform.position, [0, 20, 0]);
    close(second.transform.rotation, [0, 0, 90]);
    d = pol.doc;
  });

  it("makes booleans as scene ops with the base first", () => {
    const r = booleanOp(three(), ["o2", "o1"], "difference");
    const g = r.doc.objects.find((o) => o.id === r.id)!;
    expect(g.source).toEqual({ kind: "group", op: "difference" });
    expect(r.doc.objects.filter((o) => o.parent === r.id).map((o) => o.id)).toEqual(["o2", "o1"]);
  });

  it("sets parameters on primitives and library calls", () => {
    expect(setCallArg('screw("M3", length=10)', "length", "12")).toBe('screw("M3", length=12)');
    expect(setCallArg("cuboid([5,5,5])", "rounding", "1")).toBe("cuboid([5,5,5], rounding=1)");
    expect(setCallArg("f(a=g(1,2), b=[1,2])", "b", "3")).toBe("f(a=g(1,2), b=3)");
    expect(setCallArg("thing()", "x", "1")).toBe("thing(x=1)");
    let d = setParam(three(), "o1", "size", [1, 2, 3]);
    expect((d.objects[0].source as { params: Record<string, unknown> }).params.size).toEqual([1, 2, 3]);
    d = addObject(d, { source: { kind: "library", name: "s", includes: [], call: "s(l=1)" } }).doc;
    d = setParam(d, "o4", "l", 5);
    expect((d.objects[3].source as { call: string }).call).toBe("s(l=5)");
  });

  it("undoes and redoes", () => {
    const h = new History<DesignDoc>();
    let d = three();
    h.push(d);
    d = translate(d, ["o1"], [5, 0, 0]);
    expect(h.canUndo).toBe(true);
    const back = h.undo(d)!;
    expect(back.objects[0].transform.position).toEqual([0, 0, 0]);
    const fwd = h.redo(back)!;
    expect(fwd.objects[0].transform.position).toEqual([5, 0, 0]);
    expect(h.redo(fwd)).toBeNull();
  });
});
