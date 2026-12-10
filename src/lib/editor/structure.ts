// Structure tints: faint background bands that show where functions,
// classes, modules and Markdown sections begin and end. Nested blocks are a
// little deeper (three levels at most); the block under the cursor gets a
// stronger tint and a thin left edge. Colours and intensities live in
// ./structure.css; this module only decides which lines get which classes.
//
// Known grammars: blocks come from the Lezer syntax tree (STRUCTURE_NODES).
// Stream grammars and standard syntax: a line scanner reads braces,
// begin…end words, indentation and [sections], with checkpoints every 256
// lines so scrolling and typing only rescan a little. Only visible lines get
// decorations.
import { RangeSetBuilder, StateEffect, StateField, type EditorState, type Extension, type Text } from "@codemirror/state";
import { Decoration, ViewPlugin, type DecorationSet, type EditorView, type ViewUpdate } from "@codemirror/view";
import { language as languageFacet, StreamLanguage, syntaxTree, type Language } from "@codemirror/language";
import type { SyntaxNode, Tree } from "@lezer/common";
import { genericOptionsOf } from "./generic";
import "./structure.css";

// ---- the setting

export type TintLevel = "off" | "subtle" | "medium";
export const TINT_KEY = "mn.editor.structureTints";
export const TINT_LEVELS: readonly TintLevel[] = ["off", "subtle", "medium"];

export function readTintLevel(storage: Pick<Storage, "getItem"> | undefined = globalThis.localStorage): TintLevel {
  try {
    const v = storage?.getItem(TINT_KEY);
    return TINT_LEVELS.includes(v as TintLevel) ? (v as TintLevel) : "subtle";
  } catch {
    return "subtle";
  }
}

let current: TintLevel = readTintLevel();
const views = new Set<EditorView>();
const setLevel = StateEffect.define<TintLevel>();
const levelField = StateField.define<TintLevel>({
  create: () => current,
  update(v, tr) {
    for (const e of tr.effects) if (e.is(setLevel)) v = e.value;
    return v;
  },
});

/** The page attribute the stylesheet keys intensity on (also used by rendered Markdown). */
function markRoot(level: TintLevel): void {
  if (typeof document !== "undefined") document.documentElement.dataset.mnTints = level;
}
markRoot(current);

export function structureTintLevel(): TintLevel {
  return current;
}

/** Change the level everywhere: stored on this device, applied to open editors at once. */
export function setStructureTintLevel(level: TintLevel): void {
  current = level;
  try {
    globalThis.localStorage?.setItem(TINT_KEY, level);
  } catch {
    // storage unavailable: the choice lasts for this session
  }
  markRoot(level);
  for (const v of views) v.dispatch({ effects: setLevel.of(level) });
}

// ---- blocks

export interface StructBlock {
  from: number;
  to: number;
  startLine: number;
  endLine: number;
  /** 1 for a top-level block. */
  depth: number;
  name: string;
}

/** Syntax nodes that count as blocks, per grammar. Names are distinct enough to share one set. */
export const STRUCTURE_NODES: Record<string, readonly string[]> = {
  javascript: ["FunctionDeclaration", "FunctionExpression", "ArrowFunction", "ClassDeclaration", "ClassExpression", "MethodDeclaration", "InterfaceDeclaration", "EnumDeclaration", "NamespaceDeclaration", "TypeAliasDeclaration"],
  python: ["FunctionDefinition", "ClassDefinition", "DecoratedStatement"],
  cpp: ["FunctionDefinition", "ClassSpecifier", "StructSpecifier", "UnionSpecifier", "EnumSpecifier", "NamespaceDefinition", "LinkageSpecification", "TemplateDeclaration"],
  rust: ["FunctionItem", "ImplItem", "TraitItem", "StructItem", "EnumItem", "UnionItem", "ModItem", "ForeignModItem", "MacroDefinition"],
  php: ["FunctionDefinition", "MethodDeclaration", "ClassDeclaration", "InterfaceDeclaration", "TraitDeclaration", "EnumDeclaration", "NamespaceDefinition"],
  css: ["RuleSet"],
  json: ["Object"],
  yaml: ["Pair"],
};
const BLOCK_NODES = new Set(Object.values(STRUCTURE_NODES).flat());
/** Wrappers whose block child adds no depth: the decorator or template stays with its function. */
const WRAPPERS = new Set(["DecoratedStatement", "TemplateDeclaration"]);
/** A JSON file's root object is the whole file. */
const SKIP_AT_TOP = new Set(["Object"]);

