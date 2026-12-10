<script lang="ts">
  import { tick } from "svelte";
  import { fitView, toWorld, wheelFactor, zoomAt, type Viewport } from "../../plans/canvas";
  import { CATEGORY_VAR, NODE_MIME, inputPorts, isLoopBack, nodeTitle, outputPorts, spec } from "../../flow/catalog";
  import { badge, preview, type RunView } from "../../flow/debug";
  import { edgePath, edgePoints, nodeHeight, nodeRect, wire, HEAD_H, NODE_W, PORT_H, type Cubic } from "../../flow/geometry";
  import { allNodes, connect, edgeKey, findNode, moveNode, parsePort, removeNode, disconnect } from "../../flow/graph";
  import type { Flow, FlowEdge, FlowNode, Problem } from "../../flow/types";

  // The node view: an infinite canvas (drag empty space or the middle button
  // to pan, wheel to zoom), nodes you drag by their body, wires you draw from
  // an output port (right) to an input port (left). During a run each message
  // sends a pulse along its wire; hover a wire to peek at its last values.
  let {
    flow,
    run,
    selected,
    selectedEdge,
    breakpoints,
    problems,
    readonly = false,
    onchange,
    onselect,
    onselectedge,
    ondroptype,
    ontogglebreakpoint,
    aiNodes = new Set<string>(),
  }: {
    flow: Flow;
    run: RunView;
    selected: string | null;
    selectedEdge: string | null;
    breakpoints: Set<string>;
    problems: Problem[];
    readonly?: boolean;
    onchange: (f: Flow, commit: boolean) => void;
    onselect: (id: string | null) => void;
    onselectedge: (key: string | null) => void;
    ondroptype: (type: string, at: [number, number]) => void;
    ontogglebreakpoint: (id: string) => void;
    /** Nodes an AI builder added (🤖 badge; everything else was placed by hand). */
    aiNodes?: Set<string>;
  } = $props();

  let host: HTMLDivElement | undefined = $state();
  let vp = $state<Viewport>({ panX: 40, panY: 40, zoom: 1 });
  let fittedFor = "";
  let error = $state("");
  let peek = $state<{ key: string; x: number; y: number } | null>(null);

  type Gesture =
    | { kind: "pan"; sx: number; sy: number; px: number; py: number }
    | { kind: "move"; id: string; start: [number, number]; orig: [number, number]; moved: boolean }
    | { kind: "wire"; from: string; p0: [number, number]; at: [number, number] };
  let g = $state<Gesture | null>(null);

  const nodes = $derived(allNodes(flow));
  const byId = $derived(new Map(nodes.map((n) => [n.id, n])));
  const problemsAt = $derived.by(() => {
    const m = new Map<string, Problem[]>();
    for (const p of problems) if (p.at) m.set(p.at, [...(m.get(p.at) ?? []), p]);
    return m;
  });

  interface Wire {
    key: string;
    edge: FlowEdge;
    c: Cubic;
    d: string;
    loop: boolean;
  }
  const wires = $derived.by((): Wire[] => {
    const out: Wire[] = [];
    for (const e of flow.edges) {
      const a = parsePort(e.from);
      const b = parsePort(e.to);
      const na = byId.get(a.node);
      const nb = byId.get(b.node);
      if (!na || !nb) continue;
      const c = edgePoints(na, a.port ?? "", nb, b.port ?? "");
      out.push({ key: edgeKey(e), edge: e, c, d: edgePath(c), loop: isLoopBack(nb, b.port ?? "") });
    }
    return out;
  });

  $effect(() => {
    const id = flow.id;
    if (id !== fittedFor && host) {
      fittedFor = id;
      void tick().then(fit);
    }
  });

  export function fit(): void {
    if (!host) return;
    const r = host.getBoundingClientRect();
    vp = fitView(nodes.map(nodeRect), r.width, r.height, 48);
  }

  export function center(): [number, number] {
    if (!host) return [80, 80];
    const r = host.getBoundingClientRect();
    const [x, y] = toWorld(vp, r.width / 2 - NODE_W / 2, r.height / 2 - 40);
    return [Math.round(x), Math.round(y)];
  }

  function local(e: { clientX: number; clientY: number }): [number, number] {
    const r = host!.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  }
  const world = (e: { clientX: number; clientY: number }): [number, number] => {
    const [sx, sy] = local(e);
    return toWorld(vp, sx, sy);
  };

  function onDown(e: PointerEvent): void {
    const t = e.target as HTMLElement;
    if (t.closest(".node, .hit, .peek, button, input, select, textarea")) return;
    host?.focus();
    if (e.button !== 0 && e.button !== 1) return;
    host?.setPointerCapture(e.pointerId);
    g = { kind: "pan", sx: e.clientX, sy: e.clientY, px: vp.panX, py: vp.panY };
    onselect(null);
    onselectedge(null);
  }

  function startMove(e: PointerEvent, n: FlowNode): void {
    if ((e.target as HTMLElement).closest(".port, .bp-toggle")) return;
    if (e.button !== 0) return;
    e.stopPropagation();
    onselect(n.id);
    onselectedge(null);
    if (readonly) return;
    host?.setPointerCapture(e.pointerId);
    g = { kind: "move", id: n.id, start: world(e), orig: [n.position[0], n.position[1]], moved: false };
  }

  function startWire(e: PointerEvent, n: FlowNode, port: string, p0: [number, number]): void {
    if (e.button !== 0 || readonly) return;
    e.stopPropagation();
    e.preventDefault();
    host?.setPointerCapture(e.pointerId);
    g = { kind: "wire", from: `${n.id}.${port}`, p0, at: world(e) };
  }

  function onMove(e: PointerEvent): void {
    if (!g) return;
    if (g.kind === "pan") {
      vp = { ...vp, panX: g.px + e.clientX - g.sx, panY: g.py + e.clientY - g.sy };
    } else if (g.kind === "move") {
      const [wx, wy] = world(e);
      const dx = wx - g.start[0];
      const dy = wy - g.start[1];
      if (!g.moved && Math.hypot(dx, dy) < 3) return;
      g.moved = true;
      onchange(moveNode(flow, g.id, [g.orig[0] + dx, g.orig[1] + dy]), false);
    } else {
      g.at = world(e);
    }
  }

  function onUp(e: PointerEvent): void {
    if (!g) return;
    const done = g;
    g = null;
    if (done.kind === "move" && done.moved) onchange(flow, true);
    if (done.kind === "wire") {
      const el = document.elementFromPoint(e.clientX, e.clientY) as HTMLElement | null;
      const target = el?.closest("[data-in]")?.getAttribute("data-in") ?? el?.closest(".node")?.getAttribute("data-node");
      if (target && target !== parsePort(done.from).node) tryConnect(done.from, target);
    }
  }

  function tryConnect(from: string, to: string): void {
    try {
      onchange(connect(flow, from, to), true);
      error = "";
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
      setTimeout(() => (error = ""), 4000);
    }
  }

  function onWheel(e: WheelEvent): void {
    e.preventDefault();
    const [sx, sy] = local(e);
    vp = zoomAt(vp, sx, sy, wheelFactor(e.deltaY));
  }

  function onKey(e: KeyboardEvent): void {
    if ((e.target as HTMLElement).closest("input, textarea, select")) return;
    if (e.key === "f" || e.key === "F") {
      fit();
      e.preventDefault();
    } else if (e.key === "+" || e.key === "=") {
      vp = zoomAt(vp, host!.clientWidth / 2, host!.clientHeight / 2, 1.2);
    } else if (e.key === "-") {
      vp = zoomAt(vp, host!.clientWidth / 2, host!.clientHeight / 2, 1 / 1.2);
    } else if ((e.key === "Delete" || e.key === "Backspace") && !readonly) {
      if (selectedEdge) {
        const w = wires.find((x) => x.key === selectedEdge);
        if (w) onchange(disconnect(flow, w.edge), true);
        onselectedge(null);
        e.preventDefault();
      } else if (selected && findNode(flow, selected)) {
        onchange(removeNode(flow, selected), true);
        onselect(null);
        e.preventDefault();
      }
    } else if (e.key === "Escape") {
      onselect(null);
      onselectedge(null);
      g = null;
    }
  }

  function nodeKey(e: KeyboardEvent, n: FlowNode): void {
    const step = e.shiftKey ? 50 : 10;
    const d: Record<string, [number, number]> = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] };
    if (d[e.key] && !readonly) {
      e.preventDefault();
      e.stopPropagation();
      onchange(moveNode(flow, n.id, [n.position[0] + d[e.key][0], n.position[1] + d[e.key][1]]), true);
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onselect(n.id);
    } else if (e.key === "b" || e.key === "B") {
      ontogglebreakpoint(n.id);
    }
  }

  function wireKey(e: KeyboardEvent, w: Wire): void {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onselectedge(w.key);
    }
  }

  function onDragOver(e: DragEvent): void {
    if (e.dataTransfer?.types.includes(NODE_MIME)) {
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
    }
  }

  function onDrop(e: DragEvent): void {
    const type = e.dataTransfer?.getData(NODE_MIME);
    if (!type) return;
    e.preventDefault();
    const [x, y] = world(e);
    ondroptype(type, [Math.round(x - 30), Math.round(y - 15)]);
  }

  const tempPath = $derived(g?.kind === "wire" ? edgePath(wire(g.p0, g.at)) : "");
  const peekEdge = $derived(peek ? run.edges[peek.key] : undefined);
  const stateOf = (id: string) => run.nodes[id]?.state ?? "idle";
  const time = (ms: number) => new Date(ms).toLocaleTimeString();
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (the canvas takes focus for its keyboard shortcuts; nodes and wires are focusable buttons) -->
<div
  class="canvas"
  bind:this={host}
  role="application"
  aria-roledescription="flow canvas"
  aria-label="Flow canvas: Tab to a node, arrows move it, Delete removes, B toggles a breakpoint, F fits the view"
  tabindex="0"
  style="background-size: {24 * vp.zoom}px {24 * vp.zoom}px; background-position: {vp.panX}px {vp.panY}px"
  onpointerdown={onDown}
  onpointermove={onMove}
  onpointerup={onUp}
  onpointercancel={() => (g = null)}
  onwheel={onWheel}
  onkeydown={onKey}
  ondragover={onDragOver}
  ondrop={onDrop}
