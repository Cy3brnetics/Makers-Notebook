// Global UI state (Svelte 5 runes).
import { loadAutosave } from "./autosave";
import { bootMode } from "./bootmode";
import { pickDesktop } from "./appevents";
import { plugins } from "./plugins.svelte";
import { pluginForFile } from "./pluginFiles";
import type { WorkspaceLayout } from "./api";
import { api, type AppInfo, type BuildResult, type PortInfo, type ProjectView, type RepoStatus } from "./api";

export type Column = (
  | { id: number; kind: "editor"; path: string; reveal?: { line: number; column: number; nonce: number }; mode?: MdMode }
  | { id: number; kind: "kanban"; path: string }
  | { id: number; kind: "mindmap"; path: string }
  | { id: number; kind: "inspect"; path: string; mode?: "auto" | "hex" | "grid" }
  | { id: number; kind: "cad"; path: string; diff?: boolean }
  | { id: number; kind: "mesh"; path: string; diff?: boolean }
  | { id: number; kind: "gcode"; path: string }
  | { id: number; kind: "pdf"; path: string }
  | { id: number; kind: "kicad"; path: string; diff?: boolean }
  | { id: number; kind: "tasks" }
  | { id: number; kind: "calendar" }
  | { id: number; kind: "workbench"; text?: string }
  | { id: number; kind: "templates" }
  | { id: number; kind: "vcs" }
  | { id: number; kind: "remote" }
  | { id: number; kind: "backups" }
  | { id: number; kind: "chat" }
  | { id: number; kind: "engine" }
  | { id: number; kind: "plugins" }
  | { id: number; kind: "web" }
  | { id: number; kind: "keys" }
  | { id: number; kind: "library" }
  | { id: number; kind: "plugin"; path: string; file?: string }
  | { id: number; kind: "claude" }
  | { id: number; kind: "inventory" }
  | { id: number; kind: "transfers" }
  | { id: number; kind: "ble" }
  | { id: number; kind: "lab"; mode?: string }
  | { id: number; kind: "projvault" }
  | { id: number; kind: "boards" }
  | { id: number; kind: "binary"; path: string }
  | { id: number; kind: "boxstudio"; path: string }
  /** BLADE design workspace (`*.design.json`, compiles to the .scad beside it); docs/cad-design.md. */
  | { id: number; kind: "design"; path: string }
  | { id: number; kind: "build" }
  | { id: number; kind: "checks" }
  | { id: number; kind: "terminal" }
  | { id: number; kind: "settings" }
  | { id: number; kind: "wiki"; tab?: string; source?: string; page?: string; action?: string; zim?: string; zimPath?: string }
  | { id: number; kind: "uibuilder"; path: string }
  | { id: number; kind: "plans"; plan?: string; view?: PlanView }
  | { id: number; kind: "aicontrols"; tab?: AiControlsTab }
  | { id: number; kind: "runs" }
  /** A visual automation flow (`flows/<name>.flow.json`); no path: the flow list. */
  | { id: number; kind: "flow"; path?: string }
  | { id: number; kind: "assistant" }
  /** Circuit editor: breadboard, schematic, PCB (`circuits/<name>.circuit.json`); docs/circuits.md. */
  | { id: number; kind: "circuit"; path: string; tab?: "breadboard" | "schematic" | "pcb" | "bom" | "checks" }
  /** Squirrel: the non-AI container manager (docs/squirrel.md). */
  | { id: number; kind: "squirrel"; tab?: string }
  /** An agent CLI column; `mode` is the agent kind (kept across restarts). */
  | { id: number; kind: "agent"; mode?: "antigravity" | "codex" | "claude_code" }
) & {
  /** A column stacked under this one (vertical split). */
  below?: Column;
  /** Share of the height for the upper column, 0.15–0.85. */
  split?: number;
  /** Width in px chosen by dragging the divider to the right; unset uses the kind's default. */
  width?: number;
};

/** The three views of the plan board. */
export type PlanView = "kanban" | "mindmap" | "whiteboard";
/** Tabs of the AI controls column. */
export type AiControlsTab = "tools" | "guard" | "context" | "models" | "agents" | "providers" | "provenance";
/** How the Wiki column opens (see src/lib/wiki/commands.ts). */
export type WikiSeed = { tab?: string; source?: string; page?: string; action?: string; zim?: string; zimPath?: string };

/** Bounds for a dragged column width. */
export const COL_MIN_W = 320;
export const COL_MAX_W = 2400;

/** How a Markdown editor shows its file: rendered, source, or both side by side. */
export type MdMode = "read" | "edit" | "split";

/** Preference for opening Markdown: rendered (default) or source. */
export function mdDefault(): MdMode {
  return globalThis.localStorage?.getItem("mn.md.default") === "edit" ? "edit" : "read";
}
export function setMdDefault(m: "read" | "edit"): void {
  globalThis.localStorage?.setItem("mn.md.default", m);
}

/** A tab in the bottom dock: a built-in panel, or a column moved out of the strip. */
export type DockTab =
  | { id: number; kind: "serial" | "terminal" | "notes" }
  | { id: number; kind: "column"; column: Column };
export type DockMode = "open" | "minimized" | "hidden";

export interface Toast {
  id: number;
  kind: "info" | "error" | "ok";
  text: string;
}

let nextId = 1;

const DOCK_KEY = "mn.dock.v1";

