import { describe, expect, it } from "vitest";
import { includePath, insertionChanges, splitIncludes } from "./library.svelte";

/** Apply non-overlapping changes the way CodeMirror does (original positions, given order at ties). */
function apply(doc: string, changes: { from: number; insert: string }[]): string {
  let out = "";
  let last = 0;
  for (const c of [...changes].sort((a, b) => a.from - b.from)) {
    out += doc.slice(last, c.from) + c.insert;
    last = c.from;
  }
  return out + doc.slice(last);
}

describe("library insertion", () => {
  const inc = ["include <BOSL2/std.scad>", "include <BOSL2/gears.scad>"];

  it("adds missing includes after the include block and the part at the cursor", () => {
    const doc = "// case\ninclude <BOSL2/std.scad>\n\ncube(10);\n";
    const out = apply(doc, insertionChanges(doc, doc.length, "spur_gear(mod=2, teeth=20);", inc));
    expect(out).toBe("// case\ninclude <BOSL2/std.scad>\ninclude <BOSL2/gears.scad>\n\ncube(10);\n\nspur_gear(mod=2, teeth=20);\n");
  });

  it("puts includes at the top of a file without any, and handles an empty file", () => {
    const doc = "cube(5);";
    expect(apply(doc, insertionChanges(doc, doc.length, "x();", ["use <a/b.scad>"]))).toBe("use <a/b.scad>\n\ncube(5);\n\nx();\n");
    expect(apply("", insertionChanges("", 0, "screw(M3_cap_screw, 12);", ["include <NopSCADlib/core.scad>"]))).toBe("include <NopSCADlib/core.scad>\n\nscrew(M3_cap_screw, 12);\n");
  });

  it("puts the part at the end when the cursor is at the top or inside the include block", () => {
    const doc = "// enclosure\ninclude <BOSL2/std.scad>\n\ncuboid([60, 40, 3]);\n";
    const out = apply(doc, insertionChanges(doc, 0, "ball_bearing(BB608);", ["include <NopSCADlib/core.scad>"]));
    expect(out).toBe("// enclosure\ninclude <BOSL2/std.scad>\ninclude <NopSCADlib/core.scad>\n\ncuboid([60, 40, 3]);\n\nball_bearing(BB608);\n");
    const mid = "cube(1);\nsphere(2);\n";
    expect(apply(mid, insertionChanges(mid, 9, "x();", []))).toBe("cube(1);\nx();\nsphere(2);\n");
  });

  it("merges C++ and Python snippet headers into the file's own", () => {
    const main = "#include <Arduino.h>\n\nvoid setup() {}\nvoid loop() {}\n";
    const snip = splitIncludes("#include <esp_sleep.h>\n#include <Arduino.h>\n\nRTC_DATA_ATTR int n = 0;\n");
    expect(snip).toEqual({ includes: ["#include <esp_sleep.h>", "#include <Arduino.h>"], body: "RTC_DATA_ATTR int n = 0;\n" });
    expect(apply(main, insertionChanges(main, 0, snip.body, snip.includes))).toBe("#include <Arduino.h>\n#include <esp_sleep.h>\n\nvoid setup() {}\nvoid loop() {}\n\nRTC_DATA_ATTR int n = 0;\n");
    const py = "# board script\nimport time\n\nprint(1)\n";
    const p2 = splitIncludes("import network\nimport time\n\ndef connect():\n    pass\n");
    expect(apply(py, insertionChanges(py, py.length, p2.body, p2.includes))).toBe("# board script\nimport time\nimport network\n\nprint(1)\n\ndef connect():\n    pass\n");
    expect(includePath('#include "secrets.h"')).toBe("secrets.h");
    expect(includePath("from machine import Pin, I2C")).toBe("from machine import Pin, I2C");
  });

  it("does not repeat includes that are there (compared by path)", () => {
    const doc = "include <BOSL2/std.scad> // lib\ninclude   <BOSL2/gears.scad>\n";
    expect(insertionChanges(doc, doc.length, "y();", inc)).toEqual([{ from: doc.length, insert: "\ny();\n" }]);
    expect(includePath("use <MCAD/x.scad>;")).toBe("MCAD/x.scad");
    expect(includePath("cube(1);")).toBeNull();
  });
});
