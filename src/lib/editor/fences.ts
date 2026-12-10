// Markdown, by blocks: each fenced code block is highlighted with the grammar
// its info string names (```py, ```c++, ```sh …). Lazy grammars load on
// demand; unknown info strings get standard syntax; an unlabeled fence is
// identified from its content (../langdetect.ts) when it can be, else
// standard syntax too. YAML front matter and `$$ math $$` blocks get their
// own nodes. The same resolution serves rendered code blocks (./codehl.ts).
import { defineLanguageFacet, Language, LanguageDescription, LanguageSupport, ParseContext, StreamLanguage } from "@codemirror/language";
import { markdown } from "@codemirror/lang-markdown";
import { cppLanguage } from "@codemirror/lang-cpp";
import { Parser, parseMixed, type Input, type PartialParse, type TreeFragment } from "@lezer/common";
import { tags as t } from "@lezer/highlight";
import type { BlockContext, Line, MarkdownConfig } from "@lezer/markdown";
import { fromContent } from "../langdetect";
import { GENERIC_NAME, genericLanguage, guessGenericOptions } from "./generic";
import { EXTENSIONS, LANGUAGE_NAMES, type LanguageId, type LazyLanguageId } from "./languages";
import { isLazyLanguage, loadedLanguage, loadRawLanguage, loadSupport } from "./loaders";

export type FenceTarget =
  /** No colours (```text, ```output). */
  | { kind: "plain" }
  /** No info string: identify the code from its content. */
  | { kind: "auto" }
  | { kind: "lang"; id: LanguageId }
  /** Standard syntax; `hint` (the info string) picks comment styles. */
  | { kind: "generic"; hint: string };

const PLAIN_INFO = new Set(["text", "txt", "plain", "plaintext", "none", "nohighlight", "no-highlight", "output", "raw"]);

/** Info strings that are not a file extension or a language id. */
const FENCE_ALIASES: Record<string, LanguageId> = {
  javascript: "javascript", js: "javascript", node: "javascript", json5: "javascript",
  typescript: "typescript", ts: "typescript",
  python: "python", py: "python", python3: "python", py3: "python",
  c: "cpp", "c++": "cpp", cpp: "cpp", ino: "cpp", arduino: "cpp", objc: "cpp", "objective-c": "cpp", cuda: "cpp",
  rust: "rust", rs: "rust",
  sh: "shell", bash: "shell", zsh: "shell", shell: "shell", ksh: "shell", console: "shell", "shell-session": "shell", shellsession: "shell", terminal: "shell",
  yml: "yaml",
  cfg: "ini", conf: "ini", dosini: "ini", properties: "ini", editorconfig: "ini", gitconfig: "ini",
  htm: "html", xhtml: "html",
  svg: "xml", xsd: "xml", xsl: "xml", plist: "xml",
  openscad: "scad",
  mysql: "sql", pgsql: "sql", postgres: "sql", postgresql: "sql", sqlite: "sql", plsql: "sql", tsql: "sql",
  patch: "diff", udiff: "diff",
  golang: "go", kt: "kotlin", docker: "dockerfile", containerfile: "dockerfile",
  md: "markdown", mdx: "markdown", tabs: "markdown",
  rb: "ruby", jl: "julia", hs: "haskell", erl: "erlang", clj: "clojure", gradle: "groovy",
  "c#": "csharp", cs: "csharp", "f#": "fsharp", fs: "fsharp", vbnet: "vb", ml: "ocaml",
  racket: "scheme", rkt: "scheme", lisp: "scheme", elisp: "scheme",
  delphi: "pascal", pas: "pascal", f90: "fortran", octave: "matlab", assembly: "asm", gas: "asm", nasm: "asm",
  v: "verilog", sv: "verilog", systemverilog: "verilog", vhd: "vhdl", proto: "protobuf", ps1: "powershell", pwsh: "powershell",
};

