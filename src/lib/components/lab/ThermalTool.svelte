<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { api } from "../../api";
  import { errorText, toast } from "../../state.svelte";
  import { fmtT, lut, PALETTE_NAMES, profile, roiStats, type Rect, type Unit } from "../../thermal";
  import XYChart from "../XYChart.svelte";

  // Thermal camera: live frames from a serial sensor (MLX90640 and friends)
  // or the demo source, false colour, hot/cold/centre spots, ROI boxes,
  // a line profile, an alarm watchdog and snapshots.
  interface Stats { min: number; max: number; mean: number; min_at: [number, number]; max_at: [number, number] }
  interface Fr { w: number; h: number; t: number[]; stats: Stats }

  let port = $state("");
  let baud = $state(115200);
  let live = $state(false);
  let frame = $state<Fr | null>(null);
  let palette = $state("ironbow");
  let unit = $state<Unit>("C");
  let lock = $state(false);
  let lo = $state(20), hi = $state(60);
  let rois = $state<Rect[]>([]);
  let line = $state<[number, number, number, number] | null>(null);
  let draft = $state<{ kind: "roi" | "line"; x0: number; y0: number; x1: number; y1: number } | null>(null);
  let alarmOn = $state(false);
  let threshold = $state(60);
  let stopRuns = $state(true);
  let alarmed = $state<{ max: number; threshold: number; stopped: number } | null>(null);
  let csvPath = $state("");
  let canvas: HTMLCanvasElement | undefined = $state();
  let ver = $state(0);
  const SCALE = 16;

  onMount(() => {
    const us = [
      listen<Fr>("thermal://frame", (e) => {
        frame = e.payload;
        ver++;
        draw();
      }),
      listen<{ max: number; threshold: number; stopped: number }>("thermal://alarm", (e) => {
        alarmed = e.payload;
        beep();
        toast(`Thermal alarm: ${fmtT(e.payload.max, unit)} ≥ ${fmtT(e.payload.threshold, unit)}${e.payload.stopped ? ` · stopped ${e.payload.stopped} instrument run(s)` : ""}`, "error", 8000);
      }),
      listen<{ error: string }>("thermal://closed", (e) => ((live = false), toast(e.payload.error, "error"))),
    ];
    return () => {
      us.forEach((u) => u.then((f) => f()));
      void invoke("thermal_close");
    };
  });

  function beep(): void {
    try {
      const ctx = new AudioContext();
      const o = ctx.createOscillator();
      o.frequency.value = 880;
      o.connect(ctx.destination);
      o.start();
      o.stop(ctx.currentTime + 0.4);
    } catch {
      // no audio
    }
  }

  async function guard(f: () => Promise<unknown>): Promise<void> {
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }

  const open = () => guard(async () => ((await invoke("thermal_open", { port: port.trim(), baud, width: null, height: null })), (live = true)));
  const demo = () => guard(async () => ((await invoke("thermal_demo")), (live = true)));
  const stop = () => guard(async () => ((await invoke("thermal_close")), (live = false)));
  const load = () => guard(async () => ((frame = await invoke<Fr>("thermal_load", { path: csvPath.trim() })), ver++, draw()));
  const setAlarm = () => invoke("thermal_alarm", { threshold: alarmOn ? Number(threshold) : null, stopRuns });

  function draw(): void {
    if (!canvas || !frame) return;
    const { w, h, t, stats } = frame;
    const [a, b] = lock ? [lo, hi] : [stats.min, Math.max(stats.max, stats.min + 0.5)];
    const L = lut(palette);
    const small = new OffscreenCanvas(w, h);
    const sctx = small.getContext("2d")!;
    const img = sctx.createImageData(w, h);
    for (let i = 0; i < w * h; i++) {
      const k = Math.max(0, Math.min(255, Math.round(((t[i] - a) / (b - a)) * 255)));
      img.data[i * 4] = L[k * 3];
      img.data[i * 4 + 1] = L[k * 3 + 1];
      img.data[i * 4 + 2] = L[k * 3 + 2];
      img.data[i * 4 + 3] = 255;
    }
    sctx.putImageData(img, 0, 0);
    canvas.width = w * SCALE;
    canvas.height = h * SCALE;
    const ctx = canvas.getContext("2d")!;
    ctx.imageSmoothingEnabled = true;
    ctx.drawImage(small, 0, 0, w * SCALE, h * SCALE);
    const px = (x: number) => (x + 0.5) * SCALE;
    const cross = (x: number, y: number, col: string, label: string) => {
      ctx.strokeStyle = col;
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(px(x) - 10, px(y));
      ctx.lineTo(px(x) + 10, px(y));
      ctx.moveTo(px(x), px(y) - 10);
      ctx.lineTo(px(x), px(y) + 10);
      ctx.stroke();
      ctx.font = "bold 13px Inter, sans-serif";
      ctx.fillStyle = "#000a";
      ctx.fillText(label, px(x) + 9, px(y) - 7);
      ctx.fillStyle = col;
      ctx.fillText(label, px(x) + 8, px(y) - 8);
    };
    const cx = Math.floor(w / 2), cy = Math.floor(h / 2);
    cross(cx, cy, "#ffffff", fmtT(t[cy * w + cx], unit));
    cross(stats.max_at[0], stats.max_at[1], "#ff3030", fmtT(stats.max, unit));
    cross(stats.min_at[0], stats.min_at[1], "#40a0ff", fmtT(stats.min, unit));
    ctx.lineWidth = 1.5;
    rois.forEach((r, i) => {
      const s = roiStats(t, w, h, r);
      ctx.strokeStyle = "#00ff9c";
      ctx.strokeRect(Math.min(r.x0, r.x1) * SCALE, Math.min(r.y0, r.y1) * SCALE, (Math.abs(r.x1 - r.x0) + 1) * SCALE, (Math.abs(r.y1 - r.y0) + 1) * SCALE);
      if (s) {
        ctx.fillStyle = "#00ff9c";
        ctx.font = "12px JetBrains Mono, monospace";
        ctx.fillText(`R${i + 1} ${fmtT(s.max, unit)}`, Math.min(r.x0, r.x1) * SCALE + 3, Math.min(r.y0, r.y1) * SCALE + 13);
      }
    });
    const ln = line ?? (draft?.kind === "line" ? [draft.x0, draft.y0, draft.x1, draft.y1] : null);
    if (ln) {
      ctx.strokeStyle = "#ffe14d";
      ctx.beginPath();
      ctx.moveTo(px(ln[0]), px(ln[1]));
      ctx.lineTo(px(ln[2]), px(ln[3]));
      ctx.stroke();
    }
    if (draft?.kind === "roi") {
      ctx.setLineDash([4, 3]);
      ctx.strokeStyle = "#00ff9c";
      ctx.strokeRect(Math.min(draft.x0, draft.x1) * SCALE, Math.min(draft.y0, draft.y1) * SCALE, (Math.abs(draft.x1 - draft.x0) + 1) * SCALE, (Math.abs(draft.y1 - draft.y0) + 1) * SCALE);
      ctx.setLineDash([]);
    }
  }

  $effect(() => {
    void palette;
    void unit;
    void lock;
    void lo;
    void hi;
    void rois.length;
    draw();
  });

  function cell(e: PointerEvent): [number, number] {
    const r = canvas!.getBoundingClientRect();
    return [Math.floor(((e.clientX - r.left) / r.width) * (frame?.w ?? 1)), Math.floor(((e.clientY - r.top) / r.height) * (frame?.h ?? 1))];
  }
  function down(e: PointerEvent): void {
    if (!frame) return;
    const [x, y] = cell(e);
    draft = { kind: e.shiftKey ? "line" : "roi", x0: x, y0: y, x1: x, y1: y };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent): void {
    if (!draft) return;
    [draft.x1, draft.y1] = cell(e);
    draw();
  }
  function up(): void {
    if (!draft) return;
    if (draft.kind === "line") line = [draft.x0, draft.y0, draft.x1, draft.y1];
    else if (draft.x0 !== draft.x1 || draft.y0 !== draft.y1) rois = [...rois, { x0: draft.x0, y0: draft.y0, x1: draft.x1, y1: draft.y1 }].slice(-6);
    draft = null;
    draw();
  }

  const snapshot = () =>
    guard(async () => {
      if (!canvas || !frame) return;
      const stamp = new Date().toISOString().replace(/[-:]/g, "").slice(0, 15);
      const png = canvas.toDataURL("image/png").split(",")[1];
      await api.writeBytes(`thermal/snap-${stamp}.png`, png);
      const rows: string[] = [];
      for (let y = 0; y < frame.h; y++) rows.push(frame.t.slice(y * frame.w, (y + 1) * frame.w).map((v) => v.toFixed(2)).join(","));
      await api.writeFile(`thermal/snap-${stamp}.csv`, rows.join("\n") + "\n", "utf-8", "lf");
      toast(`Saved thermal/snap-${stamp}.png and .csv`, "ok");
    });

  const roiRows = $derived(frame ? rois.map((r) => roiStats(frame!.t, frame!.w, frame!.h, r)) : []);
  const prof = $derived(frame && line ? profile(frame.t, frame.w, frame.h, ...line) : null);
