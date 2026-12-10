<script lang="ts">
  import Stage from "./Stage.svelte";
  import Shapes from "./Shapes.svelte";
  import { badge, dimmed, litBy, nearestHole, pinLabels, WIRE_HEX } from "../../circuit/logic";
  import type { BreadboardModel, HoleModel, Op, OriginFilter, P, PartModel } from "../../circuit/types";

  // Breadboard: realistic boards, parts and jumpers. Drag parts to move them
  // (they snap to holes), drag hole to hole to add a jumper in the chosen
  // colour, hover a hole to light up everything connected to it. Selected
  // part: R rotates, Delete removes. Placing from the palette: click a hole.
  let {
    model,
    placing = null,
    wireColor = "yellow",
    filter = "all",
    badges = true,
    highlight = [],
    pinNames = true,
    run,
    onPlaced,
  }: {
    model: BreadboardModel;
    placing?: { id: string; rot: number } | null;
    wireColor?: string;
    filter?: OriginFilter;
    badges?: boolean;
    highlight?: string[];
    /** Print pin names on modules and ICs. */
    pinNames?: boolean;
    run: (ops: Op[]) => void;
    onPlaced?: () => void;
  } = $props();

  let hoverNet = $state<string | null>(null);
  let selected = $state<string | null>(null);
  let drag = $state<{ ref: string; from: P; delta: P } | null>(null);
  let wire = $state<{ from: HoleModel & { board: string }; to: P } | null>(null);
  let ghostAt = $state<P | null>(null);

  const holes = $derived(model.boards.flatMap((b) => b.holes.map((h) => ({ ...h, board: b.id }))));
  const pinIds = $derived(model.parts.flatMap((p) => p.pins.map((q) => ({ id: `${p.reference}.${q.num}`, net: q.net }))));
  const lit = $derived(litBy(hoverNet, holes.map((h) => ({ id: `${h.board}:${h.id}`, net: h.net })), pinIds, model.wires));
  const marked = $derived(new Set(highlight));

  function holeAt(w: P) {
    const h = nearestHole(holes, w, 0.45);
    return h ? (h as HoleModel & { board: string }) : null;
  }

  function partAt(w: P): PartModel | null {
    let best: PartModel | null = null;
    let area = Infinity;
    for (const p of model.parts) {
      const [x0, y0, x1, y1] = p.bounds;
      if (w[0] < x0 || w[0] > x1 || w[1] < y0 || w[1] > y1) continue;
      const a = (x1 - x0) * (y1 - y0);
      if (a < area) [best, area] = [p, a];
    }
    return best;
  }

  function down(w: P, e: PointerEvent): boolean {
    if (placing) {
      const h = holeAt(w);
      run([{ op: "place_part", part: placing.id, at: h ? `${h.board}:${h.id}` : [Math.round(w[0]), Math.round(w[1])], rot: placing.rot }]);
      onPlaced?.();
      return true;
    }
    const p = partAt(w);
    const h = holeAt(w);
    // A part drags; a hole starts a jumper (Alt starts a jumper even over a part).
    if (h && (e.altKey || !p)) {
      wire = { from: h, to: w };
      return true;
    }
    if (p) {
      selected = p.reference;
      drag = { ref: p.reference, from: w, delta: [0, 0] };
      return true;
    }
    selected = null;
    return false;
  }

  function move(w: P): void {
    const h = holeAt(w);
    hoverNet = h?.net ?? null;
    if (placing) ghostAt = h ? [h.x, h.y] : [Math.round(w[0]), Math.round(w[1])];
    if (drag) drag = { ...drag, delta: [Math.round(w[0] - drag.from[0]), Math.round(w[1] - drag.from[1])] };
    if (wire) wire = { ...wire, to: h ? [h.x, h.y] : w };
  }

  function up(w: P): void {
    if (drag) {
      const d = drag;
      drag = null;
      const p = model.parts.find((x) => x.reference === d.ref);
      if (p && (d.delta[0] || d.delta[1])) run([{ op: "move", ref: d.ref, view: "breadboard", to: [p.x + d.delta[0], p.y + d.delta[1]] }]);
    }
    if (wire) {
      const w0 = wire;
      wire = null;
      const h = holeAt(w);
      if (h && !(h.board === w0.from.board && h.id === w0.from.id)) run([{ op: "add_wire", view: "breadboard", from: `${w0.from.board}:${w0.from.id}`, to: `${h.board}:${h.id}`, color: wireColor }]);
    }
  }

  function key(e: KeyboardEvent): void {
    if (!selected) return;
    if (e.key === "r" || e.key === "R") {
      run([{ op: "rotate", ref: selected, view: "breadboard", deg: e.shiftKey ? -90 : 90 }]);
      e.preventDefault();
    } else if (e.key === "Delete" || e.key === "Backspace") {
      run([{ op: "delete", id: selected }]);
      selected = null;
      e.preventDefault();
    } else if (e.key === "Escape") selected = null;
  }
