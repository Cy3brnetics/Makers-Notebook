import { describe, expect, it } from "vitest";
import { budgetPercent, currentPhase, latestUsage, recipeNeeds, stepLines, RECIPE_LABEL, STOP_LABEL, type Run, type RunEvent, type Usage } from "./runsapi";

const usage = (o: Partial<Usage> = {}): Usage => ({ model_calls: 0, escalated_calls: 0, prompt_tokens: 0, completion_tokens: 0, tool_calls: 0, wall_ms: 0, iterations: 0, no_progress_streak: 0, ...o });
const limits = { max_steps: 40, max_tokens: 80_000, max_tool_calls: 60, max_wall_ms: 900_000, max_no_progress: 3, max_iterations: 4 };

function run(events: RunEvent[]): Run {
  return { id: "r", job: {}, profile: { name: "engine/m", tier: "tiny", grammar: true }, strategies: [], limits, phase: "plan", usage: usage(), events, outcome: { answer: null, citations: [], files_changed: [], plan_markdown: null, questions: [], scratchpad: [], data: null }, stop: null, paused: false };
}

describe("runs", () => {
  it("labels every recipe and stop reason", () => {
    expect(Object.keys(RECIPE_LABEL)).toContain("auto");
    expect(STOP_LABEL.needs_human).toBe("needs you");
    expect(recipeNeeds("fix_build_error")).toEqual({ check: true, path: false, scope: false, paid: false });
    expect(recipeNeeds("cad_change").path).toBe(true);
    expect(recipeNeeds("answer")).toEqual({ check: false, path: false, scope: false, paid: false });
  });

  it("budget bar shows the most-used limit", () => {
    expect(budgetPercent(usage({ model_calls: 10 }), limits)).toBe(25);
    expect(budgetPercent(usage({ prompt_tokens: 60_000, completion_tokens: 20_000 }), limits)).toBe(100);
    expect(budgetPercent(usage({ tool_calls: 600 }), limits)).toBe(100);
  });

  it("folds steps, phases and live usage from the event stream", () => {
    const ev: RunEvent[] = [
      { type: "phase_changed", from: "plan", to: "act" },
      { type: "step_started", step: 1, role: "restater", objective: "restate", strategy: "rubber_duck", prompt_tokens: 80, attempt: 1, grammar: true },
      { type: "model_reply", step: 1, text: "{}", parsed: {}, accepted: false, problems: ["missing field"] },
      { type: "step_started", step: 1, role: "restater", objective: "restate", strategy: "rubber_duck", prompt_tokens: 90, attempt: 2, grammar: true },
      { type: "model_reply", step: 1, text: "{\"ok\":1}", parsed: {}, accepted: true, problems: [] },
      { type: "budget", used: usage({ model_calls: 2 }), left: { model_calls: 38, tokens: 1, tool_calls: 1, wall_ms: 1 } },
      { type: "phase_changed", from: "act", to: "check" },
    ];
    const r = run(ev);
    const s = stepLines(r.events);
    expect(s).toHaveLength(2);
    expect(s[0].accepted).toBe(false);
    expect(s[1]).toMatchObject({ attempt: 2, accepted: true });
    expect(currentPhase(r)).toBe("check");
    expect(latestUsage(r).model_calls).toBe(2);
    expect(latestUsage(run([])).model_calls).toBe(0);
  });
});

import { sweepView, scopeInputs, type SweepForm } from "./runsapi";

describe("sweep runs", () => {
  it("offers the sweep recipes with a scope form", () => {
    expect(RECIPE_LABEL.sweep).toMatch(/sweep/i);
    expect(RECIPE_LABEL.sweep_then_paid).toMatch(/paid cleanup/i);
    expect(recipeNeeds("sweep")).toMatchObject({ scope: true, paid: false });
    expect(recipeNeeds("sweep_then_paid")).toMatchObject({ scope: true, paid: true });
    const form: SweepForm = { paths: "src/**, notes/*.md", checks: "build test", finders: ["warnings", "todos"], model: "anthropic/claude-opus-5-5", maxCalls: 6, maxTokens: 20000, maxCostUsd: 0.5, inUsd: 3, outUsd: 15 };
    expect(scopeInputs(form, false)).toEqual({ paths: ["src/**", "notes/*.md"], checks: ["build", "test"], finders: ["warnings", "todos"], paid: null });
    expect(scopeInputs(form, true).paid).toEqual({ model: "anthropic/claude-opus-5-5", max_calls: 6, max_tokens: 20000, max_cost_usd: 0.5, input_usd_per_mtok: 3, output_usd_per_mtok: 15 });
  });

  it("folds stages and passes into a curve with local and paid fixes", () => {
    const q = (issues: number) => ({ issues, errors: 0, warnings: 0, failing_tests: 0, failing_checks: 0, other: issues });
    const pass = (n: number, stage: "local" | "cleanup", verdict: string, before: number, after: number) =>
      ({ type: "sweep_pass", pass: { n, stage, tier: stage === "local" ? "tiny" : "cloud", issue: `i${n}`, key: `k${n}`, verdict, why: "", before: q(before), after: q(after), model_calls: 1, tokens: 100, ms: 5 } }) as RunEvent;
    const ev: RunEvent[] = [
      { type: "stage", name: "local sweep", detail: "src/**" },
      pass(1, "local", "fixed", 3, 2),
      pass(2, "local", "reverted", 2, 2),
      pass(3, "local", "skipped", 2, 2),
      { type: "stage", name: "cleanup", detail: "paid" },
      pass(1, "cleanup", "fixed", 2, 1),
    ];
    const v = sweepView(ev, null);
    expect(v.stages).toEqual(["local sweep", "cleanup"]);
    expect(v.curve).toEqual([{ stage: "local", issues: 3 }, { stage: "local", issues: 2 }, { stage: "local", issues: 2 }, { stage: "cleanup", issues: 1 }]);
    expect(v.localFixes).toBe(1);
    expect(v.paidFixes).toBe(1);
    expect(v.costUsd).toBeNull();
    const withReport = sweepView(ev, { sweep: { paid: { cost_micros: 5571 }, local: { cost_micros: 0 } } });
    expect(withReport.costUsd).toBeCloseTo(0.005571);
    expect(sweepView([], null).curve).toEqual([]);
  });
});
