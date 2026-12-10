// Typed wrappers and pure helpers for the built-in model engine commands and events (src-tauri/src/engine.rs, ADR 0024).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type FitVerdict = "gpu" | "split" | "cpu" | "too_big";

export interface FitEstimate {
  file_bytes: number;
  kv_bytes: number;
  overhead_bytes: number;
  need_bytes: number;
  verdict: FitVerdict;
}

export type GpuVendor = "nvidia" | "amd" | "apple" | "other";

export interface GpuInfo {
  name: string;
  vendor: GpuVendor;
  vram_total_bytes: number;
  vram_free_bytes: number;
}

export interface HardwareInfo {
  gpus: GpuInfo[];
  ram_total_bytes: number;
  ram_available_bytes: number;
  cpu_logical_cores: number;
  cpu_physical_cores: number;
  vulkan_loader: boolean;
  summary?: string;
}

export type CatalogTag = "small" | "coder" | "tools" | "vision" | "thinking";

export interface Sampling {
  temp: number;
  top_p: number;
  top_k: number;
  min_p: number;
  presence_penalty: number;
  repeat_penalty: number;
}

export interface CatalogModel {
  id: string;
  name: string;
  repo: string;
  file: string;
  bytes: number;
  sha256: string;
  mmproj: string | null;
  params_b: number;
  moe: boolean;
  ctx: number;
  tags: CatalogTag[];
  sampling: Sampling;
  notes: string;
  fit: FitEstimate;
  verdict: FitVerdict;
  installed: boolean;
}

export type ModelSource = "hf" | "import";

export type DriveKind = "nvme" | "ssd" | "hdd" | "usb" | "network" | "ram" | "unknown";
export type LibraryKind = "internal" | "external" | "network";

export interface DriveBadge {
  type: DriveKind;
  removable: boolean;
  label?: string | null;
}

export interface GgufBrief {
  architecture?: string | null;
  block_count?: number | null;
  context_length?: number | null;
  expert_count: number;
  expert_used_count: number;
}

/** A model in any library (built-in store or another drive). */
export interface LibraryModel {
  id: string;
  /** Relative to the library root. */
  path: string;
  bytes: number;
  sha256: string;
  source: ModelSource;
  repo: string;
  file: string;
  mmproj?: string | null;
  added_ms: number;
  library_id: string;
  library_name: string;
  library_kind: LibraryKind;
  abs_path: string;
  mmproj_abs?: string | null;
  online: boolean;
  read_only: boolean;
  on_drive: DriveBadge;
  extra_files?: string[];
  gguf?: GgufBrief | null;
}

export interface InstalledModel extends LibraryModel {
  fit: FitEstimate;
  verdict: FitVerdict;
  /** This copy is the one being served. */
  running?: boolean;
}

export interface BenchResult {
  seq_read_mbps: number;
  rand_read_mbps: number;
  rand_4k_iops: number;
  method: string;
  bytes_read: number;
  elapsed_ms: number;
  file: string;
  at_ms: number;
  write_mbps?: number | null;
}

export interface DriveInfo {
  kind: DriveKind;
  removable: boolean;
  rotational?: boolean | null;
  transport?: string | null;
  model?: string | null;
  fs_type?: string | null;
  device?: string | null;
  mount_point?: string | null;
  volume_uuid?: string | null;
  volume_label?: string | null;
  read_only_mount: boolean;
  total_bytes: number;
  free_bytes: number;
}

export interface Library {
  id: string;
  name: string;
  path: string;
  kind: LibraryKind;
  read_only: boolean;
  added_ms: number;
  last_seen_ms: number;
  volume_uuid?: string | null;
  volume_label?: string | null;
  volume_path?: string | null;
  volume_source?: string | null;
  fs_type?: string | null;
  drive: DriveKind;
  rotational: boolean;
  removable: boolean;
  preferred_for_new: boolean;
  bench?: BenchResult | null;
}

