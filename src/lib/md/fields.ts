// Inline fields: `[kind:: …]` controls and variables stored in the note text.
//
//   [slider:: servo_angle 0..180 = 90]       range input (optional `step 5`)
//   [toggle:: led = on]                      on/off switch
//   [select:: mode a|b|c = a]                drop-down
//   [number:: r1 = 4k7]                      number box (engineering suffixes)
//   [progress:: 40/100]  [progress:: 40%]    progress bar (click to set)
//   [vin:: 5]                                a plain variable (Dataview-style field)
//
// Controls write their new value back into the `= value` part of their own
// source line, so the note stays the single source of truth and the edit is
// a one-line diff. Pure string functions; the editor turns them into changes.

import { parseValue } from "./expr";

export type InputKind = "slider" | "toggle" | "select" | "number";
export const INPUT_KINDS: readonly InputKind[] = ["slider", "toggle", "select", "number"];
export const RESERVED = new Set<string>([...INPUT_KINDS, "progress"]);

export interface InputSpec {
  kind: InputKind;
  name: string;
  value: string;
  min?: number;
  max?: number;
  step?: number;
  options?: string[];
}

const NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;

/** Parse the body of `[kind:: body]`. Null when it does not fit the kind's grammar. */
export function parseInput(kind: string, body: string): InputSpec | null {
  const k = kind.toLowerCase();
  if (!(INPUT_KINDS as readonly string[]).includes(k)) return null;
  const eq = body.lastIndexOf("=");
  const head = (eq >= 0 ? body.slice(0, eq) : body).trim();
  const value = eq >= 0 ? body.slice(eq + 1).trim() : "";
  const [name, ...rest] = head.split(/\s+/);
  if (!name || !NAME.test(name)) return null;
  const spec: InputSpec = { kind: k as InputKind, name, value };
  const tail = rest.join(" ");
  if (k === "slider") {
    const m = /^(-?[\d.]+)\s*\.\.\s*(-?[\d.]+)(?:\s+step\s+([\d.]+))?$/.exec(tail);
    if (!m) return null;
    spec.min = Number(m[1]);
    spec.max = Number(m[2]);
    spec.step = m[3] ? Number(m[3]) : undefined;
    if (![spec.min, spec.max].every(Number.isFinite) || spec.max <= spec.min) return null;
    if (spec.step !== undefined && !(spec.step > 0)) return null;
    const v = Number(value);
    spec.value = value && Number.isFinite(v) ? String(Math.min(spec.max, Math.max(spec.min, v))) : String(spec.min);
  } else if (k === "toggle") {
    if (tail) return null;
    spec.value = /^(on|true|yes|1)$/i.test(value) ? "on" : "off";
  } else if (k === "select") {
    const opts = tail.split("|").map((s) => s.trim()).filter(Boolean);
    if (opts.length < 1) return null;
    spec.options = opts;
    if (!opts.includes(value)) spec.value = opts[0];
  } else if (k === "number") {
    if (tail) return null;
  }
  return spec;
}

/** `40/100`, `40%`, `0.4` → fraction 0..1 plus the written form. */
export function parseProgress(body: string): { frac: number; done: number; total: number; percent: boolean } | null {
  const t = body.trim();
  let m = /^(\d+(?:\.\d+)?)\s*\/\s*(\d+(?:\.\d+)?)$/.exec(t);
  if (m) {
    const done = Number(m[1]);
    const total = Number(m[2]);
    if (!(total > 0)) return null;
    return { frac: Math.min(1, done / total), done, total, percent: false };
  }
  m = /^(\d+(?:\.\d+)?)\s*%$/.exec(t);
  if (m) return { frac: Math.min(1, Number(m[1]) / 100), done: Number(m[1]), total: 100, percent: true };
  return null;
}

const FIELD = /\[([A-Za-z_][A-Za-z0-9_]*)::\s*([^\]\n]*)\]/g;
const FENCE = /^ {0,3}(`{3,}|~{3,})/;

/** Every variable a note defines: inputs (numeric values; toggles as 1/0) and `[name:: number]` fields. Fenced code is skipped. */
export function collectVars(src: string): Map<string, number> {
  const vars = new Map<string, number>();
  let fence = "";
  for (const line of src.split("\n")) {
    const f = FENCE.exec(line);
    if (f) {
      if (!fence) fence = f[1][0].repeat(f[1].length);
      else if (line.trim().startsWith(fence)) fence = "";
      continue;
    }
    if (fence || !line.includes("::")) continue;
    for (const m of line.matchAll(FIELD)) {
      const kind = m[1];
      if (kind.toLowerCase() === "progress") continue;
      const spec = parseInput(kind, m[2]);
      if (spec) {
        const v = parseValue(spec.value);
        if (v !== null) vars.set(spec.name, v);
      } else if (!RESERVED.has(kind.toLowerCase())) {
        const v = parseValue(m[2]);
        if (v !== null) vars.set(kind, v);
      }
    }
  }
  return vars;
}

/** Values must not be able to break out of the field. */
function cleanValue(v: string): string {
  return v.replace(/[\]\n\r=]/g, "").trim();
}

/**
 * Set the value of the `[kind:: name …]` control on `line`. Returns the new
 * line, or null when the control is not on it. Only the value changes.
 */
export function setInputValue(line: string, kind: string, name: string, value: string): string | null {
  if (!NAME.test(name) || !/^[a-z]+$/i.test(kind)) return null;
  const re = new RegExp(String.raw`\[${kind}::\s*${name}(?=[\s=\]])([^\]\n]*)\]`, "i");
  const m = re.exec(line);
  if (!m) return null;
  const body = m[1];
  const v = cleanValue(value);
  const eq = body.lastIndexOf("=");
  const start = m.index + m[0].length - 1 - body.length; // index of body in line
  if (eq >= 0) {
    const old = body.slice(eq + 1);
    const lead = /^\s*/.exec(old)![0];
    const trail = /\s*$/.exec(old)![0];
    const from = start + eq + 1;
    return line.slice(0, from) + lead + v + trail + line.slice(from + old.length);
  }
  const insertAt = start + body.replace(/\s+$/, "").length;
  return `${line.slice(0, insertAt)} = ${v}${line.slice(insertAt)}`;
}

/** Set the `n`-th `[progress:: …]` on `line` to `frac` (0..1), keeping its form (`x/total` or `%`). */
export function setProgress(line: string, n: number, frac: number): string | null {
  let i = 0;
  const re = /\[progress::\s*([^\]\n]*)\]/gi;
  for (const m of line.matchAll(re)) {
    if (i++ !== n) continue;
    const p = parseProgress(m[1]);
    if (!p) return null;
    const f = Math.min(1, Math.max(0, frac));
    const body = p.percent ? `${Math.round(f * 100)}%` : `${Math.round(f * p.total)}/${p.total}`;
    const at = m.index!;
    return `${line.slice(0, at)}[progress:: ${body}]${line.slice(at + m[0].length)}`;
  }
  return null;
}

/** Replace the `n`-th `{{draw}}` on `line` with `insert`. */
export function replaceDraw(line: string, n: number, insert: string): string | null {
  let i = 0;
  let out: string | null = null;
  line.replace(/\{\{\s*draw\s*\}\}/g, (m, at: number) => {
    if (i++ === n) out = line.slice(0, at) + insert + line.slice(at + m.length);
    return m;
  });
  return out;
}
