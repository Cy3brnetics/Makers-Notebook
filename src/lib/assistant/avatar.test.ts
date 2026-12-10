import { describe, expect, it } from "vitest";
import {
  INITIAL,
  SequenceDetector,
  UNLOCK_SEQUENCE,
  easeWeights,
  envelopeAt,
  envelopeScale,
  isUnlockPhrase,
  modeCaption,
  motionPolicy,
  nextState,
  parseColor,
  settledWeights,
  smoothLevel,
  syntheticEnvelope,
  type AvatarEvent,
  type AvatarState,
} from "./avatar";
import { buildScene } from "../components/assistant/subwayscene";

const run = (events: AvatarEvent["type"][], s: AvatarState = INITIAL) => events.reduce((st, type) => nextState(st, { type } as AvatarEvent), s);

describe("avatar mode state machine", () => {
  it("moves through the active modes and back to idle", () => {
    expect(run(["listen"]).mode).toBe("listening");
    expect(run(["listen", "think"]).mode).toBe("thinking");
    expect(run(["listen", "think", "speak"]).mode).toBe("speaking");
    expect(run(["listen", "think", "speak", "done"]).mode).toBe("idle");
  });

  it("alert is transient and returns to the previous mode", () => {
    const s = run(["think", "alert"]);
    expect(s).toEqual({ mode: "alert", prev: "thinking" });
    expect(nextState(s, { type: "alert_end" }).mode).toBe("thinking");
    // Activity during the flare decides where it lands.
    expect(run(["think", "alert", "speak", "alert_end"]).mode).toBe("speaking");
    // A second alert does not lose the original return mode.
    expect(run(["think", "alert", "alert", "alert_end"]).mode).toBe("thinking");
  });

  it("stood down is sticky until resume, but alerts still flare", () => {
    const s = run(["stand_down"]);
    expect(s.mode).toBe("stood_down");
    expect(run(["listen", "think", "speak", "done"], s).mode).toBe("stood_down");
    expect(run(["alert"], s).mode).toBe("alert");
    expect(run(["alert", "speak", "alert_end"], s).mode).toBe("stood_down");
    expect(run(["resume"], s).mode).toBe("idle");
    expect(run(["alert", "resume", "alert_end"], s).mode).toBe("idle");
  });

  it("captions name the mode and the current task", () => {
    expect(modeCaption("listening")).toBe("listening");
    expect(modeCaption("thinking", "flash firmware")).toBe("thinking… · flash firmware");
    expect(modeCaption("idle", "ignored when idle")).toBe("standing by");
    expect(modeCaption("speaking", "x".repeat(60)).length).toBeLessThan(45);
  });
});

describe("envelope mapping", () => {
  const env = [0, 0.1, 0.3, 0.05];
  it("reads the frame for a playback time", () => {
    expect(envelopeAt(env, 20, 0)).toBe(0);
    expect(envelopeAt(env, 20, 25)).toBe(0.1);
    expect(envelopeAt(env, 20, 59.9)).toBe(0.3);
    expect(envelopeAt(env, 20, 80)).toBe(0);
    expect(envelopeAt(env, 20, -5)).toBe(0);
    expect(envelopeAt([], 20, 10)).toBe(0);
  });

  it("maps RMS to a bounded, monotonic swell", () => {
    expect(envelopeScale(0)).toBe(1);
    expect(envelopeScale(NaN)).toBe(1);
    const xs = [0.01, 0.05, 0.1, 0.2, 0.35, 0.8, 5];
    const ys = xs.map((x) => envelopeScale(x));
    for (let i = 1; i < ys.length; i++) expect(ys[i]).toBeGreaterThanOrEqual(ys[i - 1]);
    expect(ys.at(-1)).toBeCloseTo(1.32);
    expect(envelopeScale(0.1)).toBeGreaterThan(1.12); // quiet speech still visible
  });

  it("smooths with fast attack and slow release", () => {
    const up = smoothLevel(0, 1, 20);
    const down = smoothLevel(1, 0, 20);
    expect(up).toBeGreaterThan(1 - down);
    expect(smoothLevel(0.5, 0.5, 100)).toBe(0.5);
    expect(smoothLevel(0, 1, 10_000)).toBeCloseTo(1);
  });

  it("synthesises an envelope with pauses at punctuation", () => {
    const e = syntheticEnvelope("Hi. Yo", 20);
    expect(e.length).toBeGreaterThan(10);
    expect(e.some((v) => v === 0)).toBe(true);
    expect(Math.max(...e)).toBeLessThanOrEqual(0.25);
    expect(syntheticEnvelope("Hello there", 20, 2).length).toBeLessThan(syntheticEnvelope("Hello there", 20, 1).length);
  });
});