function loadJson<T>(key: string, fallback: T): T {
  try {
    const v = JSON.parse(globalThis.localStorage?.getItem(key) ?? "null");
    return v ?? fallback;
  } catch {
    return fallback;
  }
}

function loadDock(): { tabs: DockTab[]; active: number; mode: DockMode; height: number } {
  // Only built-in tabs persist; docked columns belong to the open project.
  try {
    const d = JSON.parse(globalThis.localStorage?.getItem(DOCK_KEY) ?? "null");
    if (d && Array.isArray(d.kinds)) {
      const tabs: DockTab[] = d.kinds
        .filter((k: string) => k === "serial" || k === "terminal" || k === "notes")
        .map((k: "serial" | "terminal" | "notes") => ({ id: nextId++, kind: k }));
      if (tabs.length) {
        const at = Math.min(Math.max(0, d.activeIndex ?? 0), tabs.length - 1);
        return {
          tabs,
          active: tabs[at].id,
          mode: ["open", "minimized", "hidden"].includes(d.mode) ? d.mode : "open",
          height: Math.min(Math.max(120, d.height ?? 280), 2000),
        };
      }
    }
  } catch {
    /* fall through to defaults */
  }
  const serial: DockTab = { id: nextId++, kind: "serial" };
  return { tabs: [serial], active: serial.id, mode: "open", height: 280 };
}

export function saveDock(): void {
  const d = app.dock;
  const builtins = d.tabs.filter((t) => t.kind !== "column");
  globalThis.localStorage?.setItem(
    DOCK_KEY,
    JSON.stringify({
      kinds: builtins.map((t) => t.kind),
      activeIndex: Math.max(0, builtins.findIndex((t) => t.id === d.active)),
      mode: d.mode,
      height: d.height,
    }),
  );
}

export const app = $state({
  info: null as AppInfo | null,
  project: null as ProjectView | null,
  /** True while start-up reopens the last project, so the start screen does not flash first. */
  booting: false,
  git: null as RepoStatus | null,
  columns: [] as Column[],
  focused: 0,
  filesOpen: true,
  dock: loadDock(),
  autosave: loadAutosave(),
  /** Project root bound to each desktop slot (Ctrl+K 1…9). */
  desktops: loadJson<(string | null)[]>("mn.desktops.v1", Array(9).fill(null)),
  desktop: 0,
  recent: loadJson<string[]>("mn.recent.v1", []),
  searchOpen: false,
  /** Text to put in the search box when it next opens (from a context menu). */
  searchSeed: "",
  leaderArmed: false,
  /** KiCad cross-probe: a part picked in one view, shown in the sibling schematic/board view. */
  kicadProbe: null as { stem: string; ref: string; from: number } | null,
  toasts: [] as Toast[],
  ports: [] as PortInfo[],
  port: "" as string,
  serialConnected: false,
  build: {
    running: null as null | "verify" | "upload",
    result: null as BuildResult | null,
    action: null as null | "verify" | "upload",
    /** Live output lines of a non-Arduino build. */
    log: [] as string[],
  },
  /** Per-column dirty flags and save handlers, keyed by column id. */
  dirty: {} as Record<number, boolean>,
  /** Id of the maximized column, if any (Ctrl+K F). */
  maximized: null as number | null,
  activeFile: null as null | { path: string; encoding: string; lineEnding: string; findings: number },
});

// ---- dock

export function dockShow(id?: number): void {
  if (id !== undefined) app.dock.active = id;
  app.dock.mode = "open";
  saveDock();
}

/** Open (or focus) a built-in dock panel. Terminals may be opened several times. */
export function dockAdd(kind: "serial" | "terminal" | "notes", forceNew = false): void {
  const existing = app.dock.tabs.find((t) => t.kind === kind);
  if (existing && !forceNew) return dockShow(existing.id);
  const t: DockTab = { id: nextId++, kind };
  app.dock.tabs.push(t);
  dockShow(t.id);
}

export async function dockClose(id: number): Promise<void> {
  const t0 = app.dock.tabs.find((t) => t.id === id);
  if (!t0) return;
  if (t0.kind === "column" && !(await settle(t0.column.id))) return;
  const i = app.dock.tabs.findIndex((t) => t.id === id);
  if (i < 0) return;
  const t = app.dock.tabs[i];
  if (t.kind === "column") {
    savers.delete(t.column.id);
    delete app.dirty[t.column.id];
  }
  app.dock.tabs.splice(i, 1);
  if (app.dock.active === id) app.dock.active = app.dock.tabs[Math.max(0, i - 1)]?.id ?? 0;
  if (!app.dock.tabs.length) app.dock.mode = "hidden";
  saveDock();
}

/** Open → minimized → open; hidden → open. */
export function dockToggle(): void {
  app.dock.mode = app.dock.mode === "open" ? "minimized" : "open";
  if (!app.dock.tabs.length) dockAdd("serial");
  saveDock();
}

/** Move a strip column into the dock. Unsaved editors must be saved first (moving remounts them). */
export async function dockColumn(i = app.focused): Promise<void> {
  const col = app.columns[i];
  if (!col) return;
  if (app.dirty[col.id] && app.autosave.enabled) await savers.get(col.id)?.(true);
  i = app.columns.indexOf(col);
  if (i < 0) return;
  if (app.maximized === col.id) app.maximized = null;
  if (app.dirty[col.id]) {
    toast("Save the file before moving it to the dock.", "error");
    return;
  }
  if (col.below) unstack(i);
  app.columns.splice(i, 1);
  const t: DockTab = col.kind === "terminal"
    ? { id: col.id, kind: "terminal" }
    : { id: nextId++, kind: "column", column: col };
  app.dock.tabs.push(t);
  dockShow(t.id);
  focusIndex(Math.min(i, app.columns.length - 1));
}

