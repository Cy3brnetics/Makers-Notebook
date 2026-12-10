import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { DEFAULT_POLICY, LineQueue, admit, inQuietHours, shapeText, type BusPolicy, type QueuedLine } from "./voicequeue";
import { VoiceBusCore, duckMedia, type Player } from "./voicebus.svelte";

/** A fake speaker: lines play until finish() or stop(); records overlap. */
class FakePlayer implements Player {
  log: string[] = [];
  playing: QueuedLine | null = null;
  maxConcurrent = 0;
  private live = 0;
  private resolve: (() => void) | null = null;
  async play(line: QueuedLine): Promise<void> {
    this.live++;
    this.maxConcurrent = Math.max(this.maxConcurrent, this.live);
    this.playing = line;
    this.log.push(`${line.agent}: ${line.text}`);
    await new Promise<void>((r) => (this.resolve = r));
    this.live--;
    this.playing = null;
  }
  finish(): void {
    const r = this.resolve;
    this.resolve = null;
    r?.();
  }
  stop(): boolean {
    this.log.push("<stop>");
    const was = this.resolve != null;
    this.finish();
    return was;
  }
}

const tick = () => new Promise((r) => setTimeout(r, 0));

function makeBus(policy: Partial<BusPolicy> = {}, now = new Date(2026, 10, 20, 12, 0)) {
  const player = new FakePlayer();
  const p: BusPolicy = { ...DEFAULT_POLICY, ...policy };
  const bus = new VoiceBusCore({ player, policy: () => p, now: () => now, bladeAllows: () => true });
  return { bus, player, policy: p };
}

/** Let the player finish every line in turn. */
async function drain(player: FakePlayer, max = 20) {
  for (let i = 0; i < max; i++) {
    await tick();
    if (!player.playing) break;
    player.finish();
  }
  await tick();
}

