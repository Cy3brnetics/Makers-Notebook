import { describe, expect, it } from "vitest";
import type { CheckResult, CheckStatus } from "./checksapi";
import { DEFAULT_KEYMAP } from "./keymap";
import { BLOCKED_PREFIXES, DOCK_KINDS, SINGLETON_KINDS, actionProblem } from "./uiinspect";
import { ROLLBACK_STEPS, UPGRADE_STEPS, canCancel, confirmSteps, formatWhen, isBusy, outcomeText, rollbackSteps, stepState, verification } from "./upgrade";
import type { UpgradeOutcome, UpgradeRunState } from "./upgradeapi";

function result(id: string, status: CheckStatus, started_ms: number): CheckResult {
  return { id, label: id, command: `run ${id}`, cwd: ".", status, exit_code: status === "passed" ? 0 : 1, duration_ms: 10, started_ms, finished_ms: started_ms + 10, errors: 0, warnings: 0, diagnostics: [], output_tail: "", output_truncated: false, error: null };
}

const finished = (outcome: UpgradeOutcome, extra: Partial<UpgradeRunState> = {}): UpgradeRunState => ({ phase: "finished", mode: "upgrade", outcome, detail: null, restored: null, ...extra });

describe("verification before an upgrade", () => {
  const checks = [{ id: "check" }, { id: "test" }];

  it("is ok only when every check passed after the last source change", () => {
    const v = verification(checks, { check: result("check", "passed", 200), test: result("test", "passed", 300) }, [], 150);
    expect(v.ok).toBe(true);
    expect(v.text).toBe("All 2 checks passed after the last source change.");
    expect(verification([{ id: "a" }], { a: result("a", "passed", 5) }, [], null).text).toBe("The check passed after the last source change.");
  });

  it("warns about failed checks first", () => {
    const v = verification(checks, { check: result("check", "failed", 200), test: result("test", "passed", 100) }, [], 150);
    expect(v.ok).toBe(false);
    expect(v.failed).toEqual(["check"]);
    expect(v.stale).toEqual(["test"]);
    expect(v.text).toBe("A check did not pass: check.");
    for (const status of ["timed_out", "cancelled", "error"] as CheckStatus[]) expect(verification(checks, { check: result("check", status, 200), test: result("test", "passed", 200) }, [], 1).failed).toEqual(["check"]);
  });

  it("warns about checks that have not run, or ran before the last change", () => {
    expect(verification(checks, { check: result("check", "passed", 200) }, [], 150)).toMatchObject({ ok: false, notRun: ["test"], text: "Not run in this session: test." });
    const stale = verification(checks, { check: result("check", "passed", 100), test: result("test", "passed", 200) }, [], 150);
    expect(stale).toMatchObject({ ok: false, stale: ["check"], text: "The source changed after check last ran." });
    expect(verification(checks, { check: result("check", "passed", 1), test: result("test", "passed", 2) }, [], 150).text).toBe("The source changed after the checks last ran.");
  });

  it("says so when checks run or none exist", () => {
    expect(verification(checks, { check: result("check", "passed", 200), test: result("test", "passed", 200) }, ["test"], 1)).toMatchObject({ ok: false, running: ["test"] });
    const none = verification([], {}, [], 1);
    expect(none.ok).toBe(false);
    expect(none.text).toMatch(/^No checks are configured/);
  });
});

describe("phases", () => {
  it("knows when a run is busy and when it can be cancelled", () => {
    expect(isBusy(null)).toBe(false);
    expect(isBusy({ phase: "idle" })).toBe(false);
    expect(isBusy({ phase: "finished" })).toBe(false);
    for (const phase of ["saving", "building", "self_test", "staged", "swapping", "switching", "watching", "restoring"] as const) expect(isBusy({ phase })).toBe(true);
    for (const phase of ["saving", "building", "self_test", "staged", "watching"] as const) expect(canCancel({ phase })).toBe(true);
    for (const phase of ["idle", "swapping", "switching", "restoring", "finished"] as const) expect(canCancel({ phase })).toBe(false);
  });

  it("places each step relative to the current phase", () => {
    expect(UPGRADE_STEPS.map((s) => stepState(UPGRADE_STEPS, s.phase, "self_test"))).toEqual(["done", "done", "now", "todo", "todo", "todo"]);
    expect(ROLLBACK_STEPS.map((s) => stepState(ROLLBACK_STEPS, s.phase, "watching"))).toEqual(["done", "done", "now"]);
    expect(stepState(UPGRADE_STEPS, "building", "restoring")).toBe("todo");
  });
});

