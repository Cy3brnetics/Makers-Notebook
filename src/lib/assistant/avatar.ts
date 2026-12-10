// Pure logic behind the assistant avatars (AssistantAvatar / SubwayAvatar):
// the mode state machine, envelope -> pulse mapping, motion policy and the
// easter-egg unlock detectors. No DOM here, so it is unit-tested directly.

export type AvatarMode = "idle" | "listening" | "thinking" | "speaking" | "alert" | "stood_down";
export type AvatarSize = "small" | "medium" | "large";
export type AvatarKind = "orb" | "subway";

export const AVATAR_PX: Record<AvatarSize, number> = { small: 20, medium: 64, large: 240 };

export type AvatarEvent =
  | { type: "listen" }
  | { type: "think" }
  | { type: "speak" }
  | { type: "done" }
  | { type: "alert" }
  | { type: "alert_end" }
  | { type: "stand_down" }
  | { type: "resume" };

export interface AvatarState {
  mode: AvatarMode;
  /** Where an alert returns to. */
  prev: AvatarMode;
}

export const INITIAL: AvatarState = { mode: "idle", prev: "idle" };
/** How long the alert flare holds before returning. */
export const ALERT_MS = 1400;

/**
 * Mode transitions. Rules:
 * - Stood down (Advise mode) is sticky: only `resume` leaves it, but an
 *   alert still flares and drops back to stood down.
 * - Alert is transient: `alert_end` returns to the mode before it.
 * - `done` from anything active returns to idle.
 */
export function nextState(s: AvatarState, e: AvatarEvent): AvatarState {
  if (e.type === "alert") {
    return s.mode === "alert" ? s : { mode: "alert", prev: s.mode };
  }
  if (s.mode === "alert") {
    if (e.type === "alert_end") return { mode: s.prev, prev: s.prev };
    if (e.type === "resume" && s.prev === "stood_down") return { mode: "alert", prev: "idle" };
    if (e.type === "stand_down") return { mode: "alert", prev: "stood_down" };
    if (s.prev === "stood_down") return s;
    // Activity during the flare decides where it lands.
    const land = nextState({ mode: s.prev, prev: s.prev }, e);
    return { mode: "alert", prev: land.mode };
  }
  if (s.mode === "stood_down") {
    return e.type === "resume" ? { mode: "idle", prev: "stood_down" } : s;
  }
  switch (e.type) {
    case "listen":
      return { mode: "listening", prev: s.mode };
    case "think":
      return { mode: "thinking", prev: s.mode };
    case "speak":
      return { mode: "speaking", prev: s.mode };
    case "done":
      return { mode: "idle", prev: s.mode };
    case "stand_down":
      return { mode: "stood_down", prev: s.mode };
    default:
      return s;
  }
}

export function modeCaption(mode: AvatarMode, task?: string | null): string {
  const base: Record<AvatarMode, string> = {
    idle: "standing by",
    listening: "listening",
    thinking: "thinking…",
    speaking: "speaking",
    alert: "attention",
    stood_down: "advise only",
  };
  const t = task?.trim();
  return t && (mode === "thinking" || mode === "speaking") ? `${base[mode]} · ${t.length > 28 ? t.slice(0, 27) + "…" : t}` : base[mode];
}

// ───────────── envelope ─────────────

/** Envelope value at `ms` into playback (0 outside). */
export function envelopeAt(env: readonly number[], frameMs: number, ms: number): number {
  if (!env.length || frameMs <= 0 || !(ms >= 0)) return 0;
  const i = Math.floor(ms / frameMs);
  return i < env.length ? env[i] : 0;
}

/**
 * Map an RMS value (0..1) to an orb scale. Speech RMS sits around
 * 0.05–0.3, so compress with a square root and cap the swell.
 */
export function envelopeScale(rms: number, maxSwell = 0.32): number {
  if (!(rms > 0)) return 1;
  return 1 + Math.min(1, Math.sqrt(Math.min(rms, 1) / 0.35)) * maxSwell;
}

/** Fast attack, slow release, frame-rate independent. */
export function smoothLevel(prev: number, target: number, dtMs: number, attackMs = 40, releaseMs = 180): number {
  const tau = target > prev ? attackMs : releaseMs;
  const k = 1 - Math.exp(-Math.max(0, dtMs) / tau);
  return prev + (target - prev) * k;
}

/**
 * A plausible envelope for when only browser speech is available (no WAV):
 * syllable-ish pulses at ~5 Hz with pauses at punctuation.
 */
