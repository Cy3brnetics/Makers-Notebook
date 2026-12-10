// Per-container CPU/memory history for sparklines.

interface Sample {
  id: string;
  cpu_percent: number;
  mem_used: number;
  mem_limit: number;
}

export class SeriesStore {
  private cpuS = new Map<string, number[]>();
  private memS = new Map<string, number[]>();
  constructor(public cap = 60) {}
  push(samples: Sample[]): void {
    for (const s of samples) {
      for (const [m, v] of [
        [this.cpuS, s.cpu_percent],
        [this.memS, s.mem_used],
      ] as const) {
        const a = m.get(s.id) ?? [];
        a.push(v);
        if (a.length > this.cap) a.splice(0, a.length - this.cap);
        m.set(s.id, a);
      }
    }
  }
  cpu(id: string): number[] {
    return this.cpuS.get(id) ?? [];
  }
  mem(id: string): number[] {
    return this.memS.get(id) ?? [];
  }
}

/** SVG polyline points scaled to the max (newest on the right). */
export function sparkPoints(values: number[], w: number, h: number): string {
  if (!values.length) return "";
  const max = Math.max(...values, 0) || 1;
  const y = (v: number) => +(h - (v / max) * h).toFixed(1);
  if (values.length === 1) return `0,${h / 2} ${w},${h / 2}`;
  const step = w / (values.length - 1);
  return values.map((v, i) => `${+(i * step).toFixed(1)},${y(v)}`).join(" ");
}
