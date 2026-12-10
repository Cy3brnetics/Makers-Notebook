// The Library column (ADR 0029): typed commands, and inserting pieces into
// the right editor (`mn:insert`, handled by EditorColumn).

import { invoke } from "@tauri-apps/api/core";
import { app, openFile } from "./state.svelte";

export interface Part {
  lib: string;
  file: string;
  name: string;
  kind: "module" | "function" | "part";
  params: string;
  doc: string;
  line: number;
  includes: string[];
  call: string;
  /** Catalog (Fasteners, Motors, …), from the backend's hard-coded sorter. */
  category?: string;
}

export interface Featured {
  id: string;
  lib: string;
  lib_name: string;
  title: string;
  tags: string[];
  about: string;
  needs: string;
  includes: string[];
  code: string;
  installed: boolean;
}

export interface Snippet {
  id: string;
  lang: "cpp" | "python" | "openscad";
  title: string;
  tags: string[];
  about: string;
  needs: string;
  code: string;
}

export interface PioLib {
  owner: string;
  name: string;
  version: string;
  description: string;
  license: string;
  stars: number;
  spec: string;
}

export interface NoteTemplate {
  id: string;
  title: string;
  description: string;
  folder: string;
  name: string;
  builtin: boolean;
}

export interface Framework {
  id: string;
  title: string;
  description: string;
  creates: string[];
}

/** An include in the project's .scad files that no installed library provides (`library_missing_includes`). */
export interface MissingInclude {
  include: string;
  files: string[];
  /** Catalog id of the library that provides it, when known (installable). */
  lib: string | null;
  lib_name: string | null;
}

export interface TagEntry {
  tag: string;
  count: number;
  notes: { file: string; line: number }[];
}

export const libraryApi = {
  parts: (query: string, lib: string | null, category: string | null = null) =>
    invoke<{ libs: { dir: string; count: number; location: string }[]; parts: Part[]; total: number; categories?: { name: string; count: number }[] }>("library_scad_parts", { query, lib, category }),
  featured: (query: string) => invoke<Featured[]>("library_scad_featured", { query }),
  preview: (includes: string[], code: string) => invoke<string>("library_scad_preview", { includes, code }),
  newScad: (name: string, includes: string[], code: string) => invoke<string>("library_new_scad", { name, includes, code }),
  missingIncludes: () => invoke<MissingInclude[]>("library_missing_includes"),
  snippets: (query: string, lang: string | null) => invoke<Snippet[]>("library_snippets", { query, lang }),
  pioSearch: (query: string) => invoke<PioLib[]>("library_pio_search", { query }),
  pioEnvs: () => invoke<{ file: string | null; envs: string[] }>("library_pio_envs"),
  pioAdd: (spec: string, env: string | null) => invoke<string>("library_pio_add", { spec, env }),
  projectTemplates: () => invoke<{ id: string; name: string; about: string }[]>("project_templates"),
  noteTemplates: () => invoke<NoteTemplate[]>("notes_templates"),
  notePreview: (id: string, title: string) => invoke<string>("notes_template_preview", { id, title }),
  noteCreate: (id: string, title: string, folder: string | null) => invoke<{ path: string; existed: boolean }>("notes_create", { id, title, folder }),
  daily: () => invoke<{ path: string; existed: boolean }>("notes_daily"),
  frameworks: () => invoke<Framework[]>("notes_frameworks"),
  frameworkApply: (id: string) => invoke<string[]>("notes_framework_apply", { id }),
  tags: () => invoke<TagEntry[]>("notes_tags"),
};

/** What the Library column should show when opened from elsewhere (a #tag click). */
export const library = $state<{ tab: "cad" | "code" | "notes" | "containers"; tag: string | null }>({ tab: "cad", tag: null });

const EXT: Record<string, RegExp> = {
  openscad: /\.scad$/i,
  cpp: /\.(ino|cpp|cc|c|h|hpp)$/i,
  python: /\.py$/i,
};

