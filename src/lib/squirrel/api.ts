// Typed wrappers for Squirrel (non-AI container manager). Every call goes
// through ONE Tauri command, `squirrel_call(cmd, args)`, which forwards to
// `mn_squirrel::Hub::call` (see docs/squirrel.md). Live data arrives as the
// `squirrel://…` events below. Nothing here is visible to AI agents.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type * as T from "./types";

export const SQ_COMMAND = "squirrel_call";

export const SQ_EVENTS = {
  logs: "squirrel://logs",
  stats: "squirrel://stats",
  events: "squirrel://events",
  progress: "squirrel://progress",
  exec: "squirrel://exec",
  alert: "squirrel://alert",
  host: "squirrel://host",
} as const;

export function call<R>(cmd: string, args: Record<string, unknown> = {}): Promise<R> {
  const clean = Object.fromEntries(Object.entries(args).filter(([, v]) => v !== undefined));
  return invoke<R>(SQ_COMMAND, { cmd, args: clean });
}

export interface LogOpts {
  tail?: number;
  since?: string;
  until?: string;
  timestamps?: boolean;
  grep?: string;
}

export const sq = {
  hostsList: () => call<T.HostView[]>("hosts_list"),
  hostSettings: (host: string, s: { read_only?: boolean; allow_file_writes?: boolean; socket_path?: string; transport?: string; remote_cli?: string }) => call<T.HostView[]>("host_settings_set", { host, ...s }),
  connect: (host: string, accept_fingerprint?: string) => call<T.ConnectResult>("host_connect", { host, accept_fingerprint }),
  disconnect: (host: string) => call<null>("host_disconnect", { host }),
  audit: (host?: string, limit = 300) => call<T.AuditEntry[]>("audit_list", { host, limit }),
  confirm: (host: string, action: string, target: string, typed?: string) => call<T.ConfirmToken>("confirm_request", { host, action, target, typed }),
  stopStream: (stream: number) => call<null>("stream_stop", { stream }),

  containers: (host: string, all = true) => call<T.ContainerRow[]>("containers_list", { host, all }),
  inspect: (host: string, id: string, reveal_env = false) => call<Record<string, unknown>>("container_inspect", { host, id, reveal_env }),
  env: (host: string, id: string, reveal = false) => call<T.EnvVar[]>("container_env", { host, id, reveal }),
  top: (host: string, id: string) => call<{ titles: string[]; processes: string[][] }>("container_top", { host, id }),
  action: (host: string, id: string, action: string, extra: { signal?: string; timeout?: number; confirm?: string } = {}) => call<null>("container_action", { host, id, action, ...extra }),
  remove: (host: string, id: string, o: { volumes: boolean; force: boolean; confirm: string }) => call<null>("container_remove", { host, id, ...o }),
  rename: (host: string, id: string, name: string) => call<null>("container_rename", { host, id, name }),
  logs: (host: string, id: string, o: LogOpts = {}) => call<T.LogLine[]>("container_logs", { host, id, ...o }),
  logsFollow: (host: string, id: string, o: LogOpts = {}) => call<T.StreamRef>("logs_follow", { host, id, ...o }),
  logsDownload: (host: string, id: string, path: string, o: LogOpts & { overwrite?: boolean } = {}) => call<{ path: string; lines: number }>("logs_download", { host, id, path, ...o }),
  statsSnapshot: (host: string) => call<T.StatsSample[]>("stats_snapshot", { host }),
  statsHistory: (host: string, id: string) => call<T.StatsSample[]>("stats_history", { host, id }),
  statsWatch: (host: string, interval_ms = 3000) => call<T.StreamRef>("stats_watch", { host, interval_ms }),
  shells: (host: string, id: string) => call<string[]>("exec_shells", { host, id }),
  execOpen: (host: string, id: string, shell: string, cols: number, rows: number, confirm: string) => call<{ session: number }>("exec_open", { host, id, shell, cols, rows, confirm }),
  execWrite: (session: number, data: string) => call<null>("exec_write", { session, data }),
  execResize: (session: number, cols: number, rows: number) => call<null>("exec_resize", { session, cols, rows }),
  execClose: (session: number) => call<null>("exec_close", { session }),
  pathStat: (host: string, id: string, path: string) => call<Record<string, unknown> | null>("path_stat", { host, id, path }),
  copyOut: (host: string, id: string, container_path: string, dest_path: string, overwrite = false) => call<{ path: string; bytes: number; kind: string }>("copy_out", { host, id, container_path, dest_path, overwrite }),

  stacks: (host: string) => call<T.StackRow[]>("stacks_list", { host }),
  stackAction: (host: string, project: string, action: string, o: { remove_volumes?: boolean; confirm?: string; config_file?: string; working_dir?: string } = {}) => call<T.StreamRef>("stack_action", { host, project, action, ...o }),
  stackLogs: (host: string, project: string, tail = 200) => call<T.LogLine[]>("stack_logs", { host, project, tail, timestamps: true }),
  composeRead: (host: string, path: string) => call<{ path: string; text: string; writable: boolean; local: boolean }>("compose_read", { host, path }),
  composeWrite: (host: string, path: string, text: string, confirm: string) => call<{ path: string; backup: string | null }>("compose_write", { host, path, text, confirm }),
  composeValidate: (host: string, path: string) => call<{ ok: boolean; message: string }>("compose_validate", { host, path }),
  templates: () => call<T.TemplateInfo[]>("templates_list"),
  stackCreate: (dir: string, project: string, template: string, port?: number) => call<{ dir: string; compose: string; files: string[]; lint: { findings: { rule: string; severity: string; line: number; message: string }[] } }>("stack_create", { dir, project, template, port }),

  images: (host: string) => call<T.ImageRow[]>("images_list", { host }),
  imageInspect: (host: string, id: string) => call<Record<string, unknown>>("image_inspect", { host, id }),
  imageHistory: (host: string, id: string) => call<{ id: string; created: number; created_by: string; size: number }[]>("image_history", { host, id }),
  imagePull: (host: string, reference: string) => call<T.StreamRef>("image_pull", { host, reference }),
  imageRemove: (host: string, id: string, confirm: string) => call<unknown>("image_remove", { host, id, confirm }),
  imageLint: (path: string) => call<{ findings?: { rule: string; severity: string; line: number; message: string }[]; files?: unknown[] }>("image_lint", { path }),
  imageBuild: (host: string, context: string, tag: string, dockerfile?: string) => call<T.StreamRef>("image_build", { host, context, tag, dockerfile }),
  imageUpdates: (host: string, ids?: string[]) => call<T.UpdateStatus[]>("image_updates", { host, ids, allow_network: true }),

  volumes: (host: string, sizes = false) => call<T.VolumeRow[]>("volumes_list", { host, sizes }),
  volumeCreate: (host: string, name: string) => call<unknown>("volume_create", { host, name }),
  volumeRemove: (host: string, name: string, confirm: string) => call<null>("volume_remove", { host, name, confirm }),
  volumeBackup: (host: string, name: string, dest_dir: string) => call<T.StreamRef>("volume_backup", { host, name, dest_dir }),
  volumeRestore: (host: string, archive: string, name: string, overwrite_confirm?: string) => call<T.StreamRef>("volume_restore", { host, archive, name, overwrite_confirm }),
  networks: (host: string) => call<T.NetworkRow[]>("networks_list", { host }),
  networkCreate: (host: string, name: string, internal = false) => call<unknown>("network_create", { host, name, internal }),
  networkRemove: (host: string, id: string, confirm: string) => call<null>("network_remove", { host, id, confirm }),

  systemInfo: (host: string) => call<T.SystemInfo>("system_info", { host }),
  systemDf: (host: string) => call<T.DiskUsage>("system_df", { host }),
  eventsWatch: (host: string) => call<T.StreamRef>("events_watch", { host }),
  cleanupPlan: (host: string, older_than_days: number) => call<T.CleanupPlan>("cleanup_plan", { host, older_than_days }),
  cleanupExecute: (host: string, plan_id: string, item_ids: string[], confirm: string) => call<T.CleanupOutcome>("cleanup_execute", { host, plan_id, item_ids, confirm }),

  watchList: () => call<T.WatchRule[]>("watch_list"),
  watchSet: (rule: Partial<T.WatchRule> & { host: string; target: string }) => call<T.WatchRule[]>("watch_set", { rule }),
  watchRemove: (id: string) => call<T.WatchRule[]>("watch_remove", { id }),

  checks: (host: string, image_age_days = 180) => call<T.ChecksReport>("checks_run", { host, image_age_days }),
  cveScan: (image: string) => call<{ scanner: string; image: string; counts: Record<string, number> }>("cve_scan", { image }),
};

export function onSq<P>(event: (typeof SQ_EVENTS)[keyof typeof SQ_EVENTS], cb: (p: P) => void): Promise<UnlistenFn> {
  return listen<P>(event, (e) => cb(e.payload));
}

/**
 * For the app shell: route watch alerts to the app's toasts. Call once at
 * startup with the app's `toast` function.
 */
export function routeSquirrelAlerts(toast: (text: string, kind: "info" | "error", ms?: number) => void): Promise<UnlistenFn> {
  return onSq<T.Alert>(SQ_EVENTS.alert, (a) => {
    const kind = a.severity === "info" ? "info" : "error";
    toast(`Squirrel · ${a.host}: ${a.message}`, kind, a.severity === "critical" ? 12000 : 8000);
  });
}
