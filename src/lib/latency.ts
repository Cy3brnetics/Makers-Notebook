// Latency telemetry for the AI sparklines (§3.15.1): first-token time and
// tokens per second of recent chat replies and ghost-text suggestions,
// kept per user in localStorage (numbers only, no prompts or text).

export interface Sample {
  ts: number;
  kind: "chat" | "ghost";
  model: string;
  ttft: number | null;
  tps: number | null;
}

const KEY = "mn.ai.latency.v1";
const MAX = 60;

export function samples(kind?: Sample["kind"]): Sample[] {
  try {
    const all = JSON.parse(localStorage.getItem(KEY) ?? "[]") as Sample[];
    return kind ? all.filter((s) => s.kind === kind) : all;
  } catch {
    return [];
  }
}

export function record(s: Omit<Sample, "ts">): void {
  if (s.ttft == null && s.tps == null) return;
  const all = [...samples(), { ...s, ts: Date.now() }].slice(-MAX);
  localStorage.setItem(KEY, JSON.stringify(all));
  window.dispatchEvent(new CustomEvent("mn:ai-latency"));
}

/** SVG polyline points for `values` in a w x h box (newest on the right); nulls are skipped. */
export function sparkPoints(values: (number | null)[], w: number, h: number): string {
  const v = values.filter((x): x is number => x != null && Number.isFinite(x));
  if (v.length < 2) return "";
  const lo = Math.min(...v);
  const hi = Math.max(...v);
  const span = hi - lo || 1;
  return v.map((x, i) => `${((i / (v.length - 1)) * w).toFixed(1)},${(h - 1 - ((x - lo) / span) * (h - 2)).toFixed(1)}`).join(" ");
}

export function median(values: (number | null)[]): number | null {
  const v = values.filter((x): x is number => x != null).sort((a, b) => a - b);
  return v.length ? v[Math.floor(v.length / 2)] : null;
}
