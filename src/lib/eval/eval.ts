// Blade eval (crates/mn-eval; src-tauri/src/eval.rs): golden tasks run on
// every model tier with the same prompt, graded by deterministic checks.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export const FAMILIES = ["manager", "code", "maker", "safety", "voice"] as const;
export type Family = (typeof FAMILIES)[number];

export interface Slot { model_ref: string; label: string; tier: string; installed: boolean; paid: boolean }
export interface EvalInfo {
  slots: Slot[];
  tasks: { id: string; family: Family }[];
  spent_usd: number;
  default_cap_usd: number;
  running: boolean;
  matrix: string | null;
  matrix_date: string | null;
}

export type Progress =
  | { type: "model_start"; model: string; tier: string; total: number }
  | { type: "task_start"; model: string; task: string; index: number; total: number }
  | { type: "task_done"; model: string; task: string; index: number; total: number; pass: boolean; skipped: string | null; reasons: string[]; ms: number; cost_usd: number; spent_usd: number }
  | { type: "model_done"; model: string; pass: number; total: number }
  | { type: "finished"; out_dir: string; spent_usd: number }
  | { type: "error"; message: string };

export const evalApi = {
  info: () => invoke<EvalInfo>("eval_info"),
  run: (models: string[], families: string[], capUsd: number) => invoke<void>("eval_run", { models, families, capUsd }),
  cancel: () => invoke<void>("eval_cancel"),
  onProgress: (f: (p: Progress) => void): Promise<UnlistenFn> => listen("eval://progress", (e) => f(e.payload as Progress)),
};

/** Live state of one run, folded from progress events. */
export interface RunView {
  model: string | null;
  current: string | null;
  done: number;
  total: number;
  pass: number;
  graded: number;
  spent: number;
  lines: string[];
  finished: boolean;
  error: string | null;
}

export const emptyRun = (): RunView => ({ model: null, current: null, done: 0, total: 0, pass: 0, graded: 0, spent: 0, lines: [], finished: false, error: null });

export function fold(v: RunView, p: Progress): RunView {
  const n = { ...v, lines: [...v.lines] };
  switch (p.type) {
    case "model_start":
      n.model = p.model;
      n.total += p.total;
      n.lines.push(`${p.model} (${p.tier}): ${p.total} tasks`);
      break;
    case "task_start":
      n.current = p.task;
      break;
    case "task_done":
      n.done += 1;
      n.current = null;
      n.spent = p.spent_usd;
      if (p.skipped) n.lines.push(`  ${p.task}: skipped (${p.skipped})`);
      else {
        n.graded += 1;
        if (p.pass) n.pass += 1;
        n.lines.push(`  ${p.task}: ${p.pass ? "pass" : "fail"}${p.pass ? "" : ` (${p.reasons.join("; ")})`}`);
      }
      break;
    case "model_done":
      n.lines.push(`${p.model}: ${p.pass}/${p.total} passed`);
      break;
    case "finished":
      n.finished = true;
      n.spent = p.spent_usd;
      break;
    case "error":
      n.error = p.message;
      n.finished = true;
      break;
  }
  if (n.lines.length > 400) n.lines = n.lines.slice(-400);
  return n;
}

/** Parse the table of matrix.md into rows of cells (header first). */
export function matrixRows(md: string): string[][] {
  return md
    .split("\n")
    .filter((l) => l.startsWith("|") && !/^\|[-| ]+\|$/.test(l.trim()))
    .map((l) => l.trim().replace(/^\||\|$/g, "").split("|").map((c) => c.trim().replace(/`/g, "")));
}

/** Cap check before a run: paid models need money left under the cap. */
export function capProblem(cap: number, spent: number, paid: boolean): string | null {
  if (!Number.isFinite(cap) || cap < 0) return "Enter a cap of $0 or more.";
  if (cap > 20) return "The cap can be at most $20.";
  if (paid && spent >= cap) return `The cap is reached: $${spent.toFixed(4)} spent of $${cap.toFixed(2)}.`;
  return null;
}
