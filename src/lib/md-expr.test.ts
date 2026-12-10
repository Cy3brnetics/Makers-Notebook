import { describe, expect, it } from "vitest";
import { evaluate, ExprError, parseValue } from "./md/expr";

const ev = (s: string, vars: Record<string, number> = {}) => evaluate(s, new Map(Object.entries(vars)));

describe("note expression evaluator", () => {
  it("follows precedence and associativity", () => {
    expect(ev("1 + 2 * 3")).toBe(7);
    expect(ev("(1 + 2) * 3")).toBe(9);
    expect(ev("2 ^ 3 ^ 2")).toBe(512); // right-associative
    expect(ev("-2 ^ 2")).toBe(-4);
    expect(ev("2 ^ -1")).toBe(0.5);
    expect(ev("10 - 4 - 3")).toBe(3);
    expect(ev("12 / 4 / 3")).toBe(1);
    expect(ev("7 % 4")).toBe(3);
    expect(ev("--3")).toBe(3);
  });

  it("reads engineering suffixes", () => {
    expect(ev("4.7k")).toBeCloseTo(4700);
    expect(ev("4k7")).toBeCloseTo(4700);
    expect(ev("100n")).toBeCloseTo(1e-7);
    expect(ev("2M + 1k")).toBeCloseTo(2_001_000);
    expect(ev("10m")).toBeCloseTo(0.01);
    expect(ev("3u")).toBeCloseTo(3e-6);
    expect(ev("5p")).toBeCloseTo(5e-12);
    expect(ev("1e3")).toBe(1000);
    expect(() => ev("5mm")).toThrow(ExprError);
  });

  it("calls built-in and maker functions", () => {
    expect(ev("max(1, 5, 3) + min(2, 4)")).toBe(7);
    expect(ev("round(3.14159, 2)")).toBe(3.14);
    expect(ev("sqrt(16) + abs(-2)")).toBe(6);
    expect(ev("divider(5, 10k, 10k)")).toBeCloseTo(2.5);
    expect(ev("led_r(5, 2, 10m)")).toBeCloseTo(300);
    expect(ev("ohm(5, 0.5)")).toBe(10);
    expect(ev("par(10k, 10k)")).toBeCloseTo(5000);
    expect(ev("map(512, 0, 1023, 0, 180)")).toBeCloseTo(90.09, 1);
    expect(() => ev("divider(1, 2)")).toThrow(/takes 3/);
  });

  it("uses only the note's variables", () => {
    expect(ev("vin * 2", { vin: 3.3 })).toBeCloseTo(6.6);
    expect(ev("pi")).toBeCloseTo(Math.PI);
    for (const name of ["constructor", "__proto__", "toString", "window", "globalThis", "process", "hasOwnProperty"]) {
      expect(() => ev(name)).toThrow(/unknown name/);
    }
    expect(() => ev("constructor(1)")).toThrow(/unknown function/);
    expect(() => ev("alert(1)")).toThrow(/unknown function/);
  });

  it("rejects anything outside the grammar", () => {
    for (const bad of ["", "1 +", "(1", "1)", "a.b", "x[0]", "'s'", "1 ; 2", "() => 1", "`x`", "1 2", "a = 1", "f(1,)"]) {
      expect(() => ev(bad), bad).toThrow(ExprError);
    }
    expect(() => ev("1/0")).toThrow(/finite/);
    expect(() => ev("(".repeat(100) + "1" + ")".repeat(100))).toThrow(/nested/);
    expect(() => ev("1+".repeat(300) + "1")).toThrow(/too long/);
  });

  it("parses literal values from controls", () => {
    expect(parseValue("4k7")).toBeCloseTo(4700);
    expect(parseValue("on")).toBe(1);
    expect(parseValue("off")).toBe(0);
    expect(parseValue("-3.5")).toBe(-3.5);
    expect(parseValue("abc")).toBeNull();
    expect(parseValue("1+1")).toBeNull();
  });
});
