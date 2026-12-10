<script lang="ts">
  // Sketch pad for notes (docs/markdown.md "Sketches"). Draws into the Shape
  // model from ../../md/sketch.ts and hands back a clean SVG string; the
  // caller writes the file. Pen, marker, eraser, line, arrow, rectangle,
  // ellipse, text and select/move, with undo/redo, grid snap and pen pressure.
  import { onMount, tick } from "svelte";
  import { bounds, hit, moved, pathData, r1, toSvg, type Pt, type Shape, type Sketch } from "../../md/sketch";
  import { SKETCH_HEX } from "../../md/palette";

  let {
    initial = null,
    title = "Sketch",
    onsave,
    oncancel,
  }: { initial?: Sketch | null; title?: string; onsave: (svg: string) => void | Promise<void>; oncancel: () => void } = $props();

  type Tool = "select" | "pen" | "marker" | "eraser" | "line" | "arrow" | "rect" | "ellipse" | "text";
  const TOOLS: { id: Tool; label: string; key: string; icon: string }[] = [
    { id: "select", label: "Select and move", key: "v", icon: "⬚" },
    { id: "pen", label: "Pen", key: "p", icon: "✎" },
    { id: "marker", label: "Marker (wide, see-through)", key: "m", icon: "▌" },
    { id: "eraser", label: "Eraser (removes what it touches)", key: "e", icon: "⌫" },
    { id: "line", label: "Line", key: "l", icon: "╱" },
    { id: "arrow", label: "Arrow", key: "a", icon: "→" },
    { id: "rect", label: "Rectangle", key: "r", icon: "▭" },
    { id: "ellipse", label: "Ellipse", key: "o", icon: "◯" },
    { id: "text", label: "Text", key: "t", icon: "T" },
  ];
  const COLORS = Object.entries(SKETCH_HEX).filter(([n]) => n !== "white");
  const WIDTHS = [1, 2, 4, 8];
  const GRID = 20;

  // The initial drawing is only read once, when the pad opens.
  const start = (() => initial)();
  const W = start?.width ?? 800;
  const H = start?.height ?? 450;
  let shapes = $state<Shape[]>(start?.shapes ? structuredClone(start.shapes) : []);
  let past: Shape[][] = [];
  let future: Shape[][] = [];
  let canUndo = $state(false);
  let canRedo = $state(false);
  let tool = $state<Tool>("pen");
  let color = $state(SKETCH_HEX.black);
  let width = $state(2);
  let snap = $state(false);
  let selected = $state<number | null>(null);
  let draft = $state<Shape | null>(null);
  let textAt = $state<{ x: number; y: number; px: number; py: number } | null>(null);
  let textValue = $state("");
  let saving = $state(false);
  let svgEl: SVGSVGElement | undefined = $state();
  let textEl: HTMLInputElement | undefined = $state();
  let boxEl: HTMLDivElement | undefined = $state();

  let drag: { id: number; x: number; y: number; orig: Shape } | null = null;
  /** Where a rectangle or ellipse draft started. */
  let origin: Pt = [0, 0];
  let pressures: number[] = [];
  let pointerKind = "mouse";

  function commit(next: Shape[]): void {
    past.push(shapes);
    if (past.length > 200) past.shift();
    future = [];
    shapes = next;
    canUndo = true;
    canRedo = false;
  }
  function undo(): void {
    const prev = past.pop();
    if (!prev) return;
    future.push(shapes);
    shapes = prev;
    selected = null;
    canUndo = past.length > 0;
    canRedo = true;
  }
  function redo(): void {
    const next = future.pop();
    if (!next) return;
    past.push(shapes);
    shapes = next;
    selected = null;
    canUndo = true;
    canRedo = future.length > 0;
  }

  function at(e: PointerEvent | MouseEvent, snapIt = snap): Pt {
    const r = svgEl!.getBoundingClientRect();
    let x = ((e.clientX - r.left) * W) / r.width;
    let y = ((e.clientY - r.top) * H) / r.height;
    if (snapIt) {
      x = Math.round(x / GRID) * GRID;
      y = Math.round(y / GRID) * GRID;
    }
    return [r1(x), r1(y)];
  }

  function topHit(x: number, y: number): number | null {
    for (let i = shapes.length - 1; i >= 0; i--) if (hit(shapes[i], x, y)) return i;
    return null;
  }

  function down(e: PointerEvent): void {
    if (e.button !== 0 || textAt) return;
    svgEl!.setPointerCapture(e.pointerId);
    pointerKind = e.pointerType;
    pressures = [];
    const free = tool === "pen" || tool === "marker" || tool === "eraser" || tool === "select";
    const [x, y] = at(e, snap && !free);
    origin = [x, y];
    if (tool === "select") {
      selected = topHit(x, y);
      if (selected !== null) drag = { id: selected, x, y, orig: shapes[selected] };
      return;
    }
    if (tool === "eraser") {
      erase(x, y);
      return;
    }
    if (tool === "text") {
      const b = boxEl!.getBoundingClientRect();
      textAt = { x, y, px: e.clientX - b.left, py: e.clientY - b.top - 12 };
      textValue = "";
      void tick().then(() => textEl?.focus());
      return;
    }
    if (tool === "pen" || tool === "marker") {
      if (e.pointerType === "pen") pressures.push(e.pressure || 0.5);
      draft = { t: "path", pts: [[x, y]], c: color, w: tool === "marker" ? width * 4 : width, ...(tool === "marker" ? { o: 0.4 } : {}) };
    } else if (tool === "line" || tool === "arrow") {
      draft = { t: "line", x1: x, y1: y, x2: x, y2: y, c: color, w: width, ...(tool === "arrow" ? { arrow: true } : {}) };
    } else if (tool === "rect") {
      draft = { t: "rect", x, y, w: 0, h: 0, c: color, sw: width };
    } else if (tool === "ellipse") {
      draft = { t: "ellipse", cx: x, cy: y, rx: 0, ry: 0, c: color, sw: width };
    }
  }

  function move(e: PointerEvent): void {
    if (!svgEl?.hasPointerCapture(e.pointerId)) return;
    if (tool === "eraser") {
      const [x, y] = at(e, false);
      erase(x, y);
      return;
    }
    if (drag) {
      const [x, y] = at(e, false);
      let dx = x - drag.x;
      let dy = y - drag.y;
      if (snap) {
        dx = Math.round(dx / GRID) * GRID;
        dy = Math.round(dy / GRID) * GRID;
      }
      const next = shapes.slice();
      next[drag.id] = moved(drag.orig, dx, dy);
      shapes = next;
      return;
    }
    if (!draft) return;
    if (draft.t === "path") {
      const pts = (e.getCoalescedEvents?.() ?? [e]).map((ev) => at(ev, false));
      if (e.pointerType === "pen") pressures.push(e.pressure || 0.5);
      draft = { ...draft, pts: [...draft.pts, ...pts] };
      return;
    }
    let [x, y] = at(e);
    if (draft.t === "line") {
      if (e.shiftKey) {
        // Shift: lock to 45° steps.
        const a = Math.round(Math.atan2(y - draft.y1, x - draft.x1) / (Math.PI / 4)) * (Math.PI / 4);
        const d = Math.hypot(x - draft.x1, y - draft.y1);
        x = r1(draft.x1 + d * Math.cos(a));
        y = r1(draft.y1 + d * Math.sin(a));
      }
      draft = { ...draft, x2: x, y2: y };
    } else if (draft.t === "rect") {
      let w = x - origin[0];
      let h = y - origin[1];
      if (e.shiftKey) w = h = Math.sign(w || 1) * Math.max(Math.abs(w), Math.abs(h));
      draft = { ...draft, w: r1(w), h: r1(h) };
    } else if (draft.t === "ellipse") {
      let rx = Math.abs(x - origin[0]);
      let ry = Math.abs(y - origin[1]);
      if (e.shiftKey) rx = ry = Math.max(rx, ry);
      draft = { ...draft, rx: r1(rx), ry: r1(ry) };
    }
  }

  let erased = false;
  function erase(x: number, y: number): void {
    const keep = shapes.filter((s) => !hit(s, x, y, 4 + width));
    if (keep.length === shapes.length) return;
    if (!erased) {
      commit(keep);
      erased = true;
    } else shapes = keep;
    selected = null;
  }

  function up(e: PointerEvent): void {
    if (svgEl?.hasPointerCapture(e.pointerId)) svgEl.releasePointerCapture(e.pointerId);
    erased = false;
    if (drag) {
      const after = shapes[drag.id];
      if (after !== drag.orig) {
        const cur = shapes;
        const before = cur.slice();
        before[drag.id] = drag.orig;
        shapes = before;
        commit(cur);
      }
      drag = null;
      return;
    }
    if (!draft) return;
    let s = draft;
    draft = null;
    if (s.t === "path" && pointerKind === "pen" && pressures.length) {
      const avg = pressures.reduce((a, b) => a + b, 0) / pressures.length;
      s = { ...s, w: r1(Math.max(0.5, s.w * (0.4 + avg * 1.2))) };
    }
    const b = bounds(s);
    const tiny = s.t !== "path" && Math.max(b.x1 - b.x0, b.y1 - b.y0) < 2;
    if (!tiny) commit([...shapes, s]);
  }

  function placeText(): void {
    if (textAt && textValue.trim()) commit([...shapes, { t: "text", x: textAt.x, y: textAt.y, text: textValue.trim(), c: color, size: 12 + width * 4 }]);
    textAt = null;
    textValue = "";
  }

  function deleteSelected(): void {
    if (selected === null) return;
    commit(shapes.filter((_, i) => i !== selected));
    selected = null;
  }

  function clearAll(): void {
    if (shapes.length) commit([]);
    selected = null;
  }

  const svgText = () => toSvg({ width: W, height: H, shapes });

  function exportSvg(): void {
    const url = URL.createObjectURL(new Blob([svgText()], { type: "image/svg+xml" }));
    const a = document.createElement("a");
    a.href = url;
    a.download = `${title.replace(/[^\w.-]+/g, "-") || "sketch"}.svg`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  async function save(): Promise<void> {
    if (saving) return;
    saving = true;
    try {
      await onsave(svgText());
    } finally {
      saving = false;
    }
  }

  function onKey(e: KeyboardEvent): void {
    if (textAt) {
      if (e.key === "Enter") (e.preventDefault(), placeText());
      else if (e.key === "Escape") (e.preventDefault(), e.stopPropagation(), (textAt = null));
      return;
    }
    const mod = e.ctrlKey || e.metaKey;
    if (mod && e.key.toLowerCase() === "z") {
      e.preventDefault();
      if (e.shiftKey) redo();
      else undo();
    } else if (mod && e.key.toLowerCase() === "y") {
      e.preventDefault();
      redo();
    } else if (mod && (e.key.toLowerCase() === "s" || e.key === "Enter")) {
      e.preventDefault();
      e.stopPropagation();
      void save();
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      oncancel();
    } else if ((e.key === "Delete" || e.key === "Backspace") && selected !== null) {
      e.preventDefault();
      deleteSelected();
    } else if (!mod && !e.altKey) {
      const t = TOOLS.find((x) => x.key === e.key.toLowerCase());
      if (t) tool = t.id;
      else if (e.key.toLowerCase() === "g") snap = !snap;
    }
  }

  let dialog: HTMLDivElement | undefined = $state();
  onMount(() => dialog?.focus());

  const selBox = $derived(selected !== null && shapes[selected] ? bounds(shapes[selected]) : null);
</script>

<div class="scrim" role="presentation">
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="pad" role="dialog" aria-label="Sketch pad" tabindex="-1" bind:this={dialog} onkeydown={onKey}>
    <div class="bar">
      <div class="group" role="toolbar" aria-label="Tools">
        {#each TOOLS as t (t.id)}
          <button class="tool" class:on={tool === t.id} title="{t.label} ({t.key.toUpperCase()})" aria-label={t.label} aria-pressed={tool === t.id} onclick={() => (tool = t.id)}>{t.icon}</button>
        {/each}
      </div>
      <div class="group" role="toolbar" aria-label="Colour">
        {#each COLORS as [name, hex] (name)}
          <button class="sw" class:on={color === hex} style="--c:{hex}" title={name} aria-label={name} aria-pressed={color === hex} onclick={() => (color = hex)}></button>
        {/each}
      </div>
      <div class="group" role="toolbar" aria-label="Width">
        {#each WIDTHS as w (w)}
          <button class="tool" class:on={width === w} title="Width {w}" aria-label="Width {w}" aria-pressed={width === w} onclick={() => (width = w)}><span class="dot" style="width:{w + 2}px;height:{w + 2}px"></span></button>
        {/each}
      </div>
      <div class="group">
        <button class="tool" disabled={!canUndo} onclick={undo} title="Undo (Ctrl+Z)" aria-label="Undo">↶</button>
        <button class="tool" disabled={!canRedo} onclick={redo} title="Redo (Ctrl+Shift+Z)" aria-label="Redo">↷</button>
        <button class="tool" class:on={snap} onclick={() => (snap = !snap)} title="Snap to grid (G)" aria-pressed={snap} aria-label="Snap to grid">#</button>
        <button class="tool" disabled={selected === null} onclick={deleteSelected} title="Delete selected (Del)" aria-label="Delete selected">🗑</button>
        <button class="ghost small" onclick={clearAll} title="Remove everything (undoable)">Clear</button>
      </div>
      <span class="grow"></span>
      <button class="ghost small" onclick={exportSvg} title="Download the SVG">Export SVG</button>
      <button class="ghost small" onclick={oncancel} title="Close without saving (Esc)">Cancel</button>
      <button class="primary small" onclick={save} disabled={saving} title="Save the sketch (Ctrl+S)">{saving ? "Saving…" : "Save"}</button>
    </div>
    <div class="canvas" bind:this={boxEl}>
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <svg
        bind:this={svgEl}
        viewBox="0 0 {W} {H}"
        class:snap
        class="tool-{tool}"
        style="aspect-ratio:{W} / {H}"
        onpointerdown={down}
        onpointermove={move}
        onpointerup={up}
        onpointercancel={up}
      >
        <rect width={W} height={H} fill="#ffffff" />
        {#if snap}
          <defs><pattern id="mn-sketch-grid" width={GRID} height={GRID} patternUnits="userSpaceOnUse"><path d="M{GRID} 0H0V{GRID}" fill="none" stroke="#d0d7de" stroke-width="0.6" /></pattern></defs>
          <rect width={W} height={H} fill="url(#mn-sketch-grid)" />
        {/if}
        {#each draft ? [...shapes, draft] : shapes as s, i (i)}
          {#if s.t === "path"}
            <path d={s === draft ? `M${s.pts.map((p) => p.join(" ")).join("L")}` : pathData(s.pts)} stroke={s.c} stroke-width={s.w} stroke-opacity={s.o ?? 1} fill="none" stroke-linecap="round" stroke-linejoin="round" />
          {:else if s.t === "line"}
            <line x1={s.x1} y1={s.y1} x2={s.x2} y2={s.y2} stroke={s.c} stroke-width={s.w} stroke-linecap="round" />
            {#if s.arrow}
              {@const a = Math.atan2(s.y2 - s.y1, s.x2 - s.x1)}
              {@const k = 6 + s.w * 2.5}
              <path d="M{s.x2 - k * Math.cos(a + 0.45)} {s.y2 - k * Math.sin(a + 0.45)}L{s.x2} {s.y2}L{s.x2 - k * Math.cos(a - 0.45)} {s.y2 - k * Math.sin(a - 0.45)}" stroke={s.c} stroke-width={s.w} fill="none" stroke-linecap="round" stroke-linejoin="round" />
            {/if}
          {:else if s.t === "rect"}
            <rect x={Math.min(s.x, s.x + s.w)} y={Math.min(s.y, s.y + s.h)} width={Math.abs(s.w)} height={Math.abs(s.h)} stroke={s.c} stroke-width={s.sw} fill="none" rx="2" />
          {:else if s.t === "ellipse"}
            <ellipse cx={s.cx} cy={s.cy} rx={s.rx} ry={s.ry} stroke={s.c} stroke-width={s.sw} fill="none" />
          {:else if s.t === "text"}
            <text x={s.x} y={s.y} fill={s.c} font-size={s.size} font-family="sans-serif">{s.text}</text>
          {/if}
        {/each}
        {#if selBox}
          <rect class="selbox" x={selBox.x0 - 4} y={selBox.y0 - 4} width={selBox.x1 - selBox.x0 + 8} height={selBox.y1 - selBox.y0 + 8} />
        {/if}
      </svg>
      {#if textAt}
        <input class="textin" bind:this={textEl} bind:value={textValue} style="left:{textAt.px}px;top:{textAt.py}px;color:{color}" placeholder="Type, then Enter" onblur={placeText} />
      {/if}
    </div>
    <div class="foot faint">
      Saved as an SVG file next to the note and embedded as a normal image link, so it shows in any Markdown viewer. Shift locks lines to 45° and makes squares and circles.
    </div>
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 900;
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--bg) 60%, transparent);
  }
  .pad {
    width: min(1100px, calc(100vw - 32px));
    max-height: calc(100vh - 32px);
    display: flex;
    flex-direction: column;
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow);
    outline: none;
    overflow: hidden;
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 10px;
    padding: 8px 10px;
    border-bottom: 1px solid var(--border);
    background: var(--panel-2);
  }
  .group {
    display: flex;
    gap: 2px;
    align-items: center;
  }
  .grow {
    flex: 1;
  }
  .tool {
    min-width: 30px;
    height: 30px;
    padding: 0 6px;
    display: inline-grid;
    place-items: center;
    border: 1px solid transparent;
    border-radius: var(--radius);
    background: transparent;
    color: var(--fg);
    font-size: 15px;
    cursor: pointer;
  }
  .tool:hover:not(:disabled) {
    background: var(--hover);
  }
  .tool.on {
    border-color: var(--accent);
    background: var(--cyan-dim);
    color: var(--accent);
  }
  .tool:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .dot {
    display: block;
    border-radius: 50%;
    background: currentColor;
  }
  .sw {
    width: 22px;
    height: 22px;
    border-radius: 50%;
    border: 2px solid var(--panel-2);
    outline: 1px solid var(--border-strong);
    background: var(--c);
    cursor: pointer;
    padding: 0;
  }
  .sw.on {
    outline: 2px solid var(--accent);
  }
  .small {
    font-size: 12px;
  }
  .canvas {
    position: relative;
    padding: 12px;
    overflow: auto;
    background: var(--bg);
  }
  svg {
    display: block;
    width: 100%;
    max-height: calc(100vh - 170px);
    touch-action: none;
    border-radius: var(--radius);
    box-shadow: 0 0 0 1px var(--border-strong);
    cursor: crosshair;
  }
  svg.tool-select {
    cursor: default;
  }
  svg.tool-text {
    cursor: text;
  }
  svg.tool-eraser {
    cursor: cell;
  }
  .selbox {
    fill: none;
    stroke: var(--accent);
    stroke-width: 1;
    stroke-dasharray: 4 3;
  }
  .textin {
    position: absolute;
    min-width: 160px;
    font: 16px sans-serif;
    background: #ffffff;
    border: 1px dashed var(--accent);
    padding: 2px 4px;
  }
  .foot {
    padding: 6px 12px 8px;
    font-size: 11px;
    border-top: 1px solid var(--border);
  }
</style>