</script>

<Stage bounds={model.bounds} label="Breadboard: drag parts, drag between holes for a jumper, R rotates, Delete removes" onDown={down} onMove={move} onUp={up} onKey={key} background="var(--bg)">
  {#each model.boards as b (b.id)}
    <g class="board" class:dim={dimmed(b.origin, filter)}>
      <rect x={b.x} y={b.y} width={b.w} height={b.h} rx="0.4" class="bbody" />
      {#if b.kind !== "mini"}
        {#each [0.4, 2.6, 16.4, 18.6] as y, i (i)}
          <line x1={b.x + 1} y1={b.y + y} x2={b.x + b.w - 1} y2={b.y + y} class={i % 2 ? "rail-n" : "rail-p"} />
        {/each}
      {/if}
      <rect x={b.x + 0.5} y={b.y + (b.kind === "mini" ? 6.1 : 9.1)} width={b.w - 1} height="0.8" class="channel" />
      {#each b.holes as h (h.id)}
        <rect x={h.x - 0.2} y={h.y - 0.2} width="0.4" height="0.4" rx="0.05" class="hole" class:lit={lit.has(`${b.id}:${h.id}`)} />
      {/each}
      <text x={b.x + 0.3} y={b.y - 0.5} class="tag">{b.id} · {b.kind}</text>
    </g>
  {/each}
  {#each model.parts as p (p.reference)}
    {@const dx = drag?.ref === p.reference ? drag.delta[0] : 0}
    {@const dy = drag?.ref === p.reference ? drag.delta[1] : 0}
    {@const labels = pinNames ? pinLabels(p) : []}
    {@const tall = p.bounds[3] - p.bounds[1] > p.bounds[2] - p.bounds[0]}
    <g transform="translate({dx} {dy})" class="part" class:sel={selected === p.reference} class:mark={marked.has(p.reference)} class:dim={dimmed(p.origin, filter)}>
      <!-- With pin names printed, the big centre label would sit on top of them: a slim name runs down the middle instead. -->
      <Shapes shapes={labels.length ? p.body.filter((b) => b.t !== "text") : p.body} ink="var(--fg)" />
      {#if labels.length}
        {@const c = [(p.bounds[0] + p.bounds[2]) / 2, (p.bounds[1] + p.bounds[3]) / 2]}
        <text x={c[0]} y={c[1]} class="partname" text-anchor="middle" dominant-baseline="middle" transform={tall ? `rotate(-90 ${c[0]} ${c[1]})` : undefined}>{p.reference} · {p.name}</text>
        {#each labels as l (l.num)}
          <text x={l.at[0]} y={l.at[1]} class="pinlbl" class:litlbl={lit.has(`${p.reference}.${l.num}`)} text-anchor={l.anchor} dominant-baseline="middle" transform={l.vertical ? `rotate(-90 ${l.at[0]} ${l.at[1]})` : undefined}>{l.text}</text>
        {/each}
      {/if}
      {#each p.pins as q (q.num)}
        <circle cx={q.x} cy={q.y} r="0.17" class="pin" class:lit={lit.has(`${p.reference}.${q.num}`)} class:float={!q.hole}><title>{p.reference}.{q.name} ({q.num}){q.net && !q.net.startsWith("~") ? ` · ${q.net}` : ""}</title></circle>
      {/each}
      {#if selected === p.reference || marked.has(p.reference)}
        <rect x={p.bounds[0] - 0.3} y={p.bounds[1] - 0.3} width={p.bounds[2] - p.bounds[0] + 0.6} height={p.bounds[3] - p.bounds[1] + 0.6} class="selbox" />
      {/if}
      {#if badges}
        <text x={p.bounds[0]} y={p.bounds[1] - 0.45} class="badge o-{p.origin.kind}">{p.reference} · {badge(p.origin)}</text>
      {/if}
    </g>
  {/each}
  {#each model.wires as w (w.id)}
    <g class:dim={dimmed(w.origin, filter)} class:lit={lit.has(w.id)}>
      <line x1={w.a[0]} y1={w.a[1]} x2={w.b[0]} y2={w.b[1]} stroke={WIRE_HEX[w.color] ?? "#888"} class="wire"><title>{w.id}: {w.from} → {w.to} ({w.color}) · {badge(w.origin)}</title></line>
      <circle cx={w.a[0]} cy={w.a[1]} r="0.2" class="end" />
      <circle cx={w.b[0]} cy={w.b[1]} r="0.2" class="end" />
    </g>
  {/each}
  {#each model.ratsnest as r, i (i)}
    <line x1={r.a[0]} y1={r.a[1]} x2={r.b[0]} y2={r.b[1]} class="rat"><title>unrouted: {r.net}</title></line>
  {/each}
  {#if wire}
    <line x1={wire.from.x} y1={wire.from.y} x2={wire.to[0]} y2={wire.to[1]} stroke={WIRE_HEX[wireColor]} class="wire ghost" />
  {/if}
  {#if placing && ghostAt}
    <circle cx={ghostAt[0]} cy={ghostAt[1]} r="0.35" class="ghostpin" />
  {/if}
</Stage>

<style>
  .bbody {
    fill: #f3f1ea;
    stroke: #c9c4b5;
    stroke-width: 0.08;
  }
  .rail-p {
    stroke: #d1242f;
    stroke-width: 0.08;
  }
  .rail-n {
    stroke: #0969da;
    stroke-width: 0.08;
  }
  .channel {
    fill: #e2ded2;
  }
  .hole {
    fill: #3b3b3b;
  }
  .hole.lit {
    fill: var(--accent);
    transform-box: fill-box;
  }
  .tag {
    font-size: 0.7px;
    fill: var(--fg-dim);
    font-family: var(--sans);
  }
  .pinlbl {
    font-size: 0.42px;
    font-family: var(--mono);
    fill: #e8eef5;
    paint-order: stroke;
    stroke: rgb(0 0 0 / 0.55);
    stroke-width: 0.08px;
    pointer-events: none;
    user-select: none;
  }
  .partname {
    font-size: 0.55px;
    font-family: var(--sans);
    font-weight: 600;
    fill: #f5f5f5;
    opacity: 0.85;
    pointer-events: none;
    user-select: none;
  }
  .pinlbl.litlbl {
    fill: var(--accent);
  }
  .pin {
    fill: #b8b8b8;
    stroke: #555;
    stroke-width: 0.03;
  }
  .pin.float {
    fill: var(--amber, #f59e0b);
  }
  .pin.lit {
    fill: var(--accent);
  }
  .wire {
    stroke-width: 0.3;
    stroke-linecap: round;
  }
  .lit .wire {
    stroke-width: 0.45;
  }
  .wire.ghost {
    opacity: 0.7;
    stroke-dasharray: 0.4 0.3;
  }
  .end {
    fill: #9a9a9a;
  }
  .rat {
    stroke: var(--red);
    stroke-width: 0.08;
    stroke-dasharray: 0.3 0.25;
  }
  .part {
    cursor: grab;
  }
  .selbox {
    fill: none;
    stroke: var(--accent);
    stroke-width: 0.08;
    stroke-dasharray: 0.3 0.2;
  }
  .mark .selbox {
    stroke: var(--red);
  }
  .badge {
    font-size: 0.6px;
    font-family: var(--sans);
    fill: var(--fg-dim);
    pointer-events: none;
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
  .ghostpin {
    fill: none;
    stroke: var(--accent);
    stroke-width: 0.1;
  }
</style>
