import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import type { AgentRunRecord, AttributedMessage } from "../agents/types";
import type { RunRecord as ClaudeRunRecord } from "../claudeapi";
import { markerFor } from "../plansdelegate";
import {
  OnceSet,
  emitOnce,
  gist,
  lineForAgentDone,
  lineForAgentEvent,
  lineForApproval,
  lineForChatReply,
  coveredByVoiceTurn,
  setVoiceTurn,
  lineForClaudeDone,
  lineForClaudeEvent,
  lineForFlowEvent,
  lineForRunEvent,
  type Line,
} from "./agentspeech";
import {
  AGENTS_KEY,
  DEFAULT_VOICES,
  VOICE_KEYS,
  agentKeyFor,
  loadAgentVoices,
  loadBusPolicy,
  resetAgentVoice,
  saveAgentVoice,
  saveBusPolicy,
  tierOf,
} from "./agentvoices";
import { VoiceBusCore, type Player } from "./voicebus.svelte";
import { DEFAULT_POLICY, type BusPolicy, type QueuedLine } from "./voicequeue";

class MemStorage {
  m = new Map<string, string>();
  getItem(k: string) {
    return this.m.get(k) ?? null;
  }
  setItem(k: string, v: string) {
    this.m.set(k, String(v));
  }
  removeItem(k: string) {
    this.m.delete(k);
  }
}

let store: MemStorage;
beforeEach(() => {
  store = new MemStorage();
  vi.stubGlobal("localStorage", store);
});
afterEach(() => vi.unstubAllGlobals());

const rec = (over: Partial<AgentRunRecord>): AgentRunRecord =>
  ({ id: "r1", agent: "codex", role: null, task: "Fix the build", status: "ok", started_ms: 1, finished_ms: 2, summary: { model: "m", session_id: null, text: "", tools: [], files: [], input_tokens: 0, output_tokens: 0 }, changed: null, unrestricted: false, note: null, thread_id: null, ...over }) as unknown as AgentRunRecord;
const msg = (body: string, label = ""): AttributedMessage => ({ run_id: "r1", agent: "codex", agent_label: label, model: "m", role: null, ok: true, body, input_tokens: 0, output_tokens: 0, cost_usd: null, files_changed: [], review_run: null }) as unknown as AttributedMessage;