describe("outcomeText", () => {
  it("is silent while a run is going", () => {
    expect(outcomeText({ phase: "building", mode: "upgrade", outcome: null, detail: null, restored: null })).toBeNull();
  });

  it("says that nothing was restarted when the build or the self-test failed", () => {
    const b = outcomeText(finished("build_failed", { detail: "`cargo build` failed (exit code 101)", restored: true }))!;
    expect(b.kind).toBe("error");
    expect(b.text).toBe("The build failed. Nothing was restarted. `cargo build` failed (exit code 101). The previous build is back on disk; this window keeps running it.");
    expect(outcomeText(finished("self_test_timed_out", { restored: true }))!.text).toContain("Nothing was restarted.");
    expect(outcomeText(finished("unhealthy", { detail: "the new instance did not report healthy within 60 s", restored: true }))!.text).toContain("It was stopped. The new instance did not report healthy within 60 s.");
  });

  it("shouts when the previous build could not be put back", () => {
    const o = outcomeText(finished("cancelled", { restored: false }))!;
    expect(o.kind).toBe("error");
    expect(o.text).toContain("COULD NOT BE PUT BACK");
  });

  it("treats unchanged and a clean cancel as information", () => {
    expect(outcomeText(finished("unchanged"))!.kind).toBe("info");
    expect(outcomeText(finished("cancelled", { restored: true }))!.kind).toBe("info");
    expect(outcomeText(finished("switched"))!.kind).toBe("ok");
    expect(outcomeText(finished("switched", { mode: "rollback" }))!.text).toBe("The previous build is running.");
    expect(outcomeText(finished("unhealthy", { mode: "rollback", restored: true }))!.text).toBe("The previous build did not come up. It was stopped. The build that was on disk is back.");
  });
});

describe("confirmation", () => {
  it("states every command that will run and what happens to this window", () => {
    const steps = confirmSteps({ commands: ["npx tauri build --debug --no-bundle", "cargo build -p mn-mcp"], exe: "/r/target/debug/makers-notebook", self_test_timeout_secs: 90, health_timeout_secs: 60 });
    const text = steps.join("\n");
    expect(text).toContain("Runs in the project folder: npx tauri build --debug --no-bundle");
    expect(text).toContain("Runs in the project folder: cargo build -p mn-mcp");
    expect(text).toContain(".maker/cache/upgrade/previous/");
    expect(text).toContain("at most 90 s");
    expect(text).toContain("this window closes");
    expect(text).toContain("previous build is put back");
    expect(rollbackSteps({ health_timeout_secs: 30 }).join("\n")).toContain("at most 30 s");
  });

  it("formats times", () => {
    expect(formatWhen(null)).toBe("unknown");
    expect(formatWhen(new Date(2026, 10, 17, 20, 51).getTime())).toBe("2026-11-17 20:51");
  });
});

// Self-upgrade always needs the user's click (roadmap S6): no key and no
// development tool may reach it.
describe("explicit approval only", () => {
  it("has no keymap action", () => {
    for (const action of Object.keys(DEFAULT_KEYMAP)) {
      expect(action).not.toMatch(/upgrade|restart|rollback|reload/i);
      expect(BLOCKED_PREFIXES.some((p) => action.toLowerCase().startsWith(p)), `${action} is in a namespace tools may not trigger`).toBe(false);
    }
  });

  it("is refused by ui_send_key even if an action is added later", () => {
    const known = [...Object.keys(DEFAULT_KEYMAP), "upgrade.start", "upgrade.rollback", "app.restart"];
    for (const a of ["upgrade.start", "upgrade.rollback", "upgrade.live", "Upgrade.Start", "selfupgrade.start", "restart.now", "app.restart"]) expect(actionProblem(a, known)).toMatch(/cannot be triggered/);
    expect(actionProblem("checks.open", known)).toBeNull();
  });

  it("has no column or dock panel of its own that ui_open could open", () => {
    for (const kind of [...SINGLETON_KINDS, ...DOCK_KINDS]) expect(kind).not.toMatch(/upgrade/i);
  });
});
