<script lang="ts">
  import Stage from "./Stage.svelte";
  import Shapes from "./Shapes.svelte";
  import { badge, dimmed, pathOf } from "../../circuit/logic";
  import type { Op, OriginFilter, P, SchematicModel, SymbolModel } from "../../circuit/types";

  // Schematic: drag symbols, click a pin then another pin to draw a wire,
  // pick a pin and name it to put it on a net label. Connections made on the
  // breadboard but not drawn here show as dashed lines until drawn.
  let {
    model,
    filter = "all",
    badges = true,
    highlight = [],
    run,
  }: { model: SchematicModel; filter?: OriginFilter; badges?: boolean; highlight?: string[]; run: (ops: Op[]) => void } = $props();

  let selected = $state<string | null>(null);
  let drag = $state<{ ref: string; from: P; delta: P } | null>(null);
  let pinFrom = $state<string | null>(null);
  let hoverNet = $state<string | null>(null);
  let labelName = $state("");
  const marked = $derived(new Set(highlight));

  const snap = (v: number) => Math.round(v / 1.27) * 1.27;

  function pinAt(w: P): { ref: string; num: string; net: string | null } | null {
    for (const s of model.symbols) for (const p of s.pins) if (Math.hypot(p.at[0] - w[0], p.at[1] - w[1]) < 0.9) return { ref: s.reference, num: p.num, net: p.net };
    return null;
  }

  function symAt(w: P): SymbolModel | null {
    return model.symbols.find((s) => w[0] >= s.bounds[0] && w[0] <= s.bounds[2] && w[1] >= s.bounds[1] && w[1] <= s.bounds[3]) ?? null;
  }

  function down(w: P): boolean {
    const p = pinAt(w);
    if (p) {
      const id = `${p.ref}.${p.num}`;
      if (pinFrom && pinFrom !== id) {
        run([{ op: "add_wire", view: "schematic", from: pinFrom, to: id }]);
        pinFrom = null;
      } else pinFrom = pinFrom === id ? null : id;
      return true;
    }
    const s = symAt(w);
    if (s) {
      selected = s.reference;
      drag = { ref: s.reference, from: w, delta: [0, 0] };
      return true;
    }
    selected = null;
    pinFrom = null;
    return false;
  }

  function move(w: P): void {
    hoverNet = pinAt(w)?.net ?? null;
    if (drag) drag = { ...drag, delta: [snap(w[0] - drag.from[0]), snap(w[1] - drag.from[1])] };
  }

  function up(): void {
    if (!drag) return;
    const d = drag;
    drag = null;
    const s = model.symbols.find((x) => x.reference === d.ref);
    if (s && (d.delta[0] || d.delta[1])) run([{ op: "move", ref: d.ref, view: "schematic", to: [s.x + d.delta[0], s.y + d.delta[1]] }]);
  }

  function key(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      pinFrom = null;
      selected = null;
    } else if (selected && (e.key === "r" || e.key === "R")) {
      run([{ op: "rotate", ref: selected, view: "schematic" }]);
      e.preventDefault();
    }
  }

  function addLabel(): void {
    if (!pinFrom || !labelName.trim()) return;
    run([{ op: "set_label", pin: pinFrom, name: labelName.trim() }]);
    labelName = "";
    pinFrom = null;
  }
</script>

