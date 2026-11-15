// Plotter data model: fixed-size ring buffers per series. Rendering is in
// components/Plotter.svelte.

import type { PlotValue } from "./api";

export class Ring {
  private buf: Float64Array;
  private start = 0;
  length = 0;

  constructor(readonly capacity: number) {
    this.buf = new Float64Array(capacity);
  }

  push(v: number): void {
    const i = (this.start + this.length) % this.capacity;
    this.buf[i] = v;
    if (this.length < this.capacity) this.length++;
    else this.start = (this.start + 1) % this.capacity;
  }

  at(i: number): number {
    return this.buf[(this.start + i) % this.capacity];
  }

  toArray(): number[] {
    return Array.from({ length: this.length }, (_, i) => this.at(i));
  }

  clear(): void {
    this.start = 0;
    this.length = 0;
  }
}

export interface Series {
  name: string;
  data: Ring;
}

export class PlotModel {
  series: Series[] = [];
  /** Total samples pushed; used as the x axis. */
  samples = 0;

  constructor(readonly capacity = 500, readonly maxSeries = 8) {}

  /** Add one sample row. Unlabeled values map to series by position. */
  push(values: PlotValue[]): void {
    if (values.length === 0) return;
    values.forEach((v, i) => {
      const name = v.label ?? `value${i + 1}`;
      let s = this.series.find((x) => x.name === name);
      if (!s) {
        if (this.series.length >= this.maxSeries) return;
        s = { name, data: new Ring(this.capacity) };
        // Back-fill so every series stays aligned on x.
        for (let k = 0; k < Math.min(this.samples, this.capacity); k++) s.data.push(Number.NaN);
        this.series.push(s);
      }
    });
    for (const s of this.series) {
      const idx = values.findIndex((v, i) => (v.label ?? `value${i + 1}`) === s.name);
      s.data.push(idx >= 0 ? values[idx].value : Number.NaN);
    }
    this.samples++;
  }

  /** Min/max over visible data, padded 5%; a flat line gets ±1. */
  range(): [number, number] {
    let lo = Infinity;
    let hi = -Infinity;
    for (const s of this.series)
      for (let i = 0; i < s.data.length; i++) {
        const v = s.data.at(i);
        if (Number.isFinite(v)) {
          if (v < lo) lo = v;
          if (v > hi) hi = v;
        }
      }
    if (!Number.isFinite(lo)) return [0, 1];
    if (lo === hi) return [lo - 1, hi + 1];
    const pad = (hi - lo) * 0.05;
    return [lo - pad, hi + pad];
  }

  clear(): void {
    this.series = [];
    this.samples = 0;
  }
}

/** "Nice" tick step for an axis span (1, 2 or 5 × 10^n). */
export function niceStep(span: number, target = 5): number {
  if (!(span > 0)) return 1;
  const raw = span / target;
  const mag = 10 ** Math.floor(Math.log10(raw));
  const norm = raw / mag;
  return (norm < 1.5 ? 1 : norm < 3 ? 2 : norm < 7 ? 5 : 10) * mag;
}