export interface LibraryView extends Library {
  online: boolean;
  resolved_path?: string | null;
  free_bytes: number;
  total_bytes: number;
  effective_read_only: boolean;
  model_count: number;
  note?: string | null;
  drive_info?: DriveInfo | null;
}

export interface ScanReport {
  library_id: string;
  added: number;
  updated: number;
  unchanged: number;
  removed: number;
  skipped: string[];
}

export interface LibraryAddResult {
  library: LibraryView;
  scan?: ScanReport;
  scan_error?: string;
}

export type TransferMode = "copy" | "move";
export type LoadMode = "mmap" | "no_mmap" | "mlock" | "direct_io";

export interface RunOverrides {
  load_mode?: LoadMode | null;
  /** "auto", "all" or a layer count. */
  gpu_layers?: string | null;
  n_cpu_moe?: number | null;
  cpu_moe?: boolean | null;
}

export type Residency = "vram" | "vram_and_ram" | "ram" | "stream_from_drive";

export interface RunPlan {
  load_mode: LoadMode;
  load_mode_reason: string;
  load_mode_overridden: boolean;
  gpu_layers?: string | null;
  gpu_layers_reason: string;
  n_cpu_moe?: number | null;
  cpu_moe_all: boolean;
  moe_reason: string;
  moe_managed: boolean;
  residency: Residency;
  streaming: boolean;
  args: string[];
  skipped: string[];
  explanation: string;
  read_mbps: number;
  rand_read_mbps: number;
  speed_source: "benchmark" | "typical";
  est_load_secs: number;
  est_first_token_secs?: number | null;
  est_tok_s?: number | null;
  warnings: string[];
}

export interface RunPlanView {
  plan: RunPlan;
  model: LibraryModel;
  runtime_checked: boolean;
  overrides: RunOverrides;
}

export interface ImportCandidate {
  id: string;
  repo: string;
  file: string;
  path: string;
  bytes: number;
  mmproj_path: string | null;
  origin: string;
}

export type RuntimeSource = "explicit" | "sidecar" | "installed";

export interface LocatedRuntime {
  binary: string;
  lib_dir: string | null;
  source: RuntimeSource;
  tag: string | null;
  backend: string | null;
}

export interface RuntimeStatus {
  installed: boolean;
  installing: boolean;
  tag: string;
  backend: string;
  source: RuntimeSource | null;
  binary: string | null;
  located: LocatedRuntime | null;
  log: string[];
}

export type RuntimeInstallMethod = "download" | "build";

export type ServerStatus =
  | { state: "stopped" }
  | { state: "starting"; model: string }
  | { state: "running"; model: string; port: number; base_url: string }
  | { state: "failed"; message: string };

export type RuntimePreference = "auto" | "vulkan" | "cpu" | "cuda";

export interface SamplingOverride {
  temp?: number | null;
  top_p?: number | null;
  top_k?: number | null;
  min_p?: number | null;
  presence_penalty?: number | null;
  repeat_penalty?: number | null;
}

export interface EngineSettings {
  port: number;
  server_path?: string | null;
  ctx?: number | null;
  threads?: number | null;
  auto_start_model?: string | null;
  sampling_overrides: Record<string, SamplingOverride>;
  runtime: RuntimePreference;
  /** Let thinking models reason before answering (off: `--reasoning off`). */
  thinking?: boolean;
  rpc_servers?: string[];
  /** Per-model run-time overrides (load mode, GPU layers, MoE offload). */
  run_overrides?: Record<string, RunOverrides>;
}

export type WeightState = "verified" | "first_seen" | "changed";

/** Integrity record of one model file (crates/mn-engine/src/integrity.rs). */
export interface WeightRecord {
  library_id: string;
  rel: string;
  path: string;
  /** Full SHA-256; empty while only first seen (partial hash). */
  sha256: string;
  bytes: number;
  mtime_ms: number;
  partial: string;
  sealed: boolean;
  state: WeightState;
  recorded_ms: number;
  approved_ms?: number | null;
  problem?: string | null;
}

