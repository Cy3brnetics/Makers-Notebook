// Typed wrappers around the Tauri commands in src-tauri/src/lib.rs.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Toolchain = "none" | "arduino-cli" | "platformio" | "cmake" | "make" | "cargo" | "custom_script" | "unsupported";

export interface ProjectConfig {
  schema_version: number;
  project_name: string;
  version: string;
  description?: string;
  tags?: string[];
  virtual_desktop: number;
  build: { enabled: boolean; toolchain: Toolchain; fqbn?: string | null; sketch: string; [k: string]: unknown };
  serial: { port?: string | null; baud: number; line_ending: "lf" | "crlf"; auto_handoff: boolean; [k: string]: unknown };
  /** Named verification commands (Checks column). Absent when the project has none. */
  checks?: ProjectCheck[];
  [k: string]: unknown;
}

/** One named check in `.maker/config.json` (`mn_config::Check`). */
export interface ProjectCheck {
  /** Letters, digits, `-`, `_`, `.`; unique in the project. */
  id: string;
  /** Shown in the UI; the id when absent. */
  label?: string;
  /** Command line, run through the shell. */
  command: string;
  /** Working directory relative to the project (the root when absent). */
  cwd?: string | null;
  /** Regex with named groups file, line, col, severity, message; replaces the built-in parsers. */
  error_regex?: string | null;
  /** Seconds before the run is stopped (600 when absent). */
  timeout_secs?: number | null;
}

export interface ProjectView {
  root: string;
  name: string;
  build_actions: boolean;
  loaded: {
    config: ProjectConfig;
    sources: { primary: string | null; local: string | null };
    migrated_from: number | null;
  };
}

export interface AppInfo {
  version: string;
  milestone: string;
  arduino_cli: string | null;
  ai: string;
}

export interface DirEntry {
  name: string;
  path: string;
  is_dir: boolean;
}

export interface Finding {
  threat: string;
  codepoint: string;
  offset_utf16: number;
  line: number;
  column: number;
}

export interface FileView {
  path: string;
  kind: string;
  mime: string;
  size: number;
  encoding: string;
  encoding_label: string;
  line_ending: "lf" | "crlf" | "cr" | "mixed" | "none";
  text: string | null;
  findings: Finding[];
  entropy: number | null;
}

export type Change = "new" | "modified" | "deleted" | "renamed" | "type_change" | "conflicted";

export interface RepoStatus {
  root: string;
  branch: string | null;
  head: string | null;
  upstream: string | null;
  ahead: number;
  behind: number;
  files: { path: string; staged: Change | null; unstaged: Change | null }[];
}

export interface SearchHit {
  path: string;
  snippet: string;
  rank: number;
}

export type SearchResponse = { status: "indexing" } | { status: "ready"; hits: SearchHit[] };

export interface PortInfo {
  name: string;
  kind: string;
  vid: number | null;
  pid: number | null;
  manufacturer: string | null;
  product: string | null;
  serial_number: string | null;
}

export interface PlotValue {
  label: string | null;
  value: number;
}

export type SerialEvent =
  | { type: "line"; text: string; plot: PlotValue[]; t?: number }
  | { type: "disconnected"; reason: string };

export interface Diagnostic {
  severity: "error" | "warning" | "note";
  message: string;
  file: string | null;
  line: number | null;
  column: number | null;
}

export interface BuildResult {
  success: boolean;
  error: string | null;
  stdout: string;
  stderr: string;
  build_path: string | null;
  sizes: { name: string; size: number; max_size: number }[];
  diagnostics: Diagnostic[];
}

export interface DetectedPort {
  address: string;
  label: string;
  protocol: string;
  boards: { name: string; fqbn: string }[];
}

export interface BusEvent {
  event_id: string;
  topic: string;
  timestamp_us: number;
  source: string;
  payload: Record<string, unknown>;
}

export interface KanbanCard {
  line: number;
  span: number;
  text: string;
  title: string;
  checked: boolean | null;
  meta: { tags: string[]; due: string | null; priority: number | null };
  subtasks: [number, number];
}
export interface KanbanColumn {
  line: number;
  title: string;
  cards: KanbanCard[];
  end: number;
}
export interface KanbanBoard {
  title: string | null;
  columns: KanbanColumn[];
}
export type KanbanOp =
  | { op: "move_card"; from_col: number; from_index: number; to_col: number; to_index: number }
  | { op: "add_card"; col: number; text: string }
  | { op: "edit_card"; col: number; index: number; text: string }
  | { op: "delete_card"; col: number; index: number }
  | { op: "add_column"; title: string }
  | { op: "rename_column"; col: number; title: string }
  | { op: "move_column"; from: number; to: number }
  | { op: "toggle"; line: number; checked: boolean };

