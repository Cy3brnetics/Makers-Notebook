// The voice bus: one queue for all speech (Blade and every agent).
//
// Public contract (do not change): speak(), stopAll(), voiceBus.
//
// - Priorities: alert > normal > low. An alert cuts off a normal or low line.
// - No two lines overlap: one line plays at a time.
// - The same agent saying the same thing twice while it waits is collapsed.
// - Mute, quiet hours, kind switches and the read-aloud length come from
//   voicequeue.ts (pure); each agent's voice comes from agentvoices.ts.
// - stopAll() empties the queue and stops the current line (barge-in).
//
// `speak()` resolves when the line has been spoken, skipped or stopped.

import { agentKeyFor, loadAgentVoices, loadBusPolicy, type AgentVoice } from "./agentvoices";
import { assistantSettings } from "./settings.svelte";
import { assistantVoice } from "./voice.svelte";
import { isPolicyRefusal, purposeFor, voiceApi, wavBlob, type BackendKind } from "./voiceapi";
import { admit, LineQueue, type BusPolicy, type QueuedLine, type SpeakRequest, type VoicePriority } from "./voicequeue";

export type { SpeakRequest, VoicePriority } from "./voicequeue";

export const voiceBus = $state({ speaking: false, agent: null as string | null, queue: 0 });

export interface Player {
  /** Speak one line; resolves when it ends or is stopped. */
  play(line: QueuedLine): Promise<void>;
  /** Stop the current line (its play() promise must resolve). True when a line was cut off. */
  stop(): boolean | void;
}

export interface BusDeps {
  player: Player;
  policy: () => BusPolicy;
  now: () => Date;
  /** Blade's own per-kind switches (briefings / alerts / replies). */
  bladeAllows: (kind: string) => boolean;
  /** Lower other audio while a line plays; returns the restore function. */
  duck?: () => () => void;
  /** Every Blade line, spoken or not (caption + alert flare, even when muted). */
  onBladeLine?: (text: string, kind: string) => void;
}

type BusState = { speaking: boolean; agent: string | null; queue: number };

const norm = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();

export class VoiceBusCore {
  private queue = new LineQueue();
  private waiters = new Map<number, (() => void)[]>();
  private current: QueuedLine | null = null;
  private running = false;
  private seq = 0;
  /** A line cut off by an alert; it is spoken again after the alert. */
  private cutOff: QueuedLine | null = null;
  /** Every line actually handed to the player, oldest first (for tests and the panel). */
  readonly history: { agent: string; text: string; kind: string; priority: VoicePriority }[] = [];

  constructor(
    private deps: BusDeps,
    readonly state: BusState = { speaking: false, agent: null, queue: 0 },
  ) {}

  speak(req: SpeakRequest): Promise<void> {
    const policy = this.deps.policy();
    const agentKey = agentKeyFor(req.agent);
    if (agentKey === "blade") this.deps.onBladeLine?.(req.text, req.kind ?? "replies");
    const a = admit(req, policy, this.deps.now(), { agentKey, isBlade: agentKey === "blade", bladeAllows: this.deps.bladeAllows });
    if (!a.ok) return Promise.resolve();
    const cur = this.current;
    if (cur && cur.agent === req.agent && norm(cur.text) === norm(a.text)) return this.waitFor(cur.id);
    this.queue.setMax(policy.maxQueue);
    const line: QueuedLine = { id: ++this.seq, agent: req.agent, text: a.text, priority: a.priority, kind: a.kind };
    const r = this.queue.push(line);
    for (const d of r.dropped) this.release(d.id);
    this.state.queue = this.queue.size;
    if (!r.added && !r.collapsed) return Promise.resolve();
    const p = this.waitFor(r.collapsed ? r.collapsed.id : line.id);
    if (a.priority === "alert" && cur && cur.priority !== "alert") {
      if (this.deps.player.stop() === true) this.cutOff = cur;
    }
    void this.pump();
    return p;
  }

  stopAll(): void {
    for (const l of this.queue.clear()) this.release(l.id);
    this.cutOff = null;
    this.state.queue = 0;
    if (this.current) this.deps.player.stop();
  }

  private waitFor(id: number): Promise<void> {
    return new Promise((res) => {
      const list = this.waiters.get(id) ?? [];
      list.push(res);
      this.waiters.set(id, list);
    });
  }

  private release(id: number): void {
    for (const r of this.waiters.get(id) ?? []) r();
    this.waiters.delete(id);
  }

  private async pump(): Promise<void> {
    if (this.running) return;
    this.running = true;
    try {
      for (let line = this.queue.next(); line; line = this.queue.next()) {
        this.current = line;
        this.state.queue = this.queue.size;
        this.state.speaking = true;
        this.state.agent = line.agent;
        this.history.push({ agent: line.agent, text: line.text, kind: line.kind, priority: line.priority });
        if (this.history.length > 200) this.history.shift();
        const restore = this.deps.policy().ducking ? this.deps.duck?.() : undefined;
        try {
          await this.deps.player.play(line);
        } catch {
          /* a failed line is skipped */
        } finally {
          restore?.();
          this.current = null;
          if (this.cutOff === line) {
            this.cutOff = null;
            this.queue.push(line);
          } else {
            this.release(line.id);
          }
        }
      }
    } finally {
      this.state.speaking = false;
      this.state.agent = null;
      this.state.queue = this.queue.size;
      this.running = false;
    }
  }
}

