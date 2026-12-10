// Orchestrated runs (crates/mn-loop over the app's AI pool; src-tauri/src/airuns.rs).
// A goal goes through short, checked steps; the run streams `ai://run` events
// and is saved under `.maker/ai/runs/<id>.json`.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { tauriArgs } from "./tauriargs";

export type Phase = "plan" | "act" | "observe" | "check" | "reflect" | "revise" | "done" | "ask" | "give_up";
export type StopReason =
  | "completed"
  | "needs_human"
  | "max_steps"
  | "max_tokens"
  | "max_tool_calls"
  | "wall_time"
  | "no_progress"
  | "looping"
  | "missing_tool"
  | "model_error"
  | "contract_not_met"
  | "check_failed"
  | "unverified"
  | "cancelled";
export type Tier = "tiny" | "small" | "large" | "cloud";

export interface Usage { model_calls: number; escalated_calls: number; prompt_tokens: number; completion_tokens: number; tool_calls: number; wall_ms: number; iterations: number; no_progress_streak: number }
export interface Left { model_calls: number; tokens: number; tool_calls: number; wall_ms: number }
export interface Limits { max_steps: number; max_tokens: number; max_tool_calls: number; max_wall_ms: number; max_no_progress: number; max_iterations: number }

export type RunEvent =
  | { type: "run_started"; recipe: string; goal: string; model: string; tier: Tier; strategies: string[] }
  | { type: "phase_changed"; from: Phase; to: Phase }
  | { type: "step_started"; step: number; role: string; objective: string; strategy: string; prompt_tokens: number; attempt: number; grammar: boolean }
  | { type: "model_reply"; step: number; text: string; parsed: unknown; accepted: boolean; problems: string[] }
  | { type: "tool_called"; name: string; args: unknown; ok: boolean; output: string }
  | { type: "check_result"; name: string; passed: boolean; errors: number; summary: string }
  | { type: "decision"; why: string }
  | { type: "scratchpad"; label: string; text: string }
  | { type: "progress"; kind: string; detail: string }
  | { type: "escalated"; tier: Tier; why: string }
  | { type: "budget"; used: Usage; left: Left }
  | { type: "stage"; name: string; detail: string }
  | { type: "sweep_pass"; pass: PassRecord }
  | { type: "done"; summary: string }
  | { type: "ask"; question: string }
  | { type: "give_up"; reason: StopReason; summary: string }
  /** App-side: the run's file was saved after it stopped. */
  | { type: "saved" };

export interface Outcome { answer: string | null; citations: string[]; files_changed: string[]; plan_markdown: string | null; questions: string[]; scratchpad: string[]; data: unknown }
export interface Run {
  id: string;
  job: Record<string, unknown>;
  profile: { name: string; tier: Tier; grammar: boolean };
  strategies: string[];
  limits: Limits;
  phase: Phase;
  usage: Usage;
  events: RunEvent[];
  outcome: Outcome;
  stop: { reason: StopReason; summary: string } | null;
  paused: boolean;
}
export interface RunInputs { check?: string | null; path?: string | null; files?: string[]; scope?: SweepInputs | null }
export interface RunFile {
  id: string;
  created_ms: number;
  updated_ms: number;
  goal: string;
  recipe: string;
  model_ref: string;
  inputs: RunInputs;
  run: Run;
  answers: { question: string; text: string; ts_ms: number }[];
  parent: string | null;
  live: boolean;
  summary: string | null;
  guard_notices: string[];
}
export interface RunRow { id: string; goal: string; recipe: string; model_ref: string; phase: Phase; stop: StopReason | null; live: boolean; paused: boolean; updated_ms: number; model_calls: number; tokens: number }

export const RECIPE_LABEL: Record<string, string> = {
  auto: "Auto (pick from the goal)",
  answer: "Answer a question",
  answer_from_project: "Answer from the project (cited)",
  fix_build_error: "Fix a failing check",
  implement_small_feature: "Implement a small feature",
  cad_change: "Change a CAD model",
  research_web: "Research on the web",
  write_note: "Write a note",
  plan_project: "Plan a project",
  sweep: "Sweep: find one small thing, fix it, repeat",
  sweep_then_paid: "Sweep, then paid cleanup",
};

export const STOP_LABEL: Record<StopReason, string> = {
  completed: "finished",
  needs_human: "needs you",
  max_steps: "hit the model-call limit",
  max_tokens: "hit the token budget",
  max_tool_calls: "hit the tool-call limit",
  wall_time: "ran out of time",
  no_progress: "made no progress",
  looping: "was going round in circles",
  missing_tool: "is missing a tool",
  model_error: "the model kept failing",
  contract_not_met: "could not pass its checks",
  check_failed: "the check kept failing",
  unverified: "could not back the answer with evidence",
  cancelled: "was stopped",
};

/** Which recipes need which extra input. */
export function recipeNeeds(recipe: string): { check: boolean; path: boolean; scope: boolean; paid: boolean } {
  return { check: recipe === "fix_build_error", path: recipe === "cad_change" || recipe === "write_note", scope: recipe.startsWith("sweep"), paid: recipe === "sweep_then_paid" };
}

export const FINDERS = ["check_errors", "warnings", "failing_tests", "findings", "todos", "markdown"] as const;
export type Finder = (typeof FINDERS)[number];

