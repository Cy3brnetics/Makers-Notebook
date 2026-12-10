<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { errorText, openFile, toast } from "../../state.svelte";

  // CNC / laser: GRBL machine control (status, jog, console, job streaming
  // with hold/resume/reset always available), SVG → laser G-code, Excellon
  // drilling, and height-map auto-levelling.
  interface Status { state: string; mpos: [number, number, number] | null; wpos: [number, number, number] | null; feed: number | null; spindle: number | null; buffer: [number, number] | null; pins: string }
  interface LayerCfg { power: number; speed: number; passes: number; enabled: boolean }

  let port = $state("");
  let baud = $state(115200);
  let connected = $state(false);
  let busy = $state(false);
  let st = $state<Status | null>(null);
  let log = $state<string[]>([]);
  let line = $state("");
  let step = $state(1);
  let jogFeed = $state(1000);
  let job = $state("");
  let progress = $state<{ sent: number; acked: number; total: number; running: boolean } | null>(null);
  let svgPath = $state("");
  let layers = $state<Record<string, LayerCfg>>({});
  let svgInfo = $state<{ width_mm: number; height_mm: number } | null>(null);
  let sMax = $state(1000);
  let drl = $state(""), dz = $state({ safe: 2, depth: 1.8, plunge: 60, rpm: 10000 });
  let grid = $state({ x0: 0, y0: 0, x1: 50, y1: 30, nx: 4, ny: 3 });
  let probe = $state({ safe: 2, depth: -3, feed: 50 });
  let probed = $state<number[] | null>(null);
  let levelSrc = $state("");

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

  const push = (s: string) => {
    log.push(s);
    if (log.length > 300) log.splice(0, log.length - 300);
  };

  onMount(() => {
    const us = [
      listen<Status>("cnc://status", (e) => (st = e.payload)),
      listen<{ kind: string; code?: number; text?: string; [k: string]: unknown }>("cnc://reply", (e) => {
        const r = e.payload;
        if (r.kind === "error") push(`error:${r.code} ${r.text}`);
        else if (r.kind === "alarm") {
          push(`ALARM:${r.code} ${r.text}`);
          toast(`Alarm ${r.code}: ${r.text}`, "error", 8000);
        } else if (r.kind === "probe") push(`probe ${JSON.stringify(r.pos)}`);
        else push(String((r as unknown as Record<string, unknown>)[r.kind] ?? JSON.stringify(r)));
      }),
      listen<{ sent: number; acked: number; total: number; running: boolean; stopped?: boolean }>("cnc://progress", (e) => {
        progress = e.payload;
        if (e.payload.stopped) toast("Job stopped (feed hold). Check the machine before resuming.", "error", 7000);
        else if (!e.payload.running && e.payload.total) toast("Job finished", "ok");
      }),
      listen<{ z: number[] }>("cnc://probed", (e) => {
        probed = e.payload.z;
        toast(`Probed ${probed.length} points (range ${(Math.max(...probed) - Math.min(...probed)).toFixed(3)} mm)`, "ok");
      }),
      listen<{ error: string }>("cnc://closed", (e) => {
        connected = false;
        toast(`Machine disconnected: ${e.payload.error}`, "error");
      }),
    ];
    return () => {
      us.forEach((u) => u.then((f) => f()));
      void invoke("cnc_disconnect");
    };
  });

  const connect = () => guard(async () => ((await invoke("cnc_connect", { port: port.trim(), baud })), (connected = true)));
  const rt = (cmd: string) => invoke("cnc_realtime", { cmd }).catch((e) => toast(errorText(e), "error"));
  const sendLine = (l: string, ask = true) =>
    guard(async () => {
      const q = /^\$[$#GINC]?$/.test(l.trim().toUpperCase());
      if (!q && ask && !confirm(`Send "${l}" to the machine? It may move.`)) return;
      push(`> ${l}`);
      await invoke("cnc_send", { line: l, confirmed: true });
    });
  const jog = (axis: string, dir: number) => invoke("cnc_jog", { axis, distance: dir * step, feed: jogFeed, confirmed: true }).catch((e) => toast(errorText(e), "error"));
  const zero = (axes: string) => sendLine(`G10 L20 P1 ${axes.split("").map((a) => `${a}0`).join(" ")}`, false);

  const run = () =>
    guard(async () => {
      if (!confirm(`Run ${job}?\n\nCheck the work holding, tool/laser and that the area is clear. Hold, Resume and Reset stay available while it runs.`)) return;
      const n = await invoke<number>("cnc_run", { path: job.trim(), confirmed: true });
      push(`streaming ${n} lines`);
    });

  const loadSvg = () =>
    guard(async () => {
      const r = await invoke<{ width_mm: number; height_mm: number; layers: Record<string, number> }>("svg_layers", { path: svgPath.trim() });
      svgInfo = r;
      layers = Object.fromEntries(Object.keys(r.layers).map((c, i) => [c, (Object.hasOwn(layers, c) ? layers[c] : undefined) ?? { power: i === 0 ? 800 : 300, speed: i === 0 ? 400 : 1500, passes: 1, enabled: true }]));
    });

  const makeLaser = () =>
    guard(async () => {
      const r = await invoke<{ path: string; cut_mm: number; travel_mm: number; est_seconds: number }>("cnc_laser", { path: svgPath.trim(), layers, sMax, travel: 3000 });
      job = r.path;
      toast(`${r.path}: ${r.cut_mm.toFixed(0)} mm cutting, about ${Math.ceil(r.est_seconds / 60)} min`, "ok", 6000);
    });

  const makeDrill = () =>
    guard(async () => {
      const r = await invoke<{ path: string; tools: number; holes: number }>("cnc_drill", { path: drl.trim(), safeZ: dz.safe, depth: dz.depth, plunge: dz.plunge, rpm: dz.rpm });
      job = r.path;
      toast(`${r.path}: ${r.holes} holes, ${r.tools} tools`, "ok");
    });

  const doProbe = () =>
    guard(async () => {
      if (!confirm(`Probe ${grid.nx * grid.ny} points over ${grid.x1 - grid.x0} × ${grid.y1 - grid.y0} mm?\n\nAttach the probe clip and zero Z near the surface first.`)) return;
      probed = null;
      await invoke("cnc_probe", { grid: { ...grid, z: [] }, ...probe, confirmed: true });
    });

  const applyLevel = () =>
    guard(async () => {
      const out = await invoke<string>("cnc_level", { path: levelSrc.trim(), grid: { ...grid, z: [] }, probed, seg: 2 });
      job = out;
      toast(`Levelled copy: ${out}`, "ok");
    });

  const pos = $derived(st?.wpos ?? st?.mpos ?? null);
  const alarm = $derived(st?.state?.startsWith("Alarm") ?? false);
</script>

<div class="cnc">
  {#if !connected}
    <div class="row">
      <input class="mid mono" placeholder="/dev/ttyUSB0 · COM3" bind:value={port} aria-label="Machine port" />
      <label class="small">baud <input class="num" type="number" bind:value={baud} /></label>
      <button class="primary" onclick={connect} disabled={busy || !port.trim()}>Connect</button>
    </div>
  {:else}
    <div class="row dro">
      <span class="state mono" class:alarm data-state={st?.state}>{st?.state ?? "…"}</span>
      {#each ["X", "Y", "Z"] as a, i (a)}<span class="axis mono"><b>{a}</b> {pos ? pos[i].toFixed(3) : "–"}</span>{/each}
      {#if st?.feed != null}<span class="small mono">F{st.feed} S{st.spindle ?? 0}</span>{/if}
      <span class="spacer"></span>
      <button class="big hold" onclick={() => rt("hold")} title="Feed hold (!)">Hold</button>
      <button class="big" onclick={() => rt("resume")} title="Cycle start / resume (~)">Resume</button>
      <button class="big danger" onclick={() => rt("reset")} title="Soft reset (Ctrl+X): stops everything">Reset</button>
    </div>
    {#if alarm}
      <div class="row alarmbar small">Alarm: position may be lost. <button onclick={() => sendLine("$H")}>Home…</button><button onclick={() => sendLine("$X")}>Unlock…</button></div>
    {/if}
    <div class="grid2">
      <section class="card">
        <h4>Jog</h4>
        <div class="pad">
          <span></span><button onclick={() => jog("Y", 1)}>Y+</button><span></span><button onclick={() => jog("Z", 1)}>Z+</button>
          <button onclick={() => jog("X", -1)}>X−</button><button class="ghost" onclick={() => rt("jog_cancel")} title="Cancel jog">■</button><button onclick={() => jog("X", 1)}>X+</button><span></span>
          <span></span><button onclick={() => jog("Y", -1)}>Y−</button><span></span><button onclick={() => jog("Z", -1)}>Z−</button>
        </div>
        <div class="row">
          <label class="small">step <select bind:value={step}>{#each [0.01, 0.1, 1, 10, 50] as v (v)}<option value={v}>{v} mm</option>{/each}</select></label>
          <label class="small">feed <input class="num" type="number" bind:value={jogFeed} /></label>
        </div>
        <div class="row"><button class="ghost" onclick={() => zero("XY")}>Zero XY</button><button class="ghost" onclick={() => zero("Z")}>Zero Z</button><button class="ghost" onclick={() => sendLine("G0 X0 Y0")}>Go to XY 0…</button></div>
      </section>
      <section class="card">
        <h4>Console</h4>
        <pre class="log mono">{log.slice(-120).join("\n")}</pre>
        <form class="row" onsubmit={(e) => (e.preventDefault(), line.trim() && sendLine(line.trim()).then(() => (line = "")))}>
          <input class="grow mono" placeholder="$$ · $G · G0 X10" bind:value={line} aria-label="GRBL command" />
          <button type="submit" disabled={busy}>Send</button>
        </form>
      </section>
    </div>
  {/if}

  <section class="card">
    <h4>Job</h4>
    <div class="row">
      <input class="grow mono" placeholder="cnc/part.gcode" bind:value={job} aria-label="Job path" />
      <button class="ghost" onclick={() => job.trim() && openFile(job.trim())} disabled={!job.trim()}>Preview</button>
      {#if progress?.running}<button class="danger" onclick={() => invoke("cnc_stop")}>Stop</button>{:else}<button class="primary" onclick={run} disabled={busy || !job.trim() || !connected} title={connected ? "" : "Connect a machine to run"}>Run…</button>{/if}
    </div>
    {#if progress && progress.total}<div class="bar"><i style:width="{(100 * progress.acked) / progress.total}%"></i></div><p class="small mono">{progress.acked}/{progress.total} lines</p>{/if}
  </section>
  <section class="card">
    <h4>Laser from SVG or DXF</h4>
    <div class="row">
      <input class="grow mono" placeholder="art/logo.svg" bind:value={svgPath} aria-label="SVG or DXF path" oninput={() => svgInfo = null} />
      <button onclick={loadSvg} disabled={busy || !svgPath.trim()}>Load layers</button>
      <label class="small">S max <input class="num" type="number" bind:value={sMax} /></label>
    </div>
    {#if svgInfo}
      <p class="small faint">{svgInfo.width_mm.toFixed(1)} × {svgInfo.height_mm.toFixed(1)} mm. </p>
      <table class="small">
        <thead><tr><th></th><th>layer</th><th>power S</th><th>speed mm/min</th><th>passes</th></tr></thead>
        <tbody>
          {#each Object.entries(layers) as [c, l] (c)}
            <tr data-layer={c}><td><input type="checkbox" bind:checked={l.enabled} /></td><td>{#if !/\.dxf$/i.test(svgPath.trim())}<i class="sw" style:background={c}></i>{/if} <span class="mono">{c}</span></td><td><input class="num" type="number" bind:value={l.power} /></td><td><input class="num" type="number" bind:value={l.speed} /></td><td><input class="tiny" type="number" bind:value={l.passes} /></td></tr>
          {/each}
        </tbody>
      </table>
      <button class="primary" onclick={makeLaser} disabled={busy}>Generate G-code</button>
    {/if}
  </section>

  <section class="card">
    <h4>Drill from Excellon</h4>
    <div class="row">
      <input class="grow mono" placeholder="pcb/board-PTH.drl" bind:value={drl} aria-label="Drill path" />
      <label class="small">safe Z <input class="tiny" type="number" bind:value={dz.safe} /></label>
      <label class="small">depth <input class="tiny" type="number" bind:value={dz.depth} /></label>
      <label class="small">plunge <input class="tiny" type="number" bind:value={dz.plunge} /></label>
      <label class="small">rpm <input class="num" type="number" bind:value={dz.rpm} /></label>
      <button onclick={makeDrill} disabled={busy || !drl.trim()}>Generate</button>
    </div>
  </section>

  <section class="card">
    <h4>Auto-level (height map)</h4>
    <div class="row">
      {#each ["x0", "y0", "x1", "y1"] as k (k)}<label class="small">{k} <input class="tiny" type="number" bind:value={grid[k as "x0"]} /></label>{/each}
      <label class="small">nx <input class="tiny" type="number" bind:value={grid.nx} /></label>
      <label class="small">ny <input class="tiny" type="number" bind:value={grid.ny} /></label>
      <label class="small">probe to Z <input class="tiny" type="number" bind:value={probe.depth} /></label>
      <button onclick={doProbe} disabled={busy || !connected}>Probe…</button>
    </div>
    {#if probed}
      <p class="small mono">{probed.length} points, surface range {(Math.max(...probed) - Math.min(...probed)).toFixed(3)} mm</p>
      <div class="row"><input class="grow mono" placeholder="cnc/isolation.gcode" bind:value={levelSrc} aria-label="Program to level" /><button onclick={applyLevel} disabled={busy || !levelSrc.trim()}>Write levelled copy</button></div>
    {/if}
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
  .grow {
    flex: 1;
    min-width: 160px;
  }
  .mid {
    width: 180px;
  }
  .num {
    width: 74px;
  }
  .tiny {
    width: 54px;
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
  .dro .axis {
    font-size: 18px;
  }
  .state {
    padding: 2px 8px;
    border-radius: 4px;
    background: var(--panel-2);
  }
  .state.alarm,
  .alarmbar {
    color: var(--red);
  }
  .big {
    min-width: 70px;
    font-weight: 600;
  }
  .hold {
    color: var(--amber);
  }
  .grid2 {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: 8px;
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
  .pad {
    display: grid;
    grid-template-columns: repeat(4, 48px);
    gap: 4px;
  }
  .log {
    max-height: 140px;
    overflow: auto;
    font-size: 11px;
    margin: 0;
    min-height: 3em;
  }
  .bar {
    height: 6px;
    background: var(--border);
    border-radius: 3px;
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: var(--cyan);
  }
  .sw {
    display: inline-block;
    width: 10px;
    height: 10px;
    border-radius: 2px;
  }
  table {
    border-collapse: collapse;
  }
  td,
  th {
    padding: 1px 6px;
    text-align: left;
  }
</style>
