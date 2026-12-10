// Folding a run's live events into what AgentRunCard / AgentColumn show
// (mirrors mn_agents::result::RunSummary::apply).
import type { AgentEvent, AttributedMessage, ErrorKind, Finding, Findings, RunSummary, Severity } from "./types";

export function emptySummary(): RunSummary {
  return { model: "", session_id: null, text: "", tools: [], files: [], input_tokens: 0, output_tokens: 0, cost_usd: null, notices: [], error: null, retry_after_ms: null, ok: null, turns: 0, duration_ms: 0 };
}

export function applyAgentEvent(s: RunSummary, e: AgentEvent): RunSummary {
  const n: RunSummary = { ...s, tools: s.tools, files: s.files, notices: s.notices };
  switch (e.kind) {
    case "started":
      if (e.model) n.model = e.model;
      n.session_id = e.session_id ?? n.session_id;
      break;
    case "text":
      n.text = s.text + e.delta;
      break;
    case "thinking":
      break;
    case "tool_use":
      n.tools = [...s.tools, { id: e.id, name: e.name, summary: e.summary, ok: null, result: "" }];
      break;
    case "tool_result": {
      const tools = [...s.tools];
      for (let i = tools.length - 1; i >= 0; i--) {
        if (tools[i].id === e.id && tools[i].ok === null) {
          tools[i] = { ...tools[i], ok: e.ok, result: e.summary };
          break;
        }
      }
      n.tools = tools;
      break;
    }
    case "file_edit":
      if (!s.files.includes(e.path)) n.files = [...s.files, e.path];
      break;
    case "usage":
      n.input_tokens = e.input_tokens;
      n.output_tokens = e.output_tokens;
      if (e.cost_usd != null) n.cost_usd = e.cost_usd;
      break;
    case "notice":
      n.notices = [...s.notices, e.text];
      break;
    case "error":
      n.error = [e.error, e.message];
      n.retry_after_ms = e.retry_after_ms;
      break;
    case "done":
      n.ok = e.ok;
      if (!s.text.trim() && e.ok) n.text = e.summary;
      n.session_id = e.session_id ?? n.session_id;
      n.turns = e.turns;
      if (e.duration_ms > 0) n.duration_ms = e.duration_ms;
      n.tools = s.tools.map((t) => (t.ok === null ? { ...t, ok: false } : t));
      break;
  }
  return n;
}

export const ERROR_LABEL: Record<ErrorKind, string> = {
  quota: "Out of quota",
  rate_limit: "Rate limited",
  auth: "Not logged in",
  network: "Cannot connect",
  unsupported: "Not supported",
  timeout: "Time limit reached",
  crash: "Agent stopped unexpectedly",
  denied: "Permission refused",
  other: "Failed",
};

/** Errors after which offering another agent makes sense. */
export function offersFallback(kind: ErrorKind | null | undefined): boolean {
  return kind === "quota" || kind === "rate_limit" || kind === "auth" || kind === "network" || kind === "unsupported" || kind === "crash";
}

export function formatTokens(n: number): string {
  return n >= 1000 ? `${(n / 1000).toFixed(1)}k` : String(n);
}

/** `Claude Code (claude-sonnet-5-5) · coder · 12.3k tokens · $0.04 · 2 files` (mirrors AttributedMessage::byline). */
export function byline(m: AttributedMessage): string {
  const parts = [!m.model || m.agent_label.includes(m.model) ? m.agent_label : `${m.agent_label} (${m.model})`];
  if (m.role) parts.push(m.role);
  const tokens = m.input_tokens + m.output_tokens;
  if (tokens > 0) parts.push(`${formatTokens(tokens)} tokens`);
  if (m.cost_usd != null) parts.push(`$${m.cost_usd.toFixed(2)}`);
  if (m.files_changed.length) parts.push(`${m.files_changed.length} file${m.files_changed.length === 1 ? "" : "s"}`);
  if (!m.ok) parts.push("failed");
  return parts.join(" · ");
}

/** Live usage line while running. */
export function usageLine(s: RunSummary): string {
  const t = s.input_tokens + s.output_tokens;
  const bits: string[] = [];
  if (t) bits.push(`${formatTokens(t)} tokens`);
  if (s.cost_usd != null) bits.push(`$${s.cost_usd.toFixed(2)}`);
  if (s.files.length) bits.push(`${s.files.length} file${s.files.length === 1 ? "" : "s"}`);
  return bits.join(" · ");
}

/** The run as a Claude Code run record, for ClaudeReview (review commands are keyed by run id). */
export function toClaudeRun(r: import("./types").AgentRunRecord): import("../claudeapi").RunRecord {
  return {
    id: r.id,
    prompt: r.task,
    session_id: r.summary.session_id,
    resumed: null,
    status: r.status,
    started_ms: r.started_ms,
    finished_ms: r.finished_ms,
    turns: r.summary.turns,
    duration_ms: r.summary.duration_ms,
    cost_usd: r.summary.cost_usd,
    model: r.summary.model || r.agent,
    result: r.summary.text,
    error: r.summary.error?.[1] ?? null,
    files: r.summary.files,
    denials: [],
    asked: false,
    changed: r.changed ? r.changed.length : null,
  };
}

const SEVERITY_ORDER: Record<Severity, number> = { blocker: 0, major: 1, minor: 2, nit: 3 };

/** Findings most severe first (stable within a severity). */
export function sortedFindings(f: Findings): Finding[] {
  return [...f.findings].sort((a, b) => SEVERITY_ORDER[a.severity] - SEVERITY_ORDER[b.severity]);
}

/** `src/a.rs:12`, `src/a.rs`, or "" when the finding names no file. */
export function findingLocation(f: Finding): string {
  if (!f.file) return "";
  return f.line != null ? `${f.file}:${f.line}` : f.file;
}

export function verdictLabel(f: Findings): string {
  return f.verdict === "approve" ? "Approved" : "Changes requested";
}
