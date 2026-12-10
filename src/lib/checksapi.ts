// Typed wrappers for the project checks commands and events (src-tauri/src/checks.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { Diagnostic, ProjectCheck } from "./api";

export type CheckStatus = "passed" | "failed" | "timed_out" | "cancelled" | "error";

/** Who started a run: the Checks column (or `runChecks`), or an MCP tool caller such as a Claude Code run. */
export type CheckOrigin = "user" | "tool";

/** The outcome of one run of one check (`mn_checks::CheckResult`). */
export interface CheckResult {
  id: string;
  label: string;
  command: string;
  /** Working directory relative to the project, "." for the root. */
  cwd: string;
  status: CheckStatus;
  /** Null when the process was ended by a signal or never started. */
  exit_code: number | null;
  duration_ms: number;
  /** Unix time in milliseconds. */
  started_ms: number;
  finished_ms: number;
  errors: number;
  warnings: number;
  /** Project-relative files; at most 500. */
  diagnostics: Diagnostic[];
  /** The last lines of output (at most 200 lines, 16 KiB). */
  output_tail: string;
  output_truncated: boolean;
  /** Why it timed out or could not run. */
  error: string | null;
}

export interface CheckRunning {
  id: string;
  started_ms: number;
}

export interface ChecksView {
  /** Last result of each check that ran this session. */
  results: CheckResult[];
  running: CheckRunning[];
}

export const checksApi = {
  /** Checks suggested from the project's files. Nothing runs and nothing is saved. */
  suggest: () => invoke<ProjectCheck[]>("checks_suggest"),
  state: () => invoke<ChecksView>("checks_state"),
  /** Runs one configured check; resolves when it ends. Rejects if it is already running or not configured. */
  run: (id: string) => invoke<CheckResult>("checks_run", { id }),
  cancel: (id: string) => invoke<boolean>("checks_cancel", { id }),
};

export const onCheckStarted = (cb: (e: { id: string; command: string; started_ms: number; origin: CheckOrigin }) => void): Promise<UnlistenFn> =>
  listen<{ id: string; command: string; started_ms: number; origin: CheckOrigin }>("checks://started", (e) => cb(e.payload));
export const onCheckLine = (cb: (e: { id: string; line: string }) => void): Promise<UnlistenFn> =>
  listen<{ id: string; line: string }>("checks://line", (e) => cb(e.payload));
export const onCheckFinished = (cb: (e: { result: CheckResult; origin: CheckOrigin }) => void): Promise<UnlistenFn> =>
  listen<{ result: CheckResult; origin: CheckOrigin }>("checks://finished", (e) => cb(e.payload));
