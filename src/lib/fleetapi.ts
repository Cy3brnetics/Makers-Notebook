// Fleet of AI hosts (crate mn-cluster, `fleet.rs`): hosts, workers, queue,
// rebalance hints, one-click presets, and the per-node spawn gate that lets the
// app start and stop llama workers on demand (`spawn.rs`).
import { invoke } from "@tauri-apps/api/core";
import { tauriArgs } from "./tauriargs";

export interface GpuState {
  name: string;
  vram_total_mb: number;
  vram_free_mb: number;
}

export type Health =
  | { state: "starting" }
  | { state: "ready" }
  | { state: "busy" }
  | { state: "unhealthy"; reason: string }
  | { state: "stopped" };

export interface WorkerState {
  id: string;
  model: string;
  ctx: number;
  port: number;
  slots: number;
  busy: number;
  queued: number;
  tok_per_s: number | null;
  started_ms: number;
  lease_until_ms: number | null;
  health: Health;
}

export interface ModelFit {
  id: string;
  size_mb: number;
  fits_gpu: boolean;
  fits_split: boolean;
}

export interface Pin {
  host: string;
  model: string;
  ctx: number;
}

export interface HostView {
  node_id: string;
  name: string;
  online: boolean;
  gpus: GpuState[];
  ram_free_mb: number;
  workers: WorkerState[];
  models_present: ModelFit[];
  latency_ms: number | null;
  paused: boolean;
  max_workers: number;
  priority: number;
  tags: string[];
  /** When the host last reported (0: never). Silent for a minute: offline. */
  last_seen_ms?: number;
  draining: boolean;
  running_jobs: number;
  free_slots: number;
  pins: Pin[];
  retry_at_ms: Record<string, number>;
}

export interface QueuedView {
  job_id: string;
  model: string;
  priority: number;
  waiting_ms: number;
  waiting_for: string | null;
}

export interface RunningView {
  job_id: string;
  host: string;
  worker: string;
  running_ms: number;
}

export type Hint =
  | { kind: "spawn"; host: string; model: string; message: string }
  | { kind: "restart"; host: string; worker: string; message: string }
  | { kind: "resume"; host: string; message: string };

export interface FleetView {
  hosts: HostView[];
  queue: QueuedView[];
  running: RunningView[];
  hints: Hint[];
  now_ms: number;
}

export type UserCmd =
  | { cmd: "pause"; host: string }
  | { cmd: "resume"; host: string }
  | { cmd: "set_priority"; host: string; priority: number }
  | { cmd: "set_max_workers"; host: string; max: number }
  | { cmd: "pin_model"; host: string; model: string; ctx: number }
  | { cmd: "unpin"; host: string; model: string }
  | { cmd: "drain"; host: string }
  | { cmd: "stop_worker"; host: string; worker: string }
  | { cmd: "move_model"; from: string; to: string; model: string }
  | { cmd: "set_parallel_slots"; host: string; worker: string; slots: number };

export interface Assignment {
  host: string;
  model: string;
  ctx: number;
  gpu_layers_hint: { gpu: "all" } | { gpu: "partial"; percent: number } | { gpu: "none" };
  slots: number;
  needs_file: boolean;
}

export interface Preset {
  name: string;
  placement: { assignments: Assignment[]; unplaced: [string, string][]; notes: string[] };
  what_you_get: string;
}

/** Remote changes shown for approval before the gate is installed or removed. */
export interface GatePlan {
  commands: string[];
  uploads: { source: string; dest: string; mode: number }[];
  edits?: { phase: string; path: string; mode: number; [k: string]: unknown }[];
}

export interface SpawnReply {
  worker: string;
  port: number;
  expires_ms: number;
  [k: string]: unknown;
}

// ---------------------------------------------------------------- helpers

export function vramOf(h: HostView): { free: number; total: number; usedPct: number } {
  const total = h.gpus.reduce((a, g) => a + g.vram_total_mb, 0);
  const free = h.gpus.reduce((a, g) => a + g.vram_free_mb, 0);
  return { free, total, usedPct: total > 0 ? Math.round(((total - free) / total) * 100) : 0 };
}

export function mb(n: number): string {
  return n >= 1024 ? `${(n / 1024).toFixed(1)} GB` : `${Math.round(n)} MB`;
}

