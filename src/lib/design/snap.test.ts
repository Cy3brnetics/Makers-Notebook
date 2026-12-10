import { describe, expect, it } from "vitest";
import { applyPoint, composeTRS } from "./math";
import { angleBetween, angleAt, distance } from "./measure";
import { closestOnSegment, dropOnFace, rotationForNormal, snapAngle, snapGrid, snapToEdges } from "./snap";

const close = (a: number[], b: number[], eps = 1e-6) => a.forEach((x, i) => expect(Math.abs(x - b[i])).toBeLessThan(eps));

describe("snapping", () => {
  it("snaps to a grid and to angle steps", () => {
    expect(snapGrid([1.2, -3.7, 4.99], 0.5)).toEqual([1, -3.5, 5]);
    expect(snapGrid([1.2, 2, 3], 0)).toEqual([1.2, 2, 3]);
    expect(snapAngle(44, 15)).toBe(45);
    expect(snapAngle(-7, 15)).toBe(0);
    expect(snapAngle(33, 0)).toBe(33);
  });

  it("finds the rotation that stands +Z on a face normal", () => {
    for (const n of [[0, 0, 1], [0, 0, -1], [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0.6, 0, 0.8], [0.3, 0.4, -0.866]] as [number, number, number][]) {
      const r = rotationForNormal(n);
      const z = applyPoint(composeTRS([0, 0, 0], r, [1, 1, 1]), [0, 0, 1]);
      const len = Math.hypot(...n);
      close(z, n.map((x) => x / len), 1e-6);
    }
  });

  it("drops a part so its bottom centre lands on the hit point", () => {
    const bounds = { min: [-5, -5, 0], max: [5, 5, 4] } as const;
    const t = dropOnFace([10, 20, 3], [0, 0, 1], { min: [...bounds.min], max: [...bounds.max] } as never);
    close(t.position, [10, 20, 3]);
    close(t.rotation, [0, 0, 0]);
    // On a side wall facing +X the part lies on its back, bottom centre on the wall.
    const side = dropOnFace([7, 0, 5], [1, 0, 0], { min: [-1, -1, -2], max: [1, 1, 2] });
    const m = composeTRS(side.position, side.rotation, [1, 1, 1]);
    close(applyPoint(m, [0, 0, -2]), [7, 0, 5]);
    close(applyPoint(m, [0, 0, 2]), [11, 0, 5]);
  });

  it("snaps to the nearest edge within a threshold", () => {
    close(closestOnSegment([5, 3, 0], [0, 0, 0], [10, 0, 0]), [5, 0, 0]);
    close(closestOnSegment([-5, 3, 0], [0, 0, 0], [10, 0, 0]), [0, 0, 0]);
    const edges = [[0, 0, 0, 10, 0, 0], [0, 10, 0, 10, 10, 0]];
    expect(snapToEdges([5, 1, 0], edges, 2)).toEqual({ point: [5, 0, 0], edge: 0 });
    expect(snapToEdges([5, 5, 0], edges, 2)).toBeNull();
  });
});

describe("measure", () => {
  it("measures distances and angles", () => {
    expect(distance([0, 0, 0], [3, 4, 0])).toBe(5);
    expect(angleAt([1, 0, 0], [0, 0, 0], [0, 1, 0])).toBeCloseTo(90);
    expect(angleBetween([1, 0, 0], [1, 1, 0])).toBeCloseTo(45);
    expect(angleBetween([0, 0, 0], [1, 1, 0])).toBe(0);
  });
});
