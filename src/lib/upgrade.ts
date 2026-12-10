// Pure logic for the Self-upgrade panel: what the phases are called, what a
// run's end means, whether the checks vouch for the current source, and what
// the confirmation says. No Svelte, no Tauri.
import type { ProjectCheck } from "./api";
import type { CheckResult } from "./checksapi";
import type { UpgradeOutcome, UpgradePhase, UpgradeRunState, UpgradeStatus } from "./upgradeapi";

/** The steps of "Rebuild and restart", in order, as the progress list shows them. */
export const UPGRADE_STEPS: { phase: UpgradePhase; label: string }[] = [
  { phase: "saving", label: "Save the running build" },
  { phase: "building", label: "Build" },
  { phase: "self_test", label: "Self-test the new build" },
  { phase: "staged", label: "Save unsaved work" },
  { phase: "switching", label: "Start the new build" },
  { phase: "watching", label: "Wait for it to report healthy" },
];

/** The steps of "Roll back to previous build". */
export const ROLLBACK_STEPS: { phase: UpgradePhase; label: string }[] = [
  { phase: "swapping", label: "Put the previous build in place" },
  { phase: "switching", label: "Start it" },
  { phase: "watching", label: "Wait for it to report healthy" },
];

export const PHASE_LABEL: Record<UpgradePhase, string> = {
  idle: "idle",
  saving: "saving the running build",
  building: "building",
  self_test: "self-testing the new build",
  staged: "saving unsaved work",
  swapping: "putting the previous build in place",
  switching: "starting the new build",
  watching: "waiting for the new build to report healthy",
  restoring: "restoring the previous build",
  finished: "finished",
};

export function isBusy(s: Pick<UpgradeRunState, "phase"> | null | undefined): boolean {
  return !!s && s.phase !== "idle" && s.phase !== "finished";
}

/** Cancel is possible while something interruptible runs (not while launching or restoring). */
export function canCancel(s: Pick<UpgradeRunState, "phase"> | null | undefined): boolean {
  return !!s && ["saving", "building", "self_test", "staged", "watching"].includes(s.phase);
}

/** Where a step stands relative to the current phase. */
export function stepState(steps: { phase: UpgradePhase }[], step: UpgradePhase, current: UpgradePhase): "done" | "now" | "todo" {
  const at = steps.findIndex((s) => s.phase === current);
  const i = steps.findIndex((s) => s.phase === step);
  if (at < 0) return "todo";
  return i < at ? "done" : i === at ? "now" : "todo";
}

const OUTCOME: Record<UpgradeOutcome, string> = {
  switched: "The new build is running.",
  unchanged: "The build produced the binaries that are already running. Nothing to switch to.",
  save_failed: "The running build could not be saved, so nothing was built.",
  build_failed: "The build failed. Nothing was restarted.",
  self_test_failed: "The new build failed its self-test. Nothing was restarted.",
  self_test_timed_out: "The new build did not finish its self-test in time. Nothing was restarted.",
  launch_failed: "The new build could not be started.",
  unhealthy: "The new build did not come up. It was stopped.",
  cancelled: "Cancelled.",
  rollback_failed: "Could not roll back.",
};

/** What the end of a run means, for the notice under the button. */
export function outcomeText(s: UpgradeRunState): { kind: "ok" | "info" | "error"; text: string } | null {
  if (s.phase !== "finished" || !s.outcome) return null;
  let text = OUTCOME[s.outcome];
  if (s.mode === "rollback") {
    if (s.outcome === "switched") text = "The previous build is running.";
    if (s.outcome === "unhealthy") text = "The previous build did not come up. It was stopped.";
  }
  if (s.detail) text += ` ${s.detail.charAt(0).toUpperCase()}${s.detail.slice(1).replace(/\.?$/, ".")}`;
  if (s.restored === true) text += s.mode === "rollback" ? " The build that was on disk is back." : " The previous build is back on disk; this window keeps running it.";
  if (s.restored === false) text += " THE PREVIOUS BUILD COULD NOT BE PUT BACK: the binary on disk is the new one. Do not restart before fixing that (see the log).";
  const kind = s.outcome === "switched" ? "ok" : s.outcome === "unchanged" || (s.outcome === "cancelled" && s.restored !== false) ? "info" : "error";
  return { kind, text };
}

