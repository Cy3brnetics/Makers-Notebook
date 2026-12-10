// Token-aware beautify and minify for brace languages: PHP, JS/TS, CSS/SCSS/Less,
// C/C++, Java, C#, Go, Rust, Kotlin, Swift, Dart … No parser: a tokenizer that
// knows each language's strings and comments, which is enough to never touch
// the inside of a string, comment, heredoc, template or regex literal.

export type Flavor = "php" | "js" | "css" | "c";

type Kind = "ws" | "nl" | "comment" | "str" | "word" | "num" | "punct" | "raw" | "pre";
export interface Tok {
  k: Kind;
  v: string;
}

const OPS = [
  "<<<", ">>>=", "===", "!==", "**=", "<=>", "...", "??=", "<<=", ">>=", ">>>", "?->", "&&=", "||=",
  "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "++", "--", "+=", "-=", "*=", "/=", "%=", ".=", "&=", "|=", "^=",
  "->", "::", "<<", ">>", "**", "?.",
];

const REGEX_AFTER_WORD = new Set(["return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw", "case", "do", "else", "yield", "await"]);

function isWordStart(c: string): boolean {
  return /[A-Za-z_$\u0080-￿]/.test(c);
}
function isWordChar(c: string): boolean {
  return /[A-Za-z0-9_$\u0080-￿]/.test(c);
}