export interface FullCheckRow {
  rel: string;
  check: { ok: boolean; recorded: string; actual: string };
}

export interface EngineProgress {
  op: string;
  id: string;
  done: number;
  total: number;
  line: string | null;
}

export const engineApi = {
  status: () => invoke<ServerStatus>("engine_status"),
  hardware: () => invoke<HardwareInfo>("engine_hardware"),
  catalog: () => invoke<CatalogModel[]>("engine_catalog"),
  models: () => invoke<InstalledModel[]>("engine_models"),
  pull: (spec: string, includeMmproj = false, library: string | null = null) =>
    invoke<InstalledModel>("engine_pull", { spec, includeMmproj, library }),
  pullCancel: (id: string) => invoke<boolean>("engine_pull_cancel", { id }),
  importScan: () => invoke<ImportCandidate[]>("engine_import_scan"),
  importModel: (candidate: ImportCandidate, includeMmproj = false) =>
    invoke<InstalledModel>("engine_import", { candidate, includeMmproj }),
  deleteModel: (id: string) => invoke<InstalledModel>("engine_delete", { id }),
  runtimeStatus: () => invoke<RuntimeStatus>("engine_runtime_status"),
  runtimeInstall: (method: RuntimeInstallMethod) =>
    invoke<RuntimeStatus>("engine_runtime_install", { method }),
  start: (
    model: string,
    port?: number | null,
    ctx?: number | null,
    library?: string | null,
    overrides?: RunOverrides | null,
  ) =>
    invoke<ServerStatus>("engine_start", {
      model,
      port: port ?? null,
      ctx: ctx ?? null,
      library: library ?? null,
      overrides: overrides ?? null,
    }),
  stop: () => invoke<ServerStatus>("engine_stop"),
  log: (lines?: number) => invoke<string[]>("engine_log", { lines: lines ?? null }),
  settingsGet: () => invoke<EngineSettings>("engine_settings_get"),
  settingsSet: (settings: EngineSettings) =>
    invoke<EngineSettings>("engine_settings_set", { settings }),
  libraries: () => invoke<LibraryView[]>("engine_libraries"),
  libraryAdd: (path: string, name?: string | null, readOnly = false) =>
    invoke<LibraryAddResult>("engine_library_add", { path, name: name ?? null, readOnly }),
  libraryRemove: (id: string) => invoke<Library>("engine_library_remove", { id }),
  libraryUpdate: (
    id: string,
    patch: { name?: string | null; readOnly?: boolean | null; preferredForNew?: boolean | null },
  ) =>
    invoke<Library>("engine_library_update", {
      id,
      name: patch.name ?? null,
      readOnly: patch.readOnly ?? null,
      preferredForNew: patch.preferredForNew ?? null,
    }),
  libraryScan: (id: string) => invoke<ScanReport>("engine_library_scan", { id }),
  libraryBench: (id: string, writeTest = false) =>
    invoke<BenchResult>("engine_library_bench", { id, writeTest }),
  modelTransfer: (from: string, path: string, to: string, mode: TransferMode) =>
    invoke<LibraryModel>("engine_model_transfer", { from, path, to, mode }),
  modelPinFast: (libraryId: string, path: string) =>
    invoke<LibraryModel>("engine_model_pin_fast", { libraryId, path }),
  modelArchive: (libraryId: string, path: string, to?: string | null) =>
    invoke<LibraryModel>("engine_model_archive", { libraryId, path, to: to ?? null }),
  transferCancel: (key?: string | null) =>
    invoke<boolean>("engine_model_transfer_cancel", { key: key ?? null }),
  integrity: (modelId: string, library?: string | null) =>
    invoke<WeightRecord[]>("engine_integrity", { modelId, library: library ?? null }),
  integrityVerify: (modelId: string, library?: string | null) =>
    invoke<FullCheckRow[]>("engine_integrity_verify", { modelId, library: library ?? null }),
  integrityReapprove: (modelId: string, library?: string | null) =>
    invoke<WeightRecord[]>("engine_integrity_reapprove", { modelId, library: library ?? null }),
  runPlan: (model: string, library?: string | null, overrides?: RunOverrides | null) =>
    invoke<RunPlanView>("engine_run_plan", { model, library: library ?? null, overrides: overrides ?? null }),
  runOverridesSet: (model: string, overrides: RunOverrides | null) =>
    invoke<EngineSettings>("engine_run_overrides_set", { model, overrides }),
};

