<script lang="ts">
  import Stage from "./Stage.svelte";
  import { badge, dimmed, pathOf } from "../../circuit/logic";
  import type { FootprintModel, Issue, Op, OriginFilter, P, PcbModel, PadModel } from "../../circuit/types";

  // PCB: layer toggles, ratsnest, footprint drag, DRC markers. Routing and
  // board size live in the column toolbar (they need progress and confirm).
  let {
    model,
    drc = [],
    filter = "all",
    badges = true,
    highlight = [],
    run,
  }: { model: PcbModel; drc?: Issue[]; filter?: OriginFilter; badges?: boolean; highlight?: string[]; run: (ops: Op[]) => void } = $props();

  let layers = $state({ top: true, bottom: true, silk: true, pads: true, rats: true, drc: true });
  let selected = $state<string | null>(null);
  let drag = $state<{ ref: string; from: P; delta: P } | null>(null);
  let hoverNet = $state<string | null>(null);
  const marked = $derived(new Set(highlight));
  const snap = (v: number) => Math.round(v / 0.635) * 0.635;

  function inside(f: FootprintModel, w: P): boolean {
    const xs = f.courtyard.map((p) => p[0]);
    const ys = f.courtyard.map((p) => p[1]);
    return w[0] >= Math.min(...xs) && w[0] <= Math.max(...xs) && w[1] >= Math.min(...ys) && w[1] <= Math.max(...ys);
  }

  function padAt(w: P): PadModel | null {
    for (const f of model.footprints) for (const p of f.pads) if (Math.hypot(p.at[0] - w[0], p.at[1] - w[1]) < Math.max(p.size[0], p.size[1]) / 2) return p;
    return null;
  }

  function down(w: P): boolean {
    const f = model.footprints.find((x) => inside(x, w));
    if (!f) {
      selected = null;
      return false;
    }
    selected = f.reference;
    drag = { ref: f.reference, from: w, delta: [0, 0] };
    return true;
  }

  function move(w: P): void {
    hoverNet = padAt(w)?.net ?? null;
    if (drag) drag = { ...drag, delta: [snap(w[0] - drag.from[0]), snap(w[1] - drag.from[1])] };
  }

  function up(): void {
    if (!drag) return;
    const d = drag;
    drag = null;
    const f = model.footprints.find((x) => x.reference === d.ref);
    if (f && (d.delta[0] || d.delta[1])) run([{ op: "move", ref: d.ref, view: "pcb", to: [+(f.x + d.delta[0]).toFixed(3), +(f.y + d.delta[1]).toFixed(3)] }]);
  }

  function key(e: KeyboardEvent): void {
    if (!selected) return;
    if (e.key === "r" || e.key === "R") {
      run([{ op: "rotate", ref: selected, view: "pcb", deg: e.shiftKey ? -90 : 90 }]);
      e.preventDefault();
    }
  }

  function padPath(p: PadModel): string {
    const [w, h] = p.size;
    const a = (p.rot * Math.PI) / 180;
    const rot = (x: number, y: number): P => [p.at[0] + x * Math.cos(a) + y * Math.sin(a), p.at[1] + y * Math.cos(a) - x * Math.sin(a)];
    return pathOf([rot(-w / 2, -h / 2), rot(w / 2, -h / 2), rot(w / 2, h / 2), rot(-w / 2, h / 2)], true);
  }
</script>

