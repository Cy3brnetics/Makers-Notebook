import { describe, expect, it } from "vitest";
import { decay, glideDistance, releaseVelocity } from "./kinetic";

describe("kinetic strip", () => {
  it("measures release velocity from recent samples only", () => {
    const s = [{ x: 0, t: 0 }, { x: 100, t: 900 }, { x: 140, t: 960 }, { x: 200, t: 1000 }];
    expect(releaseVelocity(s, 1000)).toBeCloseTo(60 / 40);
    expect(releaseVelocity([{ x: 0, t: 0 }], 10)).toBe(0);
  });
  it("decays to a stop", () => {
    let v = 2;
    let steps = 0;
    while (v !== 0 && steps < 1000) {
      v = decay(v, 16);
      steps++;
    }
    expect(v).toBe(0);
    expect(steps).toBeGreaterThan(10);
    expect(glideDistance(2)).toBe(500);
  });
});