/** The editor a piece should go into: the focused one if it fits, else the most recent that does. */
export function targetEditor(lang: keyof typeof EXT): string | null {
  const re = EXT[lang];
  const cols = app.columns;
  const focused = cols[app.focused];
  if (focused?.kind === "editor" && re.test(focused.path)) return focused.path;
  for (let i = cols.length - 1; i >= 0; i--) {
    const c = cols[i];
    if (c.kind === "editor" && re.test(c.path)) return c.path;
  }
  return null;
}

export interface InsertDetail {
  path: string;
  text: string;
  includes?: string[];
  handled?: boolean;
}

/** Ask the editor showing `path` to insert `text` at its cursor (and any missing includes at the top). */
export async function insertInto(path: string, text: string, includes: string[] = []): Promise<boolean> {
  if (!app.columns.some((c) => c.kind === "editor" && c.path === path)) openFile(path);
  // The editor may still be mounting: retry for a few seconds.
  for (let i = 0; i < 20; i++) {
    const detail: InsertDetail = { path, text, includes };
    window.dispatchEvent(new CustomEvent("mn:insert", { detail }));
    if (detail.handled) return true;
    await new Promise((r) => setTimeout(r, 150));
  }
  return false;
}

/** The key of an include-like line: OpenSCAD `include/use <p>`, C `#include <p>`, Python `import`/`from … import`. */
export function includePath(line: string): string | null {
  const t = line.trim();
  return (
    /^(?:include|use)\s*<([^>]+)>/.exec(t)?.[1]?.trim() ??
    /^#\s*include\s*[<"]([^>"]+)[>"]/.exec(t)?.[1]?.trim() ??
    (/^(?:import\s+[\w.]+(?:\s+as\s+\w+)?(?:\s*,\s*[\w.]+)*|from\s+[\w.]+\s+import\s+[^#]+)$/.test(t) ? t.replace(/\s+/g, " ") : null)
  );
}

/** A snippet's leading include/import lines, separated from its body. */
export function splitIncludes(code: string): { includes: string[]; body: string } {
  const lines = code.split("\n");
  const includes: string[] = [];
  let i = 0;
  for (; i < lines.length; i++) {
    if (includePath(lines[i])) includes.push(lines[i].trimEnd());
    else if (lines[i].trim()) break;
  }
  return { includes, body: lines.slice(i).join("\n").replace(/^\n+/, "") };
}

/** Edits for inserting: missing includes go after the leading include block, the text at `cursor`. */
export function insertionChanges(doc: string, cursor: number, text: string, includes: string[]): { from: number; insert: string }[] {
  const have = new Set(doc.split("\n").map(includePath).filter((p): p is string => !!p));
  const missing = includes.filter((l) => {
    const p = includePath(l);
    return !p || !have.has(p);
  });
  const changes: { from: number; insert: string }[] = [];
  // The leading block of include/use lines (comments and blank lines allowed in it) ends at `pos`.
  let pos = 0;
  let offset = 0;
  let headerEnd = 0;
  for (const line of doc.split("\n")) {
    const t = line.trim();
    const end = Math.min(offset + line.length + 1, doc.length);
    if (includePath(line)) pos = end;
    else if (t && !t.startsWith("//") && !t.startsWith("#") && !t.startsWith("/*") && !t.startsWith("*")) break;
    headerEnd = end;
    offset = end;
  }
  // A cursor at the top or inside that block (a file just opened) means "add it at the end".
  if (doc.trim() && cursor <= Math.max(pos, headerEnd === doc.length ? 0 : headerEnd)) cursor = doc.length;
  if (missing.length) {
    const block = missing.join("\n") + "\n" + (pos === 0 ? "\n" : "");
    changes.push({ from: pos, insert: pos > 0 && !doc.slice(0, pos).endsWith("\n") ? "\n" + block : block });
  }
  const before = doc.slice(0, cursor);
  // Appended code gets a blank line before it; elsewhere it just starts on its own line.
  const atEnd = cursor === doc.length && doc.trim() !== "";
  const lead = atEnd ? (before.endsWith("\n\n") ? "" : before.endsWith("\n") ? "\n" : "\n\n") : before && !before.endsWith("\n") ? "\n" : "";
  changes.push({ from: cursor, insert: lead + text.replace(/\n?$/, "\n") });
  return changes;
}