export const onEngineProgress = (cb: (e: EngineProgress) => void): Promise<UnlistenFn> =>
  listen<EngineProgress>("engine:progress", (e) => cb(e.payload));

export const onEngineStatus = (cb: (e: ServerStatus) => void): Promise<UnlistenFn> =>
  listen<ServerStatus>("engine:status", (e) => cb(e.payload));

// ------------------------------------------------------------------ pure helpers

const KIB = 1024;
const MIB = 1024 * 1024;
const GIB = 1024 * 1024 * 1024;

/** Format a byte count into a human-readable size (e.g. "0 B", "37.0 MB", "2.7 GB"). */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes >= GIB) {
    const gb = bytes / GIB;
    return `${gb >= 10 ? gb.toFixed(1) : gb.toFixed(2).replace(/0$/, "")} GB`;
  }
  if (bytes >= MIB) {
    const mb = bytes / MIB;
    return `${mb >= 100 ? mb.toFixed(0) : mb.toFixed(1)} MB`;
  }
  if (bytes >= KIB) {
    return `${(bytes / KIB).toFixed(0)} KB`;
  }
  return `${Math.round(bytes)} B`;
}

export interface FitBadgeInfo {
  verdict: FitVerdict;
  label: string;
  tone: "ok" | "amber" | "dim" | "bad";
  title: string;
}

/** Map a hardware fit verdict to its display badge label, tone class, and tooltip. */
export function fitBadge(verdict: FitVerdict): FitBadgeInfo {
  switch (verdict) {
    case "gpu":
      return {
        verdict,
        label: "GPU",
        tone: "ok",
        title: "Fits completely in free GPU VRAM (with a 512 MiB safety margin)",
      };
    case "split":
      return {
        verdict,
        label: "Split",
        tone: "amber",
        title: "Shared across GPU VRAM and system RAM (or MoE experts on CPU)",
      };
    case "cpu":
      return {
        verdict,
        label: "CPU",
        tone: "dim",
        title: "Runs on CPU in available system RAM",
      };
    case "too_big":
      return {
        verdict,
        label: "Too big",
        tone: "bad",
        title: "Exceeds available VRAM and system RAM",
      };
  }
}

/** One-line hardware summary (e.g. "GTX 1660 · 6 GB VRAM (3.8 free) · 31 GB RAM · 12 cores · Vulkan"). */
export function formatHardwareLine(hw: HardwareInfo | null | undefined): string {
  if (!hw) return "Probing hardware…";
  if (hw.summary && hw.summary.trim()) return hw.summary.trim();
  const parts: string[] = [];
  if (hw.gpus.length > 0) {
    const best = [...hw.gpus].sort(
      (a, b) => b.vram_free_bytes - a.vram_free_bytes || b.vram_total_bytes - a.vram_total_bytes,
    )[0];
    const totalGb = Math.round(best.vram_total_bytes / GIB);
    const freeGb = (best.vram_free_bytes / GIB).toFixed(1);
    parts.push(`${best.name} · ${totalGb} GB VRAM (${freeGb} free)`);
  } else {
    parts.push("No GPU");
  }
  const ramGb = Math.round(hw.ram_total_bytes / GIB);
  parts.push(`${ramGb} GB RAM`);
  parts.push(`${hw.cpu_physical_cores} cores`);
  parts.push(hw.vulkan_loader ? "Vulkan" : "CPU");
  return parts.join(" · ");
}

