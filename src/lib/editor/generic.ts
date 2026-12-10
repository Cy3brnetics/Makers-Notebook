// Standard-syntax highlighting: a hand-written tokenizer for files no grammar
// knows (and Markdown fences with an unknown info string). It colours what
// most languages share: strings, numbers with engineering suffixes, comments
// (styles guessed from the file name and the text), keywords, calls, types,
// constants, decorators, directives, `key = value` lines, `[sections]`, URLs,
// paths and `$VARS`.
//
// Safe on huge or minified input: every regex is anchored or bounded, single
// lines are scanned once, and nothing past MAX_LINE characters of a line is
// tokenized (CodeMirror also stops at 10 000).
import { StreamLanguage, type Language, type StreamParser } from "@codemirror/language";
import { genericTags } from "./highlight";

export interface CommentStyle {
  /** Markers that start a comment at the start of a line or after whitespace. */
  readonly line: readonly string[];
  /** Open/close pairs for block comments. */
  readonly block: readonly (readonly [string, string])[];
  /** Markers that count only at the start of a line, after indentation. */
  readonly lineStart: readonly string[];
}

export interface GenericOptions extends CommentStyle {
  /** Mostly sentences: no keywords, single quotes or punctuation colours. */
  readonly prose: boolean;
  /** `<tag attr="x">` markup. */
  readonly markup: boolean;
  /** TeX `\commands`. */
  readonly tex: boolean;
}

/** The language name, as `state.facet(language).name` reports it. */
export const GENERIC_NAME = "generic";

type Stream = Parameters<StreamParser<GenericState>["token"]>[0];

interface GenericState {
  /** Closing marker of an open multi-line comment or string. */
  close: string | null;
  inComment: boolean;
  /** Depth of nestable block comments ((* *), {- -}). */
  depth: number;
  /** Current line, 0-based (for the shebang). */
  line: number;
  /** A significant token has been read on this line. */
  seen: boolean;
  /** Tokens read since a `key =` / `key:` on this line (0: not in a value). */
  value: number;
  /** The next identifier names a function ("fn") or a type ("type"). */
  def: "" | "fn" | "type";
  /** Inside a markup tag; `tagName` until its name has been read. */
  tag: boolean;
  tagName: boolean;
  /** After `#include`: the next `<…>` is a file name. */
  include: boolean;
}

const MAX_LINE = 20_000;
/** `st.value` on the first token after `key =` (key 1, delimiter 2). */
const FIRST_VALUE = 3;
/** Longest single-line string or tag scanned for its closing quote. */
const MAX_SCAN = 4_000;
/** Text sampled to guess comment styles and modes. */
const SAMPLE = 64 * 1024;

// ---- comment styles by file name, extension or fence info string

const style = (line: string[], block: [string, string][] = [], lineStart: string[] = []): CommentStyle => ({ line, block, lineStart });
const C = style(["//"], [["/*", "*/"]]);
const SLASH = style(["//"]);
const CBLOCK = style([], [["/*", "*/"]]);
const HASH = style(["#"]);
const HASH_C = style(["#", "//"], [["/*", "*/"]]);
const HASH_SEMI = style(["#", ";"]);
const SEMI = style([";"]);
const DASH = style(["--"]);
const HS = style(["--"], [["{-", "-}"]]);
const PCT = style(["%"]);
const ML = style([], [["(*", "*)"]]);
const XML = style([], [["<!--", "-->"]]);
const BATCH = style([], [], ["REM", "::"]);
const GCODE = style([";"], [["(", ")"]]);
const SPICE = style([";"], [], ["*"]);
const LISP = style([";"], [["#|", "|#"]]);
const TEMPLATE = style([], [["{{!--", "--}}"], ["{{!", "}}"], ["{#", "#}"], ["<!--", "-->"]]);
const NONE = style([]);