/** The first word of an info string, lower case: `python {run}` → python, `{.python}` → python. */
export function fenceWord(info: string): string {
  const s = info.trim();
  if (s.startsWith("{")) return (/^\{\s*\.?([^\s}.,]+)/.exec(s)?.[1] ?? "").toLowerCase();
  return (s.split(/[\s{,]/)[0] ?? "").replace(/^language-/, "").replace(/^\./, "").toLowerCase();
}

export function resolveFence(info: string): FenceTarget {
  const w = fenceWord(info);
  if (!w) return { kind: "auto" };
  if (PLAIN_INFO.has(w)) return { kind: "plain" };
  if (Object.hasOwn(FENCE_ALIASES, w)) return { kind: "lang", id: FENCE_ALIASES[w] };
  if (w !== "plain" && Object.hasOwn(LANGUAGE_NAMES, w)) return { kind: "lang", id: w as LanguageId };
  if (Object.hasOwn(EXTENSIONS, w) && EXTENSIONS[w] !== "plain") return { kind: "lang", id: EXTENSIONS[w] };
  return { kind: "generic", hint: w };
}

// ---- parsers for code blocks

/** ```text: one untagged token per line. */
const plainCode = StreamLanguage.define<null>({
  name: "text",
  token(stream) {
    stream.skipToEnd();
    return null;
  },
});

const SAMPLE = 64 * 1024;
const failed = new Set<LazyLanguageId>();

function sampleOf(input: Input, ranges: readonly { from: number; to: number }[]): string {
  let out = "";
  for (const r of ranges) {
    if (out.length >= SAMPLE) break;
    out += input.read(r.from, Math.min(r.to, r.from + SAMPLE - out.length));
  }
  return out;
}

/** A parser for a known language, or null when there is none to use. */
function parserFor(id: LanguageId): Parser | null {
  if (id === "cpp" || id === "scad") return cppLanguage.parser;
  if (id === "markdown") return markdownSupport().language.parser;
  if (!isLazyLanguage(id) || failed.has(id)) return null;
  const lang = loadedLanguage(id);
  if (lang) return lang.parser;
  // Not here yet: skip the block for now; the editor parses it again on arrival.
  return ParseContext.getSkippingParser(loadRawLanguage(id).catch(() => void failed.add(id)));
}

/**
 * Picks its real parser when parsing starts, from the text it is given:
 * a known language (`detect`) or standard syntax with comment styles
 * guessed from the text and the hint.
 */
class DetectingParser extends Parser {
  constructor(
    readonly hint: string,
    readonly detect: boolean,
  ) {
    super();
  }
  createParse(input: Input, fragments: readonly TreeFragment[], ranges: readonly { from: number; to: number }[]): PartialParse {
    const sample = sampleOf(input, ranges);
    let parser: Parser | null = null;
    if (this.detect) {
      const id = fromContent(sample);
      if (id) parser = parserFor(id);
    }
    parser ??= genericLanguage(guessGenericOptions(sample, this.hint)).parser;
    return parser.startParse(input, fragments, ranges);
  }
}

const detecting = new Map<string, Language>();
function detectingLanguage(hint: string, detect = false): Language {
  const key = `${detect ? "auto" : "hint"}:${hint}`;
  let lang = detecting.get(key);
  if (!lang) {
    lang = new Language(defineLanguageFacet(), new DetectingParser(hint, detect), [], detect ? "auto" : GENERIC_NAME);
    detecting.set(key, lang);
  }
  return lang;
}

const descriptions = new Map<LazyLanguageId, LanguageDescription>();
function describe(id: LazyLanguageId): LanguageDescription {
  let d = descriptions.get(id);
  if (!d) {
    d = LanguageDescription.of({
      name: id,
      load: () => loadSupport(id).catch(() => new LanguageSupport(detectingLanguage(id))),
    });
    descriptions.set(id, d);
  }
  return d;
}

/** What the Markdown editor parses a fence with, by its info string. */
export function fenceLanguage(info: string): Language | LanguageDescription | null {
  const target = resolveFence(info);
  switch (target.kind) {
    case "plain":
      return plainCode;
    case "auto":
      return detectingLanguage("", true);
    case "generic":
      return detectingLanguage(target.hint);
    case "lang": {
      const id = target.id;
      if (id === "cpp" || id === "scad") return cppLanguage;
      if (id === "markdown") return markdownSupport().language;
      if (id === "text") return plainCode;
      if (isLazyLanguage(id)) return loadedLanguage(id) ?? describe(id);
      return detectingLanguage("");
    }
  }
}

// ---- front matter and math blocks

const frontMatterParser = () => genericLanguage({ line: ["#"], block: [], lineStart: [], prose: false, markup: false, tex: false }).parser;
const mathParser = () => genericLanguage({ line: ["%"], block: [], lineStart: [], prose: false, markup: false, tex: true }).parser;

const FENCE_LINE = /^(?:---|\.\.\.)\s*$/;
/** The line after an opening `---` looks like YAML. */
const YAML_START = /^(?:[\w"'-][^:]*:|#|(?:---|\.\.\.)\s*$)/;

/** `---` … `---` at the very top of the note. */
const frontMatter: MarkdownConfig = {
  defineNodes: [{ name: "FrontMatter", block: true }, { name: "FrontMatterMark", style: t.processingInstruction }, { name: "FrontMatterContent" }],
  parseBlock: [
    {
      name: "FrontMatter",
      before: "HorizontalRule",
      parse(cx: BlockContext, line: Line) {
        if (cx.lineStart !== 0 || !/^---\s*$/.test(line.text) || !YAML_START.test(cx.peekLine())) return false;
        const marks = [cx.elt("FrontMatterMark", 0, 3)];
        let from = -1;
        let to = -1;
        while (cx.nextLine()) {
          if (FENCE_LINE.test(line.text)) {
            if (from >= 0) marks.push(cx.elt("FrontMatterContent", from, to));
            marks.push(cx.elt("FrontMatterMark", cx.lineStart, cx.lineStart + 3));
            const end = cx.lineStart + line.text.length;
            cx.nextLine();
            cx.addElement(cx.elt("FrontMatter", 0, end, marks));
            return true;
          }
          if (from < 0) from = cx.lineStart;
          to = cx.lineStart + line.text.length;
        }
        if (from >= 0) marks.push(cx.elt("FrontMatterContent", from, to));
        cx.addElement(cx.elt("FrontMatter", 0, Math.max(3, to), marks));
        return true;
      },
    },
  ],
};

/** `$$` alone, `$$ … $$` on one line, or `$$\begin…` opening a block. */
function mathOpens(line: Line): boolean {
  if (line.indent - line.baseIndent >= 4) return false;
  const text = line.text.slice(line.pos);
  if (!text.startsWith("$$")) return false;
  const rest = text.slice(2).trimEnd();
  return rest.trim() === "" || rest.endsWith("$$") || rest.startsWith("\\");
}

const mathBlocks: MarkdownConfig = {
  defineNodes: [{ name: "MathBlock", block: true }, { name: "MathMark", style: t.processingInstruction }, { name: "MathContent" }],
  parseBlock: [
    {
      name: "MathBlock",
      before: "FencedCode",
      parse(cx: BlockContext, line: Line) {
        if (!mathOpens(line)) return false;
        const start = cx.lineStart + line.pos;
        const rest = line.text.slice(line.pos + 2).trimEnd();
        const marks = [cx.elt("MathMark", start, start + 2)];
        if (rest.trim() && rest.endsWith("$$")) {
          const close = start + 2 + rest.length - 2;
          if (close > start + 2) marks.push(cx.elt("MathContent", start + 2, close));
          marks.push(cx.elt("MathMark", close, close + 2));
          cx.nextLine();
          cx.addElement(cx.elt("MathBlock", start, close + 2, marks));
          return true;
        }
        let from = rest.trim() ? start + 2 : -1;
        let to = rest.trim() ? start + 2 + rest.length : -1;
        while (cx.nextLine()) {
          const text = line.text.trimEnd();
          if (text.endsWith("$$")) {
            const close = cx.lineStart + text.length - 2;
            if (close > cx.lineStart + line.pos) {
              if (from < 0) from = cx.lineStart + line.pos;
              to = close;
            }
            if (from >= 0 && to > from) marks.push(cx.elt("MathContent", from, to));
            marks.push(cx.elt("MathMark", close, close + 2));
            cx.nextLine();
            cx.addElement(cx.elt("MathBlock", start, close + 2, marks));
            return true;
          }
          if (from < 0) from = cx.lineStart + line.pos;
          to = cx.lineStart + line.text.length;
        }
        if (from >= 0 && to > from) marks.push(cx.elt("MathContent", from, to));
        cx.addElement(cx.elt("MathBlock", start, Math.max(start + 2, to), marks));
        return true;
      },
      endLeaf: (_cx: BlockContext, line: Line) => mathOpens(line),
    },
  ],
  wrap: parseMixed((node) => {
    if (node.name === "MathContent") return { parser: mathParser() };
    if (node.name === "FrontMatterContent") return { parser: frontMatterParser() };
    return null;
  }),
};

let support: LanguageSupport | null = null;

/** Markdown with per-block grammars, front matter and math. One instance serves every editor. */
export function markdownSupport(): LanguageSupport {
  return (support ??= markdown({
    codeLanguages: (info) => fenceLanguage(info),
    defaultCodeLanguage: detectingLanguage("", true),
    extensions: [frontMatter, mathBlocks],
  }));
}
