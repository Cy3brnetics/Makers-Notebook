// Formatting: beautify (readable) and minify (for shipping) per language.
// Real formatters run when installed (the backend has the allow-list); the
// built-ins work everywhere, including the browser version.

import type { LanguageId } from "../editor";
import { beautify, minify, type Flavor } from "./clike";
import { beautifyJson, minifyJson } from "./json";
import { beautifyMarkup, minifyMarkup } from "./xml";

export type FormatAction = "beautify" | "minify";

export interface FormatTool {
  id: string;
  label: string;
  kind: "builtin" | "external";
}

/** External tools the backend knows, by language and action (first available wins). */
export const EXTERNAL: Partial<Record<LanguageId, Partial<Record<FormatAction, string[]>>>> = {
  rust: { beautify: ["rustfmt"] },
  cpp: { beautify: ["clang-format"] },
  java: { beautify: ["clang-format"] },
  csharp: { beautify: ["clang-format"] },
  protobuf: { beautify: ["clang-format"] },
  javascript: { beautify: ["prettier", "biome", "clang-format"], minify: ["esbuild", "terser"] },
  jsx: { beautify: ["prettier", "biome"], minify: ["esbuild"] },
  typescript: { beautify: ["prettier", "biome", "clang-format"], minify: ["esbuild"] },
  tsx: { beautify: ["prettier", "biome"], minify: ["esbuild"] },
  css: { beautify: ["prettier", "biome"], minify: ["esbuild"] },
  scss: { beautify: ["prettier"] },
  less: { beautify: ["prettier"] },
  html: { beautify: ["prettier"] },
  svelte: { beautify: ["prettier"] },
  yaml: { beautify: ["prettier"] },
  markdown: { beautify: ["prettier"] },
  json: { beautify: [], minify: [] },
  xml: { beautify: ["xmllint"], minify: [] },
  python: { beautify: ["ruff", "black"] },
  go: { beautify: ["gofmt"] },
  shell: { beautify: ["shfmt"], minify: ["shfmt"] },
  toml: { beautify: ["taplo"] },
  lua: { beautify: ["stylua"] },
  sql: { beautify: ["sqlformat"] },
  php: { minify: ["php"] },
};

const BUILTIN_FLAVOR: Partial<Record<LanguageId, Flavor>> = {
  php: "php",
  javascript: "js", jsx: "js", typescript: "js", tsx: "js",
  css: "css", scss: "css", less: "css",
  cpp: "c", java: "c", csharp: "c", kotlin: "c", go: "c", rust: "c", swift: "c", dart: "c", scala: "c", groovy: "c", protobuf: "c",
};

/** Built-in minify only where it is safe and useful for shipping. */
const BUILTIN_MINIFY = new Set<LanguageId>(["php", "javascript", "jsx", "typescript", "tsx", "css", "scss", "less", "json", "xml", "html"]);

export function builtinAvailable(lang: LanguageId, action: FormatAction): boolean {
  if (lang === "json" || lang === "xml" || lang === "html") return true;
  if (action === "minify") return BUILTIN_MINIFY.has(lang);
  return !!BUILTIN_FLAVOR[lang];
}

/** Tools for a language and action, best first. `installed` is what the backend found on PATH. */
export function toolsFor(lang: LanguageId, action: FormatAction, installed: ReadonlySet<string>): FormatTool[] {
  const out: FormatTool[] = [];
  for (const id of EXTERNAL[lang]?.[action] ?? []) if (installed.has(id)) out.push({ id, label: id === "php" ? "php -w" : id, kind: "external" });
  if (builtinAvailable(lang, action)) out.push({ id: "builtin", label: "built-in", kind: "builtin" });
  return out;
}

/** Run a built-in formatter. Throws with a readable message on input it cannot handle. */
export function runBuiltin(lang: LanguageId, action: FormatAction, text: string, indent = "    "): string {
  if (lang === "json") return action === "minify" ? minifyJson(text) : beautifyJson(text, indent.length >= 4 ? "  " : indent);
  if (lang === "xml" || lang === "html") return action === "minify" ? minifyMarkup(text, lang === "html") : beautifyMarkup(text, lang === "html");
  const flavor = BUILTIN_FLAVOR[lang];
  if (!flavor) throw new Error(`no built-in formatter for this language`);
  return action === "minify" ? minify(text, flavor) : beautify(text, flavor, indent);
}

/** The file's own indent: tabs, or the most common step between space indents (falls back to 4 spaces). */
export function detectIndent(text: string, fallback = "    "): string {
  let tabs = 0;
  let spaced = 0;
  const steps = new Map<number, number>();
  let prev = 0;
  for (const line of text.split("\n").slice(0, 2000)) {
    if (!line.trim()) continue;
    const m = /^[ \t]*/.exec(line)![0];
    if (m.startsWith("\t")) {
      tabs++;
      continue;
    }
    const n = m.length;
    if (n > 0) spaced++;
    const d = Math.abs(n - prev);
    if (d >= 2 && d <= 8) steps.set(d, (steps.get(d) ?? 0) + 1);
    prev = n;
  }
  if (tabs > spaced) return "\t";
  let best = 0;
  let count = 0;
  for (const [d, c] of steps) if (c > count || (c === count && d < best)) [best, count] = [d, c];
  return best ? " ".repeat(best) : fallback;
}

/** `src/app.js` → `src/app.min.js` (and back for un-minifying copies). */
export function minPath(path: string): string {
  const m = /^(.*?)(\.[^./\\]+)$/.exec(path);
  return m ? `${m[1]}.min${m[2]}` : `${path}.min`;
}

export function formatBytes(n: number): string {
  return n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1024 / 1024).toFixed(2)} MB`;
}

/** gzip size, as a server would ship it (null where CompressionStream is missing). */
export async function gzipSize(text: string): Promise<number | null> {
  if (typeof CompressionStream === "undefined") return null;
  const stream = new Blob([text]).stream().pipeThrough(new CompressionStream("gzip"));
  return (await new Response(stream).arrayBuffer()).byteLength;
}
