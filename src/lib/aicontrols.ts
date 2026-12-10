// AI controls and transparency: what tools the AI may use and how, the guard
// between the app and the model (crate mn-guard), and what context a turn
// would carry (crate mn-context, mn-index). Typed wrappers plus the pure logic
// the AI controls column needs.
import { invoke } from "@tauri-apps/api/core";
import { tauriArgs } from "./tauriargs";

// ---------------------------------------------------------------- tools

export type ToolMode = "off" | "ask" | "ask_once" | "allow";
export type Safety = "read_only" | "state_changing" | "actuating";
export const MODES: ToolMode[] = ["off", "ask", "ask_once", "allow"];

export const MODE_LABEL: Record<ToolMode, string> = { off: "Off", ask: "Ask", ask_once: "Ask once", allow: "Allow" };
export const MODE_HELP: Record<ToolMode, string> = {
  off: "Hidden from the AI; calls are refused.",
  ask: "You approve every call.",
  ask_once: "You approve once per session (per tool and device).",
  allow: "Runs without asking.",
};
export const SAFETY_LABEL: Record<Safety, string> = { read_only: "read-only", state_changing: "changes state", actuating: "hardware" };

export interface ToolRow {
  name: string;
  description: string;
  input_schema: unknown;
  safety: Safety;
  source: "builtin" | { external: string } | string;
  group: string;
  /** Effective mode (after clamping). */
  mode: ToolMode;
  default_mode: ToolMode;
  tool_override: ToolMode | null;
  group_override: ToolMode | null;
  allowed_modes: ToolMode[];
}

export interface ToolControls {
  schema_version: number;
  modes: Record<string, ToolMode>;
  groups: Record<string, ToolMode>;
  read_only_session: boolean;
  max_calls_per_minute: number;
  max_result_bytes: number;
  write_globs_deny: string[];
}

export interface ControlsPatch {
  read_only_session?: boolean;
  max_calls_per_minute?: number;
  max_result_bytes?: number;
  write_globs_deny?: string[];
}

export interface ModeChange {
  mode: ToolMode | null;
  reason: string | null;
}

export interface AuditRecord {
  ts_ms: number;
  tool: string;
  origin: string;
  device: string | null;
  args: string;
  decision: string;
  status: string;
  detail: string | null;
}

export const MIN_RESULT_BYTES = 1024;
export const MAX_RESULT_BYTES = 1_000_000;

/** How one row's mode selector reads. */
export interface ModeView {
  /** Value of the tool selector: "" = inherit (group or default). */
  selected: ToolMode | "";
  effective: ToolMode;
  /** Where the effective mode comes from. */
  from: "tool" | "group" | "default";
  /** The selector's "inherit" option text, e.g. "Group: Ask" or "Default: Allow". */
  inheritLabel: string;
  /** Set when the requested mode was tightened for safety. */
  limited: string | null;
  /** Modes offered in the tool selector (only the allowed ones). */
  options: ToolMode[];
}

export function modeView(r: ToolRow): ModeView {
  const requested = r.tool_override ?? r.group_override ?? null;
  const from: ModeView["from"] = r.tool_override ? "tool" : r.group_override ? "group" : "default";
  const options = MODES.filter((m) => r.allowed_modes.includes(m));
  const inheritBase = r.group_override ?? r.default_mode;
  const inheritLabel = `${r.group_override ? "Group" : "Default"}: ${MODE_LABEL[clampTo(inheritBase, options)]}`;
  const limited = requested && requested !== r.mode ? `${MODE_LABEL[requested]} is not available for this tool; it uses ${MODE_LABEL[r.mode]}.` : null;
  return { selected: r.tool_override ?? "", effective: r.mode, from, inheritLabel, limited, options };
}

/** The most relaxed allowed mode not above `want` (modes are ordered off < ask < ask_once < allow). */
export function clampTo(want: ToolMode, allowed: ToolMode[]): ToolMode {
  const rank = MODES.indexOf(want);
  for (let i = rank; i >= 0; i--) if (allowed.includes(MODES[i])) return MODES[i];
  return "off";
}

export interface ToolGroup {
  group: string;
  tools: ToolRow[];
  /** Group override (`null`: none). */
  override: ToolMode | null;
  /** Modes at least one tool of the group can take: the group selector offers these. */
  options: ToolMode[];
  /** Tools in the group whose effective mode differs from the group's setting. */
  exceptions: number;
}

