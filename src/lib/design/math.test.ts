import { describe, expect, it } from "vitest";
import { applyPoint, axisAngle, composeTRS, decompose, eulerFromMatrix, identity, invert, multiply, num, transformBox } from "./math";

const close = (a: number[], b: number[], eps = 1e-6) => {
  expect(a.length).toBe(b.length);
  a.forEach((x, i) => expect(Math.abs(x - b[i])).toBeLessThan(eps));
};

describe("design math", () => {
  it("formats numbers the same way as the Rust compiler", () => {
    expect(num(0)).toBe("0");
    expect(num(-0)).toBe("0");
    expect(num(1)).toBe("1");
    expect(num(1.5)).toBe("1.5");
    expect(num(1 / 3)).toBe("0.3333");
    expect(num(-2.00005)).toBe("-2.0001");
    expect(num(0.00004)).toBe("0");
    expect(num(123456.78)).toBe("123456.78");
    expect(num(NaN)).toBe("0");
  });

  it("composes translate * rotate(z*y*x) * scale like OpenSCAD", () => {
    // rotate([0,0,90]) maps +X to +Y; then translate.
    const m = composeTRS([10, 0, 0], [0, 0, 90], [2, 1, 1]);
    close(applyPoint(m, [1, 0, 0]), [10, 2, 0]);
    // rotate([90,0,0]) then nothing: +Y goes to +Z.
    close(applyPoint(composeTRS([0, 0, 0], [90, 0, 0], [1, 1, 1]), [0, 1, 0]), [0, 0, 1]);
    // X first, then Z: [0,1,0] -> X90 -> [0,0,1] -> Z90 -> [0,0,1]
    close(applyPoint(composeTRS([0, 0, 0], [90, 0, 90], [1, 1, 1]), [0, 1, 0]), [0, 0, 1]);
    close(applyPoint(composeTRS([0, 0, 0], [90, 0, 90], [1, 1, 1]), [1, 0, 0]), [0, 1, 0]);
  });

  it("recovers euler angles and decomposes", () => {
    for (const r of [[10, 20, 30], [-45, 60, 170], [0, 89, 0], [120, -30, -90]] as [number, number, number][]) {
      const m = composeTRS([1, 2, 3], r, [1, 2, 3]);
      const d = decompose(m);
      close(d.position, [1, 2, 3]);
      close(d.scale, [1, 2, 3], 1e-6);
      close(composeTRS(d.position, d.rotation, d.scale), m, 1e-6);
      close(eulerFromMatrix(composeTRS([0, 0, 0], r, [1, 1, 1])), r, 1e-6);
    }
  });

  it("inverts and multiplies", () => {
    const m = composeTRS([5, -2, 7], [30, 40, 50], [2, 2, 2]);
    close(multiply(m, invert(m)), identity(), 1e-9);
  });

  it("rotates about an axis", () => {
    close(applyPoint(axisAngle([0, 0, 1], 90), [1, 0, 0]), [0, 1, 0]);
    close(applyPoint(axisAngle([1, 0, 0], 180), [0, 1, 0]), [0, -1, 0]);
  });

  it("transforms a box into a world AABB", () => {
    const b = transformBox(composeTRS([10, 0, 0], [0, 0, 90], [1, 1, 1]), { min: [0, 0, 0], max: [2, 1, 1] });
    close(b.min, [9, 0, 0]);
    close(b.max, [10, 2, 1]);
  });
});
