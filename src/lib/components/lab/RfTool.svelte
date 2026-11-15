<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { fmt } from "../../calc";
  import { errorText, toast } from "../../state.svelte";
  import XYChart from "../XYChart.svelte";

  // RF bench: NanoVNA sweeps (Smith chart, VSWR, return loss, S21, TDR,
  // L-network matching) and TinySA spectrum sweeps. Touchstone in and out.
  interface Pt { freq: number; r: number; x: number; vswr: number; rl_db: number; s21_db: number | null; l: number | null; c: number | null }
  interface View { z0: number; points: Pt[]; gamma: [number, number][]; resonance: { freq: number; vswr: number; rl_db: number; bw_vswr2: number | null } | null; tdr: [number, number][]; two_port: boolean }
  interface MatchSet { freq: number; z: [number, number]; matches: { topology: string; parts: [string, number][] }[] }

  let port = $state("");
  let version = $state<string | null>(null);
  let busy = $state(false);
  let mode = $state<"vna" | "sa">("vna");
  let startM = $state("1"), stopM = $state("30"), points = $state("201"), seg = $state("101"), vf = $state("0.66");
  let twoPort = $state(false);
  let file = $state("");
  let v = $state<View | null>(null);
  let marker = $state(0);
  let match = $state<MatchSet | null>(null);
  let spec = $state<{ freq: number[]; level: number[]; peaks: [number, number][] } | null>(null);
  let smith: HTMLCanvasElement | undefined = $state();
  let ver = $state(0);

  async function guard(f: () => Promise<unknown>): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 7000);
    } finally {
      busy = false;
    }
  }

  onMount(() => () => void invoke("rf_close"));

  const connect = () => guard(async () => (version = await invoke<string>("rf_open", { port: port.trim() })));
  const disconnect = () => guard(async () => ((await invoke("rf_close")), (version = null)));

  function shown(nv: View): void {
    v = nv;
    match = null;
    marker = nv.resonance ? Math.max(0, nv.points.findIndex((p) => p.freq === nv.resonance!.freq)) : 0;
    ver++;
    requestAnimationFrame(drawSmith);
  }

  const sweep = () => guard(async () => shown(await invoke<View>("rf_sweep", { start: Number(startM) * 1e6, stop: Number(stopM) * 1e6, points: Number(points), twoPort, vf: Number(vf), maxPoints: Number(seg) })));
  const load = () => guard(async () => shown(await invoke<View>("rf_load", { path: file.trim(), vf: Number(vf) })));
  const save = () => guard(async () => toast(`Saved ${await invoke<string>("rf_save", { path: "" })}`, "ok"));
  const doMatch = () => guard(async () => (match = await invoke<MatchSet>("rf_match", { freq: v!.points[marker].freq })));
  const scanSa = () => guard(async () => ((spec = await invoke("rf_spectrum", { start: Number(startM) * 1e6, stop: Number(stopM) * 1e6, points: Number(points) })), ver++));

  function drawSmith(): void {
    if (!smith) return;
    const ctx = smith.getContext("2d");
    if (!ctx) return;
    const dpr = window.devicePixelRatio || 1;
    const size = smith.clientWidth;
    smith.width = smith.height = Math.round(size * dpr);
    smith.style.height = `${size}px`;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = "#0a0a0c";
    ctx.fillRect(0, 0, size, size);
    const R = size / 2 - 8, cx = size / 2, cy = size / 2;
    const X = (gr: number) => cx + gr * R, Y = (gi: number) => cy - gi * R;
    ctx.save();
    ctx.beginPath();
    ctx.arc(cx, cy, R, 0, 2 * Math.PI);
    ctx.clip();
    ctx.strokeStyle = "#27272a";
    ctx.lineWidth = 1;
    // Constant-resistance circles: centre r/(1+r), radius 1/(1+r).
    for (const r of [0, 0.2, 0.5, 1, 2, 5]) {
      ctx.beginPath();
      ctx.arc(X(r / (1 + r)), cy, R / (1 + r), 0, 2 * Math.PI);
      ctx.stroke();
    }
    // Constant-reactance arcs: centre (1, 1/x), radius 1/|x|.
    for (const x of [0.2, 0.5, 1, 2, 5, -0.2, -0.5, -1, -2, -5]) {
      ctx.beginPath();
      ctx.arc(X(1), Y(1 / x), R / Math.abs(x), 0, 2 * Math.PI);
      ctx.stroke();
    }
    ctx.beginPath();
    ctx.moveTo(cx - R, cy);
    ctx.lineTo(cx + R, cy);
    ctx.stroke();
    ctx.restore();
    ctx.strokeStyle = "#52525b";
    ctx.beginPath();
    ctx.arc(cx, cy, R, 0, 2 * Math.PI);
    ctx.stroke();
    // VSWR 2 circle.
    ctx.setLineDash([3, 3]);
    ctx.strokeStyle = "#3f6212";
    ctx.beginPath();
    ctx.arc(cx, cy, R / 3, 0, 2 * Math.PI);
    ctx.stroke();
    ctx.setLineDash([]);
    if (!v) return;
    ctx.strokeStyle = "#facc15";
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    v.gamma.forEach(([gr, gi], i) => (i ? ctx.lineTo(X(gr), Y(gi)) : ctx.moveTo(X(gr), Y(gi))));
    ctx.stroke();
    const m = v.gamma[marker];
    if (m) {
      ctx.fillStyle = "#22d3ee";
      ctx.beginPath();
      ctx.arc(X(m[0]), Y(m[1]), 4, 0, 2 * Math.PI);
      ctx.fill();
    }
  }

  $effect(() => {
    void marker;
    requestAnimationFrame(drawSmith);
  });

  const mp = $derived(v?.points[marker] ?? null);
  const mhz = (f: number) => `${+(f / 1e6).toFixed(4)} MHz`;
  const vswrSeries = $derived(v ? [
    { name: "VSWR", color: "#facc15", points: v.points.map((p) => [p.freq / 1e6, Math.min(p.vswr, 20)] as [number, number]) },
    { name: "return loss", color: "#22d3ee", unit: "dB", right: true, points: v.points.map((p) => [p.freq / 1e6, p.rl_db] as [number, number]) },
  ] : []);
  const s21Series = $derived(v?.two_port ? [{ name: "S21", color: "#a3e635", unit: "dB", points: v.points.map((p) => [p.freq / 1e6, p.s21_db ?? 0] as [number, number]) }] : []);
  const tdrSeries = $derived(v ? [{ name: "TDR", color: "#f472b6", points: v.tdr }] : []);
  const harmonics = $derived(spec && spec.peaks.length ? spec.peaks.slice(1).map(([f, l]) => ({ f, l, n: f / spec!.peaks[0][0], dbc: l - spec!.peaks[0][1] })) : []);