/** Last line of a range, ignoring trailing whitespace. */
function lastLine(doc: Text, from: number, to: number): number {
  let end = Math.min(to, doc.length);
  for (let n = 0; end > from && n < 4096; n++) {
    const ch = doc.sliceString(end - 1, end);
    if (ch !== "\n" && ch !== " " && ch !== "\t" && ch !== "\r") break;
    end--;
  }
  return doc.lineAt(Math.max(from, end - 1)).number;
}

function treeBlocks(state: EditorState, from: number, to: number): StructBlock[] {
  const doc = state.doc;
  const out: StructBlock[] = [];
  const counted: boolean[] = [];
  let depth = 0;
  syntaxTree(state).iterate({
    from,
    to,
    enter(node) {
      let count = false;
      if (BLOCK_NODES.has(node.name)) {
        const parent = node.node.parent;
        const skip = (SKIP_AT_TOP.has(node.name) && parent?.type.isTop) || (parent && WRAPPERS.has(parent.name));
        if (!skip) {
          const startLine = doc.lineAt(node.from).number;
          const endLine = lastLine(doc, node.from, node.to);
          if (endLine > startLine) {
            count = true;
            depth++;
            out.push({ from: node.from, to: node.to, startLine, endLine, depth, name: node.name });
          }
        }
      }
      counted.push(count);
    },
    leave() {
      if (counted.pop()) depth--;
    },
  });
  return out;
}

function treeCursorBlock(state: EditorState, pos: number): StructBlock | null {
  const doc = state.doc;
  for (let n: SyntaxNode | null = syntaxTree(state).resolveInner(pos, 1); n; n = n.parent) {
    if (!BLOCK_NODES.has(n.name)) continue;
    let node = n;
    if (node.parent && WRAPPERS.has(node.parent.name)) node = node.parent;
    if (SKIP_AT_TOP.has(node.name) && node.parent?.type.isTop) continue;
    const startLine = doc.lineAt(node.from).number;
    const endLine = lastLine(doc, node.from, node.to);
    if (endLine > startLine) return { from: node.from, to: node.to, startLine, endLine, depth: 0, name: node.name };
  }
  return null;
}

// ---- heuristics for stream grammars and standard syntax

const BRACE = 0;
const INDENT = 1;
const SECTION = 2;
interface Frame {
  kind: 0 | 1 | 2;
  structural: boolean;
  indent: number;
  start: number;
  depth: number;
  /** An `end`-like word at the frame's own indent: the frame closes after this line. */
  closeHere: boolean;
}
interface ScanState {
  frames: Frame[];
  /** Closing marker of an open block comment or multi-line string. */
  comment: string | null;
  str: string | null;
  /** A header line waiting for its `{` on the next line (Allman braces). */
  pending: number;
  lastLine: number;
}
interface LexConfig {
  line: readonly string[];
  block: readonly (readonly [string, string])[];
  lineStart: readonly string[];
  key: string;
  /** ASCII characters that can start a comment or a string. */
  special: Uint8Array;
  /** Some marker starts with a non-ASCII character. */
  wide: boolean;
}
const lexCache = new Map<string, LexConfig>();
function makeLex(line: readonly string[], block: readonly (readonly [string, string])[], lineStart: readonly string[], key: string): LexConfig {
  let cfg = lexCache.get(key);
  if (!cfg) {
    const special = new Uint8Array(128);
    let wide = false;
    for (const m of [...line, ...block.map(([a]) => a), "\"", "'", "`"]) {
      const c = m.charCodeAt(0);
      if (c < 128) special[c] = 1;
      else wide = true;
    }
    cfg = { line, block, lineStart, key, special, wide };
    lexCache.set(key, cfg);
  }
  return cfg;
}

