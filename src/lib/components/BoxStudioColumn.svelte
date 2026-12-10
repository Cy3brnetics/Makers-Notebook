<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { count, move, remove, split, walk, type Layout, type Pathx } from "../boxlayout";
  import { app, errorText, openCad, openFile, toast } from "../state.svelte";
  import { api } from "../api";
  import { outlineFrom, contours, type Outline } from "../outline";

  // Box studio (§3.12.5): parameters and a compartment floorplan that write a
  // .scad file using the bundled mn_box library. Hand edits to the file's
  // parameter block come back here when the file changes.
  let { column, index }: { column: { id: number; kind: "boxstudio"; path: string }; index: number } = $props();

  interface Params {
    w: number; d: number; h: number; wall: number; floor: number; radius: number; shape: string; lid: string; lid_h: number;
    layout: Layout; divider_t: number; scoop: number; dividers_in_lid: boolean; magnets: boolean; gridfinity: boolean; label: boolean; clearance: number; view: string;
    outline: Outline;
  }
  const defaults: Params = { w: 100, d: 60, h: 35, wall: 2, floor: 1.6, radius: 4, shape: "rounded", lid: "cap", lid_h: 8, layout: [], divider_t: 1.2, scoop: 0, dividers_in_lid: false, magnets: false, gridfinity: false, label: false, clearance: 0.25, view: "open", outline: [] };
  let outlineFile = $state("");

  /** Load the closed contours of an SVG or DXF in the project as the box outline. */
  async function loadOutline(): Promise<void> {
    try {
      const f = await api.readFile(outlineFile.trim());
      const o = outlineFrom(outlineFile, f.text ?? "");
      p.outline = o.points;
      p.shape = "custom";
      // Keep the width and match the source's proportions.
      p.d = Math.round(Math.max(10, Math.min(1000, p.w / o.aspect)) * 10) / 10;
      toast(`Outline with ${contours(o.points).length} contour(s) loaded`, "ok", 3000);
      changed();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }
  let p = $state<Params>({ ...defaults });
  // The column opens on this file; the user may then type another path.
  // svelte-ignore state_referenced_locally
  let path = $state(column.path || "models/box.scad");
  let exists = $state(false);
  let selected = $state<Pathx | null>(null);
  let problem = $state<string | null>(null);
  let saving = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  // Floorplan geometry (SVG units = mm).
  const inner = $derived({ w: p.w - 2 * p.wall, d: p.d - 2 * p.wall });
  const geo = $derived(walk(p.layout, 0, 0, inner.w, inner.d, p.divider_t));
  const clipId = $derived(`box-outline-${column.id}`);
  const outlinePath = $derived(p.shape === "custom" ? contours(p.outline).map(ring =>
    "M" + ring.map(([x,y]) => `${x*p.w-p.wall},${y*p.d-p.wall}`).join(" L") + " Z"
  ).join(" ") : "");
  const scale = $derived(Math.min(360 / Math.max(inner.w, 1), 220 / Math.max(inner.d, 1)));

  async function load(): Promise<void> {
    try {
      const got = await invoke<Params | null>("box_load", { path });
      exists = got !== null;
      if (got) p = { ...defaults, ...got };
    } catch {
      exists = false;
    }
  }

  async function save(): Promise<void> {
    clearTimeout(timer);
    saving = true;
    try {
      await invoke("box_save", { path, params: $state.snapshot(p), title: path.split("/").pop()?.replace(/\.scad$/, "") ?? "Box" });
      problem = null;
      // Keep the tab label and the saved workspace on the file being edited.
      const live = app.columns.find((c) => c.id === column.id) as { path: string } | undefined;
      if (live && live.path !== path) live.path = path;
      const first = !exists;
      exists = true;
      window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path, from: "boxstudio" } }));
      if (first) {
        window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
        openCad(path);
      }
    } catch (e) {
      problem = errorText(e);
    } finally {
      setTimeout(() => (saving = false), 300);
    }
  }

  /** Any edit: save shortly after (the CAD column re-renders on save). */
  function changed(): void {
    clearTimeout(timer);
    if (exists) timer = setTimeout(() => void save(), 450);
  }

  function setLayout(l: Layout): void {
    p.layout = l;
    changed();
  }

  // Drag a divider: its fraction follows the pointer inside the parent's span.
  let drag: { path: Pathx; axis: "x" | "y"; from: number; span: number } | null = null;
  function startDrag(e: PointerEvent, d: { path: Pathx; axis: "x" | "y" }): void {
    // The parent's span is the union of the cells under this split.
    const under = geo.cells.filter((c) => d.path.every((v, i) => c.path[i] === v));
    const lo = Math.min(...under.map((c) => (d.axis === "x" ? c.x : c.y)));
    const hi = Math.max(...under.map((c) => (d.axis === "x" ? c.x + c.w : c.y + c.h)));
    drag = { path: d.path, axis: d.axis, from: lo, span: hi - lo };
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
  }
  function onMove(e: PointerEvent, svg: SVGSVGElement): void {
    if (!drag) return;
    const r = svg.getBoundingClientRect();
    const mm = drag.axis === "x" ? (e.clientX - r.left) / scale : inner.d - (e.clientY - r.top) / scale;
    p.layout = move(p.layout, drag.path, (mm - drag.from) / drag.span);
  }
  function endDrag(): void {
    if (drag) changed();
    drag = null;
  }
  let svgEl: SVGSVGElement | undefined = $state();

  const same = (a: Pathx | null, b: Pathx) => !!a && a.length === b.length && a.every((v, i) => v === b[i]);

  onMount(() => {
    void load();
    const onFile = (e: Event) => {
      const d = (e as CustomEvent<{ path: string; from: string }>).detail;
      if (d.path === path && d.from !== "boxstudio" && !saving) void load();
    };
    window.addEventListener("mn:file-changed", onFile);
    return () => window.removeEventListener("mn:file-changed", onFile);
  });
