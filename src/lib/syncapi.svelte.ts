// Desktop sync client (ADR 0017): status, settings and the live state the
// status bar shows.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface SyncReport {
  rev: number;
  uploaded: string[];
  downloaded: string[];
  trashed: [string, string][];
  deleted_remote: string[];
  merged: string[];
  conflicts: [string, string][];
  skipped: [string, string][];
  retry: boolean;
  inactive: boolean;
}

export interface SyncStatus {
  state: "off" | "unconfigured" | "inactive" | "idle" | "syncing" | "error";
  server: string | null;
  project: string | null;
  device: string;
  vcs: string;
  last_ok: number | null;
  error: string | null;
  last: SyncReport | null;
  conflicts: [string, string][];
}

export const syncApi = {
  status: () => invoke<SyncStatus>("sync_status"),
  now: () => invoke<SyncStatus>("sync_now"),
  hasToken: (server: string, project: string) => invoke<boolean>("sync_has_token", { server, project }),
  setToken: (server: string, project: string, token: string | null) => invoke<void>("sync_set_token", { server, project, token }),
  test: (server: string, project: string, token: string | null) => invoke<{ files: number; rev: number }>("sync_test", { server, project, token }),
  hold: (paths: string[]) => invoke<void>("sync_hold", { paths }),
  dismiss: () => invoke<void>("sync_dismiss_conflicts"),
  deviceDefault: () => invoke<string>("sync_device_default"),
};

export const sync = $state<{ status: SyncStatus | null }>({ status: null });

let started = false;
/** Subscribe once (desktop only). */
export function startSyncStatus(): void {
  if (started) return;
  started = true;
  void syncApi.status().then((s) => (sync.status = s), () => undefined);
  void listen<SyncStatus>("sync://status", (e) => (sync.status = e.payload));
}

/** "2 min ago" for the status chip. */
export function since(secs: number | null, now = Date.now()): string {
  if (!secs) return "never";
  const s = Math.max(0, Math.round(now / 1000 - secs));
  if (s < 10) return "just now";
  if (s < 60) return `${s} s ago`;
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  return `${Math.round(s / 3600)} h ago`;
}
