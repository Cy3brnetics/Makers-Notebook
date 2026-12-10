// Types shared by the flow editor (crate mn-flow). Field names match the
// Rust serde output exactly.

export type Json = null | boolean | number | string | Json[] | { [k: string]: Json };

export interface FlowNode {
  id: string;
  type: string;
  label?: string;
  params?: Record<string, Json>;
  /** [x, y] in canvas units. */
  position: [number, number];
  disabled?: boolean;
}

/** `node.port` on both ends. */
export interface FlowEdge {
  from: string;
  to: string;
}

export interface SubFlow {
  id: string;
  name: string;
  nodes: FlowNode[];
  edges: FlowEdge[];
}

export interface Limits {
  max_runtime_ms: number;
  max_model_calls: number;
  max_tokens: number;
  max_cost_usd: number;
  max_iterations: number;
  max_node_runs: number;
}

export interface Flow {
  schema_version: number;
  id: string;
  name: string;
  description?: string;
  /** Granted by the user (the effective set also needs this machine's ledger). */
  capabilities: string[];
  limits: Limits;
  triggers: FlowNode[];
  nodes: FlowNode[];
  edges: FlowEdge[];
  subflows?: SubFlow[];
}

export type Category = "trigger" | "ai" | "tool" | "logic" | "data" | "human" | "code";
export type PortType = "any" | "event" | "text" | "number" | "bool" | "object" | "list" | "result";
export type ParamKind =
  | "text"
  | "long_text"
  | "template"
  | "expr"
  | "number"
  | "int"
  | "bool"
  | "enum"
  | "json"
  | "map"
  | "list"
  | "tool"
  | "topic"
  | "glob"
  | "regex"
  | "cron"
  | "code"
  | "subflow"
  | "secret";
export type BlockShape = "hat" | "stack" | "c" | "if_else" | "switch" | "cap";

export interface ParamSpec {
  name: string;
  kind: ParamKind;
  default: Json;
  required: boolean;
  about: string;
  options?: string[];
  min?: number;
  max?: number;
}

export interface PortSpec {
  name: string;
  type: PortType;
  about: string;
  loop_back?: boolean;
}

export interface NodeSpec {
  type: string;
  category: Category;
  title: string;
  about: string;
  params: ParamSpec[];
  inputs: PortSpec[];
  outputs: PortSpec[];
  container: boolean;
  block: BlockShape;
  dynamic_outputs?: string;
  sample: Json;
  timeout_ms: number;
  hidden: boolean;
  needs: string;
}

export interface RecipeInfo {
  name: string;
  title: string;
  about: string;
  params: ParamSpec[];
  groups: [string, boolean][];
  paid: boolean;
}

export interface Catalog {
  schema_version: number;
  categories: { id: Category; title: string }[];
  nodes: NodeSpec[];
  recipes: RecipeInfo[];
  /** `produced`: something in the desktop app publishes it. */
  topics: { name: string; available: boolean; produced: boolean }[];
  signals: { name: string; about: string }[];
  observation_keys: string[];
  tool_groups: { group: string; about: string }[];
  capabilities: { form: string; about: string }[];
  limits: Limits;
}

export interface Starter {
  id: string;
  title: string;
  about: string;
  flow: Flow;
}

// ---------------------------------------------------------------- validation, capabilities

export interface Problem {
  severity: "error" | "warning";
  at: string;
  message: string;
}

export interface Need {
  capability: string;
  nodes: string[];
  why: string;
}

export interface CapabilityReport {
  needs: Need[];
  granted: string[];
  missing: Need[];
  extra: string[];
  unattended_can: string[];
  unattended_never: string[];
  summary: string;
}

/** What `flow_load` / `flow_save` return. */
export interface FlowView {
  path: string;
  flow: Flow;
  /** File ∩ this machine's grants: what the flow may really use. */
  effective: string[];
  /** In the file but never granted on this machine (pulled, copied). */
  requested: string[];
  changed_since_grant: boolean;
  report: CapabilityReport;
  problems: Problem[];
}

export interface FlowEntry {
  path: string;
  id: string;
  name: string;
  description: string;
  triggers: string[];
  nodes: number;
  error: string | null;
}

/** A gateway tool (from `ai_tools_list`). */
export interface ToolRow {
  name: string;
  description?: string;
  group: string;
  safety: "read_only" | "state_changing" | "actuating";
}

// ---------------------------------------------------------------- runs

export interface Usage {
  model_calls: number;
  tokens: number;
  cost_usd: number;
  tool_calls: number;
}

export interface EdgeSample {
  at_ms: number;
  value: Json;
  truncated: boolean;
}

export interface NodeStats {
  runs: number;
  errors: number;
  last_ms: number;
  total_ms: number;
  tokens: number;
  model_calls: number;
  cost_usd: number;
  last_error: string | null;
}

export interface HumanRequest {
  id: string;
  kind: "approval" | "ask";
  flow_id: string;
  flow_name: string;
  run_id: string;
  node: string;
  title: string;
  detail: string;
  choices: string[];
  unattended: boolean;
  deadline_ms: number | null;
}

export type HumanReply = { reply: "approved" } | { reply: "denied" } | { reply: "answer"; value: Json };

export type StopReason = "cancelled" | "max_runtime" | "max_model_calls" | "max_tokens" | "max_cost" | "max_node_runs" | "backpressure" | "diverged";

export type Status =
  | { status: "ready" }
  | { status: "running" }
  | { status: "paused"; node: string }
  | { status: "waiting"; request: HumanRequest }
  | { status: "done"; summary: string }
  | { status: "failed"; node: string | null; error: string }
  | { status: "stopped"; reason: StopReason; detail: string };

export type FlowEvent =
  | { kind: "started"; run_id: string; flow_id: string; trigger: string; unattended: boolean }
  | { kind: "node_started"; node: string; seq: number }
  | { kind: "node_finished"; node: string; ms: number; outputs: string[]; stats?: NodeStats }
  | { kind: "node_failed"; node: string; error: string; handled_by: string | null }
  | { kind: "edge"; edge: string; sample: EdgeSample }
  | { kind: "log"; node: string | null; level: string; text: string }
  | { kind: "paused"; node: string }
  | { kind: "waiting"; request: HumanRequest }
  | { kind: "usage"; usage: Usage }
  | { kind: "finished"; status: Status };

/** Payload of the `flow://event` Tauri event. */
export interface FlowEventMsg {
  run_id: string;
  flow_id: string;
  event: FlowEvent;
}

export interface LogLine {
  at_ms: number;
  node: string | null;
  level: string;
  text: string;
}

export interface RunRecord {
  schema_version: number;
  run_id: string;
  flow_id: string;
  flow_name: string;
  flow_fingerprint: string;
  trigger: string;
  payload: Json;
  unattended: boolean;
  started_at_ms: number;
  finished_at_ms: number | null;
  status: Status;
  usage: Usage;
  nodes: Record<string, NodeStats>;
  edges: Record<string, EdgeSample[]>;
  outputs: Record<string, Json>;
  log: LogLine[];
  journal: unknown[];
  replay_of: string | null;
}

export interface RunSummary {
  run_id: string;
  status: string;
  trigger: string;
  unattended: boolean;
  started_at_ms: number;
  finished_at_ms: number | null;
  usage: Usage;
  replay_of: string | null;
}