describe("agent voice identities", () => {
  it("maps every agent kind and model tier to its own voice key", () => {
    expect(agentKeyFor("blade")).toBe("blade");
    expect(agentKeyFor("claude-code:opus")).toBe("claude_code");
    expect(agentKeyFor("antigravity:gemini-4-argon-high")).toBe("antigravity");
    expect(agentKeyFor("codex")).toBe("codex");
    expect(agentKeyFor("run:abc")).toBe("run");
    expect(agentKeyFor("flow:nightly.flow.json")).toBe("flow");
    expect(agentKeyFor("subagent")).toBe("subagent");
    expect(agentKeyFor("model:engine/qwen3.5-2b")).toBe("builtin_tiny");
    expect(agentKeyFor("model:engine/qwen3.5-4b")).toBe("builtin_small");
    expect(agentKeyFor("model:lmstudio/qwen3-30b-a3b")).toBe("builtin_large");
    expect(agentKeyFor("model:anthropic/claude-haiku")).toBe("builtin_cloud");
    expect(agentKeyFor("model:@cloud")).toBe("builtin_cloud");
    expect(tierOf("@local")).toBe("small");
    expect(tierOf("@cluster")).toBe("large");
  });

  it("gives every identity a distinct voice, Blade inheriting the assistant's", () => {
    expect(DEFAULT_VOICES.blade.backend).toBe("inherit");
    const sigs = VOICE_KEYS.filter((k) => k !== "blade").map((k) => `${DEFAULT_VOICES[k].voice}|${DEFAULT_VOICES[k].rate}|${DEFAULT_VOICES[k].pitch}`);
    expect(new Set(sigs).size).toBe(sigs.length);
  });

  it("saves only edits, validates junk, and resets", () => {
    saveAgentVoice("codex", { voice: "en-gb", rate: 1.4 });
    expect(JSON.parse(store.getItem(AGENTS_KEY)!)).toEqual({ codex: { voice: "en-gb", rate: 1.4 } });
    expect(loadAgentVoices().codex).toMatchObject({ voice: "en-gb", rate: 1.4, pitch: DEFAULT_VOICES.codex.pitch });
    store.setItem(AGENTS_KEY, JSON.stringify({ codex: { voice: "--evil", rate: 99, backend: "sh" }, flow: "junk" }));
    expect(loadAgentVoices().codex).toMatchObject({ voice: DEFAULT_VOICES.codex.voice, rate: 2, backend: "espeak_ng" });
    expect(loadAgentVoices().flow).toEqual(DEFAULT_VOICES.flow);
    store.setItem(AGENTS_KEY, "{not json");
    expect(loadAgentVoices().codex).toEqual(DEFAULT_VOICES.codex);
    saveAgentVoice("codex", { pitch: 0.7 });
    expect(resetAgentVoice("codex")).toEqual(DEFAULT_VOICES.codex);
    expect(loadAgentVoices().codex).toEqual(DEFAULT_VOICES.codex);
  });

  it("stores bus settings and refuses junk", () => {
    expect(loadBusPolicy()).toEqual(DEFAULT_POLICY);
    saveBusPolicy({ readMode: "summary", maxChars: 5000, quietHours: { enabled: true, start: "23:00", end: "06:30", allowAlerts: true } });
    const p = loadBusPolicy();
    expect(p).toMatchObject({ readMode: "summary", maxChars: 1200, quietHours: { enabled: true, start: "23:00", end: "06:30", allowAlerts: true } });
    store.setItem("mn.voice.bus", JSON.stringify({ quietHours: { start: "25:99" }, agentKinds: ["finished", "rm -rf"], mutedAgents: ["codex", "nobody"] }));
    expect(loadBusPolicy()).toMatchObject({ quietHours: { start: "22:00" }, agentKinds: ["finished"], mutedAgents: ["codex"] });
  });
});

