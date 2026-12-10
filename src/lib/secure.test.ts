import { describe, expect, it } from "vitest";
import { changePassphraseProblem, loadIdleMinutes, looksLikeRecoveryKey, makeThrottle, normalizeRecoveryKey, passphraseProblem, purgeDaysProblem, removeColumns } from "./secure";
import { DEFAULT_KEYMAP, KeyMatcher } from "./keymap";

describe("secure helpers", () => {
  it("validates new passphrases", () => {
    expect(passphraseProblem("short", "short")).toMatch(/at least/);
    expect(passphraseProblem("long enough pass", "different one!!")).toMatch(/match/);
    expect(passphraseProblem("long enough pass", "long enough pass")).toBeNull();
  });

  it("normalizes recovery keys", () => {
    const k = "ABCD-EFGH-IJKL-MNOP-QRST-UVWX-2345-67AB";
    expect(looksLikeRecoveryKey(k)).toBe(true);
    expect(looksLikeRecoveryKey(k.toLowerCase().replaceAll("-", " "))).toBe(true);
    expect(normalizeRecoveryKey(" abcd-efgh ")).toBe("ABCDEFGH");
    expect(looksLikeRecoveryKey("hunter2")).toBe(false);
  });

  it("reads the idle setting with a safe default", () => {
    expect(loadIdleMinutes({ getItem: () => null })).toBe(15);
    expect(loadIdleMinutes({ getItem: () => "30" })).toBe(30);
    expect(loadIdleMinutes({ getItem: () => "7" })).toBe(15);
  });

  it("removes decrypted editors, promoting stacked columns", () => {
    type C = { id: number; below?: C };
    const cols: C[] = [{ id: 1 }, { id: 2, below: { id: 3 } }, { id: 4, below: { id: 5 } }, { id: 6, below: { id: 7, below: { id: 8 } } }];
    const out = removeColumns(cols, new Set([1, 2, 5, 7]));
    expect(out.map((c) => c.id)).toEqual([3, 4, 6]);
    expect(out[1].below).toBeUndefined();
    expect(out[2].below?.id).toBe(8);
  });

  it("throttles pings", () => {
    let t = 1000;
    const ok = makeThrottle(10_000, () => t);
    expect(ok()).toBe(true);
    t += 5000;
    expect(ok()).toBe(false);
    t += 6000;
    expect(ok()).toBe(true);
  });

  it("binds the panic switch to Ctrl+Alt+Shift+Z", () => {
    expect(DEFAULT_KEYMAP["secure.panic"]).toBe("Ctrl+Alt+Shift+Z");
    const m = new KeyMatcher(DEFAULT_KEYMAP);
    expect(m.handle({ key: "Z", ctrlKey: true, altKey: true, shiftKey: true, metaKey: false })).toBe("secure.panic");
  });
});

describe("vault management helpers", () => {
  it("purge needs a whole number of days, at least 1", () => {
    expect(purgeDaysProblem(30)).toBeNull();
    expect(purgeDaysProblem(0)).toMatch(/at least 1/);
    expect(purgeDaysProblem(-3)).toMatch(/at least 1/);
    expect(purgeDaysProblem(2.5)).toMatch(/whole/);
    expect(purgeDaysProblem(Number.NaN)).toMatch(/whole/);
  });

  it("a passphrase change needs the old one and a different, valid new one", () => {
    expect(changePassphraseProblem("", "newpassphrase", "newpassphrase")).toMatch(/current/);
    expect(changePassphraseProblem("oldpassphrase", "short", "short")).toMatch(/at least/);
    expect(changePassphraseProblem("oldpassphrase", "newpassphrase", "other")).toMatch(/match/);
    expect(changePassphraseProblem("samepassphrase", "samepassphrase", "samepassphrase")).toMatch(/different/);
    expect(changePassphraseProblem("oldpassphrase", "newpassphrase", "newpassphrase")).toBeNull();
  });
});
