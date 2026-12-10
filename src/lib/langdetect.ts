// Language detection for the editor: the file name first, then what the text
// itself says (shebang, editor modeline, unmistakable openings), so a script
// without an extension or a PHP file saved as .txt still highlights and formats.

// The language table lives in ./editor/languages.ts (no CodeMirror), so this
// module stays light and the editor can use it without an import cycle.
import { LANGUAGE_NAMES, languageFor, type LanguageId } from "./editor/languages";

export type DetectedBy = "extension" | "shebang" | "modeline" | "content" | "override" | "none";

export interface Detection {
  id: LanguageId;
  by: DetectedBy;
}

const INTERPRETERS: [RegExp, LanguageId][] = [
  [/^(python[0-9.]*|pypy[0-9]*)$/, "python"],
  [/^(node|nodejs|deno|bun|qjs)$/, "javascript"],
  [/^(ts-node|tsx)$/, "typescript"],
  [/^(bash|sh|zsh|dash|ksh|ash|fish)$/, "shell"],
  [/^php[0-9.]*$/, "php"],
  [/^ruby[0-9.]*$/, "ruby"],
  [/^perl[0-9.]*$/, "perl"],
  [/^lua(jit|[0-9.]*)$/, "lua"],
  [/^(Rscript)$/, "r"],
  [/^julia$/, "julia"],
  [/^(pwsh|powershell)$/, "powershell"],
  [/^(tclsh|wish)$/, "tcl"],
  [/^(groovy)$/, "groovy"],
];

/** `#!/usr/bin/env python3 -u` → python. */
export function fromShebang(firstLine: string): LanguageId | null {
  const m = /^#!\s*(\S+)(.*)$/.exec(firstLine);
  if (!m) return null;
  let prog = m[1].split("/").pop() ?? "";
  if (prog === "env") prog = (m[2].trim().split(/\s+/).find((a) => !a.startsWith("-")) ?? "").split("/").pop() ?? "";
  for (const [re, id] of INTERPRETERS) if (re.test(prog)) return id;
  return null;
}

const ALIASES: Record<string, LanguageId> = {
  py: "python", python: "python", js: "javascript", javascript: "javascript", ts: "typescript", typescript: "typescript",
  sh: "shell", bash: "shell", zsh: "shell", shell: "shell", php: "php", rb: "ruby", ruby: "ruby", pl: "perl", perl: "perl",
  c: "cpp", cpp: "cpp", "c++": "cpp", arduino: "cpp", rust: "rust", rs: "rust", go: "go", golang: "go", sql: "sql", xml: "xml",
  html: "html", css: "css", json: "json", yaml: "yaml", yml: "yaml", toml: "toml", lua: "lua", java: "java", kotlin: "kotlin",
  cs: "csharp", csharp: "csharp", markdown: "markdown", md: "markdown", dockerfile: "dockerfile", nginx: "nginx", ini: "ini",
  conf: "ini", dosini: "ini", cmake: "cmake", diff: "diff", verilog: "verilog", vhdl: "vhdl", asm: "asm", r: "r", julia: "julia",
  haskell: "haskell", scheme: "scheme", lisp: "scheme", ocaml: "ocaml", swift: "swift", scss: "scss", less: "less",
};