/** The sweep scope form as typed. */
export interface SweepForm { paths: string; checks: string; finders: Finder[]; model: string; maxCalls: number; maxTokens: number; maxCostUsd: number; inUsd: number; outUsd: number }
export interface SweepInputs { paths: string[]; checks: string[]; finders: Finder[]; paid: { model: string | null; max_calls: number; max_tokens: number; max_cost_usd: number; input_usd_per_mtok: number; output_usd_per_mtok: number } | null }

const words = (s: string): string[] => s.split(/[\s,]+/).map((x) => x.trim()).filter(Boolean);

/** `RunInputs.scope` from the form (local-only globs are added by the app from the privacy policy). */
export function scopeInputs(f: SweepForm, paid: boolean): SweepInputs {
  return {
    paths: words(f.paths),
    checks: words(f.checks),
    finders: [...f.finders],
    paid: paid ? { model: f.model.trim() || null, max_calls: f.maxCalls, max_tokens: f.maxTokens, max_cost_usd: f.maxCostUsd, input_usd_per_mtok: f.inUsd, output_usd_per_mtok: f.outUsd } : null,
  };
}

export interface Quality { issues: number; errors: number; warnings: number; failing_tests: number; failing_checks: number; other: number }
export interface PassRecord { n: number; stage: "local" | "cleanup"; tier: Tier; issue: string; key: string; verdict: string; why: string; before: Quality; after: Quality; model_calls: number; tokens: number; ms: number }

/** Stages, the issues-per-pass curve (start, then after each pass that ran), fixes by tier and the paid cost. */
export function sweepView(events: RunEvent[], data: unknown): { stages: string[]; curve: { stage: "local" | "cleanup"; issues: number }[]; passes: PassRecord[]; localFixes: number; paidFixes: number; costUsd: number | null } {
  const stages = events.flatMap((e) => (e.type === "stage" ? [e.name] : []));
  const passes = events.flatMap((e) => (e.type === "sweep_pass" ? [e.pass] : []));
  const ran = passes.filter((p) => p.verdict !== "skipped");
  const curve = ran.length ? [{ stage: ran[0].stage, issues: ran[0].before.issues }, ...ran.map((p) => ({ stage: p.stage, issues: p.after.issues }))] : [];
  const fixed = (s: string) => passes.filter((p) => p.stage === s && (p.verdict === "fixed" || p.verdict === "replaced")).length;
  const rep = (data as { sweep?: { paid?: { cost_micros?: number } | null } } | null)?.sweep;
  const micros = rep?.paid?.cost_micros;
  return { stages, curve, passes, localFixes: fixed("local"), paidFixes: fixed("cleanup"), costUsd: typeof micros === "number" ? micros / 1e6 : null };
}

/** Budget use 0..100 for the bar: the most-used of calls, tokens, tool calls and time. */
export function budgetPercent(used: Usage, limits: Limits): number {
  const r = (u: number, m: number) => (m > 0 ? u / m : 0);
  const p = Math.max(r(used.model_calls, limits.max_steps), r(used.prompt_tokens + used.completion_tokens, limits.max_tokens), r(used.tool_calls, limits.max_tool_calls), r(used.wall_ms, limits.max_wall_ms));
  return Math.round(Math.min(1, p) * 100);
}

/** The latest usage from the events (live), else the run's saved usage. */
export function latestUsage(run: Run): Usage {
  for (let i = run.events.length - 1; i >= 0; i--) {
    const e = run.events[i];
    if (e.type === "budget") return e.used;
  }
  return run.usage;
}

/** One line per step for the step list: role, objective, attempt, accepted? */
export interface StepLine { step: number; role: string; objective: string; strategy: string; attempt: number; accepted: boolean | null; problems: string[]; reply: string; grammar: boolean }

export function stepLines(events: RunEvent[]): StepLine[] {
  const out: StepLine[] = [];
  for (const e of events) {
    if (e.type === "step_started") out.push({ step: e.step, role: e.role, objective: e.objective, strategy: e.strategy, attempt: e.attempt, accepted: null, problems: [], reply: "", grammar: e.grammar });
    else if (e.type === "model_reply") {
      const s = [...out].reverse().find((x) => x.step === e.step);
      if (s) {
        s.accepted = e.accepted;
        s.problems = e.problems;
        s.reply = e.text;
      }
    }
  }
  return out;
}

export function currentPhase(run: Run): Phase {
  for (let i = run.events.length - 1; i >= 0; i--) {
    const e = run.events[i];
    if (e.type === "phase_changed") return e.to;
  }
  return run.phase;
}

export const runsApi = {
  start: (goal: string, recipe: string, modelRef: string, inputs: RunInputs = {}) => invoke<string>("ai_run_start", tauriArgs({ goal, recipe, model_ref: modelRef, inputs })),
  get: (id: string) => invoke<RunFile>("ai_run_get", { id }),
  list: () => invoke<RunRow[]>("ai_run_list"),
  stop: (id: string) => invoke<boolean>("ai_run_stop", { id }),
  resume: (id: string) => invoke<void>("ai_run_resume", { id }),
  /** Returns the id of the run that continues (a new run for text jobs). */
  answer: (id: string, text: string) => invoke<string>("ai_run_answer", { id, text }),
  transcript: (id: string) => invoke<string>("ai_run_transcript", { id }),
  recipes: () => invoke<string[]>("ai_run_recipes"),
};

export function onRunEvent(cb: (id: string, e: RunEvent) => void): Promise<UnlistenFn> {
  return listen<{ id: string; event: RunEvent }>("ai://run", (ev) => cb(ev.payload.id, ev.payload.event));
}