</script>

<div class="thermal">
  <div class="row">
    {#if !live}
      <input class="mid mono" placeholder="/dev/ttyACM1 (sensor printing frames)" bind:value={port} aria-label="Sensor port" />
      <label class="small">baud <input class="num" type="number" bind:value={baud} /></label>
      <button class="primary" onclick={open} disabled={!port.trim()}>Open</button>
      <button class="ghost" onclick={demo}>Demo sensor</button>
      <input class="mid mono" placeholder="frame.csv" bind:value={csvPath} aria-label="Frame CSV" />
      <button class="ghost" onclick={load} disabled={!csvPath.trim()}>Load frame</button>
    {:else}
      <span class="dot"></span><span class="small">live</span>
      <button onclick={stop}>Stop</button>
    {/if}
    <span class="spacer"></span>
    <select bind:value={palette} aria-label="Palette">{#each PALETTE_NAMES as p (p)}<option value={p}>{p}</option>{/each}</select>
    <select bind:value={unit} aria-label="Unit"><option value="C">°C</option><option value="F">°F</option><option value="K">K</option></select>
    <label class="small"><input type="checkbox" bind:checked={lock} /> lock scale</label>
    {#if lock}<input class="tiny" type="number" bind:value={lo} /><span class="small">–</span><input class="tiny" type="number" bind:value={hi} />{/if}
  </div>

  {#if alarmed}<div class="alarm small">ALARM {fmtT(alarmed.max, unit)} ≥ {fmtT(alarmed.threshold, unit)}{alarmed.stopped ? ` · ${alarmed.stopped} instrument run(s) stopped` : ""} <button class="ghost tiny" onclick={() => (alarmed = null)}>dismiss</button></div>{/if}

  {#if frame}
    <div class="view">
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <canvas bind:this={canvas} class="img" onpointerdown={down} onpointermove={move} onpointerup={up}></canvas>
      <div class="side small">
        <div class="mono" data-max={frame.stats.max}>max <b class="hot">{fmtT(frame.stats.max, unit)}</b></div>
        <div class="mono">min <b class="cold">{fmtT(frame.stats.min, unit)}</b></div>
        <div class="mono">mean {fmtT(frame.stats.mean, unit)}</div>
        <div class="faint">{frame.w}×{frame.h}</div>
        <p class="faint">Drag: box (min/mean/max). Shift+drag: line profile.</p>
        {#each roiRows as s, i (i)}{#if s}<div class="mono">R{i + 1} {fmtT(s.min, unit)} / {fmtT(s.mean, unit)} / {fmtT(s.max, unit)}</div>{/if}{/each}
        {#if rois.length || line}<button class="ghost tiny" onclick={() => ((rois = []), (line = null))}>clear marks</button>{/if}
        <button onclick={snapshot}>Snapshot</button>
      </div>
    </div>
    {#if prof}<XYChart series={[{ name: "profile", color: "#ffe14d", unit: `°${unit}`, points: prof.map((v, i) => [i, Number(fmtT(v, unit).split(" ")[0])] as [number, number]) }]} xLabel="px" height={110} version={ver} />{/if}
  {:else}
    <p class="small faint">Connect a sensor that prints one frame per line (for example an MLX90640 on a microcontroller printing 768 comma-separated °C values), load a CSV frame, or try the demo sensor.</p>
  {/if}

  <section class="card">
    <h4>Watchdog</h4>
    <div class="row">
      <label class="small"><input type="checkbox" bind:checked={alarmOn} onchange={setAlarm} /> alarm at</label>
      <input class="tiny" type="number" bind:value={threshold} onchange={setAlarm} aria-label="Alarm threshold" /><span class="small">°C</span>
      <label class="small"><input type="checkbox" bind:checked={stopRuns} onchange={setAlarm} /> also stop running SCPI sweeps and battery runs</label>
    </div>
    <p class="small faint">An alarm beeps, logs to <span class="mono">logs/thermal-alarms.csv</span> and publishes <span class="mono">on_thermal_alarm</span>. Stopping a run uses its own Stop, which switches that output off; nothing else is switched.</p>
  </section>
</div>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .mid {
    width: 200px;
  }
  .num {
    width: 80px;
  }
  .tiny {
    width: 56px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--green);
  }
  .view {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 190px;
    gap: 8px;
  }
  .img {
    width: 100%;
    image-rendering: auto;
    border: 1px solid var(--border);
    cursor: crosshair;
    touch-action: none;
  }
  .hot {
    color: #ff5050;
  }
  .cold {
    color: #60b0ff;
  }
  .alarm {
    background: color-mix(in srgb, var(--red) 25%, transparent);
    border: 1px solid var(--red);
    padding: 4px 8px;
    border-radius: 4px;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px 10px;
    margin: 8px 0;
    background: var(--panel-2);
  }
  h4 {
    margin: 0 0 4px;
    font-size: 12px;
  }
  button.tiny {
    min-height: 0;
    padding: 0 4px;
  }
</style>