/** Send a docked column back to the strip, right of the focused column. */
export async function undockColumn(id: number): Promise<void> {
  const t = app.dock.tabs.find((x) => x.id === id);
  if (!t || (t.kind !== "column" && t.kind !== "terminal")) return;
  const col: Column = t.kind === "column" ? t.column : { id: t.id, kind: "terminal" };
  if (app.dirty[col.id] && app.autosave.enabled) await savers.get(col.id)?.(true);
  if (app.dirty[col.id]) {
    toast("Save the file before moving it back to the strip.", "error");
    return;
  }
  app.dock.tabs = app.dock.tabs.filter((x) => x.id !== id);
  if (app.dock.active === id) app.dock.active = app.dock.tabs[app.dock.tabs.length - 1]?.id ?? 0;
  if (!app.dock.tabs.length) app.dock.mode = "hidden";
  const at = app.columns.length ? app.focused + 1 : 0;
  app.columns.splice(at, 0, col);
  focusIndex(at);
  saveDock();
}

/** Columns in the strip and in the dock. */
export function allColumns(): Column[] {
  const strip = app.columns.flatMap((c) => (c.below ? [c, c.below] : [c]));
  return [...strip, ...app.dock.tabs.flatMap((t) => (t.kind === "column" ? [t.column] : []))];
}

// ---- layout: maximize, vertical stacks, reorder

export function toggleMaximize(i = app.focused): void {
  const c = app.columns[i];
  app.maximized = !c || app.maximized === c.id ? null : c.id;
}

/** Stack the column to the right of `i` under it (Ctrl+K ↓). */
export function stackBelow(i = app.focused): void {
  const c = app.columns[i];
  const next = app.columns[i + 1];
  if (!c || !next || c.below || next.below) return;
  app.columns.splice(i + 1, 1);
  c.below = next;
  c.split = 0.5;
}

/** Undo a stack: the lower column becomes its own column again (Ctrl+K ↑). */
export function unstack(i = app.focused): void {
  const c = app.columns[i];
  if (!c?.below) return;
  const b = c.below;
  delete c.below;
  delete c.split;
  app.columns.splice(i + 1, 0, b);
}

export function moveColumnTo(from: number, to: number): void {
  if (from === to || from < 0 || from >= app.columns.length) return;
  const [c] = app.columns.splice(from, 1);
  const at = Math.max(0, Math.min(to > from ? to - 1 : to, app.columns.length));
  app.columns.splice(at, 0, c);
  focusIndex(at);
}

export function columnLabel(c: Column): string {
  const base = (p?: string) => (typeof p === "string" ? (p.split("/").pop() ?? p) : "");
  if (c.kind === "cad") return `${base(c.path).replace(/\.scad$/i, "")} · CAD`;
  if (c.kind === "kanban") return `${base(c.path)} · board`;
  if (c.kind === "mindmap") return `${base(c.path)} · map`;
  if (c.kind === "gcode") return `${base(c.path)} · toolpath`;
  if (c.kind === "binary") return c.path ? base(c.path) : "last build";
  if (c.kind === "boxstudio") return `${base(c.path)} · box studio`;
  if (c.kind === "design") return `${base(c.path).replace(/\.design\.json$/i, "")} · CAD`;
  if (c.kind === "uibuilder") return `${base(c.path).replace(/\.ui\.json$/i, "")} · UI builder`;
  if (c.kind === "circuit") return `${base(c.path).replace(/\.circuit\.json$/i, "")} · circuit`;
  if (c.kind === "flow") return c.path ? `${base(c.path).replace(/\.flow\.json$/i, "")} · flow` : "Flows";
  if (c.kind === "plugin") return pluginColumnTitles.get(c.path) ?? c.path.split("/")[0];
  if (c.kind === "agent") return { antigravity: "Antigravity", codex: "Codex", claude_code: "Claude Code (agent)" }[c.mode ?? "antigravity"];
  if ("path" in c && typeof c.path === "string") return base(c.path);
  const names: Record<string, string> = {
    tasks: "All tasks",
    terminal: "Terminal",
    build: "Build",
    checks: "Checks",
    settings: "Settings",
    calendar: "Calendar",
    workbench: "Workbench",
    templates: "Templates",
    vcs: "Version control",
    remote: "Remote lab",
    backups: "Snapshots",
    chat: "AI chat",
    engine: "Models",
    plugins: "Plugins",
    web: "Web",
    keys: "Keys",
    library: "Library",
    claude: "Claude Code",
    inventory: "Inventory",
    transfers: "Transfers",
    ble: "Bench devices",
    lab: "Lab tools",
    projvault: "Project vault",
    boards: "Boards & libraries",
    wiki: "Wiki",
    plans: "Plans",
    aicontrols: "AI controls",
    runs: "Runs",
    assistant: "Assistant",
    squirrel: "Squirrel",
  };
  return names[c.kind] ?? c.kind;
}

/** Save handlers registered by editor columns. Not reactive on purpose. */
export const savers = new Map<number, (silent?: boolean) => Promise<void>>();

