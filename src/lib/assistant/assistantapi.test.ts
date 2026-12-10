import { describe, expect, it } from "vitest";
import { AUTONOMY_HELP, hhmm, minutesOf, uiTarget, validName } from "./assistantapi";
import { placeSuggestion, shouldSend } from "./assistant.svelte";
import type { Suggestion } from "./assistantapi";

const sugg = (id: string, key: string): Suggestion => ({ id, kind: "build.failed", dedupe_key: key, title: id, body: "", why: "", urgency: "normal", actions: [], refused_actions: [], created: 0, expires: 0, observation_id: null, score: 0 });

describe("assistant helpers", () => {
  it("validates names like the backend", () => {
    expect(validName("Blade")).toBe(true);
    expect(validName("Bench Buddy-2")).toBe(true);
    expect(validName("")).toBe(false);
    expect(validName("Relevant.")).toBe(false);
    expect(validName("x".repeat(25))).toBe(false);
  });

  it("parses and prints local times", () => {
    expect(minutesOf("07:30")).toBe(450);
    expect(minutesOf("24:00")).toBeNull();
    expect(minutesOf("7:5")).toBeNull();
    expect(hhmm(450)).toBe("07:30");
    expect(hhmm(-60)).toBe("23:00");
  });

  it("explains every autonomy level", () => {
    for (const a of ["advise", "assist", "delegate"] as const) expect(AUTONOMY_HELP[a].text.length).toBeGreaterThan(20);
  });

  it("maps suggestion actions to panels", () => {
    expect(uiTarget("checks.open")).toEqual({ singleton: "checks" });
    expect(uiTarget("serial.monitor")).toEqual({ singleton: "serial" });
    expect(uiTarget("something.else")).toBeNull();
  });

  it("puts suggestions in the inbox, newest first, deduplicated; digests wait", () => {
    let inbox = placeSuggestion([], sugg("a", "k1"), { delivery: "inbox" });
    inbox = placeSuggestion(inbox, sugg("b", "k2"), { delivery: "interrupt" });
    inbox = placeSuggestion(inbox, sugg("c", "k1"), { delivery: "inbox" });
    expect(inbox.map((s) => s.id)).toEqual(["c", "b"]);
    expect(placeSuggestion(inbox, sugg("d", "k3"), { delivery: "digest" })).toBe(inbox);
    expect(placeSuggestion(inbox, sugg("e", "k4"), { delivery: "suppressed", reason: "cooldown" })).toBe(inbox);
  });

  it("throttles the activity signal", () => {
    expect(shouldSend(10_000, 9_000, true, false)).toBe(true);
    expect(shouldSend(10_000, 9_000, false, true)).toBe(false);
    expect(shouldSend(20_000, 9_000, false, true)).toBe(true);
    expect(shouldSend(20_000, 9_000, false, false)).toBe(false);
  });
});
