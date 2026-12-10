// A tiny, closed expression language for `{{= expr}}` in notes.
//
// Recursive descent over a fixed grammar; there is no `eval`, no `Function`,
// and no property access, so an expression can only read the note's own
// variables (a Map, never an object, so `__proto__` or `constructor` are
// just unknown names) and call the functions listed in FUNCS.
//
//   expr    := sum
//   sum     := product (("+" | "-") product)*
//   product := unary (("*" | "/" | "%") unary)*
//   unary   := ("-" | "+") unary | power
//   power   := atom ("^" unary)?          (right-associative, binds tighter than unary minus on its left)
//   atom    := number | name | name "(" args ")" | "(" expr ")"
//   number  := digits [. digits] [e[+-]digits] [suffix] | digits suffix digits   (4k7 = 4.7k)
//   suffix  := p n u µ m k K M G

export class ExprError extends Error {}

const SUFFIX: Record<string, number> = { p: 1e-12, n: 1e-9, u: 1e-6, µ: 1e-6, m: 1e-3, k: 1e3, K: 1e3, M: 1e6, G: 1e9 };

type Fn = { min: number; max: number; f: (...a: number[]) => number };
const FUNCS = new Map<string, Fn>([
  ["min", { min: 1, max: 32, f: (...a) => Math.min(...a) }],
  ["max", { min: 1, max: 32, f: (...a) => Math.max(...a) }],
  ["round", { min: 1, max: 2, f: (x, d = 0) => { const k = 10 ** Math.round(d); return Math.round(x * k) / k; } }],
  ["floor", { min: 1, max: 1, f: Math.floor }],
  ["ceil", { min: 1, max: 1, f: Math.ceil }],
  ["sqrt", { min: 1, max: 1, f: Math.sqrt }],
  ["abs", { min: 1, max: 1, f: Math.abs }],
  ["log10", { min: 1, max: 1, f: Math.log10 }],
  ["ln", { min: 1, max: 1, f: Math.log }],
  ["sin", { min: 1, max: 1, f: Math.sin }],
  ["cos", { min: 1, max: 1, f: Math.cos }],
  ["deg", { min: 1, max: 1, f: (r) => (r * 180) / Math.PI }],
  ["rad", { min: 1, max: 1, f: (d) => (d * Math.PI) / 180 }],
  // Maker helpers.
  /** Voltage divider output: vin · r2 / (r1 + r2). */
  ["divider", { min: 3, max: 3, f: (vin, r1, r2) => (vin * r2) / (r1 + r2) }],
  /** LED series resistor: (supply − forward voltage) / current. */
  ["led_r", { min: 3, max: 3, f: (vs, vf, i) => (vs - vf) / i }],
  /** Ohm's law: ohm(v, i) = resistance. */
  ["ohm", { min: 2, max: 2, f: (v, i) => v / i }],
  /** Power from voltage and current. */
  ["watts", { min: 2, max: 2, f: (v, i) => v * i }],
  /** Resistors in parallel. */
  ["par", { min: 2, max: 32, f: (...r) => 1 / r.reduce((s, x) => s + 1 / x, 0) }],
  /** RC low-pass cut-off frequency. */
  ["rc_fc", { min: 2, max: 2, f: (r, c) => 1 / (2 * Math.PI * r * c) }],
  /** Map x from one range to another (Arduino map()). */
  ["map", { min: 5, max: 5, f: (x, a, b, c, d) => c + ((x - a) * (d - c)) / (b - a) }],
]);
const CONSTS = new Map<string, number>([["pi", Math.PI], ["e", Math.E]]);

/** Names an expression may call (for docs and the slash menu). */
export const EXPR_FUNCTIONS = [...FUNCS.keys()];

type Tok = { k: "num"; v: number } | { k: "id"; v: string } | { k: "op"; v: string };

const MAX_LEN = 500;