/** Save every editor with unsaved changes (silently). Used before project switch and window close. */
export async function flushAll(): Promise<void> {
  await Promise.all([...savers].filter(([id]) => app.dirty[id]).map(([, save]) => save(true)));
}

/** Autosave before closing a dirty column; returns false if it is still dirty. */
async function settle(colId: number): Promise<boolean> {
  if (!app.dirty[colId]) return true;
  const save = savers.get(colId);
  if (app.autosave.enabled && save) await save(true);
  return !app.dirty[colId] || confirm("This file has unsaved changes. Close anyway?");
}

export function toast(text: string, kind: Toast["kind"] = "info", ms = 4000): void {
  const id = nextId++;
  app.toasts.push({ id, kind, text });
  setTimeout(() => {
    app.toasts = app.toasts.filter((t) => t.id !== id);
  }, ms);
}

export function errorText(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e);
}

export function focusColumn(i: number): void {
  focusIndex(i);
}

function focusIndex(i: number): void {
  app.focused = Math.max(0, Math.min(i, app.columns.length - 1));
  const col = app.columns[app.focused];
  if (col) void api.emitUiEvent("on_column_focus", { parsed_json: { index: app.focused, kind: col.kind } });
}

const RECENT_FILES = "mn.recentFiles.v1";

/** Files opened recently, across projects (newest first, at most 30). */
export function recentFiles(): { root: string; path: string; ts: number }[] {
  try {
    const v = JSON.parse(globalThis.localStorage?.getItem(RECENT_FILES) ?? "[]");
    return Array.isArray(v) ? v.filter((x) => typeof x?.root === "string" && typeof x?.path === "string") : [];
  } catch {
    return [];
  }
}

function noteRecentFile(path: string): void {
  if (!app.project) return;
  const root = app.project.root;
  const list = [{ root, path, ts: Date.now() }, ...recentFiles().filter((x) => !(x.root === root && x.path === path))].slice(0, 30);
  try {
    globalThis.localStorage?.setItem(RECENT_FILES, JSON.stringify(list));
  } catch {
    // storage full or unavailable: the list is a convenience
  }
}

export function openFile(path: string, reveal?: { line: number; column: number }): void {
  noteRecentFile(path);
  // An active plugin that declares this file type shows it in its column.
  const handler = reveal ? null : pluginForFile(path, plugins.list);
  if (handler) return openPluginColumn(handler.plugin, handler.column, path);
  if (!reveal && /\.(elf|axf|hex|ihex)$/i.test(path)) return openPathColumn("binary", path);
  if (!reveal && /\.pdf$/i.test(path)) return openPathColumn("pdf", path);
  if (!reveal && UI_DESIGN.test(path)) return openPathColumn("uibuilder", path);
  if (!reveal && DESIGN_FILE.test(path)) return openPathColumn("design", path);
  if (!reveal && FLOW_FILE.test(path)) return openFlow(path);
  if (!reveal && CIRCUIT_FILE.test(path)) return openCircuit(path);
  if (!reveal && opensInInspector(path)) return openInspector(path);
  if (!reveal && MESH_EXT.test(path)) return openPathColumn("mesh", path);
  if (!reveal && KICAD_EXT.test(path)) return openPathColumn("kicad", path);
  if (!reveal && GCODE_EXT.test(path) && !/\.bgcode$/i.test(path)) return openPathColumn("gcode", path);
  // OpenSCAD: the editor plus a live 3D preview beside it.
  const scad = !reveal && /\.scad$/i.test(path) && !app.columns.some((c) => c.kind === "editor" && c.path === path);
  const r = reveal ? { ...reveal, nonce: nextId++ } : undefined;
  const docked = app.dock.tabs.find((t) => t.kind === "column" && t.column.kind === "editor" && t.column.path === path);
  if (docked && docked.kind === "column" && docked.column.kind === "editor") {
    if (r) docked.column.reveal = r;
    return dockShow(docked.id);
  }
  const i = app.columns.findIndex((c) => c.kind === "editor" && c.path === path);
  if (i >= 0) {
    const col = app.columns[i];
    if (col.kind === "editor" && r) col.reveal = r;
    focusIndex(i);
    return;
  }
  // Open to the right of the focused column, like a tiling WM.
  const at = app.columns.length ? app.focused + 1 : 0;
  app.columns.splice(at, 0, { id: nextId++, kind: "editor", path, reveal: r });
  focusIndex(at);
  if (scad && !app.columns.some((c) => c.kind === "cad" && c.path === path)) {
    app.columns.splice(at + 1, 0, { id: nextId++, kind: "cad", path });
    focusIndex(at);
  }
}

/** Open a file in the text editor in a given Markdown mode (or source for other files). */
export function openFileAs(path: string, mode: MdMode): void {
  noteRecentFile(path);
  const existing = allColumns().find((c) => c.kind === "editor" && c.path === path);
  if (existing && existing.kind === "editor") {
    existing.mode = mode;
    const i = app.columns.findIndex((c) => c.id === existing.id || c.below?.id === existing.id);
    if (i >= 0) focusIndex(i);
    return;
  }
  const at = app.columns.length ? app.focused + 1 : 0;
  app.columns.splice(at, 0, { id: nextId++, kind: "editor", path, mode });
  focusIndex(at);
}

/** After a rename/move: point every open column at the new path (also files inside a moved folder). */
export function renamedPath(from: string, to: string): void {
  const fix = (p: string) => (p === from ? to : p.startsWith(from + "/") ? to + p.slice(from.length) : p);
  for (const c of allColumns()) {
    if ("path" in c && typeof c.path === "string") (c as { path: string }).path = fix(c.path);
  }
}

