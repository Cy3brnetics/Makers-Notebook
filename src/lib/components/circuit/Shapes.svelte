<script lang="ts">
  import { pathOf } from "../../circuit/logic";
  import type { Prim, Shape } from "../../circuit/types";

  // Draws backend primitives (already in world coordinates). Shapes may carry
  // their own colours (realistic breadboard parts); otherwise the view's ink.
  let { shapes, ink = "currentColor", paper = "none", minW = 0.05 }: { shapes: (Shape | Prim)[]; ink?: string; paper?: string; minW?: number } = $props();

  const stroke = (s: Shape | Prim) => (s as Shape).ink ?? ink;
  const fillOf = (s: Shape | Prim, on: boolean) => (on ? ((s as Shape).paint ?? (paper === "none" ? stroke(s) : paper)) : "none");
  const w = (v: number) => Math.max(v, minW);
</script>

{#each shapes as s, i (i)}
  {#if s.t === "line"}
    <line x1={s.a[0]} y1={s.a[1]} x2={s.b[0]} y2={s.b[1]} stroke={stroke(s)} stroke-width={w(s.w)} stroke-linecap="round" />
  {:else if s.t === "rect"}
    <path d={pathOf([s.a, [s.b[0], s.a[1]], s.b, [s.a[0], s.b[1]]], true)} stroke={stroke(s)} stroke-width={w(s.w)} fill={fillOf(s, s.fill)} />
  {:else if s.t === "circle"}
    <circle cx={s.c[0]} cy={s.c[1]} r={s.r} stroke={s.w > 0 || !s.fill ? stroke(s) : "none"} stroke-width={w(s.w)} fill={fillOf(s, s.fill)} />
  {:else if s.t === "arc"}
    <path d={pathOf([s.a, s.m, s.b])} stroke={stroke(s)} stroke-width={w(s.w)} fill="none" />
  {:else if s.t === "poly"}
    <path d={pathOf(s.pts, s.closed)} stroke={s.w > 0 || !s.fill ? stroke(s) : "none"} stroke-width={w(s.w)} fill={fillOf(s, s.fill)} stroke-linejoin="round" />
  {:else if s.t === "text"}
    <text x={s.at[0]} y={s.at[1]} font-size={s.size} text-anchor={s.anchor} dominant-baseline="middle" fill={(s as Shape).paint ?? stroke(s)} class="txt">{s.s}</text>
  {/if}
{/each}

<style>
  .txt {
    font-family: var(--sans);
    pointer-events: none;
    user-select: none;
  }
</style>