export interface Task {
  file: string;
  line: number;
  text: string;
  done: boolean;
  depth: number;
  meta: { tags: string[]; due: string | null; priority: number | null };
}

// ---- Phase 2: workbench, file tools, calendar, mindmap
export type Transform =
  | { op: "trim_trailing" | "collapse_blank_lines" | "strip_ansi" | "strip_invisible" | "unique_lines" | "reverse_lines" | "remove_empty_lines" }
  | { op: "base64_encode" | "base64_decode" | "hex_encode" | "hex_decode" | "url_encode" | "url_decode" }
  | { op: "tabs_to_spaces" | "spaces_to_tabs"; width: number }
  | { op: "sort_lines"; reverse: boolean; case_insensitive: boolean; numeric: boolean }
  | { op: "case"; case: "upper" | "lower" | "title" | "sentence" | "snake" | "kebab" | "camel" | "pascal" | "constant" }
  | { op: "byte_swap"; width: number };
export interface Hashes { md5: string; sha256: string; crc32: string; blake3: string }
export interface Radix { decimal: string; hex: string; octal: string; binary: string; signed8: number; signed16: number; signed32: number }
export interface RegexMatch { line: number; start: number; end: number; text: string; groups: (string | null)[] }
export type Formatter = "clang_format" | "rustfmt" | "ruff" | "shfmt";
export interface ArchiveEntry { path: string; size: number; compressed: number | null; is_dir: boolean }
export interface HexRow { offset: number; hex: string; ascii: string }
export interface HexPage { file_size: number; offset: number; rows: HexRow[] }
export interface EntryPreview { size: number; kind: string; text: string | null; hex: HexRow[]; entropy: number }
export type TypeView = Record<string, number | string | null>;
export interface DiffEdit { kind: "insert" | "delete" | "replace"; a_offset: number; a_len: number; b_offset: number; b_len: number }
export interface BinaryDiff { size_a: number; size_b: number; ranges: { offset: number; len: number }[]; differing_bytes: number; truncated: boolean; edits: DiffEdit[] | null }
export interface GridPage { columns: string[]; rows: string[][]; offset: number; total_rows: number }
export interface OutlineNode { line: number | null; text: string; kind: string; checked: boolean | null; children: OutlineNode[] }
export type OutlineOp =
  | { op: "rename"; line: number; text: string }
  | { op: "add_child"; parent: number | null; text: string }
  | { op: "delete"; line: number }
  | { op: "move"; line: number; parent: number | null; index: number }
  | { op: "toggle"; line: number; checked: boolean };
export interface CalEntry {
  date: string;
  /** Start of a span (`start:` chip); `date` is the end. */
  start?: string | null;
  title: string;
  done: boolean;
  priority: number | null;
  source: { type: "task"; file: string; line: number } | { type: "maintenance"; id: string } | { type: "imported"; uid: string; event?: boolean };
}
export interface MaintDue { id: string; name: string; due: string; status: "ok" | "due_soon" | "overdue"; days_left: number }
export interface CalendarMonth {
  today: string;
  weeks: string[][];
  entries: CalEntry[];
  overdue: CalEntry[];
  maintenance: MaintDue[];
  agenda: { date: string; entries: CalEntry[] }[];
  /** What calendar-import.ics contained that couldn't be read faithfully. */
  import_warnings?: string[];
}

// ---- Phase 3: templates
export interface TemplateInfo { id: string; title: string; description: string; builtin: boolean }
export interface TemplateField { name: string; label: string; default: unknown; choices: unknown[] | null }
export interface AiCall { prompt: string; model: string | null; estimated_input_tokens: number; provider: string; skipped: boolean }
export interface Rendered { output: string; fields: TemplateField[]; files_read: string[]; ai_calls: AiCall[]; estimated_tokens: number }
export type RenderResult = { Ok: Rendered } | { Err: { message: string; line: number | null } };

