// The editor's file view built in the browser (a small subset of the Rust
// file engine): UTF-8 / UTF-16 detection, line endings, Trojan Source
// characters, binary sniffing by magic bytes.

export interface WebFinding {
  threat: string;
  codepoint: string;
  offset_utf16: number;
  line: number;
  column: number;
}

export interface WebFileView {
  path: string;
  kind: string;
  mime: string;
  size: number;
  encoding: string;
  encoding_label: string;
  line_ending: "lf" | "crlf" | "cr" | "mixed" | "none";
  text: string | null;
  findings: WebFinding[];
  entropy: number | null;
}

const MAGIC: [string, number[], string][] = [
  ["Png", [0x89, 0x50, 0x4e, 0x47], "image/png"],
  ["Jpeg", [0xff, 0xd8, 0xff], "image/jpeg"],
  ["Gif", [0x47, 0x49, 0x46, 0x38], "image/gif"],
  ["Pdf", [0x25, 0x50, 0x44, 0x46], "application/pdf"],
  ["Zip", [0x50, 0x4b, 0x03, 0x04], "application/zip"],
  ["Gzip", [0x1f, 0x8b], "application/gzip"],
  ["Elf", [0x7f, 0x45, 0x4c, 0x46], "application/x-elf"],
  ["Sqlite", [0x53, 0x51, 0x4c, 0x69, 0x74, 0x65], "application/vnd.sqlite3"],
];

export function lineEnding(t: string): WebFileView["line_ending"] {
  const crlf = (t.match(/\r\n/g) ?? []).length;
  const lf = (t.match(/(?<!\r)\n/g) ?? []).length;
  const cr = (t.match(/\r(?!\n)/g) ?? []).length;
  const kinds = [crlf, lf, cr].filter((n) => n > 0).length;
  if (kinds === 0) return "none";
  if (kinds > 1) return "mixed";
  return crlf ? "crlf" : lf ? "lf" : "cr";
}

function threatOf(cp: number, atStart: boolean): string | null {
  if ((cp >= 0x202a && cp <= 0x202e) || (cp >= 0x2066 && cp <= 0x2069) || cp === 0x200e || cp === 0x200f || cp === 0x061c) return "BidiControl";
  if ((cp >= 0x200b && cp <= 0x200d) || cp === 0x2060 || cp === 0x180e) return "ZeroWidth";
  if (cp === 0xfeff && !atStart) return "StrayBom";
  if ((cp >= 0xe0000 && cp <= 0xe007f) || cp === 0x00ad || (cp >= 0x2061 && cp <= 0x2064)) return "Invisible";
  return null;
}

export function scanUnicode(t: string): WebFinding[] {
  const out: WebFinding[] = [];
  let line = 1, col = 1, off = 0;
  for (const ch of t) {
    const cp = ch.codePointAt(0)!;
    const th = threatOf(cp, off === 0);
    if (th) out.push({ threat: th, codepoint: `U+${cp.toString(16).toUpperCase().padStart(4, "0")}`, offset_utf16: off, line, column: col });
    if (ch === "\n") {
      line++;
      col = 1;
    } else col++;
    off += ch.length;
  }
  return out;
}

export function entropy(b: Uint8Array): number {
  if (!b.length) return 0;
  const f = new Array(256).fill(0);
  for (const x of b) f[x]++;
  return -f.reduce((s, n) => (n ? s + (n / b.length) * Math.log2(n / b.length) : s), 0);
}

export function fileView(path: string, b: Uint8Array): WebFileView {
  const base = { path, size: b.length, findings: [] as WebFinding[] };
  if (!b.length) return { ...base, kind: "Empty", mime: "text/plain", encoding: "utf-8", encoding_label: "UTF-8", line_ending: "none", text: "", entropy: null };
  for (const [kind, sig, mime] of MAGIC) {
    if (sig.every((v, i) => b[i] === v)) return { ...base, kind, mime, encoding: "binary", encoding_label: "binary", line_ending: "none", text: null, entropy: entropy(b) };
  }
  let text: string | null = null;
  let encoding = "utf-8", label = "UTF-8";
  try {
    if (b[0] === 0xef && b[1] === 0xbb && b[2] === 0xbf) {
      text = new TextDecoder("utf-8", { fatal: true }).decode(b.subarray(3));
      encoding = "utf-8-bom";
      label = "UTF-8 with BOM";
    } else if (b[0] === 0xff && b[1] === 0xfe) {
      text = new TextDecoder("utf-16le", { fatal: true }).decode(b.subarray(2));
      encoding = "utf-16le";
      label = "UTF-16 LE";
    } else if (b[0] === 0xfe && b[1] === 0xff) {
      text = new TextDecoder("utf-16be", { fatal: true }).decode(b.subarray(2));
      encoding = "utf-16be";
      label = "UTF-16 BE";
    } else if (!b.subarray(0, 8192).includes(0)) {
      text = new TextDecoder("utf-8", { fatal: true }).decode(b);
    }
  } catch {
    text = null;
  }
  if (text === null) return { ...base, kind: "Binary", mime: "application/octet-stream", encoding: "binary", encoding_label: "binary", line_ending: "none", text: null, entropy: entropy(b) };
  if (text.replace(/^\uFEFF/, "").trimStart().startsWith("-----BEGIN MAKER ENCRYPTED NOTE-----")) {
    return { ...base, kind: "EncryptedNote", mime: "text/plain", encoding: "utf-8", encoding_label: "UTF-8", line_ending: "lf", text: null, entropy: null };
  }
  const eol = lineEnding(text);
  return { ...base, kind: "Text", mime: "text/plain", encoding, encoding_label: label, line_ending: eol, text: text.replace(/\r\n?/g, "\n"), findings: scanUnicode(text.replace(/\r\n?/g, "\n")), entropy: null };
}

/** Editor text (LF) → bytes in the file's style. The browser saves UTF-8 (with or without BOM). */
export function encodeText(text: string, encoding: string, eol: string): Uint8Array {
  const t = eol === "crlf" ? text.replace(/\n/g, "\r\n") : eol === "cr" ? text.replace(/\n/g, "\r") : text;
  const body = new TextEncoder().encode(t);
  if (encoding === "utf-8" || encoding === "binary") return body;
  if (encoding === "utf-8-bom") return new Uint8Array([0xef, 0xbb, 0xbf, ...body]);
  throw `The browser version saves UTF-8 only; this file is ${encoding}. Use the desktop app to keep its encoding.`;
}
