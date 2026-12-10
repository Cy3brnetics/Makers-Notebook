<script lang="ts">
  // Graph of pages (nodes) and links (edges) across sources: seeded force
  // layout on a canvas, coloured by source, filter by source/tag/folder,
  // hover highlights neighbours, click opens, drag pins, wheel zooms.
  // Keyboard: type in "Find" + Enter to focus a page, arrows pan, +/- zoom, F fits.
  import { onDestroy, onMount } from "svelte";
  import { errorText } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import { adjacency, bounds, colorFor, createSim, hash, hitTest, radiusFor, tick, type Sim } from "../../wiki/graph";
  import type { Graph, PageRef } from "../../wiki/types";

  let { project, onopen }: { project: string | null; onopen: (r: PageRef) => void } = $props();

  let graph = $state<Graph | null>(null);
  /** Every source seen unfiltered, for the legend toggles. */
  let allSources = $state<[string, string][]>([]);
  let error = $state("");
  let tag = $state("");
  let folder = $state("");
  let missing = $state(false);
  let off = $state<Record<string, boolean>>({});
  let find = $state("");
  let hover = $state(-1);
  let focusNode = $state(-1);
  let canvas: HTMLCanvasElement | undefined = $state();
  let wrap: HTMLDivElement | undefined = $state();
  let sim: Sim | null = null;
  let adj: Set<number>[] = [];
  let raf = 0;
  let view = { x: 0, y: 0, z: 1 };
  let drag: { kind: "pan" | "node"; i: number; sx: number; sy: number; vx: number; vy: number; moved: boolean } | null = null;
  let colors = $state({ fg: "#ddd", dim: "#888", line: "#555", bg: "#111", accent: "#4af", dark: true });

  async function load(): Promise<void> {
    try {
      const filtering = Object.values(off).some(Boolean);
      const sources = allSources.map((s) => s[0]).filter((s) => !off[s]);
      graph = await wikiApi.graph({ sources: filtering ? sources : [], tag: tag.trim() || null, folder: folder.trim() || null, include_missing: missing }, project);
      if (!filtering) {
        const known = new Map(allSources);
        for (const [id, name] of graph.sources) known.set(id, name);
        allSources = [...known];
      }
      error = "";
      const seed = hash(graph.nodes.map((n) => n.id).join("|"));
      sim = createSim(graph.nodes.length, graph.edges, seed, 36);
      adj = adjacency(graph.nodes.length, graph.edges);
      // Warm up off-screen so the first frame is not a hairball.
      for (let i = 0; i < Math.min(120, 40000 / Math.max(1, graph.nodes.length)); i++) tick(sim);
      fit();
      loop();
    } catch (e) {
      error = errorText(e);
    }
  }

  function readColors(): void {
    if (!canvas) return;
    const cs = getComputedStyle(canvas);
    const v = (n: string, d: string) => cs.getPropertyValue(n).trim() || d;
    const bg = v("--bg", "#111");
    const m = bg.match(/^#?([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})/i);
    const lum = m ? (parseInt(m[1], 16) * 0.3 + parseInt(m[2], 16) * 0.59 + parseInt(m[3], 16) * 0.11) / 255 : 0;
    colors = { fg: v("--fg", "#ddd"), dim: v("--fg-dim", "#888"), line: v("--border-strong", v("--border", "#555")), bg, accent: v("--accent", "#4af"), dark: lum < 0.5 };
  }

  function fit(): void {
    if (!sim || !canvas) return;
    const [a, b, c, d] = bounds(sim);
    const w = canvas.clientWidth || 600;
    const h = canvas.clientHeight || 400;
    view.z = Math.min(2, 0.9 * Math.min(w / Math.max(60, c - a), h / Math.max(60, d - b)));
    view.x = -(a + c) / 2;
    view.y = -(b + d) / 2;
  }

  const toScreen = (x: number, y: number, w: number, h: number) => [(x + view.x) * view.z + w / 2, (y + view.y) * view.z + h / 2];
  const toWorld = (sx: number, sy: number) => {
    const w = canvas!.clientWidth;
    const h = canvas!.clientHeight;
    return [(sx - w / 2) / view.z - view.x, (sy - h / 2) / view.z - view.y];
  };

  function draw(): void {
    if (!canvas || !sim || !graph) return;
    const dpr = window.devicePixelRatio || 1;
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(h * dpr);
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    const hi = hover >= 0 ? hover : focusNode;
    const near = hi >= 0 ? adj[hi] : null;
    // Edges.
    ctx.lineWidth = 1;
    for (const [a, b] of sim.edges) {
      const lit = hi >= 0 && (a === hi || b === hi);
      ctx.strokeStyle = lit ? colors.accent : colors.line;
      ctx.globalAlpha = hi >= 0 && !lit ? 0.15 : lit ? 0.95 : 0.5;
      const [x1, y1] = toScreen(sim.x[a], sim.y[a], w, h);
      const [x2, y2] = toScreen(sim.x[b], sim.y[b], w, h);
      ctx.beginPath();
      ctx.moveTo(x1, y1);
      ctx.lineTo(x2, y2);
      ctx.stroke();
    }
    // Nodes.
    const showLabels = view.z > 0.8 || graph.nodes.length < 80;
    ctx.font = "11px system-ui, sans-serif";
    for (let i = 0; i < sim.n; i++) {
      const n = graph.nodes[i];
      const [x, y] = toScreen(sim.x[i], sim.y[i], w, h);
      if (x < -20 || y < -20 || x > w + 20 || y > h + 20) continue;
      const dimmed = hi >= 0 && i !== hi && !near?.has(i);
      ctx.globalAlpha = dimmed ? 0.2 : 1;
      const r = radiusFor(n.degree) * Math.max(0.6, Math.min(1.6, view.z));
      ctx.beginPath();
      ctx.arc(x, y, r, 0, Math.PI * 2);
      if (n.missing) {
        ctx.strokeStyle = colors.dim;
        ctx.setLineDash([2, 2]);
        ctx.stroke();
        ctx.setLineDash([]);
      } else {
        ctx.fillStyle = colorFor(n.source, colors.dark);
        ctx.fill();
      }
      if (i === hi) {
        ctx.strokeStyle = colors.accent;
        ctx.lineWidth = 2;
        ctx.stroke();
        ctx.lineWidth = 1;
      }
      if ((showLabels && !dimmed) || i === hi || near?.has(i)) {
        ctx.fillStyle = colors.fg;
        ctx.fillText(n.title, x + r + 3, y + 3);
      }
    }
    ctx.globalAlpha = 1;
  }

  function loop(): void {
    cancelAnimationFrame(raf);
    const step = () => {
      if (!sim) return;
      if (sim.alpha > 0) tick(sim);
      draw();
      if (sim.alpha > 0 || drag) raf = requestAnimationFrame(step);
    };
    raf = requestAnimationFrame(step);
  }

  function pos(e: PointerEvent | WheelEvent): [number, number] {
    const r = canvas!.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  }

  function onDown(e: PointerEvent): void {
    if (!sim) return;
    const [sx, sy] = pos(e);
    const [wx, wy] = toWorld(sx, sy);
    const i = hitTest(sim, wx, wy, 10 / view.z);
    canvas!.setPointerCapture(e.pointerId);
    drag = { kind: i >= 0 ? "node" : "pan", i, sx, sy, vx: view.x, vy: view.y, moved: false };
    if (i >= 0) sim.pinned[i] = 1;
  }

  function onMove(e: PointerEvent): void {
    if (!sim || !canvas) return;
    const [sx, sy] = pos(e);
    if (drag) {
      if (Math.abs(sx - drag.sx) + Math.abs(sy - drag.sy) > 3) drag.moved = true;
      if (drag.kind === "pan") {
        view.x = drag.vx + (sx - drag.sx) / view.z;
        view.y = drag.vy + (sy - drag.sy) / view.z;
      } else {
        const [wx, wy] = toWorld(sx, sy);
        sim.x[drag.i] = wx;
        sim.y[drag.i] = wy;
        sim.alpha = Math.max(sim.alpha, 0.3);
      }
      loop();
      return;
    }
    const [wx, wy] = toWorld(sx, sy);
    const i = hitTest(sim, wx, wy, 10 / view.z);
    if (i !== hover) {
      hover = i;
      canvas.style.cursor = i >= 0 ? "pointer" : "grab";
      draw();
    }
  }

  function onUp(e: PointerEvent): void {
    if (!drag || !sim || !graph) return;
    const d = drag;
    drag = null;
    if (d.kind === "node") {
      if (!d.moved) {
        sim.pinned[d.i] = 0;
        const n = graph.nodes[d.i];
        if (!n.missing) onopen({ source: n.source, path: n.path });
      }
    }
    canvas?.releasePointerCapture(e.pointerId);
  }

  function onWheel(e: WheelEvent): void {
    e.preventDefault();
    const [sx, sy] = pos(e);
    const [wx, wy] = toWorld(sx, sy);
    view.z = Math.max(0.05, Math.min(6, view.z * (e.deltaY < 0 ? 1.15 : 1 / 1.15)));
    const [nx, ny] = toWorld(sx, sy);
    view.x += nx - wx;
    view.y += ny - wy;
    draw();
  }

  function onKey(e: KeyboardEvent): void {
    const pan = 40 / view.z;
    if (e.key === "ArrowLeft") view.x += pan;
    else if (e.key === "ArrowRight") view.x -= pan;
    else if (e.key === "ArrowUp") view.y += pan;
    else if (e.key === "ArrowDown") view.y -= pan;
    else if (e.key === "+" || e.key === "=") view.z = Math.min(6, view.z * 1.2);
    else if (e.key === "-") view.z = Math.max(0.05, view.z / 1.2);
    else if (e.key === "f" || e.key === "F") fit();
    else if (e.key === "Enter" && focusNode >= 0 && graph) {
      const n = graph.nodes[focusNode];
      if (!n.missing) onopen({ source: n.source, path: n.path });
    } else return;
    e.preventDefault();
    draw();
  }

  function findNode(e: KeyboardEvent): void {
    if (e.key !== "Enter" || !graph || !sim) return;
    const q = find.trim().toLowerCase();
    const i = graph.nodes.findIndex((n) => n.title.toLowerCase() === q) >= 0 ? graph.nodes.findIndex((n) => n.title.toLowerCase() === q) : graph.nodes.findIndex((n) => n.title.toLowerCase().includes(q));
    if (i < 0) return;
    focusNode = i;
    view.x = -sim.x[i];
    view.y = -sim.y[i];
    view.z = Math.max(view.z, 1.2);
    draw();
    canvas?.focus();
  }

  let ro: ResizeObserver | undefined;
  onMount(() => {
    readColors();
    void load();
    ro = new ResizeObserver(() => draw());
    if (wrap) ro.observe(wrap);
  });
  onDestroy(() => {
    cancelAnimationFrame(raf);
    ro?.disconnect();
  });
</script>

<div class="gv">
  <div class="tools row">
    <input placeholder="Find page…" bind:value={find} onkeydown={findNode} aria-label="Find a page in the graph" />
    <input placeholder="#tag" bind:value={tag} onchange={load} aria-label="Filter by tag" class="short" />
    <input placeholder="folder/" bind:value={folder} onchange={load} aria-label="Filter by folder" class="short" />
    <label class="chk"><input type="checkbox" bind:checked={missing} onchange={load} /> missing pages</label>
    <button class="ghost" onclick={() => { fit(); draw(); }} title="Fit (F)">Fit</button>
    {#if graph}<span class="faint small">{graph.nodes.length} pages · {graph.edges.length} links</span>{/if}
  </div>
  {#if allSources.length > 1}
    <div class="legend row">
      {#each allSources as [id, name] (id)}
        <label class="chk" title="Show or hide {name}">
          <input type="checkbox" checked={!off[id]} onchange={(e) => { off[id] = !(e.target as HTMLInputElement).checked; void load(); }} />
          <span class="dot" style="background: {colorFor(id, colors.dark)}"></span>{name}
        </label>
      {/each}
    </div>
  {/if}
  {#if error}<p class="notice err">{error}</p>{/if}
  <div class="canvas-wrap" bind:this={wrap}>
    <canvas
      bind:this={canvas}
      tabindex="0"
      aria-label="Wiki link graph. Use Find to select a page, arrows to pan, plus and minus to zoom, Enter to open."
      onpointerdown={onDown}
      onpointermove={onMove}
      onpointerup={onUp}
      onpointerleave={() => { hover = -1; draw(); }}
      onwheel={onWheel}
      onkeydown={onKey}
    ></canvas>
    {#if hover >= 0 && graph}
      {@const n = graph.nodes[hover]}
      <div class="tip">{n.title}<br /><span class="faint">{n.project ?? n.source} · {n.path}{n.missing ? " (missing)" : ""} · {n.degree} links</span></div>
    {/if}
  </div>
</div>

<style>
  .gv {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
  }
  .tools,
  .legend {
    padding: 6px 8px;
    border-bottom: 1px solid var(--border);
    font-size: 12px;
  }
  .short {
    width: 90px;
  }
  .chk {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .dot {
    width: 9px;
    height: 9px;
    border-radius: 50%;
    display: inline-block;
  }
  .canvas-wrap {
    position: relative;
    flex: 1;
    min-height: 240px;
  }
  canvas {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    cursor: grab;
    background: var(--bg);
  }
  canvas:focus-visible {
    outline: 1px solid var(--accent);
  }
  .tip {
    position: absolute;
    left: 8px;
    bottom: 8px;
    background: var(--panel);
    border: 1px solid var(--border);
    padding: 4px 8px;
    font-size: 12px;
    border-radius: var(--radius);
    pointer-events: none;
  }
  .small {
    font-size: 11px;
  }
</style>