/** Split source into tokens. Never fails: anything unrecognised becomes a punct token. */
export function tokenize(src: string, flavor: Flavor): Tok[] {
  const out: Tok[] = [];
  let i = 0;
  const n = src.length;
  // PHP files start in inline-HTML mode until `<?php` / `<?=` / `<?`.
  let inPhp = flavor !== "php";
  const lastSig = (): Tok | undefined => {
    for (let j = out.length - 1; j >= 0; j--) if (out[j].k !== "ws" && out[j].k !== "nl" && out[j].k !== "comment") return out[j];
    return undefined;
  };
  while (i < n) {
    if (!inPhp) {
      const at = src.indexOf("<?", i);
      const end = at < 0 ? n : at;
      if (end > i) out.push({ k: "raw", v: src.slice(i, end) });
      if (at < 0) break;
      const tag = /^<\?(php\b|=)?/i.exec(src.slice(at, at + 6))![0];
      out.push({ k: "raw", v: tag });
      i = at + tag.length;
      inPhp = true;
      continue;
    }
    const c = src[i];
    const c2 = src.slice(i, i + 2);
    if (flavor === "php" && c2 === "?>") {
      // PHP swallows one newline right after the closing tag.
      let j = i + 2;
      if (src[j] === "\n") j++;
      else if (src.slice(j, j + 2) === "\r\n") j += 2;
      out.push({ k: "raw", v: src.slice(i, j) });
      i = j;
      inPhp = false;
      continue;
    }
    if (c === "\n" || c2 === "\r\n") {
      const len = c === "\n" ? 1 : 2;
      out.push({ k: "nl", v: "\n" });
      i += len;
      continue;
    }
    if (c === " " || c === "\t" || c === "\r" || c === "\f" || c === "\v") {
      let j = i;
      while (j < n && /[ \t\r\f\v]/.test(src[j]) && src.slice(j, j + 2) !== "\r\n") j++;
      out.push({ k: "ws", v: src.slice(i, j) });
      i = j;
      continue;
    }
    // Comments
    if (flavor !== "css" && c2 === "//") {
      let j = src.indexOf("\n", i);
      if (j < 0) j = n;
      // In PHP a `?>` ends a line comment.
      if (flavor === "php") {
        const close = src.indexOf("?>", i);
        if (close >= 0 && close < j) j = close;
      }
      out.push({ k: "comment", v: src.slice(i, j).replace(/\r$/, "") });
      i = j;
      continue;
    }
    if (flavor === "php" && c === "#" && src[i + 1] !== "[") {
      let j = src.indexOf("\n", i);
      if (j < 0) j = n;
      const close = src.indexOf("?>", i);
      if (close >= 0 && close < j) j = close;
      out.push({ k: "comment", v: src.slice(i, j).replace(/\r$/, "") });
      i = j;
      continue;
    }
    if (c2 === "/*") {
      let j = src.indexOf("*/", i + 2);
      j = j < 0 ? n : j + 2;
      out.push({ k: "comment", v: src.slice(i, j) });
      i = j;
      continue;
    }
    // C preprocessor lines stay whole (they end at the newline).
    if (flavor === "c" && c === "#" && (out.length === 0 || out[out.length - 1].k === "nl" || (out[out.length - 1].k === "ws" && (out.length === 1 || out[out.length - 2].k === "nl")))) {
      let j = i;
      while (j < n) {
        if (src[j] === "\n") {
          if (src[j - 1] === "\\") {
            j++;
            continue;
          }
          break;
        }
        j++;
      }
      out.push({ k: "pre", v: src.slice(i, j).replace(/\r$/, "") });
      i = j;
      continue;
    }
    // PHP heredoc / nowdoc: kept byte for byte, including the newline after the closing marker.
    if (flavor === "php" && src.startsWith("<<<", i)) {
      const m = /^<<<[ \t]*(['"]?)([A-Za-z_][A-Za-z0-9_]*)\1\r?\n/.exec(src.slice(i, i + 200));
      if (m) {
        const id = m[2];
        const re = new RegExp(`\\n[ \\t]*${id}\\b`, "g");
        re.lastIndex = i + m[0].length - 1;
        const end = re.exec(src);
        const j = end ? end.index + end[0].length : n;
        out.push({ k: "str", v: src.slice(i, j) });
        i = j;
        continue;
      }
    }
    // Strings
    if (c === '"' || c === "'" || (c === "`" && flavor !== "c" && flavor !== "css")) {
      let j = i + 1;
      let depth = 0;
      while (j < n) {
        const d = src[j];
        if (d === "\\") {
          j += 2;
          continue;
        }
        if (c === "`" && d === "$" && src[j + 1] === "{") {
          depth++;
          j += 2;
          continue;
        }
        if (c === "`" && depth > 0 && d === "}") {
          depth--;
          j++;
          continue;
        }
        if (d === c && depth === 0) {
          j++;
          break;
        }
        if (d === "\n" && c !== "`" && flavor !== "php" && flavor !== "css") break; // unterminated: stop at the line end
        j++;
      }
      out.push({ k: "str", v: src.slice(i, j) });
      i = j;
      continue;
    }
    // JS regex literal, decided by what came before.
    if (flavor === "js" && c === "/") {
      const prev = lastSig();
      const regexOk =
        !prev ||
        (prev.k === "punct" && !/^[)\]}]$/.test(prev.v) && prev.v !== "++" && prev.v !== "--") ||
        (prev.k === "word" && REGEX_AFTER_WORD.has(prev.v));
      if (regexOk) {
        let j = i + 1;
        let cls = false;
        while (j < n && src[j] !== "\n") {
          const d = src[j];
          if (d === "\\") {
            j += 2;
            continue;
          }
          if (d === "[") cls = true;
          else if (d === "]") cls = false;
          else if (d === "/" && !cls) break;
          j++;
        }
        if (src[j] === "/") {
          j++;
          while (j < n && /[a-z]/i.test(src[j])) j++;
          out.push({ k: "str", v: src.slice(i, j) });
          i = j;
          continue;
        }
      }
    }
    if (/[0-9]/.test(c) || (c === "." && /[0-9]/.test(src[i + 1] ?? ""))) {
      let j = i + 1;
      while (j < n && /[0-9A-Za-z_.]/.test(src[j])) {
        // 1e-5 / 1E+5
        if ((src[j] === "e" || src[j] === "E") && (src[j + 1] === "-" || src[j + 1] === "+") && !/^0[xX]/.test(src.slice(i, j))) j++;
        j++;
      }
      out.push({ k: "num", v: src.slice(i, j) });
      i = j;
      continue;
    }
    if (isWordStart(c) || (flavor === "php" && c === "$" && isWordStart(src[i + 1] ?? "")) || (flavor === "css" && c === "-" && isWordStart(src[i + 1] ?? ""))) {
      let j = i + 1;
      while (j < n && (isWordChar(src[j]) || (flavor === "css" && src[j] === "-"))) j++;
      out.push({ k: "word", v: src.slice(i, j) });
      i = j;
      continue;
    }
    const op = flavor === "css" ? undefined : OPS.find((o) => src.startsWith(o, i));
    if (op) {
      out.push({ k: "punct", v: op });
      i += op.length;
      continue;
    }
    out.push({ k: "punct", v: c });
    i++;
  }
  return out;
}

