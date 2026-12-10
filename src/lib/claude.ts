// Pure logic of the Claude Code column: run events become a transcript.
// No Tauri and no Svelte in here, so it is tested directly (claude.test.ts).
import type { AuditEntry, Caps, CheckBrief, ClaudeEvent, ReviewFile, ReviewFileDetail, RunRecord, VerifyStatus } from "./claudeapi";
import type { Diagnostic, FileDiff } from "./api";

export type Entry =
  | { type: "prompt"; text: string }
  /** Assistant prose (Markdown). `sub` marks a subagent's output. */
  | { type: "text"; text: string; sub: boolean }
  | { type: "thinking"; text: string }
  | {
      type: "tool";
      id: string;
      name: string;
      /** One line: "Edit src/foo.ts". */
      title: string;
      /** The tool's arguments, readable. */
      detail: string;
      result: string | null;
      error: boolean;
      done: boolean;
      sub: boolean;
    }
  | { type: "notice"; text: string }
  | { type: "error"; text: string };

export interface Transcript {
  entries: Entry[];
  /** Working directory of the run, for shortening paths. */
  cwd: string;
  sessionId: string | null;
  model: string | null;
  /** Project-relative files changed since the last prompt, first-edit order. */
  files: string[];
}

export function emptyTranscript(): Transcript {
  return { entries: [], cwd: "", sessionId: null, model: null, files: [] };
}

const firstLine = (s: string, max = 100): string => {
  const line = s.trim().split("\n")[0] ?? "";
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
};

/** `path` relative to `cwd` when it is inside it. */
export function shortPath(path: string, cwd: string): string {
  const root = cwd.replace(/[\\/]+$/, "");
  if (root && (path.startsWith(`${root}/`) || path.startsWith(`${root}\\`))) return path.slice(root.length + 1);
  return path;
}

/** Compact one-line label for a tool call: "Edit src/foo.ts", "Bash npm test". */
export function toolTitle(name: string, input: unknown, cwd = ""): string {
  const o = (input && typeof input === "object" ? input : {}) as Record<string, unknown>;
  const str = (k: string): string | null => (typeof o[k] === "string" && o[k] ? (o[k] as string) : null);
  const mcp = /^mcp__(.+?)__(.+)$/.exec(name);
  if (mcp) return `${mcp[1]}: ${mcp[2]}`;
  const file = str("file_path") ?? str("notebook_path");
  if (file) return `${name} ${shortPath(file, cwd)}`;
  let arg: string | null = null;
  if (name === "Bash" || name === "PowerShell") arg = str("command");
  else if (name === "Grep" || name === "Glob") arg = [str("pattern"), str("path") && `in ${shortPath(str("path")!, cwd)}`].filter(Boolean).join(" ");
  else if (name === "LS") arg = str("path") && shortPath(str("path")!, cwd);
  else if (name === "WebFetch") arg = str("url");
  else if (name === "WebSearch") arg = str("query");
  else if (name === "Task" || name === "Agent") arg = str("description");
  else if (name === "TodoWrite") return "Update the to-do list";
  return arg ? `${name} ${firstLine(arg)}` : name;
}

/** A tool's arguments for the expanded view: commands and patches as text, the rest as JSON. */
export function toolDetail(name: string, input: unknown): string {
  const o = (input && typeof input === "object" ? input : {}) as Record<string, unknown>;
  if ((name === "Bash" || name === "PowerShell") && typeof o.command === "string") return o.command;
  if (name === "Edit" && typeof o.old_string === "string" && typeof o.new_string === "string") {
    const mark = (sign: string, s: string) => s.split("\n").map((l) => `${sign} ${l}`).join("\n");
    return `${mark("-", o.old_string)}\n${mark("+", o.new_string)}`;
  }
  if (name === "Write" && typeof o.content === "string") return o.content;
  try {
    return JSON.stringify(input ?? {}, null, 2);
  } catch {
    return String(input);
  }
}

/** Start (or continue) a transcript with the user's prompt. */
export function addPrompt(t: Transcript, text: string): Transcript {
  t.entries.push({ type: "prompt", text });
  t.files = [];
  return t;
}

