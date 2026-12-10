// Plugins that develop over time (docs/cad-design.md §8): the front end of
// src-tauri/src/plugin_evolve.rs. Blade proposes; the user applies, rejects
// or rolls back. Nothing here approves on its own.
import { invoke } from "@tauri-apps/api/core";

export interface TestResult {
  name: string;
  ok: boolean;
  error?: string;
}

export interface TestReport {
  ran: boolean;
  passed: number;
  failed: number;
  results: TestResult[];
  error?: string;
  hash: string;
}

export interface Authorship {
  origin: "ai" | "manual" | string;
  actor: string;
}

export interface Proposal {
  number: number;
  id: string;
  summary: string;
  base_hash: string;
  files: Record<string, string | null>;
  diff: string;
  tests: TestReport;
  widened_caps: string[];
  state: "pending" | "applied" | "rejected";
  author: Authorship;
  at_ms: number;
}

export interface VersionMeta {
  version: number;
  hash: string;
  at_ms: number;
  origin: string;
  actor: string;
  summary: string;
  proposal: number | null;
  files: string[];
}

export interface CommandUsage {
  calls: number;
  errors: number;
  up: number;
  down: number;
  last_error?: string;
}

export interface Suggestion {
  kind: string;
  target: string;
  detail: string;
  prompt: string;
}

export interface Usage {
  commands: Record<string, CommandUsage>;
  schedule_days: number | null;
  last_suggest_ms: number | null;
  pending: Suggestion | null;
}

export interface EvolveInfo {
  authored_by_blade: boolean;
  history: VersionMeta[];
  proposals: Proposal[];
  usage: Usage;
}

export const evolveApi = {
  info: (id: string) => invoke<EvolveInfo>("plugin_evolve_info", { id }),
  runTests: (id: string) => invoke<TestReport>("plugin_run_tests", { id }),
  apply: (id: string, number: number, grant: string[]) => invoke<Proposal>("plugin_proposal_apply", { id, number, grant }),
  reject: (id: string, number: number) => invoke<Proposal>("plugin_proposal_reject", { id, number }),
  rollback: (id: string, version: number) => invoke<VersionMeta>("plugin_rollback", { id, version }),
  feedback: (id: string, command: string, up: boolean) => invoke<void>("plugin_feedback", { id, command, up }),
  suggest: (id: string) => invoke<Suggestion>("plugin_suggest_now", { id }),
  schedule: (id: string, days: number | null) => invoke<void>("plugin_schedule", { id, days }),
};

export function testSummary(r: TestReport): string {
  if (r.error) return r.error;
  if (!r.ran) return "no tests";
  if (r.failed) {
    const names = r.results.filter((x) => !x.ok).map((x) => x.name);
    return `${r.failed} failed: ${names.slice(0, 3).join(", ")}${names.length > 3 ? "…" : ""}`;
  }
  return `${r.passed}/${r.passed} tests pass`;
}

const green = (r: TestReport) => r.ran && !r.error && r.failed === 0 && r.passed > 0;

/** Whether the user may apply a proposal with these new capabilities ticked. */
export function canApply(p: Proposal, grant: string[]): { ok: boolean; why?: string } {
  if (p.state !== "pending") return { ok: false, why: `already ${p.state}` };
  if (!green(p.tests)) return { ok: false, why: "its tests do not pass" };
  const missing = p.widened_caps.filter((c) => !grant.includes(c));
  if (missing.length) return { ok: false, why: `tick the new capabilities to allow them: ${missing.join(", ")}` };
  return { ok: true };
}

export function diffLines(diff: string): { kind: "head" | "hunk" | "add" | "del" | "ctx"; text: string }[] {
  return diff.split("\n").map((text) => ({
    kind: text.startsWith("+++") || text.startsWith("---") ? "head" : text.startsWith("@@") ? "hunk" : text.startsWith("+") ? "add" : text.startsWith("-") ? "del" : "ctx",
    text,
  }));
}
