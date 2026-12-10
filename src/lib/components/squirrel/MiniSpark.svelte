<script lang="ts">
  import { sparkPoints } from "../../squirrel/series";
  // A tiny trend line (newest on the right).
  let { values, label, w = 48, h = 14 }: { values: number[]; label: string; w?: number; h?: number } = $props();
  const pts = $derived(sparkPoints(values, w, h));
</script>

<svg width={w} height={h} role="img" aria-label={label}><title>{label}</title>{#if pts}<polyline points={pts} />{/if}</svg>

<style>
  svg {
    vertical-align: middle;
    overflow: visible;
  }
  polyline {
    fill: none;
    stroke: var(--accent);
    stroke-width: 1.2;
  }
</style>
