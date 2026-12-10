// Typed invoke wrappers, event listeners, and pure helpers for the AI cluster (src-tauri/src/cluster.rs, ADR 0025).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { HostProfile } from "./api";
import { formatBytes } from "./engineapi";

export const DEFAULT_SSH_KEY_PATH = "~/.ssh/id_ed25519";

export type Transport = "ssh" | "wireguard";

export type PackageManager = "apt" | "dnf" | "pacman" | "zypper" | "unknown";

export type ClusterGpuVendor = "nvidia" | "amd" | "intel" | "other";

export interface ProbedGpu {
  name: string;
  vendor: ClusterGpuVendor;
  vram_total_bytes: number;
  vram_free_bytes: number;
  driver_version?: string | null;
}

export interface NodeProbe {
  os: string;
  arch: string;
  glibc: string | null;
  glibc_version: [number, number] | null;
  cpu_cores: number;
  ram_total_bytes: number;
  ram_available_bytes: number;
  disk_free_bytes: number;
  gpus: ProbedGpu[];
  vulkan_loader: boolean;
  libgomp: boolean;
  passwordless_sudo: boolean;
  systemd_user: boolean;
  wireguard_tools: boolean;
  pkg_manager: PackageManager;
  apt_lists_populated: boolean;
  home_dir?: string | null;
  supported: boolean;
  unsupported_reasons: string[];
}

export interface Lease {
  until_ms: number | null;
  on_app_exit: boolean;
}

export interface PlanUpload {
  source: string;
  dest: string;
  mode: number;
}

export interface Plan {
  commands: string[];
  uploads: PlanUpload[];
}

export interface AgentModelEntry {
  id: string;
  path: string;
  bytes: number;
  sha256: string;
  source: string;
  repo: string;
  file: string;
  mmproj?: string | null;
  added_ms: number;
}

export type AgentServerStatus =
  | { state: "stopped" }
  | { state: "starting"; model: string }
  | { state: "running"; model: string; port: number; base_url: string }
  | { state: "failed"; message: string };

export type AgentRpcStatus =
  | { state: "stopped" }
  | { state: "running"; host: string; port: number; cache: boolean }
  | { state: "failed"; message: string };

export type AgentPullState = "idle" | "running" | "completed" | "failed";

export interface AgentPullProgress {
  state: AgentPullState;
  spec: string | null;
  model_id: string | null;
  done: number;
  total: number;
  done_bytes: number;
  total_bytes: number;
  error: string | null;
}

export interface CopyProgress {
  model: string;
  done_bytes: number;
  total_bytes: number;
}

export interface AgentNodeInfo {
  version: string;
  hardware: {
    gpus: ProbedGpu[];
    ram_total_bytes: number;
    ram_available_bytes: number;
    cpu_logical_cores: number;
    cpu_physical_cores: number;
    vulkan_loader: boolean;
  };
  runtime: {
    binary: string;
    lib_dir: string | null;
    source: string;
    tag: string | null;
    backend: string | null;
  } | null;
  models: AgentModelEntry[];
  server: AgentServerStatus;
  rpc: AgentRpcStatus;
}

export interface ClusterNodeView {
  id: string;
  name: string;
  host_profile_id: string;
  transport: Transport;
  agent_port: number;
  install_dir: string;
  lease: Lease;
  probe: NodeProbe | null;
  models_wanted: string[];
  rpc: boolean;
  key_path?: string | null;
  wg_ip?: string | null;
  wg_public_key?: string | null;
  installed: boolean;
  /** The spawn gate (restricted SSH key) is installed on the node. */
  gate_installed?: boolean;
  host: HostProfile | null;
  online: boolean;
  latency_ms: number | null;
  local_port: number | null;
  rpc_local_port: number | null;
  info: AgentNodeInfo | null;
  pull_progress: AgentPullProgress | null;
  copy_progress: CopyProgress | null;
  last_error: string | null;
  unknown_host_fingerprint: string | null;
  needs_key_passphrase: boolean;
  install_plan: Plan | null;
  vpn_up_plan: Plan | null;
  vpn_down_plan: Plan;
  stop_plan: Plan;
  uninstall_plan: Plan;
}

export interface ClusterAddInput {
  name?: string | null;
  host_profile_id?: string | null;
  host?: string | null;
  port?: number | null;
  user?: string | null;
  key_id?: string | null;
  key_path?: string | null;
  key_passphrase?: string | null;
  password?: string | null;
  accept_fingerprint?: string | null;
  agent_port?: number | null;
  install_dir?: string | null;
}

