// Every agent speaks: turns agent, run, flow, Claude column, sub-agent and
// plan hand-off events into short spoken lines on the voice bus, each in its
// own voice. Lines: finished / blocked / needs approval / question, once each.
//
// Pure builders (tested) + startAgentVoices(), which subscribes to the app
// events and is started from one onMount line in App.svelte.

import type { AgentEvent, AgentRunRecord, AttributedMessage } from "../agents/types";
import type { RunEvent } from "../runsapi";
import type { FlowEventMsg } from "../flow/types";
import type { RunRecord as ClaudeRunRecord, ClaudeEvent } from "../claudeapi";
import { delegationOf } from "../plansdelegate";
import { agentKeyFor, DEFAULT_VOICES } from "./agentvoices";
import type { SpeakRequest } from "./voicequeue";

export interface Line extends SpeakRequest {
  /** Once-only key: the same key is never spoken twice. */
  once: string;
}

/** First sentence, at most `max` characters, without markdown noise. */
export function gist(text: string, max = 90): string {
  const t = text
    .replace(/```[\s\S]*?(```|$)/g, " ")
    .replace(/[*_`#>|]/g, "")
    .replace(/\s+/g, " ")
    .trim();
  const m = /^(.{8,}?[.!?])(\s|$)/.exec(t);
  let s = m ? m[1] : t;
  if (s.length > max) s = `${s.slice(0, max).replace(/\s+\S*$/, "")}.`;
  return s;
}

/** Spoken name for an agent ref. */
export function nameFor(agent: string, label?: string | null): string {
  if (label && label.trim()) return label.trim();
  return DEFAULT_VOICES[agentKeyFor(agent)].label;
}

function planPrefix(task: string): string {
  const d = delegationOf(task);
  return d ? `Plan step ${d.n}` : "";
}

/** A finished agent run (built-in model, Claude Code, Antigravity, Codex). */
export function lineForAgentDone(run: AgentRunRecord, msg: AttributedMessage | null): Line | null {
  const who = nameFor(run.agent, msg?.agent_label);
  const step = planPrefix(run.task);
  const base = { agent: run.agent };
  if (run.status === "ok") {
    const what = gist(msg?.body || run.summary?.text || "");
    const head = step ? `${who} finished ${step.toLowerCase()}.` : `${who} finished.`;
    return { ...base, kind: "finished", text: what ? `${head} ${what}` : head, once: `agent:${run.id}:end` };
  }
  if (run.status === "error") {
    const head = step ? `${who} is blocked on ${step.toLowerCase()}.` : `${who} stopped with an error.`;
    return { ...base, kind: "blocked", text: run.note ? `${head} ${gist(run.note, 80)}` : head, once: `agent:${run.id}:end` };
  }
  return null; // cancelled: the user did that
}

const ASK_TOOLS = /^(ask_question|ask_user|ask_human|question|askuserquestion)$/i;

/** Live agent events: questions, blocking errors and sub-agents. `tools` maps tool ids to names. */
export function lineForAgentEvent(run: string, agent: string, e: AgentEvent, tools: Map<string, string>): Line | null {
  const who = nameFor(agent);
  switch (e.kind) {
    case "tool_use":
      tools.set(e.id, e.name);
      if (ASK_TOOLS.test(e.name)) return { agent, kind: "question", text: `${who} has a question.`, once: `agent:${run}:ask:${e.id}` };
      return null;
    case "tool_result":
      if (tools.get(e.id) === "delegate") return { agent: "subagent", kind: e.ok ? "finished" : "blocked", text: e.ok ? `Sub-agent for ${who} finished.` : `Sub-agent for ${who} failed.`, once: `agent:${run}:delegate:${e.id}` };
      return null;
    case "error":
      if (e.error === "rate_limit" || e.error === "auth" || e.error === "quota") return { agent, kind: "blocked", text: e.error === "auth" ? `${who} is blocked. It needs you to sign in.` : `${who} is blocked by a usage limit.`, once: `agent:${run}:blocked` };
      return null;
    case "notice":
      if (/approv/i.test(e.text)) return { agent, kind: "approval", text: `${who} needs approval.`, once: `agent:${run}:approval:${gist(e.text, 40)}` };
      return null;
    default:
      return null;
  }
}

/** mn-loop runs. `goals` keeps each run's goal from `run_started`. */
export function lineForRunEvent(id: string, e: RunEvent, goals: Map<string, string>): Line | null {
  const agent = `run:${id}`;
  if (e.type === "run_started") {
    goals.set(id, e.goal);
    return null;
  }
  const goal = goals.get(id);
  const what = goal ? ` ${gist(goal, 60).replace(/[.!?]$/, "")}.` : "";
  switch (e.type) {
    case "done":
      return { agent, kind: "finished", text: `Run finished.${what}`, once: `run:${id}:end` };
    case "ask":
      return { agent, kind: "question", text: `The run has a question. ${gist(e.question, 100)}`, once: `run:${id}:ask:${gist(e.question, 40)}` };
    case "give_up":
      return { agent, kind: "blocked", text: `The run stopped.${what}`, once: `run:${id}:end` };
    case "tool_called":
      if (e.name === "delegate") return { agent: "subagent", kind: e.ok ? "finished" : "blocked", text: e.ok ? "A sub-agent finished for the run." : "A sub-agent failed for the run.", once: `run:${id}:delegate:${gist(e.output, 30)}` };
      return null;
    default:
      return null;
  }
}

const prettyFlow = (id: string) => id.replace(/\.flow(\.json)?$/, "").replace(/[-_]+/g, " ").trim();

/** Flow runs. `names` keeps flow names seen on waiting requests. */
export function lineForFlowEvent(m: FlowEventMsg, names: Map<string, string>): Line | null {
  const agent = `flow:${m.flow_id}`;
  const e = m.event;
  if (e.kind === "waiting") {
    names.set(m.flow_id, e.request.flow_name);
    const n = e.request.flow_name || prettyFlow(m.flow_id);
    return e.request.kind === "approval"
      ? { agent, kind: "approval", text: `Flow ${n} needs approval.`, once: `flow:${m.run_id}:wait:${e.request.id}` }
      : { agent, kind: "question", text: `Flow ${n} has a question.`, once: `flow:${m.run_id}:wait:${e.request.id}` };
  }
  if (e.kind !== "finished") return null;
  const n = names.get(m.flow_id) || prettyFlow(m.flow_id);
  const s = e.status;
  if (s.status === "done") return { agent, kind: "finished", text: `Flow ${n} finished.`, once: `flow:${m.run_id}:end` };
  if (s.status === "failed") return { agent, kind: "blocked", text: `Flow ${n} failed${s.node ? ` at ${s.node}` : ""}.`, once: `flow:${m.run_id}:end` };
  if (s.status === "stopped") return { agent, kind: "blocked", text: `Flow ${n} stopped.`, once: `flow:${m.run_id}:end` };
  return null;
}

/** The Claude Code column (claude://done). */
export function lineForClaudeDone(r: ClaudeRunRecord): Line | null {
  const agent = "claude-code";
  const step = planPrefix(r.prompt);
  if (r.status === "ok") {
    const what = gist(r.result || "");
    const head = step ? `Claude Code finished ${step.toLowerCase()}.` : "Claude Code finished.";
    return { agent, kind: "finished", text: what ? `${head} ${what}` : head, once: `claude:${r.id}:end` };
  }
  if (r.status === "error") return { agent, kind: "blocked", text: step ? `Claude Code is blocked on ${step.toLowerCase()}.` : "Claude Code stopped with an error.", once: `claude:${r.id}:end` };
  return null;
}

/** Claude column live events: denied tools mean it needs approval. */
export function lineForClaudeEvent(run: string, e: ClaudeEvent): Line | null {
  if (e.kind === "result" && e.denials.length > 0) {
    const n = e.denials.length;
    return { agent: "claude-code", kind: "approval", text: `Claude Code needs approval for ${n === 1 ? "one tool" : `${n} tools`}.`, once: `claude:${run}:denials` };
  }
  if (e.kind === "tool_use" && ASK_TOOLS.test(e.name)) return { agent: "claude-code", kind: "question", text: "Claude Code has a question.", once: `claude:${run}:ask:${e.id}` };
  return null;
}

/** Built-in model chat reply (ai.svelte.ts). Spoken as a reply, in the model tier's voice. */
export function lineForChatReply(modelRef: string, text: string, id: string): Line | null {
  const t = text.trim();
  if (!t) return null;
  return { agent: modelRef.startsWith("model:") ? modelRef : `model:${modelRef}`, kind: "replies", text: t, once: `chat:${id}` };
}

/** A tool approval prompt (mcp://approval): who is asking, from the origin. */
export function lineForApproval(id: number, origin: string, tool: string): Line | null {
  const o = origin.toLowerCase();
  // Agent CLIs, runs and flows say their own approval lines; chat and others get a short one from Blade.
  if (/^(flow|run)[:/]/.test(o)) return null;
  const agent = /claude|antigravity|codex/.test(o) ? o.replace(/^agent[-_]?run:/, "") : "blade";
  const who = agent === "blade" ? "A tool" : nameFor(agent);
  return { agent, kind: "approval", text: `${who} needs approval to run ${tool.replace(/[_.]+/g, " ")}.`, once: `approval:${id}` };
}

/** Remembers spoken keys so each line is said once (bounded). */
export class OnceSet {
  private seen = new Set<string>();
  constructor(private max = 1000) {}
  take(key: string): boolean {
    if (this.seen.has(key)) return false;
    this.seen.add(key);
    if (this.seen.size > this.max) this.seen.delete(this.seen.values().next().value as string);
    return true;
  }
}

export type SpeakFn = (req: SpeakRequest) => Promise<void>;

/** Hand a line to the bus once. */
export function emitOnce(line: Line | null, once: OnceSet, speakFn: SpeakFn): boolean {
  if (!line || !once.take(line.once)) return false;
  const { once: _k, ...req } = line;
  void speakFn(req);
  return true;
}

const shared = new OnceSet();

// A voice conversation turn speaks its own short reply. While one is in flight,
// the chat reply and the agent's "finished" line stay quiet, or the same answer is heard twice.
let voiceTurns = 0;
export function setVoiceTurn(on: boolean): void {
  voiceTurns = Math.max(0, voiceTurns + (on ? 1 : -1));
}
export function inVoiceTurn(): boolean {
  return voiceTurns > 0;
}
/** Lines a voice turn already covers: replies and "finished". Questions, approvals and blocks still speak. */
export function coveredByVoiceTurn(line: Line | null): boolean {
  return !!line && inVoiceTurn() && (line.kind === "replies" || line.kind === "finished");
}

/** For ai.svelte.ts: speak a finished chat reply through the bus. */
export async function speakChatReply(modelRef: string, text: string, id: string): Promise<void> {
  const line = lineForChatReply(modelRef, text, id);
  if (coveredByVoiceTurn(line)) return;
  const { speak } = await import("./voicebus.svelte");
  emitOnce(line, shared, speak);
}

/**
 * Subscribe to every agent source. Returns a cleanup function. Safe outside
 * Tauri (the web build): subscriptions that fail are skipped.
 */
export function startAgentVoices(): () => void {
  const offs: (() => void)[] = [];
  let stopped = false;
  const add = (p: Promise<() => void>) =>
    p.then((off) => (stopped ? off() : offs.push(off))).catch(() => {
      /* not in the desktop app */
    });
  void (async () => {
    const [{ speak }, agents, runs, flows, claude, api] = await Promise.all([
      import("./voicebus.svelte"),
      import("../agents/api"),
      import("../runsapi"),
      import("../flow/api"),
      import("../claudeapi"),
      import("../api"),
    ]);
    const tools = new Map<string, string>();
    const agentOf = new Map<string, string>();
    const goals = new Map<string, string>();
    const flowNames = new Map<string, string>();
    const say = (l: Line | null) => emitOnce(l, shared, speak);
    // Live events carry only the run id; learn its agent ref from the runs list once.
    let refreshing: Promise<void> | null = null;
    const refresh = () =>
      (refreshing ??= agents.agentsApi
        .runs()
        .then((rs) => rs.forEach((r) => agentOf.set(r.id, r.agent)))
        .catch(() => {})
        .finally(() => (refreshing = null)));
    add(
      agents.onAgentEvent((run, e) => {
        if (e.kind === "started" || e.kind === "text" || e.kind === "thinking" || e.kind === "usage") return;
        const go = () => say(lineForAgentEvent(run, agentOf.get(run) ?? "agent", e, tools));
        if (agentOf.has(run)) go();
        else void refresh().then(go);
      }),
    );
    add(
      agents.onAgentDone((run, msg) => {
        agentOf.set(run.id, run.agent);
        const line = lineForAgentDone(run, msg);
        if (!coveredByVoiceTurn(line)) say(line);
      }),
    );
    add(runs.onRunEvent((id, e) => say(lineForRunEvent(id, e, goals))));
    add(flows.onFlowEvent((m) => say(lineForFlowEvent(m, flowNames))));
    add(claude.onClaudeEvent((run, e) => say(lineForClaudeEvent(run, e))));
    add(claude.onClaudeDone((r) => say(lineForClaudeDone(r))));
    add(api.onMcpApproval(({ id, request }) => say(lineForApproval(id, request.origin, request.tool))));
  })().catch(() => {});
  return () => {
    stopped = true;
    offs.splice(0).forEach((f) => f());
  };
}
