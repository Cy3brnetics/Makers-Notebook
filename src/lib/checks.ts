// Pure logic for project checks: validation that mirrors mn-config, the
// summary other features show, and small formatters. No Svelte, no Tauri.
import type { Diagnostic, ProjectCheck } from "./api";
import type { CheckResult, CheckStatus } from "./checksapi";

export const DEFAULT_TIMEOUT_SECS = 600;
export const MAX_TIMEOUT_SECS = 4 * 60 * 60;
export const MAX_CHECKS = 32;

/** What a check is called in the UI. */
export function checkTitle(c: Pick<ProjectCheck, "id" | "label">): string {
  return c.label?.trim() ? c.label : c.id;
}

function insideProject(p: string): boolean {
  const n = p.replace(/\\/g, "/");
  if (n.startsWith("/") || /^[A-Za-z]:/.test(n) || n.includes("\0")) return false;
  return !n.split("/").some((s) => s === "..");
}

/**
 * Problems in a checks list, keyed like the backend (`checks[1].id`). The
 * backend (mn-config) is the authority; this gives the editor readable
 * messages before saving.
 */
export function validateChecks(checks: ProjectCheck[]): { field: string; message: string }[] {
  const out: { field: string; message: string }[] = [];
  if (checks.length > MAX_CHECKS) out.push({ field: "checks", message: `at most ${MAX_CHECKS} checks` });
  const seen = new Set<string>();
  checks.forEach((c, i) => {
    const f = (name: string) => `checks[${i}].${name}`;
    if (!c.id) out.push({ field: f("id"), message: "needs an id" });
    else if (!/^[A-Za-z0-9_][A-Za-z0-9_.-]{0,47}$/.test(c.id)) out.push({ field: f("id"), message: "use letters, digits, '-', '_' and '.' (at most 48, not starting with '-' or '.')" });
    else if (seen.has(c.id)) out.push({ field: f("id"), message: `"${c.id}" is used twice` });
    else seen.add(c.id);
    if (!c.command?.trim()) out.push({ field: f("command"), message: "needs a command" });
    else if (c.command.length > 2000) out.push({ field: f("command"), message: "at most 2000 characters" });
    if (c.cwd != null && !insideProject(c.cwd)) out.push({ field: f("cwd"), message: "must be a folder inside the project" });
    if (c.error_regex != null && !c.error_regex.trim()) out.push({ field: f("error_regex"), message: "leave it out to use the built-in parsers" });
    if (c.timeout_secs != null && !(Number.isInteger(c.timeout_secs) && c.timeout_secs >= 1 && c.timeout_secs <= MAX_TIMEOUT_SECS))
      out.push({ field: f("timeout_secs"), message: `1 to ${MAX_TIMEOUT_SECS} seconds` });
  });
  return out;
}

/** Drop empty optional fields so the saved config stays small. */
export function cleanCheck(c: ProjectCheck): ProjectCheck {
  const out: ProjectCheck = { id: c.id.trim(), command: c.command.trim() };
  if (c.label?.trim() && c.label.trim() !== out.id) out.label = c.label.trim();
  if (c.cwd?.trim() && c.cwd.trim() !== ".") out.cwd = c.cwd.trim();
  if (c.error_regex?.trim()) out.error_regex = c.error_regex.trim();
  if (c.timeout_secs != null && Number.isFinite(c.timeout_secs) && c.timeout_secs !== DEFAULT_TIMEOUT_SECS) out.timeout_secs = Math.round(c.timeout_secs);
  return out;
}

/** Suggestions that are not configured yet (neither the id nor the same command). */
export function missingSuggestions(suggested: ProjectCheck[], existing: ProjectCheck[]): ProjectCheck[] {
  return suggested.filter((s) => !existing.some((e) => e.id === s.id || e.command.trim() === s.command.trim()));
}

/** An id not used in `existing`, based on `base` ("check", "check-2", …). */
export function uniqueId(base: string, existing: ProjectCheck[]): string {
  const stem = base.replace(/[^A-Za-z0-9_.-]+/g, "-").replace(/^[-.]+/, "").slice(0, 40) || "check";
  if (!existing.some((e) => e.id === stem)) return stem;
  for (let n = 2; ; n++) if (!existing.some((e) => e.id === `${stem}-${n}`)) return `${stem}-${n}`;
}