describe("motion policy", () => {
  it("never animates under reduced motion or when hidden", () => {
    for (const m of ["idle", "speaking", "thinking"] as const) {
      expect(motionPolicy(m, "large", true, true).animate).toBe(false);
      expect(motionPolicy(m, "large", false, false).animate).toBe(false);
    }
  });
  it("keeps idle and the small chip cheap", () => {
    expect(motionPolicy("idle", "large", false, true).frameMs).toBeCloseTo(50);
    expect(motionPolicy("speaking", "large", false, true).frameMs).toBeCloseTo(1000 / 30);
    expect(motionPolicy("speaking", "small", false, true).frameMs).toBeGreaterThanOrEqual(1000 / 12);
    expect(motionPolicy("stood_down", "medium", false, true).frameMs).toBeGreaterThan(100);
  });
  it("cross-fades effect weights toward the active mode", () => {
    let w = settledWeights("idle");
    w = easeWeights(w, "speaking", 100);
    expect(w.speaking).toBeGreaterThan(0.2);
    expect(w.idle).toBeLessThan(0.8);
    expect(w.speaking + w.idle).toBeCloseTo(1);
    for (let i = 0; i < 50; i++) w = easeWeights(w, "speaking", 50);
    expect(w.speaking).toBeCloseTo(1, 3);
  });
});

describe("easter egg unlock", () => {
  it("recognises the phrases, loosely", () => {
    for (const s of ["the machine", "The Machine", "  THE   machine ", "Relevant.", "relevant", "the machine!"]) expect(isUnlockPhrase(s)).toBe(true);
    for (const s of ["", "machine", "the machines", "irrelevant", "Assistant"]) expect(isUnlockPhrase(s)).toBe(false);
  });

  it("detects the key sequence, tolerating false starts", () => {
    const d = new SequenceDetector();
    let t = 0;
    const feed = (keys: string[]) => keys.map((k) => d.feed(k, (t += 100)));
    expect(feed(UNLOCK_SEQUENCE).at(-1)).toBe(true);
    // Extra leading ups still complete.
    expect(feed(["ArrowUp", ...UNLOCK_SEQUENCE]).at(-1)).toBe(true);
    // Uppercase letters count.
    expect(feed([...UNLOCK_SEQUENCE.slice(0, 8), "B", "A"]).at(-1)).toBe(true);
    // A wrong key breaks it.
    expect(feed([...UNLOCK_SEQUENCE.slice(0, 5), "x", ...UNLOCK_SEQUENCE.slice(5)]).some(Boolean)).toBe(false);
  });

  it("resets after a long pause", () => {
    const d = new SequenceDetector();
    UNLOCK_SEQUENCE.slice(0, 5).forEach((k, i) => d.feed(k, i * 100));
    const rest = UNLOCK_SEQUENCE.slice(5).map((k, i) => d.feed(k, 10_000 + i * 100));
    expect(rest.some(Boolean)).toBe(false);
  });
});

describe("colours and the egg scene", () => {
  it("parses computed colours", () => {
    expect(parseColor("rgb(255, 176, 0)")).toEqual([255, 176, 0]);
    expect(parseColor("rgba(6, 182, 212, 0.5)")).toEqual([6, 182, 212]);
    expect(parseColor("color(srgb 1 0.5 0)")).toEqual([255, 128, 0]);
    expect(parseColor("#ffb000")).toEqual([255, 176, 0]);
    expect(parseColor("nonsense", [1, 2, 3])).toEqual([1, 2, 3]);
  });

  it("builds a deterministic, packed scene", () => {
    const a = buildScene();
    const b = buildScene();
    expect(a).toEqual(b);
    expect(a.consoles.length).toBeGreaterThan(150);
    expect(a.consoles.length).toBeLessThan(400);
    expect(a.consoles.filter((c) => c.led?.lit).length).toBeGreaterThan(50);
    expect(a.cables.length).toBeGreaterThan(10);
    // Far to near ordering for the painter's algorithm.
    for (let i = 1; i < a.consoles.length; i++) expect(a.consoles[i].depth).toBeGreaterThanOrEqual(a.consoles[i - 1].depth);
  });
});
