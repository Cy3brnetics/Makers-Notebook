<script lang="ts" module>
  import type * as THREE from "three";
  import type { ClipAxis, Measurement } from "../cad/viewer";

  /** What any viewport offers the shared tools (the CAD viewer and the design workspace). */
  export interface ViewToolsTarget {
    measuring: boolean;
    onMeasure: ((m: Measurement | null) => void) | null;
    clearMeasure(): void;
    setClip(axis: ClipAxis | null, value?: number): void;
    readonly box: THREE.Box3;
    fit(): void;
    stats?(): { fps: number; ms: number; triangles: number; calls: number; ratio: number; lod: boolean; live: boolean };
  }
</script>

<script lang="ts">

  // Measure (two clicks on the model), a section plane and the frame meter, for any viewport.
  let { viewer }: { viewer: ViewToolsTarget | null } = $props();

  let measuring = $state(false);
  let m = $state<Measurement | null>(null);
  let axis = $state<ClipAxis | "off">("off");
  let pos = $state(0);
  let meter = $state<{ fps: number; ms: number; triangles: number; calls: number; ratio: number; lod: boolean; live: boolean } | null>(null);

  const range = $derived.by(() => {
    if (!viewer || axis === "off" || viewer.box.isEmpty()) return { min: 0, max: 1 };
    const k = axis;
    return { min: viewer.box.min[k], max: viewer.box.max[k] };
  });

  $effect(() => {
    if (!viewer) return;
    viewer.onMeasure = (x) => (m = x);
    viewer.measuring = measuring;
  });

  $effect(() => {
    if (!viewer) return;
    viewer.setClip(axis === "off" ? null : axis, pos);
  });

  // The meter polls twice a second; it never asks the viewport to draw.
  $effect(() => {
    const v = viewer;
    if (!v?.stats) return;
    const id = setInterval(() => (meter = v.stats!()), 500);
    return () => clearInterval(id);
  });

  function pickAxis(a: ClipAxis | "off"): void {
    axis = a;
    if (a !== "off" && viewer && !viewer.box.isEmpty()) pos = (viewer.box.min[a] + viewer.box.max[a]) / 2;
  }

  const f = (n: number) => n.toFixed(2);
  const tris = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(2)}M` : n >= 1e3 ? `${(n / 1e3).toFixed(1)}k` : String(n));
</script>

<div class="tools">
  <button class="ghost" class:on={measuring} onclick={() => { measuring = !measuring; if (!measuring) viewer?.clearMeasure(); }} title="Click two points. Hold Shift to measure without snapping.">📏 Measure</button>
  {#if m}
    <span class="mono meas">{f(m.distance)} mm <span class="faint">(Δ {f(m.delta[0])}, {f(m.delta[1])}, {f(m.delta[2])})</span></span>
  {:else if measuring}
    <span class="faint small">click two points</span>
  {/if}
  <span class="spacer"></span>
  {#if meter}
    <span
      class="mono small meter"
      class:slow={meter.live && meter.fps > 0 && meter.fps < 30}
      title="Frames per second while the view moves (it idles otherwise), CPU ms per frame, triangles drawn and draw calls. Pixel ratio {meter.ratio}{meter.lod ? '; simplified meshes on (frames were over 33 ms)' : ''}."
      >{meter.live ? `${meter.fps.toFixed(0)} fps` : "idle"} · {meter.ms.toFixed(1)} ms · {tris(meter.triangles)} tris{meter.lod ? " · LOD" : ""}</span
    >
  {/if}
  <span class="faint small">Section</span>
  {#each ["off", "x", "y", "z"] as const as a (a)}
    <button class="ghost tiny" class:on={axis === a} onclick={() => pickAxis(a)}>{a}</button>
  {/each}
  {#if axis !== "off"}
    <input type="range" min={range.min} max={range.max} step={(range.max - range.min) / 200 || 0.01} bind:value={pos} aria-label="Section position" />
    <span class="mono small">{f(pos)}</span>
  {/if}
  <button class="ghost tiny" onclick={() => viewer?.fit()} title="Fit to view">⤢</button>
</div>

<style>
  .tools {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
    flex-wrap: wrap;
    font-size: 12px;
  }
  .on {
    color: var(--cyan);
  }
  .tiny {
    min-height: 0;
    padding: 1px 6px;
  }
  .small {
    font-size: 11px;
  }
  .meas {
    color: #f43f5e;
  }
  .meter {
    color: var(--fg-dim, #9ca3af);
  }
  .meter.slow {
    color: var(--amber, #f59e0b);
  }
  .spacer {
    flex: 1;
  }
  input[type="range"] {
    width: 140px;
  }
</style>
