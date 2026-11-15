import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AUTOSAVE_DEFAULTS, Debouncer, loadAutosave } from "./autosave";

const store = (v: unknown) => ({ getItem: () => (v === undefined ? null : JSON.stringify(v)) });

describe("autosave settings", () => {
  it("is on by default", () => {
    expect(loadAutosave(store(undefined))).toEqual(AUTOSAVE_DEFAULTS);
    expect(AUTOSAVE_DEFAULTS.enabled).toBe(true);
  });
  it("keeps valid user choices and rejects junk", () => {
    expect(loadAutosave(store({ enabled: false, delayMs: 2000 }))).toEqual({ enabled: false, delayMs: 2000 });
    expect(loadAutosave(store({ enabled: "no", delayMs: 7 }))).toEqual(AUTOSAVE_DEFAULTS);
    expect(loadAutosave({ getItem: () => "{broken" })).toEqual(AUTOSAVE_DEFAULTS);
  });
});

describe("Debouncer", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("fires once after the last schedule", () => {
    const fn = vi.fn();
    const d = new Debouncer(fn, () => 1000);
    d.schedule();
    vi.advanceTimersByTime(800);
    d.schedule();
    vi.advanceTimersByTime(800);
    expect(fn).not.toHaveBeenCalled();
    vi.advanceTimersByTime(200);
    expect(fn).toHaveBeenCalledTimes(1);
    expect(d.pending).toBe(false);
  });

  it("flush runs a pending call immediately, and only then", () => {
    const fn = vi.fn();
    const d = new Debouncer(fn, () => 1000);
    d.flush();
    expect(fn).not.toHaveBeenCalled();
    d.schedule();
    d.flush();
    expect(fn).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(2000);
    expect(fn).toHaveBeenCalledTimes(1);
  });
});
