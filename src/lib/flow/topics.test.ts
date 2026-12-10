import { describe, expect, it } from "vitest";
import { cadRecompilePayload, desktopSwitchPayload, throttle } from "./topics";

describe("flow topics from the UI", () => {
  it("desktop switches are 1-based like Ctrl+K 1…9", () => {
    expect(desktopSwitchPayload(0, 2, "/p/bench")).toMatchObject({ from: 1, to: 3, project: "/p/bench" });
    expect(desktopSwitchPayload(2, 4, null).project).toBeNull();
  });

  it("CAD renders carry the file so file globs and filters work", () => {
    expect(cadRecompilePayload("cad/box.scad", false, 812, "wasm", 0, "syntax error")).toEqual({ file: "cad/box.scad", ok: false, ms: 812, engine: "wasm", triangles: 0, error: "syntax error" });
  });

  it("activity is reported at most once per window", () => {
    let t = 0;
    const due = throttle(20_000, () => t);
    expect(due()).toBe(true);
    t = 19_999;
    expect(due()).toBe(false);
    t = 20_000;
    expect(due()).toBe(true);
  });
});
