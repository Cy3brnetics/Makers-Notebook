<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { api, type GcodeReply } from "../api";
  import { decodeF32, Viewer } from "../cad/viewer";
  import { app, errorText, openFile, type Column , closeColumn } from "../state.svelte";
  import ViewTools from "./ViewTools.svelte";
  import { summaryRows, xferApi } from "../xferapi";

  // Layer-by-layer toolpath inspector with a print-volume check.
  let { column, index }: { column: Extract<Column, { kind: "gcode" }>; index: number } = $props();
  let host: HTMLDivElement | undefined = $state();
  let viewer = $state<Viewer | null>(null);
  let g = $state<GcodeReply | null>(null);
  let extrude: Float32Array = new Float32Array();
  let travel: Float32Array = new Float32Array();
  let layer = $state(0);
  let mode = $state<"layer" | "speed" | "flow">("layer");
  let showRetractions = $state(false);
  const samples = $derived.by(() => {
    const current = g?.layers[layer];
    return current && mode !== "layer" ? decodeF32(current[mode]) : null;
  });
  const maximum = $derived(samples?.reduce((max, v) => Number.isFinite(v) ? Math.max(max, v) : max, 0) ?? 0);
  let showTravel = $state(false);
  let error = $state<string | null>(null);
  /** The slicer's own numbers (header comments), shown before the rough estimate. */
  let summary = $state<[string, string][] | null>(null);
  let summaryError = $state<string | null>(null);
  const name = $derived(column.path.split("/").pop() ?? column.path);

  async function loadSummary(): Promise<void> {
    try {
      summary = summaryRows(await xferApi.gcodeSummary(column.path));
      summaryError = null;
    } catch (e) {
      summary = null;
      summaryError = errorText(e);
    }
  }

  async function load(): Promise<void> {
    void loadSummary();
    if (!viewer) return;
    try {
      g = await api.gcodeLoad(column.path);
      extrude = decodeF32(g.extrude);
      travel = decodeF32(g.travel);
      layer = Math.max(0, g.layers.length - 1);
      viewer.setBed(g.bed);
      viewer.fitToBox(g.min, g.max);
      draw();
      error = null;
    } catch (e) {
      error = errorText(e);
    }
  }

  function draw(): void {
    if (!viewer || !g || !g.layers.length) return;
    const L = g.layers[layer];
    const upto = extrude.subarray(0, L.e_off);
    const cur = extrude.subarray(L.e_off, L.e_off + L.e_len);
    const tr = showTravel ? travel.subarray(L.t_off, L.t_off + L.t_len) : null;
    viewer.setToolpath(upto, tr, cur, samples, maximum, showRetractions ? decodeF32(L.retractions) : null);
  }

  $effect(() => {
    void layer;
    void showTravel;
    draw();
  });

  const hms = (s: number) => {
    const h = Math.floor(s / 3600);
    const m = Math.round((s % 3600) / 60);
    return h ? `${h} h ${m} min` : `${m} min`;
  };
  const meta = $derived(
    g
      ? Object.entries(g.metadata).filter(([k]) => /time|filament|layer|nozzle|bed|temp|slicer|generated|material/i.test(k)).slice(0, 12)
      : [],
  );

  onMount(() => {
    if (!host) return;
    if (!Viewer.supported()) {
      error = "WebGL2 is not available, so the 3D view cannot start.";
      return;
    }
    viewer = new Viewer(host);
    void load();
  });
  onDestroy(() => viewer?.dispose());
</script>

<section class="col" class:focused={app.columns[app.focused]?.id === column.id} onfocusin={() => (app.focused = index)} style="--col-w: 780px">
  <header>
    <span class="name" title={column.path}>{name} · toolpath</span>
    <span class="spacer"></span>
    <label class="small"><input type="checkbox" bind:checked={showTravel} /> travel</label>
    <button class="ghost" onclick={() => openFile(column.path, { line: 1, column: 1 })}>Text</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <ViewTools {viewer} />
  {#if error}<div class="notice err">{error}</div>{/if}
  {#each g?.issues ?? [] as i (i)}<div class="notice warn">⚠ {i}</div>{/each}
  <div class="body">
    <div class="view" bind:this={host}></div>
    {#if g}
      <aside class="side">
        {#if g.layers.length}
          <label class="layer">
            Layer {layer + 1} / {g.layers.length} · z {g.layers[layer].z.toFixed(2)} mm
            <input type="range" min="0" max={g.layers.length - 1} bind:value={layer} aria-label="Layer" />
          </label>
          <label>Current layer
            <select bind:value={mode}>
              <option value="layer">Layer color</option>
              <option value="speed">Extrusion speed</option>
              <option value="flow">Volumetric flow</option>
            </select>
          </label>
          {#if mode !== "layer"}
            <p class="small">{maximum > 0 ? `Blue to red · 0–${Number(maximum.toPrecision(3))} ${mode === "speed" ? "mm/s" : "mm³/s"}` : "No known values"} · Gray = unknown</p>
          {/if}
          <label class="small"><input type="checkbox" bind:checked={showRetractions} /> Retractions (pink points)</label>
        {:else}
          <p class="faint">No extrusion moves found.</p>
        {/if}
        <h4>Print summary</h4>
        {#if summary?.length}
          <table class="mono small"><tbody>{#each summary as [k, v] (k)}<tr><th>{k}</th><td>{v}</td></tr>{/each}</tbody></table>
        {:else if summary}
          <p class="faint small">The slicer wrote no time, filament or layer count into this file.</p>
        {:else if summaryError}
          <p class="faint small">Slicer summary unavailable: {summaryError}</p>
        {/if}
        <h4>Measured from the toolpath</h4>
        <table class="mono small">
          <tbody>
            <tr><th>size</th><td>{(g.max[0] - g.min[0]).toFixed(1)} × {(g.max[1] - g.min[1]).toFixed(1)} × {g.max[2].toFixed(1)} mm</td></tr>
            <tr><th>filament</th><td>{(g.filament_mm / 1000).toFixed(2)} m</td></tr>
            <tr><th>time (rough)</th><td title="Feed-rate estimate without acceleration; the slicer's print time above is better">{hms(g.estimated_s)}</td></tr>
            <tr><th>moves</th><td>{g.moves.toLocaleString()}</td></tr>
          </tbody>
        </table>
        {#if meta.length}
          <details>
            <summary class="small">Slicer settings in the file</summary>
            <table class="mono small"><tbody>{#each meta as [k, v] (k)}<tr><th>{k}</th><td>{v}</td></tr>{/each}</tbody></table>
          </details>
        {/if}
        {#each g.warnings as w (w)}<p class="faint small">{w}</p>{/each}
        <p class="faint small">Bed {g.bed.x} × {g.bed.y} × {g.bed.z} mm{g.bed.origin_center ? " (center origin)" : ""}. Set <code>cad.bed</code> in <code>.maker/config.json</code>.</p>
      </aside>
    {/if}
  </div>
</section>

<style>
  .body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: 1fr 260px;
  }
  .view {
    position: relative;
    min-height: 0;
    overflow: hidden;
  }
  .side {
    overflow: auto;
    border-left: 1px solid var(--border);
    padding: 8px;
    font-size: 12px;
  }
  .small {
    font-size: 11px;
  }
  .layer {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: 8px;
  }
  th {
    text-align: left;
    font-weight: normal;
    color: var(--fg-dim);
    padding-right: 8px;
    vertical-align: top;
  }
  h4 {
    margin: 10px 0 4px;
    font-size: 12px;
    color: var(--fg-dim);
  }
</style>
