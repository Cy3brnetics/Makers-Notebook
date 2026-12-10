// Pure voice-bus logic: which lines may be spoken (mute, quiet hours, kind
// switches), how they are shortened, and the order they are spoken in.
// No timers, no audio, no storage: voicebus.svelte.ts drives it.

export type VoicePriority = "alert" | "normal" | "low";

export interface SpeakRequest {
  agent: string;
  text: string;
  priority?: VoicePriority;
  kind?: string;
}

export interface QueuedLine {
  id: number;
  agent: string;
  text: string;
  priority: VoicePriority;
  kind: string;
}

export type ReadMode = "whole" | "summary";

export interface BusPolicy {
  /** Global mute (the assistant's mute switch). */
  muted: boolean;
  /** Agent voice keys that are silenced (see agentvoices.ts). */
  mutedAgents: string[];
  /** Lines from agents other than Blade. */
  agentsSpeak: boolean;
  /** Agent line kinds that are spoken. */
  agentKinds: string[];
  quietHours: { enabled: boolean; start: string; end: string; allowAlerts: boolean };
  /** Longest spoken line, in characters. */
  maxChars: number;
  readMode: ReadMode;
  /** Most lines waiting at once; the lowest priority, oldest line goes first. */
  maxQueue: number;
  /** Lower other app audio while a line plays. */
  ducking: boolean;
}

export const AGENT_KINDS = ["finished", "blocked", "approval", "question"] as const;

export const DEFAULT_POLICY: BusPolicy = {
  muted: false,
  mutedAgents: [],
  agentsSpeak: true,
  agentKinds: [...AGENT_KINDS],
  quietHours: { enabled: false, start: "22:00", end: "07:00", allowAlerts: false },
  maxChars: 300,
  readMode: "whole",
  maxQueue: 8,
  ducking: true,
};

const RANK: Record<VoicePriority, number> = { alert: 0, normal: 1, low: 2 };

export function rank(p: VoicePriority): number {
  return RANK[p];
}

/** Default priority for a line kind when the caller gives none. */
export function priorityFor(kind: string): VoicePriority {
  if (kind === "approval" || kind === "question" || kind === "alerts" || kind === "alert") return "alert";
  if (kind === "progress" || kind === "low") return "low";
  return "normal";
}

function minutes(hhmm: string): number | null {
  const m = /^(\d{1,2}):(\d{2})$/.exec(hhmm.trim());
  if (!m) return null;
  const h = Number(m[1]);
  const mm = Number(m[2]);
  return h < 24 && mm < 60 ? h * 60 + mm : null;
}

/** True when `now` (local time) falls inside the quiet window. Windows may wrap midnight. */
export function inQuietHours(q: BusPolicy["quietHours"], now: Date): boolean {
  if (!q.enabled) return false;
  const s = minutes(q.start);
  const e = minutes(q.end);
  if (s == null || e == null || s === e) return false;
  const t = now.getHours() * 60 + now.getMinutes();
  return s < e ? t >= s && t < e : t >= s || t < e;
}

