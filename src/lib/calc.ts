// Engineering calculators for the Lab tools column (Phase 10). Pure functions,
// all SI units unless a name says otherwise. Each returns null for inputs that
// have no physical answer (zero or negative where that makes no sense).

const PREFIX: Record<string, number> = { p: 1e-12, n: 1e-9, u: 1e-6, µ: 1e-6, m: 1e-3, "": 1, k: 1e3, K: 1e3, M: 1e6, G: 1e9, R: 1 };

/**
 * Parse a number with an optional engineering prefix and unit:
 * "4.7k", "4k7", "4R7", "100n", "2.2uF", "12 V", "1e-3". Returns null if it
 * isn't a number. A trailing unit (letters other than the prefix) is ignored.
 */
export function parseEng(s: string): number | null {
  const t = s.trim().replace(/\s+/g, "").replace(/Ω|ohms?/gi, "");
  if (!t) return null;
  // Prefix used as the decimal point: 4k7, 4R7, 2u2.
  let m = /^(-?\d+)([pnuµmkKMGR])(\d+)[A-Za-z]*$/.exec(t);
  if (m) return Number(`${m[1]}.${m[3]}`) * PREFIX[m[2]];
  m = /^(-?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?)([pnuµmkKMGR]?)([A-Za-z%°]*)$/.exec(t);
  if (!m) return null;
  let prefix = m[2];
  // "1m" alone is milli; but "5mm" or "10MHz" read the first letter as the prefix
  // and the rest as a unit. A lone unit letter like "V" or "A" is not a prefix.
  if (!prefix && m[3]) {
    const p = m[3][0];
    if (p in PREFIX && m[3].length > 1 && p !== "R") prefix = p;
  }
  const v = Number(m[1]) * (PREFIX[prefix] ?? 1);
  return Number.isFinite(v) ? v : null;
}

/** Format with an engineering prefix and `digits` significant figures: 0.0047 F → "4.7 mF". */
export function fmt(v: number | null | undefined, unit = "", digits = 4): string {
  if (v == null || !Number.isFinite(v)) return "–";
  if (v === 0) return `0 ${unit}`.trim();
  const steps: [number, string][] = [[1e9, "G"], [1e6, "M"], [1e3, "k"], [1, ""], [1e-3, "m"], [1e-6, "µ"], [1e-9, "n"], [1e-12, "p"]];
  const a = Math.abs(v);
  const [f, p] = steps.find(([f]) => a >= f * 0.99995) ?? steps[steps.length - 1];
  return `${+(v / f).toPrecision(digits)} ${p}${unit}`.trim();
}

// ---------------------------------------------------------------- Ohm's law

export interface Ohms { v: number; i: number; r: number; p: number }

/** Any two of voltage, current, resistance and power give the other two. */
export function ohms(x: Partial<Ohms>): Ohms | null {
  const { v, i, r, p } = x;
  const ok = (n: number | undefined): n is number => n != null && Number.isFinite(n);
  const n = [v, i, r, p].filter(ok).length;
  if (n < 2) return null;
  let V: number, I: number;
  if (ok(v) && ok(i)) [V, I] = [v, i];
  else if (ok(v) && ok(r)) [V, I] = [v, v / r];
  else if (ok(i) && ok(r)) [V, I] = [i * r, i];
  else if (ok(v) && ok(p)) [V, I] = [v, p / v];
  else if (ok(i) && ok(p)) [V, I] = [p / i, i];
  else if (ok(r) && ok(p)) {
    if (r <= 0 || p < 0) return null;
    V = Math.sqrt(p * r);
    I = V / r;
  } else return null;
  const out = { v: V, i: I, r: V / I, p: V * I };
  return Object.values(out).every(Number.isFinite) ? out : null;
}

// -------------------------------------------------------- voltage divider

export function divider(vin: number, r1: number, r2: number): { vout: number; i: number; p1: number; p2: number; ratio: number } | null {
  if (!(r1 >= 0 && r2 > 0) || r1 + r2 <= 0) return null;
  const i = vin / (r1 + r2);
  return { vout: i * r2, i, p1: i * i * r1, p2: i * i * r2, ratio: r2 / (r1 + r2) };
}