// ---- Phase 6: version control
export type VcsEngine = "git" | "jj" | "fossil" | "mercurial" | "sapling";
export interface VcsRoute { path: string; engine: VcsEngine }
export interface VcsRoutes {
  routes: (VcsRoute & { exists: boolean })[];
  configured: boolean;
  tools: Record<VcsEngine, boolean>;
}
export type ChangeKind = "added" | "modified" | "deleted" | "renamed" | "untracked" | "conflicted";
export interface VcsChange { path: string; kind: ChangeKind; staged: boolean }
export interface RouteChanges { route: VcsRoute; changes: VcsChange[]; error: string | null }
export interface VcsCommit { id: string; short: string; parents: string[]; author: string; time: number; summary: string; refs: string[]; head: boolean }
export interface FileHistory { route: string; engine: VcsEngine; commits: VcsCommit[] }
/** `data` is base64 file bytes; `exists` is false when the file is absent at that revision. */
export interface FileAt { route: string; engine: VcsEngine; exists: boolean; data: string | null }
export interface MeshDiffSummary {
  old: MeshStats;
  new: MeshStats;
  d_triangles: number;
  d_volume: number;
  d_area: number;
  d_size: [number, number, number];
  d_min: [number, number, number];
  d_max: [number, number, number];
  removed_triangles: number;
  added_triangles: number;
  identical: boolean;
  epsilon: number;
}
/** Triangle soups are base64 little-endian f32 (decode with `decodeF32`); `old`/`new` are empty for `meshDiffPositions`. */
export interface KicadChange { status: "added" | "removed" | "modified"; kind: string; key: string; detail: string; x: number; y: number }
export interface KicadSummary { kind: "pcb" | "sch"; identical: boolean; stats: Record<string, { added: number; removed: number; changed: number }>; changes: KicadChange[]; truncated: boolean }
export interface KicadPart { reference: string; value: string; lib: string; footprint: string; bbox: [number, number, number, number]; nets: string[] }
export interface KicadCopper { net: string; pts: [number, number][]; w: number }
export interface KicadBomLine { references: string[]; qty: number; value: string; footprint: string; manufacturer: string; mpn: string; datasheet: string; dnp: boolean }
export interface KicadReply { sheets?: {id: string; name: string; path: string | null; error: string | null}[]; kind: "pcb" | "sch"; svg: string; bounds: [number, number, number, number]; layers: string[]; summary: KicadSummary | null; parts: KicadPart[]; copper: KicadCopper[] }
export interface MeshDiffReply { summary: MeshDiffSummary; old: string; new: string; removed: string; added: string }
export interface GraphRow { lane: number; edges: { from_lane: number; to_lane: number }[]; width: number }
export interface DiffLine { kind: "context" | "add" | "remove"; old: number | null; new: number | null; text: string }
export interface FileDiff { path: string; old_path: string | null; binary: boolean; added: number; removed: number; hunks: { header: string; lines: DiffLine[] }[] }
export type CommitScope = { type: "staged" } | { type: "all" } | { type: "paths"; paths: string[] };
export interface RepoInfo {
  engine: VcsEngine;
  branches: { name: string; current: boolean; target: string | null }[];
  stashes: { index: number; message: string }[];
  operations: { id: string; description: string }[];
}
export type RepoOp =
  | { op: "create_branch" | "switch_branch"; name: string }
  | { op: "stash_push"; message: string }
  | { op: "stash_pop"; index: number }
  | { op: "undo" | "redo" };
export type RouteResult = { status: "committed"; id: string } | { status: "skipped" } | { status: "failed"; error: string };

// ---- Phase 6: remote lab
export interface KeyInfo { id: string; name: string; algorithm: string; public: string; fingerprint: string; created: number }
export interface HostProfile { id: string; name: string; host: string; port: number; user: string }
export type ConnectResult = { status: "connected"; session: number } | { status: "unknown_host"; fingerprint: string };
export interface RemoteEntry { name: string; path: string; is_dir: boolean; is_symlink: boolean; size: number; mtime: number | null; mode: number | null }
export type TransferEvent =
  | { state: "progress"; index: number; done: number; total: number }
  | { state: "done"; index: number; bytes: number; resumed_from: number; dest: string }
  | { state: "skipped"; index: number; reason: string }
  | { state: "failed"; index: number; error: string };

