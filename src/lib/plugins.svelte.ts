// Plugins (ADR 0026): typed commands, a reactive list, and the pieces the
// plugin column needs (iframe URL, theme variables, UI events).

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Scope = "project" | "user";

export type PluginState =
  | { state: "quarantined"; reason: string }
  | { state: "approved"; granted: string[] }
  | { state: "dev_mode"; granted: string[] }
  | { state: "invalid"; reason: string };

export interface CapView {
  cap: string;
  text: string;
  granted: boolean;
}

export interface ColumnDef {
  id: string;
  title: string;
  ui: string;
}
export interface CommandDef {
  id: string;
  title: string;
  short: string;
  icon: string;
  run: string;
}
export interface StatusDef {
  id: string;
  fn: string;
  every_s: number;
}
export interface ToolDef {
  name: string;
  description: string;
  fn: string;
}
export interface Contributes {
  columns: ColumnDef[];
  commands: CommandDef[];
  statusbar: StatusDef[];
  tools: ToolDef[];
  files: { ext: string[]; column: string; match?: string | null }[];
}

export interface PluginView {
  runtime: "quickjs" | "wasmtime" | null;
  id: string;
  name: string;
  version: string;
  description: string;
  scope: Scope;
  state: PluginState;
  capabilities: CapView[];
  errors: { path: string; message: string }[];
  contributes: Contributes | null;
  dev_mode: boolean;
}

export interface PluginDetail extends PluginView {
  dir: string;
  hash: string;
  files: { path: string; text: string | null; bytes: number; notice?: string | null }[];
}

export const pluginsApi = {
  list: () => invoke<PluginView[]>("plugins_list"),
  get: (id: string) => invoke<PluginDetail>("plugin_get", { id }),
  approve: (id: string, hash: string, granted: string[]) => invoke<PluginView[]>("plugin_approve", { id, hash, granted }),
  devMode: (id: string, on: boolean) => invoke<PluginView[]>("plugin_dev_mode", { id, on }),
  reject: (id: string) => invoke<PluginView[]>("plugin_reject", { id }),
  call: (id: string, func: string, args?: unknown) => invoke<unknown>("plugin_call", { id, func, args }),
  logs: (id: string) => invoke<string[]>("plugin_logs", { id }),
  uiRequest: (id: string, message: unknown) => invoke<unknown>("plugin_ui_request", { id, message }),
  killSwitch: () => invoke<PluginView[]>("plugins_kill_switch"),
  installSkill: (targets: ("claude" | "agents" | "gemini")[]) =>
    invoke<{ written: string[]; skipped: string[]; unchanged: string[] }>("plugin_skill_install", { targets }),
};

/** True when the plugin's code is running (approved, or in dev mode). */
export function isActive(p: Pick<PluginView, "state">): boolean {
  return p.state.state === "approved" || p.state.state === "dev_mode";
}

/** Short badge text and tone for a plugin's state. */
export function stateBadge(p: Pick<PluginView, "state">): { text: string; tone: "ok" | "warn" | "err" } {
  switch (p.state.state) {
    case "approved":
      return { text: "approved", tone: "ok" };
    case "dev_mode":
      return { text: "dev mode", tone: "ok" };
    case "quarantined":
      return { text: "needs review", tone: "warn" };
    default:
      return { text: "invalid", tone: "err" };
  }
}

/** The iframe URL for a plugin file (custom schemes are `http://<scheme>.localhost` on Windows). */
export function pluginUrl(id: string, rel: string, windows = typeof navigator !== "undefined" && /Windows/.test(navigator.userAgent)): string {
  const path = `${encodeURIComponent(id)}/${rel.split("/").map(encodeURIComponent).join("/")}`;
  return windows ? `http://mnplugin.localhost/${path}` : `mnplugin://localhost/${path}`;
}

/** `"<plugin>/<column>"` for a plugin column's path. */
export function columnPath(plugin: string, column: string): string {
  return `${plugin}/${column}`;
}

export function splitColumnPath(path: string): { plugin: string; column: string } {
  const i = path.indexOf("/");
  return i < 0 ? { plugin: path, column: "main" } : { plugin: path.slice(0, i), column: path.slice(i + 1) };
}

/** Theme variables handed to plugin UIs (the names in skills/maker-plugin/api.md). */
export const THEME_VARS = [
  "--bg", "--panel", "--panel-2", "--fg", "--fg-dim", "--fg-faint", "--accent", "--accent-2", "--border", "--border-strong", "--hover", "--radius", "--ui-font", "--mono", "--head-font",
] as const;

export function themeVars(el: Element = document.documentElement): Record<string, string> {
  const cs = getComputedStyle(el);
  const out: Record<string, string> = {};
  for (const v of THEME_VARS) out[v] = cs.getPropertyValue(v).trim();
  out["color-scheme"] = (document.documentElement.style.colorScheme || cs.colorScheme || "dark").trim();
  return out;
}

/** Clamp status-bar text from a plugin. */
export function statusText(v: unknown): string {
  const s = typeof v === "string" ? v : v == null ? "" : JSON.stringify(v);
  return s.length > 40 ? s.slice(0, 39) + "…" : s;
}

// ---- reactive list, refreshed on `plugins:changed`

export const plugins = $state<{ list: PluginView[]; loaded: boolean }>({ list: [], loaded: false });

export async function refreshPlugins(): Promise<void> {
  try {
    plugins.list = await pluginsApi.list();
  } catch {
    plugins.list = [];
  }
  plugins.loaded = true;
}

let started = false;

/** Subscribe once (called from App on mount). */
export function startPlugins(onUi: (e: Record<string, unknown>) => void): () => void {
  if (started || import.meta.env.MN_WEB) return () => undefined;
  started = true;
  void refreshPlugins();
  const un1 = listen("plugins:changed", () => void refreshPlugins());
  const un2 = listen<Record<string, unknown>>("plugins:ui", (e) => onUi(e.payload));
  return () => {
    started = false;
    void un1.then((f) => f());
    void un2.then((f) => f());
  };
}