>
  <div class="world" style="transform: translate({vp.panX}px, {vp.panY}px) scale({vp.zoom})">
    <svg class="wires" aria-hidden="false">
      {#each wires as w (w.key)}
        {@const used = run.edges[w.key]}
        <path
          class="hit"
          d={w.d}
          role="button"
          tabindex="0"
          aria-label="Wire {w.edge.from} to {w.edge.to}{used ? `, ${used.samples.length} recent values` : ''}"
          onclick={(e) => {
            e.stopPropagation();
            onselectedge(w.key);
            onselect(null);
          }}
          onkeydown={(e) => wireKey(e, w)}
          onpointerenter={(e) => {
            const [sx, sy] = local(e);
            peek = { key: w.key, x: sx, y: sy };
          }}
          onpointerleave={() => (peek = null)}
        />
        <path class="wire" class:loop={w.loop} class:used={!!used} class:sel={selectedEdge === w.key} d={w.d} />
        {#if used && used.pulse > 0}
          {#key used.pulse}
            <circle class="pulse" r="5">
              <animateMotion dur="0.8s" fill="freeze" path={w.d} />
              <animate attributeName="opacity" values="1;1;0" dur="0.8s" fill="freeze" />
            </circle>
          {/key}
        {/if}
      {/each}
      {#if g?.kind === "wire"}
        <path class="wire temp" d={tempPath} />
      {/if}
    </svg>

    {#each nodes as n (n.id)}
      {@const s = spec(n.type)}
      {@const st = stateOf(n.id)}
      {@const stats = run.nodes[n.id]?.stats}
      {@const probs = problemsAt.get(n.id) ?? []}
      {@const ins = inputPorts(n)}
      {@const outs = outputPorts(n)}
      <div
        class="node {st}"
        class:selected={selected === n.id}
        class:trigger={s?.category === "trigger"}
        class:disabled={n.disabled}
        class:bad={probs.some((p) => p.severity === "error")}
        class:ai={s?.category === "ai"}
        style="left: {n.position[0]}px; top: {n.position[1]}px; width: {NODE_W}px; height: {nodeHeight(n)}px; --cat: {s ? CATEGORY_VAR[s.category] : 'var(--fg-faint)'}"
        data-node={n.id}
        role="button"
        tabindex="0"
        aria-pressed={selected === n.id}
        aria-label="{nodeTitle(n)} ({n.type}, {n.id}){st !== 'idle' ? `, ${st}` : ''}{breakpoints.has(n.id) ? ', breakpoint' : ''}{probs.length ? `, ${probs.length} problem(s)` : ''}"
        onpointerdown={(e) => startMove(e, n)}
        onkeydown={(e) => nodeKey(e, n)}
        onfocus={() => onselect(n.id)}
      >
        <div class="head" style="height: {HEAD_H}px">
          <button class="bp-toggle" class:on={breakpoints.has(n.id)} tabindex="-1" title={breakpoints.has(n.id) ? "Remove breakpoint (B)" : "Pause before this node (B)"} aria-label="Toggle breakpoint" onclick={(e) => { e.stopPropagation(); ontogglebreakpoint(n.id); }}></button>
          <span class="title">{nodeTitle(n)}</span>
          {#if s?.category === "ai"}<span class="aitag" title="AI node: asynchronous, its output is checked by code">AI</span>{/if}
          {#if aiNodes.has(n.id)}<span class="aitag" title="Added by an AI builder">🤖</span>{/if}
          <span class="ty">{n.id}</span>
        </div>
        {#each ins as p, i (p.name)}
          <span class="port in" class:loop={p.loop_back} style="top: {HEAD_H + PORT_H * (i + 0.5)}px" data-in="{n.id}.{p.name}" title="{p.name} ({p.type}){p.loop_back ? ': end of the body wires in here' : ''} — {p.about}"></span>
          <span class="pname in" style="top: {HEAD_H + PORT_H * i}px">{p.name}</span>
        {/each}
        {#each outs as port, i (port)}
          <span
            class="port out"
            style="top: {HEAD_H + PORT_H * (i + 0.5)}px"
            title="{port}: drag to an input to connect"
            role="presentation"
            onpointerdown={(e) => startWire(e, n, port, [n.position[0] + NODE_W, n.position[1] + HEAD_H + PORT_H * (i + 0.5)])}
          ></span>
          <span class="pname out" style="top: {HEAD_H + PORT_H * i}px">{port}</span>
        {/each}
        {#if stats && stats.runs > 0}
          <span class="badge" title="Runs {stats.runs}, total {stats.total_ms} ms{stats.errors ? `, ${stats.errors} error(s)` : ''}">{badge(stats)}</span>
        {/if}
        {#if run.nodes[n.id]?.error}<span class="err" title={run.nodes[n.id]?.error}>!</span>{/if}
      </div>
    {/each}
  </div>

  {#if peek && peekEdge && peekEdge.samples.length}
    <div class="peek" style="left: {peek.x + 12}px; top: {peek.y + 12}px" role="tooltip">
      {#each peekEdge.samples.slice(-3) as smp, i (i)}
        <div class="sample"><span class="t">{time(smp.at_ms)}</span> <code>{preview(smp.value, 160)}</code>{#if smp.truncated}<span class="faint"> (cut)</span>{/if}</div>
      {/each}
    </div>
  {/if}
  {#if error}<div class="toast" role="alert">{error}</div>{/if}
  {#if !nodes.length}
    <p class="empty">Drag a node from the palette, or start from a starter flow.</p>
  {/if}
  <div class="zoom" aria-hidden="true">{Math.round(vp.zoom * 100)}%</div>
</div>

<style>
  .canvas {
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    outline: none;
    background-color: var(--bg);
    background-image: radial-gradient(circle, var(--flow-grid) 1px, transparent 1.2px);
    cursor: grab;
    touch-action: none;
  }
  .canvas:focus-visible {
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .world {
    position: absolute;
    left: 0;
    top: 0;
    transform-origin: 0 0;
  }
  .wires {
    position: absolute;
    left: 0;
    top: 0;
    width: 1px;
    height: 1px;
    overflow: visible;
  }
  .wire {
    fill: none;
    stroke: var(--flow-wire);
    stroke-width: 2;
    pointer-events: none;
  }
  .wire.loop {
    stroke-dasharray: 6 4;
  }
  .wire.used {
    stroke: color-mix(in srgb, var(--flow-pulse) 60%, var(--flow-wire));
  }
  .wire.sel {
    stroke: var(--accent);
    stroke-width: 3;
  }
  .wire.temp {
    stroke: var(--accent);
    stroke-dasharray: 4 4;
  }
  .hit {
    fill: none;
    stroke: transparent;
    stroke-width: 14;
    cursor: pointer;
    pointer-events: stroke;
    outline: none;
  }
  .hit:focus-visible + .wire {
    stroke: var(--accent);
    stroke-width: 3;
  }
  .pulse {
    fill: var(--flow-pulse);
    pointer-events: none;
  }
  .node {
    position: absolute;
    box-sizing: border-box;
    background: var(--flow-node-bg);
    border: var(--flow-node-border, 1px) solid var(--border-strong);
    border-radius: var(--flow-radius, var(--radius));
    box-shadow: var(--flow-node-shadow, none);
    font-family: var(--flow-font, var(--ui-font));
    font-size: 12px;
    cursor: move;
    user-select: none;
  }
  .node.ai {
    border-color: color-mix(in srgb, var(--cat) 55%, var(--border-strong));
    border-style: dashed;
  }
  .node.selected {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .node:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .node.disabled {
    opacity: 0.5;
  }
  .node.bad {
    border-color: var(--red);
  }
  .node.running {
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--flow-pulse) 45%, transparent);
  }
  .node.error {
    border-color: var(--red);
    border-style: solid;
  }
  .node.paused,
  .node.waiting {
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent-2) 55%, transparent);
  }
  .node.done .head {
    background: color-mix(in srgb, var(--cat) 24%, var(--panel-2));
  }
  .head {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 8px 0 6px;
    background: color-mix(in srgb, var(--cat) 14%, var(--panel-2));
    border-bottom: 1px solid var(--border);
    border-left: 4px solid var(--cat);
    border-radius: var(--flow-radius, var(--radius)) var(--flow-radius, var(--radius)) 0 0;
    box-sizing: border-box;
  }
  .node.trigger .head {
    border-radius: 14px 14px 0 0;
  }
  .title {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex: 1;
  }
  .ty {
    font-family: var(--mono);
    font-size: 10px;
    color: var(--fg-faint);
  }
  .aitag {
    font-size: 9px;
    font-weight: 700;
    padding: 0 4px;
    border-radius: 3px;
    background: var(--cat);
    color: var(--on-accent);
  }
  .bp-toggle {
    min-height: 0;
    width: 10px;
    height: 10px;
    padding: 0;
    border-radius: 50%;
    border: 1px solid var(--border-strong);
    background: transparent;
  }
  .bp-toggle.on {
    background: var(--red);
    border-color: var(--red);
  }
  .port {
    position: absolute;
    width: 11px;
    height: 11px;
    margin-top: -5.5px;
    border-radius: 50%;
    background: var(--panel);
    border: 2px solid var(--cat);
    box-sizing: border-box;
  }
  .port.in {
    left: -6px;
  }
  .port.in.loop {
    border-style: dotted;
    border-radius: 2px;
  }
  .port.out {
    right: -6px;
    cursor: crosshair;
  }
  .port.out:hover {
    background: var(--cat);
  }
  .pname {
    position: absolute;
    line-height: 22px;
    font-size: 11px;
    color: var(--fg-dim);
    pointer-events: none;
  }
  .pname.in {
    left: 9px;
  }
  .pname.out {
    right: 9px;
  }
  .badge {
    position: absolute;
    right: 6px;
    bottom: -18px;
    font-family: var(--mono);
    font-size: 10px;
    padding: 0 5px;
    border-radius: 8px;
    background: var(--panel-2);
    border: 1px solid var(--border);
    color: var(--fg-dim);
    white-space: nowrap;
  }
  .err {
    position: absolute;
    left: -8px;
    top: -8px;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: var(--red);
    color: #fff;
    font-weight: 700;
    font-size: 11px;
    text-align: center;
    line-height: 16px;
  }
  .peek {
    position: absolute;
    max-width: 360px;
    padding: 6px 8px;
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
    font-size: 11px;
    z-index: 5;
    pointer-events: none;
  }
  .sample code {
    font-family: var(--mono);
    word-break: break-all;
  }
  .sample .t {
    color: var(--fg-faint);
  }
  .toast {
    position: absolute;
    left: 50%;
    bottom: 14px;
    transform: translateX(-50%);
    padding: 6px 12px;
    background: color-mix(in srgb, var(--red) 18%, var(--panel));
    color: var(--err-fg);
    border: 1px solid var(--red);
    border-radius: var(--radius);
    font-size: 12px;
  }
  .empty {
    position: absolute;
    inset: 40% 0 auto;
    text-align: center;
    color: var(--fg-faint);
  }
  .zoom {
    position: absolute;
    right: 8px;
    bottom: 6px;
    font-size: 10px;
    color: var(--fg-faint);
  }
  .faint {
    color: var(--fg-faint);
  }
  @media (prefers-reduced-motion: reduce) {
    .pulse {
      display: none;
    }
  }
</style>
