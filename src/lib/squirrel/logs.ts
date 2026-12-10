// A bounded log buffer for the viewer: search, highlight, export.
import type { LogLine } from "./types";

export class LogBuffer {
  lines: LogLine[] = [];
  constructor(public cap = 5000) {}
  push(more: LogLine[]): void {
    this.lines.push(...more);
    if (this.lines.length > this.cap) this.lines.splice(0, this.lines.length - this.cap);
  }
  clear(): void {
    this.lines = [];
  }
  search(q: string): LogLine[] {
    const n = q.toLowerCase();
    return n ? this.lines.filter((l) => l.text.toLowerCase().includes(n)) : this.lines;
  }
  toText(timestamps: boolean): string {
    return this.lines.map((l) => (timestamps && l.ts ? `${l.ts} ${l.text}` : l.text)).join("\n") + (this.lines.length ? "\n" : "");
  }
}

export function highlight(text: string, q: string): { text: string; hit: boolean }[] {
  if (!q) return [{ text, hit: false }];
  const out: { text: string; hit: boolean }[] = [];
  const lower = text.toLowerCase();
  const n = q.toLowerCase();
  let i = 0;
  for (;;) {
    const j = lower.indexOf(n, i);
    if (j < 0) break;
    if (j > i) out.push({ text: text.slice(i, j), hit: false });
    out.push({ text: text.slice(j, j + n.length), hit: true });
    i = j + n.length;
  }
  if (i < text.length) out.push({ text: text.slice(i), hit: false });
  return out;
}