const OP_CHARS = "+-*/%<>=!&|^?.:~";

/** Would joining a and b with no space change the tokens? */
function needsSpace(a: Tok, b: Tok, flavor: Flavor): boolean {
  if (a.k === "raw" || b.k === "raw") return false;
  const x = a.v[a.v.length - 1];
  const y = b.v[0];
  if (isWordChar(x) && isWordChar(y)) return true;
  if (flavor === "css") return false;
  if ((a.k === "num" && y === ".") || (x === "." && b.k === "num")) return true;
  if (OP_CHARS.includes(x) && OP_CHARS.includes(y)) return true;
  if (flavor === "js" && x === "/" && b.k === "str" && y === "/") return true;
  return false;
}

/** CSS keeps a space only where it is a descendant combinator or separates values. */
function cssSep(prev: Tok, t: Tok, hadWs: boolean, parens: number, braces: number): string {
  if (!hadWs) return "";
  if (parens > 0) return prev.v === "(" || prev.v === "," || prev.v === ":" || t.v === ")" || t.v === "," || t.v === ":" ? "" : " ";
  // Inside a rule a colon separates property and value.
  if (braces > 0 && t.v === ":") return "";
  const a = prev.v[prev.v.length - 1];
  const b = t.v[0];
  const left = isWordChar(a) || ")]%\"'*".includes(a);
  const right = isWordChar(b) || "#.[:*-+(\"'".includes(b);
  return left && right ? " " : "";
}

/** Comments worth keeping in a shipped file: licences (`/*!`, `@license`, `@preserve`). */
function keepComment(v: string): boolean {
  return v.startsWith("/*!") || /@license|@preserve/.test(v);
}

