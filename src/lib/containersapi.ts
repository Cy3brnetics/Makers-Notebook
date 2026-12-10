// Containers (crates/mn-containers; src-tauri/src/containers.rs): runtime status,
// Wolfi templates (preview, lint, pin, add to project through a plan) and the
// hardened sandbox. Nothing is pulled or built unless the user asks.
import { invoke } from "@tauri-apps/api/core";
import { tauriArgs } from "./tauriargs";

export type RuntimeStatus =
  | { status: "ready"; kind: string; program: string; version?: string; [k: string]: unknown }
  | { status: "not_installed"; explanation: string }
  | { status: "not_running"; kind: string; program: string; explanation: string };

export interface TemplateInfo {
  id: string;
  name: string;
  summary: string;
  kind: "app" | "sandbox";
  builder_image: string;
  runtime_image: string;
  declarative: string | null;
  files: string[];
  notes: string[];
  defaults: Record<string, unknown>;
}
export interface RenderedFile { path: string; text: string }
export interface Rendered { template: string; files: RenderedFile[]; images: string[]; notes: string[] }
export type Severity = "error" | "warning" | "info";
export interface Finding { rule: string; severity: Severity; line: number; message: string; help?: string; [k: string]: unknown }
export interface LintReport { findings: Finding[]; ignored?: number; [k: string]: unknown }
export interface LintRule { id: string; severity: Severity; title: string; help: string }
export interface ProjectLint { files: { path: string; report: LintReport }[] }
export interface PinChange { line: number; from: string; to: string }
export type PinMode = "missing_only" | "refresh";
export interface AddFile { path: string; status: "new" | "changed" | "unchanged"; old: string | null; new: string }
export interface PinOutcome { text: string; changes: PinChange[]; failures: [string, string][] }
export interface ProfilesView { auto: { stack: string; image: string }; profiles: { stack: string; image: string }[]; prepare: Record<string, string[][]>; images: Record<string, boolean> }

export const containersApi = {
  runtime: (fresh = false) => invoke<RuntimeStatus>("containers_runtime_status", { fresh }),
  detect: () => invoke<{ stacks: unknown[] }>("containers_detect"),
  templates: () => invoke<TemplateInfo[]>("containers_templates"),
  render: (params: Record<string, unknown>, pins?: Record<string, string>) => invoke<Rendered>("containers_render", { params, pins }),
  templateDefaults: (id: string) => invoke<Record<string, unknown>>("containers_template_defaults", { id }),
  renderDeclarative: (params: Record<string, unknown>) => invoke<Rendered>("containers_render_declarative", { params }),
  lint: (text: string) => invoke<LintReport>("containers_lint", { text }),
  lintRules: () => invoke<LintRule[]>("containers_lint_rules"),
  lintProject: () => invoke<ProjectLint>("containers_lint_project"),
  pinText: (text: string, mode?: PinMode) => invoke<PinOutcome>("containers_pin_text", { text, mode }),
  /** Pin a project Dockerfile (network). Returns the new text; nothing is written. */
  pin: (path: string, mode?: PinMode) => invoke<PinOutcome>("containers_pin", { path, mode }),
  /** Build an image from a project folder (long, network). Returns the log. */
  build: (dir: string, tag: string, dockerfile?: string) => invoke<string>("containers_build", { dir, tag, dockerfile }),
  addPlan: (params: Record<string, unknown>, dir: string, pins?: Record<string, string>) => invoke<AddFile[]>("containers_add_plan", { params, pins, dir }),
  addApply: (params: Record<string, unknown>, dir: string, paths: string[], pins?: Record<string, string>) => invoke<string[]>("containers_add_apply", { params, pins, dir, paths }),
  profiles: () => invoke<ProfilesView>("sandbox_profiles"),
  prepare: (stack: string) => invoke<{ tag: string; size_bytes: number; built: boolean }>("sandbox_prepare", { stack }),
  run: (command: string[], profile?: string, allowNetwork = false, timeoutSecs?: number) => invoke<Record<string, unknown>>("sandbox_run", tauriArgs({ command, profile, allow_network: allowNetwork, timeout_secs: timeoutSecs })),
  cleanup: () => invoke<string[]>("sandbox_cleanup"),
  resetCaches: () => invoke<string[]>("sandbox_reset_caches"),
  removeImages: () => invoke<string[]>("sandbox_remove_images"),
};

/** One line for a runtime status. */
export function runtimeLine(s: RuntimeStatus | null): string {
  if (!s) return "checking…";
  if (s.status === "ready") return `${s.kind} ready${s.version ? ` (${s.version})` : ""}`;
  return s.explanation;
}

/** Group the catalog: app templates first, then sandbox images. */
export function groupTemplates(list: TemplateInfo[]): { app: TemplateInfo[]; sandbox: TemplateInfo[] } {
  return { app: list.filter((t) => t.kind !== "sandbox"), sandbox: list.filter((t) => t.kind === "sandbox") };
}

/** Parse the params form (JSON). Returns the object or an error message. */
export function parseParams(text: string): Record<string, unknown> | string {
  try {
    const v = JSON.parse(text);
    return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : "params must be a JSON object";
  } catch (e) {
    return `not JSON: ${(e as Error).message}`;
  }
}

/** Findings per severity. */
export function lintCounts(r: LintReport | null): Record<Severity, number> {
  const c: Record<Severity, number> = { error: 0, warning: 0, info: 0 };
  for (const f of r?.findings ?? []) c[f.severity] = (c[f.severity] ?? 0) + 1;
  return c;
}

/** Files and findings per severity over a whole project lint. */
export function projectTotals(p: ProjectLint): { files: number } & Record<Severity, number> {
  const t = { files: p.files.length, error: 0, warning: 0, info: 0 };
  for (const f of p.files) {
    const c = lintCounts(f.report);
    t.error += c.error;
    t.warning += c.warning;
    t.info += c.info;
  }
  return t;
}

const SEV_ORDER: Record<Severity, number> = { error: 0, warning: 1, info: 2 };
/** Rules for display: errors first, then warnings, then advice; by id within. */
export function sortRules(rules: LintRule[]): LintRule[] {
  return [...rules].sort((a, b) => SEV_ORDER[a.severity] - SEV_ORDER[b.severity] || a.id.localeCompare(b.id));
}

/** `image:tag@sha256:…` references in pinned text → renderer pins (image:tag → digest). */
export function pinsFromText(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const m of text.matchAll(/([a-z0-9][a-z0-9._/-]*:[A-Za-z0-9._-]+)@(sha256:[0-9a-f]{64})/g)) out[m[1]] = m[2];
  return out;
}

/** The backend's tag rule (containers_build), checked before asking. Null when fine. */
export function checkTag(tag: string): string | null {
  const t = tag.trim().toLowerCase();
  return t && /^[a-z0-9\-_.:/]+$/.test(t) ? null : "tag must look like name or name:version";
}

/** A project Dockerfile path → build context folder and file name within it. */
export function buildTarget(path: string): { dir: string; dockerfile: string } {
  const i = path.lastIndexOf("/");
  return i < 0 ? { dir: "", dockerfile: path } : { dir: path.slice(0, i), dockerfile: path.slice(i + 1) };
}

/** Pinned file text (raw from disk) → LF text and the line ending to restore on save. */
export function pinnedWrite(text: string, lineEnding: string): { text: string; lineEnding: string } {
  return { text: text.replace(/\r\n?/g, "\n"), lineEnding: lineEnding === "crlf" || lineEnding === "cr" ? lineEnding : "lf" };
}