// ---- Phase 7: CAD
export type CadValue = boolean | number | string | number[];
export interface CadParam {
  name: string;
  default: CadValue;
  description: string;
  group: string;
  line: number;
  widget:
    | { type: "slider"; min: number; max: number; step: number }
    | { type: "dropdown"; choices: { value: CadValue; label: string }[] }
    | { type: "checkbox" }
    | { type: "number"; step: number | null }
    | { type: "text"; max_length: number | null }
    | { type: "vector"; min: number | null; max: number | null; step: number | null };
}
export interface CadBed { x: number; y: number; z: number; origin_center: boolean }
export interface CadInfo {
  libraries: { id: string; name: string; dir: string; url: string; about: string; installed: boolean; location: string | null }[];
  library_dirs: string[];
  managed_dir: string;
  native: { path: string; version: string } | null;
  bed: CadBed;
}
export interface MeshStats { triangles: number; min: [number, number, number]; max: [number, number, number]; size: [number, number, number]; volume: number; area: number }
export interface MeshReply { stats: MeshStats; positions: string; bed: CadBed; issues: string[] }
export interface GcodeReply {
  layers: { speed: string; flow: string; retractions: string; z: number; extrude_mm: number; e_off: number; e_len: number; t_off: number; t_len: number }[];
  extrude: string;
  travel: string;
  min: [number, number, number];
  max: [number, number, number];
  filament_mm: number;
  estimated_s: number;
  metadata: Record<string, string>;
  moves: number;
  warnings: string[];
  issues: string[];
  bed: CadBed;
}

// ---- Phase 1: local history and snapshots
export interface HistoryVersion { index: number; ts: number; size: number }
export interface SnapshotInfo { file: string; path: string; created_ms: number; label: string; bytes: number }

export interface WorkspaceLayout {
  version: 1;
  columns: { kind: string; path?: string; mode?: string; below?: { kind: string; path?: string }; split?: number; width?: number }[];
  focused: number;
}

export const inTauri = (): boolean => typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export interface ScopeStatus {
  configured: boolean;
  unlocked: boolean;
}
export interface SecureStatus {
  notes: ScopeStatus;
  vault: ScopeStatus;
  idle_minutes: number;
}