/** Columns being closed because their file is deleted: they must not save on the way out. */
export const discarding = new Set<number>();

/** Close every column showing `path` (or a file inside it) without saving: it is being deleted. */
export function dropColumnsFor(path: string): void {
  const hit = (c: Column) => "path" in c && typeof c.path === "string" && (c.path === path || c.path.startsWith(path + "/"));
  for (const c of allColumns().filter(hit)) {
    discarding.add(c.id);
    savers.delete(c.id);
    delete app.dirty[c.id];
  }
  app.dock.tabs = app.dock.tabs.filter((t) => !(t.kind === "column" && hit(t.column)));
  for (const c of app.columns) if (c.below && hit(c.below)) c.below = undefined;
  app.columns = app.columns.flatMap((c) => (hit(c) ? (c.below ? [c.below] : []) : [c]));
  focusIndex(Math.min(app.focused, app.columns.length - 1));
}

function openPathColumn(kind: "design" | "circuit" | "kanban" | "mindmap" | "inspect" | "cad" | "mesh" | "gcode" | "kicad" | "binary" | "boxstudio" | "pdf" | "uibuilder", path: string, extra: Record<string, unknown> = {}): void {
  const i = app.columns.findIndex((c) => c.kind === kind && "path" in c && c.path === path);
  if (i >= 0) {
    Object.assign(app.columns[i], extra);
    return focusIndex(i);
  }
  const at = app.columns.length ? app.focused + 1 : 0;
  app.columns.splice(at, 0, { id: nextId++, kind, path, ...extra } as Column);
  focusIndex(at);
}

/** Firmware inspector; empty path = the last compiled firmware. */
export const openBinary = (path = ""): void => openPathColumn("binary", path);
/** Box studio for a new or existing mn_box file. */
export const openBoxStudio = (path = "models/box.scad"): void => openPathColumn("boxstudio", path);
/** BLADE design workspaces (`*.design.json`); docs/cad-design.md. */
const DESIGN_FILE = /\.design\.json$/i;
export const isDesignFile = (path: string): boolean => DESIGN_FILE.test(path);
export const openDesign = (path = "cad/assembly.design.json"): void => openPathColumn("design", path);
/** The CAD column's two views, swapped in place: Assembly (`design`) and Part (the OpenSCAD render, `cad`). */
export function cadSwitch(index: number, kind: "design" | "cad", path: string): void {
  if (!app.columns[index]) return;
  const dup = app.columns.findIndex((c, i) => i !== index && c.kind === kind && "path" in c && c.path === path);
  if (dup >= 0) return focusIndex(dup);
  app.columns[index] = { id: nextId++, kind, path } as Column;
  focusIndex(index);
}
export const openKanban = (path: string): void => openPathColumn("kanban", path);
/** UI builder designs (`ui/<name>.ui.json`); docs/ui-builder.md. */
const UI_DESIGN = /\.ui\.json$/i;
export const isUiDesign = (path: string): boolean => UI_DESIGN.test(path);
export const openUiBuilder = (path = "ui/dashboard.ui.json"): void => openPathColumn("uibuilder", path);
/** Flows (`flows/<name>.flow.json`); docs/flows.md. No path: the flow list. */
const FLOW_FILE = /\.flow\.json$/i;
export const isFlowFile = (path: string): boolean => FLOW_FILE.test(path);
export function openFlow(path?: string): void {
  const i = app.columns.findIndex((c) => c.kind === "flow" && (c.path ?? "") === (path ?? ""));
  if (i >= 0) return focusIndex(i);
  const at = app.columns.length ? app.focused + 1 : 0;
  app.columns.splice(at, 0, path ? { id: nextId++, kind: "flow", path } : { id: nextId++, kind: "flow" });
  focusIndex(at);
}
/** Circuits (`circuits/<name>.circuit.json`); docs/circuits.md. */
const CIRCUIT_FILE = /\.circuit\.json$/i;
export const isCircuit = (path: string): boolean => CIRCUIT_FILE.test(path);
export const openCircuit = (path = "circuits/main.circuit.json"): void => openPathColumn("circuit", path);
export const openMindmap = (path: string): void => openPathColumn("mindmap", path);
export const openInspector = (path: string, mode: "auto" | "hex" | "grid" = "auto"): void =>
  openPathColumn("inspect", path, { mode });

export const openCad = (path: string): void => openPathColumn("cad", path);

/** Open the 3D view of a mesh or OpenSCAD file with the revision diff started. */
export function openModelDiff(path: string): void {
  if (/\.scad$/i.test(path)) openPathColumn("cad", path, { diff: true });
  else openPathColumn("mesh", path, { diff: true });
}
/** Open a KiCad board or schematic with the revision diff started. */
export const openKicad = (path: string): void => openPathColumn("kicad", path);
export const openKicadDiff = (path: string): void => openPathColumn("kicad", path, { diff: true });
export const hasKicadDiff = (path: string): boolean => KICAD_EXT.test(path);
const KICAD_EXT = /\.kicad_(pcb|sch)$/i;
export const hasModelDiff = (path: string): boolean => /\.(scad|stl|obj|3mf)$/i.test(path);

