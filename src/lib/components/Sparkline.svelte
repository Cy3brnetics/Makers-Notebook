<script lang="ts">
  import { median, sparkPoints } from "../latency";
  // Tiny trend line for recent latency samples (newest on the right).
  let { values, label, unit, digits = 0 }: { values: (number | null)[]; label: string; unit: string; digits?: number } = $props();
  const pts = $derived(sparkPoints(values, 60, 16));
  const med = $derived(median(values));
  const last = $derived([...values].reverse().find((v) => v != null) ?? null);
</script>

{#if med != null}
  <span class="spark" title="{label}: last {last?.toFixed(digits)} {unit}, median {med.toFixed(digits)} {unit} over {values.filter((v) => v != null).length} replies">
    <span class="lbl">{label}</span>
    <svg width="60" height="16" aria-hidden="true">{#if pts}<polyline points={pts} />{/if}</svg>
    <span class="val">{last?.toFixed(digits)}{unit === "ms" ? "ms" : ""}</span>
  </span>
{/if}

<style>
  .spark {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    font-size: 10px;
    color: var(--fg-dim);
    font-family: var(--mono);
  }
  polyline {
    fill: none;
    stroke: var(--cyan);
    stroke-width: 1.2;
  }
</style>
