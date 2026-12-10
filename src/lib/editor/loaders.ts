// On-demand grammars (§2.5 R14): each lazy language is its own chunk,
// fetched once. The editor, Markdown fences and rendered code blocks share
// the same cache, so a grammar loaded for one is ready for the others.
import { type Extension } from "@codemirror/state";
import { Language, LanguageSupport, StreamLanguage, syntaxHighlighting } from "@codemirror/language";
import { lazyHighlight } from "./highlight";
import type { LanguageId, LazyLanguageId } from "./languages";

const LAZY: Record<LazyLanguageId, () => Promise<Extension>> = {
  rust: () => import("@codemirror/lang-rust").then((m) => m.rust()),
  javascript: () => import("@codemirror/lang-javascript").then((m) => m.javascript()),
  jsx: () => import("@codemirror/lang-javascript").then((m) => m.javascript({ jsx: true })),
  typescript: () => import("@codemirror/lang-javascript").then((m) => m.javascript({ typescript: true })),
  tsx: () => import("@codemirror/lang-javascript").then((m) => m.javascript({ jsx: true, typescript: true })),
  svelte: () => import("@replit/codemirror-lang-svelte").then((m) => m.svelte()),
  css: () => import("@codemirror/lang-css").then((m) => m.css()),
  html: () => import("@codemirror/lang-html").then((m) => m.html()),
  json: () => import("@codemirror/lang-json").then((m) => m.json()),
  yaml: () => import("@codemirror/lang-yaml").then((m) => m.yaml()),
  python: () => import("@codemirror/lang-python").then((m) => m.python()),
  toml: () => import("@codemirror/legacy-modes/mode/toml").then((m) => StreamLanguage.define(m.toml)),
  shell: () => import("@codemirror/legacy-modes/mode/shell").then((m) => StreamLanguage.define(m.shell)),
  php: () => import("@codemirror/lang-php").then((m) => m.php()),
  go: () => import("@codemirror/legacy-modes/mode/go").then((m) => StreamLanguage.define(m.go)),
  sql: () => import("@codemirror/legacy-modes/mode/sql").then((m) => StreamLanguage.define(m.standardSQL)),
  xml: () => import("@codemirror/legacy-modes/mode/xml").then((m) => StreamLanguage.define(m.xml)),
  java: () => import("@codemirror/legacy-modes/mode/clike").then((m) => StreamLanguage.define(m.java)),
  kotlin: () => import("@codemirror/legacy-modes/mode/clike").then((m) => StreamLanguage.define(m.kotlin)),
  csharp: () => import("@codemirror/legacy-modes/mode/clike").then((m) => StreamLanguage.define(m.csharp)),
  scala: () => import("@codemirror/legacy-modes/mode/clike").then((m) => StreamLanguage.define(m.scala)),
  dart: () => import("@codemirror/legacy-modes/mode/clike").then((m) => StreamLanguage.define(m.dart)),
  swift: () => import("@codemirror/legacy-modes/mode/swift").then((m) => StreamLanguage.define(m.swift)),
  lua: () => import("@codemirror/legacy-modes/mode/lua").then((m) => StreamLanguage.define(m.lua)),
  perl: () => import("@codemirror/legacy-modes/mode/perl").then((m) => StreamLanguage.define(m.perl)),
  ruby: () => import("@codemirror/legacy-modes/mode/ruby").then((m) => StreamLanguage.define(m.ruby)),
  r: () => import("@codemirror/legacy-modes/mode/r").then((m) => StreamLanguage.define(m.r)),
  julia: () => import("@codemirror/legacy-modes/mode/julia").then((m) => StreamLanguage.define(m.julia)),
  haskell: () => import("@codemirror/legacy-modes/mode/haskell").then((m) => StreamLanguage.define(m.haskell)),
  erlang: () => import("@codemirror/legacy-modes/mode/erlang").then((m) => StreamLanguage.define(m.erlang)),
  clojure: () => import("@codemirror/legacy-modes/mode/clojure").then((m) => StreamLanguage.define(m.clojure)),
  groovy: () => import("@codemirror/legacy-modes/mode/groovy").then((m) => StreamLanguage.define(m.groovy)),
  scss: () => import("@codemirror/legacy-modes/mode/css").then((m) => StreamLanguage.define(m.sCSS)),
  less: () => import("@codemirror/legacy-modes/mode/css").then((m) => StreamLanguage.define(m.less)),
  sass: () => import("@codemirror/legacy-modes/mode/sass").then((m) => StreamLanguage.define(m.sass)),
  dockerfile: () => import("@codemirror/legacy-modes/mode/dockerfile").then((m) => StreamLanguage.define(m.dockerFile)),
  nginx: () => import("@codemirror/legacy-modes/mode/nginx").then((m) => StreamLanguage.define(m.nginx)),
  powershell: () => import("@codemirror/legacy-modes/mode/powershell").then((m) => StreamLanguage.define(m.powerShell)),
  protobuf: () => import("@codemirror/legacy-modes/mode/protobuf").then((m) => StreamLanguage.define(m.protobuf)),
  cmake: () => import("@codemirror/legacy-modes/mode/cmake").then((m) => StreamLanguage.define(m.cmake)),
  diff: () => import("@codemirror/legacy-modes/mode/diff").then((m) => StreamLanguage.define(m.diff)),
  ini: () => import("@codemirror/legacy-modes/mode/properties").then((m) => StreamLanguage.define(m.properties)),
  verilog: () => import("@codemirror/legacy-modes/mode/verilog").then((m) => StreamLanguage.define(m.verilog)),
  vhdl: () => import("@codemirror/legacy-modes/mode/vhdl").then((m) => StreamLanguage.define(m.vhdl)),
  asm: () => import("@codemirror/legacy-modes/mode/gas").then((m) => StreamLanguage.define(m.gas)),
  matlab: () => import("@codemirror/legacy-modes/mode/octave").then((m) => StreamLanguage.define(m.octave)),
  fortran: () => import("@codemirror/legacy-modes/mode/fortran").then((m) => StreamLanguage.define(m.fortran)),
  pascal: () => import("@codemirror/legacy-modes/mode/pascal").then((m) => StreamLanguage.define(m.pascal)),
  tcl: () => import("@codemirror/legacy-modes/mode/tcl").then((m) => StreamLanguage.define(m.tcl)),
  scheme: () => import("@codemirror/legacy-modes/mode/scheme").then((m) => StreamLanguage.define(m.scheme)),
  ocaml: () => import("@codemirror/legacy-modes/mode/mllike").then((m) => StreamLanguage.define(m.oCaml)),
  fsharp: () => import("@codemirror/legacy-modes/mode/mllike").then((m) => StreamLanguage.define(m.fSharp)),
  vb: () => import("@codemirror/legacy-modes/mode/vb").then((m) => StreamLanguage.define(m.vb)),
};