/** Extensions that open in the File Engine inspector instead of the editor. */
const INSPECT_EXT = /\.(zip|tar|tgz|gz|zst|xz|txz|7z|rar|bin|elf|img|uf2|exe|dll|so|o|a|png|jpe?g|gif|bmp|ico|pdf|wav|mp3|parquet)$/i;
const MESH_EXT = /\.(stl|obj|3mf|step|stp)$/i;
const GCODE_EXT = /\.(gcode|gco|g|bgcode)$/i;
export const opensInInspector = (path: string): boolean => INSPECT_EXT.test(path);

export function openWorkbench(text?: string): void {
  const i = app.columns.findIndex((c) => c.kind === "workbench");
  if (i >= 0) {
    const c = app.columns[i];
    if (c.kind === "workbench" && text !== undefined) c.text = text;
    return focusIndex(i);
  }
  const at = app.columns.length ? app.focused + 1 : 0;
  app.columns.splice(at, 0, { id: nextId++, kind: "workbench", text });
  focusIndex(at);
}

/** True if an editor column holds unsaved changes for `path`. */
export function editorIsDirty(path: string): boolean {
  return allColumns().some((c) => c.kind === "editor" && c.path === path && app.dirty[c.id]);
}

export type SingletonKind = "build" | "checks" | "engine" | "plugins" | "web" | "keys" | "library" | "settings" | "tasks" | "calendar" | "templates" | "vcs" | "remote" | "backups" | "chat" | "claude" | "inventory" | "transfers" | "boards" | "ble" | "lab" | "projvault" | "wiki" | "plans" | "aicontrols" | "runs" | "assistant" | "squirrel";

export function openSingleton(kind: SingletonKind): void {
  const i = app.columns.findIndex((c) => c.kind === kind);
  if (i >= 0) return focusIndex(i);
  const at = app.columns.length ? app.focused + 1 : 0;
  app.columns.splice(at, 0, { id: nextId++, kind } as Column);
  focusIndex(at);
}

/**
 * Open a singleton column with a seed (initial tab, page, …). These columns
 * read the seed once when they mount, so an open column asked for a view is
 * replaced in place (same position, width and stack) to show it. Without a
 * seed an open column is only focused.
 */
function openSeeded(kind: "wiki" | "plans" | "aicontrols", seed: Record<string, unknown>): void {
  const clean = Object.fromEntries(Object.entries(seed).filter(([, v]) => v !== undefined));
  const i = app.columns.findIndex((c) => c.kind === kind);
  if (i >= 0) {
    if (!Object.keys(clean).length) return focusIndex(i);
    const next = { id: nextId++, kind, ...clean } as Column;
    if (app.columns[i].width) next.width = app.columns[i].width;
    if (app.columns[i].below) {
      next.below = app.columns[i].below;
      next.split = app.columns[i].split;
    }
    if (app.maximized === app.columns[i].id) app.maximized = next.id;
    app.columns.splice(i, 1, next);
    return focusIndex(i);
  }
  const at = app.columns.length ? app.focused + 1 : 0;
  app.columns.splice(at, 0, { id: nextId++, kind, ...clean } as Column);
  focusIndex(at);
}

/** Wiki column on a tab, page or action (docs/wiki-manager.md). */
export const openWiki = (seed: WikiSeed = {}): void => openSeeded("wiki", seed);
/** Plan board, optionally on a plan and view. */
export const openPlans = (seed: { plan?: string; view?: PlanView } = {}): void => openSeeded("plans", seed);
/** AI controls column on a tab. */
export const openAiControls = (tab?: AiControlsTab): void => openSeeded("aicontrols", { tab });

/** An agent CLI's column (Antigravity, Codex, Claude Code as an agent); one per kind. */
export function openAgentColumn(kind: "antigravity" | "codex" | "claude_code" = "antigravity"): void {
  const i = app.columns.findIndex((c) => c.kind === "agent" && (c.mode ?? "antigravity") === kind);
  if (i >= 0) return focusIndex(i);
  const at = app.columns.length ? app.focused + 1 : 0;
  app.columns.splice(at, 0, { id: nextId++, kind: "agent", mode: kind });
  focusIndex(at);
}

/** Titles for plugin columns, keyed by "<plugin>/<column>" (filled from the plugin list). */
export const pluginColumnTitles = new Map<string, string>();

/** Open (or focus) a plugin's column; `file` is handed to it (file associations). */
export function openPluginColumn(plugin: string, column: string, file?: string): void {
  const path = `${plugin}/${column}`;
  const i = app.columns.findIndex((c) => c.kind === "plugin" && c.path === path);
  if (i >= 0) {
    const c = app.columns[i];
    if (file && c.kind === "plugin") c.file = file;
    return focusIndex(i);
  }
  const at = app.columns.length ? app.focused + 1 : 0;
  app.columns.splice(at, 0, file ? { id: nextId++, kind: "plugin", path, file } : { id: nextId++, kind: "plugin", path });
  focusIndex(at);
}

export async function closeColumn(i = app.focused): Promise<void> {
  if (i < 0) {
    const t = app.dock.tabs.find((x) => x.id === app.dock.active);
    if (t) await dockClose(t.id);
    return;
  }
  const col = app.columns[i];
  if (!col) return;
  if (!(await settle(col.id))) return;
  i = app.columns.indexOf(col);
  if (i < 0) return;
  savers.delete(col.id);
  delete app.dirty[col.id];
  if (col.kind === "editor") void api.emitUiEvent("on_file_close", { file: col.path });
  if (col.below) {
    // The stacked column takes this one's place.
    app.columns.splice(i, 1, col.below);
    return focusIndex(i);
  }
  app.columns.splice(i, 1);
  focusIndex(Math.min(i, app.columns.length - 1));
}