export const api = {
  secureStatus: () => invoke<SecureStatus>("secure_status"),
  /** Returns the recovery key; show it once. */
  secureSetup: (scope: "notes" | "vault", passphrase: string) => invoke<string>("secure_setup", { scope, passphrase }),
  secureUnlock: (scope: "notes" | "vault", secret: string, recovery: boolean) => invoke<void>("secure_unlock", { scope, secret, recovery }),
  secureLock: (scope: "notes" | "vault") => invoke<void>("secure_lock", { scope }),
  securePanic: () => invoke<void>("secure_panic"),
  secureTouch: () => invoke<void>("secure_touch").catch(() => undefined),
  secureSetIdle: (minutes: number) => invoke<void>("secure_set_idle", { minutes }),
  secureChangePassphrase: (scope: "notes" | "vault", old: string, next: string) =>
    invoke<void>("secure_change_passphrase", { scope, old, new: next }),
  vaultPurge: (days: number) => invoke<number>("vault_purge", { days }),
  noteEncrypt: (path: string, text: string) => invoke<void>("note_encrypt", { path, text }),
  noteOpen: (path: string) => invoke<string>("note_open", { path }),
  noteSave: (path: string, text: string) => invoke<void>("note_save", { path, text }),
  noteDecrypt: (path: string) => invoke<void>("note_decrypt", { path }),
  appInfo: () => invoke<AppInfo>("app_info"),
  openProject: (path: string) => invoke<ProjectView>("open_project", { path }),
  closeProject: () => invoke<void>("close_project"),
  saveConfig: (config: ProjectConfig) => invoke<ProjectView>("save_config", { config }),
  saveLocalConfig: (patch: Record<string, unknown>) => invoke<ProjectView>("save_local_config", { patch }),
  listDir: (path: string) => invoke<DirEntry[]>("list_dir", { path }),
  writeBytes: (path: string, base64: string) => invoke<void>("write_bytes", { path, data: base64 }),
  readBytes: (path: string) => invoke<ArrayBuffer>("read_bytes", { path }),
  readFile: (path: string, encoding?: string) => invoke<FileView>("read_file", { path, encoding: encoding ?? null }),
  writeFile: (path: string, text: string, encoding: string, lineEnding: string) =>
    invoke<void>("write_file", { path, text, encoding, lineEnding }),
  createFile: (path: string) => invoke<void>("create_file", { path }),
  createDir: (path: string) => invoke<void>("create_dir", { path }),
  renamePath: (from: string, to: string) => invoke<void>("rename_path", { from, to }),
  duplicatePath: (path: string) => invoke<string>("duplicate_path", { path }),
  trashPath: (path: string) => invoke<string>("trash_path", { path }),
  restoreTrash: (entry: string) => invoke<string>("restore_trash", { entry }),
  revealPath: (path: string) => invoke<void>("reveal_path", { path }),
  absolutePath: (path: string) => invoke<string>("absolute_path", { path }),
  emitUiEvent: (topic: "on_column_focus" | "on_file_close" | "on_file_edit" | "on_desktop_switch" | "on_cad_recompile", payload: Record<string, unknown>) =>
    invoke<void>("emit_ui_event", { topic, payload }).catch(() => undefined),
  mdKanban: (text: string) => invoke<KanbanBoard>("md_kanban", { text }),
  mdKanbanEdit: (text: string, op: KanbanOp) => invoke<string>("md_kanban_edit", { text, op }),
  projectTasks: () => invoke<Task[]>("project_tasks"),
  exportIcs: () => invoke<string>("export_ics"),
  search: (query: string) => invoke<SearchResponse>("search", { query }),
  reindex: () => invoke<{ indexed: number; skipped: number }>("reindex"),
  gitStatus: () => invoke<RepoStatus | null>("git_status"),
  serialPorts: () => invoke<PortInfo[]>("serial_ports"),
  serialOpen: (port: string, baud: number) => invoke<void>("serial_open", { port, baud }),
  serialClose: () => invoke<void>("serial_close"),
  serialWrite: (data: string) => invoke<void>("serial_write", { data }),
  serialReset: () => invoke<void>("serial_reset"),
  serialLines: (dtr: boolean | null, rts: boolean | null) => invoke<void>("serial_lines", { dtr, rts }),
  serialAutoBaud: (port: string) => invoke<{ baud: number | null; tries: { baud: number; bytes: number; score: number }[] }>("serial_auto_baud", { port }),
  serialStatus: () => invoke<{ port: string; baud: number } | null>("serial_status"),
  serialLogStart: () => invoke<string>("serial_log_start"),
  serialLogStop: () => invoke<void>("serial_log_stop"),
  arduinoBoards: () => invoke<DetectedPort[]>("arduino_boards"),
  arduinoCompile: () => invoke<BuildResult>("arduino_compile"),
  arduinoUpload: (port: string) => invoke<BuildResult>("arduino_upload", { port }),
  mdOutline: (text: string) => invoke<OutlineNode>("md_outline", { text }),
  mdOutlineEdit: (text: string, op: OutlineOp) => invoke<string>("md_outline_edit", { text, op }),
  wbApply: (text: string, transform: Transform) => invoke<string>("wb_apply", { text, transform }),
  wbHashes: (text: string) => invoke<Hashes>("wb_hashes", { text }),
  wbRadix: (input: string, base: number) => invoke<Radix>("wb_radix", { input, base }),
  wbRegex: (text: string, pattern: string) => invoke<RegexMatch[]>("wb_regex", { text, pattern }),
  wbRegexReplace: (text: string, pattern: string, replacement: string) =>
    invoke<string>("wb_regex_replace", { text, pattern, replacement }),
  wbFormat: (text: string, formatter: Formatter, hint: string) => invoke<string>("wb_format", { text, formatter, hint }),
  wbFormatters: () => invoke<Record<Formatter, boolean>>("wb_formatters"),
  ftArchiveList: (path: string) => invoke<{ kind: string; entries: ArchiveEntry[] }>("ft_archive_list", { path }),
  ftArchivePreview: (path: string, entry: string) => invoke<EntryPreview>("ft_archive_preview", { path, entry }),
  ftHex: (path: string, offset: number, rows: number) => invoke<HexPage>("ft_hex", { path, offset, rows }),
  ftInspect: (path: string, offset: number) => invoke<TypeView>("ft_inspect", { path, offset }),
  ftEntropy: (path: string) => invoke<number[]>("ft_entropy", { path }),
  ftDiff: (a: string, b: string) => invoke<BinaryDiff>("ft_diff", { a, b }),
  ftGrid: (path: string, offset: number, limit: number) => invoke<GridPage>("ft_grid", { path, offset, limit }),
  calendarMonth: (year: number, month: number) => invoke<CalendarMonth>("calendar_month", { year, month }),
  maintenanceDone: (id: string) => invoke<void>("maintenance_done", { id }),
  tplList: () => invoke<TemplateInfo[]>("tpl_list"),
  tplSource: (id: string) => invoke<string>("tpl_source", { id }),
  vcsRoutes: () => invoke<VcsRoutes>("vcs_routes"),
  vcsSetRoutes: (routes: VcsRoute[]) => invoke<void>("vcs_set_routes", { routes }),
  vcsChanges: () => invoke<RouteChanges[]>("vcs_changes"),
  vcsSmartlog: (route: string, limit: number) => invoke<{ commits: VcsCommit[]; graph: GraphRow[] }>("vcs_smartlog", { route, limit }),
  vcsLog: (route: string, limit: number) => invoke<{ commits: VcsCommit[]; graph: GraphRow[] }>("vcs_log", { route, limit }),
  /** Recent revisions that changed a project file (engine chosen by path routing). */
  vcsFileHistory: (path: string, limit: number) => invoke<FileHistory>("vcs_file_history", { path, limit }),
  /** File bytes at a revision; `rev` null = the commit the working copy is based on (HEAD / @- / current). */
  vcsFileAt: (path: string, rev: string | null) => invoke<FileAt>("vcs_file_at", { path, rev }),
  meshDiffRev: (path: string, rev: string | null) => invoke<MeshDiffReply>("mesh_diff_rev", { path, rev }),
  kicadRender: (path: string, layers: string[] | null, branch: string[] = []) => invoke<KicadReply>("kicad_render", { path, layers, branch }),
  kicadDiffRev: (path: string, rev: string | null, layers: string[] | null, branch: string[] = []) => invoke<KicadReply>("kicad_diff_rev", { path, rev, layers, branch }),
  kicadBom: (path: string, save: string | null, branch: string[] = []) => invoke<{ lines: KicadBomLine[]; saved: string | null }>("kicad_bom", { path, save, branch }),
  meshDiffPositions: (old: string, nu: string) => invoke<MeshDiffReply>("mesh_diff_positions", { old, new: nu }),
  vcsDiff: (route: string, path: string | null, staged: boolean) => invoke<FileDiff[]>("vcs_diff", { route, path, staged }),
  vcsStage: (route: string, paths: string[], unstage: boolean) => invoke<void>("vcs_stage", { route, paths, unstage }),
  vcsCommit: (route: string, message: string, scope: CommitScope) => invoke<string>("vcs_commit", { route, message, scope }),
  vcsCommitAll: (message: string) => invoke<{ route: VcsRoute; result: RouteResult }[]>("vcs_commit_all", { message }),
  vcsBranches: (route: string) => invoke<RepoInfo>("vcs_branches", { route }),
  vcsOp: (route: string, op: RepoOp) => invoke<void>("vcs_op", { route, op }),
  vcsInit: (engine: VcsEngine) => invoke<void>("vcs_init", { engine }),
  vaultStatus: () => invoke<{ exists: boolean; unlocked: boolean }>("vault_status"),
  vaultOpen: (passphrase: string, create: boolean) => invoke<void>("vault_open", { passphrase, create }),
  vaultLock: () => invoke<void>("vault_lock"),
  vaultKeys: () => invoke<{ keys: KeyInfo[]; associations: Record<string, string> }>("vault_keys"),
  vaultGenerate: (kind: { type: "ed25519" } | { type: "rsa"; bits: number }, name: string) => invoke<KeyInfo>("vault_generate", { kind, name }),
  vaultImport: (name: string, text: string, passphrase: string | null) => invoke<KeyInfo>("vault_import", { name, text, passphrase }),
  vaultRemove: (id: string) => invoke<void>("vault_remove", { id }),
  vaultAssociate: (target: string, keyId: string | null) => invoke<void>("vault_associate", { target, keyId }),
  /** Private key as passphrase-encrypted OpenSSH text; `save` also opens a save dialog (saved = null if cancelled). */
  vaultExportPrivate: (id: string, passphrase: string, save: boolean) =>
    invoke<{ text: string; saved: string | null }>("vault_export_private", { id, passphrase, save }),
  hostsList: () => invoke<HostProfile[]>("hosts_list"),
  hostsSave: (profile: HostProfile) => invoke<HostProfile>("hosts_save", { profile }),
  hostsRemove: (id: string) => invoke<void>("hosts_remove", { id }),
  remoteConnect: (hostId: string, password: string | null, acceptFingerprint: string | null) =>
    invoke<ConnectResult>("remote_connect", { hostId, password, acceptFingerprint }),
  remoteDisconnect: (session: number) => invoke<void>("remote_disconnect", { session }),
  remoteExec: (session: number, command: string) => invoke<{ stdout: string; stderr: string; code: number | null }>("remote_exec", { session, command }),
  shellOpen: (session: number, cols: number, rows: number) => invoke<number>("shell_open", { session, cols, rows }),
  shellWrite: (shellId: number, data: string) => invoke<void>("shell_write", { shellId, data }),
  shellResize: (shellId: number, cols: number, rows: number) => invoke<void>("shell_resize", { shellId, cols, rows }),
  shellClose: (shellId: number) => invoke<void>("shell_close", { shellId }),
  sftpList: (session: number, path: string | null) => invoke<{ path: string; entries: RemoteEntry[] }>("sftp_list", { session, path }),
  sftpRead: (session: number, path: string) => invoke<string>("sftp_read", { session, path }),
  sftpWrite: (session: number, path: string, text: string) => invoke<void>("sftp_write", { session, path, text }),
  sftpOp: (session: number, op: { op: "mkdir" | "remove"; path: string } | { op: "rename"; from: string; to: string }) =>
    invoke<void>("sftp_op", { session, op }),
  transferRun: (
    session: number,
    jobs: ({ dir: "upload"; local: string; remote: string } | { dir: "download"; remote: string; local: string })[],
    conflict: "overwrite" | "skip" | "resume" | "rename",
  ) => invoke<number>("transfer_run", { session, jobs, conflict }),
  forwardStart: (session: number, localPort: number, remoteHost: string, remotePort: number) =>
    invoke<{ id: number; local_port: number }>("forward_start", { session, localPort, remoteHost, remotePort }),
  forwardStop: (id: number) => invoke<void>("forward_stop", { id }),
  remoteCopyId: (session: number, keyId: string) => invoke<boolean>("remote_copy_id", { session, keyId }),
  cadInfo: () => invoke<CadInfo>("cad_info"),
  cadLibraryInstall: (id: string) => invoke<string>("cad_library_install", { id }),
  cadLibraryVendor: (id: string) => invoke<string>("cad_library_vendor", { id }),
  cadLibraryExport: (dest: string) => invoke<string>("cad_library_export", { dest }),
  cadLibraryImport: (src: string) => invoke<string>("cad_library_import", { src }),
  cadParams: (source: string) => invoke<CadParam[]>("cad_params", { source }),
  cadDefines: (source: string, values: Record<string, unknown>) => invoke<string[]>("cad_defines", { source, values }),
  cadSymbols: (path: string, source: string | null) =>
    invoke<import("./scad").ScadIndex>("cad_symbols", { path, source }),
  cadBundle: (path: string, source: string | null, historical = false, rev: string | null = null) =>
    invoke<{ main: string; files: { path: string; data: string }[]; unresolved: string[]; total_bytes: number }>("cad_bundle", { path, source, historical, rev }),
  cadMesh: (stl: string) => invoke<MeshReply>("cad_mesh", { stl }),
  meshFile: (path: string) => invoke<MeshReply>("mesh_file", { path }),
  stepRead: (path: string) => invoke<ArrayBuffer>("step_read", { path }),
  meshFromPositions: (positions: string) => invoke<MeshReply>("mesh_from_positions", { positions }),
  cadExport: (out: string, positions: string, metadata: [string, string][]) => invoke<number>("cad_export", { out, positions, metadata }),
  cadRenderNative: (path: string, defines: string[]) => invoke<{ ok: boolean; ms: number; log: string; stl: string | null }>("cad_render_native", { path, defines }),
  gcodeLoad: (path: string) => invoke<GcodeReply>("gcode_load", { path }),
  mdBacklinks: (path: string) => invoke<{ file: string; line: number; text: string }[]>("md_backlinks", { path }),
  mdResolve: (target: string) => invoke<string | null>("md_resolve", { target }),
  projectCreate: (parent: string, name: string, template: string, git: boolean) => invoke<string>("project_create", { parent, name, template, git }),
  workspaceLoad: () => invoke<WorkspaceLayout | null>("workspace_load"),
  workspaceSave: (layout: WorkspaceLayout) => invoke<void>("workspace_save", { layout }),
  historyVersions: (path: string) => invoke<HistoryVersion[]>("history_versions", { path }),
  historyGet: (path: string, index: number) => invoke<string>("history_get", { path, index }),
  historyDiff: (path: string, index: number) => invoke<FileDiff[]>("history_diff", { path, index }),
  snapshotCreate: (label: string) => invoke<{ snapshot: SnapshotInfo; files: number; source_bytes: number }>("snapshot_create", { label }),
  snapshotList: () => invoke<{ dir: string; snapshots: SnapshotInfo[] }>("snapshot_list"),
  snapshotFiles: (file: string) => invoke<[string, number][]>("snapshot_files", { file }),
  snapshotRestoreAll: (file: string, target: string) => invoke<number>("snapshot_restore_all", { file, target }),
  snapshotRestoreFile: (file: string, path: string) => invoke<void>("snapshot_restore_file", { file, path }),
  mcpTools: () => invoke<McpToolInfo[]>("mcp_tools"),
  mcpApprovals: () => invoke<McpApproval[]>("mcp_approvals"),
  mcpAnswerApproval: (id: number, approve: boolean) => invoke<void>("mcp_answer_approval", { id, approve }),
  mcpGrant: (tool: string, device?: string) => invoke<void>("mcp_grant", { tool, device }),
  mcpRevoke: (tool?: string, device?: string) => invoke<number>("mcp_revoke", { tool, device }),
  mcpAudit: (limit?: number) => invoke<McpAuditRecord[]>("mcp_audit", { limit }),
  mcpServers: () => invoke<{ servers: McpServerStatus[]; config_errors: string[] }>("mcp_servers"),
  mcpServerConnect: (name: string) => invoke<number>("mcp_server_connect", { name }),
  mcpServerDisconnect: (name: string) => invoke<void>("mcp_server_disconnect", { name }),
  mcpConnectionInfo: () => invoke<{ endpoint_file: string; command: string; args: string[] }>("mcp_connection_info"),
  tplRender: (source: string, inputs: Record<string, unknown>, dryRun: boolean) =>
    invoke<RenderResult>("tpl_render", { source, inputs, dryRun }),
};