/** Compute download progress percentage (0–100). */
export function progressPercent(done: number, total: number): number {
  if (!Number.isFinite(done) || !Number.isFinite(total) || total <= 0 || done <= 0) return 0;
  return Math.min(100, Math.max(0, Math.round((done / total) * 100)));
}

/** Build the AI chat model reference (`engine/<model id>`) for a running local model. */
export function engineChatModelRef(modelId: string): string {
  const clean = modelId.trim().replace(/^engine\//, "");
  return `engine/${clean}`;
}

/** Unique key of a model copy (`<library id>:<relative path>`), also the transfer progress id. */
export function modelKey(m: Pick<LibraryModel, "library_id" | "path">): string {
  return `${m.library_id}:${m.path}`;
}

const DRIVE_LABELS: Record<DriveKind, string> = {
  nvme: "NVMe",
  ssd: "SSD",
  hdd: "HDD",
  usb: "USB",
  network: "Network",
  ram: "RAM",
  unknown: "Drive",
};

/** Drive badge text, e.g. "NVMe", "USB · removable", "Network · slow". */
export function driveLabel(kind: DriveKind, removable = false): string {
  const base = DRIVE_LABELS[kind] ?? "Drive";
  if (kind === "network") return `${base} · slow`;
  if (removable && kind !== "usb") return `${base} · removable`;
  return base;
}

/** "1,364 MB/s" style throughput. */
export function formatMbps(mbps: number | null | undefined): string {
  if (!mbps || !Number.isFinite(mbps) || mbps <= 0) return "–";
  return `${Math.round(mbps).toLocaleString()} MB/s`;
}

/** One-line benchmark summary for a library. */
export function benchLine(b: BenchResult | null | undefined): string {
  if (!b) return "not benchmarked";
  const parts: string[] = [];
  if (b.seq_read_mbps > 0) parts.push(`read ${formatMbps(b.seq_read_mbps)}`);
  if (b.rand_read_mbps > 0) parts.push(`random ${formatMbps(b.rand_read_mbps)}`);
  if (b.write_mbps) parts.push(`write ${formatMbps(b.write_mbps)}`);
  return parts.join(" · ") || "not benchmarked";
}

export interface IntegrityStatus {
  state: "unknown" | WeightState;
  label: string;
  title: string;
}

/** One badge for a model's files: a changed file wins, then first-seen, else verified. */
export function integrityStatus(recs: WeightRecord[]): IntegrityStatus {
  if (!recs.length) {
    return { state: "unknown", label: "Not checked", title: "No integrity record yet: it is made at the first load, or press Verify" };
  }
  const changed = recs.filter((r) => r.state === "changed");
  if (changed.length) {
    const why = changed.map((r) => `${r.rel}: ${r.problem ?? "contents differ"}`).join("\n");
    return { state: "changed", label: "Changed", title: `Refused at load until re-approved\n${why}` };
  }
  if (recs.some((r) => r.state === "first_seen")) {
    return { state: "first_seen", label: "First seen", title: "Recorded at first load with a partial hash only; Verify hashes it in full" };
  }
  return { state: "verified", label: "Verified", title: `${recs.length} file${recs.length === 1 ? "" : "s"} match their SHA-256 record` };
}

/** Load mode label for the run options panel. */
export function loadModeLabel(m: LoadMode): string {
  switch (m) {
    case "mmap":
      return "mmap (stream from drive)";
    case "no_mmap":
      return "no-mmap (read fully first)";
    case "mlock":
      return "mmap + mlock (keep in RAM)";
    case "direct_io":
      return "direct I/O";
  }
}