</script>

<div class="rf">
  <div class="row">
    {#if !version}
      <input class="mid mono" placeholder="/dev/ttyACM0 · COM4" bind:value={port} aria-label="VNA port" />
      <button class="primary" onclick={connect} disabled={busy || !port.trim()}>Connect</button>
    {:else}
      <span class="dot"></span><span class="small">firmware {version}</span>
      <button class="ghost" onclick={disconnect}>Disconnect</button>
    {/if}
    <span class="spacer"></span>
    <button class="ghost" class:on={mode === "vna"} onclick={() => (mode = "vna")}>VNA</button>
    <button class="ghost" class:on={mode === "sa"} onclick={() => (mode = "sa")}>Spectrum (TinySA)</button>
  </div>
  <div class="row">
    <label class="small">start MHz <input class="num" bind:value={startM} aria-label="Start MHz" /></label>
    <label class="small">stop MHz <input class="num" bind:value={stopM} aria-label="Stop MHz" /></label>
    <label class="small">points <input class="num" bind:value={points} aria-label="Points" /></label>
    {#if mode === "vna"}
      <label class="small" title="Points per scan the firmware accepts (101 on NanoVNA-H)">per scan <input class="num" bind:value={seg} /></label>
      <label class="small"><input type="checkbox" bind:checked={twoPort} /> S21</label>
      <label class="small" title="Cable velocity factor for TDR">VF <input class="num" bind:value={vf} /></label>
      <button class="primary" onclick={sweep} disabled={busy || !version}>{busy ? "Sweeping…" : "Sweep"}</button>
    {:else}
      <button class="primary" onclick={scanSa} disabled={busy || !version}>Scan</button>
    {/if}
  </div>
  {#if mode === "vna"}
    <div class="row">
      <input class="mid mono" placeholder="antenna.s1p (project path)" bind:value={file} aria-label="Touchstone path" />
      <button onclick={load} disabled={busy || !file.trim()}>Open file</button>
      {#if v}<button class="ghost" onclick={save}>Save Touchstone</button>{/if}
    </div>
    {#if v}
      {#if v.resonance}<p class="small res">Resonance {mhz(v.resonance.freq)} · VSWR {v.resonance.vswr.toFixed(2)} · RL {v.resonance.rl_db.toFixed(1)} dB{v.resonance.bw_vswr2 ? ` · 2:1 bandwidth ${fmt(v.resonance.bw_vswr2, "Hz")}` : ""}</p>{/if}
      <div class="grid">
        <canvas bind:this={smith} class="smith"></canvas>
        <div>
          <label class="small">marker <input type="range" min="0" max={v.points.length - 1} bind:value={marker} aria-label="Marker" /></label>
          {#if mp}
            <table class="small mono marker">
              <tbody>
                <tr><td>f</td><td>{mhz(mp.freq)}</td></tr>
                <tr><td>Z</td><td>{mp.r.toFixed(2)} {mp.x >= 0 ? "+" : "−"} j{Math.abs(mp.x).toFixed(2)} Ω</td></tr>
                <tr><td>VSWR</td><td>{mp.vswr.toFixed(3)}</td></tr>
                <tr><td>RL</td><td>{mp.rl_db.toFixed(2)} dB</td></tr>
                {#if mp.l}<tr><td>series L</td><td>{fmt(mp.l, "H")}</td></tr>{/if}
                {#if mp.c}<tr><td>series C</td><td>{fmt(mp.c, "F")}</td></tr>{/if}
                {#if mp.s21_db != null}<tr><td>S21</td><td>{mp.s21_db.toFixed(2)} dB</td></tr>{/if}
              </tbody>
            </table>
            <button onclick={doMatch} disabled={busy}>Match to {v.z0} Ω here</button>
          {/if}
          {#if match}
            <div class="small matches">
              {#each match.matches as m, i (i)}
                <div class="m">{i + 1}. {m.topology}: {m.parts.map(([k, val]) => `${k} ${fmt(val, k.endsWith("L") ? "H" : "F", 3)}`).join(", ")}</div>
              {:else}
                <div>{Math.hypot(match.z[0] - v.z0, match.z[1]) < v.z0 * 0.02 ? `Already matched (${match.z[0].toFixed(1)} Ω): no network needed.` : "No lossless L-network for this load."}</div>
              {/each}
            </div>
          {/if}
        </div>
      </div>
      <XYChart series={vswrSeries} xLabel="MHz" height={150} version={ver} />
      {#if v.two_port}<XYChart series={s21Series} xLabel="MHz" height={120} version={ver} />{/if}
      <p class="small faint">TDR (distance at VF {vf}; resolution improves with a wider sweep):</p>
      <XYChart series={tdrSeries} xLabel="m" height={110} version={ver} />
    {/if}
  {:else if spec}
    <XYChart series={[{ name: "level", color: "#22d3ee", unit: "dBm", points: spec.freq.map((f, i) => [f / 1e6, spec!.level[i]] as [number, number]) }]} xLabel="MHz" height={200} version={ver} />
    <table class="small mono">
      <thead><tr><th>peak</th><th>level</th><th>× fundamental</th><th>dBc</th></tr></thead>
      <tbody>
        {#if spec.peaks[0]}<tr><td>{mhz(spec.peaks[0][0])}</td><td>{spec.peaks[0][1].toFixed(1)} dBm</td><td>1</td><td>0</td></tr>{/if}
        {#each harmonics as h (h.f)}<tr class:harm={Math.abs(h.n - Math.round(h.n)) < 0.02 && Math.round(h.n) > 1}><td>{mhz(h.f)}</td><td>{h.l.toFixed(1)} dBm</td><td>{h.n.toFixed(2)}</td><td>{h.dbc.toFixed(1)}</td></tr>{/each}
      </tbody>
    </table>
  {/if}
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
    width: 60px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .on {
    color: var(--amber);
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--green);
  }
  .res {
    color: var(--green);
  }
  .grid {
    display: grid;
    grid-template-columns: minmax(200px, 320px) 1fr;
    gap: 10px;
    margin: 6px 0;
  }
  .smith {
    width: 100%;
    border: 1px solid var(--border);
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  table {
    border-collapse: collapse;
    margin: 4px 0;
  }
  td,
  th {
    padding: 1px 8px 1px 0;
    text-align: left;
  }
  .matches .m {
    margin: 2px 0;
  }
  .harm {
    color: var(--amber);
  }
</style>
