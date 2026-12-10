import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { compileScad, GENERATED_HEADER, isGeneratedScad, partScad, partKey } from "./compile";
import { newDesign, parseDesign, scadPathFor, serializeDesign, type DesignDoc } from "./doc";
import { addObject } from "./ops";

const fixture = (name: string) => readFileSync(new URL(`../../../tests/fixtures/design/${name}`, import.meta.url), "utf8");

function sample(): DesignDoc {
  let d = newDesign("Demo");
  d = addObject(d, { source: { kind: "primitive", shape: "cube", params: { size: [20, 10, 2], center: false } }, name: "Plate" }).doc;
  d = addObject(d, {
    source: { kind: "library", lib: "BOSL2", name: "screw", includes: ["include <BOSL2/std.scad>", "include <BOSL2/screws.scad>"], call: 'screw("M3", length=10)' },
    transform: { position: [5, 5, 2], rotation: [0, 0, 0], scale: [1, 1, 1] },
    color: "#cccccc",
    origin: "ai",
  }).doc;
  d = addObject(d, {
    source: { kind: "library", lib: "BOSL2", name: "cuboid", includes: ["include <BOSL2/std.scad>"], call: "cuboid([5,5,5])" },
    transform: { position: [0, 0, 10], rotation: [0, 0, 45], scale: [1, 1, 2] },
    hidden: true,
  }).doc;
  return d;
}

describe("design compile", () => {
  it("writes a header, deduped sorted includes and transform wrappers", () => {
    const scad = compileScad(sample());
    expect(scad.startsWith(GENERATED_HEADER)).toBe(true);
    expect(isGeneratedScad(scad)).toBe(true);
    expect(isGeneratedScad("cube(1);")).toBe(false);
    expect(scad.match(/include <BOSL2\/std\.scad>/g)).toHaveLength(1);
    expect(scad.indexOf("include <BOSL2/screws.scad>")).toBeGreaterThan(scad.indexOf("include <BOSL2/std.scad>") - 100);
    expect(scad).toContain("cube([20, 10, 2], center = false);");
    expect(scad).toContain('color("#cccccc") translate([5, 5, 2]) screw("M3", length=10);');
    // Hidden objects are kept as background (%) so they never print.
    expect(scad).toContain("%translate([0, 0, 10]) rotate([0, 0, 45]) scale([1, 1, 2]) cuboid([5,5,5]);");
    expect(scad).toContain("// o2 screw (ai)");
  });

  it("is deterministic and round-trips through JSON", () => {
    const d = sample();
    const text = serializeDesign(d);
    const back = parseDesign(text);
    expect(serializeDesign(back)).toBe(text);
    expect(compileScad(back)).toBe(compileScad(d));
  });

  it("nests groups and booleans", () => {
    let d = newDesign("g");
    d = addObject(d, { source: { kind: "group", op: "difference" }, name: "Cut" }).doc;
    d = addObject(d, { source: { kind: "primitive", shape: "cube", params: { size: [10, 10, 10], center: true } }, parent: "o1" }).doc;
    d = addObject(d, { source: { kind: "primitive", shape: "cylinder", params: { h: 12, r: 2, center: true } }, parent: "o1" }).doc;
    const scad = compileScad(d);
    expect(scad).toContain("difference() {\n  // o2 cube\n  cube([10, 10, 10], center = true);\n  // o3 cylinder\n  cylinder(h = 12, r = 2, center = true, $fn = 48);\n}");
  });

  it("matches the shared golden file (the Rust compiler checks the same file)", () => {
    const doc = parseDesign(fixture("assembly.design.json"));
    expect(compileScad(doc)).toBe(fixture("assembly.scad"));
  });

  it("reads documents the Rust AI ops wrote and compiles them to the same bytes", () => {
    const doc = parseDesign(fixture("ai-ops.design.json"));
    expect(doc.objects.filter((o) => o.origin === "ai")).toHaveLength(3);
    expect(doc.animation?.couplings?.[0]).toMatchObject({ kind: "gear", ratio: -0.5 });
    expect(compileScad(doc)).toBe(fixture("ai-ops.scad"));
  });

  it("builds per-part sources for the mesh cache without the transform", () => {
    const d = sample();
    const p = partScad(d.objects[1]);
    expect(p).toBe('include <BOSL2/std.scad>\ninclude <BOSL2/screws.scad>\n\nscrew("M3", length=10);\n');
    // Moving a part does not change its cache key; changing its call does.
    const moved = { ...d.objects[1], transform: { ...d.objects[1].transform, position: [9, 9, 9] as [number, number, number] } };
    expect(partKey(moved)).toBe(partKey(d.objects[1]));
    expect(partKey({ ...d.objects[1], source: { ...d.objects[1].source, call: 'screw("M4", length=10)' } as typeof d.objects[1]["source"] })).not.toBe(partKey(d.objects[1]));
  });

  it("names the generated file beside the design", () => {
    expect(scadPathFor("cad/robot.design.json")).toBe("cad/robot.scad");
  });

  it("rejects malformed documents with a clear message", () => {
    expect(() => parseDesign("{}")).toThrow(/blade-design/);
    expect(() => parseDesign(JSON.stringify({ format: "blade-design", version: 1, objects: [{ id: "x" }] }))).toThrow(/source/);
  });
});

describe("file part customizer values", () => {
  it("assigns them after the include so they override the file's variables", () => {
    let d = newDesign("P");
    d = addObject(d, { source: { kind: "file", path: "case.scad", params: { w: 30, label: "A\"B", holes: true } } }).doc;
    const scad = compileScad(d);
    expect(scad).toContain("module blade_part_o1() {\n  include <case.scad>\n  holes = true;\n  label = \"A\\\"B\";\n  w = 30;\n}");
    expect(scad).toContain("blade_part_o1();");
    // A part's own preview uses a fixed module name, so two copies share one mesh.
    expect(partScad(d.objects[0])).toContain("module blade_part() {");
    // Survives a save/load round trip, and empty params vanish.
    expect(parseDesign(serializeDesign(d)).objects[0].source).toEqual({ kind: "file", path: "case.scad", params: { holes: true, label: 'A"B', w: 30 } });
    const plain = addObject(newDesign("Q"), { source: { kind: "file", path: "x.scad", params: {} } }).doc;
    expect(parseDesign(serializeDesign(plain)).objects[0].source).toEqual({ kind: "file", path: "x.scad" });
  });
});