const LINE_CAP = 4000;
const CHECKPOINT = 256;
const MODIFIERS = new Set("export public private protected internal static final abstract async override virtual inline extern pub unsafe const open sealed data partial default declare local global friend synchronized native mutable mutating fileprivate required convenience lazy dynamic suspend tailrec operator infix".split(" "));
const DEF_WORDS = new Set("function func fun fn def defp defmodule defmacro defn class struct enum interface trait impl module namespace object record union sub proc procedure method macro subroutine program entity architecture package message service extension protocol actor task cdef cpdef".split(" "));
/** These end with `;` only when they are forward declarations. */
const FORWARD = new Set("class struct enum interface trait impl union object record package namespace message service".split(" "));
const CONTROL = new Set("if for while switch catch return sizeof new delete else do case when match foreach elif elsif unless until with using lock fixed throw typeof await yield".split(" "));
const CLOSER = /^(?:[}\])]|end\b|end[a-z_]+|fi\b|esac\b|done\b|until\b|next\b|wend\b|loop\b)/;
/** `begin` at a header's own indent continues it (Pascal, VHDL); a lone `{` is handled as Allman braces. */
const CONTINUES = /^begin\b/;
const SECTION_LINE = /^\[\[?[\w][\w .:"'/@-]{0,200}\]\]?$/;
const DIRECTIVE = /^#\s*(?:include|define|undef|ifdef|ifndef|if|elif|else|endif|pragma|error|warning|line|region|endregion|import|using)\b/;

const isWordChar = (c: number) => (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 95 || c >= 0xc0;
const isSpace = (c: number) => c === 32 || c === 9;

function lexConfig(state: EditorState, lang: Language): LexConfig {
  const g = genericOptionsOf(lang);
  if (g) return makeLex(g.line, g.block, g.lineStart, `g${JSON.stringify([g.line, g.block, g.lineStart])}`);
  const tok = state.languageDataAt<{ line?: string; block?: { open: string; close: string } }>("commentTokens", 0)[0];
  const line = tok?.line ? [tok.line] : [];
  const block: [string, string][] = tok?.block ? [[tok.block.open, tok.block.close]] : [];
  return makeLex(line, block, [], `${lang.name}:${JSON.stringify([line, block])}`);
}

/** Is this (trimmed, comment- and string-free) line a definition? */
export function isHeader(t: string): boolean {
  const n = Math.min(t.length, 400);
  let i = 0;
  for (let w = 0; w < 8 && i < n; w++) {
    while (i < n && isSpace(t.charCodeAt(i))) i++;
    const s = i;
    while (i < n && isWordChar(t.charCodeAt(i))) i++;
    if (i === s) break;
    const word = t.slice(s, i).toLowerCase();
    if (DEF_WORDS.has(word)) return !(FORWARD.has(word) && t.endsWith(";"));
    if (word === "type" && /\b(?:struct|interface|enum|class)\b/.test(t)) return true;
    if (!MODIFIERS.has(word)) break;
    if (t[i] === "(") {
      const close = t.indexOf(")", i);
      if (close < 0) break;
      i = close + 1;
    }
  }
  return isSignature(t);
}

/** `int main(int argc) {`, `void setup()`, `render() {`: a C-like function head. */
function isSignature(t: string): boolean {
  const open = t.indexOf("(");
  if (open <= 0 || open > 300) return false;
  let e = open;
  while (e > 0 && isSpace(t.charCodeAt(e - 1))) e--;
  let s = e;
  while (s > 0 && (isWordChar(t.charCodeAt(s - 1)) || t[s - 1] === ":" || t[s - 1] === "~")) s--;
  if (s === e) return false;
  const name = t.slice(s, e).split("::").pop()!.toLowerCase();
  if (!name || CONTROL.has(name)) return false;
  const before = t.slice(0, s).trim();
  if (before) {
    if (!/^[\w\s:<>,*&[\]]+$/.test(before)) return false;
    const words = before.split(/[\s*&]+/).filter(Boolean);
    const last = (words[words.length - 1] ?? "").toLowerCase();
    if (CONTROL.has(last) || last === "else") return false;
  }
  const close = t.lastIndexOf(")");
  if (close < open) return before.length > 0;
  const tail = t.slice(close + 1).trim();
  if (tail.length > 200 || tail.endsWith(";") || tail.endsWith(",") || tail.includes("=>")) return false;
  if (/[=]/.test(tail.replace(/->/g, ""))) return false;
  if (!before && !tail.endsWith("{")) return false;
  return true;
}

/** The line with comments and string contents removed; multi-line state carried in `st`. */
function strip(st: ScanState, text: string, cfg: LexConfig): string {
  let i = 0;
  let res = "";
  let seg = 0;
  const n = text.length;
  if (st.comment) {
    const end = text.indexOf(st.comment);
    if (end < 0) return "";
    i = seg = end + st.comment.length;
    st.comment = null;
  } else if (st.str) {
    const end = closeOf(text, 0, st.str);
    if (end < 0) {
      // A triple-quoted string goes on; a "…\ continuation goes on only with another backslash.
      if (st.str.length === 1 && !text.endsWith("\\")) st.str = null;
      return "";
    }
    i = seg = end;
    st.str = null;
  }
  let firstCode = -1;
  while (i < n) {
    const c = text.charCodeAt(i);
    if (isSpace(c)) {
      i++;
      continue;
    }
    if (firstCode < 0) {
      firstCode = i;
      for (const m of cfg.lineStart) {
        if (text.startsWith(m, i) || (m === "REM" && text.substr(i, 4).toUpperCase() === "@REM")) return res + text.slice(seg, i);
      }
      if (c === 35 && DIRECTIVE.test(text.slice(i, i + 40))) return res + text.slice(seg); // a directive line is code
    }
    if (c < 128 ? !cfg.special[c] : !cfg.wide) {
      i++;
      continue;
    }
    const prev = i > 0 ? text.charCodeAt(i - 1) : 32;
    let cut = -1;
    for (const [open, close] of cfg.block) {
      if (!text.startsWith(open, i)) continue;
      if (open !== "(" && !(isSpace(prev) || i === 0 || ";{}(),=:>".includes(text[i - 1]))) continue;
      const end = text.indexOf(close, i + open.length);
      if (end < 0) {
        st.comment = close;
        return res + text.slice(seg, i);
      }
      cut = end + close.length;
      break;
    }
    if (cut < 0) {
      for (const m of cfg.line) {
        if (!text.startsWith(m, i)) continue;
        const atStart = i === firstCode;
        let ok = i === 0 || isSpace(prev);
        if (m === "//") ok = ok || ";)}],".includes(text[i - 1]);
        if (m === "#") ok = atStart ? text[i + 1] !== "[" && text[i + 1] !== "{" : isSpace(prev) && (i + 1 >= n || isSpace(text.charCodeAt(i + 1)));
        if (m === "--") ok = ok && (i + 2 >= n || " \t-[".includes(text[i + 2]));
        if (ok) return res + text.slice(seg, i);
      }
      if (c === 34 || c === 96 || (c === 39 && !isWordChar(prev))) {
        const q = text[i];
        const triple = (c === 34 || c === 39) && text.startsWith(q + q + q, i);
        const quote = triple ? q + q + q : q;
        const end = closeOf(text, i + quote.length, quote);
        if (end >= 0) cut = end;
        else if (triple || (c === 34 && text.endsWith("\\"))) {
          st.str = quote;
          return res + text.slice(seg, i);
        }
      }
    }
    if (cut >= 0) {
      res += text.slice(seg, i) + " ";
      i = seg = cut;
      continue;
    }
    i++;
  }
  return res + text.slice(seg);
}

function closeOf(text: string, from: number, quote: string): number {
  const end = Math.min(text.length, from + LINE_CAP);
  for (let i = from; i < end; i++) {
    const c = text.charCodeAt(i);
    if (c === 92) {
      i++;
      continue;
    }
    if (text.startsWith(quote, i)) {
      if (quote === "'" && isWordChar(text.charCodeAt(i + 1))) continue;
      return i + quote.length;
    }
  }
  return -1;
}

function indentOf(text: string): number {
  let w = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c === 32) w++;
    else if (c === 9) w += 4 - (w % 4);
    else break;
  }
  return w;
}

function structuralDepth(frames: Frame[]): number {
  let d = 0;
  for (const f of frames) if (f.structural) d++;
  return d;
}

function closeFrame(st: ScanState, out: StructBlock[], end: number): void {
  const f = st.frames.pop()!;
  if (f.structural && end > f.start) out.push({ from: 0, to: 0, startLine: f.start, endLine: end, depth: f.depth, name: f.kind === SECTION ? "Section" : "Block" });
}

function pushFrame(st: ScanState, kind: 0 | 1 | 2, structural: boolean, indent: number, start: number): void {
  st.frames.push({ kind, structural, indent, start, depth: structural ? structuralDepth(st.frames) + 1 : 0, closeHere: false });
}

/** Advance the scanner over one line, pushing finished blocks to `out`. */
function scanLine(st: ScanState, raw: string, line: number, cfg: LexConfig, out: StructBlock[]): void {
  const text = raw.length > LINE_CAP ? raw.slice(0, LINE_CAP) : raw;
  const code = strip(st, text, cfg).trim();
  if (!code) return;
  const indent = indentOf(text);
  const lower = code.slice(0, 24).toLowerCase();
  const closer = CLOSER.test(lower);
  // Dedent closes indentation blocks; an `end` at the block's own indent belongs to it.
  for (let top = st.frames[st.frames.length - 1]; top && top.kind === INDENT && indent <= top.indent; top = st.frames[st.frames.length - 1]) {
    if (indent === top.indent && (closer || (CONTINUES.test(lower) && st.lastLine === top.start))) {
      if (closer) top.closeHere = true;
      break;
    }
    closeFrame(st, out, st.lastLine);
  }
  if (SECTION_LINE.test(code) && st.frames.every((f) => f.kind === SECTION)) {
    while (st.frames.length) closeFrame(st, out, st.lastLine);
    pushFrame(st, SECTION, true, indent, line);
    st.lastLine = line;
    st.pending = -1;
    return;
  }
  const header = !closer && isHeader(code);
  let opened = false;
  for (let i = 0; i < code.length; i++) {
    const c = code.charCodeAt(i);
    if (c === 125) {
      // `}`: close to the nearest brace frame
      while (st.frames.length && st.frames[st.frames.length - 1].kind === INDENT && !st.frames[st.frames.length - 1].closeHere) closeFrame(st, out, st.lastLine);
      const top = st.frames[st.frames.length - 1];
      if (top?.kind === BRACE) closeFrame(st, out, line);
    } else if (c === 123) {
      const allman = !opened && i === 0 && st.pending >= 0;
      const structural = (header && !opened) || allman;
      pushFrame(st, BRACE, structural, indent, allman ? st.pending : line);
      opened = true;
    }
  }
  st.pending = -1;
  if (header && !opened) {
    pushFrame(st, INDENT, true, indent, line);
    st.pending = line;
  }
  const top = st.frames[st.frames.length - 1];
  if (top?.closeHere) closeFrame(st, out, line);
  st.lastLine = line;
}

const copyState = (s: ScanState): ScanState => ({ ...s, frames: s.frames.map((f) => ({ ...f })) });
const freshState = (): ScanState => ({ frames: [], comment: null, str: null, pending: -1, lastLine: 0 });

interface ScanCache {
  key: string;
  /** Scanner state before line L, for L = 1, 257, 513 … */
  points: Map<number, ScanState>;
}
const scanCaches = new WeakMap<Text, ScanCache>();

function scanCache(doc: Text, key: string): ScanCache {
  let c = scanCaches.get(doc);
  if (!c || c.key !== key) {
    c = { key, points: new Map([[1, freshState()]]) };
    scanCaches.set(doc, c);
  }
  return c;
}

interface ScanResult {
  st: ScanState;
  closed: StructBlock[];
  /** Last line scanned. */
  last: number;
}

/**
 * Scan from the nearest checkpoint at or before `fromLine` through `toLine`,
 * then on while `more(st)` holds. Leaves checkpoints behind.
 */
function scan(doc: Text, cfg: LexConfig, cache: ScanCache, fromLine: number, toLine: number, more?: (st: ScanState, closed: StructBlock[]) => boolean): ScanResult {
  let start = 1;
  for (const k of cache.points.keys()) if (k <= fromLine && k > start) start = k;
  const st = copyState(cache.points.get(start)!);
  const closed: StructBlock[] = [];
  const iter = doc.iterLines(start, doc.lines + 1);
  let line = start;
  for (; line <= doc.lines; line++) {
    if (line > toLine && !more?.(st, closed)) break;
    if ((line - 1) % CHECKPOINT === 0 && !cache.points.has(line)) cache.points.set(line, copyState(st));
    const r = iter.next();
    if (r.done) break;
    scanLine(st, r.value, line, cfg, closed);
  }
  return { st, closed, last: line - 1 };
}

const frameBlock = (f: Frame, endLine: number): StructBlock => ({ from: 0, to: 0, startLine: f.start, endLine, depth: f.depth, name: f.kind === SECTION ? "Section" : "Block" });

/** Blocks around `line` after scanning it: closed on it, or still open. */
function blocksAt(r: ScanResult, line: number): { block: StructBlock | null; frame: Frame | null } {
  let block: StructBlock | null = null;
  let frame: Frame | null = null;
  for (const b of r.closed) if (b.startLine <= line && b.endLine >= line && (!block || b.depth > block.depth)) block = b;
  for (const f of r.st.frames) {
    if (f.structural && f.start <= line && (!block || f.depth > block.depth)) {
      frame = f;
      block = frameBlock(f, line);
    }
  }
  if (block && frame && block.depth !== frame.depth) frame = null;
  return { block, frame };
}

/** Blocks overlapping lines [fromLine, toLine], plus the innermost block around `cursorLine` if it reaches them. */
function scanBlocks(state: EditorState, lang: Language, fromLine: number, toLine: number, cursorLine: number): { blocks: StructBlock[]; cursor: StructBlock | null } {
  const doc = state.doc;
  const cfg = lexConfig(state, lang);
  const cache = scanCache(doc, cfg.key);
  const r = scan(doc, cfg, cache, fromLine, toLine);
  const atEnd = r.last >= doc.lines;
  const open = r.st.frames.filter((f) => f.structural).map((f) => frameBlock(f, atEnd ? Math.max(r.st.lastLine, f.start) : toLine));
  const blocks = [...r.closed, ...open].filter((b) => b.endLine > b.startLine && b.endLine >= fromLine && b.startLine <= toLine).sort((a, b) => a.startLine - b.startLine || a.depth - b.depth);
  let cursor: StructBlock | null = null;
  if (cursorLine >= fromLine && cursorLine <= toLine) {
    for (const b of blocks) if (b.startLine <= cursorLine && b.endLine >= cursorLine && (!cursor || b.depth > cursor.depth)) cursor = b;
  } else {
    // The cursor is off screen: its block matters only if it reaches the visible lines.
    const at = blocksAt(scan(doc, cfg, cache, cursorLine, cursorLine), cursorLine).block;
    if (at) cursor = blocks.find((b) => b.startLine === at.startLine && b.depth === at.depth) ?? null;
  }
  return { blocks, cursor };
}

/** The innermost heuristic block around `line`, scanning on until it closes. */
function scanCursorBlock(state: EditorState, lang: Language, line: number): StructBlock | null {
  const doc = state.doc;
  const cfg = lexConfig(state, lang);
  const cache = scanCache(doc, cfg.key);
  let target: Frame | null = null;
  let found: StructBlock | null = null;
  const r = scan(doc, cfg, cache, line, line, (st, closed) => {
    if (found === null) {
      // First call: just past `line`.
      const at = blocksAt({ st, closed, last: line }, line);
      found = at.block ?? { from: 0, to: 0, startLine: 0, endLine: 0, depth: 0, name: "" };
      target = at.frame;
    }
    return target !== null && st.frames.includes(target);
  });
  const closedHere = blocksAt({ st: r.st, closed: r.closed, last: line }, line).block;
  const f = target as Frame | null;
  if (f) {
    const done = r.closed.find((b) => b.startLine === f.start && b.depth === f.depth);
    return done ?? frameBlock(f, Math.max(r.st.lastLine, f.start));
  }
  return closedHere && closedHere.endLine > closedHere.startLine ? closedHere : null;
}

/** Keep the scanner checkpoints before an edit for the new document. */
function carryCheckpoints(u: ViewUpdate): void {
  const old = scanCaches.get(u.startState.doc);
  if (!old) return;
  let first = Infinity;
  u.changes.iterChangedRanges((fromA) => void (first = Math.min(first, fromA)));
  if (first === Infinity) return;
  const firstLine = u.startState.doc.lineAt(Math.min(first, u.startState.doc.length)).number;
  const points = new Map<number, ScanState>();
  for (const [line, st] of old.points) if (line <= firstLine) points.set(line, st);
  if (!points.has(1)) points.set(1, freshState());
  scanCaches.set(u.state.doc, { key: old.key, points });
}

function usesTree(lang: Language): boolean {
  return !(lang instanceof StreamLanguage);
}

function analyzeCode(state: EditorState, fromLine: number, toLine: number): { blocks: StructBlock[]; cursor: StructBlock | null } {
  const lang = state.facet(languageFacet);
  if (!lang) return { blocks: [], cursor: null };
  const doc = state.doc;
  const head = state.selection.main.head;
  if (usesTree(lang)) {
    return { blocks: treeBlocks(state, doc.line(fromLine).from, doc.line(toLine).to), cursor: treeCursorBlock(state, head) };
  }
  return scanBlocks(state, lang, fromLine, toLine, doc.lineAt(head).number);
}

/** Blocks overlapping lines fromLine..toLine (1-based), outermost first. */
export function codeBlocks(state: EditorState, fromLine: number, toLine: number): StructBlock[] {
  return analyzeCode(state, fromLine, toLine).blocks;
}

/** The innermost block around the cursor (or `pos`). */
export function cursorBlock(state: EditorState, pos = state.selection.main.head): StructBlock | null {
  const lang = state.facet(languageFacet);
  if (!lang) return null;
  if (usesTree(lang)) return treeCursorBlock(state, pos);
  return scanCursorBlock(state, lang, state.doc.lineAt(pos).number);
}

// ---- Markdown

export interface MdSection {
  level: number;
  startLine: number;
  endLine: number;
}
export type MdBlockKind = "p" | "list" | "quote" | "table" | "front" | "code" | "math" | "html";
export interface MdBlock {
  kind: MdBlockKind;
  startLine: number;
  endLine: number;
}
export interface MdOutline {
  sections: MdSection[];
  blocks: MdBlock[];
  /** Heading level by line. */
  headings: Map<number, number>;
}

const MD_KIND: Record<string, MdBlockKind> = {
  Paragraph: "p",
  BulletList: "list",
  OrderedList: "list",
  Blockquote: "quote",
  FencedCode: "code",
  CodeBlock: "code",
  FrontMatter: "front",
  MathBlock: "math",
  HTMLBlock: "html",
  CommentBlock: "html",
  ProcessingInstructionBlock: "html",
};

/** `|---|:--:|` */
function isDelimiterRow(text: string): boolean {
  let dashes = 0;
  let pipes = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === "-") dashes++;
    else if (c === "|") pipes++;
    else if (c !== ":" && c !== " " && c !== "\t") return false;
  }
  return dashes >= 3 && pipes >= 1;
}