export const clusterApi = {
  nodes: () => invoke<ClusterNodeView[]>("cluster_nodes"),
  add: (input: ClusterAddInput) => invoke<ClusterNodeView>("cluster_add", { input }),
  probe: (
    nodeId: string,
    keyPassphrase?: string | null,
    acceptFingerprint?: string | null,
  ) =>
    invoke<ClusterNodeView>("cluster_probe", {
      nodeId,
      keyPassphrase: keyPassphrase ?? null,
      acceptFingerprint: acceptFingerprint ?? null,
    }),
  plan: (nodeId: string, action = "install") =>
    invoke<Plan>("cluster_plan", { nodeId, action }),
  install: (
    nodeId: string,
    keyPassphrase?: string | null,
    acceptFingerprint?: string | null,
  ) =>
    invoke<ClusterNodeView>("cluster_install", {
      nodeId,
      keyPassphrase: keyPassphrase ?? null,
      acceptFingerprint: acceptFingerprint ?? null,
    }),
  startModel: (nodeId: string, model: string, ctx?: number | null) =>
    invoke<ClusterNodeView>("cluster_start_model", {
      nodeId,
      model,
      ctx: ctx ?? null,
    }),
  stop: (nodeId: string, stopAgent = false) =>
    invoke<ClusterNodeView>("cluster_stop", { nodeId, stopAgent }),
  syncModel: (
    nodeId: string,
    model: string,
    mode: "pull" | "copy",
    vision = false,
  ) =>
    invoke<ClusterNodeView>("cluster_sync_model", {
      nodeId,
      model,
      mode,
      vision,
    }),
  vpnEnable: (nodeId: string, enable: boolean, hubEndpoint?: string | null) =>
    invoke<ClusterNodeView>("cluster_vpn_enable", {
      nodeId,
      enable,
      hubEndpoint: hubEndpoint ?? null,
    }),
  leaseSet: (nodeId: string, hours: number | null, onAppExit = true) =>
    invoke<ClusterNodeView>("cluster_lease_set", { nodeId, hours, onAppExit }),
  rpcSet: (nodeId: string, enabled: boolean, cache = true) =>
    invoke<ClusterNodeView>("cluster_rpc_set", { nodeId, enabled, cache }),
  uninstall: (nodeId: string) =>
    invoke<ClusterNodeView>("cluster_uninstall", { nodeId }),
  remove: (nodeId: string) => invoke<boolean>("cluster_remove", { nodeId }),
  /** Reconnect now: fresh SSH session, restart the agent if it is not answering, no backoff wait. */
  reconnect: (nodeId: string, keyPassphrase: string | null = null) =>
    invoke<ClusterNodeView>("cluster_reconnect", { nodeId, keyPassphrase }),
};

export const onClusterStatus = (
  cb: (nodes: ClusterNodeView[]) => void,
): Promise<UnlistenFn> =>
  listen<ClusterNodeView[]>("cluster:status", (e) => cb(e.payload));

// ------------------------------------------------------------------ pure helpers