describe("voice queue (pure)", () => {
  const line = (id: number, agent: string, text: string, priority: QueuedLine["priority"] = "normal"): QueuedLine => ({ id, agent, text, priority, kind: "finished" });

  it("orders alert > normal > low, FIFO within a priority", () => {
    const q = new LineQueue();
    q.push(line(1, "a", "low one", "low"));
    q.push(line(2, "b", "normal one"));
    q.push(line(3, "c", "alert one", "alert"));
    q.push(line(4, "d", "normal two"));
    expect([q.next(), q.next(), q.next(), q.next()].map((l) => l?.text)).toEqual(["alert one", "normal one", "normal two", "low one"]);
  });

  it("collapses the same agent saying the same thing", () => {
    const q = new LineQueue();
    q.push(line(1, "codex", "Codex finished."));
    const r = q.push(line(2, "codex", "codex finished"));
    expect(r.collapsed?.id).toBe(1);
    expect(q.size).toBe(1);
    q.push(line(3, "claude-code", "Codex finished."));
    expect(q.size).toBe(2);
  });

  it("drops the oldest lowest-priority line past the cap", () => {
    const q = new LineQueue(2);
    q.push(line(1, "a", "x", "low"));
    q.push(line(2, "b", "y", "low"));
    const r = q.push(line(3, "c", "z", "alert"));
    expect(r.dropped.map((l) => l.id)).toEqual([1]);
    expect(q.list().map((l) => l.id)).toEqual([3, 2]);
  });

  it("knows quiet hours, including windows over midnight", () => {
    const q = { enabled: true, start: "22:00", end: "07:00", allowAlerts: false };
    expect(inQuietHours(q, new Date(2026, 0, 1, 23, 30))).toBe(true);
    expect(inQuietHours(q, new Date(2026, 0, 1, 6, 59))).toBe(true);
    expect(inQuietHours(q, new Date(2026, 0, 1, 7, 0))).toBe(false);
    expect(inQuietHours({ ...q, start: "13:00", end: "14:00" }, new Date(2026, 0, 1, 13, 10))).toBe(true);
    expect(inQuietHours({ ...q, enabled: false }, new Date(2026, 0, 1, 23, 30))).toBe(false);
    expect(inQuietHours({ ...q, start: "junk" }, new Date(2026, 0, 1, 23, 30))).toBe(false);
  });

  it("shapes text: no code, summary mode, length cap at a sentence", () => {
    expect(shapeText("Done.\n```rust\nfn main() {}\n```\nAll good.", DEFAULT_POLICY)).toBe("Done. All good.");
    expect(shapeText("The build passed. Then a lot more detail follows here.", { maxChars: 300, readMode: "summary" })).toBe("The build passed.");
    const long = "First sentence is here. ".repeat(30);
    const s = shapeText(long, { maxChars: 100, readMode: "whole" });
    expect(s.length).toBeLessThanOrEqual(100);
    expect(s.endsWith(".")).toBe(true);
  });

  it("admits by mute, agent mute, quiet hours and kind switches", () => {
    const noon = new Date(2026, 0, 1, 12, 0);
    const night = new Date(2026, 0, 1, 23, 0);
    const opt = { agentKey: "codex", isBlade: false };
    expect(admit({ agent: "codex", text: "Hi.", kind: "finished" }, DEFAULT_POLICY, noon, opt).ok).toBe(true);
    expect(admit({ agent: "codex", text: "Hi.", kind: "finished" }, { ...DEFAULT_POLICY, muted: true }, noon, opt)).toEqual({ ok: false, reason: "muted" });
    expect(admit({ agent: "codex", text: "Hi.", kind: "finished" }, { ...DEFAULT_POLICY, mutedAgents: ["codex"] }, noon, opt)).toEqual({ ok: false, reason: "agent muted" });
    const quiet = { ...DEFAULT_POLICY, quietHours: { enabled: true, start: "22:00", end: "07:00", allowAlerts: true } };
    expect(admit({ agent: "codex", text: "Hi.", kind: "finished" }, quiet, night, opt)).toEqual({ ok: false, reason: "quiet hours" });
    expect(admit({ agent: "codex", text: "Approve?", kind: "approval" }, quiet, night, opt).ok).toBe(true);
    expect(admit({ agent: "codex", text: "Hi.", kind: "finished" }, { ...DEFAULT_POLICY, agentKinds: ["question"] }, noon, opt)).toEqual({ ok: false, reason: "kind off" });
    expect(admit({ agent: "codex", text: "Hi.", kind: "finished" }, { ...DEFAULT_POLICY, agentsSpeak: false }, noon, opt)).toEqual({ ok: false, reason: "agents off" });
    // Preview ignores agent switches and quiet hours, but not mute.
    expect(admit({ agent: "codex", text: "Hi.", kind: "preview" }, { ...quiet, agentsSpeak: false, mutedAgents: ["codex"] }, night, opt).ok).toBe(true);
    expect(admit({ agent: "codex", text: "Hi.", kind: "preview" }, { ...DEFAULT_POLICY, muted: true }, noon, opt).ok).toBe(false);
    expect(admit({ agent: "blade", text: "Reply.", kind: "replies" }, DEFAULT_POLICY, noon, { agentKey: "blade", isBlade: true, bladeAllows: () => false })).toEqual({ ok: false, reason: "kind off" });
  });
});