interface MdHead {
  from: number;
  level: number;
}
interface MdSpan {
  kind: MdBlockKind;
  from: number;
  to: number;
  /** Lazily: the end without trailing whitespace, and whether a paragraph is a table. */
  end?: number;
  table?: boolean;
}
interface MdIndex {
  heads: MdHead[];
  spans: MdSpan[];
}
const indexes = new WeakMap<Tree, { doc: Text; index: MdIndex }>();

/** Top-level headings and blocks by position. No line numbers: cheap enough to rebuild on every parse. */
function mdIndex(state: EditorState): MdIndex {
  const tree = syntaxTree(state);
  const hit = indexes.get(tree);
  if (hit && hit.doc === state.doc) return hit.index;
  const heads: MdHead[] = [];
  const spans: MdSpan[] = [];
  const c = tree.cursor();
  if (c.firstChild()) {
    do {
      const name = c.name;
      if (name.length === 11 && (name.startsWith("ATXHeading") || name.startsWith("SetextHead"))) {
        heads.push({ from: c.from, level: name.charCodeAt(10) - 48 });
        continue;
      }
      const kind = MD_KIND[name];
      if (kind) spans.push({ kind, from: c.from, to: c.to });
    } while (c.nextSibling());
  }
  const index = { heads, spans };
  indexes.set(tree, { doc: state.doc, index });
  return index;
}

