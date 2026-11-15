import { describe, expect, it, vi } from "vitest";
import { BUILTINS, ScadSymbols, completionOptions, lookup, signature, wordAt, type ScadSymbol } from "./scad";

const sym = (o: Partial<ScadSymbol>): ScadSymbol => ({ name: "x", kind: "module", params: null, value: null, doc: "", file: "", line: 1, ...o });

describe("wordAt", () => {
  it("finds identifiers and $special variables", () => {
    expect(wordAt("  cube(size);", 4)).toEqual({ from: 2, to: 6, word: "cube" });
    expect(wordAt("$fn = 32;", 2)).toEqual({ from: 0, to: 3, word: "$fn" });
    expect(wordAt("a_b1 c", 4)).toEqual({ from: 0, to: 4, word: "a_b1" });
  });
  it("rejects numbers and gaps", () => {
    expect(wordAt("x = 12;", 5)).toBeNull();
    expect(wordAt("a + b", 2)).toBeNull();
    expect(wordAt("", 0)).toBeNull();
  });
});

describe("built-ins and lookup", () => {
  it("has the core modules and unique names", () => {
    const names = BUILTINS.map((b) => b.name);
    for (const n of ["cube", "linear_extrude", "$fn", "sin", "hull", "children"]) expect(names).toContain(n);
    expect(new Set(names).size).toBe(names.length);
  });
  it("prefers user definitions over built-ins", () => {
    expect(lookup("cube", [])?.builtin).toBe(true);
    expect(lookup("cube", [sym({ name: "cube", params: "a" })])?.builtin).toBeUndefined();
    expect(lookup("nope", [])).toBeUndefined();
  });
  it("formats signatures", () => {
    expect(signature(sym({ name: "m", params: "a, b=1" }))).toBe("m(a, b=1)");
    expect(signature(sym({ name: "v", kind: "variable", value: "3" }))).toBe("v = 3");
  });
  it("completion options dedupe and rank project symbols first", () => {
    const o = completionOptions([sym({ name: "cube", params: "k" }), sym({ name: "mine", file: "L/a.scad" })]);
    expect(o.filter((c) => c.label === "cube")).toHaveLength(1);
    expect(o.find((c) => c.label === "cube")?.detail).toBe("(k)");
    expect(o.find((c) => c.label === "mine")?.boost).toBe(1);
    expect(o.find((c) => c.label === "sphere")?.boost).toBe(0);
  });
});

describe("ScadSymbols", () => {
  it("keeps only the newest response and survives errors", async () => {
    let n = 0;
    const resolvers: ((v: { symbols: ScadSymbol[]; files: number; truncated: boolean }) => void)[] = [];
    const s = new ScadSymbols(() => { n++; return new Promise((r) => resolvers.push(r)); });
    const a = s.refresh("a");
    const b = s.refresh("b");
    resolvers[1]({ symbols: [sym({ name: "new" })], files: 1, truncated: false });
    resolvers[0]({ symbols: [sym({ name: "old" })], files: 1, truncated: false });
    await Promise.all([a, b]);
    expect(s.symbols.map((x) => x.name)).toEqual(["new"]);
    const bad = new ScadSymbols(() => Promise.reject(new Error("x")));
    await bad.refresh("");
    expect(bad.symbols).toEqual([]);
    expect(n).toBe(2);
  });
  it("debounces schedule", async () => {
    vi.useFakeTimers();
    const f = vi.fn().mockResolvedValue({ symbols: [], files: 1, truncated: false });
    const s = new ScadSymbols(f, 100);
    s.schedule("a"); s.schedule("ab");
    vi.advanceTimersByTime(99);
    expect(f).not.toHaveBeenCalled();
    vi.advanceTimersByTime(2);
    expect(f).toHaveBeenCalledTimes(1);
    expect(f).toHaveBeenCalledWith("ab");
    vi.useRealTimers();
  });
});