describe("spoken lines", () => {
  it("keeps lines short", () => {
    expect(gist("Fixed the **build**. Then I did lots more work on it.")).toBe("Fixed the build.");
    expect(gist("x ".repeat(200), 30).length).toBeLessThanOrEqual(31);
  });

  it("agent runs: finished, blocked, plan hand-offs, nothing for cancelled", () => {
    expect(lineForAgentDone(rec({}), msg("Fixed the build. Details follow.", "Codex"))).toMatchObject({ agent: "codex", kind: "finished", text: "Codex finished. Fixed the build." });
    expect(lineForAgentDone(rec({ status: "error", note: "quota hit" }), null)).toMatchObject({ kind: "blocked", text: "Codex stopped with an error. quota hit" });
    expect(lineForAgentDone(rec({ status: "cancelled" }), null)).toBeNull();
    const plan = rec({ agent: "claude-code", task: `${markerFor("board", 3)}\nDo it` });
    expect(lineForAgentDone(plan, msg(""))!.text).toBe("Claude Code finished plan step 3.");
    expect(lineForAgentDone({ ...plan, status: "error" }, null)!.text).toBe("Claude Code is blocked on plan step 3.");
  });

  it("agent events: questions, sub-agents, usage limits", () => {
    const tools = new Map<string, string>();
    expect(lineForAgentEvent("r", "antigravity:g", { kind: "tool_use", id: "t1", name: "ask_question", summary: "" }, tools)).toMatchObject({ kind: "question", text: "Antigravity has a question." });
    expect(lineForAgentEvent("r", "codex", { kind: "tool_use", id: "t2", name: "delegate", summary: "" }, tools)).toBeNull();
    expect(lineForAgentEvent("r", "codex", { kind: "tool_result", id: "t2", ok: true, summary: "" }, tools)).toMatchObject({ agent: "subagent", text: "Sub-agent for Codex finished." });
    expect(lineForAgentEvent("r", "codex", { kind: "error", error: "rate_limit", message: "", retry_after_ms: null }, tools)).toMatchObject({ kind: "blocked" });
    expect(lineForAgentEvent("r", "codex", { kind: "error", error: "network", message: "", retry_after_ms: null }, tools)).toBeNull();
  });

  it("runs, flows, the Claude column, chat and approvals", () => {
    const goals = new Map<string, string>();
    expect(lineForRunEvent("7", { type: "run_started", recipe: "answer", goal: "Find the flaky test", model: "m", tier: "small", strategies: [] }, goals)).toBeNull();
    expect(lineForRunEvent("7", { type: "done", summary: "" }, goals)).toMatchObject({ agent: "run:7", text: "Run finished. Find the flaky test." });
    expect(lineForRunEvent("7", { type: "ask", question: "Which board?" }, goals)).toMatchObject({ kind: "question", text: "The run has a question. Which board?" });
    const names = new Map<string, string>();
    const req = { id: "q1", kind: "approval", flow_id: "f", flow_name: "Nightly", run_id: "fr", node: "n" } as never;
    expect(lineForFlowEvent({ run_id: "fr", flow_id: "f", event: { kind: "waiting", request: req } }, names)).toMatchObject({ agent: "flow:f", kind: "approval", text: "Flow Nightly needs approval." });
    expect(lineForFlowEvent({ run_id: "fr", flow_id: "f", event: { kind: "finished", status: { status: "done", summary: "" } } }, names)!.text).toBe("Flow Nightly finished.");
    expect(lineForFlowEvent({ run_id: "fr", flow_id: "f", event: { kind: "node_started", node: "a", seq: 1 } }, names)).toBeNull();
    const cr = { id: "c1", prompt: "go", status: "ok", result: "All tests pass." } as ClaudeRunRecord;
    expect(lineForClaudeDone(cr)).toMatchObject({ agent: "claude-code", text: "Claude Code finished. All tests pass." });
    expect(lineForClaudeEvent("c1", { kind: "result", session_id: "", subtype: "", is_error: false, text: "", turns: 1, duration_ms: 1, cost_usd: null, denials: [{ tool: "Bash", input: {} }] })!.text).toBe("Claude Code needs approval for one tool.");
    expect(lineForChatReply("engine/qwen3.5-2b", "Hello.", "m1")).toMatchObject({ agent: "model:engine/qwen3.5-2b", kind: "replies" });
    expect(lineForApproval(3, "chat", "fs_write")).toMatchObject({ agent: "blade", text: "A tool needs approval to run fs write." });
    expect(lineForApproval(4, "flow:x", "fs_write")).toBeNull();
  });
});

