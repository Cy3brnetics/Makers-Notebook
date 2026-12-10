// Mirrors of crates/mn-agents types (serde shapes). Keep in sync with the crate.

export type AgentKind = "builtin" | "claude_code" | "antigravity" | "codex" | "custom";
/** `claude-code`, `claude-code:opus`, `antigravity:gemini-4-argon-high`, `codex`, `model:engine/qwen3.5-9b`, `model:@local`; a provider instance `claude-code@claude-work`, `custom@opencode`. */
export type AgentRef = string;
export type Vendor = "anthropic" | "google" | "open_ai" | "open_weights" | "other";
export type AgentClass = "local" | "cluster" | "cloud";
export type CostModel = "local" | "subscription" | "free_tier" | "api";
export type McpSupport = "native" | "per_run" | "global_config" | "none";
export type RunMode = "read_only" | "edit";
export type Privacy = "any" | "private" | "local_only";
export type ErrorKind = "quota" | "rate_limit" | "auth" | "network" | "unsupported" | "timeout" | "crash" | "denied" | "other";

export type RoleKey =
  | "chat"
  | "planner"
  | "coder"
  | "reviewer"
  | "researcher"
  | "tester"
  | "cad"
  | "writer"
  | "autocomplete"
  | "quick"
  | "vision"
  | "embeddings";

export interface Capabilities {
  can_edit_files: boolean;
  can_run_shell: boolean;
  mcp: McpSupport;
  cost: CostModel;
  sandboxes: string[];
  approval_modes: string[];
  context_tokens: number | null;
  routes_approvals: boolean;
  vision: boolean;
  resumable: boolean;
}

export interface BackendInfo {
  kind: AgentKind;
  label: string;
  program: string;
  vendor: Vendor;
  class: AgentClass;
  caps: Capabilities;
  models: string[];
  notes: string[];
}

export type QuotaState = { state: "unknown" } | { state: "ok" } | { state: "exhausted"; until_ms: number | null; message: string };

export interface Detection {
  installed: boolean;
  path: string | null;
  version: string | null;
  logged_in: boolean | null;
  auth_method: string | null;
  quota: QuotaState;
  models: string[];
  problem: string | null;
}

export interface RosterEntry {
  info: BackendInfo;
  detection: Detection | null;
}

export type PickerGroup = "local" | "cluster" | "api" | "agents";

export interface PickerEntry {
  agent: AgentRef;
  label: string;
  group: PickerGroup;
  cost: CostModel;
  class: AgentClass;
  usable: boolean;
  problem: string | null;
  /** An agent that edits files / runs commands, not only a chat model. */
  acts: boolean;
}

export type Condition = "always" | "on_limit" | "offline";

export interface Candidate {
  agent: AgentRef;
  /** Omitted means "always". */
  when?: Condition;
}

export interface RoleBudget {
  max_usd_per_run?: number;
  max_usd_per_day?: number;
  max_tokens_per_run?: number;
}

export interface RoleAssignment {
  candidates: Candidate[];
  budget?: RoleBudget;
  privacy?: Privacy;
  second_opinion?: boolean;
}

/** `roles.json` v2. */
export interface RoleAssignments {
  version: number;
  preset?: string;
  roles: Partial<Record<RoleKey, RoleAssignment>>;
}

export interface RoleSpecView {
  key: RoleKey;
  label: string;
  objective: string;
  output: string;
  mode: RunMode;
  default_privacy: Privacy;
  /** Agent CLIs can fill it. */
  agents_ok: boolean;
}

export type RolesScope = "effective" | "global" | "project";

export interface RolesView {
  scope: RolesScope;
  roles: RoleAssignments;
  warnings: string[];
  /** A project is open (project scope available). */
  has_project: boolean;
  /** The project has its own roles.json. */
  project_overrides: boolean;
}

export interface PresetInfo {
  id: string;
  label: string;
  description: string;
}

export type SkipReason =
  | { reason: "privacy"; needed: Privacy }
  | { reason: "cloud_disabled" }
  | { reason: "local_only_context" }
  | { reason: "cannot_fill_role" }
  | { reason: "unavailable"; problem: string }
  | { reason: "cooldown"; kind: ErrorKind; until_ms: number; message: string }
  | { reason: "offline" }
  | { reason: "budget"; cap: string }
  | { reason: "same_vendor"; vendor: Vendor }
  | { reason: "excluded" }
  | { reason: "condition" }
  | { reason: "no_such_model" };

export type Skip = { agent: AgentRef } & SkipReason;

export interface Resolution {
  role: RoleKey;
  agent: AgentRef;
  listed: AgentRef;
  index: number;
  class: AgentClass;
  vendor: Vendor;
  cost: CostModel;
  mode: RunMode;
  privacy: Privacy;
  budget: RoleBudget | null;
  skipped: Skip[];
  note: string | null;
}