<div class="sch">
  {#if pinFrom}
    <div class="hint small">
      <span class="mono">{pinFrom}</span>: click another pin to wire it, or name its net
      <input bind:value={labelName} placeholder="net name (SDA, 3V3…)" aria-label="Net label" onkeydown={(e) => e.key === "Enter" && addLabel()} />
      <button class="ghost" onclick={addLabel} disabled={!labelName.trim()}>Label</button>
      <button class="ghost" onclick={() => (pinFrom = null)}>Cancel</button>
    </div>
  {/if}
  <Stage bounds={model.bounds} label="Schematic: drag symbols, click pin to pin to wire, R rotates" onDown={down} onMove={move} onUp={up} onKey={key} background="var(--bg)">
    {#each model.wires as w (w.id)}
      <path d={pathOf(w.pts)} class="wire" class:lit={!!hoverNet && w.net === hoverNet} class:dim={dimmed(w.origin, filter)}><title>{w.id} · {w.net ?? ""} · {badge(w.origin)}</title></path>
    {/each}
    {#each model.labels as l (l.id)}
      <g class:dim={dimmed(l.origin, filter)} class:lit={!!hoverNet && l.net === hoverNet}>
        <line x1={l.pin_at[0]} y1={l.pin_at[1]} x2={l.at[0]} y2={l.at[1]} class="wire" />
        {#if l.power}
          {#if l.ground}
            <path d={pathOf([[l.at[0] - 1.27, l.at[1]], [l.at[0] + 1.27, l.at[1]], [l.at[0], l.at[1] + 1.27]], true)} class="pwr" />
          {:else}
            <line x1={l.at[0] - 1.27} y1={l.at[1]} x2={l.at[0] + 1.27} y2={l.at[1]} class="pwr" />
          {/if}
          <text x={l.at[0]} y={l.at[1] + (l.ground ? 2.6 : -1.1)} class="ptxt">{l.net}</text>
        {:else}
          <text x={l.at[0] + 0.4} y={l.at[1] - 0.5} class="ltxt">{l.net}</text>
        {/if}
      </g>
    {/each}
    {#each model.symbols as s (s.reference)}
      {@const dx = drag?.ref === s.reference ? drag.delta[0] : 0}
      {@const dy = drag?.ref === s.reference ? drag.delta[1] : 0}
      <g transform="translate({dx} {dy})" class="sym" class:dim={dimmed(s.origin, filter)}>
        <Shapes shapes={s.body} ink="var(--syn-keyword)" paper="var(--panel-2)" minW={0.12} />
        {#each s.pins as p (p.num)}
          {@const id = `${s.reference}.${p.num}`}
          <line x1={p.at[0]} y1={p.at[1]} x2={p.inner[0]} y2={p.inner[1]} class="pinl" />
          <circle cx={p.at[0]} cy={p.at[1]} r={pinFrom === id ? 0.6 : 0.3} class="pend" class:on={pinFrom === id} class:lit={!!hoverNet && p.net === hoverNet}><title>{id} {p.name}{p.net ? ` · ${p.net}` : ""}</title></circle>
          {#if s.show_pin_names}
            <text x={p.inner[0] + (p.inner[0] >= p.at[0] ? 0.5 : -0.5)} y={p.inner[1]} class="pname" text-anchor={p.inner[0] >= p.at[0] ? "start" : "end"}>{p.name}</text>
          {/if}
        {/each}
        {#if selected === s.reference || marked.has(s.reference)}
          <rect x={s.bounds[0] - 0.6} y={s.bounds[1] - 0.6} width={s.bounds[2] - s.bounds[0] + 1.2} height={s.bounds[3] - s.bounds[1] + 1.2} class="selbox" class:mark={marked.has(s.reference)} />
        {/if}
        {#if badges}
          <text x={s.bounds[2]} y={s.bounds[1] - 0.6} class="badge o-{s.origin.kind}" text-anchor="end">{badge(s.origin)}</text>
        {/if}
      </g>
    {/each}
    {#each model.ratsnest as r, i (i)}
      <line x1={r.a[0]} y1={r.a[1]} x2={r.b[0]} y2={r.b[1]} class="rat"><title>unrouted here: {r.net}</title></line>
    {/each}
  </Stage>
</div>

<style>
  .sch {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .hint {
    display: flex;
    gap: 6px;
    align-items: center;
    padding: 4px 6px;
    flex-wrap: wrap;
  }
  .hint input {
    width: 160px;
  }
  .wire {
    fill: none;
    stroke: var(--green);
    stroke-width: 0.2;
  }
  .lit .wire,
  .wire.lit {
    stroke: var(--accent);
    stroke-width: 0.35;
  }
  .pwr {
    fill: none;
    stroke: var(--syn-keyword);
    stroke-width: 0.25;
  }
  .ptxt,
  .ltxt,
  .pname {
    font-family: var(--sans);
    font-size: 1.1px;
    fill: var(--fg);
    pointer-events: none;
  }
  .ptxt {
    text-anchor: middle;
  }
  .ltxt {
    fill: var(--accent-fg, var(--accent));
  }
  .pname {
    font-size: 0.9px;
    fill: var(--fg-dim);
    dominant-baseline: middle;
  }
  .pinl {
    stroke: var(--syn-keyword);
    stroke-width: 0.15;
  }
  .pend {
    fill: transparent;
    stroke: var(--fg-faint);
    stroke-width: 0.08;
    cursor: crosshair;
  }
  .pend.on,
  .pend.lit {
    fill: var(--accent);
    stroke: var(--accent);
  }
  .sym {
    cursor: grab;
    color: var(--fg);
  }
  .selbox {
    fill: none;
    stroke: var(--accent);
    stroke-width: 0.15;
    stroke-dasharray: 0.6 0.4;
  }
  .selbox.mark {
    stroke: var(--red);
  }
  .rat {
    stroke: var(--red);
    stroke-width: 0.12;
    stroke-dasharray: 0.6 0.5;
  }
  .badge {
    font-size: 0.9px;
    font-family: var(--sans);
    fill: var(--fg-dim);
  }
  .badge.o-ai {
    fill: var(--accent-2);
  }
  .badge.o-tool {
    fill: var(--fg-faint);
  }
  .dim {
    opacity: 0.25;
  }
</style>
