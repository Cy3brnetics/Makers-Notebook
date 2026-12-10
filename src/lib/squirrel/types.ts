// Shapes returned by the Squirrel hub (crates/mn-squirrel, `squirrel_call`).

export type HostState = "disconnected" | "connecting" | "connected" | "error" | "unknown_host";

export interface HostStatus {
  state: HostState;
  engine?: "docker" | "podman";
  version?: string;
  api_version?: string;
  transport?: string;
  endpoint?: string;
  note?: string | null;
  message?: string;
  fingerprint?: string;
}

export interface HostView {
  id: string;
  name: string;
  kind: "local" | "ssh";
  address?: string;
  read_only: boolean;
  allow_file_writes: boolean;
  socket_path?: string | null;
  transport_pref?: string;
  remote_cli?: string;
  status: HostStatus;
}

export interface ConnectResult {
  status: "connected" | "unknown_host" | "error";
  fingerprint?: string;
  message?: string;
}

export interface PortRow {
  ip: string;
  private_port: number;
  public_port: number | null;
  proto: string;
}

export interface MountRow {
  kind: string;
  name: string | null;
  source: string;
  destination: string;
  rw: boolean;
}

export interface ContainerRow {
  id: string;
  short_id: string;
  name: string;
  image: string;
  image_id: string;
  command: string;
  state: string;
  status: string;
  health: string | null;
  created: number;
  started_at: number | null;
  finished_at: number | null;
  uptime_s: number | null;
  exit_code: number | null;
  oom_killed: boolean;
  restart_policy: string;
  restart_count: number;
  ports: PortRow[];
  mounts: MountRow[];
  networks: string[];
  labels: Record<string, string>;
  compose_project: string | null;
  compose_service: string | null;
  compose_files: string[];
  compose_working_dir: string | null;
  tty: boolean;
}

export interface EnvVar {
  key: string;
  value: string;
  secret: boolean;
  masked: boolean;
}

export interface LogLine {
  stream: "stdout" | "stderr" | "stdin";
  ts?: string | null;
  ts_ms?: number | null;
  text: string;
  truncated?: boolean;
  container?: string;
}

export interface StatsSample {
  id: string;
  name: string;
  ts_ms: number;
  cpu_percent: number;
  mem_used: number;
  mem_limit: number;
  mem_percent: number;
  net_rx: number;
  net_tx: number;
  blk_read: number;
  blk_write: number;
  pids: number;
}

export interface StackRow {
  project: string;
  config_files: string[];
  working_dir: string | null;
  services: string[];
  containers: string[];
  container_names: string[];
  running: number;
  total: number;
  status: "running" | "partial" | "stopped";
}

export interface ImageRow {
  id: string;
  short_id: string;
  tags: string[];
  digests: string[];
  size: number;
  created: number;
  dangling: boolean;
  used_by: string[];
  labels: Record<string, string>;
}

export interface UpdateStatus {
  image_id: string;
  reference: string;
  remote_digest: string | null;
  status: "up_to_date" | "update_available" | "local_only" | "unknown" | "error";
  message: string;
}

export interface VolumeRow {
  name: string;
  driver: string;
  mountpoint: string;
  created: number | null;
  labels: Record<string, string>;
  scope: string;
  size: number | null;
  ref_count: number | null;
  users: string[];
  compose_project: string | null;
  anonymous: boolean;
}

export interface NetworkRow {
  id: string;
  short_id: string;
  name: string;
  driver: string;
  scope: string;
  internal: boolean;
  created: number | null;
  labels: Record<string, string>;
  subnets: string[];
  users: string[];
  builtin: boolean;
  compose_project: string | null;
}

export interface EngineEvent {
  time: number | null;
  type: string;
  action: string;
  id: string;
  name: string;
  attributes: Record<string, string>;
}

export interface CleanupItem {
  kind: "image" | "container" | "network" | "build_cache";
  id: string;
  name: string;
  size: number | null;
  reason: string;
}

export interface CleanupPlan {
  plan_id: string;
  older_than_days: number;
  items: CleanupItem[];
  total_bytes: number;
}

export interface CleanupOutcome {
  removed: { id: string; kind: string; name: string }[];
  skipped: { id: string; reason: string }[];
  failed: { id: string; error: string }[];
}

export interface Finding {
  container: string;
  container_id: string;
  check: string;
  severity: "high" | "medium" | "low";
  message: string;
  fix: string;
}

export interface ChecksReport {
  findings: Finding[];
  scanner: { available: { name: string; path: string }[]; hint: string };
}

export interface WatchRule {
  id: string;
  host: string;
  target: string;
  kinds: string[];
  restart_once_if_unhealthy: boolean;
}

export interface Alert {
  host: string;
  container: string;
  container_id: string;
  kind: "exit" | "unhealthy" | "restart_loop" | "oom" | "rule";
  severity: "info" | "warning" | "critical";
  message: string;
  ts: number;
}

export interface AuditEntry {
  ts: number;
  host: string;
  action: string;
  target: string;
  result: "ok" | "failed" | "refused";
  detail?: string;
}

export interface ConfirmToken {
  token: string;
  expires_in_s: number;
  summary: string;
  requires_typing: boolean;
}

export interface SystemInfo {
  name: string;
  server_version: string;
  os: string;
  kernel: string;
  arch: string;
  cpus: number;
  mem_total: number;
  containers: number;
  containers_running: number;
  containers_paused: number;
  containers_stopped: number;
  images: number;
  storage_driver: string;
  cgroup_version: string;
  root_dir: string;
  warnings: string[] | null;
  engine: string;
  api_version: string;
  transport: string;
  endpoint: string;
}

export interface DiskUsage {
  images_bytes: number;
  images: number;
  containers_bytes: number;
  containers: number;
  volumes_bytes: number;
  volumes: number;
  build_cache_bytes: number;
  build_cache: number;
}

export interface TemplateInfo {
  id: string;
  name: string;
  summary: string;
  runtime_image: string;
  notes: string[];
}

export interface StreamRef {
  stream: number;
}
