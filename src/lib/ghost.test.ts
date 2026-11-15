import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEEP_DELAY_MS, FAST_DELAY_MS, GhostScheduler, nextWord, typeThrough, type GhostOptions } from "./ghostcore";

function setup(over: Partial<GhostOptions> = {}) {
  const calls: { prefix: string; deep: boolean }[] = [];
  const shown: string[] = [];
  let cancels = 0;
  const state = { enabled: true, deep: false };
  const o: GhostOptions = {
    enabled: () => state.enabled,
    deepEnabled: () => state.deep,
    request: async (ctx, deep) => {
      calls.push({ prefix: ctx.prefix, deep });
      return deep ? "deep();\nmore();" : "fast();";
    },
    cancel: () => void cancels++,
    ...over,
  };
  const s = new GhostScheduler(o, (t) => shown.push(t));
  return { s, calls, shown, state, cancels: () => cancels };
}

const ctx = (prefix: string) => () => ({ prefix, suffix: "" });

describe("GhostScheduler", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  it("standby issues zero requests and arms no timers", async () => {
    const t = setup();
    t.state.enabled = false;
    for (let i = 0; i < 20; i++) t.s.typed(ctx(`x${i}`));
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(5000);
    expect(t.calls).toEqual([]);
    expect(t.shown).toEqual([]);
    expect(t.s.idle).toBe(true);
  });

  it("going to standby between the keystroke and the timer sends nothing", async () => {
    const t = setup();
    t.s.typed(ctx("abc"));
    t.state.enabled = false;
    await vi.advanceTimersByTimeAsync(FAST_DELAY_MS + 10);
    expect(t.calls).toEqual([]);
  });

  it("going to standby while a request is in flight drops its result", async () => {
    let release: (v: string) => void = () => undefined;
    const t = setup({ request: () => new Promise<string>((r) => (release = r)) });
    t.s.typed(ctx("abc"));
    await vi.advanceTimersByTimeAsync(FAST_DELAY_MS);
    t.state.enabled = false;
    release("late();");
    await vi.advanceTimersByTimeAsync(0);
    expect(t.shown).toEqual([]);
  });

  it("debounces: only the last keystroke of a burst is requested", async () => {
    const t = setup();
    t.s.typed(ctx("a"));
    await vi.advanceTimersByTimeAsync(FAST_DELAY_MS - 50);
    t.s.typed(ctx("ab"));
    await vi.advanceTimersByTimeAsync(FAST_DELAY_MS - 50);
    t.s.typed(ctx("abc"));
    await vi.advanceTimersByTimeAsync(FAST_DELAY_MS);
    expect(t.calls).toEqual([{ prefix: "abc", deep: false }]);
    expect(t.shown).toEqual(["fast();"]);
  });

  it("newest wins: a stale reply is discarded and the in-flight request cancelled", async () => {
    const pending: ((v: string) => void)[] = [];
    const t = setup({ request: () => new Promise<string>((r) => pending.push(r)) });
    t.s.typed(ctx("first"));
    await vi.advanceTimersByTimeAsync(FAST_DELAY_MS);
    t.s.typed(ctx("second"));
    expect(t.cancels()).toBe(1);
    await vi.advanceTimersByTimeAsync(FAST_DELAY_MS);
    pending[0]("stale();");
    pending[1]("fresh();");
    await vi.advanceTimersByTimeAsync(0);
    expect(t.shown).toEqual(["fresh();"]);
  });

  it("asks the deep model only when one is configured, after the longer pause", async () => {
    const t = setup();
    t.s.typed(ctx("abc"));
    await vi.advanceTimersByTimeAsync(DEEP_DELAY_MS + 10);
    expect(t.calls.map((c) => c.deep)).toEqual([false]);

    t.state.deep = true;
    t.s.typed(ctx("abcd"));
    await vi.advanceTimersByTimeAsync(FAST_DELAY_MS);
    expect(t.calls.map((c) => c.deep)).toEqual([false, false]);
    await vi.advanceTimersByTimeAsync(DEEP_DELAY_MS - FAST_DELAY_MS);
    expect(t.calls.map((c) => c.deep)).toEqual([false, false, true]);
    expect(t.shown.at(-1)).toBe("deep();\nmore();");
  });

  it("does not ask on an empty prefix, and survives a failing request", async () => {
    const t = setup({ request: async () => Promise.reject(new Error("refused")) });
    t.s.typed(ctx("   "));
    t.s.typed(() => null);
    await vi.advanceTimersByTimeAsync(1000);
    t.s.typed(ctx("x"));
    await vi.advanceTimersByTimeAsync(1000);
    expect(t.shown).toEqual([]);
    expect(t.s.idle).toBe(true);
  });

  it("stop() clears timers", () => {
    const t = setup();
    t.state.deep = true;
    t.s.typed(ctx("abc"));
    expect(vi.getTimerCount()).toBe(2);
    t.s.stop();
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("partial accept helpers", () => {
  it("nextWord takes whitespace plus one word or one punctuation mark", () => {
    expect(nextWord("digitalWrite(LED, HIGH);")).toBe("digitalWrite");
    expect(nextWord("(LED, HIGH);")).toBe("(");
    expect(nextWord("  return x;")).toBe("  return");
    expect(nextWord("\n  foo")).toBe("\n  foo");
    expect(nextWord("größe = 1")).toBe("größe");
    expect(nextWord("   ")).toBe("   ");
  });

  it("typeThrough keeps the rest only when the start was typed", () => {
    expect(typeThrough("Write(LED);", "W")).toBe("rite(LED);");
    expect(typeThrough("Write(LED);", "x")).toBeNull();
    expect(typeThrough("abc", "abc")).toBeNull();
    expect(typeThrough("abc", "")).toBeNull();
  });
});
