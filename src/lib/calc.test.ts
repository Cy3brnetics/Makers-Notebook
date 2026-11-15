import { describe, expect, it } from "vitest";
import { antenna, batteryLife, divider, dividerPair, eSeries, fmt, ledResistor, nearestE, ohms, parseEng, rcFilter, stepsBelt, stepsCorrect, stepsLeadscrew, traceWidth } from "./calc";

const near = (a: number | undefined, b: number, rel = 1e-3) => expect(Math.abs((a ?? NaN) - b) / Math.abs(b)).toBeLessThan(rel);

describe("calculators", () => {
  it("parses engineering notation", () => {
    expect(parseEng("4k7")).toBeCloseTo(4700);
    expect(parseEng("4R7")).toBeCloseTo(4.7);
    expect(parseEng("100n")).toBeCloseTo(1e-7);
    expect(parseEng("2.2uF")).toBeCloseTo(2.2e-6);
    expect(parseEng("12 V")).toBe(12);
    expect(parseEng("1.5mA")).toBeCloseTo(0.0015);
    expect(parseEng("433MHz")).toBeCloseTo(433e6);
    expect(parseEng("10k Ω")).toBe(10000);
    expect(parseEng("1e-3")).toBe(0.001);
    expect(parseEng("abc")).toBeNull();
    expect(parseEng("")).toBeNull();
  });

  it("formats with prefixes", () => {
    expect(fmt(4700, "Ω")).toBe("4.7 kΩ");
    expect(fmt(0.02, "A")).toBe("20 mA");
    expect(fmt(0, "V")).toBe("0 V");
    expect(fmt(null)).toBe("–");
  });

  it("solves Ohm's law from any two values", () => {
    const want = { v: 12, i: 0.5, r: 24, p: 6 };
    for (const pair of [["v", "i"], ["v", "r"], ["i", "r"], ["v", "p"], ["i", "p"], ["r", "p"]] as const) {
      const got = ohms({ [pair[0]]: want[pair[0]], [pair[1]]: want[pair[1]] });
      for (const k of ["v", "i", "r", "p"] as const) near(got?.[k], want[k]);
    }
    expect(ohms({ v: 5 })).toBeNull();
  });

  it("divides voltage and finds a resistor pair", () => {
    const d = divider(12, 10e3, 4.7e3)!;
    near(d.vout, 3.8367);
    const p = dividerPair(5, 3.3, 24)!;
    expect(Math.abs(p.error)).toBeLessThan(0.01);
    expect(eSeries(24)).toContain(+(p.r1 / Math.pow(10, Math.floor(Math.log10(p.r1)))).toPrecision(2));
  });

  it("knows the E-series", () => {
    expect(eSeries(6)).toEqual([1.0, 1.5, 2.2, 3.3, 4.7, 6.8]);
    expect(eSeries(12)).toHaveLength(12);
    expect(eSeries(96).slice(-4)).toEqual([9.09, 9.31, 9.53, 9.76]);
    expect(eSeries(96)).toContain(1.02);
    expect(nearestE(4600)).toBe(4700);
    expect(nearestE(150, 24, "up")).toBe(150);
    expect(nearestE(151, 24, "up")).toBe(160);
    expect(nearestE(151, 24, "down")).toBe(150);
    expect(nearestE(9.6)).toBe(10);
  });

  it("sizes an LED resistor on the safe side", () => {
    const r = ledResistor(5, 2, 0.02)!;
    expect(r.r).toBeCloseTo(150);
    expect(r.e24).toBe(150);
    const blue = ledResistor(12, 3.1, 0.02, 3)!;
    expect(blue.r).toBeCloseTo(135);
    expect(blue.e24).toBe(150);
    expect(blue.iActual).toBeLessThanOrEqual(0.02);
    expect(ledResistor(3, 3.2, 0.02)).toBeNull();
  });

  it("estimates battery life with a duty cycle", () => {
    // 1 s at 20 mA every minute, 10 µA asleep, 2000 mAh, 85 % usable.
    const b = batteryLife({ capacity: 2000, active: 20, activeTime: 1, sleep: 0.01, sleepTime: 59, derate: 0.85 })!;
    near(b.avg, 0.34317, 1e-3);
    near(b.days, (2000 * 0.85) / 0.34317 / 24, 1e-3);
  });

  it("works out steps per mm", () => {
    expect(stepsBelt(200, 16, 2, 20)).toBe(80);
    expect(stepsLeadscrew(200, 16, 8)).toBe(400);
    expect(stepsCorrect(80, 100, 98)).toBeCloseTo(81.633, 3);
  });

  it("matches the usual IPC-2221 trace widths", () => {
    // 1 A, 10 °C rise, 1 oz outer: about 0.30 mm (11.8 mil) in common calculators.
    const t = traceWidth(1, 10, 1, true, 100)!;
    near(t.widthMil, 11.8, 0.02);
    expect(traceWidth(1, 10, 1, false)!.widthMil).toBeGreaterThan(t.widthMil * 2);
    // 100 mm of 0.3 mm × 35 µm copper is about 0.18 Ω at 35 °C.
    near(t.r, 0.172, 0.08);
  });

  it("cuts antennas and RC filters", () => {
    const a = antenna(433.92e6, 1)!;
    near(a.quarter, 0.17272, 1e-3);
    near(antenna(146e6)!.half, 0.9754, 1e-3);
    near(rcFilter(10e3, 100e-9)!.fc, 159.15, 1e-3);
  });
});
