<script lang="ts">
  import { niceStep } from "../plot";

  // Small canvas line chart for lab tools: several series of [x, y] points,
  // each on the left or right axis. Redraws when the data changes.
  export interface XYSeries { name: string; color: string; points: [number, number][]; right?: boolean; unit?: string }
  let { series, xLabel = "", height = 200, version = 0 }: { series: XYSeries[]; xLabel?: string; height?: number; version?: number } = $props();
  let canvas: HTMLCanvasElement | undefined = $state();

  function range(vals: number[]): [number, number] {
    if (!vals.length) return [0, 1];
    let lo = Math.min(...vals), hi = Math.max(...vals);
    if (lo === hi) [lo, hi] = [lo - (Math.abs(lo) || 1) * 0.1, hi + (Math.abs(hi) || 1) * 0.1];
    const pad = (hi - lo) * 0.05;
    return [lo - pad, hi + pad];
  }

  function draw(): void {
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const dpr = window.devicePixelRatio || 1;
    const w = canvas.clientWidth, h = canvas.clientHeight;
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = "#0a0a0c";
    ctx.fillRect(0, 0, w, h);
    const all = series.flatMap((s) => s.points);
    if (!all.length) {
      ctx.fillStyle = "#52525b";
      ctx.font = "12px Inter, sans-serif";
      ctx.fillText("No data yet.", 12, 20);
      return;
    }
    const hasRight = series.some((s) => s.right && s.points.length);
    const pad = { l: 52, r: hasRight ? 52 : 10, t: 10, b: 22 };
    const pw = w - pad.l - pad.r, ph = h - pad.t - pad.b;
    const [x0, x1] = range(all.map((p) => p[0]));
    const [l0, l1] = range(series.filter((s) => !s.right).flatMap((s) => s.points.map((p) => p[1])));
    const [r0, r1] = range(series.filter((s) => s.right).flatMap((s) => s.points.map((p) => p[1])));
    const X = (v: number) => pad.l + ((v - x0) / (x1 - x0)) * pw;
    const Y = (v: number, right?: boolean) => (right ? pad.t + ph - ((v - r0) / (r1 - r0)) * ph : pad.t + ph - ((v - l0) / (l1 - l0)) * ph);
    ctx.font = "10px JetBrains Mono, monospace";
    ctx.lineWidth = 1;
    const fmt = (v: number) => String(+v.toPrecision(4));
    let st = niceStep(l1 - l0);
    for (let v = Math.ceil(l0 / st) * st; v <= l1; v += st) {
      ctx.strokeStyle = "#27272a";
      ctx.beginPath();
      ctx.moveTo(pad.l, Y(v));
      ctx.lineTo(w - pad.r, Y(v));
      ctx.stroke();
      ctx.fillStyle = series.find((s) => !s.right)?.color ?? "#71717a";
      ctx.fillText(fmt(v), 4, Y(v) + 3);
    }
    if (hasRight) {
      st = niceStep(r1 - r0);
      ctx.fillStyle = series.find((s) => s.right)?.color ?? "#71717a";
      for (let v = Math.ceil(r0 / st) * st; v <= r1; v += st) ctx.fillText(fmt(v), w - pad.r + 4, Y(v, true) + 3);
    }
    ctx.fillStyle = "#71717a";
    st = niceStep(x1 - x0);
    for (let v = Math.ceil(x0 / st) * st; v <= x1; v += st) ctx.fillText(fmt(v), X(v) - 8, h - 8);
    if (xLabel) ctx.fillText(xLabel, w - pad.r - ctx.measureText(xLabel).width, h - 8 - 10);
    for (const s of series) {
      if (!s.points.length) continue;
      ctx.strokeStyle = s.color;
      ctx.fillStyle = s.color;
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      s.points.forEach(([x, y], i) => (i ? ctx.lineTo(X(x), Y(y, s.right)) : ctx.moveTo(X(x), Y(y, s.right))));
      ctx.stroke();
      if (s.points.length < 60) for (const [x, y] of s.points) ctx.fillRect(X(x) - 1.5, Y(y, s.right) - 1.5, 3, 3);
    }
  }

  $effect(() => {
    void version;
    void series;
    requestAnimationFrame(draw);
  });
</script>

<div class="xy">
  <canvas bind:this={canvas} style:height="{height}px"></canvas>
  <div class="legend">
    {#each series as s (s.name)}<span><i style:background={s.color}></i>{s.name}{s.unit ? ` (${s.unit})` : ""}{s.right ? " →" : ""}</span>{/each}
  </div>
</div>

<style>
  .xy {
    position: relative;
  }
  canvas {
    width: 100%;
    display: block;
    border: 1px solid var(--border);
  }
  .legend {
    display: flex;
    gap: 10px;
    font-size: 11px;
    color: var(--fg-dim);
    margin-top: 2px;
  }
  .legend i {
    display: inline-block;
    width: 8px;
    height: 8px;
    border-radius: 2px;
    margin-right: 4px;
  }
</style>
