// Typed wrappers for the Claude Code commands and events (src-tauri/src/claude.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { Diagnostic } from "./api";

/** One parsed line of a run (`mn_claude::events::Event`). */
export type ClaudeEvent =
  | { kind: "init"; session_id: string; model: string; cwd: string; permission_mode: string; version: string; tools: number; mcp_servers: { name: string; status: string }[] }
  | { kind: "text"; text: string; parent: string | null }
  | { kind: "thinking"; text: string }
  | { kind: "tool_use"; id: string; name: string; input: unknown; parent: string | null }
  | { kind: "tool_result"; id: string; content: string; is_error: boolean }
  | { kind: "result"; session_id: string; subtype: string; is_error: boolean; text: string; turns: number; duration_ms: number; cost_usd: number | null; denials: { tool: string; input: unknown }[] }
  | { kind: "notice"; text: string }
  | { kind: "file_changed"; path: string }
  | { kind: "stderr"; text: string };

export type RunStatus = "running" | "ok" | "error" | "cancelled";

/** What is kept about a run (`mn_claude::history::RunRecord`). */
export interface RunRecord {
  id: string;
  prompt: string;
  session_id: string | null;
  resumed: string | null;
  status: RunStatus;
  started_ms: number;
  finished_ms: number | null;
  turns: number;
  duration_ms: number;
  cost_usd: number | null;
  model: string | null;
  result: string;
  error: string | null;
  /** Project-relative files the run's edit tools changed. */
  files: string[];
  /** Refused actions, e.g. `Bash: npm install`. */
  denials: string[];
  /** Permission requests went to the app's approval prompt. */
  asked: boolean;
  /** Files that differ from the run's baseline, however they were changed; absent when no baseline was recorded. */
  changed?: number | null;
  /** Requests that reached the approval prompt, with the answer. */
  permissions?: PermissionAnswer[];
  /** Deny rules of the privacy firewall the run started with. */
  deny_rules?: number;
  /** Only the app's own MCP bridge was connected. */
  strict_mcp?: boolean;
  /** The turn and cost limits the run started with. */
  limits?: { max_turns: number | null; max_usd: number | null };
  /** Set when the runner stopped the run for passing its cost limit. */
  over_budget?: string | null;
  /** The project's checks as last run after this run. */
  checks?: ChecksOutcome | null;
}

export interface PermissionAnswer {
  ts_ms: number;
  tool: string;
  summary: string;
  allowed: boolean;
}

/** One check's result as kept with a run (`mn_claude::verify::CheckBrief`). */
export interface CheckBrief {
  id: string;
  label: string;
  /** passed | failed | timed_out | cancelled | error */
  status: string;
  errors: number;
  warnings: number;
  duration_ms: number;
  /** At most 30, errors first. */
  diagnostics: Diagnostic[];
  error: string | null;
}

export interface ChecksOutcome {
  started_ms: number;
  finished_ms: number;
  /** The project's state just before the checks started. */
  fingerprint: string;
  results: CheckBrief[];
}

export type VerifyStatus = "verified" | "checks_failed" | "not_verified" | "no_checks";

/** Whether a run is verified, and why (`mn_claude::verify::Verification`). */
export interface Verification {
  status: VerifyStatus;
  reason: string;
  /** Configured checks that did not pass. */
  failed: string[];
  /** Configured checks with no result. */
  missing: string[];
  /** The project is not as the checks saw it. */
  changed_since: boolean;
}

/** Spending limits; null is "no limit" (`mn_claude::budget::Caps`). */
export interface Caps {
  run_usd: number | null;
  run_turns: number | null;
  day_usd: number | null;
  day_turns: number | null;
}

/** One reason things are hidden from a run (`mn_claude::firewall::Group`). */
export interface FirewallGroup {
  id: string;
  title: string;
  patterns: string[];
  /** Hidden from Read, Grep and Glob. */
  read: boolean;
  /** Protected from Edit and Write. */
  edit: boolean;
}

export interface Firewall {
  groups: FirewallGroup[];
  notes: string[];
  /** Why runs are refused in this project, when they are. */
  blocked: string | null;
  summary: string;
  rules: number;
}

/** One run in the audit log, with its latest checks (`mn_claude::audit::Entry`). */
export interface AuditEntry {
  ts_ms: number;
  run: string;
  session_id: string | null;
  resumed: string | null;
  model: string | null;
  prompt: string;
  /** ok | error | cancelled */
  outcome: string;
  error: string | null;
  cost_usd: number | null;
  turns: number;
  duration_ms: number;
  files: string[];
  files_total: number;
  permissions: PermissionAnswer[];
  denials: string[];
  deny_rules: number;
  strict_mcp: boolean;
  max_turns: number | null;
  max_usd: number | null;
  checks: { id: string; status: string; errors: number; warnings: number; duration_ms: number }[];
  verified: VerifyStatus | null;
  checks_ms: number | null;
}

export type ChangeKind = "added" | "modified" | "deleted";

/** One file a run changed (`mn_claude::review::FileSummary`). */
export interface ReviewFile {
  path: string;
  kind: ChangeKind;
  binary: boolean;
  /** Text, but too large to show as a diff. */
  too_large: boolean;
  /** The pre-run state can be put back. */
  restorable: boolean;
  /** Why the file is not shown as a diff or cannot be restored. */
  problem: string | null;
  added: number;
  removed: number;
  hunks: number;
  /** Hunks rejected so far. */
  rejected: number;
  state: "applied" | "partial" | "rejected";
  /** The file no longer holds what the review left in it. */
  edited: boolean;
  accepted: boolean;
}