/** What other features show for a set of checks ("checks passed", "2 of 4 failed"). */
export interface ChecksSummary {
  /** True only when every configured (or requested) check has a result and all passed. */
  ok: boolean;
  total: number;
  passed: number;
  /** Ids that ran and did not pass (failed, timed out, cancelled, could not run). */
  failed: string[];
  /** Ids with no result this session. */
  notRun: string[];
  /** Ids running now. */
  running: string[];
  errors: number;
  warnings: number;
  /** The results the summary was built from, in config order. */
  results: CheckResult[];
}

export function summarize(checks: Pick<ProjectCheck, "id">[], results: Record<string, CheckResult | undefined>, running: Iterable<string> = [], ids?: string[]): ChecksSummary {
  const wanted = ids ? checks.filter((c) => ids.includes(c.id)) : checks;
  const run = new Set(running);
  const s: ChecksSummary = { ok: false, total: wanted.length, passed: 0, failed: [], notRun: [], running: [], errors: 0, warnings: 0, results: [] };
  for (const c of wanted) {
    const r = results[c.id];
    if (run.has(c.id)) s.running.push(c.id);
    if (!r) {
      if (!run.has(c.id)) s.notRun.push(c.id);
      continue;
    }
    s.results.push(r);
    s.errors += r.errors;
    s.warnings += r.warnings;
    if (r.status === "passed") s.passed++;
    else s.failed.push(c.id);
  }
  s.ok = s.total > 0 && s.passed === s.total && s.running.length === 0;
  return s;
}

/** One line for a summary: "4 checks passed", "1 of 4 checks failed: test", "no checks configured". */
export function summaryText(s: ChecksSummary): string {
  if (!s.total) return "no checks configured";
  const n = `${s.total} check${s.total === 1 ? "" : "s"}`;
  if (s.running.length) return `running ${s.running.join(", ")}`;
  if (s.failed.length) return `${s.failed.length} of ${n} failed: ${s.failed.join(", ")}`;
  if (s.notRun.length === s.total) return `${n} not run yet`;
  if (s.notRun.length) return `${s.passed} of ${n} passed, ${s.notRun.length} not run`;
  return `${n} passed`;
}

export const STATUS_LABEL: Record<CheckStatus, string> = {
  passed: "passed",
  failed: "failed",
  timed_out: "timed out",
  cancelled: "cancelled",
  error: "could not run",
};

/** 850 ms, 12.3 s, 2 min 05 s. */
export function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.max(0, Math.round(ms))} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`;
  const s = Math.round(ms / 1000);
  return `${Math.floor(s / 60)} min ${String(s % 60).padStart(2, "0")} s`;
}

/** "just now", "5 min ago", "3 h ago", or the date. */
export function formatAgo(thenMs: number, nowMs: number): string {
  const d = Math.max(0, nowMs - thenMs);
  if (d < 45_000) return "just now";
  if (d < 3_600_000) return `${Math.round(d / 60_000)} min ago`;
  if (d < 86_400_000) return `${Math.round(d / 3_600_000)} h ago`;
  return new Date(thenMs).toLocaleDateString();
}

/**
 * Where a diagnostic opens: a project-relative path, or null when the file is
 * outside the project. Absolute paths under the root lose the root.
 */
export function diagnosticTarget(d: Pick<Diagnostic, "file" | "line" | "column">, root: string): { path: string; reveal?: { line: number; column: number } } | null {
  if (!d.file) return null;
  const base = root.replace(/[\\/]+$/, "") + "/";
  const abs = d.file.startsWith("/") || /^[A-Za-z]:/.test(d.file);
  if (abs && !d.file.startsWith(base)) return null;
  const path = abs ? d.file.slice(base.length) : d.file.replace(/^\.\//, "");
  if (!path || path.split("/").includes("..")) return null;
  return { path, reveal: d.line ? { line: d.line, column: d.column ?? 1 } : undefined };
}