/** Best E-series pair (R1, R2) for a wanted ratio Vout/Vin, with R1+R2 near `total`. */
export function dividerPair(vin: number, vout: number, series: Series = 24, total = 10e3): { r1: number; r2: number; vout: number; error: number } | null {
  if (!(vin > 0 && vout > 0 && vout < vin)) return null;
  const vals = decades(series, total / 1000, total * 10);
  let best: { r1: number; r2: number; vout: number; error: number } | null = null;
  for (const r2 of vals) {
    const r1 = nearestE((r2 * (vin - vout)) / vout, series);
    if (r1 == null) continue;
    const got = (vin * r2) / (r1 + r2);
    const error = (got - vout) / vout;
    const score = Math.abs(error) + Math.abs(Math.log10((r1 + r2) / total)) * 1e-3;
    const bestScore = best ? Math.abs(best.error) + Math.abs(Math.log10((best.r1 + best.r2) / total)) * 1e-3 : Infinity;
    if (score < bestScore) best = { r1, r2, vout: got, error };
  }
  return best;
}

// ---------------------------------------------------------------- E-series

export type Series = 6 | 12 | 24 | 48 | 96;
const E24 = [1.0, 1.1, 1.2, 1.3, 1.5, 1.6, 1.8, 2.0, 2.2, 2.4, 2.7, 3.0, 3.3, 3.6, 3.9, 4.3, 4.7, 5.1, 5.6, 6.2, 6.8, 7.5, 8.2, 9.1];

/** One decade (1.0 ≤ x < 10) of an IEC 60063 series. */
export function eSeries(n: Series): number[] {
  if (n <= 24) return E24.filter((_, i) => i % (24 / n) === 0);
  // E48/E96 are exactly 10^(i/n) rounded to 3 figures (only E192 has an exception).
  return Array.from({ length: n }, (_, i) => Math.round(Math.pow(10, i / n) * 100) / 100);
}

function decades(n: Series, lo: number, hi: number): number[] {
  const out: number[] = [];
  for (let d = Math.floor(Math.log10(lo)); d <= Math.ceil(Math.log10(hi)); d++) {
    for (const m of eSeries(n)) {
      const v = +(m * Math.pow(10, d)).toPrecision(3);
      if (v >= lo && v <= hi) out.push(v);
    }
  }
  return out;
}

/** Nearest standard value; `"up"` / `"down"` pick the next value at or above / at or below. */
export function nearestE(value: number, n: Series = 24, mode: "nearest" | "up" | "down" = "nearest"): number | null {
  if (!(value > 0) || !Number.isFinite(value)) return null;
  const d = Math.floor(Math.log10(value));
  const cands = [d - 1, d, d + 1].flatMap((k) => eSeries(n).map((m) => +(m * Math.pow(10, k)).toPrecision(3)));
  const eps = value * 1e-9;
  const pool = mode === "up" ? cands.filter((c) => c >= value - eps) : mode === "down" ? cands.filter((c) => c <= value + eps) : cands;
  let best = pool[0];
  for (const c of pool) {
    const better = mode === "up" ? c < best : mode === "down" ? c > best : Math.abs(Math.log(c / value)) < Math.abs(Math.log(best / value));
    if (better) best = c;
  }
  return best ?? null;
}

// --------------------------------------------------------- LED resistor

/** Series resistor for `count` LEDs in series. Picks the next E24 value up so the current stays at or below `i`. */
export function ledResistor(vs: number, vf: number, i: number, count = 1): { r: number; e24: number; iActual: number; pR: number; pLed: number } | null {
  const drop = vs - vf * count;
  if (!(i > 0 && drop > 0)) return null;
  const r = drop / i;
  const e24 = nearestE(r, 24, "up") ?? r;
  const iActual = drop / e24;
  return { r, e24, iActual, pR: iActual * iActual * e24, pLed: iActual * vf };
}

// ------------------------------------------------------------ battery life