export const onSerial = (cb: (e: SerialEvent) => void): Promise<UnlistenFn> =>
  listen<SerialEvent>("serial://event", (e) => cb(e.payload));

export const onShell = (cb: (e: { shell: number; data?: string; closed?: boolean }) => void): Promise<UnlistenFn> =>
  listen<{ shell: number; data?: string; closed?: boolean }>("remote://shell", (e) => cb(e.payload));
export const onTransfer = (cb: (e: { queue: number; event?: TransferEvent; finished?: boolean }) => void): Promise<UnlistenFn> =>
  listen<{ queue: number; event?: TransferEvent; finished?: boolean }>("remote://transfer", (e) => cb(e.payload));

export const onBus = (cb: (e: BusEvent) => void): Promise<UnlistenFn> =>
  listen<BusEvent>("bus://event", (e) => cb(e.payload));

export const onSecureLocked = (cb: (reason: string) => void): Promise<UnlistenFn> =>
  listen<{ reason: string }>("secure://locked", (e) => cb(e.payload.reason));

// ---- Layer-2 tool gateway (mn-mcp) ----
export type McpSafety = "read_only" | "state_changing" | "actuating";
export interface McpToolInfo {
  name: string;
  description: string;
  input_schema: unknown;
  safety: McpSafety;
  source: { kind: "builtin" } | { kind: "external"; server: string };
}
export interface McpApproval {
  tool: string;
  device: string | null;
  expires_in_secs: number;
}
export interface McpApprovalRequest {
  tool: string;
  device: string | null;
  safety: McpSafety;
  origin: string;
  args: unknown;
  summary: string;
  /** Why this call needs approval, e.g. "this turn read web page example.com" (guard taint, tool mode). */
  reason?: string | null;
}
export interface McpAuditRecord {
  ts_ms: number;
  tool: string;
  origin: string;
  device: string | null;
  args: string;
  decision: string;
  status: string;
  detail: string | null;
}
export interface McpServerStatus {
  name: string;
  /** The command (local server) or URL (remote server). */
  command: string;
  transport: "stdio" | "http" | "sse";
  url: string | null;
  /** Keychain name of a remote server's bearer token. */
  token_key: string | null;
  has_token: boolean;
  state: "configured" | "connected" | "error" | "exited";
  tools: number;
  error: string | null;
}

/** A tool wants approval; answer with `api.mcpAnswerApproval(id, approve)`. */
export const onMcpApproval = (cb: (e: { id: number; request: McpApprovalRequest }) => void): Promise<UnlistenFn> =>
  listen<{ id: number; request: McpApprovalRequest }>("mcp://approval", (e) => cb(e.payload));
export const onMcpApprovalClosed = (cb: (id: number) => void): Promise<UnlistenFn> =>
  listen<{ id: number }>("mcp://approval-closed", (e) => cb(e.payload.id));