export function healthText(h: Health): string {
  return h.state === "unhealthy" ? `unhealthy: ${h.reason}` : h.state;
}

/** "12m 03s", "1h 05m", "expired", or "" with no lease. */
export function leaseLeft(untilMs: number | null | undefined, nowMs: number): string {
  if (untilMs == null) return "";
  const s = Math.ceil((untilMs - nowMs) / 1000);
  if (s <= 0) return "expired";
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}h ${pad(m)}m` : `${m}m ${pad(sec)}s`;
}

/** The command a rebalance hint's button sends, or null when it needs the spawn form. */
export function hintCmd(h: Hint): UserCmd | null {
  if (h.kind === "resume") return { cmd: "resume", host: h.host };
  if (h.kind === "restart") return { cmd: "stop_worker", host: h.host, worker: h.worker };
  return null;
}

export function hintAction(h: Hint): string {
  return h.kind === "resume" ? "Resume host" : h.kind === "restart" ? "Stop worker" : "Start worker…";
}

export function hostState(h: HostView): string {
  if (!h.online) return "offline";
  if (h.draining) return "draining";
  if (h.paused) return "paused";
  return "online";
}

/** "no status for 2 min" for a host taken offline because it stopped reporting. */
export function staleText(h: HostView, nowMs: number): string {
  if (h.online || !h.last_seen_ms) return "";
  const s = Math.max(0, Math.round((nowMs - h.last_seen_ms) / 1000));
  return s >= 60 ? `no status for ${Math.floor(s / 60)} min` : `no status for ${s} s`;
}

export function planLines(p: GatePlan | null): string[] {
  if (!p) return [];
  return [
    ...p.uploads.map((u) => `# upload ${u.source} -> ${u.dest} (mode 0${(u.mode & 0o777).toString(8)})`),
    ...(p.edits ?? []).filter((e) => e.phase !== "after_commands").map((e) => `# edit ${e.path}`),
    ...p.commands,
    ...(p.edits ?? []).filter((e) => e.phase === "after_commands").map((e) => `# edit ${e.path}`),
  ];
}

/** Per-node limits for spawned workers (`mn_cluster::spawn::SpawnPolicy`). */
export interface SpawnPolicy {
  max_workers_per_host: number;
  max_total: number;
  max_lease_s: number;
  /** Empty: no model may be spawned (the default). */
  allowed_models: string[];
  require_user_approval: boolean;
}

/** "a, b\nc" → ["a", "b", "c"] (trimmed, no empties, no duplicates). */
export function parseModelList(text: string): string[] {
  return [...new Set(text.split(/[\n,]/).map((s) => s.trim()).filter(Boolean))];
}

// ---------------------------------------------------------------- commands

export const fleetApi = {
  view: () => invoke<FleetView>("fleet_view"),
  cmd: (cmd: UserCmd) => invoke<unknown>("fleet_cmd", { cmd }),
  /** Cancel a queued job; the chat waiting for it ends with an error. */
  cancel: (jobId: string) => invoke<void>("fleet_cancel", tauriArgs({ job_id: jobId })),
  presets: () => invoke<Preset[]>("fleet_presets"),
  applyPreset: (name: string) => invoke<unknown>("fleet_apply_preset", { name }),
  gatePlan: (nodeId: string) => invoke<GatePlan>("cluster_gate_plan", tauriArgs({ node_id: nodeId })),
  gateInstall: (nodeId: string) => invoke<unknown>("cluster_gate_install", tauriArgs({ node_id: nodeId })),
  gateRemove: (nodeId: string) => invoke<unknown>("cluster_gate_remove", tauriArgs({ node_id: nodeId })),
  spawn: (nodeId: string, model: string, ctx: number, leaseS: number) => invoke<SpawnReply>("cluster_spawn", tauriArgs({ node_id: nodeId, model, ctx, lease_s: leaseS })),
  spawnStop: (nodeId: string, worker: string) => invoke<unknown>("cluster_spawn_stop", tauriArgs({ node_id: nodeId, worker })),
  spawnPolicyGet: (nodeId: string) => invoke<SpawnPolicy>("cluster_spawn_policy_get", tauriArgs({ node_id: nodeId })),
  spawnPolicySet: (nodeId: string, policy: SpawnPolicy) => invoke<SpawnPolicy>("cluster_spawn_policy_set", tauriArgs({ node_id: nodeId, policy })),
};
