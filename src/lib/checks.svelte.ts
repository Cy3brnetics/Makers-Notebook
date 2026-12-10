// Project checks: last results, live runs and `runChecks`, shared by the
// Checks column and by any feature that wants to say "checks passed/failed"
// (for example a Claude Code run's review).
//
//   import { checks, checksSummary, runChecks } from "./checks.svelte";
//   const s = await runChecks();            // every configured check, one after another
//   const s = await runChecks(["test"]);    // some of them
//   if (s.ok) …                             // s.failed, s.errors, s.results[i].diagnostics
//   const live = $derived(checksSummary()); // reactive, without running anything
//
// Runs started by an MCP tool caller (run_check) show up here too, through
// the same events; `checks.origins[id]` says who started the last run.
import { api, inTauri, type ProjectCheck } from "./api";
import { cleanCheck, summarize, type ChecksSummary } from "./checks";
import { checksApi, onCheckFinished, onCheckLine, onCheckStarted, type CheckOrigin, type CheckResult } from "./checksapi";
import { app, errorText, flushAll } from "./state.svelte";

/** Live output lines kept per check while it runs (the result keeps its own tail). */
const MAX_LOG_LINES = 2000;

export const checks = $state({
  /** Project root the results belong to. */
  root: null as string | null,
  /** Last result of each check this session, by id. */
  results: {} as Record<string, CheckResult>,
  /** Checks running now, by id. */
  running: {} as Record<string, { started_ms: number; origin: CheckOrigin }>,
  /** Output of the current (or last) run, by id. */
  logs: {} as Record<string, string[]>,
  /** Who started the last run of each check. */
  origins: {} as Record<string, CheckOrigin>,
  /** Why the state could not be loaded, if it could not. */
  error: null as string | null,
});

/** The checks saved in the open project's config. */
export function configuredChecks(): ProjectCheck[] {
  return app.project?.loaded.config.checks ?? [];
}

let listening: Promise<void> | null = null;

/** Subscribe to check events once. Safe to call from anywhere, any number of times. */
export function initChecks(): Promise<void> {
  if (!inTauri()) return Promise.resolve();
  listening ??= Promise.all([
    onCheckStarted((e) => {
      checks.running[e.id] = { started_ms: e.started_ms, origin: e.origin };
      checks.origins[e.id] = e.origin;
      checks.logs[e.id] = [];
    }),
    onCheckLine((e) => {
      const log = (checks.logs[e.id] ??= []);
      log.push(e.line);
      if (log.length > MAX_LOG_LINES) log.splice(0, log.length - MAX_LOG_LINES + 200);
    }),
    onCheckFinished((e) => {
      checks.results[e.result.id] = e.result;
      checks.origins[e.result.id] = e.origin;
      delete checks.running[e.result.id];
    }),
  ]).then(() => undefined);
  return listening;
}

/** Load the last results and running checks of the open project from the backend. */
export async function refreshChecks(): Promise<void> {
  await initChecks();
  const root = app.project?.root ?? null;
  if (!root) {
    Object.assign(checks, { root: null, results: {}, running: {}, logs: {}, origins: {}, error: null });
    return;
  }
  try {
    const view = await checksApi.state();
    const sameProject = checks.root === root;
    checks.results = Object.fromEntries(view.results.map((r) => [r.id, r]));
    checks.running = Object.fromEntries(view.running.map((r) => [r.id, { started_ms: r.started_ms, origin: checks.running[r.id]?.origin ?? "tool" }]));
    if (!sameProject) {
      checks.logs = {};
      checks.origins = {};
    }
    checks.root = root;
    checks.error = null;
  } catch (e) {
    checks.root = root;
    checks.error = errorText(e);
  }
}

async function ready(): Promise<void> {
  await initChecks();
  if (checks.root !== (app.project?.root ?? null)) await refreshChecks();
}

/** A result for a run that never reached the runner (not configured, already running, backend error). */
function failedToStart(c: ProjectCheck | undefined, id: string, message: string): CheckResult {
  const now = Date.now();
  return {
    id,
    label: c?.label?.trim() || id,
    command: c?.command ?? "",
    cwd: c?.cwd ?? ".",
    status: "error",
    exit_code: null,
    duration_ms: 0,
    started_ms: now,
    finished_ms: now,
    errors: 0,
    warnings: 0,
    diagnostics: [],
    output_tail: "",
    output_truncated: false,
    error: message,
  };
}

/**
 * Run one configured check and wait for it. Unsaved editors are saved first.
 * Always resolves with a result: a run that could not start has status
 * "error" and says why in `error`. A check that is already running is not
 * started twice; its previous result (or an "error" result) comes back.
 */
export async function runCheck(id: string): Promise<CheckResult> {
  await ready();
  const c = configuredChecks().find((x) => x.id === id);
  if (!c) return failedToStart(undefined, id, `no check with id "${id}" in this project`);
  if (checks.running[id]) return checks.results[id] ?? failedToStart(c, id, "already running");
  await flushAll();
  checks.running[id] = { started_ms: Date.now(), origin: "user" };
  try {
    const r = await checksApi.run(id);
    checks.results[id] = r;
    return r;
  } catch (e) {
    // Not stored as a result: nothing ran. The caller sees why.
    return failedToStart(c, id, errorText(e));
  } finally {
    delete checks.running[id];
    if (typeof window !== "undefined") window.dispatchEvent(new Event("mn:tree-refresh"));
  }
}

let queue: Promise<unknown> = Promise.resolve();

/**
 * Run checks one after another (`ids`: which ones, in config order; all when
 * omitted) and return the summary. Calls queue behind each other, so two
 * features asking at once do not run the same tools side by side.
 */
export function runChecks(ids?: string[]): Promise<ChecksSummary> {
  const job = queue.then(async () => {
    await ready();
    const wanted = configuredChecks().filter((c) => !ids || ids.includes(c.id));
    const ran: Record<string, CheckResult> = {};
    for (const c of wanted) ran[c.id] = await runCheck(c.id);
    return summarize(wanted, ran);
  });
  queue = job.catch(() => undefined);
  return job;
}

/** Ask a running check to stop. */
export async function cancelCheck(id: string): Promise<void> {
  await checksApi.cancel(id).catch(() => false);
}

/**
 * Summary of the last results without running anything. Reads reactive
 * state, so it can sit in a `$derived`.
 */
export function checksSummary(ids?: string[]): ChecksSummary {
  return summarize(configuredChecks(), checks.results, Object.keys(checks.running), ids);
}

/** Save the checks list into `.maker/config.json` (the rest of the config is kept as loaded). */
export async function saveChecks(list: ProjectCheck[]): Promise<void> {
  if (!app.project) throw "no project is open";
  const config = { ...$state.snapshot(app.project.loaded.config), checks: list.map(cleanCheck) };
  app.project = await api.saveConfig(config);
  await refreshChecks();
}