/** vim `ft=`/`filetype=` or emacs `-*- mode: x -*-` in the first or last few lines. */
export function fromModeline(text: string): LanguageId | null {
  const lines = text.split("\n");
  const probe = [...lines.slice(0, 5), ...lines.slice(-5)];
  for (const l of probe) {
    const vim = /\b(?:vim?|ex):.*?\b(?:ft|filetype|syntax)=([\w+#-]+)/.exec(l);
    const emacs = /-\*-.*?(?:mode:\s*)?([\w+#-]+)\s*(?:;.*)?-\*-/.exec(l);
    const key = (vim?.[1] ?? emacs?.[1] ?? "").toLowerCase();
    if (key && Object.hasOwn(ALIASES, key)) return ALIASES[key];
  }
  return null;
}

/** Openings that can only be one language. Conservative on purpose. */
export function fromContent(text: string): LanguageId | null {
  const head = text.slice(0, 4000);
  const t = head.trimStart();
  if (/^<\?php\b/i.test(t) || /<\?php\s/.test(head)) return "php";
  if (/^<\?xml\b/i.test(t)) return "xml";
  if (/^<!doctype html/i.test(t) || /^<html[\s>]/i.test(t)) return "html";
  if (/^<svg[\s>]/i.test(t)) return "xml";
  if ((t.startsWith("{") || t.startsWith("[")) && text.length < 2_000_000) {
    try {
      JSON.parse(text);
      return "json";
    } catch {
      // not JSON
    }
  }
  if (/^---\s*\n[\s\S]*?\n(---|\.\.\.)\s*(\n|$)/.test(t) && /^[\w-]+:\s/m.test(t)) return "yaml";
  if (/^\s*#include\s*[<"]/m.test(head) || /^\s*void\s+(setup|loop)\s*\(\s*\)/m.test(head)) return "cpp";
  if (/^\s*package\s+\w+\s*$/m.test(head) && /^\s*func\s+\w*\s*\(/m.test(head)) return "go";
  if (/^\s*(use\s+(std|crate|super)::|fn\s+main\s*\(\s*\))/m.test(head)) return "rust";
  if (/^\s*(def\s+\w+\(.*\)\s*(->\s*[\w\[\], .]+)?:|from\s+[\w.]+\s+import\s|import\s+\w+(\s+as\s+\w+)?\s*$)/m.test(head) && !/[{};]\s*$/m.test(head)) return "python";
  if (/^\s*(SELECT\s.+\sFROM|CREATE\s+(TABLE|INDEX|VIEW)|INSERT\s+INTO|ALTER\s+TABLE)\b/im.test(head)) return "sql";
  if (/^\s*FROM\s+\S+(\s+AS\s+\w+)?\s*$/m.test(head) && /^\s*(RUN|CMD|ENTRYPOINT|COPY|WORKDIR)\s/m.test(head)) return "dockerfile";
  if (/^diff --git |^--- a\/.*\n\+\+\+ b\//m.test(head)) return "diff";
  return null;
}

/** The language for a file: its name if that is telling, else what the text says. */
export function detectLanguage(path: string, text: string): Detection {
  const byName = languageFor(path);
  if (byName !== "plain") return { id: byName, by: "extension" };
  const first = text.slice(0, 300).split("\n", 1)[0] ?? "";
  const sb = fromShebang(first);
  if (sb) return { id: sb, by: "shebang" };
  const ml = fromModeline(text);
  if (ml) return { id: ml, by: "modeline" };
  const ct = fromContent(text);
  if (ct) return { id: ct, by: "content" };
  return { id: "plain", by: "none" };
}

// ---- per-file overrides (the chip's menu), kept on this device

const KEY = "mn.langOverride.v1";

function overrides(): Record<string, LanguageId> {
  try {
    return JSON.parse(localStorage.getItem(KEY) ?? "{}") as Record<string, LanguageId>;
  } catch {
    return {};
  }
}

export function overrideFor(path: string): LanguageId | null {
  const id = overrides()[path];
  return id && Object.hasOwn(LANGUAGE_NAMES, id) ? id : null;
}

export function setOverride(path: string, id: LanguageId | null): void {
  const o = overrides();
  if (id) o[path] = id;
  else delete o[path];
  try {
    localStorage.setItem(KEY, JSON.stringify(o));
  } catch {
    // storage unavailable: the choice lasts for this session only
  }
}

/** Detection with the user's override applied. */
export function resolveLanguage(path: string, text: string): Detection {
  const o = overrideFor(path);
  return o ? { id: o, by: "override" } : detectLanguage(path, text);
}

/**
 * Languages offered in the chip's menu, grouped for a short list. "Plain text"
 * means no colours; "Standard syntax" is what files no grammar knows get.
 */
export const COMMON_LANGUAGES: LanguageId[] = [
  "text", "plain", "markdown", "cpp", "rust", "python", "javascript", "typescript", "php", "go", "java", "csharp", "kotlin",
  "html", "css", "scss", "json", "yaml", "toml", "xml", "sql", "shell", "powershell", "lua", "ruby", "perl", "swift",
  "dockerfile", "ini", "cmake", "verilog", "vhdl", "asm", "matlab", "r", "julia", "haskell", "diff", "scad",
];