export async function closeAllColumns(): Promise<void> {
  while (app.columns.length) {
    const n = app.columns.length;
    await closeColumn(app.columns.length - 1);
    if (app.columns.length >= n) break;
  }
}

export function moveFocus(delta: number): void {
  focusIndex(app.focused + delta);
}

export function moveColumn(delta: number): void {
  const i = app.focused;
  const j = i + delta;
  if (j < 0 || j >= app.columns.length) return;
  const [c] = app.columns.splice(i, 1);
  app.columns.splice(j, 0, c);
  app.focused = j;
}

export async function saveFocused(): Promise<void> {
  // A docked column has focus when the keyboard focus is inside the dock.
  const active = app.dock.tabs.find((t) => t.id === app.dock.active);
  const inDock = typeof document !== "undefined" && !!document.activeElement?.closest(".dock");
  const col = inDock && active?.kind === "column" ? active.column : app.columns[app.focused];
  const save = col && savers.get(col.id);
  if (save) await save();
}

export async function refreshGit(): Promise<void> {
  if (!app.project) return;
  try {
    app.git = await api.gitStatus();
  } catch (e) {
    console.warn("git status failed", e);
  }
}

export async function refreshPorts(): Promise<void> {
  try {
    app.ports = await api.serialPorts();
    const configured = app.project?.loaded.config.serial.port;
    if (!app.port) {
      app.port = configured ?? app.ports.find((p) => p.kind === "usb")?.name ?? app.ports[0]?.name ?? "";
    }
  } catch (e) {
    toast(`Cannot list serial ports: ${errorText(e)}`, "error");
  }
}

// ---- workspace (.maker/workspace.json) and desktops

/** Columns that can be restored: files and singletons, not transient state. */
export function layoutOf(): WorkspaceLayout {
  return {
    version: 1,
    columns: app.columns.map((c) => {
      const one = (c: Column) => {
        const o: { kind: string; path?: string; mode?: string; below?: { kind: string; path?: string; mode?: string }; split?: number; width?: number } = { kind: c.kind };
        if ("path" in c && typeof c.path === "string") o.path = c.path;
        if ((c.kind === "inspect" || c.kind === "lab" || c.kind === "editor") && c.mode) o.mode = c.mode;
        return o;
      };
      const o = one(c);
      if (c.below) {
        o.below = one(c.below);
        o.split = c.split;
      }
      if (c.width) o.width = Math.round(c.width);
      return o;
    }),
    focused: app.focused,
  };
}

const RESTORABLE = new Set(["terminal", "flow", "runs", "assistant", "agent", "wiki", "uibuilder", "plans", "aicontrols", "checks", "engine", "plugins", "web", "keys", "library", "plugin", "editor", "kanban", "mindmap", "inspect", "cad", "mesh", "gcode", "kicad", "pdf", "tasks", "build", "settings", "calendar", "workbench", "templates", "vcs", "remote", "backups", "inventory", "transfers", "ble", "lab", "projvault", "boards", "binary", "boxstudio", "design", "claude"]);
const NEEDS_PATH = new Set(["uibuilder", "plugin", "editor", "kanban", "mindmap", "inspect", "cad", "mesh", "gcode", "kicad", "pdf"]);

export function columnsFrom(l: WorkspaceLayout | null): Column[] {
  if (!l || !Array.isArray(l.columns)) return [];
  const one = (raw: { kind: string; path?: string; mode?: string }): Column => {
    const col: Record<string, unknown> = { id: nextId++, kind: raw.kind };
    if (typeof raw.path === "string") col.path = raw.path;
    else if (raw.kind === "binary") col.path = "";
    if (typeof raw.mode === "string") col.mode = raw.mode;
    return col as Column;
  };
  return l.columns
    .filter((c) => RESTORABLE.has(c.kind) && (!NEEDS_PATH.has(c.kind) || typeof c.path === "string"))
    .slice(0, 40)
    .map((c) => {
      const raw = c as { kind: string; path?: string; mode?: string; below?: { kind: string; path?: string; mode?: string }; split?: number; width?: number };
      const col = one(raw);
      if (raw.below && RESTORABLE.has(raw.below.kind) && (!NEEDS_PATH.has(raw.below.kind) || typeof raw.below.path === "string")) {
        col.below = one(raw.below);
        col.split = typeof raw.split === "number" ? Math.min(0.85, Math.max(0.15, raw.split)) : 0.5;
      }
      if (typeof raw.width === "number" && Number.isFinite(raw.width)) col.width = Math.min(COL_MAX_W, Math.max(COL_MIN_W, raw.width));
      return col;
    });
}

/** Layouts of projects visited this session, for instant desktop switches. */
const layouts = new Map<string, WorkspaceLayout>();

export async function saveWorkspace(): Promise<void> {
  if (!app.project) return;
  // A self-test or live-reload instance shows the main window's project: it never rewrites its layout.
  if (!bootMode.persistLayout) return;
  const l = layoutOf();
  layouts.set(app.project.root, l);
  await api.workspaceSave(l).catch(() => undefined);
}

function remember(key: string, value: unknown): void {
  globalThis.localStorage?.setItem(key, JSON.stringify(value));
}