function spanEnd(doc: Text, b: MdSpan): number {
  if (b.end === undefined) {
    let end = Math.min(b.to, doc.length);
    for (let n = 0; end > b.from && n < 4096; n++) {
      const ch = doc.sliceString(end - 1, end);
      if (ch !== "\n" && ch !== " " && ch !== "\t" && ch !== "\r") break;
      end--;
    }
    b.end = Math.max(b.from, end - 1);
  }
  return b.end;
}

function spanKind(doc: Text, b: MdSpan): MdBlockKind {
  if (b.kind !== "p") return b.kind;
  if (b.table === undefined) {
    const first = doc.lineAt(b.from);
    b.table = first.number < doc.lines && first.to < spanEnd(doc, b) && isDelimiterRow(doc.line(first.number + 1).text);
  }
  return b.table ? "table" : "p";
}

/** Index of the last item with `from <= pos`, or -1. */
function lastFromBy(list: readonly { from: number }[], pos: number): number {
  let lo = 0;
  let hi = list.length - 1;
  let found = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (list[mid].from <= pos) {
      found = mid;
      lo = mid + 1;
    } else hi = mid - 1;
  }
  return found;
}

/** Where heading `i`'s section ends: just before the next heading of the same or higher level. */
function sectionTo(heads: readonly MdHead[], i: number, docEnd: number): number {
  const level = heads[i].level;
  for (let j = i + 1; j < heads.length; j++) if (heads[j].level <= level) return heads[j].from - 1;
  return docEnd;
}