/** Build the AI chat model reference (`node-<nodeId>/<modelId>`) for a model running on a cluster node. */
export function nodeChatModelRef(nodeId: string, modelId: string): string {
  const cleanNode = nodeId.trim().replace(/^node-/, "");
  const cleanModel = modelId.trim().replace(/^node-[^/]+\//, "");
  return `node-${cleanNode}/${cleanModel}`;
}

/** Format a lease into a concise human countdown (`"until app exit"`, `"3h 45m left"`, `"expired"`). */
export function formatLeaseCountdown(lease: Lease, nowMs: number): string {
  if (lease.until_ms === null || lease.until_ms === undefined) {
    return lease.on_app_exit ? "until app exit" : "no expiry";
  }
  const remMs = lease.until_ms - nowMs;
  if (remMs <= 0) {
    return "expired";
  }
  const totalSec = Math.ceil(remMs / 1000);
  const hours = Math.floor(totalSec / 3600);
  const mins = Math.floor((totalSec % 3600) / 60);
  const secs = totalSec % 60;
  if (hours > 0) {
    return `${hours}h ${mins}m left`;
  }
  if (mins > 0) {
    return `${mins}m ${secs}s left`;
  }
  return `${secs}s left`;
}

/** Map a lease to its selector value (`"exit" | "1" | "4" | "12"`). */
export function leaseSelectorValue(
  lease: Lease,
  nowMs: number,
): "exit" | "1" | "4" | "12" {
  if (lease.until_ms === null || lease.until_ms === undefined) {
    return "exit";
  }
  const remHours = Math.max(0, (lease.until_ms - nowMs) / 3_600_000);
  if (remHours <= 1.5) return "1";
  if (remHours <= 6) return "4";
  return "12";
}

/** Format a one-line hardware and OS summary for a probed node. */
export function formatProbeSummary(probe: NodeProbe | null | undefined): string {
  if (!probe) return "Not probed yet";
  const gpuPart =
    probe.gpus.length > 0
      ? probe.gpus
          .map((g) => `${g.name} (${formatBytes(g.vram_total_bytes)} VRAM)`)
          .join(" + ")
      : "No GPU (CPU)";
  const ramPart = `${formatBytes(probe.ram_total_bytes)} RAM`;
  const diskPart = `${formatBytes(probe.disk_free_bytes)} free disk`;
  const glibcPart = `glibc ${probe.glibc ?? "?"}`;
  const sudoPart = probe.passwordless_sudo ? "sudo" : "no sudo";
  return `${probe.os} ${probe.arch} · ${gpuPart} · ${ramPart} · ${diskPart} · ${glibcPart} · ${sudoPart}`;
}

/** Format a size warning and transfer time estimate before copying a local GGUF over SSH. */
export function formatCopySizeWarning(
  modelId: string,
  bytes: number,
  mbPerSec = 25,
): string {
  const sizeStr = formatBytes(bytes);
  const rateBytes = Math.max(1, mbPerSec) * 1024 * 1024;
  const estSecs = Math.max(1, Math.round(bytes / rateBytes));
  const timeStr =
    estSecs >= 60
      ? `~${Math.ceil(estSecs / 60)} min`
      : `~${estSecs} s`;
  return `Copy ${modelId} (${sizeStr}) from this machine over SFTP (${timeStr} at ${mbPerSec} MB/s). Resumes partial uploads via .part file.`;
}

/** Format a Plan's uploads and remote shell commands into lines for the confirmation box. */
export function formatPlanLines(plan: Plan | null | undefined): string[] {
  if (!plan) return [];
  const lines: string[] = [];
  for (const up of plan.uploads) {
    const modeOctal = `0${(up.mode & 0o777).toString(8)}`;
    lines.push(`# upload ${up.source} -> ${up.dest} (mode ${modeOctal})`);
  }
  for (const cmd of plan.commands) {
    lines.push(cmd);
  }
  return lines;
}

/** What an installed, offline node needs before it can come back:
 *  `vault` (unlock the key vault), `passphrase` (SSH key file passphrase),
 *  `fingerprint` (trust the host key, shown by its own card) or just `reconnect`. */
export type ReconnectNeed = "vault" | "passphrase" | "fingerprint" | "reconnect";

export function reconnectNeed(
  node: Pick<ClusterNodeView, "installed" | "online" | "last_error" | "needs_key_passphrase" | "unknown_host_fingerprint">,
  vaultUnlocked: boolean,
): ReconnectNeed | null {
  if (!node.installed || node.online) return null;
  if (node.unknown_host_fingerprint) return "fingerprint";
  if (node.needs_key_passphrase) return "passphrase";
  if (!vaultUnlocked && /key vault is locked/i.test(node.last_error ?? "")) return "vault";
  return "reconnect";
}

export type NodeFit = "gpu" | "split" | "too_big" | "unknown";

/** Will a model file of `bytes` run on a probed node? `gpu`: fits in VRAM with
 *  ~1 GB for context; `split`: needs system RAM too (fine for MoE models);
 *  `too_big`: more than VRAM + 80% of RAM, or more than the free disk. */
export function nodeFit(bytes: number, probe: NodeProbe | null | undefined): NodeFit {
  if (!probe) return "unknown";
  const GB = 1024 ** 3;
  const vram = probe.gpus.reduce((a, g) => a + g.vram_total_bytes, 0);
  if (bytes > probe.disk_free_bytes) return "too_big";
  if (vram > 0 && bytes + GB <= vram) return "gpu";
  if (bytes + GB <= vram + probe.ram_total_bytes * 0.8) return "split";
  return "too_big";
}

export function nodeFitLabel(fit: NodeFit): string {
  return { gpu: "fits GPU", split: "GPU + RAM", too_big: "too big", unknown: "" }[fit];
}
