// Assistant voice/avatar preferences, one localStorage key each (all
// reads/writes in try/catch: private windows and previews can throw).
//
//   mn.assistant.name       string   display name (default "Blade"); typing an unlock phrase here unlocks the egg
//   mn.assistant.muted      "1"|"0"  no speech at all
//   mn.assistant.backend    "auto"|"piper"|"espeak_ng"|"noop"|"cloud"
//   mn.assistant.voice      string   voice id for the backend ("" = default)
//   mn.assistant.rate       number   0.5..2   (1 = normal)
//   mn.assistant.pitch      number   0.5..1.5 (1 = normal)
//   mn.assistant.speakOn    JSON     which lines are spoken: ["briefings","alerts","replies"]
//   mn.assistant.avatar     "orb"|"subway"
//   mn.assistant.hud        "1"|"0"  corner-bracket frame + caption
//   mn.assistant.unlocked   "1"      easter egg found
//   mn.assistant.greeted    "1"      the egg's one-time caption has been shown

import { isUnlockPhrase, type AvatarKind } from "./avatar";

export type SpeakKind = "briefings" | "alerts" | "replies";
export type BackendChoice = "auto" | "piper" | "espeak_ng" | "noop" | "cloud";

export interface AssistantPrefs {
  name: string;
  muted: boolean;
  backend: BackendChoice;
  voice: string;
  rate: number;
  pitch: number;
  speakOn: SpeakKind[];
  avatar: AvatarKind;
  hud: boolean;
  unlocked: boolean;
  greeted: boolean;
}

export const PREFIX = "mn.assistant.";

export const DEFAULTS: AssistantPrefs = {
  name: "Blade",
  muted: false,
  backend: "auto",
  voice: "",
  rate: 1,
  pitch: 1,
  speakOn: ["briefings", "alerts"],
  avatar: "orb",
  hud: true,
  unlocked: false,
  greeted: false,
};

function read(key: keyof AssistantPrefs): string | null {
  try {
    return globalThis.localStorage?.getItem(PREFIX + key) ?? null;
  } catch {
    return null;
  }
}

function write(key: keyof AssistantPrefs, value: string): void {
  try {
    globalThis.localStorage?.setItem(PREFIX + key, value);
  } catch {
    /* storage unavailable: keep the in-memory value */
  }
}

const clampNum = (raw: string | null, lo: number, hi: number, d: number) => {
  const n = raw == null ? NaN : Number(raw);
  return Number.isFinite(n) ? Math.min(hi, Math.max(lo, n)) : d;
};
const bool = (raw: string | null, d: boolean) => (raw === "1" ? true : raw === "0" ? false : d);

/** Load and validate every key; anything odd falls back to its default. */
export function loadPrefs(): AssistantPrefs {
  const backend = read("backend");
  const avatar = read("avatar");
  const unlocked = bool(read("unlocked"), false);
  let speakOn = DEFAULTS.speakOn;
  try {
    const raw = read("speakOn");
    if (raw) {
      const v = JSON.parse(raw);
      if (Array.isArray(v)) speakOn = v.filter((x): x is SpeakKind => x === "briefings" || x === "alerts" || x === "replies");
    }
  } catch {
    /* keep default */
  }
  return {
    name: (read("name") ?? DEFAULTS.name).slice(0, 64),
    muted: bool(read("muted"), DEFAULTS.muted),
    backend: backend === "piper" || backend === "espeak_ng" || backend === "noop" || backend === "cloud" || backend === "auto" ? backend : "auto",
    voice: (read("voice") ?? "").slice(0, 64),
    rate: clampNum(read("rate"), 0.5, 2, 1),
    pitch: clampNum(read("pitch"), 0.5, 1.5, 1),
    speakOn,
    // The egg can't be selected by editing storage alone without the unlock flag.
    avatar: avatar === "subway" && unlocked ? "subway" : "orb",
    hud: bool(read("hud"), DEFAULTS.hud),
    unlocked,
    greeted: bool(read("greeted"), false),
  };
}

function encode<K extends keyof AssistantPrefs>(k: K, v: AssistantPrefs[K]): string {
  if (typeof v === "boolean") return v ? "1" : "0";
  if (Array.isArray(v)) return JSON.stringify(v);
  return String(v);
}

export class AssistantSettings {
  prefs = $state<AssistantPrefs>(loadPrefs());
  /** Set for one render when the egg was just unlocked (for the greeting). */
  justUnlocked = $state(false);

  set<K extends keyof AssistantPrefs>(k: K, v: AssistantPrefs[K]): void {
    if (k === "avatar" && v === "subway" && !this.prefs.unlocked) return;
    this.prefs[k] = v;
    write(k, encode(k, v));
    if (k === "name" && typeof v === "string" && isUnlockPhrase(v)) this.unlock();
  }

  unlock(): void {
    if (this.prefs.unlocked) return;
    this.prefs.unlocked = true;
    write("unlocked", "1");
    this.justUnlocked = true;
    this.set("avatar", "subway");
  }

  /** The one-time caption: true the first time it is asked after unlocking. */
  takeGreeting(): boolean {
    if (!this.prefs.unlocked || this.prefs.greeted) return false;
    this.set("greeted", true);
    return true;
  }

  shouldSpeak(kind: SpeakKind): boolean {
    return !this.prefs.muted && this.prefs.speakOn.includes(kind);
  }

  reload(): void {
    this.prefs = loadPrefs();
  }
}

export const assistantSettings = new AssistantSettings();