/** Sections (heading to the next heading of the same or higher level) and top-level blocks, by line. */
export function markdownOutline(state: EditorState): MdOutline {
  const doc = state.doc;
  const { heads, spans } = mdIndex(state);
  const last = lastLine(doc, 0, doc.length);
  const sections = heads.map((h, i) => {
    const startLine = doc.lineAt(h.from).number;
    const to = sectionTo(heads, i, -1);
    return { level: h.level, startLine, endLine: to < 0 ? Math.max(startLine, last) : doc.lineAt(to).number };
  });
  const headings = new Map(heads.map((h) => [doc.lineAt(h.from).number, h.level] as [number, number]));
  const blocks = spans.map((b) => ({ kind: spanKind(doc, b), startLine: doc.lineAt(b.from).number, endLine: doc.lineAt(spanEnd(doc, b)).number }));
  return { sections, blocks, headings };
}

function markdownClasses(state: EditorState, lines: [number, number][], out: Map<number, string>): void {
  const doc = state.doc;
  const { heads, spans } = mdIndex(state);
  const head = state.selection.main.head;
  const ci = lastFromBy(heads, doc.lineAt(head).to);
  const cur = ci >= 0 ? { from: heads[ci].from, to: sectionTo(heads, ci, doc.length) } : null;
  const curLine = doc.lineAt(head);
  const bi = lastFromBy(spans, curLine.to);
  const curSpan = bi >= 0 && spanEnd(doc, spans[bi]) >= curLine.from ? spans[bi] : null;
  for (const [fromLine, toLine] of lines) {
    for (let l = fromLine; l <= toLine; l++) {
      const line = doc.line(l);
      const cls: string[] = [];
      const hi = lastFromBy(heads, line.to);
      if (hi >= 0) {
        const h = heads[hi];
        cls.push("cm-mn-sec", `cm-mn-s${h.level}`);
        if (cur && line.from <= cur.to && line.to >= cur.from) cls.push("cm-mn-scur");
        if (h.from >= line.from) cls.push("cm-mn-head", `cm-mn-h${h.level}`);
      }
      const si = lastFromBy(spans, line.to);
      if (si >= 0 && spanEnd(doc, spans[si]) >= line.from) {
        const b = spans[si];
        cls.push(`cm-mn-m-${spanKind(doc, b)}`);
        if (b === curSpan) cls.push("cm-mn-mcur");
      }
      if (cls.length) out.set(l, `cm-mn-st ${cls.join(" ")}`);
    }
  }
}