export function syntheticEnvelope(text: string, frameMs = 20, rate = 1): number[] {
  const out: number[] = [];
  const perChar = 62 / Math.max(0.5, rate);
  for (const ch of text) {
    const n = Math.max(1, Math.round(perChar / frameMs));
    const pause = /[.,;:!?\n]/.test(ch);
    const space = ch === " ";
    for (let k = 0; k < n; k++) {
      const phase = (out.length * frameMs) / 200;
      out.push(pause ? 0 : space ? 0.04 : Math.round((0.12 + 0.1 * Math.abs(Math.sin(phase * Math.PI))) * 1000) / 1000);
    }
    if (pause) for (let k = 0; k < 8; k++) out.push(0);
  }
  return out;
}

// ───────────── motion ─────────────

export interface MotionPolicy {
  animate: boolean;
  /** Minimum ms between drawn frames. */
  frameMs: number;
}

/**
 * When and how fast to draw. Reduced motion or hidden -> no loop (one static
 * frame). Idle is slow; the 20px chip never needs more than ~12 fps.
 */
export function motionPolicy(mode: AvatarMode, size: AvatarSize, reduced: boolean, visible: boolean): MotionPolicy {
  if (reduced || !visible) return { animate: false, frameMs: Infinity };
  if (mode === "stood_down") return { animate: true, frameMs: 1000 / 8 };
  const fps = mode === "idle" ? 20 : 30;
  return { animate: true, frameMs: 1000 / (size === "small" ? Math.min(fps, 12) : fps) };
}

/** Per-mode effect weights eased toward their target so modes cross-fade. */
export type Weights = Record<AvatarMode, number>;
export const zeroWeights = (): Weights => ({ idle: 0, listening: 0, thinking: 0, speaking: 0, alert: 0, stood_down: 0 });

export function easeWeights(w: Weights, mode: AvatarMode, dtMs: number, tauMs = 220): Weights {
  const k = 1 - Math.exp(-Math.max(0, dtMs) / tauMs);
  const out = { ...w };
  for (const m of Object.keys(out) as AvatarMode[]) out[m] += ((m === mode ? 1 : 0) - out[m]) * k;
  return out;
}

export function settledWeights(mode: AvatarMode): Weights {
  return { ...zeroWeights(), [mode]: 1 };
}

// ───────────── easter egg ─────────────

/** Names that unlock the egg, compared after normalising. */
const UNLOCK_NAMES = ["the machine", "relevant"];

export function normaliseName(s: string): string {
  return s
    .toLowerCase()
    .normalize("NFKD")
    .replace(/[^\p{L}\p{N} ]+/gu, "")
    .replace(/\s+/g, " ")
    .trim();
}

export function isUnlockPhrase(s: string): boolean {
  return UNLOCK_NAMES.includes(normaliseName(s));
}

/** ↑ ↑ ↓ ↓ ← → ← → B A, typed while the avatar has focus. */
export const UNLOCK_SEQUENCE = ["ArrowUp", "ArrowUp", "ArrowDown", "ArrowDown", "ArrowLeft", "ArrowRight", "ArrowLeft", "ArrowRight", "b", "a"];

export class SequenceDetector {
  private buf: string[] = [];
  private last = 0;
  constructor(
    private readonly seq: readonly string[] = UNLOCK_SEQUENCE,
    private readonly gapMs = 1500,
  ) {}

  /** Feed one key; true exactly when the sequence completes. A pause
   *  longer than `gapMs` between keys starts over. */
  feed(key: string, now = Date.now()): boolean {
    const k = key.length === 1 ? key.toLowerCase() : key;
    if (this.buf.length && now - this.last > this.gapMs) this.buf = [];
    this.last = now;
    this.buf.push(k);
    if (this.buf.length > this.seq.length) this.buf.shift();
    if (this.buf.length === this.seq.length && this.buf.every((x, i) => x === this.seq[i])) {
      this.buf = [];
      return true;
    }
    return false;
  }

  reset(): void {
    this.buf = [];
  }
}

// ───────────── colours ─────────────

/** Parse a computed CSS colour ("rgb(…)", "rgba(…)", "color(srgb …)", "#rrggbb"). */
export function parseColor(s: string, fallback: [number, number, number] = [255, 190, 90]): [number, number, number] {
  const str = s.trim();
  let m = /^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)/i.exec(str);
  if (m) return [+m[1], +m[2], +m[3]].map((v) => Math.round(Math.min(255, v))) as [number, number, number];
  m = /^color\(srgb\s+([\d.]+)\s+([\d.]+)\s+([\d.]+)/i.exec(str);
  if (m) return [+m[1], +m[2], +m[3]].map((v) => Math.round(Math.min(1, v) * 255)) as [number, number, number];
  m = /^#([0-9a-f]{6})$/i.exec(str);
  if (m) {
    const n = parseInt(m[1], 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }
  return fallback;
}

/** Deterministic PRNG for the egg's layout and blink pattern. */
export function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
