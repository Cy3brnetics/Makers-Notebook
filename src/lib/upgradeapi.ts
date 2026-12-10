// Typed wrappers for the self-upgrade commands and events (src-tauri/src/upgrade.rs).
//
// Starting an upgrade, a rollback or a live session is always a user click in
// the Self-upgrade panel. Nothing else calls these: no keymap action, no MCP tool.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { BootModeName } from "./bootmode";

export type UpgradePhase = "idle" | "saving" | "building" | "self_test" | "staged" | "swapping" | "switching" | "watching" | "restoring" | "finished";

export type UpgradeOutcome = "switched" | "unchanged" | "save_failed" | "build_failed" | "self_test_failed" | "self_test_timed_out" | "launch_failed" | "unhealthy" | "cancelled" | "rollback_failed";

/** Where a run stands (`mn_upgrade::State`). */
export interface UpgradeRunState {
  phase: UpgradePhase;
  mode: "upgrade" | "rollback";
  /** Set when `phase` is "finished". */
  outcome: UpgradeOutcome | null;
  /** The reason for the outcome, in words. */
  detail: string | null;
  /** After a failure: true when the saved build is back on disk, false when that failed, null when nothing had to be restored. */
  restored: boolean | null;
}

export interface UpgradeLive {
  running: boolean;
  started_ms: number;
  command: string;
  /** How the last session ended. */
  exit: string | null;
  /** A session ended without putting the binaries back. */
  unrestored: boolean;
  log: string[];
}

export interface UpgradeStatus {
  /** Whether self-upgrade is offered: the open project is the app's own source and this binary was built from it. */
  available: boolean;
  /** Why not, when it is not. */
  reason: string | null;
  mode: BootModeName | null;
  root: string | null;
  exe: string | null;
  bridge: string | null;
  bridge_exists: boolean;
  profile: string | null;
  /** Modification time of the binary when this process started (unix ms). */
  built_ms: number | null;
  started_ms: number;
  /** The binary on disk is no longer the one this process started from. */
  disk_changed: boolean;
  commands: string[];
  /** True when the commands come from `.maker/config.json` ("upgrade.commands"). */
  commands_configured: boolean;
  build_timeout_secs: number;
  self_test_timeout_secs: number;
  health_timeout_secs: number;
  state: UpgradeRunState | null;
  previous: { saved_ms: number; differs: boolean } | null;
  /** How the last run ended, also when an earlier process ran it. */
  last: { state: UpgradeRunState; finished_ms: number } | null;
  /** Most recently modified source file. */
  source_changed_ms: number | null;
  source_changed_file: string | null;
  live: UpgradeLive | null;
  log: string[];
}

export interface BootView {
  mode: BootModeName;
  /** Project to open instead of the last one. */
  project: string | null;
  persist_layout: boolean;
}

/** What the interface reports once it is up (`mn_upgrade::boot::FrontendReport`). */
export interface BootReport {
  mounted: boolean;
  project: string | null;
  round_trip: boolean;
  entries: number;
  errors: string[];
}

export const upgradeApi = {
  status: () => invoke<UpgradeStatus>("upgrade_status"),
  /** Save the running build, build, self-test. Resolves "staged" or "finished". */
  start: () => invoke<UpgradeRunState>("upgrade_start"),
  /** Start the staged build and watch it. Resolves only when the switch failed: on success the app exits. */
  switch: () => invoke<UpgradeRunState>("upgrade_switch"),
  cancel: () => invoke<boolean>("upgrade_cancel"),
  rollback: () => invoke<UpgradeRunState>("upgrade_rollback"),
  boot: () => invoke<BootView>("upgrade_boot"),
  bootReport: (report: BootReport) => invoke<{ ok: boolean; error: string | null } | null>("upgrade_boot_report", { report }),
  liveStart: () => invoke<void>("upgrade_live_start"),
  liveStop: () => invoke<boolean>("upgrade_live_stop"),
  liveRestore: () => invoke<boolean>("upgrade_live_restore"),
};

export const onUpgradeState = (cb: (s: UpgradeRunState) => void): Promise<UnlistenFn> => listen<UpgradeRunState>("upgrade://state", (e) => cb(e.payload));
export const onUpgradeLine = (cb: (e: { source: string; line: string }) => void): Promise<UnlistenFn> => listen<{ source: string; line: string }>("upgrade://line", (e) => cb(e.payload));
export const onUpgradeLive = (cb: (e: { running: boolean; line?: string; exit?: string }) => void): Promise<UnlistenFn> =>
  listen<{ running: boolean; line?: string; exit?: string }>("upgrade://live", (e) => cb(e.payload));
