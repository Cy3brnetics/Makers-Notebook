<script lang="ts">
  import type { ClipAxis, Measurement, Viewer } from "../cad/viewer";

  // Measure (two clicks on the model) and a section plane, for any viewport.
  let { viewer }: { viewer: Viewer | null } = $props();

  let measuring = $state(false);
  let m = $state<Measurement | null>(null);
  let axis = $state<ClipAxis | "off">("off");
  let pos = $state(0);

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

  function pickAxis(a: ClipAxis | "off"): void {
    axis = a;
    if (a !== "off" && viewer && !viewer.box.isEmpty()) pos = (viewer.box.min[a] + viewer.box.max[a]) / 2;
  }

  const f = (n: number) => n.toFixed(2);
</script>

<div class="tools">
  <button class="ghost" class:on={measuring} onclick={() => { measuring = !measuring; if (!measuring) viewer?.clearMeasure(); }} title="Click two points on the model">📏 Measure</button>
  {#if m}
    <span class="mono meas">{f(m.distance)} mm <span class="faint">(Δ {f(m.delta[0])}, {f(m.delta[1])}, {f(m.delta[2])})</span></span>
  {:else if measuring}
    <span class="faint small">click two points</span>
  {/if}
  <span class="spacer"></span>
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
  .spacer {
    flex: 1;
  }
  input[type="range"] {
    width: 140px;
  }
</style>