/** Fold one event into the transcript (in place; returns it for chaining). */
export function applyEvent(t: Transcript, ev: ClaudeEvent): Transcript {
  switch (ev.kind) {
    case "init":
      t.cwd = ev.cwd;
      t.sessionId = ev.session_id || t.sessionId;
      t.model = ev.model || t.model;
      for (const s of ev.mcp_servers) {
        if (s.status !== "connected" && s.status !== "pending") t.entries.push({ type: "notice", text: `MCP server ${s.name}: ${s.status}` });
      }
      break;
    case "text":
      t.entries.push({ type: "text", text: ev.text, sub: ev.parent !== null });
      break;
    case "thinking":
      t.entries.push({ type: "thinking", text: ev.text });
      break;
    case "tool_use":
      t.entries.push({ type: "tool", id: ev.id, name: ev.name, title: toolTitle(ev.name, ev.input, t.cwd), detail: toolDetail(ev.name, ev.input), result: null, error: false, done: false, sub: ev.parent !== null });
      break;
    case "tool_result": {
      // Newest first: ids are unique, and the open call is near the end.
      for (let i = t.entries.length - 1; i >= 0; i--) {
        const e = t.entries[i];
        if (e.type === "tool" && e.id === ev.id) {
          e.result = ev.content;
          e.error = ev.is_error;
          e.done = true;
          break;
        }
      }
      break;
    }
    case "file_changed":
      if (!t.files.includes(ev.path)) t.files.push(ev.path);
      break;
    case "notice":
      t.entries.push({ type: "notice", text: ev.text });
      break;
    case "stderr":
      t.entries.push({ type: "error", text: ev.text });
      break;
    case "result": {
      t.sessionId = ev.session_id || t.sessionId;
      if (ev.is_error) {
        t.entries.push({ type: "error", text: ev.text || `Claude Code stopped (${ev.subtype.replace(/_/g, " ")})` });
      } else if (ev.text.trim()) {
        // The result repeats the last answer; only show it when it adds something.
        const last = [...t.entries].reverse().find((e) => e.type === "text" && !e.sub);
        if (!last || (last.type === "text" && last.text.trim() !== ev.text.trim())) t.entries.push({ type: "text", text: ev.text, sub: false });
      }
      break;
    }
  }
  return t;
}

/** Close a transcript when the process has exited: nothing is left "running". */
export function finishTranscript(t: Transcript, rec: RunRecord): Transcript {
  for (const e of t.entries) {
    if (e.type === "tool" && !e.done) {
      e.done = true;
      e.error = true;
      e.result = rec.status === "cancelled" ? "Stopped before it finished." : "No result.";
    }
  }
  t.sessionId = rec.session_id ?? t.sessionId;
  t.model = rec.model ?? t.model;
  t.files = [...rec.files];
  // The record's error repeats what the run already said (its error result
  // or its stderr lines); add it only when this run showed no error at all.
  const from = t.entries.map((e) => e.type).lastIndexOf("prompt");
  const shown = t.entries.slice(from + 1).some((e) => e.type === "error");
  if (rec.status === "error" && rec.error && !shown) t.entries.push({ type: "error", text: rec.error });
  if (rec.status === "cancelled") t.entries.push({ type: "notice", text: "Stopped." });
  return t;
}

/** What can be shown of an earlier run: its prompt and its outcome (the full transcript is not kept). */
export function transcriptOf(rec: RunRecord): Transcript {
  const t = emptyTranscript();
  t.entries.push({ type: "prompt", text: rec.prompt });
  if (rec.result) t.entries.push({ type: "text", text: rec.result, sub: false });
  if (rec.error) t.entries.push({ type: "error", text: rec.error });
  if (rec.status === "cancelled") t.entries.push({ type: "notice", text: "Stopped." });
  t.sessionId = rec.session_id;
  t.model = rec.model;
  t.files = [...rec.files];
  return t;
}

