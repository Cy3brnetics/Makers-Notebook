import { describe, expect, it } from "vitest";
import { PlotModel, Ring, niceStep } from "./plot";

describe("Ring", () => {
  it("keeps the newest values in order", () => {
    const r = new Ring(3);
    [1, 2, 3, 4, 5].forEach((v) => r.push(v));
    expect(r.toArray()).toEqual([3, 4, 5]);
  });
});

describe("PlotModel", () => {
  it("creates series from labels and positions and keeps them aligned", () => {
    const m = new PlotModel(10);
    m.push([{ label: "t", value: 1 }]);
    m.push([{ label: "t", value: 2 }, { label: "h", value: 40 }]);
    m.push([{ label: null, value: 9 }]);
    expect(m.series.map((s) => s.name)).toEqual(["t", "h", "value1"]);
    const h = m.series[1].data.toArray();
    expect(h.length).toBe(3);
    expect(Number.isNaN(h[0])).toBe(true);
    expect(h[1]).toBe(40);
  });

  it("caps the number of series", () => {
    const m = new PlotModel(10, 2);
    m.push([1, 2, 3].map((value) => ({ label: null, value })));
    expect(m.series.length).toBe(2);
  });

  it("computes a padded range", () => {
    const m = new PlotModel(10);
    expect(m.range()).toEqual([0, 1]);
    m.push([{ label: null, value: 5 }]);
    expect(m.range()).toEqual([4, 6]);
    m.push([{ label: null, value: 15 }]);
    expect(m.range()).toEqual([4.5, 15.5]);
  });

  it("picks nice tick steps", () => {
    expect(niceStep(100)).toBe(20);
    expect(niceStep(7)).toBe(1);
    expect(niceStep(0.3)).toBe(0.05);
  });
});
