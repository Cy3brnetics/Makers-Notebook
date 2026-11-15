// Markdown editing helpers for the editor's context menu. Pure functions on
// strings so they are easy to test; the editor turns results into changes.

/** Wrap `text` in `mark` (e.g. **), or unwrap it if it is already wrapped. */
export function toggleWrap(text: string, mark: string): string {
  if (text.length >= mark.length * 2 && text.startsWith(mark) && text.endsWith(mark)) return text.slice(mark.length, text.length - mark.length);
  return `${mark}${text}${mark}`;
}

/** `- [ ] x` ↔ `- [x] x`; a plain list item or line becomes an open task. */
export function toggleTask(line: string): string {
  const m = /^(\s*(?:[-*+]|\d+[.)])\s+)\[( |x|X)\](.*)$/.exec(line);
  if (m) return `${m[1]}[${m[2] === " " ? "x" : " "}]${m[3]}`;
  const li = /^(\s*(?:[-*+]|\d+[.)])\s+)(.*)$/.exec(line);
  if (li) return `${li[1]}[ ] ${li[2]}`;
  const indent = /^\s*/.exec(line)?.[0] ?? "";
  return `${indent}- [ ] ${line.slice(indent.length)}`;
}

/** Is the line a task item, and is it done? */
export function taskState(line: string): "open" | "done" | null {
  const m = /^\s*(?:[-*+]|\d+[.)])\s+\[( |x|X)\]/.exec(line);
  return m ? (m[1] === " " ? "open" : "done") : null;
}

/** Set the heading level of a line (0 = plain text). */
export function setHeading(line: string, level: number): string {
  const body = line.replace(/^\s{0,3}#{1,6}\s+/, "");
  return level > 0 ? `${"#".repeat(Math.min(6, level))} ${body}` : body;
}

export function headingLevel(line: string): number {
  return /^\s{0,3}(#{1,6})\s/.exec(line)?.[1].length ?? 0;
}

/** A link at column `col` of `line`: wiki `[[x]]`, `[t](url)` or a bare URL. */
export function linkAt(line: string, col: number): { kind: "wiki" | "md" | "url"; target: string } | null {
  const pats: [RegExp, "wiki" | "md" | "url", number][] = [
    [/\[\[([^\]|]+)(?:\|[^\]]*)?\]\]/g, "wiki", 1],
    [/\[[^\]]*\]\(([^)\s]+)[^)]*\)/g, "md", 1],
    [/https?:\/\/[^\s)>\]]+/g, "url", 0],
  ];
  for (const [re, kind, g] of pats) {
    for (const m of line.matchAll(re)) {
      if (m.index! <= col && col <= m.index! + m[0].length) return { kind, target: m[g].trim() };
    }
  }
  return null;
}

export function table(cols: number, rows: number): string {
  const head = `| ${Array.from({ length: cols }, (_, i) => `Column ${i + 1}`).join(" | ")} |`;
  const sep = `| ${Array.from({ length: cols }, () => "---").join(" | ")} |`;
  const body = Array.from({ length: rows }, () => `| ${Array.from({ length: cols }, () => "   ").join(" | ")} |`);
  return [head, sep, ...body].join("\n");
}

/** Find where a word the user double-clicked in the rendered view sits in the source lines. */
export function locate(lines: string[], from: number, to: number, word: string): { line: number; col: number } {
  const w = word.trim();
  if (w) {
    for (let i = from; i < Math.min(to, lines.length); i++) {
      const c = lines[i].indexOf(w);
      if (c >= 0) return { line: i, col: c };
    }
  }
  // Skip the Markdown marker so the cursor lands on the text.
  const l = lines[from] ?? "";
  return { line: from, col: /^\s*(?:#{1,6}\s+|[-*+]\s+(?:\[[ xX]\]\s+)?|\d+[.)]\s+|>\s*)?/.exec(l)?.[0].length ?? 0 };
}