/** Rows grouped by `group` (groups and tools sorted by name). */
export function groupTools(rows: ToolRow[], filter = ""): ToolGroup[] {
  const q = filter.trim().toLowerCase();
  const by = new Map<string, ToolRow[]>();
  for (const r of rows) {
    if (q && !`${r.name} ${r.group} ${r.description}`.toLowerCase().includes(q)) continue;
    by.set(r.group, [...(by.get(r.group) ?? []), r]);
  }
  return [...by.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([group, tools]) => {
      tools.sort((a, b) => a.name.localeCompare(b.name));
      const override = tools[0]?.group_override ?? null;
      const options = MODES.filter((m) => tools.some((t) => t.allowed_modes.includes(m)));
      const exceptions = override ? tools.filter((t) => t.mode !== override).length : 0;
      return { group, tools, override, options, exceptions };
    });
}

export function sourceLabel(s: ToolRow["source"]): string {
  if (s === "builtin" || s === "Builtin") return "built-in";
  if (typeof s === "string") return s;
  return s && "external" in s ? `MCP: ${s.external}` : "external";
}

export function parseGlobs(text: string): string[] {
  return [...new Set(text.split(/\r?\n/).map((l) => l.trim()).filter(Boolean))];
}

// ---------------------------------------------------------------- guard

export interface GuardSettings {
  redact_secrets: boolean;
  strip_hidden: boolean;
  flag_injection: boolean;
  block_on_injection: boolean;
  max_inbound_chars: number;
  max_tool_calls_per_turn: number;
  max_calls_per_tool_per_turn: number;
  taint_requires_approval: boolean;
  allowed_url_hosts: string[];
  shell_deny: string[];
}

export type Severity = "info" | "warn" | "high";

export interface GuardLogEntry {
  ts_ms?: number;
  at?: string;
  rule: string;
  severity: Severity;
  /** e.g. "web page example.com", "tool read_file", "user". */
  source?: string | { [k: string]: unknown } | null;
  detail?: string;
  count?: number;
  /** Where it was found: inbound, outbound, tool. */
  stage?: string;
}

/** Plain-language help for each guard setting. */
export const GUARD_HELP: Record<keyof GuardSettings, { label: string; help: string }> = {
  redact_secrets: { label: "Mask secrets", help: "API keys, tokens and passwords are replaced by a placeholder before anything reaches the model, and masked in replies." },
  strip_hidden: { label: "Remove hidden characters", help: "Invisible characters (zero-width, direction overrides, terminal codes) can hide instructions. Always on for web pages, tool results, downloads and plugins." },
  flag_injection: { label: "Detect prompt injection", help: "Looks for text that tries to give the AI new instructions, such as \"ignore previous instructions\"." },
  block_on_injection: { label: "Withhold suspicious content", help: "When untrusted content (web, tools, downloads) clearly tries to take over the AI, the AI gets a short notice instead of the content." },
  max_inbound_chars: { label: "Size cap per item (characters)", help: "Longer content is cut (start and end kept). 0 = no cap." },
  max_tool_calls_per_turn: { label: "Tool calls per message", help: "How many tool calls the AI may make while answering one message. 0 = no limit." },
  max_calls_per_tool_per_turn: { label: "Calls per tool per message", help: "How often one tool may run while answering one message. 0 = no limit." },
  taint_requires_approval: { label: "Ask after reading untrusted content", help: "Once the AI has read a web page, a download or a tool result, anything that changes files or devices needs your approval." },
  allowed_url_hosts: { label: "Trusted link hosts", help: "Links and tool URLs to these hosts (and their subdomains) are always allowed. One per line." },
  shell_deny: { label: "Extra blocked shell commands", help: "Regular expressions; a shell command matching one is refused. One per line." },
};

export const SEVERITY_LABEL: Record<Severity, string> = { info: "Info", warn: "Warning", high: "High" };

export function guardSourceText(s: GuardLogEntry["source"]): string {
  if (!s) return "";
  if (typeof s === "string") return s;
  // serde of mn_guard::Source: { web_page: { url } }, { tool_result: { tool } }, …
  const [k, v] = Object.entries(s)[0] ?? ["", null];
  const inner = v && typeof v === "object" ? Object.values(v as Record<string, unknown>).filter((x) => typeof x === "string").join(" ") : "";
  return `${k.replace(/_/g, " ")}${inner ? ` ${inner}` : ""}`;
}

export function guardTime(e: GuardLogEntry): string {
  if (typeof e.ts_ms === "number") return new Date(e.ts_ms).toLocaleTimeString();
  return e.at ?? "";
}