describe("voice bus", () => {
  it("never plays two lines at once and keeps priority order", async () => {
    const { bus, player } = makeBus();
    const done = [
      bus.speak({ agent: "claude-code", text: "Claude Code finished.", kind: "finished" }),
      bus.speak({ agent: "codex", text: "Codex finished.", kind: "finished" }),
      bus.speak({ agent: "run:1", text: "The run is done.", kind: "finished", priority: "low" }),
      bus.speak({ agent: "antigravity", text: "Antigravity is blocked.", kind: "blocked" }),
    ];
    await drain(player);
    await Promise.all(done);
    expect(player.maxConcurrent).toBe(1);
    expect(player.log).toEqual(["claude-code: Claude Code finished.", "codex: Codex finished.", "antigravity: Antigravity is blocked.", "run:1: The run is done."]);
    expect(bus.state).toEqual({ speaking: false, agent: null, queue: 0 });
  });

  it("an alert cuts off a normal line and goes next", async () => {
    const { bus, player } = makeBus();
    void bus.speak({ agent: "codex", text: "Codex finished the long task.", kind: "finished" });
    void bus.speak({ agent: "run:2", text: "Run two finished.", kind: "finished" });
    await tick();
    expect(player.playing?.agent).toBe("codex");
    void bus.speak({ agent: "flow:x", text: "Flow x needs approval.", kind: "approval" });
    await tick();
    expect(player.log).toEqual(["codex: Codex finished the long task.", "<stop>", "flow:x: Flow x needs approval."]);
    await drain(player);
    // The cut-off line comes back after the alert, ahead of later normal lines.
    expect(player.log.slice(3)).toEqual(["codex: Codex finished the long task.", "run:2: Run two finished."]);
    expect(player.maxConcurrent).toBe(1);
  });

  it("an alert does not cut off another alert", async () => {
    const { bus, player } = makeBus();
    void bus.speak({ agent: "codex", text: "Codex needs approval.", kind: "approval" });
    await tick();
    void bus.speak({ agent: "flow:y", text: "Flow y has a question.", kind: "question" });
    await tick();
    expect(player.log).not.toContain("<stop>");
    await drain(player);
    expect(player.log).toEqual(["codex: Codex needs approval.", "flow:y: Flow y has a question."]);
  });

  it("collapses a repeat of the line being spoken", async () => {
    const { bus, player } = makeBus();
    const a = bus.speak({ agent: "codex", text: "Codex finished.", kind: "finished" });
    await tick();
    const b = bus.speak({ agent: "codex", text: "Codex finished.", kind: "finished" });
    await drain(player);
    await Promise.all([a, b]);
    expect(player.log).toEqual(["codex: Codex finished."]);
  });

  it("stays silent when muted and in quiet hours, and resolves at once", async () => {
    const muted = makeBus({ muted: true });
    await muted.bus.speak({ agent: "codex", text: "Codex finished.", kind: "finished" });
    expect(muted.player.log).toEqual([]);
    const night = makeBus({ quietHours: { enabled: true, start: "22:00", end: "07:00", allowAlerts: false } }, new Date(2026, 0, 1, 2, 0));
    await night.bus.speak({ agent: "codex", text: "Codex needs approval.", kind: "approval" });
    expect(night.player.log).toEqual([]);
  });

  it("stopAll empties the queue and stops the current line (barge-in)", async () => {
    const { bus, player } = makeBus();
    const all = [1, 2, 3].map((n) => bus.speak({ agent: `run:${n}`, text: `Run ${n} finished.`, kind: "finished" }));
    await tick();
    expect(bus.state.queue).toBe(2);
    bus.stopAll();
    await Promise.all(all);
    await tick();
    expect(player.log).toEqual(["run:1: Run 1 finished.", "<stop>"]);
    expect(bus.state).toEqual({ speaking: false, agent: null, queue: 0 });
  });

  it("cuts long lines to the read-aloud length", async () => {
    const { bus, player } = makeBus({ maxChars: 60 });
    void bus.speak({ agent: "codex", text: "Codex finished. " + "It changed a great many files in the project. ".repeat(5), kind: "finished" });
    await tick();
    expect(player.playing!.text.length).toBeLessThanOrEqual(60);
    await drain(player);
  });

  it("ducks page media while a line plays and restores it after", async () => {
    const media = [{ volume: 0.8, paused: false }, { volume: 1, paused: true }];
    const restore = duckMedia({ querySelectorAll: () => media });
    expect(media[0].volume).toBeCloseTo(0.2);
    expect(media[1].volume).toBe(1);
    restore();
    expect(media[0].volume).toBe(0.8);
  });

  it("three agents at once are each heard once, in turn", async () => {
    const { bus, player } = makeBus();
    const lines = [
      { agent: "claude-code", text: "Claude Code finished.", kind: "finished" },
      { agent: "antigravity:gemini", text: "Antigravity has a question.", kind: "question" },
      { agent: "model:engine/qwen3.5-2b", text: "The small model finished.", kind: "finished" },
    ];
    const p = lines.flatMap((l) => [bus.speak(l), bus.speak(l)]);
    await drain(player);
    await Promise.all(p);
    const heard = player.log.filter((l) => l !== "<stop>");
    // Claude Code was cut off by the question, then heard in full after it.
    expect(heard).toEqual(["claude-code: Claude Code finished.", "antigravity:gemini: Antigravity has a question.", "claude-code: Claude Code finished.", "model:engine/qwen3.5-2b: The small model finished."]);
    expect(new Set(heard).size).toBe(3);
    expect(player.maxConcurrent).toBe(1);
  });
});

describe("voice bus contract", () => {
  beforeEach(() => vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => {}, removeItem: () => {} }));
  afterEach(() => vi.unstubAllGlobals());

  it("exports speak, stopAll and the reactive voiceBus", async () => {
    const m = await import("./voicebus.svelte");
    expect(typeof m.speak).toBe("function");
    expect(typeof m.stopAll).toBe("function");
    expect(m.voiceBus).toEqual({ speaking: false, agent: null, queue: 0 });
  });
});