function lex(src: string): Tok[] {
  if (src.length > MAX_LEN) throw new ExprError("expression too long");
  const out: Tok[] = [];
  let i = 0;
  while (i < src.length) {
    const c = src[i];
    if (c === " " || c === "\t") {
      i++;
      continue;
    }
    if (/[0-9.]/.test(c)) {
      const m = /^(\d+\.?\d*|\.\d+)(e[+-]?\d+)?/i.exec(src.slice(i));
      if (!m || m[0] === ".") throw new ExprError(`bad number at ${i + 1}`);
      i += m[0].length;
      let v = Number(m[0]);
      const s = src[i];
      if (s && s in SUFFIX && /\d/.test(src[i + 1] ?? "") && /^\d+$/.test(m[0])) {
        // 4k7 → 4.7k
        const frac = /^\d+/.exec(src.slice(i + 1))![0];
        v = Number(`${m[0]}.${frac}`) * SUFFIX[s];
        i += 1 + frac.length;
      } else if (s && s in SUFFIX && !/[A-Za-z0-9_]/.test(src[i + 1] ?? "")) {
        v *= SUFFIX[s];
        i++;
      }
      out.push({ k: "num", v });
      continue;
    }
    if (/[A-Za-z_]/.test(c)) {
      const m = /^[A-Za-z_][A-Za-z0-9_]*/.exec(src.slice(i))!;
      out.push({ k: "id", v: m[0] });
      i += m[0].length;
      continue;
    }
    if ("+-*/%^(),".includes(c)) {
      out.push({ k: "op", v: c });
      i++;
      continue;
    }
    throw new ExprError(`unexpected "${c}"`);
  }
  return out;
}

/** Evaluate `src` with `vars` (name → number). Throws ExprError on any problem. */
export function evaluate(src: string, vars: ReadonlyMap<string, number> = new Map()): number {
  const toks = lex(src);
  let p = 0;
  let depth = 0;
  const peek = () => toks[p];
  const isOp = (v: string) => toks[p]?.k === "op" && toks[p].v === v;
  const expect = (v: string) => {
    if (!isOp(v)) throw new ExprError(`expected "${v}"`);
    p++;
  };
  const enter = () => {
    if (++depth > 64) throw new ExprError("too deeply nested");
  };

  function sum(): number {
    let v = product();
    while (isOp("+") || isOp("-")) {
      const op = toks[p++].v;
      const r = product();
      v = op === "+" ? v + r : v - r;
    }
    return v;
  }
  function product(): number {
    let v = unary();
    while (isOp("*") || isOp("/") || isOp("%")) {
      const op = toks[p++].v;
      const r = unary();
      v = op === "*" ? v * r : op === "/" ? v / r : v % r;
    }
    return v;
  }
  function unary(): number {
    enter();
    try {
      if (isOp("-")) return p++, -unary();
      if (isOp("+")) return p++, unary();
      return power();
    } finally {
      depth--;
    }
  }
  function power(): number {
    const base = atom();
    if (isOp("^")) {
      p++;
      return base ** unary();
    }
    return base;
  }
  function atom(): number {
    const t = peek();
    if (!t) throw new ExprError("unexpected end");
    if (t.k === "num") return p++, t.v;
    if (t.k === "op" && t.v === "(") {
      p++;
      enter();
      const v = sum();
      depth--;
      expect(")");
      return v;
    }
    if (t.k === "id") {
      p++;
      if (isOp("(")) {
        const fn = FUNCS.get(t.v);
        if (!fn) throw new ExprError(`unknown function ${t.v}()`);
        p++;
        const args: number[] = [];
        if (!isOp(")")) {
          enter();
          args.push(sum());
          while (isOp(",")) p++, args.push(sum());
          depth--;
        }
        expect(")");
        if (args.length < fn.min || args.length > fn.max) throw new ExprError(`${t.v}() takes ${fn.min === fn.max ? fn.min : `${fn.min}–${fn.max}`} arguments`);
        return fn.f(...args);
      }
      const v = vars.get(t.v) ?? CONSTS.get(t.v);
      if (v === undefined) throw new ExprError(`unknown name ${t.v}`);
      return v;
    }
    throw new ExprError(`unexpected "${t.v}"`);
  }

  const v = sum();
  if (p < toks.length) throw new ExprError(`unexpected "${toks[p].v}"`);
  if (!Number.isFinite(v)) throw new ExprError("result is not a finite number");
  return v;
}

/** Parse a literal value as written in a note (`4k7`, `on`, `3.3`). */
export function parseValue(s: string): number | null {
  const t = s.trim();
  if (/^(on|true|yes)$/i.test(t)) return 1;
  if (/^(off|false|no)$/i.test(t)) return 0;
  try {
    const toks = lex(t);
    if (toks.length === 1 && toks[0].k === "num") return toks[0].v;
    if (toks.length === 2 && toks[0].k === "op" && toks[0].v === "-" && toks[1].k === "num") return -toks[1].v;
  } catch {
    /* not a number */
  }
  return null;
}