/** A guard notice attached to a chat message (shown under the reply). */
export interface GuardNotice {
  rule: string;
  severity: Severity;
  detail: string;
  source?: string;
}

/**
 * A chat notice from the guard ("Guard warning (rule, source): detail" for
 * High, "Guard (rule, source): detail" for Warn), or null for other notices.
 */
export function parseGuardNotice(s: string): GuardNotice | null {
  const m = /^Guard( warning)? \(([^,()]+), (.*?)\): ([\s\S]*)$/.exec(s.trim());
  if (!m) return null;
  return { severity: m[1] ? "high" : "warn", rule: m[2].trim(), source: m[3].trim(), detail: m[4].trim() };
}

/** Split a message's notices into guard notices and the rest (failover, budget, …). */
export function splitNotices(notices: string[] | null | undefined): { guard: GuardNotice[]; other: string[] } {
  const guard: GuardNotice[] = [];
  const other: string[] = [];
  for (const n of notices ?? []) {
    const g = parseGuardNotice(n);
    if (g) guard.push(g);
    else other.push(n);
  }
  return { guard, other };
}

/** Worst first, at most `max`. */
export function sortNotices<T extends { severity: Severity }>(ns: T[], max = 20): T[] {
  const rank: Record<Severity, number> = { high: 0, warn: 1, info: 2 };
  return [...ns].sort((a, b) => rank[a.severity] - rank[b.severity]).slice(0, max);
}

// ---------------------------------------------------------------- context

export type ContextKind = "brief" | "tree" | "selection" | "focus" | "file" | "outline" | "snippet" | "notes" | "tasks" | "changes";

export interface PackItem {
  kind: ContextKind;
  source: string;
  title: string;
  text: string;
  tokens: number;
  raw_tokens: number;
  score: number;
  why: string;
}

export interface Pack {
  items: PackItem[];
  total_tokens: number;
  budget: number;
  dropped: { source: string; why: string }[];
  intent: string;
  saved_tokens: number;
  class: string;
  level: string;
}

/** Editor focus sent with a chat turn or a preview (`mn_context::Focus`). */
export interface Focus {
  path: string;
  cursor_line?: number | null;
  selection?: string | null;
}

/** Segments of the budget bar: one per item, in percent of the budget. */
export function budgetSegments(p: Pack): { source: string; kind: ContextKind; pct: number; tokens: number }[] {
  const b = Math.max(1, p.budget);
  return p.items.map((i) => ({ source: i.source, kind: i.kind, tokens: i.tokens, pct: Math.min(100, (i.tokens / b) * 100) }));
}

export function usedPercent(p: Pack): number {
  return p.budget > 0 ? Math.min(100, Math.round((p.total_tokens / p.budget) * 100)) : 0;
}

// ---------------------------------------------------------------- index

/** `index_status`: counters from mn-index (shape kept loose; shown as label/value pairs). */
export type IndexStatus = Record<string, unknown>;

const INDEX_LABELS: Record<string, string> = {
  files: "Files",
  symbols: "Symbols",
  chunks: "Chunks",
  embedded: "Embedded chunks",
  embedded_chunks: "Embedded chunks",
  model_id: "Embedding model",
  dims: "Dimensions",
  db_bytes: "Database size",
  wal_bytes: "Log size",
  pending_files: "Files waiting",
  complete: "Up to date",
  running: "Updating",
  error: "Error",
  embed_error: "Embedding error",
};

export function indexRows(s: IndexStatus | null): { key: string; label: string; value: string }[] {
  if (!s) return [];
  const flat: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(s)) {
    if (v && typeof v === "object" && !Array.isArray(v)) for (const [k2, v2] of Object.entries(v as Record<string, unknown>)) flat[k2] = v2;
    else flat[k] = v;
  }
  return Object.entries(flat)
    .filter(([, v]) => v !== null && v !== undefined && typeof v !== "object")
    .map(([k, v]) => {
      let value = String(v);
      if (typeof v === "boolean") value = v ? "yes" : "no";
      else if (typeof v === "number" && /bytes$/.test(k)) value = v >= 1 << 20 ? `${(v / (1 << 20)).toFixed(1)} MB` : `${Math.round(v / 1024)} KB`;
      else if (typeof v === "number") value = v.toLocaleString();
      return { key: k, label: INDEX_LABELS[k] ?? k.replace(/_/g, " "), value };
    });
}

// --------------------------------------------------- local models, sub-agents