export interface ReviewLine {
  kind: "context" | "add" | "remove";
  old: number | null;
  new: number | null;
  text: string;
}

export interface ReviewHunk {
  index: number;
  header: string;
  lines: ReviewLine[];
  /** `edited`: the lines were changed after the run ended, so rejecting is refused. */
  state: "applied" | "rejected" | "edited";
  accepted: boolean;
}

/** A changed file with its text before and after the run (`null`: absent, binary, too large or not saved). */
export interface ReviewFileDetail extends ReviewFile {
  before: string | null;
  after: string | null;
  diff: ReviewHunk[];
}

export interface RunDiff {
  run: string;
  finished_ms: number;
  files: ReviewFile[];
  /** More files changed than are listed. */
  truncated: boolean;
}

export interface RejectAll {
  rejected: string[];
  refused: { path: string; reason: string }[];
}

export interface ClaudeStatus {
  found: boolean;
  path: string | null;
  version: string | null;
  error: string | null;
  /** The app's MCP tools (and its approval prompt) can be connected to runs. */
  bridge: boolean;
  running: string | null;
}

export interface ClaudeSettings {
  /** Permission rules that run without asking, usually `Bash(<command>:*)`. */
  allow: string[];
  /** Ask in the app for anything else (needs `bridge`); otherwise it is refused. */
  ask: boolean;
  model: string | null;
  /** Connect only the app's own MCP bridge, not the account's connectors. */
  strict_mcp: boolean;
  /** Run the project's checks when a run finishes. */
  auto_checks: boolean;
  /** Give runs the `maker-plugin` skill (written to the project's .claude/skills/). */
  teach_plugins: boolean;
  caps: Caps;
  default_allow: string[];
  /** Entries of the last save that were not valid rules. */
  rejected: string[];
  /** What today's runs in this project have used. */
  usage: { day: number; usd: number; turns: number; runs: number };
  usage_text: string;
}

/** What the user can change (`claude_set_settings`). */
export type ClaudeSettingsInput = Pick<ClaudeSettings, "allow" | "ask" | "model" | "strict_mcp" | "auto_checks" | "caps" | "teach_plugins">;

/** The saved settings with `patch` applied, as a save expects: a field the form
 * doesn't touch keeps its saved value (a missing one would reset to the default). */
export function settingsInput(s: ClaudeSettings, patch: Partial<ClaudeSettingsInput> = {}): ClaudeSettingsInput {
  return { allow: s.allow, ask: s.ask, model: s.model, strict_mcp: s.strict_mcp, auto_checks: s.auto_checks, caps: s.caps, teach_plugins: s.teach_plugins, ...patch };
}

export const claudeApi = {
  status: () => invoke<ClaudeStatus>("claude_status"),
  settings: () => invoke<ClaudeSettings>("claude_settings"),
  setSettings: (settings: ClaudeSettingsInput) => invoke<ClaudeSettings>("claude_set_settings", { settings }),
  /** What a run in this project cannot read or write. */
  firewall: () => invoke<Firewall>("claude_firewall"),
  /** The newest runs in the project's audit log, newest first. */
  audit: (limit?: number) => invoke<AuditEntry[]>("claude_audit", { limit }),
  /** Is this finished run verified by the project's checks? */
  verification: (id: string) => invoke<Verification>("claude_verification", { id }),
  /** Call just before running the checks for a finished run. */
  checksBegin: (id: string) => invoke<void>("claude_checks_begin", { id }),
  /** Store the results of the checks begun with `checksBegin`. */
  checksRecord: (id: string, results: CheckBrief[]) => invoke<{ run: RunRecord; verification: Verification }>("claude_checks_record", { id, results }),
  runs: () => invoke<RunRecord[]>("claude_runs"),
  start: (prompt: string, resume: string | null) => invoke<RunRecord>("claude_start", { prompt, resume }),
  cancel: (id: string) => invoke<void>("claude_cancel", { id }),
  /** What a finished run changed, while its baseline is kept. */
  runDiff: (id: string) => invoke<RunDiff>("claude_run_diff", { id }),
  runFile: (id: string, path: string) => invoke<ReviewFileDetail>("claude_run_file", { id, path }),
  /** Put back the pre-run lines of `hunks`, or the whole file with `null`. Rejects with the reason when a later edit is in the way. */
  runReject: (id: string, path: string, hunks: number[] | null) => invoke<ReviewFileDetail>("claude_run_reject", { id, path, hunks }),
  runRejectAll: (id: string) => invoke<RejectAll>("claude_run_reject_all", { id }),
  /** Mark hunks, a file (`hunks` null) or the run (`path` null) as reviewed and kept. Changes no file. */
  runAccept: (id: string, path: string | null, hunks: number[] | null, accepted: boolean) => invoke<void>("claude_run_accept", { id, path, hunks, accepted }),
};

export const onClaudeEvent = (cb: (run: string, event: ClaudeEvent) => void): Promise<UnlistenFn> =>
  listen<{ run: string; event: ClaudeEvent }>("claude://event", (e) => cb(e.payload.run, e.payload.event));
export const onClaudeDone = (cb: (run: RunRecord) => void): Promise<UnlistenFn> =>
  listen<{ run: RunRecord }>("claude://done", (e) => cb(e.payload.run));