<div class="pcb">
  <div class="layers small" role="group" aria-label="Layers">
    {#each Object.keys(layers) as k (k)}
      <label><input type="checkbox" bind:checked={layers[k as keyof typeof layers]} /> {({ top: "Top copper", bottom: "Bottom copper", silk: "Silk", pads: "Pads/mask", rats: "Ratsnest", drc: "DRC" } as Record<string, string>)[k]}</label>
    {/each}
  </div>
  <Stage bounds={model.bounds} label="PCB: drag footprints, R rotates" onDown={down} onMove={move} onUp={up} onKey={key} background="#101418">
    {#if model.board}
      <rect x="0" y="0" width={model.board[0]} height={model.board[1]} class="board" />
    {/if}
    {#each ["bottom", "top"] as layer (layer)}
      {#if layers[layer as "top" | "bottom"]}
        {#each model.traces.filter((t) => t.layer === layer) as t (t.id)}
          <path d={pathOf(t.pts)} class="trace {layer}" class:lit={!!hoverNet && t.net === hoverNet} class:dim={dimmed(t.origin, filter)} stroke-width={t.w}><title>{t.id} · {t.net} · {t.w} mm · {badge(t.origin)}</title></path>
        {/each}
      {/if}
    {/each}
    {#each model.footprints as f (f.reference)}
      {@const dx = drag?.ref === f.reference ? drag.delta[0] : 0}
      {@const dy = drag?.ref === f.reference ? drag.delta[1] : 0}
      <g transform="translate({dx} {dy})" class:dim={dimmed(f.origin, filter)}>
        <path d={pathOf(f.courtyard, true)} class="court" class:sel={selected === f.reference} class:mark={marked.has(f.reference)} />
        {#if layers.pads}
          {#each f.pads as p, i (i)}
            {#if p.shape === "circle"}
              <circle cx={p.at[0]} cy={p.at[1]} r={p.size[0] / 2} class="pad" class:lit={!!hoverNet && p.net === hoverNet}><title>{f.reference}.{p.pad} {p.net ?? ""}</title></circle>
            {:else}
              <path d={padPath(p)} class="pad" class:lit={!!hoverNet && p.net === hoverNet}><title>{f.reference}.{p.pad} {p.net ?? ""}</title></path>
            {/if}
            {#if p.drill}<circle cx={p.at[0]} cy={p.at[1]} r={p.drill / 2} class="drill" />{/if}
          {/each}
        {/if}
        {#if layers.silk}
          {#each f.silk as s, i (i)}
            {#if s.t === "poly"}<path d={pathOf(s.pts, s.closed)} class="silk" />{/if}
          {/each}
          <text x={f.ref_at[0]} y={f.ref_at[1]} class="ref">{f.reference}{badges ? ` · ${badge(f.origin)}` : ""}</text>
        {/if}
      </g>
    {/each}
    {#each model.vias as v (v.id)}
      <circle cx={v.at[0]} cy={v.at[1]} r={v.d / 2} class="via" class:dim={dimmed(v.origin, filter)}><title>{v.id} · {v.net} · {badge(v.origin)}</title></circle>
    {/each}
    {#if layers.rats}
      {#each model.ratsnest as r, i (i)}
        <line x1={r.a[0]} y1={r.a[1]} x2={r.b[0]} y2={r.b[1]} class="rat"><title>unrouted: {r.net}</title></line>
      {/each}
    {/if}
    {#if layers.drc}
      {#each drc.filter((d) => d.pos && d.severity !== "info") as d, i (i)}
        <circle cx={d.pos![0]} cy={d.pos![1]} r="1" class="marker {d.severity}"><title>{d.code}: {d.message}</title></circle>
      {/each}
    {/if}
  </Stage>
</div>

<style>
  .pcb {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .layers {
    display: flex;
    gap: 10px;
    flex-wrap: wrap;
    padding: 3px 6px;
  }
  .board {
    fill: #1f4d2b;
    stroke: #e6e1c5;
    stroke-width: 0.15;
  }
  .trace {
    fill: none;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .trace.top {
    stroke: #c8553d;
  }
  .trace.bottom {
    stroke: #3d7cc8;
    opacity: 0.85;
  }
  .trace.lit,
  .pad.lit {
    stroke: #fde047;
    fill: #fde047;
  }
  .pad {
    fill: #d9b44a;
  }
  .drill {
    fill: #111;
  }
  .via {
    fill: #bfbfbf;
    stroke: #111;
    stroke-width: 0.15;
  }
  .silk {
    fill: none;
    stroke: #f2f2f2;
    stroke-width: 0.12;
  }
  .ref {
    font-size: 1px;
    fill: #f2f2f2;
    font-family: var(--sans);
    text-anchor: middle;
    pointer-events: none;
  }
  .court {
    fill: transparent;
    stroke: transparent;
    stroke-width: 0.1;
    cursor: grab;
  }
  .court.sel {
    stroke: var(--accent);
    stroke-dasharray: 0.5 0.3;
  }
  .court.mark {
    stroke: var(--red);
  }
  .rat {
    stroke: #f5d90a;
    stroke-width: 0.1;
    stroke-dasharray: 0.5 0.4;
  }
  .marker {
    fill: none;
    stroke-width: 0.25;
  }
  .marker.error {
    stroke: #ff4d4f;
  }
  .marker.warning {
    stroke: #f59e0b;
  }
  .dim {
    opacity: 0.25;
  }
</style>