function codeClasses(state: EditorState, lines: [number, number][], out: Map<number, string>): void {
  for (const [from, to] of lines) {
    const { blocks, cursor } = analyzeCode(state, from, to);
    const depth = new Uint8Array(to - from + 1);
    for (const b of blocks) {
      const d = Math.min(b.depth, 3);
      for (let l = Math.max(b.startLine, from); l <= Math.min(b.endLine, to); l++) if (depth[l - from] < d) depth[l - from] = d;
    }
    for (let l = from; l <= to; l++) {
      const d = depth[l - from];
      const cur = cursor && l >= cursor.startLine && l <= cursor.endLine;
      if (d || cur) out.set(l, `cm-mn-st cm-mn-b${Math.max(d, 1)}${cur ? " cm-mn-bcur" : ""}`);
    }
  }
}

/** Line number → classes, for the lines in `ranges` (the visible ranges). */
export function structureLineClasses(state: EditorState, ranges: readonly { from: number; to: number }[], level: TintLevel): Map<number, string> {
  const out = new Map<number, string>();
  if (level === "off") return out;
  const lang = state.facet(languageFacet);
  if (!lang) return out;
  const doc = state.doc;
  const lines: [number, number][] = ranges.map((r) => [doc.lineAt(r.from).number, doc.lineAt(Math.min(r.to, doc.length)).number]);
  if (lang.name === "markdown") markdownClasses(state, lines, out);
  else codeClasses(state, lines, out);
  return out;
}