/** One fake agent per kind, all talking through one bus. */
describe("every agent speaks once, in its own voice", () => {
  class Recorder implements Player {
    heard: { key: string; text: string }[] = [];
    async play(l: QueuedLine) {
      this.heard.push({ key: agentKeyFor(l.agent), text: l.text });
    }
    stop() {}
  }

  const fakeAgents = (): Line[] => {
    const tools = new Map<string, string>();
    lineForAgentEvent("s", "codex", { kind: "tool_use", id: "d", name: "delegate", summary: "" }, tools);
    const goals = new Map([["9", "Sweep warnings"]]);
    return [
      lineForChatReply("engine/qwen3.5-2b", "The pin is GPIO 4.", "m1")!,
      lineForAgentDone(rec({ agent: "model:anthropic/claude-haiku" }), msg("Done.", "Claude Haiku"))!,
      lineForAgentDone(rec({ id: "cc", agent: "claude-code" }), msg("Refactor done."))!,
      lineForAgentEvent("ag", "antigravity:g", { kind: "tool_use", id: "q", name: "ask_question", summary: "" }, tools)!,
      lineForAgentDone(rec({ id: "cx", agent: "codex", status: "error" }), null)!,
      lineForRunEvent("9", { type: "give_up", reason: "budget" as never, summary: "" }, goals)!,
      lineForFlowEvent({ run_id: "f1", flow_id: "nightly", event: { kind: "finished", status: { status: "done", summary: "" } } }, new Map())!,
      lineForAgentEvent("s", "codex", { kind: "tool_result", id: "d", ok: true, summary: "" }, tools)!,
      lineForAgentDone(rec({ id: "pl", agent: "codex", task: `${markerFor("p", 2)}\nx` }), msg(""))!,
    ];
  };

  async function runAll(policy: Partial<BusPolicy>, now = new Date(2026, 0, 1, 12, 0)) {
    const player = new Recorder();
    const p = { ...DEFAULT_POLICY, ...policy };
    const bus = new VoiceBusCore({ player, policy: () => p, now: () => now, bladeAllows: () => true });
    const once = new OnceSet();
    const lines = fakeAgents();
    // Every event arrives twice (re-emits, double listeners): still said once.
    const all = [...lines, ...lines].map((l) => (emitOnce(l, once, (r) => bus.speak(r)), l));
    await new Promise((r) => setTimeout(r, 0));
    await new Promise((r) => setTimeout(r, 0));
    return { player, all };
  }

  it("each kind is heard once, with its own voice key", async () => {
    const { player } = await runAll({});
    const keys = player.heard.map((h) => h.key);
    expect(new Set(keys)).toEqual(new Set(["builtin_tiny", "builtin_cloud", "claude_code", "antigravity", "codex", "run", "flow", "subagent"]));
    expect(player.heard.map((h) => h.text)).toContain("Codex finished plan step 2.");
    const texts = player.heard.map((h) => h.text);
    expect(new Set(texts).size).toBe(texts.length);
    expect(player.heard).toHaveLength(9);
    // The question (an alert) jumps the queue: heard right after the line already playing.
    expect(player.heard[1]).toEqual({ key: "antigravity", text: "Antigravity has a question." });
  });

  it("respects mute and quiet hours", async () => {
    expect((await runAll({ muted: true })).player.heard).toEqual([]);
    const night = await runAll({ quietHours: { enabled: true, start: "22:00", end: "07:00", allowAlerts: false } }, new Date(2026, 0, 1, 23, 0));
    expect(night.player.heard).toEqual([]);
    const someAlerts = await runAll({ quietHours: { enabled: true, start: "22:00", end: "07:00", allowAlerts: true } }, new Date(2026, 0, 1, 23, 0));
    expect(someAlerts.player.heard.map((h) => h.key)).toEqual(["antigravity"]);
    const noCodex = await runAll({ mutedAgents: ["codex"] });
    expect(noCodex.player.heard.some((h) => h.key === "codex")).toBe(false);
  });
});

describe("voice turns are not spoken twice", () => {
  it("quiets replies and finished lines during a voice turn, but not questions or blocks", () => {
    const reply = lineForChatReply("engine/qwen3.5-2b", "The pin is GPIO 4.", "m9");
    const ask = { agent: "claude-code", kind: "question", text: "Claude has a question.", once: "x" };
    const blocked = { agent: "claude-code", kind: "blocked", text: "Claude is blocked.", once: "y" };
    expect(coveredByVoiceTurn(reply)).toBe(false);
    setVoiceTurn(true);
    expect(coveredByVoiceTurn(reply)).toBe(true);
    expect(coveredByVoiceTurn({ ...blocked, kind: "finished" })).toBe(true);
    expect(coveredByVoiceTurn(ask)).toBe(false);
    expect(coveredByVoiceTurn(blocked)).toBe(false);
    setVoiceTurn(false);
    expect(coveredByVoiceTurn(reply)).toBe(false);
    setVoiceTurn(false); // never goes negative
    setVoiceTurn(true);
    expect(coveredByVoiceTurn(reply)).toBe(true);
    setVoiceTurn(false);
  });
});