/** Switch to desktop `n` (0-based). An empty desktop shows the dashboard. */
export async function switchDesktop(n: number): Promise<void> {
  if (n === app.desktop && app.project) return;
  if (app.autosave.enabled) await flushAll();
  await saveWorkspace();
  const from = app.desktop;
  app.desktop = n;
  const root = app.desktops[n];
  if (root) await openProject(root);
  else {
    app.project = null;
    app.columns = [];
  }
  // Flows (`on_desktop_switch`): runs against the project now open, if any.
  if (from !== app.desktop) void import("./flow/topics").then((t) => api.emitUiEvent("on_desktop_switch", t.desktopSwitchPayload(from, app.desktop, app.project?.root ?? null)));
}

export async function openProject(path: string): Promise<void> {
  try {
    if (app.autosave.enabled) await flushAll();
    for (const id of Object.keys(app.dirty)) if (app.dirty[+id]) throw "Save or close modified files first.";
    if (app.project && app.project.root !== path) await saveWorkspace();
    // Load the saved layout before showing the project, so the shell does not
    // paint an empty column strip first and then jump to the restored one.
    const opened = await api.openProject(path);
    const root = opened.root;
    const restored = columnsFrom(layouts.get(root) ?? (await api.workspaceLoad().catch(() => null)));
    app.project = opened;
    app.columns = restored;
    app.focused = Math.min(layouts.get(root)?.focused ?? 0, Math.max(0, restored.length - 1));
    // Bind a desktop: the one that already has it, else its configured
    // `virtual_desktop` when free, else this one.
    app.desktop = pickDesktop(app.desktops, app.desktop, root, app.project.loaded.config.virtual_desktop);
    app.desktops[app.desktop] = root;
    remember("mn.desktops.v1", app.desktops);
    app.recent = [root, ...app.recent.filter((r) => r !== root)].slice(0, 10);
    remember("mn.recent.v1", app.recent);
    app.dock.tabs = app.dock.tabs.filter((t) => t.kind !== "column");
    if (!app.dock.tabs.some((t) => t.id === app.dock.active)) app.dock.active = app.dock.tabs[0]?.id ?? 0;
    app.port = "";
    localStorage.setItem("mn.lastProject", app.project.root);
    const m = app.project.loaded.migrated_from;
    if (m !== null) toast(`Config migrated from schema v${m}; it is saved on the next settings change.`);
    await Promise.all([refreshGit(), refreshPorts(), import("./locks.svelte").then((m) => m.refreshLocks())]);
  } catch (e) {
    toast(errorText(e), "error", 8000);
  }
}

/** Close the project on this desktop: save the layout, free the desktop, back to the start screen. */
export async function closeProject(): Promise<void> {
  if (!app.project) return;
  try {
    if (app.autosave.enabled) await flushAll();
    for (const id of Object.keys(app.dirty)) if (app.dirty[+id]) throw "Save or close modified files first.";
    await saveWorkspace();
    const root = app.project.root;
    await api.closeProject();
    app.desktops[app.desktop] = null;
    remember("mn.desktops.v1", app.desktops);
    app.project = null;
    app.columns = [];
    app.focused = 0;
    app.dock.tabs = app.dock.tabs.filter((t) => t.kind !== "column");
    if (!app.dock.tabs.some((t) => t.id === app.dock.active)) app.dock.active = app.dock.tabs[0]?.id ?? 0;
    app.port = "";
    try {
      if (localStorage.getItem("mn.lastProject") === root) localStorage.removeItem("mn.lastProject");
    } catch {
      // nothing remembered
    }
    toast(`Closed ${root.split("/").pop() ?? root}`, "info", 3000);
  } catch (e) {
    toast(errorText(e), "error", 8000);
  }
}

/** Drop a folder from the recent-projects list (the folder itself is untouched). */
export function forgetRecent(root: string): void {
  app.recent = app.recent.filter((r) => r !== root);
  remember("mn.recent.v1", app.recent);
}

export async function runBuild(action: "verify" | "upload"): Promise<void> {
  if (!app.project?.build_actions) {
    toast("Build is off for this project. Enable it in Settings (Ctrl+K S).", "error");
    return;
  }
  if (app.build.running) return;
  const tc = app.project.loaded.config.build.toolchain;
  const needsPort = tc === "arduino-cli";
  if (action === "upload" && needsPort && !app.port) {
    toast("Pick a serial port first.", "error");
    return;
  }
  // Save every dirty editor before building.
  for (const [id, save] of savers) if (app.dirty[id]) await save();
  app.build.running = action;
  app.build.action = action;
  openSingleton("build");
  try {
    app.build.log = [];
    const res =
      tc === "arduino-cli"
        ? action === "verify"
          ? await api.arduinoCompile()
          : await api.arduinoUpload(app.port!)
        : await import("./codeapi").then((m) => m.codeApi.buildRun(action, app.port || null));
    app.build.result = res;
    toast(
      res.success ? (action === "verify" ? "Compiled" : "Uploaded") : `${action === "verify" ? "Compile" : "Upload"} failed`,
      res.success ? "ok" : "error",
    );
  } catch (e) {
    app.build.result = {
      success: false,
      error: errorText(e),
      stdout: "",
      stderr: "",
      build_path: null,
      sizes: [],
      diagnostics: [],
    };
    toast(errorText(e), "error", 8000);
  } finally {
    app.build.running = null;
    if (typeof window !== "undefined") window.dispatchEvent(new Event("mn:tree-refresh"));
  }
}