const lineDecos = new Map<string, Decoration>();
function lineDeco(cls: string): Decoration {
  let d = lineDecos.get(cls);
  if (!d) lineDecos.set(cls, (d = Decoration.line({ class: cls })));
  return d;
}

export function structureDecorations(state: EditorState, ranges: readonly { from: number; to: number }[], level: TintLevel): DecorationSet {
  const classes = structureLineClasses(state, ranges, level);
  if (!classes.size) return Decoration.none;
  const b = new RangeSetBuilder<Decoration>();
  for (const line of [...classes.keys()].sort((x, y) => x - y)) {
    const at = state.doc.line(line).from;
    b.add(at, at, lineDeco(classes.get(line)!));
  }
  return b.finish();
}

const tints = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    constructor(readonly view: EditorView) {
      views.add(view);
      this.decorations = this.build();
    }
    update(u: ViewUpdate) {
      if (u.docChanged) carryCheckpoints(u);
      const level = u.state.field(levelField);
      if (u.docChanged || u.viewportChanged || u.selectionSet || level !== u.startState.field(levelField) || syntaxTree(u.state) !== syntaxTree(u.startState)) {
        this.decorations = this.build();
      }
    }
    build(): DecorationSet {
      return structureDecorations(this.view.state, this.view.visibleRanges, this.view.state.field(levelField));
    }
    destroy() {
      views.delete(this.view);
    }
  },
  { decorations: (v) => v.decorations },
);

/** The editor extension: decorations for the visible lines, following the setting. */
export function structureTints(): Extension {
  return [levelField, tints];
}