export interface BatteryIn {
  /** mAh */
  capacity: number;
  /** mA while awake */
  active: number;
  /** seconds awake per cycle */
  activeTime: number;
  /** mA asleep (µA / 1000) */
  sleep: number;
  /** seconds asleep per cycle */
  sleepTime: number;
  /** usable fraction of the rated capacity (self-discharge, cut-off, temperature); 0.85 is a common rule of thumb */
  derate: number;
}

export function batteryLife(b: BatteryIn): { avg: number; hours: number; days: number } | null {
  const cycle = b.activeTime + b.sleepTime;
  if (!(b.capacity > 0 && cycle > 0 && b.derate > 0)) return null;
  const avg = (b.active * b.activeTime + b.sleep * b.sleepTime) / cycle;
  if (!(avg > 0)) return null;
  const hours = (b.capacity * b.derate) / avg;
  return { avg, hours, days: hours / 24 };
}

// --------------------------------------------------------------- steps/mm

export function stepsBelt(stepsPerRev: number, microsteps: number, pitchMm: number, teeth: number): number | null {
  const mmPerRev = pitchMm * teeth;
  return stepsPerRev > 0 && microsteps > 0 && mmPerRev > 0 ? (stepsPerRev * microsteps) / mmPerRev : null;
}

export function stepsLeadscrew(stepsPerRev: number, microsteps: number, leadMm: number, gear = 1): number | null {
  return stepsPerRev > 0 && microsteps > 0 && leadMm > 0 && gear > 0 ? (stepsPerRev * microsteps * gear) / leadMm : null;
}

/** New steps/mm from a test move: commanded vs measured distance. */
export function stepsCorrect(current: number, commanded: number, measured: number): number | null {
  return current > 0 && commanded > 0 && measured > 0 ? (current * commanded) / measured : null;
}

// ------------------------------------------------------------ trace width

const OZ_UM = 34.79; // 1 oz/ft² copper ≈ 34.79 µm
const RHO_CU = 1.72e-8; // Ω·m at 20 °C
const ALPHA_CU = 0.00393; // per °C

/**
 * PCB trace width from the IPC-2221 curve fit, I = k·ΔT^0.44·A^0.725 (A in
 * mil², k = 0.048 outer / 0.024 inner). IPC-2152 replaced it with charts that
 * have no closed form; for outer layers IPC-2221 is the usual first estimate.
 * Also gives resistance, voltage drop and power for `lengthMm`.
 */
export function traceWidth(current: number, riseC: number, oz: number, outer: boolean, lengthMm = 0, ambientC = 25): { widthMm: number; widthMil: number; areaMil2: number; r: number; drop: number; p: number } | null {
  if (!(current > 0 && riseC > 0 && oz > 0)) return null;
  const k = outer ? 0.048 : 0.024;
  const areaMil2 = Math.pow(current / (k * Math.pow(riseC, 0.44)), 1 / 0.725);
  const thickMil = (oz * OZ_UM) / 25.4;
  const widthMil = areaMil2 / thickMil;
  const widthMm = widthMil * 0.0254;
  const areaM2 = (widthMm / 1000) * ((oz * OZ_UM) / 1e6);
  const rho = RHO_CU * (1 + ALPHA_CU * (ambientC + riseC - 20));
  const r = lengthMm > 0 ? (rho * (lengthMm / 1000)) / areaM2 : 0;
  return { widthMm, widthMil, areaMil2, r, drop: r * current, p: r * current * current };
}

// ---------------------------------------------------------------- antenna

const C = 299_792_458;

/** Wavelength and wire lengths for `hz`; `vf` is the velocity factor (≈0.95 for bare wire, 0.66 for solid-PE coax). */
export function antenna(hz: number, vf = 0.95): { lambda: number; half: number; quarter: number; fiveEighths: number } | null {
  if (!(hz > 0 && vf > 0 && vf <= 1)) return null;
  const lambda = C / hz;
  return { lambda, half: (lambda / 2) * vf, quarter: (lambda / 4) * vf, fiveEighths: ((lambda * 5) / 8) * vf };
}

// ------------------------------------------------------------- RC filter

export function rcFilter(r: number, c: number): { fc: number; tau: number } | null {
  return r > 0 && c > 0 ? { fc: 1 / (2 * Math.PI * r * c), tau: r * c } : null;
}
