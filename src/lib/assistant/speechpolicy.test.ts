import { describe, expect, it } from "vitest";
import { isPolicyRefusal, purposeFor } from "./voiceapi";
import { afterFeedback, type Suggestion } from "./assistantapi";

const sugg = (id: string, kind: string): Suggestion => ({ id, kind, dedupe_key: id, title: id, body: "", why: "", urgency: "normal", actions: [], refused_actions: [], created: 0, expires: 0, observation_id: null, score: 0 });

describe("speaking purpose and policy", () => {
  it("maps agent events to alerts and everything else to replies", () => {
    expect(purposeFor("finished")).toBe("alerts");
    expect(purposeFor("approval")).toBe("alerts");
    expect(purposeFor("replies")).toBe("replies");
    expect(purposeFor(undefined)).toBe("replies");
  });

  it("spots the backend's 'not allowed' error so no browser voice is used instead", () => {
    expect(isPolicyRefusal("speaking is not allowed right now: quiet hours")).toBe(true);
    expect(isPolicyRefusal(new Error("speaking is not allowed right now: replies are off"))).toBe(true);
    expect(isPolicyRefusal("piper crashed")).toBe(false);
  });
});

describe("inbox feedback", () => {
  it("drops the card, and for 'never' every card of that kind", () => {
    const inbox = [sugg("a", "build.failed"), sugg("b", "build.failed"), sugg("c", "print.done")];
    expect(afterFeedback(inbox, inbox[0], "dismissed").map((s) => s.id)).toEqual(["b", "c"]);
    expect(afterFeedback(inbox, inbox[0], "never").map((s) => s.id)).toEqual(["c"]);
  });
});