/** Drop code blocks and markdown noise, then cut to the read mode and length. */
export function shapeText(text: string, policy: Pick<BusPolicy, "maxChars" | "readMode">): string {
  let t = text
    .replace(/```[\s\S]*?(```|$)/g, " ")
    .replace(/^\s*(#+|[-*>]|\d+\.)\s+/gm, "")
    .replace(/\s+/g, " ")
    .trim();
  if (!t) return "";
  if (policy.readMode === "summary") {
    const m = /^(.{12,}?[.!?])(\s|$)/.exec(t);
    if (m) t = m[1];
  }
  const max = Math.max(40, policy.maxChars);
  if (t.length <= max) return t;
  const cut = t.slice(0, max);
  const end = Math.max(cut.lastIndexOf(". "), cut.lastIndexOf("! "), cut.lastIndexOf("? "));
  return end > max / 3 ? cut.slice(0, end + 1) : `${cut.replace(/\s+\S*$/, "")}.`;
}

export type Admit = { ok: true; text: string; priority: VoicePriority; kind: string } | { ok: false; reason: string };

/**
 * May this request be spoken now? `isBlade` lines follow Blade's own
 * switches (`bladeAllows`); other agents follow the agent switches.
 */
export function admit(req: SpeakRequest, policy: BusPolicy, now: Date, opts: { agentKey: string; isBlade: boolean; bladeAllows?: (kind: string) => boolean }): Admit {
  const kind = req.kind ?? "replies";
  const priority = req.priority ?? priorityFor(kind);
  if (policy.muted) return { ok: false, reason: "muted" };
  if (kind === "preview") {
    // The panel's Preview button: only the global mute applies.
    const text = shapeText(req.text, policy);
    return text ? { ok: true, text, priority, kind } : { ok: false, reason: "empty" };
  }
  if (policy.mutedAgents.includes(opts.agentKey)) return { ok: false, reason: "agent muted" };
  if (inQuietHours(policy.quietHours, now) && !(priority === "alert" && policy.quietHours.allowAlerts)) return { ok: false, reason: "quiet hours" };
  if (opts.isBlade || kind === "replies" || kind === "briefings" || kind === "alerts") {
    if (opts.bladeAllows && !opts.bladeAllows(kind)) return { ok: false, reason: "kind off" };
  } else {
    if (!policy.agentsSpeak) return { ok: false, reason: "agents off" };
    if ((AGENT_KINDS as readonly string[]).includes(kind) && !policy.agentKinds.includes(kind)) return { ok: false, reason: "kind off" };
  }
  // "Whole reply or summary" applies to replies; briefings may run longer.
  const readMode = kind === "replies" || kind === "conversation" ? policy.readMode : "whole";
  const maxChars = kind === "briefings" ? Math.max(policy.maxChars, 600) : policy.maxChars;
  const text = shapeText(req.text, { maxChars, readMode });
  if (!text) return { ok: false, reason: "empty" };
  return { ok: true, text, priority, kind };
}

const norm = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();

/** Priority queue: alerts first, FIFO within a priority, duplicates collapsed. */
export class LineQueue {
  private items: QueuedLine[] = [];
  constructor(private maxQueue = DEFAULT_POLICY.maxQueue) {}

  get size(): number {
    return this.items.length;
  }

  setMax(n: number): void {
    this.maxQueue = Math.max(1, n);
  }

  /**
   * Add a line. Returns `collapsed` when the same agent already has the same
   * text waiting (case and punctuation ignored), and the lines dropped to
   * stay under the cap.
   */
  push(line: QueuedLine): { added: boolean; collapsed: QueuedLine | null; dropped: QueuedLine[] } {
    const same = this.items.find((l) => l.agent === line.agent && norm(l.text) === norm(line.text));
    if (same) {
      if (rank(line.priority) < rank(same.priority)) {
        same.priority = line.priority;
        this.sort();
      }
      return { added: false, collapsed: same, dropped: [] };
    }
    this.items.push(line);
    this.sort();
    const dropped: QueuedLine[] = [];
    while (this.items.length > this.maxQueue) {
      // Last item is the lowest priority, newest; drop the oldest of that priority instead.
      const worst = rank(this.items[this.items.length - 1].priority);
      const idx = this.items.findIndex((l) => rank(l.priority) === worst);
      dropped.push(...this.items.splice(idx, 1));
    }
    return { added: !dropped.includes(line), collapsed: null, dropped };
  }

  next(): QueuedLine | null {
    return this.items.shift() ?? null;
  }

  peek(): QueuedLine | null {
    return this.items[0] ?? null;
  }

  clear(): QueuedLine[] {
    const all = this.items;
    this.items = [];
    return all;
  }

  list(): readonly QueuedLine[] {
    return this.items;
  }

  private sort(): void {
    this.items.sort((a, b) => rank(a.priority) - rank(b.priority) || a.id - b.id);
  }
}
