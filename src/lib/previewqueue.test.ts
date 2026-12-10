import { describe, expect, it } from "vitest";
import { PreviewQueue, previewCall } from "./previewqueue";

describe("previewCall", () => {
  it("drops undef arguments so the library defaults apply", () => {
    expect(previewCall("nut(spec = undef, shape = undef, thickness = undef);")).toBe('nut(spec = "M3");');
    expect(previewCall("screw(spec = undef, head = undef, length = undef, l = undef);")).toBe('screw(spec = "M3", length = 10);');
    expect(previewCall("spur_gear(circ_pitch = undef, teeth = undef, mod = undef);")).toBe("spur_gear(teeth = 20, mod = 1);");
    expect(previewCall("metric_nut(center = undef, anchor = undef);")).toBe("metric_nut();");
    expect(previewCall('screw("M4", length = 12, head = undef, l = undef)')).toBe('screw("M4", length = 12);');
    expect(previewCall("cuboid([10, 5, 2], rounding = 1, anchor = undef);")).toBe("cuboid([10, 5, 2], rounding = 1);");
    expect(previewCall('text("a, b", size = undef)')).toBe('text("a, b", size = 10);');
  });
  it("leaves things it cannot parse alone", () => {
    expect(previewCall("translate([1,0,0]) cube(2);")).toBe("translate([1,0,0]) cube(2);");
  });
});

describe("PreviewQueue", () => {
  it("runs at most `limit` at once and skips dropped or duplicate keys", async () => {
    const q = new PreviewQueue(2);
    let running = 0;
    let peak = 0;
    const done: string[] = [];
    const job = (k: string) => async () => {
      running++;
      peak = Math.max(peak, running);
      await new Promise((r) => setTimeout(r, 5));
      running--;
      done.push(k);
    };
    for (const k of ["a", "b", "c", "d", "c"]) q.add(k, job(k));
    q.drop("d");
    await new Promise((r) => setTimeout(r, 40));
    expect(peak).toBe(2);
    expect(done.sort()).toEqual(["a", "b", "c"]);
    expect(q.pending).toBe(0);
  });
});