// ───────────────────────── production player ─────────────────────────

/** Lower every <audio>/<video> on the page while a line plays (WebKitGTK can only duck the app's own media). */
export function duckMedia(doc: { querySelectorAll(sel: string): ArrayLike<{ volume: number; paused?: boolean }> } | undefined = globalThis.document, level = 0.25): () => void {
  if (!doc) return () => {};
  const els = Array.from(doc.querySelectorAll("audio, video")).filter((e) => !e.paused);
  const before = els.map((e) => e.volume);
  els.forEach((e) => (e.volume = e.volume * level));
  return () => els.forEach((e, i) => (e.volume = before[i]));
}

/** Resolve `inherit` to Blade's settings. */
export function effectiveVoice(v: AgentVoice): { backend: BackendKind | null; voice: string | null; rate: number; pitch: number } {
  if (v.backend === "inherit") {
    const p = assistantSettings.prefs;
    return { backend: p.backend === "auto" ? null : p.backend, voice: p.voice || null, rate: p.rate, pitch: p.pitch };
  }
  return { backend: v.backend === "auto" ? null : (v.backend as BackendKind), voice: v.voice || null, rate: v.rate, pitch: v.pitch };
}

class AppPlayer implements Player {
  private stopFn: (() => void) | null = null;

  async play(line: QueuedLine): Promise<void> {
    try {
      await this.playInner(line);
    } finally {
      this.stopFn = null; // ended on its own: nothing left to cut off
    }
  }

  private async playInner(line: QueuedLine): Promise<void> {
    const key = agentKeyFor(line.agent);
    if (key === "blade") return this.playBlade(line.text, line.kind);
    const v = effectiveVoice(loadAgentVoices()[key]);
    let stopped = false;
    const done = new Promise<void>((resolve) => {
      this.stopFn = () => {
        stopped = true;
        resolve();
      };
    });
    let r: Awaited<ReturnType<typeof voiceApi.speak>> | null = null;
    try {
      r = await voiceApi.speak(line.text, { ...v, purpose: purposeFor(line.kind) });
    } catch (e) {
      // The speech policy said no (quiet hours …): no fallback voice either.
      if (isPolicyRefusal(e)) return;
      r = null;
    }
    if (stopped) return;
    if (r && typeof Audio !== "undefined" && typeof URL !== "undefined") {
      const url = URL.createObjectURL(wavBlob(r.wav_b64));
      const audio = new Audio(url);
      const end = new Promise<void>((resolve) => {
        const fin = () => {
          audio.pause();
          URL.revokeObjectURL(url);
          resolve();
        };
        audio.onended = fin;
        audio.onerror = fin;
        audio.play().catch(fin);
        setTimeout(fin, r!.duration_ms + 1500);
        this.stopFn = fin;
      });
      return end;
    }
    const synth = (globalThis as { speechSynthesis?: SpeechSynthesis }).speechSynthesis;
    if (synth && typeof SpeechSynthesisUtterance !== "undefined") {
      const u = new SpeechSynthesisUtterance(line.text);
      u.rate = v.rate;
      u.pitch = v.pitch;
      const end = new Promise<void>((resolve) => {
        u.onend = () => resolve();
        u.onerror = () => resolve();
        this.stopFn = () => {
          synth.cancel();
          resolve();
        };
      });
      synth.speak(u);
      return Promise.race([end, done]);
    }
    return Promise.resolve();
  }

  /** Blade speaks through assistantVoice so the avatar pulses; wait until it stops speaking. */
  private async playBlade(text: string, kind: string): Promise<void> {
    let stopped = false;
    this.stopFn = () => {
      stopped = true;
      assistantVoice.stop();
    };
    await assistantVoice.speakNow(text, purposeFor(kind));
    const started = Date.now();
    while (!stopped && assistantVoice.mode === "speaking" && Date.now() - started < 120_000) {
      await new Promise((r) => setTimeout(r, 80));
    }
  }

  stop(): boolean {
    const f = this.stopFn;
    this.stopFn = null;
    f?.();
    return !!f;
  }
}

const bus = new VoiceBusCore(
  {
    player: new AppPlayer(),
    policy: () => ({ ...loadBusPolicy(), muted: assistantSettings.prefs.muted }),
    now: () => new Date(),
    bladeAllows: (kind) => (kind === "briefings" || kind === "alerts" || kind === "replies" ? assistantSettings.shouldSpeak(kind) : true),
    duck: () => duckMedia(),
    onBladeLine: (text, kind) => {
      const t = text.trim();
      if (t) assistantVoice.lastLine = t;
      if (kind === "alerts") assistantVoice.dispatch({ type: "alert" });
    },
  },
  voiceBus,
);

/** Queue a line for `agent` (an agent ref, `blade`, `run:<id>`, `flow:<id>`, `subagent`). */
export function speak(req: { agent: string; text: string; priority?: "alert" | "normal" | "low"; kind?: string }): Promise<void> {
  return bus.speak(req);
}

/** Stop talking now and forget everything queued (barge-in). */
export function stopAll(): void {
  bus.stopAll();
}

/** Lines spoken this session, oldest first. */
export function spokenHistory(): readonly { agent: string; text: string; kind: string; priority: VoicePriority }[] {
  return bus.history;
}