export function isLazyLanguage(id: LanguageId): id is LazyLanguageId {
  return Object.hasOwn(LAZY, id);
}

/** The grammar's own extension (a LanguageSupport or a StreamLanguage). */
const raw = new Map<LazyLanguageId, Promise<Extension>>();
/** Languages that have arrived, for synchronous use. */
const ready = new Map<LazyLanguageId, Language>();

/** The Language inside a grammar extension. */
export function languageOf(ext: Extension): Language | null {
  if (ext instanceof LanguageSupport) return ext.language;
  if (ext instanceof Language) return ext;
  return null;
}

/** Fetch a grammar once; later calls share the promise. A failed fetch is retried next time. */
export function loadRawLanguage(id: LazyLanguageId): Promise<Extension> {
  let p = raw.get(id);
  if (!p) {
    p = LAZY[id]().then((ext) => {
      const lang = languageOf(ext);
      if (lang) ready.set(id, lang);
      return ext;
    });
    p.catch(() => raw.delete(id));
    raw.set(id, p);
  }
  return p;
}

/** The grammar's Language if it has loaded already, else null. */
export function loadedLanguage(id: LazyLanguageId): Language | null {
  return ready.get(id) ?? null;
}

/** The grammar wrapped as LanguageSupport (for Markdown's nested code). */
export async function loadSupport(id: LazyLanguageId): Promise<LanguageSupport> {
  const ext = await loadRawLanguage(id);
  if (ext instanceof LanguageSupport) return ext;
  const lang = languageOf(ext);
  if (!lang) throw new Error(`No language in the ${id} grammar`);
  return new LanguageSupport(lang);
}

const withStyle = new Map<LazyLanguageId, Promise<Extension>>();

/** The editor extension for a lazy grammar: the grammar plus the extra colours it needs. */
export function loadLanguage(id: LazyLanguageId): Promise<Extension> {
  let p = withStyle.get(id);
  if (!p) {
    // The extra style rides along so the eager grammars keep their exact colours.
    p = loadRawLanguage(id).then((lang) => [lang, syntaxHighlighting(lazyHighlight)]);
    p.catch(() => withStyle.delete(id));
    withStyle.set(id, p);
  }
  return p;
}
