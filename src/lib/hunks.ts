// Line diff with per-hunk accept/reject, used by the inline diff reviewer.
// Pure functions; the Svelte side only renders and calls these.

export type Op = { kind: "eq" | "del" | "add"; text: string };

export interface Hunk {
  id: number;
  /** 0-based index into the old lines where the change starts. */
  oldStart: number;
  oldLines: string[];
  newLines: string[];
  /** Up to `context` unchanged lines around, for display only. */
  before: string[];
  after: string[];
}

export function splitLines(text: string): string[] {
  if (text === "") return [];
  const l = text.split("\n");
  // A trailing newline is a terminator, not an extra empty line.
  if (l[l.length - 1] === "") l.pop();
  return l;
}

/** LCS-based diff (O(n*m) with a common prefix/suffix trim). Files are capped by the 16 MiB editor limit; fine for source files. */
export function diffLines(a: string[], b: string[]): Op[] {
  let s = 0;
  while (s < a.length && s < b.length && a[s] === b[s]) s++;
  let ea = a.length;
  let eb = b.length;
  while (ea > s && eb > s && a[ea - 1] === b[eb - 1]) {
    ea--;
    eb--;
  }
  const am = a.slice(s, ea);
  const bm = b.slice(s, eb);
  const n = am.length;
  const m = bm.length;
  const ops: Op[] = a.slice(0, s).map((text) => ({ kind: "eq", text }));
  if (n * m > 4_000_000) {
    // Too large for a quadratic table: treat the middle as one replacement.
    for (const text of am) ops.push({ kind: "del", text });
    for (const text of bm) ops.push({ kind: "add", text });
  } else {
    const w = m + 1;
    const t = new Uint32Array((n + 1) * w);
    for (let i = n - 1; i >= 0; i--)
      for (let j = m - 1; j >= 0; j--)
        t[i * w + j] = am[i] === bm[j] ? t[(i + 1) * w + j + 1] + 1 : Math.max(t[(i + 1) * w + j], t[i * w + j + 1]);
    let i = 0;
    let j = 0;
    while (i < n && j < m) {
      if (am[i] === bm[j]) {
        ops.push({ kind: "eq", text: am[i] });
        i++;
        j++;
      } else if (t[(i + 1) * w + j] >= t[i * w + j + 1]) ops.push({ kind: "del", text: am[i++] });
      else ops.push({ kind: "add", text: bm[j++] });
    }
    while (i < n) ops.push({ kind: "del", text: am[i++] });
    while (j < m) ops.push({ kind: "add", text: bm[j++] });
  }
  for (const text of a.slice(ea)) ops.push({ kind: "eq", text });
  return ops;
}

export function makeHunks(oldText: string, newText: string, context = 3): Hunk[] {
  const a = splitLines(oldText);
  const b = splitLines(newText);
  const ops = diffLines(a, b);
  const hunks: Hunk[] = [];
  let oldPos = 0;
  let cur: Hunk | null = null;
  for (const op of ops) {
    if (op.kind === "eq") {
      cur = null;
      oldPos++;
      continue;
    }
    if (!cur) {
      cur = { id: hunks.length, oldStart: oldPos, oldLines: [], newLines: [], before: a.slice(Math.max(0, oldPos - context), oldPos), after: [] };
      hunks.push(cur);
    }
    if (op.kind === "del") {
      cur.oldLines.push(op.text);
      oldPos++;
    } else cur.newLines.push(op.text);
  }
  for (const h of hunks) {
    const end = h.oldStart + h.oldLines.length;
    h.after = a.slice(end, end + context);
  }
  return hunks;
}

/** Old text with the accepted hunks applied. Preserves the old file's trailing newline state unless all hunks touch the end. */
export function applyHunks(oldText: string, newText: string, hunks: Hunk[], accepted: Set<number>): string {
  const a = splitLines(oldText);
  const out: string[] = [];
  let pos = 0;
  for (const h of hunks) {
    out.push(...a.slice(pos, h.oldStart));
    if (accepted.has(h.id)) out.push(...h.newLines);
    else out.push(...h.oldLines);
    pos = h.oldStart + h.oldLines.length;
  }
  out.push(...a.slice(pos));
  if (accepted.size === hunks.length) return newText; // accept all = exactly the proposal
  const endsNl = oldText === "" ? true : oldText.endsWith("\n");
  return out.join("\n") + (out.length && endsNl ? "\n" : "");
}
