import { describe, expect, it } from "vitest";
import { capProblem, emptyRun, fold, matrixRows, type Progress } from "./eval";

describe("eval run view", () => {
  it("folds progress into counts and lines", () => {
    const evs: Progress[] = [
      { type: "model_start", model: "engine/q", tier: "4b", total: 3 },
      { type: "task_start", model: "engine/q", task: "a", index: 0, total: 3 },
      { type: "task_done", model: "engine/q", task: "a", index: 0, total: 3, pass: true, skipped: null, reasons: [], ms: 5, cost_usd: 0, spent_usd: 0 },
      { type: "task_done", model: "engine/q", task: "b", index: 1, total: 3, pass: false, skipped: null, reasons: ["wrong"], ms: 5, cost_usd: 0, spent_usd: 0 },
      { type: "task_done", model: "engine/q", task: "c", index: 2, total: 3, pass: false, skipped: "quota", reasons: [], ms: 0, cost_usd: 0, spent_usd: 0.01 },
      { type: "finished", out_dir: "/x", spent_usd: 0.01 },
    ];
    const v = evs.reduce(fold, emptyRun());
    expect([v.done, v.total, v.pass, v.graded]).toEqual([3, 3, 1, 2]);
    expect(v.finished).toBe(true);
    expect(v.current).toBeNull();
    expect(v.spent).toBe(0.01);
    expect(v.lines).toContain("  b: fail (wrong)");
    expect(v.lines).toContain("  c: skipped (quota)");
  });
  it("records an error", () => {
    expect(fold(emptyRun(), { type: "error", message: "no tasks match" }).error).toBe("no tasks match");
  });
});

describe("matrix and cap", () => {
  it("parses the matrix table", () => {
    const md = "# x\n\n| Model | Tier |\n|---|---|\n| `claude/haiku` | cloud-small |\n\n## Failures\n";
    expect(matrixRows(md)).toEqual([["Model", "Tier"], ["claude/haiku", "cloud-small"]]);
  });
  it("refuses a paid run past the cap", () => {
    expect(capProblem(1.5, 1.5, true)).toMatch(/cap is reached/);
    expect(capProblem(1.5, 1.5, false)).toBeNull();
    expect(capProblem(-1, 0, false)).toMatch(/\$0 or more/);
    expect(capProblem(1.5, 0.2, true)).toBeNull();
  });
});
