// Library part previews: which call to render, and a small queue so parts
// that scroll into view render a few at a time (each is a native OpenSCAD run).

/** Example values for parameters a part cannot render without (preview only; Insert keeps the real call).
 * Only the first name of each alias group is filled, so libraries never see two spellings of one argument. */
const FILL: [string[], string][] = [
  [["spec"], '"M3"'],
  [["length", "l", "len"], "10"],
  [["teeth"], "20"],
  [["mod", "circ_pitch", "diam_pitch", "pitch"], "1"],
  [["size"], "10"],
];

/** The call to preview: `undef` arguments are dropped (the library's defaults apply), except a few
 * well-known ones that get an example value (`spec="M3"`, `length=10`, `teeth=20`, `mod=1`, `size=10`). */
export function previewCall(call: string): string {
  const m = /^\s*([A-Za-z_$][\w$]*)\s*\(([\s\S]*)\)\s*;?\s*$/.exec(call);
  if (!m) return call;
  const raw = splitArgs(m[2]).map((a) => a.trim()).filter(Boolean);
  const names = raw.map((a) => /^([A-Za-z_$][\w$]*)\s*=/.exec(a)?.[1] ?? null);
  const setNames = new Set(raw.filter((a) => !/=\s*undef$/.test(a)).map((a, i) => names[raw.indexOf(a)] ?? `#${i}`));
  const out: string[] = [];
  for (let i = 0; i < raw.length; i++) {
    const a = raw[i];
    const name = names[i];
    if (!/=\s*undef$/.test(a) || !name) {
      out.push(a);
      continue;
    }
    const group = FILL.find(([g]) => g.includes(name));
    if (group && group[0][0] === name && !group[0].some((n) => setNames.has(n))) {
      out.push(`${name} = ${group[1]}`);
      setNames.add(name);
    }
  }
  return `${m[1]}(${out.join(", ")});`;
}

/** Split on top-level commas (not inside brackets or strings). */
function splitArgs(s: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let quote = false;
  let cur = "";
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (quote) {
      cur += c;
      if (c === "\\") cur += s[++i] ?? "";
      else if (c === '"') quote = false;
      continue;
    }
    if (c === '"') quote = true;
    else if ("([{".includes(c)) depth++;
    else if (")]}".includes(c)) depth--;
    if (c === "," && depth === 0) {
      out.push(cur);
      cur = "";
    } else cur += c;
  }
  out.push(cur);
  return out;
}

/** Runs jobs with at most `limit` at once; `stop()` drops what has not started. */
export class PreviewQueue {
  private waiting: { key: string; run: () => Promise<void> }[] = [];
  private active = 0;
  private stopped = false;
  constructor(private limit = 2) {}

  add(key: string, run: () => Promise<void>): void {
    if (this.stopped || this.waiting.some((w) => w.key === key)) return;
    this.waiting.push({ key, run });
    this.pump();
  }

  /** Forget a part that scrolled out of view before it started. */
  drop(key: string): void {
    this.waiting = this.waiting.filter((w) => w.key !== key);
  }

  stop(): void {
    this.stopped = true;
    this.waiting = [];
  }

  get pending(): number {
    return this.waiting.length + this.active;
  }

  private pump(): void {
    while (!this.stopped && this.active < this.limit && this.waiting.length) {
      const job = this.waiting.shift()!;
      this.active++;
      void job
        .run()
        .catch(() => undefined)
        .finally(() => {
          this.active--;
          this.pump();
        });
    }
  }
}