const STMT_END_TAIL = /[\w$)\]}'"`]$|\+\+$|--$/;
const STMT_START_HEAD = /^[\w$(\[{'"`+\-!~/]/;

/** Remove comments and every whitespace run that does not change the program. */
export function minify(src: string, flavor: Flavor): string {
  const toks = tokenize(src, flavor);
  const out: string[] = [];
  let prev: Tok | null = null;
  let hadWs = false;
  let hadNl = false;
  let parens = 0;
  let braces = 0;
  for (const t of toks) {
    if (t.k === "ws") {
      hadWs = true;
      continue;
    }
    if (t.k === "nl") {
      hadWs = hadNl = true;
      continue;
    }
    if (t.k === "comment" && !keepComment(t.v)) {
      hadWs = true;
      continue;
    }
    let sep = "";
    if (prev) {
      if (prev.k === "pre" || t.k === "pre") sep = "\n";
      else if (prev.k === "raw") sep = /^<\?php$/i.test(prev.v) && t.k !== "raw" ? " " : "";
      else if (t.k === "raw") sep = "";
      else if (flavor === "css") sep = cssSep(prev, t, hadWs, parens, braces);
      else if (flavor === "js" && hadNl && STMT_END_TAIL.test(prev.v) && STMT_START_HEAD.test(t.v)) sep = "\n";
      else if (needsSpace(prev, t, flavor)) sep = " ";
    }
    if (flavor === "css" && t.v === "}" && out[out.length - 1] === ";") out.pop();
    if (sep) out.push(sep);
    out.push(t.v);
    if (flavor === "css" && t.k === "punct") {
      if (t.v === "(") parens++;
      else if (t.v === ")") parens = Math.max(0, parens - 1);
      else if (t.v === "{") braces++;
      else if (t.v === "}") braces = Math.max(0, braces - 1);
    }
    prev = t;
    hadWs = hadNl = false;
  }
  let s = out.join("");
  if (prev?.k === "pre") s += "\n";
  return s;
}

const OPEN = "{([";
const CLOSE = "})]";
const SPACED_OPS = new Set(["=", "==", "===", "!=", "!==", "<=", ">=", "=>", "&&", "||", "??", "+=", "-=", "*=", "/=", "%=", ".=", "??=", "<=>", "|=", "&=", "^=", "<<=", ">>=", "**=", "&&=", "||="]);
const KEYWORD_PAREN = new Set(["if", "for", "foreach", "while", "switch", "catch", "elseif", "match", "with"]);
const JOIN_AFTER_BRACE = new Set(["else", "elseif", "catch", "finally", "while"]);
/** Keywords that read better with a space before what follows: `case 'g'`, `return (int)…`, `echo "x"`. */
const SPACE_AFTER_KEYWORD = new Set(["case", "return", "echo", "print", "else", "new", "throw", "yield", "include", "require", "include_once", "require_once", "use", "as", "instanceof", "typeof", "delete", "void", "await", "do", "in", "of", "and", "or", "xor", "not", "goto", "namespace", "extends", "implements"]);
const PHP_SPACED = new Set(["<", ">", "|", "&", "^", "?", ":"]);

/** Re-indent (normal code) or expand and indent (minified code). Strings and comments are untouched. */
export function beautify(src: string, flavor: Flavor, indent = "    "): string {
  // Minified when most of the text sits in very long lines.
  const lines = src.split("\n");
  const inLong = lines.filter((l) => l.length > 160).reduce((n, l) => n + l.length, 0);
  const minified = inLong > src.length * 0.5;
  return minified ? expand(src, flavor, indent) : reindent(src, flavor, indent);
}

function reindent(src: string, flavor: Flavor, indent: string): string {
  const toks = tokenize(src, flavor);
  const out: string[] = [];
  let depth = 0;
  let atLineStart = true;
  let blank = 0;
  let line: string[] = [];
  let lineDepth = 0;
  let firstTok: Tok | null = null;
  const flush = () => {
    const text = line.join("").replace(/[ \t]+$/, "");
    if (!text) {
      blank++;
      if (blank <= 1 && out.length) out.push("");
    } else {
      blank = 0;
      // A line that starts with a closer sits at the depth it closes to; continuation lines (-> . ? : && ||) one deeper.
      let d = lineDepth;
      if (firstTok && firstTok.k === "punct" && CLOSE.includes(firstTok.v[0])) d = Math.max(0, d - 1);
      if (firstTok && firstTok.k === "punct" && ["->", "?->", ".", "?", ":", "&&", "||", "??", "+"].includes(firstTok.v) && flavor !== "css") d++;
      out.push(indent.repeat(Math.max(0, d)) + text);
    }
    line = [];
    atLineStart = true;
    firstTok = null;
  };
  for (const t of toks) {
    if (t.k === "nl") {
      flush();
      continue;
    }
    if (t.k === "raw") {
      // Inline HTML in PHP: emit as is, line structure included.
      const parts = t.v.split("\n");
      parts.forEach((p, i) => {
        if (i > 0) {
          out.push(line.join(""));
          line = [];
          blank = 0;
        }
        line.push(p);
      });
      atLineStart = false;
      continue;
    }
    if (atLineStart) {
      if (t.k === "ws") continue;
      atLineStart = false;
      lineDepth = depth;
      firstTok = t;
    }
    if (t.k === "punct" && OPEN.includes(t.v)) depth++;
    if (t.k === "punct" && CLOSE.includes(t.v)) depth = Math.max(0, depth - 1);
    if ((t.k === "comment" || t.k === "str") && t.v.includes("\n")) {
      // Multi-line comment or string: its continuation lines keep their own layout.
      const parts = t.v.split("\n");
      line.push(parts[0]);
      flush();
      for (let i = 1; i < parts.length - 1; i++) out.push(parts[i].replace(/[ \t]+$/, ""));
      line.push(parts[parts.length - 1]);
      atLineStart = false;
      lineDepth = depth;
      firstTok = null;
      continue;
    }
    line.push(t.v);
  }
  if (line.length) flush();
  while (out.length && out[out.length - 1] === "") out.pop();
  return out.join("\n") + "\n";
}

function expand(src: string, flavor: Flavor, indent: string): string {
  // Remember where the source had whitespace: those spaces can matter (`- -`, `1 . 2`, CSS `.a :hover`, `0 -1px`).
  const spaced = new Set<Tok>();
  const toks: Tok[] = [];
  let ws = false;
  for (const t of tokenize(src, flavor)) {
    if (t.k === "ws" || t.k === "nl") {
      ws = true;
      continue;
    }
    if (ws) spaced.add(t);
    toks.push(t);
    ws = false;
  }
  let out = "";
  let depth = 0;
  let parens = 0;
  let caseOpen = false;
  const nl = () => {
    out = out.replace(/[ \t]+$/, "");
    if (!out.endsWith("\n") && out.length) out += "\n";
    out += indent.repeat(Math.max(0, depth));
  };
  const nextSig = (i: number) => toks[i + 1];
  for (let i = 0; i < toks.length; i++) {
    const t = toks[i];
    const prev = toks[i - 1];
    const next = nextSig(i);
    if (t.k === "raw") {
      out += t.v;
      if (/^<\?php$/i.test(t.v)) out += "\n";
      continue;
    }
    if (t.k === "comment") {
      if (out.trim()) nl();
      out += t.v;
      nl();
      continue;
    }
    if (t.k === "pre") {
      nl();
      out += t.v;
      nl();
      continue;
    }
    if (t.v === "}" && t.k === "punct") {
      depth = Math.max(0, depth - 1);
      nl();
      out += "}";
      if (next && next.k === "word" && JOIN_AFTER_BRACE.has(next.v)) out += " ";
      else if (next && next.k === "punct" && ",;)].".includes(next.v[0])) {
        /* stays on this line */
      } else nl();
      if (flavor === "css" && depth === 0 && next) out = out.replace(/\n(\s*)$/, "\n\n$1");
      continue;
    }
    if (t.v === "{" && t.k === "punct") {
      if (out && !/[\s(]$/.test(out)) out += " ";
      out += "{";
      depth++;
      if (next && next.v === "}") continue;
      nl();
      continue;
    }
    if (t.k === "punct" && (t.v === "(" || t.v === "[")) parens++;
    if (t.k === "punct" && (t.v === ")" || t.v === "]")) parens = Math.max(0, parens - 1);
    if (t.v === ";" && t.k === "punct") {
      out += ";";
      if (parens === 0 && next && next.v !== "}") nl();
      else if (parens > 0) out += " ";
      continue;
    }
    if (t.v === "," && t.k === "punct") {
      out += ", ";
      continue;
    }
    if (t.k === "word" && (t.v === "case" || t.v === "default")) caseOpen = true;
    if (t.v === ":" && t.k === "punct" && caseOpen) {
      caseOpen = false;
      out = out.replace(/[ ]+$/, "") + ": ";
      continue;
    }
    if (t.k === "punct" && (SPACED_OPS.has(t.v) || (flavor === "php" && PHP_SPACED.has(t.v) && !(t.v === "?" && next?.v === ">") && !(t.v === ":" && (prev?.v === ")" || prev?.v === ":" || next?.v === ":"))))) {
      out = out.replace(/[ ]+$/, "") + " " + t.v + " ";
      continue;
    }
    if (flavor === "css" && t.v === ":" && depth > 0 && parens === 0) {
      out += ": ";
      continue;
    }
    if (flavor === "php" && t.v === ":" && prev?.v === ")" && next?.k === "word") {
      out += ": ";
      continue;
    }
    if (prev && !/[\s(\[]$/.test(out) && !out.endsWith("\n")) {
      if (spaced.has(t) || needsSpace(prev, t, flavor)) out += " ";
      else if (prev.k === "word" && SPACE_AFTER_KEYWORD.has(prev.v) && (t.k === "str" || t.k === "num" || t.v === "(" || t.v === "[")) out += " ";
      else if (prev.k === "word" && KEYWORD_PAREN.has(prev.v) && t.v === "(") out += " ";
      else if (prev.v === ")" && t.k === "word" && flavor !== "css") out += " ";
    }
    out += t.v;
  }
  return out.replace(/[ \t]+$/gm, "").replace(/\n{3,}/g, "\n\n").trimEnd() + "\n";
}