/** Whether the configured checks vouch for the source as it is now. */
export interface Verification {
  /** True when every check passed after the last source change. */
  ok: boolean;
  /** One sentence for the panel. */
  text: string;
  failed: string[];
  notRun: string[];
  /** Passed, but before the last source change. */
  stale: string[];
  running: string[];
}

const list = (ids: string[]): string => ids.join(", ");

/**
 * The roadmap says an upgrade follows verification. This does not block
 * anything: it says what the checks know about the source that would be built.
 * `sourceChangedMs`: modification time of the newest source file.
 */
export function verification(checks: Pick<ProjectCheck, "id">[], results: Record<string, CheckResult | undefined>, running: Iterable<string>, sourceChangedMs: number | null): Verification {
  const v: Verification = { ok: false, text: "", failed: [], notRun: [], stale: [], running: [] };
  const run = new Set(running);
  for (const c of checks) {
    const r = results[c.id];
    if (run.has(c.id)) v.running.push(c.id);
    else if (!r) v.notRun.push(c.id);
    else if (r.status !== "passed") v.failed.push(c.id);
    else if (sourceChangedMs !== null && r.started_ms < sourceChangedMs) v.stale.push(c.id);
  }
  if (!checks.length) v.text = "No checks are configured, so nothing verifies this source before it replaces the running app.";
  else if (v.running.length) v.text = `Checks are running: ${list(v.running)}.`;
  else if (v.failed.length) v.text = `${v.failed.length === 1 ? "A check" : `${v.failed.length} checks`} did not pass: ${list(v.failed)}.`;
  else if (v.notRun.length) v.text = `Not run in this session: ${list(v.notRun)}.`;
  else if (v.stale.length) v.text = `The source changed after ${v.stale.length === checks.length ? "the checks" : list(v.stale)} last ran.`;
  else {
    v.ok = true;
    v.text = `${checks.length === 1 ? "The check" : `All ${checks.length} checks`} passed after the last source change.`;
  }
  return v;
}

/** What the confirmation lists before "Rebuild and restart": everything that will happen, in order. */
export function confirmSteps(s: Pick<UpgradeStatus, "commands" | "exe" | "self_test_timeout_secs" | "health_timeout_secs">): string[] {
  return [
    "Unsaved editors are saved.",
    "The running build is copied to .maker/cache/upgrade/previous/.",
    ...s.commands.map((c) => `Runs in the project folder: ${c}`),
    `The new binary is started once as a self-test (a second window opens briefly, with its own data folder; at most ${s.self_test_timeout_secs} s).`,
    "If the build or the self-test fails, the previous build is put back and this window keeps running.",
    `If it passes, the new build starts and this window closes once the new one reports healthy (at most ${s.health_timeout_secs} s). If it does not, it is stopped and the previous build is put back.`,
    "Terminals, running checks and agent runs in this window end with it.",
  ];
}

export function rollbackSteps(s: Pick<UpgradeStatus, "health_timeout_secs">): string[] {
  return [
    "Unsaved editors are saved.",
    "The saved previous build is put in place of the binaries on disk; the current ones are kept as the new previous build, so this can be undone the same way.",
    `The previous build starts and this window closes once it reports healthy (at most ${s.health_timeout_secs} s). If it does not, the current build is put back and this window keeps running.`,
  ];
}

/** "2026-11-17 20:51". */
export function formatWhen(ms: number | null | undefined): string {
  if (!ms) return "unknown";
  const d = new Date(ms);
  const p = (n: number): string => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}
