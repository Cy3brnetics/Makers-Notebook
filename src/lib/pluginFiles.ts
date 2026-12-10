// Plugin file associations (ADR 0026 `contributes.files`): which active
// plugin column should show a file. `ext` lists extensions (without the dot),
// `match` is a regular expression on the project-relative path; when both are
// given both must match.
import type { Contributes, PluginView } from "./plugins.svelte";

type FileDef = Contributes["files"][number];

export interface FileTarget {
  plugin: string;
  column: string;
  title: string;
}

function regex(pattern: string): RegExp | null {
  // Manifests use Rust regex syntax; a leading (?i) is the common flag.
  const ci = pattern.startsWith("(?i)");
  try {
    return new RegExp(ci ? pattern.slice(4) : pattern, ci ? "i" : "");
  } catch {
    return null;
  }
}

export function fileMatches(def: FileDef, path: string): boolean {
  const exts = def.ext.map((e) => e.replace(/^\./, "").toLowerCase()).filter(Boolean);
  if (!exts.length && !def.match) return false;
  const name = path.split("/").pop() ?? path;
  const dot = name.lastIndexOf(".");
  if (exts.length && (dot < 0 || !exts.includes(name.slice(dot + 1).toLowerCase()))) return false;
  if (def.match) return regex(def.match)?.test(path) ?? false;
  return true;
}

/** The first active plugin whose association matches `path`. */
export function pluginForFile(path: string, list: Pick<PluginView, "id" | "state" | "contributes">[]): FileTarget | null {
  for (const p of list) {
    if (p.state.state !== "approved" && p.state.state !== "dev_mode") continue;
    for (const f of p.contributes?.files ?? []) {
      const col = p.contributes?.columns.find((c) => c.id === f.column);
      if (col && fileMatches(f, path)) return { plugin: p.id, column: col.id, title: col.title };
    }
  }
  return null;
}