/** `<project>/.maker/ai/local.json`. */
export interface LocalSettings {
  /** Experimental: tools described in the prompt + a GBNF grammar (engine models). */
  structured_tools: boolean;
  /** Embedding GGUF (engine model id) for semantic search; null = keyword-only. */
  embedding_model: string | null;
  smart_context_cloud: boolean;
  fewshot: boolean;
  default_ctx: number;
  /** Runs: the model a stuck step is handed to. */
  escalate_to: string | null;
}

export const LOCAL_DEFAULTS: LocalSettings = { structured_tools: false, embedding_model: null, smart_context_cloud: false, fewshot: true, default_ctx: 8192, escalate_to: null };

export interface EmbeddingModel { id: string; bytes: number; architecture: string | null; library: string }

export type DelegateApproval = "always" | "once_per_thread" | "never" | "deny";
export interface DelegatePolicy {
  allow_local_to_cloud: boolean;
  allow_cloud_to_local: boolean;
  cloud_needs_approval: DelegateApproval;
  local_results_to_cloud: DelegateApproval;
  max_depth: number;
  max_children_per_turn: number;
  max_parallel: number;
  budget: { max_cloud_usd_per_thread: number; max_cloud_tokens_per_thread: number; max_total_tokens_per_turn: number };
  child_tools: "read_only" | "same_as_parent" | { list: string[] };
  cloud_models_allowed: string[];
  strip_tainted_for_cloud: boolean;
}

export const APPROVAL_LABEL: Record<DelegateApproval, string> = { always: "Ask every time", once_per_thread: "Ask once per thread", never: "Don't ask", deny: "Never allow" };

/** Context window choices for local models whose window is unknown. */
export const CTX_CHOICES = [2048, 4096, 8192, 16384, 32768, 65536];

// ---------------------------------------------------------------- commands

/** The firewall's answer for one path (`mn_privacy::PathVerdict`). */
export interface PathVerdict {
  path: string;
  allowed: boolean;
  local_only: boolean;
  reason: string | null;
}

export function pathVerdictText(v: PathVerdict): string {
  const why = v.reason ? ` (${v.reason})` : "";
  if (!v.allowed) return `${v.path} is never sent to a model${why}`;
  if (v.local_only) return `${v.path} goes to local models only${why}`;
  return `${v.path} can go to any model${why}`;
}

export const aiControlsApi = {
  toolsList: () => invoke<ToolRow[]>("ai_tools_list"),
  setMode: (target: "tool" | "group", name: string, mode: ToolMode | null) => invoke<ModeChange>("ai_tools_set_mode", { target, name, mode }),
  controlsGet: () => invoke<ToolControls>("ai_tools_controls_get"),
  controlsSet: (patch: ControlsPatch) => invoke<ToolControls>("ai_tools_controls_set", { patch }),
  audit: (limit?: number) => invoke<AuditRecord[]>("ai_tools_audit", tauriArgs({ limit })),
  guardGet: () => invoke<GuardSettings>("ai_guard_settings_get"),
  guardSet: (settings: GuardSettings) => invoke<GuardSettings | null>("ai_guard_settings_set", { settings }),
  guardLog: (limit: number) => invoke<GuardLogEntry[]>("ai_guard_log", { limit }),
  contextPreview: (query: string, opts: { focus?: Focus | null; open_files?: string[]; model_ref?: string | null } = {}) =>
    invoke<Pack>("ai_context_preview", tauriArgs({ query, focus: opts.focus ?? undefined, open_files: opts.open_files, model_ref: opts.model_ref ?? undefined })),
  indexStatus: () => invoke<IndexStatus>("index_status"),
  indexRebuild: () => invoke<unknown>("index_rebuild"),
  localGet: () => invoke<LocalSettings>("ai_local_settings_get"),
  localSet: (settings: LocalSettings) => invoke<LocalSettings>("ai_local_settings_set", { settings }),
  embeddingModels: () => invoke<EmbeddingModel[]>("engine_embedding_models"),
  embedStatus: () => invoke<string | null>("engine_embed_status"),
  /** Stop the embeddings server now (it starts again when the index needs vectors). */
  embedStop: () => invoke<void>("engine_embed_stop"),
  /** Would the privacy firewall let this project path into a model context? */
  checkPath: (path: string) => invoke<PathVerdict>("privacy_check_path", { path }),
  delegateGet: () => invoke<DelegatePolicy>("ai_delegate_policy_get"),
  delegateSet: (policy: DelegatePolicy) => invoke<DelegatePolicy>("ai_delegate_policy_set", { policy }),
};