const BY_NAME: Record<string, CommentStyle> = {
  // // and /* */
  zig: SLASH, odin: C, d: C, glsl: C, vert: C, frag: C, geom: C, comp: C, hlsl: C, wgsl: C, metal: C, cu: C, cuh: C,
  sol: C, move: C, cairo: C, gleam: SLASH, hare: SLASH, vala: C, c3: C, jai: C, pony: C, chpl: C, qml: C, prisma: SLASH,
  kdl: C, ron: C, dts: C, dtsi: C, overlay: C, pov: C, jscad: C, strings: C, xcconfig: SLASH, pbxproj: C, sbt: C,
  fbs: C, cue: C, jlink: C, ld: CBLOCK, lds: CBLOCK, step: CBLOCK, stp: CBLOCK, java: C, js: C, ts: C, cs: C,
  // #
  nim: HASH, nims: HASH, nimble: HASH, cr: HASH, ex: HASH, exs: HASH, gd: HASH, coffee: HASH, mk: HASH, mak: HASH,
  make: HASH, makefile: HASH, gnumakefile: HASH, awk: HASH, sed: HASH, gitignore: HASH, gitattributes: HASH,
  dockerignore: HASH, npmignore: HASH, desktop: HASH, po: HASH, pot: HASH, graphql: HASH, gql: HASH, bzl: HASH,
  bazel: HASH, build: HASH, star: HASH, gn: HASH, gni: HASH, meson: HASH, ninja: HASH, spec: HASH, ebuild: HASH,
  eclass: HASH, kv: HASH, pro: HASH, pri: HASH, obj: HASH, mtl: HASH, m3u: HASH, fish: HASH, janet: HASH, roc: HASH,
  gdb: HASH, gdbinit: HASH, pyx: HASH, pxd: HASH, exp: HASH, expect: HASH, tmux: HASH, wiring: HASH, pinout: HASH,
  requirements: HASH, procfile: HASH, gemfile: HASH, capnp: HASH, nix: style(["#"], [["/*", "*/"]]),
  service: HASH_SEMI, timer: HASH_SEMI, socket: HASH_SEMI, mount: HASH_SEMI, target: HASH_SEMI, npmrc: HASH_SEMI,
  hcl: HASH_C, tf: HASH_C, tfvars: HASH_C, nomad: HASH_C, http: HASH_C, rest: HASH_C, jsonnet: HASH_C, libsonnet: HASH_C, thrift: HASH_C,
  // ;
  gcode: GCODE, gco: GCODE, g: GCODE, nc: GCODE, ngc: GCODE, tap: GCODE, cnc: GCODE,
  el: LISP, elisp: LISP, emacs: LISP, lisp: LISP, cl: LISP, lsp: LISP, fnl: SEMI, ahk: style([";"], [["/*", "*/"]]),
  au3: SEMI, nsi: HASH_SEMI, nsh: HASH_SEMI, iss: style([";", "//"]), reg: SEMI, inf: SEMI, lst: SEMI, nasm: SEMI,
  cmm: SEMI, def: SEMI, drl: SEMI, xln: SEMI,
  spice: SPICE, cir: SPICE, sp: SPICE, ckt: SPICE, cmp: SPICE,
  // --
  ada: DASH, adb: DASH, ads: DASH, moon: DASH, hql: DASH, pig: DASH, cql: style(["--", "//"]),
  elm: HS, purs: HS, purescript: HS, idr: HS, agda: HS, dhall: HS, lean: style(["--"], [["/-", "-/"]]),
  applescript: style(["--", "#"], [["(*", "*)"]]),
  // %
  tex: PCT, latex: PCT, sty: PCT, cls: PCT, bib: PCT, dtx: PCT, ps: PCT, eps: PCT, math: PCT, katex: PCT,
  mermaid: style(["%%"]), mmd: style(["%%"]), flow: style(["%%"]), prolog: style(["%"], [["/*", "*/"]]),
  // (* *)
  sml: ML, sig: ML, fun: ML, thy: ML, coq: ML, obn: ML, mathematica: ML, wl: ML, nb: ML,
  // markup
  vue: style(["//"], [["<!--", "-->"], ["/*", "*/"]]), astro: style(["//"], [["<!--", "-->"], ["/*", "*/"]]),
  xaml: XML, ui: XML, qrc: XML, wxs: XML, wxl: XML, resx: XML, nuspec: XML, xib: XML, storyboard: XML, gpx: XML,
  kml: XML, dae: XML, svd: XML, mxml: XML, xliff: XML, xlf: XML, fxml: XML, liquid: XML, ejs: XML, erb: XML,
  hbs: TEMPLATE, handlebars: TEMPLATE, mustache: TEMPLATE, j2: TEMPLATE, jinja: TEMPLATE, jinja2: TEMPLATE, twig: TEMPLATE, njk: TEMPLATE,
  pug: style(["//-", "//"]), haml: style(["-#"]),
  // line-start only
  bat: BATCH, cmd: BATCH, btm: BATCH, vim: style([], [], ['"']), vimrc: style([], [], ['"']),
  rst: style([], [], [".."]), adoc: style([], [["////", "////"]], ["//"]), asciidoc: style([], [["////", "////"]], ["//"]),
  gbr: style([], [], ["G04"]), vbs: style(["'"], [], ["REM"]), vba: style(["'"], [], ["REM"]),
  cob: style(["*>"]), cbl: style(["*>"]), cobol: style(["*>"]), apl: style(["⍝"]), fth: style(["\\"], [["(", ")"]]), forth: style(["\\"], [["(", ")"]]),
  // no comments
  csv: NONE, tsv: NONE, hex: NONE, ihex: NONE, srec: NONE, stl: NONE, log: NONE, bom: NONE,
  kicad_pcb: NONE, kicad_sch: NONE, kicad_mod: NONE, kicad_sym: NONE, kicad_wks: NONE,
};
const MARKUP_NAMES = new Set(["vue", "astro", "xaml", "ui", "qrc", "wxs", "wxl", "resx", "nuspec", "xib", "storyboard", "gpx", "kml", "dae", "svd", "mxml", "xliff", "xlf", "fxml", "liquid", "ejs", "erb", "hbs", "handlebars", "mustache", "j2", "jinja", "jinja2", "twig", "njk"]);
const TEX_NAMES = new Set(["tex", "latex", "sty", "cls", "bib", "dtx", "math", "katex"]);

