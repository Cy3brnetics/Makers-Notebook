// Typed wrappers for the UI builder's Tauri commands (crate mn-uibuilder).
// Paths are project-relative; designs live in ui/<name>.ui.json.

import { invoke } from "@tauri-apps/api/core";
import type { ApplyReport, Catalog, Design, Json, Op, Plan, Problem, Starter } from "./types";

export const uibApi = {
  /** Components, targets, tokens, handler kinds. */
  catalog: () => invoke<Catalog>("uib_catalog"),
  starters: () => invoke<Starter[]>("uib_starters"),
  /** A new design, empty or from a starter id (not saved). */
  newDesign: (name: string, starter: string | null) => invoke<Design>("uib_new_design", { name, starter }),
  load: (path: string) => invoke<Design>("uib_load", { path }),
  save: (path: string, design: Design) => invoke<void>("uib_save", { path, design }),
  /** Apply ops (failed ones are reported and skipped), then validate. */
  apply: (design: Design, ops: Op[]) => invoke<ApplyReport>("uib_apply", { design, ops }),
  validate: (design: Design, target: string) => invoke<Problem[]>("uib_validate", { design, target }),
  /** Self-contained HTML for the sandboxed preview iframe, opening `page` first (null = the first page). */
  preview: (design: Design, page: string | null = null) => invoke<string>("uib_preview", { design, page }),
  /** Generate (frontend + optional backend; null = the design's own) and compare with the files on disk (nothing written). */
  /** `containers`: also add Dockerfile / compose.yaml (written once). */
  generate: (path: string, design: Design, target: string, backend: string | null = null, containers = false) => invoke<Plan>("uib_generate", { path, design, target, backend, containers }),
  /** Generate again and write new/changed files; returns the paths written. */
  write: (path: string, design: Design, target: string, backend: string | null = null, containers = false) => invoke<string[]>("uib_write", { path, design, target, backend, containers }),
  /** Compact ops schema for model prompts; domain = website | webapp | app | device | "" (all). */
  opsSchema: (domain = "") => invoke<Json>("uib_ops_schema", { domain }),
  summary: (design: Design) => invoke<string>("uib_summary", { design }),
};