export function formatDuration(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  return m < 60 ? `${m} min ${s % 60} s` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

export function formatCost(usd: number | null): string {
  if (usd === null) return "";
  return usd < 0.01 ? `$${usd.toFixed(4)}` : `$${usd.toFixed(2)}`;
}

/** Per-run footer: "3 turns · 24 s · $0.19 · claude-…". */
export function runSummary(rec: RunRecord): string {
  const parts = [rec.turns ? `${rec.turns} ${rec.turns === 1 ? "turn" : "turns"}` : "", rec.duration_ms ? formatDuration(rec.duration_ms) : "", formatCost(rec.cost_usd), rec.model ?? ""];
  return parts.filter(Boolean).join(" · ");
}

/** The allow-list as edited in a text box: one rule per line. */
export function parseAllowText(text: string): string[] {
  return text
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
}

// ---------------------------------------------------------------- review (S3)

/** A reviewed file in the shape the shared diff view renders. */
export function toFileDiff(f: ReviewFileDetail): FileDiff[] {
  return [{ path: f.path, old_path: null, binary: f.binary, added: f.added, removed: f.removed, hunks: f.diff.map((h) => ({ header: h.header, lines: h.lines })) }];
}

export interface ReviewTotals {
  files: number;
  added: number;
  removed: number;
  /** Files fully put back. */
  rejected: number;
  /** Files whose pre-run content was not saved. */
  unrestorable: number;
  /** Files still as the run left them, wholly or partly, that can be put back. */
  rejectable: number;
}

export function reviewTotals(files: ReviewFile[]): ReviewTotals {
  const t: ReviewTotals = { files: files.length, added: 0, removed: 0, rejected: 0, unrestorable: 0, rejectable: 0 };
  for (const f of files) {
    t.added += f.added;
    t.removed += f.removed;
    if (f.state === "rejected") t.rejected++;
    else if (!f.restorable) t.unrestorable++;
    else t.rejectable++;
  }
  return t;
}

/** One letter for the file list: A(dded), M(odified), D(eleted). */
export function kindMark(kind: ReviewFile["kind"]): string {
  return kind === "added" ? "A" : kind === "deleted" ? "D" : "M";
}

/** What happened to a file since the run, in a word or two; empty when it is simply as the run left it. */
export function reviewStateLabel(f: ReviewFile): string {
  const parts: string[] = [];
  if (f.state === "rejected") parts.push(f.kind === "added" ? "rejected (removed)" : f.kind === "deleted" ? "rejected (restored)" : "rejected");
  else if (f.state === "partial") parts.push(`${f.rejected} of ${f.hunks} rejected`);
  else if (f.accepted) parts.push("accepted");
  if (f.edited) parts.push("edited since");
  if (!f.restorable) parts.push("not restorable");
  return parts.join(" · ");
}

/** Why a file cannot be rejected right now, or null when it can. */
export function rejectBlocked(f: ReviewFile, unsavedInEditor: boolean): string | null {
  if (f.state === "rejected") return "Already rejected.";
  if (!f.restorable) return f.problem ?? "The content from before the run was not saved.";
  if (unsavedInEditor) return `${f.path} has unsaved edits in an editor. Save or discard them first so nothing is overwritten.`;
  return null;
}

/** The note shown before a run when the project has uncommitted work; null when the tree is clean. */
export function dirtyTreeNote(uncommitted: number): string | null {
  if (uncommitted <= 0) return null;
  return `${uncommitted} uncommitted ${uncommitted === 1 ? "change" : "changes"} in this project. A run's own changes are tracked separately: afterwards you can review them and reject them per hunk, without touching the rest.`;
}

/** Distinct changed paths across the project's version-control routes. */
export function countUncommitted(routes: { route: { path: string }; changes: { path: string }[] }[]): number {
  const seen = new Set<string>();
  for (const r of routes) for (const c of r.changes) seen.add(`${r.route.path}\u0000${c.path}`);
  return seen.size;
}

/** The outcome of "Reject all" in one sentence. */
export function rejectAllSummary(rejected: number, refused: number): string {
  const put = `${rejected} ${rejected === 1 ? "file" : "files"} put back`;
  return refused ? `${put}; ${refused} left as ${refused === 1 ? "it is" : "they are"} (see below).` : `${put}.`;
}

// ------------------------------------------------------------ guardrails (S6)

export const VERIFY_LABEL: Record<VerifyStatus, string> = {
  verified: "Verified",
  checks_failed: "Checks failed",
  not_verified: "Not verified",
  no_checks: "No checks configured",
};

/** The part of a check result that is kept with a run. Structurally a `CheckResult` of the checks store. */
export interface CheckResultLike {
  id: string;
  label: string;
  status: string;
  errors: number;
  warnings: number;
  duration_ms: number;
  diagnostics: Diagnostic[];
  error: string | null;
}

/** Check results as stored with a run (the backend shortens them further). */
export function toBriefs(results: CheckResultLike[]): CheckBrief[] {
  return results.map((r) => ({
    id: r.id,
    label: r.label,
    status: r.status,
    errors: r.errors,
    warnings: r.warnings,
    duration_ms: r.duration_ms,
    diagnostics: r.diagnostics.map((d) => ({ severity: d.severity, message: d.message, file: d.file, line: d.line, column: d.column })),
    error: r.error,
  }));
}

/**
 * What the list of earlier runs says about a run's checks: only what was
 * stored ("checks passed" is not "verified": the project may have changed
 * since, which is worked out for the run on screen).
 */
export function storedChecksLabel(rec: Pick<RunRecord, "checks">): string {
  const results = rec.checks?.results;
  if (!results?.length) return "";
  const failed = results.filter((r) => r.status !== "passed").length;
  return failed ? `${failed} of ${results.length} ${results.length === 1 ? "check" : "checks"} failed` : "checks passed";
}

const MAX_FIX_LINES = 40;

/** "src/a.ts:12:3" for a diagnostic, or "" when it names no file. */
export function diagnosticPlace(d: Pick<Diagnostic, "file" | "line" | "column">): string {
  if (!d.file) return "";
  return `${d.file}${d.line ? `:${d.line}` : ""}${d.line && d.column ? `:${d.column}` : ""}`;
}

/** The follow-up prompt that hands failing checks back to the agent; "" when nothing failed. */
export function fixPrompt(results: CheckBrief[]): string {
  const failed = results.filter((r) => r.status !== "passed");
  if (!failed.length) return "";
  const out = ["The project's checks were run after your changes and did not pass. Fix the problems below and nothing else; the checks will be run again afterwards."];
  let budget = MAX_FIX_LINES;
  for (const r of failed) {
    const errors = r.diagnostics.filter((d) => d.severity === "error");
    const shown = (errors.length ? errors : r.diagnostics).slice(0, Math.max(0, budget));
    out.push("", `Check "${r.id}" (${r.status.replace(/_/g, " ")}${r.errors ? `, ${r.errors} ${r.errors === 1 ? "error" : "errors"}` : ""}):`);
    if (r.error) out.push(`- ${r.error}`);
    for (const d of shown) out.push(`- ${[diagnosticPlace(d), d.message].filter(Boolean).join(" ")}`);
    budget -= shown.length;
    const more = Math.max(r.errors, r.diagnostics.length) - shown.length;
    if (!shown.length && !r.error) out.push(`- No file positions were found in its output. Use the read_diagnostics tool for "${r.id}" to see what failed.`);
    else if (more > 0) out.push(`- (${more} more; the read_diagnostics tool for "${r.id}" lists them)`);
  }
  return out.join("\n");
}

/**
 * A limit as typed in a text box: empty is "no limit" (null); a positive
 * number is the limit; anything else is undefined (not saved).
 */
export function parseCap(text: string, kind: "usd" | "turns"): number | null | undefined {
  const t = text.trim().replace(/^\$/, "");
  if (!t) return null;
  if (!/^\d+(\.\d+)?$/.test(t)) return undefined;
  const n = Number(t);
  if (!Number.isFinite(n) || n <= 0) return undefined;
  if (kind === "turns") return Number.isInteger(n) && n <= 500 ? n : undefined;
  return n <= 10_000 ? n : undefined;
}

/** The four text boxes as limits, or null when one of them is not a limit. */
export function parseCaps(text: { run_usd: string; run_turns: string; day_usd: string; day_turns: string }): Caps | null {
  const caps = { run_usd: parseCap(text.run_usd, "usd"), run_turns: parseCap(text.run_turns, "turns"), day_usd: parseCap(text.day_usd, "usd"), day_turns: parseCap(text.day_turns, "turns") };
  return Object.values(caps).some((v) => v === undefined) ? null : (caps as Caps);
}

export const capText = (v: number | null | undefined): string => (v == null ? "" : String(v));

export function capsEqual(a: Caps, b: Caps): boolean {
  return a.run_usd === b.run_usd && a.run_turns === b.run_turns && a.day_usd === b.day_usd && a.day_turns === b.day_turns;
}

/** One line for the Limits panel: "per run $2.00, 40 turns · per day $10.00" or "no limits". */
export function capsSummary(c: Caps): string {
  const part = (name: string, usd: number | null, turns: number | null): string => {
    const bits = [usd != null ? `$${usd.toFixed(2)}` : "", turns != null ? `${turns} turns` : ""].filter(Boolean);
    return bits.length ? `${name} ${bits.join(", ")}` : "";
  };
  return [part("per run", c.run_usd, c.run_turns), part("per day", c.day_usd, c.day_turns)].filter(Boolean).join(" · ") || "no limits";
}

/** One line per run in the audit list: "Done · 6 turns · $0.19 · 2 files · 1 request · verified". */
export function auditLine(e: AuditEntry): string {
  const outcome = e.outcome === "ok" ? "Done" : e.outcome === "cancelled" ? "Stopped" : "Failed";
  const asked = e.permissions.length;
  const refused = e.permissions.filter((p) => !p.allowed).length + e.denials.length;
  const parts = [
    outcome,
    e.turns ? `${e.turns} ${e.turns === 1 ? "turn" : "turns"}` : "",
    formatCost(e.cost_usd),
    e.files_total ? `${e.files_total} ${e.files_total === 1 ? "file" : "files"}` : "",
    asked ? `${asked} ${asked === 1 ? "request" : "requests"}` : "",
    refused ? `${refused} refused` : "",
    e.verified ? VERIFY_LABEL[e.verified].toLowerCase() : "",
  ];
  return parts.filter(Boolean).join(" · ");
}