/** `src/a.Nim` → `nim`, `Makefile` → `makefile`, `nim` → `nim`. */
function nameKey(hint: string): string {
  const base = (hint.toLowerCase().split(/[\\/]/).pop() ?? "").trim();
  const dot = base.lastIndexOf(".");
  return dot >= 0 ? base.slice(dot + 1) : base;
}

/** Comment style for a file name, extension or fence info string, if known. */
export function commentsForName(hint: string): CommentStyle | null {
  const key = nameKey(hint);
  return key && Object.hasOwn(BY_NAME, key) ? BY_NAME[key] : null;
}

// ---- guessing from the text

const DIRECTIVE = /^#\s*(?:include|define|undef|ifdef|ifndef|if|elif|else|endif|pragma|error|warning|line|region|endregion|import|using)\b/;

interface Stats {
  slash: number; cblock: number; hash: number; directive: number; attr: number; dash: number; semi: number;
  pct: number; html: number; ml: number; hs: number; rem: number; shebang: boolean; cEnds: number;
  prose: number; code: number; nonEmpty: number;
}

function stats(sample: string): Stats {
  const s: Stats = { slash: 0, cblock: 0, hash: 0, directive: 0, attr: 0, dash: 0, semi: 0, pct: 0, html: 0, ml: 0, hs: 0, rem: 0, shebang: false, cEnds: 0, prose: 0, code: 0, nonEmpty: 0 };
  let start = 0;
  for (let n = 0; n < 400 && start <= sample.length; n++) {
    let end = sample.indexOf("\n", start);
    if (end < 0) end = sample.length;
    const line = sample.slice(start, Math.min(end, start + 2000));
    start = end + 1;
    const t = line.trimStart();
    if (!t) continue;
    s.nonEmpty++;
    const c0 = t[0];
    if (t.startsWith("//")) s.slash++;
    else if (t.startsWith("/*")) s.cblock++;
    else if (c0 === "#") {
      if (n === 0 && t.startsWith("#!")) s.shebang = true;
      else if (DIRECTIVE.test(t)) s.directive++;
      else if (t.startsWith("#[") || t.startsWith("#![")) s.attr++;
      else if (!t.startsWith("#{")) s.hash++;
    } else if (t.startsWith("--")) {
      if (/^--(?:\s|$|\[\[)/.test(t) && !/^-{3,}\s*$/.test(t)) s.dash++;
    } else if (c0 === ";") s.semi++;
    else if (c0 === "%") s.pct++;
    else if (t.startsWith("<!--")) s.html++;
    else if (t.startsWith("(*")) s.ml++;
    else if (t.startsWith("{-")) s.hs++;
    else if (/^@?rem(?:\s|$)/i.test(t) || t.startsWith("::")) s.rem++;
    // Prose or code?
    let words = 0, sym = 0, calls = 0, run = 0;
    const scan = Math.min(t.length, 300);
    for (let i = 0; i < scan; i++) {
      const c = t.charCodeAt(i);
      const letter = (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c >= 0xc0;
      if (letter) run++;
      else {
        if (run >= 2) words++;
        if (c === 40 && run > 0) calls++; // word(
        run = 0;
        if ("{}[]=<>+\\|&^$@~".includes(t[i])) sym++;
      }
    }
    if (run >= 2) words++;
    const last = t.trimEnd().slice(-1);
    const cEnd = last === ";" || last === "{" || last === "}";
    if (cEnd) s.cEnds++;
    if (words >= 5 && sym <= 1 && calls === 0 && !cEnd) s.prose++;
    else if (sym >= 2 || calls > 0 || cEnd) s.code++;
  }
  return s;
}

function count(re: RegExp, text: string, max: number): number {
  re.lastIndex = 0;
  let n = 0;
  while (n < max && re.exec(text)) n++;
  return n;
}

const DEFAULT_STYLE = style(["//", "#"], [["/*", "*/"]]);

function commentsFrom(s: Stats, markup: boolean): CommentStyle {
  const line: string[] = [];
  const block: [string, string][] = [];
  const lineStart: string[] = [];
  if (s.slash) line.push("//");
  if (s.hash || s.shebang) line.push("#");
  if (s.dash) line.push("--");
  if (s.semi) line.push(";");
  if (s.pct) line.push("%");
  if (s.rem) lineStart.push("REM", "::");
  if (s.cblock || s.slash) block.push(["/*", "*/"]);
  if (s.html || markup) block.push(["<!--", "-->"]);
  if (s.ml) block.push(["(*", "*)"]);
  if (s.hs) block.push(["{-", "-}"]);
  if (line.length || block.length || lineStart.length) return style(line, block, lineStart);
  // Nothing to go on. C-like text (directives, attributes, `;`/`{` line ends) gets C comments.
  if (s.directive || s.attr || s.cEnds * 3 >= Math.max(3, s.nonEmpty)) return C;
  return DEFAULT_STYLE;
}

/** Options for a text, optionally with its file name, extension or fence info string. */
export function guessGenericOptions(text: string, hint = ""): GenericOptions {
  const key = nameKey(hint);
  const byName = commentsForName(hint);
  const sample = text.length > SAMPLE ? text.slice(0, SAMPLE) : text;
  const st = stats(sample);
  const markup = MARKUP_NAMES.has(key) || (count(/<[A-Za-z][\w:-]*[\s/>]/g, sample, 50) >= 2 && count(/<\/[A-Za-z]/g, sample, 5) >= 1);
  const tex = TEX_NAMES.has(key) || count(/\\[A-Za-z]+[{[]/g, sample, 5) >= 2;
  const comments = byName ?? commentsFrom(st, markup);
  const prose = !byName && !markup && !tex && st.prose >= Math.max(1, Math.ceil(st.nonEmpty * 0.5)) && st.code * 2 <= st.prose;
  return { line: comments.line, block: comments.block, lineStart: comments.lineStart, prose, markup, tex };
}

// ---- words

const words = (list: string, name: string, into: Map<string, string>) => {
  for (const w of list.split(/\s+/)) if (w) into.set(w, name);
};
const KEYWORDS = new Map<string, string>();
words("if else elif elsif elseif for foreach while do loop until unless return break continue goto switch case default match when try catch except finally throw throws raise yield await then fi esac done select with defer go begin end rescue ensure pass assert", "controlKeyword", KEYWORDS);
words("function func fn def defp defn defun defmacro class struct enum interface impl trait type typedef let var const val sub proc procedure method macro record union object extends implements", "definitionKeyword", KEYWORDS);
words("import from export package module use using include require namespace", "moduleKeyword", KEYWORDS);
words("and or not in is instanceof typeof sizeof new delete as of xor", "operatorKeyword", KEYWORDS);
words("public private protected internal static final abstract virtual override async readonly mut pub extern inline volatile unsafe open sealed", "modifier", KEYWORDS);
words("self this super Self", "self", KEYWORDS);
const ATOMS = new Map<string, string>();
words("true false True False TRUE FALSE", "bool", ATOMS);
words("null nil None NULL undefined nullptr Nil NIL", "null", ATOMS);
words("NaN Infinity", "atom", ATOMS);
const VALUE_ATOMS = new Set(["yes", "no", "on", "off", "Yes", "No", "On", "Off", "YES", "NO", "ON", "OFF"]);
const PRIMITIVES = new Set(
  "int float double char bool boolean void string str byte short long unsigned signed u8 u16 u32 u64 u128 usize i8 i16 i32 i64 i128 isize f32 f64 uint int8 int16 int32 int64 uint8 uint16 uint32 uint64 int8_t int16_t int32_t int64_t uint8_t uint16_t uint32_t uint64_t size_t ssize_t auto any number rune complex decimal real integer".split(" "),
);
const DEF_FN = new Set("function func fn def defp defn defun defmacro sub proc procedure method macro".split(" "));
const DEF_TYPE = new Set("class struct enum interface trait type record union object module namespace".split(" "));
/** Words that end a line with `:` in code (not `key: value`). */
const COLON_WORDS = new Set("else default try finally except do then public private protected".split(" "));
const STRING_PREFIX = /^(?:[rRbBfFuU]|[rR][bBfF]|[bBfF][rR]|u8|L)$/;
const NUMBER_SUFFIX = /^(?:[pnuµmkKMGT]?(?:F|H|Hz|V|A|W|Wh|Ω|R|s|S|B|b|bps|ohms?|baud)|[pnuµmkKMGT]|%|°[CF]?|dB[mi]?|mAh|rpm|mm|cm|in|ms|us|µs|ns|ps|kB|MB|GB|KiB|MiB|GiB|[uU][lL]{0,2}|[lL]{1,2}[uU]?|[fFdD]|[iu](?:8|16|32|64|128|size)|f(?:32|64)|n)$/;

const isDigit = (c: number) => c >= 48 && c <= 57;
const isHex = (c: number) => isDigit(c) || (c >= 65 && c <= 70) || (c >= 97 && c <= 102);
const isIdentStart = (c: number) => (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 95 || (c >= 0xc0 && c !== 0xd7 && c !== 0xf7);
const isIdent = (c: number) => isIdentStart(c) || isDigit(c);
const isSpace = (c: number) => c === 32 || c === 9;
/** Characters a number's unit suffix may use. */
const isUnitChar = (c: number) => (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 0xb5 || c === 0x3a9 || c === 0xb0 || c === 37 || isDigit(c);
const OPERATOR_CHARS = "=!<>+-*/%&|^~?:.";

function readNumber(s: string, pos: number): number {
  let i = pos;
  const c0 = s.charCodeAt(i);
  const c1 = s.charCodeAt(i + 1);
  let integer = true;
  if (c0 === 48 && (c1 === 120 || c1 === 88) && isHex(s.charCodeAt(i + 2))) {
    i += 2;
    while (isHex(s.charCodeAt(i)) || s[i] === "_" || s[i] === "'") i++;
  } else if (c0 === 48 && (c1 === 98 || c1 === 66) && (s[i + 2] === "0" || s[i + 2] === "1")) {
    i += 2;
    while (s[i] === "0" || s[i] === "1" || s[i] === "_") i++;
  } else if (c0 === 48 && (c1 === 111 || c1 === 79) && s.charCodeAt(i + 2) >= 48 && s.charCodeAt(i + 2) <= 55) {
    i += 2;
    while ((s.charCodeAt(i) >= 48 && s.charCodeAt(i) <= 55) || s[i] === "_") i++;
  } else {
    while (isDigit(s.charCodeAt(i)) || (s[i] === "_" && isDigit(s.charCodeAt(i + 1))) || (s[i] === "'" && isDigit(s.charCodeAt(i + 1)) && i > pos)) i++;
    if (s[i] === "." && isDigit(s.charCodeAt(i + 1))) {
      integer = false;
      i++;
      while (isDigit(s.charCodeAt(i)) || (s[i] === "_" && isDigit(s.charCodeAt(i + 1)))) i++;
    }
    if (i === pos) return pos;
    const e = s[i];
    if ((e === "e" || e === "E") && (isDigit(s.charCodeAt(i + 1)) || ((s[i + 1] === "+" || s[i + 1] === "-") && isDigit(s.charCodeAt(i + 2))))) {
      i += 2;
      while (isDigit(s.charCodeAt(i))) i++;
    } else if (integer && "RrKkMmGgunpµVv".includes(e ?? "\0") && isDigit(s.charCodeAt(i + 1))) {
      // Resistor and capacitor codes: 4k7, 2M2, 1R5, 4n7, 3V3.
      i++;
      while (isDigit(s.charCodeAt(i))) i++;
    }
  }
  // A unit or type suffix: 3.3V, 100n, 10uF, 16MHz, 100UL, 1.0f, 42i32, 25°C, 50%.
  let j = i;
  while (j < s.length && j - i < 6 && isUnitChar(s.charCodeAt(j))) j++;
  if (j > i) {
    for (let k = j; k > i; k--) {
      if (NUMBER_SUFFIX.test(s.slice(i, k)) && !isIdent(s.charCodeAt(k))) return k;
    }
    if (isIdent(s.charCodeAt(i))) return isDigit(c0) || c0 === 46 ? i : pos;
  }
  return i;
}

function findClose(s: string, from: number, close: string, max: number): number {
  const end = Math.min(s.length, from + max);
  for (let i = from; i < end; i++) {
    const c = s.charCodeAt(i);
    if (c === 92) {
      i++;
      continue;
    }
    if (s.startsWith(close, i)) return i + close.length;
  }
  return -1;
}

// ---- the tokenizer

export function genericParser(o: GenericOptions): StreamParser<GenericState> {
  const nestOpen = new Map<string, string>(o.block.filter(([a]) => a === "(*" || a === "{-" || a === "#|").map(([a, b]) => [b, a]));
  const hashComment = o.line.includes("#");
  const lineToken = o.line[0] ?? o.lineStart[0];
  const pctComment = o.line.some((m) => m.startsWith("%"));

  function lineComment(s: string, pos: number, first: boolean): boolean {
    const prev = pos > 0 ? s.charCodeAt(pos - 1) : 32;
    for (const m of o.line) {
      if (!s.startsWith(m, pos)) continue;
      if (m === "#") {
        if (first) {
          if (s[pos + 1] === "[" || s[pos + 1] === "{") continue;
          return true;
        }
        const next = s.charCodeAt(pos + 1);
        if (isSpace(prev) && (Number.isNaN(next) || isSpace(next) || next === 35 || next === 33)) return true;
        continue;
      }
      if (m === "--") {
        const next = s[pos + 2];
        if ((pos === 0 || isSpace(prev)) && (next === undefined || next === " " || next === "\t" || next === "-" || next === "[")) return true;
        continue;
      }
      if (m === "//") {
        if (pos === 0 || isSpace(prev) || ";)}],".includes(s[pos - 1])) return true;
        continue;
      }
      if (pos === 0 || isSpace(prev)) return true;
    }
    return false;
  }

  function lineStartComment(s: string, pos: number): boolean {
    for (const m of o.lineStart) {
      let at = pos;
      if (m === "REM" && (s[at] === "@")) at++;
      const word = /^[A-Za-z]/.test(m);
      const hit = word ? s.substr(at, m.length).toUpperCase() === m : s.startsWith(m, at);
      if (!hit) continue;
      const next = s.charCodeAt(at + m.length);
      if (word && !(Number.isNaN(next) || isSpace(next))) continue;
      return true;
    }
    return false;
  }

  function blockOpens(s: string, pos: number, open: string): boolean {
    const prev = pos > 0 ? s[pos - 1] : " ";
    if (open === "(") return true; // G-code: every ( starts a comment
    const prevOk = prev === " " || prev === "\t" || ";{}(),=:>".includes(prev);
    if (!prevOk) return false;
    if (open === "/*" || open === "(*") {
      const next = s[pos + open.length];
      return next === undefined || next === " " || next === "\t" || "*!-=/".includes(next);
    }
    return true;
  }

  function continueBlock(stream: Stream, st: GenericState): string {
    const s = stream.string;
    const close = st.close!;
    if (st.inComment) {
      const open = nestOpen.get(close);
      for (let i = stream.pos; i < s.length; ) {
        if (open && s.startsWith(open, i)) {
          st.depth++;
          i += open.length;
        } else if (s.startsWith(close, i)) {
          i += close.length;
          if (--st.depth <= 0) {
            st.close = null;
            st.inComment = false;
            stream.pos = i;
            return "blockComment";
          }
        } else i++;
      }
      stream.skipToEnd();
      return "blockComment";
    }
    const end = findClose(s, stream.pos, close, s.length);
    if (end >= 0) {
      st.close = null;
      stream.pos = end;
      return "string";
    }
    if (close.length === 1 && !s.endsWith("\\")) st.close = null;
    stream.skipToEnd();
    return "string";
  }

  /** At a quote: read the string, or return null when it does not close. */
  function readString(stream: Stream, st: GenericState): string | null {
    const s = stream.string;
    const q = s[stream.pos];
    if ((q === '"' || q === "'") && s.startsWith(q + q + q, stream.pos)) {
      const end = findClose(s, stream.pos + 3, q + q + q, s.length);
      if (end >= 0) stream.pos = end;
      else {
        st.close = q + q + q;
        st.inComment = false;
        stream.skipToEnd();
      }
      return "string";
    }
    const limit = Math.min(s.length, stream.pos + MAX_SCAN);
    for (let i = stream.pos + 1; i < limit; i++) {
      const c = s[i];
      if (c === "\\") {
        i++;
        continue;
      }
      if (c === q) {
        if (q === "'" && isIdent(s.charCodeAt(i + 1))) continue; // 'a in Rust, not a closing quote
        stream.pos = i + 1;
        return "string";
      }
    }
    if (q === '"' && s.endsWith("\\") && s.length - stream.pos < MAX_SCAN) {
      st.close = '"';
      st.inComment = false;
      stream.skipToEnd();
      return "string";
    }
    return null;
  }

  function inTag(stream: Stream, st: GenericState): string | null {
    if (stream.eatSpace()) return null;
    const s = stream.string;
    if (st.tagName) {
      st.tagName = false;
      if (stream.match(/^[\w:.-]{1,100}/)) return "tagName";
    }
    if (stream.match(/^\/?>/)) {
      st.tag = false;
      return "angleBracket";
    }
    const c = s[stream.pos];
    if (c === '"' || c === "'") return readString(stream, st) ?? (stream.next(), "punctuation");
    if (stream.match(/^[\w:.@-]{1,100}/)) return "attributeName";
    if (c === "=") {
      stream.next();
      return "operator";
    }
    if (c === "<") {
      st.tag = false; // a stray < inside a tag: give up on the tag
      return null;
    }
    stream.next();
    return null;
  }

  function word(stream: Stream, st: GenericState, first: boolean, def: GenericState["def"]): string | null {
    const s = stream.string;
    const start = stream.pos;
    let i = start;
    while (i < s.length && isIdent(s.charCodeAt(i))) i++;
    const w = s.slice(start, i);
    const next = s[i];
    // String prefixes: r"…", b'…', f"…", u8"…".
    if ((next === '"' || next === "'") && STRING_PREFIX.test(w)) {
      stream.pos = i;
      const r = readString(stream, st);
      if (r) return r;
      stream.pos = i;
      return null;
    }
    // `key = value`, `key: value` as the first thing on a line.
    if (first) {
      let j = i;
      while (j < s.length && (isIdent(s.charCodeAt(j)) || ((s[j] === "." || s[j] === "-") && isIdent(s.charCodeAt(j + 1))))) j++;
      let k = j;
      while (isSpace(s.charCodeAt(k))) k++;
      const d = s[k];
      const d2 = s[k + 1];
      const colon = d === ":" && d2 !== ":" && (d2 === undefined || d2 === " " || d2 === "\t") && !COLON_WORDS.has(w);
      const equals = d === "=" && d2 !== "=" && d2 !== ">" && d2 !== "~";
      if (colon || equals) {
        stream.pos = j;
        st.value = 1;
        return "propertyName";
      }
    }
    stream.pos = i;
    if (def) return def === "fn" ? "variableName.function.definition" : "typeName.definition";
    if (o.prose) return null;
    const atom = ATOMS.get(w);
    if (atom) return atom;
    const inValue = st.value > 0;
    if (inValue && VALUE_ATOMS.has(w)) return "bool";
    const kw = KEYWORDS.get(w);
    // A bare word after `key =` is a value (`mode = static`), not a keyword.
    if (kw && !(st.value === FIRST_VALUE && restIsBlank(s, i))) {
      if (DEF_FN.has(w)) st.def = "fn";
      else if (DEF_TYPE.has(w)) st.def = "type";
      return kw;
    }
    if (next === "(") return "variableName.function";
    if (next === "!" && (s[i + 1] === "(" || s[i + 1] === "[" || s[i + 1] === "{")) {
      stream.pos = i + 1;
      return "macroName";
    }
    if (PRIMITIVES.has(w) && !inValue) return "typeName.standard";
    let upper = 0, lower = 0;
    for (let k = 0; k < w.length; k++) {
      const c = w.charCodeAt(k);
      if (c >= 65 && c <= 90) upper++;
      else if (c >= 97 && c <= 122) lower++;
    }
    if (upper >= 2 && lower === 0) return "variableName.constant";
    if (!inValue && upper && lower && w.charCodeAt(0) >= 65 && w.charCodeAt(0) <= 90) return "typeName";
    return null;
  }

  /** `src/…`: a run of name characters followed by a slash, within 200 characters. */
  function slashAfterWord(s: string, pos: number): boolean {
    let j = pos;
    const end = Math.min(s.length, pos + 200);
    while (j < end && (isIdent(s.charCodeAt(j)) || s[j] === "." || s[j] === "-")) j++;
    return s[j] === "/";
  }

  function restIsBlank(s: string, i: number): boolean {
    while (i < s.length && isSpace(s.charCodeAt(i))) i++;
    return i >= s.length;
  }

  function path(stream: Stream): boolean {
    return !!(
      stream.match(/^(?:~|\.{1,2})\/[\w.@+~-]+(?:\/[\w.@+~-]*){0,64}/) ||
      stream.match(/^\/[\w.@+~-]+\/[\w.@+~-]+(?:\/[\w.@+~-]*){0,64}/) ||
      stream.match(/^[A-Za-z]:\\[\w .@+~-]*(?:\\[\w.@+~-]+){0,64}/) ||
      stream.match(/^[\w.-]{1,200}\/[\w.-]{1,200}\/[\w.-]{1,200}(?:\/[\w.-]{1,200}){0,64}/)
    );
  }

  function operator(stream: Stream): string | null {
    const s = stream.string;
    const c = s[stream.pos];
    if (c === "(" || c === ")") return (stream.next(), o.prose ? null : "paren");
    if (c === "[" || c === "]") return (stream.next(), o.prose ? null : "squareBracket");
    if (c === "{" || c === "}") return (stream.next(), o.prose ? null : "brace");
    if (c === "," || c === ";") return (stream.next(), o.prose ? null : "punctuation");
    if (c === "." && s[stream.pos + 1] !== ".") return (stream.next(), o.prose ? null : "punctuation");
    if (c === ":" && s[stream.pos + 1] !== ":" && s[stream.pos + 1] !== "=") return (stream.next(), o.prose ? null : "punctuation");
    if (!OPERATOR_CHARS.includes(c)) return null;
    let n = 0;
    while (n < 4 && stream.pos < s.length && OPERATOR_CHARS.includes(s[stream.pos])) {
      if (n > 0 && startsComment(s, stream.pos)) break;
      stream.pos++;
      n++;
    }
    return o.prose ? null : "operator";
  }

  function startsComment(s: string, pos: number): boolean {
    for (const m of o.line) if (s.startsWith(m, pos)) return true;
    for (const [a] of o.block) if (s.startsWith(a, pos)) return true;
    return false;
  }

  return {
    name: GENERIC_NAME,
    startState: () => ({ close: null, inComment: false, depth: 0, line: -1, seen: false, value: 0, def: "", tag: false, tagName: false, include: false }),
    blankLine(st) {
      st.line++;
      st.seen = false;
      st.value = 0;
      st.def = "";
    },
    token(stream, st) {
      if (stream.sol()) {
        st.line++;
        st.seen = false;
        st.value = 0;
        st.def = "";
      }
      if (stream.pos >= MAX_LINE) {
        stream.skipToEnd();
        return null;
      }
      if (st.close) return continueBlock(stream, st);
      if (st.tag) return inTag(stream, st);
      if (stream.eatSpace()) return null;
      const s = stream.string;
      const pos = stream.pos;
      const c = s[pos];
      const code = s.charCodeAt(pos);
      const first = !st.seen;
      st.seen = true;
      if (st.value) st.value++;
      const def = st.def;
      st.def = "";
      const include = st.include;
      st.include = false;

      // Lines that are wholly one thing.
      if (first && st.line === 0 && pos === 0 && s.startsWith("#!")) return (stream.skipToEnd(), "meta");
      if (first && o.prose && c === "#" && /^#{1,6}\s/.test(s.slice(pos, pos + 8))) return (stream.skipToEnd(), "section");
      if (first && o.lineStart.length && lineStartComment(s, pos)) return (stream.skipToEnd(), "lineComment");
      if (first && c === "#" && DIRECTIVE.test(s.slice(pos, pos + 40))) {
        stream.match(/^#\s*\w+/);
        const dir = stream.current().replace(/[#\s]/g, "");
        st.include = dir === "include" || dir === "import";
        return "processingInstruction";
      }
      if (first && c === "[") {
        if (stream.match(/^\[\[?[\w][\w .:"'/@-]{0,200}\]\]?(?=\s*(?:$|[#;]))/)) return "section";
      }
      if (first && c === "-" && s[pos + 1] === " ") {
        stream.next();
        st.seen = false; // `- key: value` list items
        return o.prose ? null : "punctuation";
      }

      // Comments.
      for (const [open, close] of o.block) {
        if (s.startsWith(open, pos) && blockOpens(s, pos, open)) {
          stream.pos += open.length;
          st.close = close;
          st.inComment = true;
          st.depth = 1;
          return continueBlock(stream, st);
        }
      }
      if (lineComment(s, pos, first)) return (stream.skipToEnd(), "lineComment");

      // `<stdio.h>` after #include.
      if (include && c === "<" && stream.match(/^<[\w./+-]{1,200}>/)) return "string";

      // URLs and paths.
      if (isIdentStart(code) && stream.match(/^[a-zA-Z][\w+.-]{0,30}:\/\/[^\s"'<>`]{1,4000}/)) {
        const m = /[.,;:!?)\]]+$/.exec(stream.current());
        if (m) stream.backUp(m[0].length);
        return "url";
      }
      if ((c === "~" || c === "." || c === "/" || (isIdentStart(code) && (s[pos + 1] === ":" || slashAfterWord(s, pos)))) && path(stream)) return "string.special";

      // Strings.
      if (c === '"' || c === "`" || (c === "'" && !o.prose && !(pos > 0 && isIdent(s.charCodeAt(pos - 1))))) {
        const r = readString(stream, st);
        if (r) {
          if (first && /^\s*:(?:\s|$)/.test(s.slice(stream.pos, stream.pos + 3))) {
            st.value = 1;
            return "propertyName";
          }
          return r;
        }
        stream.next();
        return o.prose ? null : "punctuation";
      }

      // Numbers.
      if (isDigit(code) || (c === "." && isDigit(s.charCodeAt(pos + 1)) && !(pos > 0 && isIdent(s.charCodeAt(pos - 1))))) {
        const end = readNumber(s, pos);
        if (end > pos) {
          stream.pos = end;
          return "number";
        }
      }

      // Decorators, attributes, colours, variables.
      if (c === "@" && isIdentStart(s.charCodeAt(pos + 1)) && !(pos > 0 && isIdent(s.charCodeAt(pos - 1)))) {
        let i = pos + 1;
        while (i < s.length && i - pos < 200 && (isIdent(s.charCodeAt(i)) || s[i] === ".")) i++;
        stream.pos = i;
        return o.prose ? null : "annotation";
      }
      if (c === "#") {
        if (s[pos + 1] === "[" || (s[pos + 1] === "!" && s[pos + 2] === "[")) {
          let depth = 0;
          for (let i = pos; i < Math.min(s.length, pos + MAX_SCAN); i++) {
            if (s[i] === "[") depth++;
            else if (s[i] === "]" && --depth === 0) {
              stream.pos = i + 1;
              return "annotation";
            }
          }
        }
        const hex = /^#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})(?![\w])/.exec(s.slice(pos, pos + 10));
        if (hex) {
          stream.pos += hex[0].length;
          return "color";
        }
      }
      if (c === "$") {
        if (o.tex) {
          stream.match(/^\${1,2}/);
          return "meta";
        }
        if (stream.match(/^\$(?:\{[^}\n]{0,200}\}|\([A-Za-z_][\w.-]{0,100}\)|[A-Za-z_]\w{0,200}|[0-9@#?*!$-])/)) return "variableName.special";
      }
      if (c === "%" && !pctComment && stream.match(/^%[A-Za-z_]\w{0,60}%/)) return "variableName.special";
      if (c === "#" && !hashComment) {
        stream.next();
        return o.prose ? null : "operator";
      }

      // Markup and TeX.
      if (o.markup && c === "<") {
        if (stream.match(/^<\/?(?=[A-Za-z])/)) {
          st.tag = true;
          st.tagName = true;
          return "angleBracket";
        }
        if (stream.match(/^&(?:#\d{1,7}|#x[0-9a-fA-F]{1,6}|\w{1,31});/)) return "character";
      }
      if (o.markup && c === "&" && stream.match(/^&(?:#\d{1,7}|#x[0-9a-fA-F]{1,6}|\w{1,31});/)) return "character";
      if (o.tex && c === "\\") {
        if (stream.match(/^\\[A-Za-z@]{1,100}\*?/)) return "keyword";
        stream.pos = Math.min(s.length, pos + 2);
        return "operator";
      }

      // Words.
      if (isIdentStart(code)) return word(stream, st, first, def);

      const op = operator(stream);
      if (stream.pos > pos) return op;
      stream.next();
      return null;
    },
    languageData: {
      commentTokens: {
        ...(lineToken ? { line: lineToken } : {}),
        ...(o.block[0] ? { block: { open: o.block[0][0], close: o.block[0][1] } } : {}),
      },
    },
    tokenTable: { section: genericTags.section },
  };
}

const cache = new Map<string, StreamLanguage<GenericState>>();
const optionsByLanguage = new WeakMap<Language, GenericOptions>();

/** The standard-syntax language for these options (one instance per distinct options). */
export function genericLanguage(o: GenericOptions): StreamLanguage<GenericState> {
  const key = JSON.stringify([o.line, o.block, o.lineStart, o.prose, o.markup, o.tex]);
  let lang = cache.get(key);
  if (!lang) {
    lang = StreamLanguage.define(genericParser(o));
    cache.set(key, lang);
    optionsByLanguage.set(lang, o);
  }
  return lang;
}

/** The options a standard-syntax language was made with; null for other languages. */
export function genericOptionsOf(lang: Language): GenericOptions | null {
  return optionsByLanguage.get(lang) ?? null;
}

/** Guess the options from the text (and file name or info string), then the language. */
export function genericLanguageFor(text: string, hint = ""): StreamLanguage<GenericState> {
  return genericLanguage(guessGenericOptions(text, hint));
}
