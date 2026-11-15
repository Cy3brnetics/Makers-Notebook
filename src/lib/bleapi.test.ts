import { describe, expect, it } from "vitest";
import { eng, Stats, type Reading } from "./bleapi";

const r = (base_value: number | null, base_unit = "V", acdc = "DC"): Reading => ({ name: "reading", text: "", value: base_value, unit: base_unit, base_unit, base_value, acdc, function: base_unit + acdc, overload: false, flags: [] });

describe("bench device helpers", () => {
  it("formats with engineering prefixes", () => {
    expect(eng(0.0123, "V")).toBe("12.3 mV");
    expect(eng(14100, "Ω")).toBe("14.1 kΩ");
    expect(eng(0, "A")).toBe("0 A");
    expect(eng(21, "°C")).toBe("21 °C");
    expect(eng(null, "V")).toBe("–");
  });

  it("keeps stats per mode and resets on a mode change", () => {
    const s = new Stats();
    expect(s.add(r(1))).toBe(true);
    s.add(r(3));
    s.add(r(null));
    expect([s.n, s.min, s.max, s.mean]).toEqual([2, 1, 3, 2]);
    expect(s.add(r(120, "V", "AC"))).toBe(true);
    expect([s.n, s.min, s.max]).toEqual([1, 120, 120]);
  });
});
