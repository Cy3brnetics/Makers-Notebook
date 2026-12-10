import { describe, expect, it } from "vitest";
import { isOwnOutput, isPlaceableFile, relFrom, resolveFrom } from "./files";

describe("design files", () => {
  it("makes paths relative to the design's folder", () => {
    expect(relFrom("design", "design/bracket.scad")).toBe("bracket.scad");
    expect(relFrom("design", "cad/lid.stl")).toBe("../cad/lid.stl");
    expect(relFrom("", "cad/lid.stl")).toBe("cad/lid.stl");
    expect(relFrom("a/b", "a/c/x.scad")).toBe("../c/x.scad");
  });
  it("offers models and meshes, not generated files", () => {
    expect(isPlaceableFile("cad/lid.STL")).toBe(true);
    expect(isPlaceableFile("cad/case.scad")).toBe(true);
    expect(isPlaceableFile("design/.blade-part-ab12.scad")).toBe(false);
    expect(isPlaceableFile("notes.md")).toBe(false);
    expect(isOwnOutput("design/bench.scad", "design/bench.design.json")).toBe(true);
  });
  it("resolves design-relative paths back to project paths", () => {
    expect(resolveFrom("design", "../cad/lid.scad")).toBe("cad/lid.scad");
    expect(resolveFrom("design", "bracket.scad")).toBe("design/bracket.scad");
    expect(resolveFrom("", "../x.scad")).toBeNull();
    for (const [d, p] of [["a/b", "a/c/x.scad"], ["", "cad/lid.stl"]]) expect(resolveFrom(d, relFrom(d, p))).toBe(p);
  });
});