export interface NoAgent {
  role: RoleKey;
  skipped: Skip[];
  message: string;
}

export type ResolveResult = { ok: true; resolution: Resolution } | { ok: false; error: NoAgent };

export type MentionTarget = { type: "agent"; value: AgentRef } | { type: "role"; value: RoleKey };

export interface MentionName {
  name: string;
  target: MentionTarget;
  label: string;
}

export type AgentEvent =
  | { kind: "started"; model: string; session_id: string | null; tools: number }
  | { kind: "text"; delta: string }
  | { kind: "thinking"; delta: string }
  | { kind: "tool_use"; id: string; name: string; summary: string }
  | { kind: "tool_result"; id: string; ok: boolean; summary: string }
  | { kind: "file_edit"; path: string }
  | { kind: "usage"; input_tokens: number; output_tokens: number; cost_usd: number | null }
  | { kind: "notice"; text: string }
  | { kind: "error"; error: ErrorKind; message: string; retry_after_ms: number | null }
  | { kind: "done"; ok: boolean; summary: string; session_id: string | null; turns: number; duration_ms: number };

export interface ToolStep {
  id: string;
  name: string;
  summary: string;
  ok: boolean | null;
  result: string;
}

export interface RunSummary {
  model: string;
  session_id: string | null;
  text: string;
  tools: ToolStep[];
  files: string[];
  input_tokens: number;
  output_tokens: number;
  cost_usd: number | null;
  notices: string[];
  error: [ErrorKind, string] | null;
  retry_after_ms: number | null;
  ok: boolean | null;
  turns: number;
  duration_ms: number;
}

export type AgentRunStatus = "running" | "ok" | "error" | "cancelled";

export interface AgentRunRecord {
  id: string;
  agent: AgentRef;
  role: RoleKey | null;
  task: string;
  status: AgentRunStatus;
  started_ms: number;
  finished_ms: number | null;
  summary: RunSummary;
  changed: string[] | null;
  unrestricted: boolean;
  note: string | null;
  thread_id: string | null;
  /** A reviewer run's reply parsed as findings. */
  findings?: Findings | null;
}

export type Severity = "blocker" | "major" | "minor" | "nit";

export interface Finding {
  severity: Severity;
  file: string | null;
  line: number | null;
  title: string;
  detail: string;
  suggestion: string;
}

/** The reviewer role's reply (mn_agents::roles::Findings). */
export interface Findings {
  verdict: "approve" | "changes_requested";
  summary: string;
  findings: Finding[];
}

export interface AttributedMessage {
  run_id: string;
  agent: AgentRef;
  agent_label: string;
  model: string;
  role: RoleKey | null;
  ok: boolean;
  body: string;
  input_tokens: number;
  output_tokens: number;
  cost_usd: number | null;
  files_changed: string[];
  review_run: string | null;
  error: ErrorKind | null;
  duration_ms: number;
}

export interface Focus {
  path: string | null;
  lines: string | null;
  selection: string | null;
}

/** What the UI asks for; the backend resolves, briefs, guards and starts. */
export interface StartRequest {
  /** Explicit agent (picker / @agent). Null: route by `role`. */
  agent: AgentRef | null;
  /** Role whose contract and routing apply (default `chat`, or `coder` in an agent column). */
  role: RoleKey | null;
  task: string;
  thread_id: string | null;
  focus: Focus | null;
  mode: RunMode | null;
  model: string | null;
  /** Bypass permissions/sandbox for this one run. Only after the red confirmation. */
  unrestricted: boolean;
  /** Continue this backend session (agent column follow-ups). */
  resume: string | null;
}

export interface StartedRun {
  record: AgentRunRecord;
  /** Routing note when the first choice was skipped. */
  note: string | null;
  /** Things to know before it runs (no approval routing, no bridge, …). */
  warnings: string[];
}

export interface FallbackSuggestion {
  agent: AgentRef;
  text: string;
}

export interface EnvVar {
  key: string;
  value: string;
}

export interface ProviderInstanceConfig {
  id: string;
  kind: string;
  display_name: string;
  enabled: boolean;
  binary_path: string | null;
  home_path: string | null;
  shadow_home_path: string | null;
  launch_args: string;
  default_model: string | null;
  env_vars: EnvVar[];
  /** Custom CLI: "stdin" (default) or "arg"; a launch argument `{prompt}` places it anywhere. */
  prompt_mode?: string;
}

/** What sub-agents did in a chat thread (mn_workflow::delegate::LedgerView). */
export interface LedgerView {
  children: number;
  running: number;
  this_turn: number;
  tokens_this_turn: number;
  local_tokens: number;
  cluster_tokens: number;
  cloud_tokens: number;
  cloud_usd: number;
  line: string;
}

export interface ProvidersFile {
  instances: ProviderInstanceConfig[];
}
