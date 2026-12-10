import { describe, expect, it } from "vitest";
import { newDesign, type DesignDoc } from "./doc";
import { addObject } from "./ops";
import { applyPoint } from "./math";
import { ease, EASINGS, evaluate, sampleTrack, teethOf } from "./anim";
import { beltDrive, explode, gearPair, hinge, linearSlide, rotateAbout, turntable } from "./presets";
import { solve } from "./kin";

const close = (a: number[], b: number[], eps = 1e-6) => a.forEach((x, i) => expect(Math.abs(x - b[i])).toBeLessThan(eps));

function two(): DesignDoc {
  let d = newDesign("a");
  d = addObject(d, { source: { kind: "primitive", shape: "cube", params: { size: [10, 10, 10], center: true } }, transform: { position: [-20, 0, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }, bounds: { min: [-5, -5, -5], max: [5, 5, 5] } }).doc;
  d = addObject(d, { source: { kind: "primitive", shape: "cube", params: { size: [10, 10, 10], center: true } }, transform: { position: [20, 0, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }, bounds: { min: [-5, -5, -5], max: [5, 5, 5] } }).doc;
  return d;
}

describe("easing and sampling", () => {
  it("has the preset curves with fixed ends", () => {
    for (const e of EASINGS) {
      expect(ease(e, 0)).toBeCloseTo(0);
      expect(ease(e, 1)).toBeCloseTo(1);
    }
    expect(ease("linear", 0.25)).toBe(0.25);
    expect(ease("ease-in", 0.5)).toBeLessThan(0.5);
    expect(ease("ease-out", 0.5)).toBeGreaterThan(0.5);
    expect(ease("step", 0.99)).toBe(0);
  });

  it("samples numbers, vectors, booleans and colours", () => {
    const keys = [
      { t: 0, value: [0, 0, 0] },
      { t: 2, value: [10, 20, 0], ease: "linear" as const },
    ];
    expect(sampleTrack(keys, 1)).toEqual([5, 10, 0]);
    expect(sampleTrack(keys, -1)).toEqual([0, 0, 0]);
    expect(sampleTrack(keys, 5)).toEqual([10, 20, 0]);
    expect(sampleTrack([{ t: 0, value: true }, { t: 1, value: false }], 0.5)).toBe(true);
    expect(sampleTrack([{ t: 0, value: "#000000" }, { t: 1, value: "#ffffff", ease: "linear" as const }], 0.5)).toBe("#808080");
  });
});

describe("motion presets and the kinematic solver", () => {
  it("explodes along each part's offset from the centre and assembles back", () => {
    const d = explode(two(), { factor: 1, duration: 2 });
    const mid = evaluate(d, 1);
    close(mid.objects.get("o1")!.position!, [-40, 0, 0]);
    close(mid.objects.get("o2")!.position!, [40, 0, 0]);
    const end = evaluate(d, 2);
    close(end.objects.get("o1")!.position!, [-20, 0, 0]);
  });

  it("orbits the camera for a turntable", () => {
    const d = turntable(two(), { duration: 4, radius: 100, height: 50 });
    const a = evaluate(d, 0).camera!;
    const b = evaluate(d, 1).camera!;
    close(a.position, [100, 0, 50]);
    close(b.position, [0, 100, 50], 1e-3);
    close(a.target, [0, 0, 0]);
  });

  it("rotates about an axis through a pivot", () => {
    const d = rotateAbout(two(), "o2", { axis: [0, 0, 1], pivot: [0, 0, 0], turns: 1, duration: 4 });
    const s = solve(d, evaluate(d, 1).joints);
    close(applyPoint(s.get("o2")!, [20, 0, 0]), [0, 20, 0], 1e-6);
  });

  it("slides linearly and clamps to joint limits", () => {
    let d = linearSlide(two(), "o1", { axis: [1, 0, 0], distance: 30, duration: 2 });
    const j = d.joints![0];
    expect(j.kind).toBe("prismatic");
    const s = solve(d, new Map([[j.id, 100]]));
    close(applyPoint(s.get("o1")!, [0, 0, 0]), [30, 0, 0]);
    d = { ...d, joints: d.joints!.map((x) => ({ ...x, min: 0, max: 10 })) };
    close(applyPoint(solve(d, new Map([[j.id, 100]])).get("o1")!, [0, 0, 0]), [10, 0, 0]);
  });

  it("meshes a gear pair from tooth counts", () => {
    let d = newDesign("g");
    const lib = (teeth: number) => ({ kind: "library" as const, name: "spur_gear", includes: [], call: `spur_gear(mod=1, teeth=${teeth})` });
    d = addObject(d, { source: lib(10) }).doc;
    d = addObject(d, { source: lib(30), transform: { position: [20, 0, 0], rotation: [0, 0, 0], scale: [1, 1, 1] } }).doc;
    expect(teethOf(d.objects[0])).toBe(10);
    d = gearPair(d, "o1", "o2", { turns: 3, duration: 3 });
    const ev = evaluate(d, 1);
    const ja = d.joints!.find((j) => j.child === "o1")!;
    const jb = d.joints!.find((j) => j.child === "o2")!;
    expect(ev.joints.get(ja.id)).toBeCloseTo(360);
    expect(ev.joints.get(jb.id)).toBeCloseTo(-120);
  });

  it("drives a carriage from a lead screw's rotation and pitch", () => {
    const d = beltDrive(two(), "o1", "o2", { pitch: 8, axis: [1, 0, 0], turns: 5, duration: 5 });
    const ev = evaluate(d, 2);
    const slide = d.joints!.find((j) => j.child === "o2")!;
    expect(ev.joints.get(slide.id)).toBeCloseTo(16);
    close(applyPoint(solve(d, ev.joints).get("o2")!, [20, 0, 0]), [36, 0, 0]);
  });

  it("opens and closes a hinge within its limits", () => {
    const d = hinge(two(), "o2", { pivot: [15, 0, 5], axis: [0, 1, 0], angle: 110, duration: 2 });
    const j = d.joints![0];
    expect([j.min, j.max]).toEqual([0, 110]);
    expect(evaluate(d, 1).joints.get(j.id)).toBeCloseTo(110);
    expect(evaluate(d, 2).joints.get(j.id)).toBeCloseTo(0);
  });

  it("solves parent/child chains in a fixed order", () => {
    let d = rotateAbout(two(), "o1", { axis: [0, 0, 1], pivot: [0, 0, 0], turns: 1, duration: 4 });
    // o2 rides on o1 and also slides along its own X.
    d = linearSlide(d, "o2", { axis: [1, 0, 0], distance: 10, duration: 4, parent: "o1" });
    const vals = new Map<string, number>([[d.joints![0].id, 90], [d.joints![1].id, 10]]);
    const s = solve(d, vals);
    // slide +10 in X: (30,0,0); then rotate 90° about Z at the origin: (0,30,0)
    close(applyPoint(s.get("o2")!, [20, 0, 0]), [0, 30, 0]);
    expect(solve(d, vals).get("o2")).toEqual(s.get("o2"));
  });
});

import { removeTrack, setCameraKey, setKey } from "./presets";

describe("keyframe editing", () => {
  it("adds, replaces and removes keys", () => {
    let d = setKey(two(), "o1", "position", 0, [0, 0, 0]);
    d = setKey(d, "o1", "position", 2, [10, 0, 0], "linear");
    d = setKey(d, "o1", "position", 2, [20, 0, 0], "linear");
    expect(d.animation!.tracks[0].keys.map((k) => k.t)).toEqual([0, 2]);
    expect(evaluate(d, 1).objects.get("o1")!.position).toEqual([10, 0, 0]);
    d = setCameraKey(d, 0, [100, 0, 0], [0, 0, 0]);
    d = setCameraKey(d, 4, [0, 100, 0], [0, 0, 0]);
    expect(d.animation!.duration).toBe(4);
    expect(evaluate(d, 4).camera!.position).toEqual([0, 100, 0]);
    expect(removeTrack(d, "o1", "position").animation!.tracks).toHaveLength(0);
  });
});
