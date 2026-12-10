// Debugger state for the flow canvas: built from the live event stream
// (`flow://event`) or from a stored run record. Pure functions.
import type { EdgeSample, FlowEvent, HumanRequest, Json, NodeStats, RunRecord, Status, StopReason, Usage } from "./types";

export type NodeState = "idle" | "running" | "done" | "error" | "paused" | "waiting";

export interface NodeView {
  state: NodeState;
  stats?: NodeStats;
  error?: string;
}

export interface EdgeView {
  samples: EdgeSample[];
  /** Increments on every message (restart the pulse animation). */
  pulse: number;
}

export interface RunView {
  runId: string | null;
  flowId: string | null;
  unattended: boolean;
  status: Status | null;
  nodes: Record<string, NodeView>;
  edges: Record<string, EdgeView>;
  usage: Usage;
  log: { level: string; text: string; node: string | null }[];
  waiting: HumanRequest | null;
}

const ZERO: Usage = { model_calls: 0, tokens: 0, cost_usd: 0, tool_calls: 0 };

export function emptyRun(): RunView {
  return { runId: null, flowId: null, unattended: false, status: null, nodes: {}, edges: {}, usage: { ...ZERO }, log: [], waiting: null };
}

const blank = (): NodeStats => ({ runs: 0, errors: 0, last_ms: 0, total_ms: 0, tokens: 0, model_calls: 0, cost_usd: 0, last_error: null });

export function applyEvent(v: RunView, e: FlowEvent, samplesPerEdge = 5): RunView {
  const node = (id: string, patch: Partial<NodeView>): RunView => ({ ...v, nodes: { ...v.nodes, [id]: { ...(v.nodes[id] ?? { state: "idle" }), ...patch } } });
  switch (e.kind) {
    case "started":
      return { ...emptyRun(), runId: e.run_id, flowId: e.flow_id, unattended: e.unattended, status: { status: "running" } };
    case "node_started": {
      const stats = { ...(v.nodes[e.node]?.stats ?? blank()) };
      stats.runs += 1;
      return node(e.node, { state: "running", stats, error: undefined });
    }
    case "node_finished": {
      const prev = v.nodes[e.node]?.stats ?? blank();
      const stats = e.stats ?? { ...prev, last_ms: e.ms, total_ms: prev.total_ms + e.ms };
      const out = node(e.node, { state: "done", stats });
      return v.waiting?.node === e.node ? { ...out, waiting: null } : out;
    }
    case "node_failed":
      return node(e.node, { state: "error", error: e.handled_by ? `${e.error} (handled by ${e.handled_by})` : e.error });
    case "edge": {
      const prev = v.edges[e.edge] ?? { samples: [], pulse: 0 };
      const samples = [...prev.samples, e.sample].slice(-samplesPerEdge);
      return { ...v, edges: { ...v.edges, [e.edge]: { samples, pulse: prev.pulse + 1 } } };
    }
    case "log":
      return { ...v, log: [...v.log, { level: e.level, text: e.text, node: e.node }].slice(-200) };
    case "paused":
      return { ...node(e.node, { state: "paused" }), status: { status: "paused", node: e.node } };
    case "waiting":
      return { ...node(e.request.node, { state: "waiting" }), waiting: e.request, status: { status: "waiting", request: e.request } };
    case "usage":
      return { ...v, usage: e.usage };
    case "finished": {
      const nodes: Record<string, NodeView> = {};
      for (const [id, n] of Object.entries(v.nodes)) nodes[id] = n.state === "running" || n.state === "paused" || n.state === "waiting" ? { ...n, state: "idle" } : n;
      return { ...v, nodes, status: e.status, waiting: null };
    }
  }
}

/** The view of a stored run (history, replay). */
export function fromRecord(rec: RunRecord): RunView {
  const nodes: Record<string, NodeView> = {};
  for (const [id, s] of Object.entries(rec.nodes)) nodes[id] = { state: s.errors > 0 && s.last_error ? "error" : "done", stats: s, error: s.last_error ?? undefined };
  const edges: Record<string, EdgeView> = {};
  for (const [k, samples] of Object.entries(rec.edges)) edges[k] = { samples, pulse: 0 };
  return {
    runId: rec.run_id,
    flowId: rec.flow_id,
    unattended: rec.unattended,
    status: rec.status,
    nodes,
    edges,
    usage: rec.usage,
    log: rec.log.map((l) => ({ level: l.level, text: l.text, node: l.node })),
    waiting: rec.status.status === "waiting" ? rec.status.request : null,
  };
}

/** `120 ms`, `1.4 s · 2.3k tok · $0.12` (same as `NodeStats::badge`). */
export function badge(s: NodeStats): string {
  let out = s.last_ms >= 1000 ? `${(s.last_ms / 1000).toFixed(1)} s` : `${s.last_ms} ms`;
  if (s.tokens > 0) out += s.tokens >= 1000 ? ` · ${(s.tokens / 1000).toFixed(1)}k tok` : ` · ${s.tokens} tok`;
  if (s.cost_usd > 0) out += ` · $${s.cost_usd.toFixed(2)}`;
  return out;
}

export const STOP_TEXT: Record<StopReason, string> = {
  cancelled: "stopped by you",
  max_runtime: "ran out of time",
  max_model_calls: "hit the model-call limit",
  max_tokens: "hit the token limit",
  max_cost: "hit the cost limit",
  max_node_runs: "hit the node-run limit",
  backpressure: "had too many messages in flight",
  diverged: "no longer matches the recorded run",
};

export function statusLine(s: Status): string {
  switch (s.status) {
    case "ready":
      return "Ready";
    case "running":
      return "Running";
    case "paused":
      return `Paused before ${s.node}`;
    case "waiting":
      return `Waiting for you: ${s.request.title}`;
    case "done":
      return `Done: ${s.summary}`;
    case "failed":
      return `Failed${s.node ? ` at ${s.node}` : ""}: ${s.error}`;
    case "stopped":
      return `Stopped: ${STOP_TEXT[s.reason] ?? s.reason}${s.detail ? ` (${s.detail})` : ""}`;
  }
}

export const isLive = (s: Status | null): boolean => !!s && (s.status === "running" || s.status === "paused" || s.status === "waiting");

/** Short text of a value for wire peeks and badges. */
export function preview(v: Json, max = 120): string {
  const t = typeof v === "string" ? v : JSON.stringify(v) ?? "";
  return t.length > max ? `${t.slice(0, max)}…` : t;
}