</script>

<section class="col" style="--col-w: 460px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Box studio</span>
    <span class="spacer"></span>
    {#if exists}
      <button class="ghost" onclick={() => openFile(path)} title="Edit the generated OpenSCAD">Code</button>
      <button class="ghost" onclick={() => openCad(path)}>3D</button>
    {/if}
  </header>
  <div class="col-body">
    <div class="row">
      <input class="mono grow" bind:value={path} onchange={load} aria-label="Box file" />
      {#if !exists}<button class="primary" onclick={save}>Create</button>{:else}<span class="faint small">saves as you edit</span>{/if}
    </div>
    {#if problem}<div class="notice err small">{problem}</div>{/if}

    <div class="views">
      {#each [["open", "Open box"], ["closed", "Closed box"], ["print", "Print layout"]] as [v, label] (v)}
        <button class="ghost" class:on={p.view === v} onclick={() => { p.view = v; changed(); }}>{label}</button>
      {/each}
    </div>

    <div class="form">
      {#each [["w", "Width"], ["d", "Depth"], ["h", "Height"], ["wall", "Wall"], ["floor", "Floor"], ["radius", "Corner radius"], ["lid_h", "Lid height"], ["divider_t", "Divider"], ["scoop", "Finger scoop"], ["clearance", "Clearance"]] as [k, label] (k)}
        <label class="field"><span>{label}</span><input type="number" step="0.1" min="0" bind:value={p[k as "w"]} oninput={changed} aria-label={label} /> <span class="faint small">mm</span></label>
      {/each}
      <label class="field"><span>Shape</span>
        <select bind:value={p.shape} onchange={changed} aria-label="Shape">{#each ["rounded", "sharp", "circle", "oval", "hexagon", "heart"] as s (s)}<option value={s}>{s}</option>{/each}<option value="custom" disabled={!p.outline.length}>custom outline</option></select>
      </label>
      <label class="field"><span>Lid</span>
        <select bind:value={p.lid} onchange={changed} aria-label="Lid">{#each [["cap", "drop-in cap"], ["hinged", "print-in-place hinge"], ["none", "none"]] as [v, l] (v)}<option value={v}>{l}</option>{/each}</select>
      </label>
      {#each [["dividers_in_lid", "Dividers in the lid"], ["magnets", "Magnet pockets (6x2)"], ["gridfinity", "Gridfinity base"], ["label", "Label slot"]] as [k, label] (k)}
        <label class="field"><span>{label}</span><input type="checkbox" bind:checked={p[k as "magnets"]} onchange={changed} /></label>
      {/each}
    </div>

    <div class="row small">
      <input class="mono grow" bind:value={outlineFile} placeholder="outline.svg or .dxf in the project" aria-label="Outline file" />
      <button class="ghost" onclick={loadOutline} disabled={!outlineFile.trim()} title="Use the closed contours of an SVG (path, polygon, rect, circle, ellipse) or DXF (LWPOLYLINE) as the box outline">Load outline</button>
    </div>

    <h5>Compartments <span class="faint small">({count(p.layout)}) · click one, then split; drag a divider to move it</span></h5>
    <div class="row">
      <button class="ghost" onclick={() => selected && setLayout(split(p.layout, selected, "x"))} disabled={!selected}>+ Column</button>
      <button class="ghost" onclick={() => selected && setLayout(split(p.layout, selected, "y"))} disabled={!selected}>+ Cross-divider</button>
      <button class="ghost" onclick={() => { if (selected) { setLayout(remove(p.layout, selected)); selected = null; } }} disabled={!selected || !selected.length}>Remove section</button>
    </div>
    <svg
      bind:this={svgEl}
      class="plan"
      overflow="visible"
      width={inner.w * scale}
      height={inner.d * scale}
      viewBox="0 0 {inner.w} {inner.d}"
      role="img"
      aria-label="Compartment floorplan"
      onpointermove={(e) => svgEl && onMove(e, svgEl)}
      onpointerup={endDrag}>
      <!-- SVG y grows down; the floorplan is drawn with the front (y = 0) at the bottom. -->
      <g transform="translate(0 {inner.d}) scale(1 -1)">
        {#if outlinePath}<defs><clipPath id={clipId}><path d={outlinePath} clip-rule="evenodd" /></clipPath></defs>{/if}
        <g clip-path={outlinePath ? `url(#${clipId})` : undefined}>
        {#each geo.cells as c (c.path.join("."))}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <rect x={c.x} y={c.y} width={Math.max(c.w, 0)} height={Math.max(c.h, 0)} class="cell" class:sel={same(selected, c.path)} onclick={() => (selected = c.path)}></rect>
        {/each}
        {#each geo.divs as d (d.path.join(".") + d.axis)}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <rect x={d.x} y={d.y} width={d.w} height={d.h} class="div {d.axis}" onpointerdown={(e) => startDrag(e, d)}></rect>
        {/each}
        </g>
        {#if outlinePath}<path class="outline" d={outlinePath} />{/if}
      </g>
      {#each geo.cells as c (c.path.join(".") + "t")}
        <text x={c.x + c.w / 2} y={inner.d - (c.y + c.h / 2)} class="mm" font-size={Math.max(3, Math.min(c.w, c.h) / 6)}>{c.w.toFixed(0)}×{c.h.toFixed(0)}</text>
      {/each}
    </svg>
    <p class="hint">Inside: {inner.w.toFixed(1)} × {inner.d.toFixed(1)} mm, {(p.h - p.floor).toFixed(1)} mm deep. Front is at the bottom. The 3D column shows the result; edit the code directly for anything the studio does not cover (code outside the parameter block is kept).</p>
  </div>
</section>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    margin: 4px 0;
  }
  .grow {
    flex: 1;
  }
  .views {
    display: flex;
    gap: 4px;
    margin: 4px 0;
  }
  .form {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 0 10px;
  }
  .form input[type="number"] {
    width: 70px;
  }
  .plan {
    background: var(--panel-2);
    border: 1px solid var(--border);
    touch-action: none;
  }
  .cell {
    fill: color-mix(in srgb, var(--accent) 8%, transparent);
    cursor: pointer;
  }
  .cell:hover {
    fill: color-mix(in srgb, var(--accent) 18%, transparent);
  }
  .cell.sel {
    fill: color-mix(in srgb, var(--accent-2) 30%, transparent);
  }
  .div {
    fill: var(--amber);
  }
  .outline {
    fill: none;
    stroke: var(--cyan);
    stroke-width: 0.8;
    pointer-events: none;
  }
  .div.x {
    cursor: ew-resize;
  }
  .div.y {
    cursor: ns-resize;
  }
  .mm {
    fill: var(--fg-dim);
    text-anchor: middle;
    dominant-baseline: middle;
    pointer-events: none;
  }
  .small {
    font-size: 11px;
  }
  button.on {
    color: var(--amber);
  }
  h5 {
    margin: 8px 0 2px;
  }
</style>
