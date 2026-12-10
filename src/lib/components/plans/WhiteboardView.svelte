<script lang="ts">
  import { tick } from "svelte";
  import { plansApi, type Canvas, type CanvasEdge, type CanvasEdit, type CanvasNode } from "../../plansapi";
  import {
    drawOrder,
    edgeLine,
    finishStroke,
    fitView,
    hitTest,
    inkHex,
    INKS,
    inMarquee,
    pathD,
    STICKY_COLORS,
    stickyFill,
    strokePoints,
    toWorld,
    wheelFactor,
    zoomAt,
    type Viewport,
  } from "../../plans/canvas";
  import { ownerBadge } from "../../plans/kanban";
  import { errorText, toast } from "../../state.svelte";

  // Infinite whiteboard over a plan: step cards (the plan's steps), sticky
  // notes, freehand strokes, links, images and frames, with arrows between
  // them. Every change is a CanvasEdit; the plan database stays the one source
  // of truth (steps moved here keep their position for the next visit).
  let { planId, version, onPick, onUndo }: { planId: string; version: number; onPick: (n: number) => void; onUndo: () => Promise<void> } = $props();

  type Tool = "select" | "pen" | "sticky" | "connect" | "link" | "image";
  const TOOLS: { id: Tool; label: string; key: string; help: string }[] = [
    { id: "select", label: "Select", key: "V", help: "Select, move and resize (drag empty space to select several)" },
    { id: "pen", label: "Pen", key: "P", help: "Draw freehand" },
    { id: "sticky", label: "Sticky", key: "N", help: "Click to add a sticky note" },
    { id: "connect", label: "Arrow", key: "C", help: "Drag from one item to another to connect them" },
    { id: "link", label: "Link", key: "L", help: "Click to add a link" },
    { id: "image", label: "Image", key: "I", help: "Click to add an image by URL" },
  ];

  let canvas = $state.raw<Canvas>({ nodes: [], edges: [] });
  let error = $state("");
  let vp = $state<Viewport>({ panX: 40, panY: 40, zoom: 1 });
  let tool = $state<Tool>("select");
  let ink = $state<string>("black");
  let penWidth = $state(2);
  let stickyColor = $state<string>("yellow");
  let selection = $state<Set<string>>(new Set());
  let selEdge = $state<CanvasEdge | null>(null);
  let editing = $state<{ id: string; text: string } | null>(null);
  let host: HTMLDivElement | undefined = $state();
  let spaceDown = $state(false);
  let fittedFor = "";
  let pendingSelectNew = false;

  const byId = $derived(new Map(canvas.nodes.map((n) => [n.id, n])));
  const ordered = $derived(drawOrder(canvas.nodes));

  async function load(): Promise<void> {
    try {
      const before = new Set(canvas.nodes.map((n) => n.id));
      canvas = await plansApi.whiteboard(planId);
      error = "";
      selection = new Set([...selection].filter((id) => canvas.nodes.some((n) => n.id === id)));
      if (pendingSelectNew) {
        pendingSelectNew = false;
        const fresh = canvas.nodes.filter((n) => !before.has(n.id) && n.kind !== "stroke");
        const last = fresh[fresh.length - 1];
        if (last) {
          selection = new Set([last.id]);
          if (last.kind === "sticky") startEdit(last);
        }
      }
      if (fittedFor !== planId) {
        fittedFor = planId;
        await tick();
        fit();
      }
    } catch (e) {
      error = errorText(e);
    }
  }

  $effect(() => {
    void planId;
    void version;
    void load();
  });

  function fit(): void {
    if (!host) return;
    const r = host.getBoundingClientRect();
    vp = fitView(canvas.nodes.map((n) => n.rect), r.width, r.height);
  }

  async function edit(...edits: CanvasEdit[]): Promise<boolean> {
    let ok = true;
    for (const e of edits) {
      try {
        await plansApi.canvasEdit(planId, e);
      } catch (err) {
        ok = false;
        toast(errorText(err), "error", 7000);
        break;
      }
    }
    await load();
    return ok;
  }

  // ---- coordinates
  function local(e: { clientX: number; clientY: number }): [number, number] {
    const r = host!.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  }
  const world = (e: { clientX: number; clientY: number }): [number, number] => {
    const [sx, sy] = local(e);
    return toWorld(vp, sx, sy);
  };

  // ---- pointer interaction
  type Gesture =
    | { kind: "pan"; sx: number; sy: number; px: number; py: number }
    | { kind: "marquee"; a: [number, number]; b: [number, number]; add: boolean }
    | { kind: "move"; start: [number, number]; orig: Map<string, { x: number; y: number }>; moved: boolean }
    | { kind: "resize"; id: string; start: [number, number]; w: number; h: number }
    | { kind: "pen"; pts: [number, number][] }
    | { kind: "connect"; from: string; at: [number, number] };
  let g = $state<Gesture | null>(null);

  function onDown(e: PointerEvent): void {
    if (editing || (e.target as HTMLElement).closest("textarea, input, button, .toolbar")) return;
    host?.focus();
    host?.setPointerCapture(e.pointerId);
    const [wx, wy] = world(e);
    if (e.button === 1 || spaceDown) {
      g = { kind: "pan", sx: e.clientX, sy: e.clientY, px: vp.panX, py: vp.panY };
      return;
    }
    if (e.button !== 0) return;
    const handle = (e.target as HTMLElement).closest<HTMLElement>("[data-resize]");
    if (handle) {
      const n = byId.get(handle.dataset.resize!);
      if (n) g = { kind: "resize", id: n.id, start: [wx, wy], w: n.rect.w, h: n.rect.h };
      return;
    }
    const hit = hitTest(canvas.nodes, wx, wy, vp.zoom);
    switch (tool) {
      case "pen":
        g = { kind: "pen", pts: [local(e)] };
        return;
      case "sticky":
        pendingSelectNew = true;
        void edit({ edit: "add_sticky", x: Math.round(wx - 80), y: Math.round(wy - 60), text: "", color: stickyColor });
        tool = "select";
        return;
      case "link": {
        const url = prompt("Link URL:", "https://");
        if (url && url.trim() && url.trim() !== "https://") void edit({ edit: "add_link", x: Math.round(wx), y: Math.round(wy), url: url.trim() });
        tool = "select";
        return;
      }
      case "image": {
        const src = prompt("Image URL (https:// or data:) or a project path:", "");
        if (src && src.trim()) void edit({ edit: "add_image", x: Math.round(wx), y: Math.round(wy), w: 240, h: 160, src: src.trim() });
        tool = "select";
        return;
      }
      case "connect":
        if (hit) g = { kind: "connect", from: hit.id, at: [wx, wy] };
        return;
    }
    // select tool
    selEdge = null;
    if (hit) {
      if (e.shiftKey) {
        const s = new Set(selection);
        if (s.has(hit.id)) s.delete(hit.id);
        else s.add(hit.id);
        selection = s;
      } else if (!selection.has(hit.id)) selection = new Set([hit.id]);
      const orig = new Map([...selection].flatMap((id) => {
        const n = byId.get(id);
        return n ? [[id, { x: n.rect.x, y: n.rect.y }] as const] : [];
      }));
      g = { kind: "move", start: [wx, wy], orig, moved: false };
    } else {
      g = { kind: "marquee", a: [wx, wy], b: [wx, wy], add: e.shiftKey };
      if (!e.shiftKey) selection = new Set();
    }
  }

  function onMove(e: PointerEvent): void {
    if (!g) return;
    const [wx, wy] = world(e);
    switch (g.kind) {
      case "pan":
        vp = { ...vp, panX: g.px + e.clientX - g.sx, panY: g.py + e.clientY - g.sy };
        break;
      case "marquee":
        g.b = [wx, wy];
        break;
      case "pen":
        g.pts.push(local(e));
        break;
      case "connect":
        g.at = [wx, wy];
        break;
      case "resize": {
        const id = g.id;
        const w = Math.max(40, g.w + wx - g.start[0]);
        const h = Math.max(24, g.h + wy - g.start[1]);
        canvas = { ...canvas, nodes: canvas.nodes.map((n) => (n.id === id ? { ...n, rect: { ...n.rect, w, h } } : n)) };
        break;
      }
      case "move": {
        const dx = wx - g.start[0];
        const dy = wy - g.start[1];
        if (!g.moved && Math.hypot(dx, dy) * vp.zoom < 3) return;
        g.moved = true;
        const orig = g.orig;
        canvas = { ...canvas, nodes: canvas.nodes.map((n) => (orig.has(n.id) ? { ...n, rect: { ...n.rect, x: orig.get(n.id)!.x + dx, y: orig.get(n.id)!.y + dy } } : n)) };
        break;
      }
    }
  }

  function onUp(e: PointerEvent): void {
    const cur = g;
    g = null;
    if (!cur) return;
    switch (cur.kind) {
      case "marquee": {
        const hits = inMarquee(canvas.nodes, cur.a, cur.b).map((n) => n.id);
        selection = new Set([...(cur.add ? selection : []), ...hits]);
        break;
      }
      case "pen": {
        const pts = finishStroke(cur.pts, vp);
        if (pts.length >= 2) void edit({ edit: "draw", points: pts, color: ink, width: penWidth });
        break;
      }
      case "connect": {
        const [wx, wy] = world(e);
        const to = hitTest(canvas.nodes, wx, wy, vp.zoom);
        if (to && to.id !== cur.from) void edit({ edit: "connect", from: cur.from, to: to.id });
        break;
      }
      case "resize": {
        const n = byId.get(cur.id);
        if (n) void edit({ edit: "resize", id: n.id, w: Math.round(n.rect.w), h: Math.round(n.rect.h) });
        break;
      }
      case "move": {
        if (!cur.moved) {
          // A click on a step card without moving: show its briefing on double-click only.
          break;
        }
        const edits: CanvasEdit[] = [...cur.orig.keys()].flatMap((id) => {
          const n = byId.get(id);
          return n ? [{ edit: "move", id, x: Math.round(n.rect.x), y: Math.round(n.rect.y) } as CanvasEdit] : [];
        });
        void edit(...edits);
        break;
      }
    }
  }

  function onWheel(e: WheelEvent): void {
    e.preventDefault();
    const [sx, sy] = local(e);
    vp = zoomAt(vp, sx, sy, wheelFactor(e.deltaY));
  }

  function zoomBy(f: number): void {
    const r = host!.getBoundingClientRect();
    vp = zoomAt(vp, r.width / 2, r.height / 2, f);
  }

  // ---- editing text
  function startEdit(n: CanvasNode): void {
    if (n.kind === "stroke" || n.kind === "image") return;
    editing = { id: n.id, text: n.kind === "link" ? ((n.data as { url?: string })?.url ?? n.text) : n.text };
    void tick().then(() => host?.querySelector<HTMLTextAreaElement>(".edit-box")?.focus());
  }

  async function commitEdit(): Promise<void> {
    const e = editing;
    editing = null;
    host?.focus();
    if (!e) return;
    const n = byId.get(e.id);
    if (!n || e.text === n.text) return;
    if (!e.text.trim() && n.kind === "step") return;
    await edit({ edit: "edit_text", id: e.id, text: e.text });
  }

  function onDouble(e: MouseEvent): void {
    const [wx, wy] = world(e);
    const n = hitTest(canvas.nodes, wx, wy, vp.zoom);
    if (n) startEdit(n);
  }

  // ---- commands
  async function deleteSelected(): Promise<void> {
    if (selEdge) {
      const e = selEdge;
      selEdge = null;
      await edit({ edit: "disconnect", from: e.from, to: e.to });
      return;
    }
    const ids = [...selection];
    if (!ids.length) return;
    const steps = ids.filter((id) => byId.get(id)?.kind === "step");
    if (steps.length && !confirm(`Delete ${steps.length === 1 ? "this step" : `${steps.length} steps`} from the plan (not only from the board)?`)) return;
    selection = new Set();
    await edit(...ids.map((id) => ({ edit: "delete", id }) as CanvasEdit));
  }

  async function frameSelected(): Promise<void> {
    const ids = [...selection].filter((id) => byId.get(id)?.kind !== "frame");
    if (!ids.length) return;
    const title = prompt("Frame title:", "Group");
    if (title === null) return;
    await edit({ edit: "group", ids, title });
  }

  async function nudge(dx: number, dy: number): Promise<void> {
    const edits: CanvasEdit[] = [...selection].flatMap((id) => {
      const n = byId.get(id);
      return n ? [{ edit: "move", id, x: Math.round(n.rect.x + dx), y: Math.round(n.rect.y + dy) } as CanvasEdit] : [];
    });
    if (edits.length) await edit(...edits);
  }

  function onKey(e: KeyboardEvent): void {
    if (editing) return;
    if (e.key === " ") {
      spaceDown = true;
      e.preventDefault();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") {
      e.preventDefault();
      void onUndo();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
      e.preventDefault();
      selection = new Set(canvas.nodes.map((n) => n.id));
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const step = e.shiftKey ? 50 : 10;
    switch (e.key) {
      case "Delete":
      case "Backspace":
        e.preventDefault();
        void deleteSelected();
        return;
      case "Escape":
        selection = new Set();
        selEdge = null;
        tool = "select";
        return;
      case "Enter": {
        const one = selection.size === 1 ? byId.get([...selection][0]) : null;
        if (one) {
          e.preventDefault();
          startEdit(one);
        }
        return;
      }
      case "ArrowLeft":
      case "ArrowRight":
      case "ArrowUp":
      case "ArrowDown":
        if (!selection.size) return;
        e.preventDefault();
        void nudge(e.key === "ArrowLeft" ? -step : e.key === "ArrowRight" ? step : 0, e.key === "ArrowUp" ? -step : e.key === "ArrowDown" ? step : 0);
        return;
      case "+":
      case "=":
        zoomBy(1.2);
        return;
      case "-":
        zoomBy(1 / 1.2);
        return;
      case "0":
        fit();
        return;
    }
    const t = TOOLS.find((x) => x.key === e.key.toUpperCase());
    if (t) tool = t.id;
  }

  // ---- render helpers
  function strokeTransform(n: CanvasNode): string {
    const pts = strokePoints(n);
    if (!pts.length) return "";
    const x0 = Math.min(...pts.map((p) => p[0]));
    const y0 = Math.min(...pts.map((p) => p[1]));
    const bw = Math.max(...pts.map((p) => p[0])) - x0;
    const bh = Math.max(...pts.map((p) => p[1])) - y0;
    const sx = bw > 1 && n.rect.w > 1 ? n.rect.w / bw : 1;
    const sy = bh > 1 && n.rect.h > 1 ? n.rect.h / bh : 1;
    // Points are stored absolute; a move or resize changes only the rect.
    return `translate(${n.rect.x} ${n.rect.y}) scale(${sx} ${sy}) translate(${-x0} ${-y0})`;
  }

  const imgOk = (src: string): boolean => /^(https:\/\/|data:image\/)/i.test(src);
  const srcOf = (n: CanvasNode): string => String((n.data as { src?: string })?.src ?? "");
  const urlOf = (n: CanvasNode): string => String((n.data as { url?: string })?.url ?? n.text);
  const stepNo = (id: string): number | null => (/^s(\d+)$/.test(id) ? Number(id.slice(1)) : null);
  const one = $derived(selection.size === 1 ? (byId.get([...selection][0]) ?? null) : null);
  const marquee = $derived(g?.kind === "marquee" ? { x: Math.min(g.a[0], g.b[0]), y: Math.min(g.a[1], g.b[1]), w: Math.abs(g.a[0] - g.b[0]), h: Math.abs(g.a[1] - g.b[1]) } : null);
  const penPreview = $derived(g?.kind === "pen" ? g.pts.map(([x, y]) => toWorld(vp, x, y)) : null);
  const connectPreview = $derived.by(() => {
    if (g?.kind !== "connect") return null;
    const a = byId.get(g.from);
    return a ? { x1: a.rect.x + a.rect.w / 2, y1: a.rect.y + a.rect.h / 2, x2: g.at[0], y2: g.at[1] } : null;
  });
</script>

<div class="wb">
  <div class="toolbar" role="toolbar" aria-label="Whiteboard tools">
    {#each TOOLS as t (t.id)}
      <button class="ghost" class:on={tool === t.id} aria-pressed={tool === t.id} onclick={() => (tool = t.id)} title="{t.help} ({t.key})">{t.label}</button>
    {/each}
    <span class="sep" aria-hidden="true"></span>
    {#if tool === "pen"}
      <div class="swatches" role="radiogroup" aria-label="Pen colour">
        {#each INKS as c (c)}
          <button class="sw" class:on={ink === c} style="--sw:{inkHex(c)}" role="radio" aria-checked={ink === c} aria-label={c} title={c} onclick={() => (ink = c)}></button>
        {/each}
      </div>
      <select bind:value={penWidth} aria-label="Pen width">
        <option value={1}>thin</option>
        <option value={2}>medium</option>
        <option value={4}>thick</option>
        <option value={8}>marker</option>
      </select>
    {:else if tool === "sticky"}
      <div class="swatches" role="radiogroup" aria-label="Sticky colour">
        {#each STICKY_COLORS as c (c)}
          <button class="sw" class:on={stickyColor === c} style="--sw:{stickyFill(c)}" role="radio" aria-checked={stickyColor === c} aria-label={c} title={c} onclick={() => (stickyColor = c)}></button>
        {/each}
      </div>
    {:else}
      <button onclick={() => void deleteSelected()} disabled={!selection.size && !selEdge} title="Delete the selection (Delete)">Delete</button>
      <button onclick={() => void frameSelected()} disabled={!selection.size} title="Put a frame around the selection">Frame</button>
      {#if one}
        <button onclick={() => startEdit(one)} disabled={one.kind === "stroke" || one.kind === "image"} title="Edit text (Enter)">Edit</button>
        {#if stepNo(one.id) !== null}<button class="ghost" onclick={() => onPick(stepNo(one.id)!)}>Briefing</button>{/if}
      {/if}
    {/if}
    <span class="spacer"></span>
    <button class="ghost" onclick={() => void onUndo()} title="Undo your last change (Ctrl+Z)">Undo</button>
    <button class="ghost" onclick={() => zoomBy(1 / 1.2)} aria-label="Zoom out" title="Zoom out (-)">−</button>
    <span class="mono small zoom">{Math.round(vp.zoom * 100)}%</span>
    <button class="ghost" onclick={() => zoomBy(1.2)} aria-label="Zoom in" title="Zoom in (+)">+</button>
    <button class="ghost" onclick={fit} title="Fit everything (0)">Fit</button>
  </div>
  {#if error}<div class="notice err">{error}</div>{/if}
  <!-- A focusable drawing surface: every pointer action has a toolbar or key equivalent. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div
    class="stage tool-{tool}"
    class:panning={spaceDown || g?.kind === "pan"}
    bind:this={host}
    tabindex="0"
    role="application"
    aria-label="Whiteboard. Tools: V select, P pen, N sticky, C arrow, L link, I image. Space-drag or middle-drag pans, wheel zooms, Delete removes, arrows move the selection, Ctrl+Z undoes."
    onpointerdown={onDown}
    onpointermove={onMove}
    onpointerup={onUp}
    onpointercancel={() => (g = null)}
    onwheel={onWheel}
    ondblclick={onDouble}
    onkeydown={onKey}
    onkeyup={(e) => e.key === " " && (spaceDown = false)}
    onblur={() => (spaceDown = false)}
  >
    <div class="grid" style="background-size:{24 * vp.zoom}px {24 * vp.zoom}px;background-position:{vp.panX}px {vp.panY}px" aria-hidden="true"></div>
    <div class="world" style="transform: translate({vp.panX}px, {vp.panY}px) scale({vp.zoom})">
      <svg class="ink" aria-hidden="true">
        <defs>
          <marker id="wb-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
            <path d="M 0 0 L 10 5 L 0 10 z" fill="var(--fg-dim)" />
          </marker>
          <marker id="wb-arrow-sel" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
            <path d="M 0 0 L 10 5 L 0 10 z" fill="var(--accent)" />
          </marker>
        </defs>
        {#each ordered.filter((n) => n.kind === "stroke") as n (n.id)}
          <path
            d={pathD(strokePoints(n))}
            transform={strokeTransform(n)}
            fill="none"
            stroke={inkHex(n.color)}
            stroke-width={(n.data as { width?: number })?.width ?? 2}
            stroke-linecap="round"
            stroke-linejoin="round"
            vector-effect="non-scaling-stroke"
            class:sel-stroke={selection.has(n.id)}
          />
        {/each}
        {#each canvas.edges as e (e.from + e.kind + e.to)}
          {@const l = edgeLine(e, byId)}
          {#if l}
            {@const isSel = selEdge === e}
            <line class="edge {e.kind}" class:sel={isSel} x1={l.x1} y1={l.y1} x2={l.x2} y2={l.y2} marker-end={e.kind === "relates" ? undefined : isSel ? "url(#wb-arrow-sel)" : "url(#wb-arrow)"} />
            <!-- svelte-ignore a11y_click_events_have_key_events -->
            <line
              class="edge-hit"
              x1={l.x1}
              y1={l.y1}
              x2={l.x2}
              y2={l.y2}
              role="button"
              tabindex="-1"
              aria-label="Connection {e.from} to {e.to} ({e.kind})"
              onpointerdown={(ev) => {
                if (tool !== "select") return;
                ev.stopPropagation();
                selection = new Set();
                selEdge = e;
                host?.focus();
              }}
            />
            {#if e.label}<text class="elabel" x={(l.x1 + l.x2) / 2} y={(l.y1 + l.y2) / 2 - 4}>{e.label}</text>{/if}
          {/if}
        {/each}
        {#if penPreview && penPreview.length > 1}
          <path d={pathD(penPreview)} fill="none" stroke={inkHex(ink)} stroke-width={penWidth} stroke-linecap="round" stroke-linejoin="round" vector-effect="non-scaling-stroke" />
        {/if}
        {#if connectPreview}
          <line class="edge preview" x1={connectPreview.x1} y1={connectPreview.y1} x2={connectPreview.x2} y2={connectPreview.y2} marker-end="url(#wb-arrow-sel)" />
        {/if}
        {#if marquee}
          <rect class="marquee" x={marquee.x} y={marquee.y} width={marquee.w} height={marquee.h} vector-effect="non-scaling-stroke" />
        {/if}
      </svg>
      {#each ordered.filter((n) => n.kind !== "stroke") as n (n.id)}
        <div
          class="node k-{n.kind} st-{n.state ?? ''}"
          class:sel={selection.has(n.id)}
          class:auto={n.auto}
          style="left:{n.rect.x}px;top:{n.rect.y}px;width:{n.rect.w}px;height:{n.rect.h}px;{n.kind === 'sticky' ? `background:${stickyFill(n.color)}` : ''}"
          data-id={n.id}
        >
          {#if editing?.id === n.id}
            <textarea
              class="edit-box"
              bind:value={editing.text}
              aria-label="Edit text"
              onkeydown={(e) => {
                e.stopPropagation();
                if (e.key === "Escape") {
                  editing = null;
                  host?.focus();
                }
                // Stickies take several lines (Ctrl+Enter saves); other items save on Enter.
                if (e.key === "Enter" && (e.ctrlKey || (n.kind !== "sticky" && !e.shiftKey))) {
                  e.preventDefault();
                  void commitEdit();
                }
              }}
              onblur={() => void commitEdit()}
            ></textarea>
          {:else if n.kind === "step"}
            <div class="step-top">
              <span class="mono num">#{stepNo(n.id)}</span>
              {#if n.who}<span class="who who-{n.who}">{ownerBadge(n.who)}</span>{/if}
              {#if n.state}<span class="state">{n.state}</span>{/if}
            </div>
            <div class="step-title">{n.text}</div>
          {:else if n.kind === "frame"}
            <div class="frame-title">{n.text || "Frame"}</div>
          {:else if n.kind === "link"}
            <div class="link-t" title={urlOf(n)}>🔗 {urlOf(n)}</div>
          {:else if n.kind === "image"}
            {#if imgOk(srcOf(n))}
              <img src={srcOf(n)} alt={n.text || "image"} draggable="false" />
            {:else}
              <div class="img-ph faint small" title={srcOf(n)}>Image: {srcOf(n)}</div>
            {/if}
          {:else}
            <div class="note-t">{n.text || "…"}</div>
          {/if}
          {#if selection.size === 1 && selection.has(n.id) && tool === "select" && !editing}
            <div class="handle" data-resize={n.id} title="Resize" aria-hidden="true"></div>
          {/if}
        </div>
      {/each}
    </div>
    {#if !canvas.nodes.length && !error}
      <p class="empty faint">Empty board. Pick Sticky and click, or draw with the Pen.</p>
    {/if}
  </div>
</div>

<style>
  .wb {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .toolbar {
    display: flex;
    align-items: center;
    gap: 3px;
    flex-wrap: wrap;
    padding: 6px 10px;
    border-bottom: 1px solid var(--border);
  }
  .toolbar .on {
    background: var(--cyan-dim);
    color: var(--accent-fg);
    border-color: color-mix(in srgb, var(--accent) 45%, transparent);
  }
  .sep {
    width: 1px;
    height: 18px;
    background: var(--border);
    margin: 0 4px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .zoom {
    min-width: 40px;
    text-align: center;
  }
  .swatches {
    display: inline-flex;
    gap: 3px;
  }
  .sw {
    width: 20px;
    min-height: 20px;
    height: 20px;
    padding: 0;
    border-radius: 50%;
    background: var(--sw);
    border: 2px solid var(--border);
  }
  .sw.on {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .stage {
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    background: var(--bg);
    touch-action: none;
    user-select: none;
  }
  .stage:focus-visible {
    outline: 2px solid var(--cyan);
    outline-offset: -2px;
  }
  .stage.tool-pen,
  .stage.tool-sticky,
  .stage.tool-link,
  .stage.tool-image,
  .stage.tool-connect {
    cursor: crosshair;
  }
  .stage.panning {
    cursor: grabbing;
  }
  .grid {
    position: absolute;
    inset: 0;
    background-image: radial-gradient(circle, var(--border) 1px, transparent 1.2px);
    pointer-events: none;
  }
  .world {
    position: absolute;
    left: 0;
    top: 0;
    transform-origin: 0 0;
  }
  .ink {
    position: absolute;
    left: 0;
    top: 0;
    width: 1px;
    height: 1px;
    overflow: visible;
    z-index: 1;
    pointer-events: none;
  }
  .ink .edge-hit {
    pointer-events: stroke;
  }
  .edge {
    stroke: var(--fg-dim);
    stroke-width: 1.6;
    vector-effect: non-scaling-stroke;
  }
  .edge.relates {
    stroke-dasharray: 5 4;
  }
  .edge.parent {
    stroke: var(--fg-faint);
  }
  .edge.sel,
  .edge.preview {
    stroke: var(--accent);
    stroke-width: 2.4;
  }
  .edge-hit {
    stroke: transparent;
    stroke-width: 12;
    vector-effect: non-scaling-stroke;
    cursor: pointer;
  }
  .elabel {
    font-size: 11px;
    fill: var(--fg-dim);
    text-anchor: middle;
  }
  .sel-stroke {
    filter: drop-shadow(0 0 2px var(--accent));
  }
  .marquee {
    fill: color-mix(in srgb, var(--accent) 10%, transparent);
    stroke: var(--accent);
    stroke-dasharray: 4 3;
  }
  .node {
    position: absolute;
    box-sizing: border-box;
    font-size: 12px;
    color: var(--fg);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .node.k-frame {
    border: 1.5px dashed var(--border-strong);
    background: color-mix(in srgb, var(--panel) 40%, transparent);
    overflow: visible;
    z-index: 0;
  }
  .node:not(.k-frame) {
    z-index: 2;
  }
  .node.k-step {
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-left: 4px solid var(--border-strong);
    padding: 6px 8px;
    box-shadow: var(--card-shadow, none);
  }
  .node.k-step.st-doing {
    border-left-color: var(--accent);
  }
  .node.k-step.st-blocked {
    border-left-color: var(--red);
  }
  .node.k-step.st-done,
  .node.k-step.st-skipped {
    border-left-color: var(--green);
  }
  .node.k-step.auto {
    border-style: dashed;
    border-left-style: solid;
  }
  .node.k-sticky {
    padding: 8px;
    border: 1px solid var(--border);
    box-shadow: 0 2px 6px rgba(0, 0, 0, 0.15);
  }
  .node.k-text {
    padding: 4px;
  }
  .node.k-link {
    padding: 6px 8px;
    background: var(--panel-2);
    border: 1px solid var(--border);
  }
  .node.k-image {
    border: 1px solid var(--border);
    background: var(--panel-2);
  }
  .node.sel {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .step-top {
    display: flex;
    align-items: center;
    gap: 5px;
    margin-bottom: 3px;
  }
  .num {
    font-size: 11px;
    color: var(--fg-faint);
  }
  .state {
    font-size: 10px;
    color: var(--fg-dim);
    margin-left: auto;
  }
  .who {
    font-size: 10px;
    font-weight: 600;
    padding: 0 5px;
    border-radius: 8px;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
  }
  .who-ai {
    color: var(--accent-fg);
    background: var(--cyan-dim);
  }
  .who-both {
    color: var(--warn-fg);
    background: var(--amber-dim);
  }
  .step-title,
  .note-t {
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  .frame-title {
    position: absolute;
    top: -1px;
    left: -1px;
    padding: 3px 8px;
    font-size: 11px;
    font-weight: 600;
    color: var(--fg-dim);
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius) 0 var(--radius) 0;
  }
  .link-t {
    color: var(--accent-fg);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  img {
    width: 100%;
    height: 100%;
    object-fit: contain;
    pointer-events: none;
  }
  .img-ph {
    padding: 8px;
    overflow-wrap: anywhere;
  }
  .edit-box {
    width: 100%;
    height: 100%;
    resize: none;
    font: inherit;
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--accent);
    border-radius: var(--radius);
    user-select: text;
  }
  .handle {
    position: absolute;
    right: -1px;
    bottom: -1px;
    width: 12px;
    height: 12px;
    background: var(--accent);
    border-radius: 2px 0 var(--radius) 0;
    cursor: nwse-resize;
  }
  .empty {
    position: absolute;
    left: 50%;
    top: 40%;
    transform: translateX(-50%);
    font-size: 12px;
    pointer-events: none;
  }
</style>
