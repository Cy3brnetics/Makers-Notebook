<script lang="ts">
  import { onDestroy, onMount, tick } from "svelte";
  import { api, type KicadBomLine, type KicadChange, type KicadPart, type KicadReply, type VcsCommit } from "../api";
  import { app, errorText, openKicad, toast, type Column, closeColumn } from "../state.svelte";

  // KiCad board / schematic viewer, rendered by the backend to SVG (no
  // kicad-cli needed), with an optional old/new overlay against a revision.
  let { column, index }: { column: Extract<Column, { kind: "kicad" }>; index: number } = $props();
  let host: HTMLDivElement | undefined = $state();
  let reply = $state<KicadReply | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let diffOpen = $state(false);
  let commits = $state<VcsCommit[]>([]);
  let engine = $state("");
  let rev = $state("");
  let allLayers = $state<string[]>([]);
  let hidden = $state<Set<string>>(new Set());
  let view = $state({ x: 0, y: 0, w: 10, h: 10 });
  let fitted = false;
  let marker: { x: number; y: number } | null = null;
  let branch = $state<{id: string; name: string; path: string | null}[]>([]);
  const ids = $derived(branch.map(sheet => sheet.id));
  function navigate(next: typeof branch) {
    branch = next;
    fitted = false;
    selected = null;
    marker = null;
    bomOpen = false;
    bom = [];
    reply = null;
    hidden = new Set();
    void load();
  }
  let loadSeq = 0;
  // Cross-probing and BOM.
  let selected = $state<string | null>(null);
  let bomOpen = $state(false);
  let bom = $state<KicadBomLine[]>([]);
  let sibling = $state<string | null>(null);
  const stem = $derived(column.path.replace(/\.kicad_(pcb|sch)$/i, ""));
  const picked = $derived<KicadPart[]>(selected ? (reply?.parts ?? []).filter((p) => p.reference === selected) : []);
  const pickedNets = $derived([...new Set(picked.flatMap((p) => p.nets))]);

  const name = $derived(column.path.split("/").pop() ?? column.path);
  const isPcb = $derived(reply?.kind === "pcb");
  const revLabel = $derived(engine === "jj" ? "previous change (@-)" : engine === "fossil" ? "current checkout" : "HEAD (last commit)");
  const when = (t: number) => new Date(t * 1000).toLocaleDateString();
  const layerFilter = (): string[] | null => (hidden.size ? allLayers.filter((l) => !hidden.has(l)) : null);

  $effect(() => {
    if (column.diff && !diffOpen) void startDiff();
  });

  async function load(): Promise<void> {
    const seq = ++loadSeq;
    busy = true;
    try {
      const r = diffOpen ? await api.kicadDiffRev(column.path, rev || null, layerFilter(), ids) : await api.kicadRender(column.path, layerFilter(), ids);
      if (seq !== loadSeq) return;
      reply = r;
      allLayers = r.layers;
      error = null;
      await tick();
      mount();
      if (!diffOpen) void findSibling();
    } catch (e) {
      if (seq !== loadSeq) return;
      error = errorText(e);
      if (diffOpen) reply = null;
    } finally {
      if (seq === loadSeq) busy = false;
    }
  }

  async function startDiff(): Promise<void> {
    diffOpen = true;
    try {
      const h = await api.vcsFileHistory(column.path, 30);
      commits = h.commits;
      engine = h.engine;
      if (/\.kicad_sch$/i.test(column.path)) {
        const recent = (await api.vcsLog(h.route, 30)).commits;
        const listed = new Set(recent.map(commit => commit.id));
        commits = [...recent, ...h.commits.filter(commit => !listed.has(commit.id))];
      }
    } catch (e) {
      error = errorText(e);
    }
    await load();
  }

  function stopDiff(): void {
    diffOpen = false;
    column.diff = false;
    navigate([]);
  }

  function svgEl(): SVGSVGElement | null {
    return (host?.querySelector("svg") as SVGSVGElement | null) ?? null;
  }

  function applyView(): void {
    svgEl()?.setAttribute("viewBox", `${view.x} ${view.y} ${view.w} ${view.h}`);
  }

  function fit(): void {
    if (!reply) return;
    const [x0, y0, x1, y1] = reply.bounds;
    view = { x: x0, y: y0, w: Math.max(x1 - x0, 1), h: Math.max(y1 - y0, 1) };
    applyView();
  }

  /** The SVG was just replaced: make it fill the pane and restore the view. */
  function mount(): void {
    const el = svgEl();
    if (!el || !reply) return;
    el.setAttribute("width", "100%");
    el.setAttribute("height", "100%");
    el.setAttribute("preserveAspectRatio", "xMidYMid meet");
    if (!fitted) {
      fitted = true;
      fit();
    } else applyView();
    drawMarker();
    drawProbe();
  }

  /** Point in drawing millimetres under the pointer. */
  function toMm(clientX: number, clientY: number): [number, number] {
    const r = host!.getBoundingClientRect();
    const { s, ox, oy } = scaleOf();
    return [view.x + (clientX - r.left - ox) / s, view.y + (clientY - r.top - oy) / s];
  }

  /** The smallest part under a point, or null. */
  function partAt(x: number, y: number): KicadPart | null {
    let best: KicadPart | null = null;
    let area = Infinity;
    for (const p of reply?.parts ?? []) {
      const [x0, y0, x1, y1] = p.bbox;
      const pad = 0.3;
      if (x < x0 - pad || x > x1 + pad || y < y0 - pad || y > y1 + pad) continue;
      const a = (x1 - x0) * (y1 - y0);
      if (a < area) [best, area] = [p, a];
    }
    return best;
  }

  function probe(ref: string | null, announce = true): void {
    selected = ref;
    if (announce) app.kicadProbe = ref ? { stem, ref, from: column.id } : null;
    drawProbe();
  }

  // Follow picks made in the sibling view of the same design.
  $effect(() => {
    const p = app.kicadProbe;
    if (!p || p.from === column.id || p.stem !== stem || !reply) return;
    probe(p.ref, false);
    const hit = reply.parts.find((x) => x.reference === p.ref);
    if (hit) {
      const [x0, y0, x1, y1] = hit.bbox;
      const w = Math.max(view.w > 80 ? 60 : view.w, (x1 - x0) * 4);
      const f = w / view.w;
      view = { x: (x0 + x1) / 2 - w / 2, y: (y0 + y1) / 2 - (view.h * f) / 2, w, h: view.h * f };
      applyView();
    }
  });

  const NS = "http://www.w3.org/2000/svg";
  function drawProbe(): void {
    const el = svgEl();
    if (!el) return;
    el.querySelector("g[data-probe]")?.remove();
    if (!selected || !reply) return;
    const g = document.createElementNS(NS, "g");
    g.setAttribute("data-probe", selected);
    g.setAttribute("pointer-events", "none");
    const nets = new Set(pickedNets);
    for (const c of reply.copper) {
      if (!nets.has(c.net)) continue;
      if (c.pts.length === 1) {
        const ci = document.createElementNS(NS, "circle");
        ci.setAttribute("cx", String(c.pts[0][0]));
        ci.setAttribute("cy", String(c.pts[0][1]));
        ci.setAttribute("r", String(c.w / 2 + 0.1));
        ci.setAttribute("fill", "#38bdf8");
        ci.setAttribute("fill-opacity", "0.8");
        g.appendChild(ci);
      } else {
        const pl = document.createElementNS(NS, "polyline");
        pl.setAttribute("points", c.pts.map((p) => p.join(",")).join(" "));
        pl.setAttribute("fill", "none");
        pl.setAttribute("stroke", "#38bdf8");
        pl.setAttribute("stroke-opacity", "0.85");
        pl.setAttribute("stroke-linecap", "round");
        pl.setAttribute("stroke-width", String(c.w + 0.1));
        g.appendChild(pl);
      }
    }
    for (const p of picked) {
      const [x0, y0, x1, y1] = p.bbox;
      const pad = 0.5;
      const r = document.createElementNS(NS, "rect");
      r.setAttribute("x", String(x0 - pad));
      r.setAttribute("y", String(y0 - pad));
      r.setAttribute("width", String(x1 - x0 + pad * 2));
      r.setAttribute("height", String(y1 - y0 + pad * 2));
      r.setAttribute("fill", "#38bdf8");
      r.setAttribute("fill-opacity", "0.15");
      r.setAttribute("stroke", "#38bdf8");
      r.setAttribute("stroke-width", String(Math.max(view.w / 500, 0.15)));
      g.appendChild(r);
    }
    el.appendChild(g);
  }

  async function findSibling(): Promise<void> {
    const other = `${stem}.${reply?.kind === "pcb" ? "kicad_sch" : "kicad_pcb"}`;
    const dir = other.includes("/") ? other.slice(0, other.lastIndexOf("/")) : "";
    try {
      sibling = (await api.listDir(dir)).some((e) => e.path === other) ? other : null;
    } catch {
      sibling = null;
    }
  }

  async function toggleBom(): Promise<void> {
    bomOpen = !bomOpen;
    if (!bomOpen) return;
    try {
      const seq = loadSeq;
      const result = await api.kicadBom(column.path, null, ids);
      if (seq === loadSeq) bom = result.lines;
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function saveBom(): Promise<void> {
    const out = ids.length ? `${stem}-bom/${ids.map(id => "sheet-" + encodeURIComponent(id)).join("/")}.csv` : `${stem}-bom.csv`;
    try {
      await api.kicadBom(column.path, out, ids);
      toast(`BOM saved to ${out}`, "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  function drawMarker(): void {
    const el = svgEl();
    if (!el || !marker) return;
    const c = document.createElementNS("http://www.w3.org/2000/svg", "circle");
    c.setAttribute("cx", String(marker.x));
    c.setAttribute("cy", String(marker.y));
    c.setAttribute("r", String(Math.max(view.w / 40, 1.5)));
    c.setAttribute("fill", "none");
    c.setAttribute("stroke", "#38bdf8");
    c.setAttribute("stroke-width", String(Math.max(view.w / 400, 0.15)));
    el.appendChild(c);
  }

  function scaleOf(): { s: number; ox: number; oy: number } {
    const cw = host?.clientWidth || 1;
    const ch = host?.clientHeight || 1;
    const s = Math.min(cw / view.w, ch / view.h);
    return { s, ox: (cw - view.w * s) / 2, oy: (ch - view.h * s) / 2 };
  }

  function onWheel(e: WheelEvent): void {
    e.preventDefault();
    if (!host) return;
    const r = host.getBoundingClientRect();
    const { s, ox, oy } = scaleOf();
    const mx = view.x + (e.clientX - r.left - ox) / s;
    const my = view.y + (e.clientY - r.top - oy) / s;
    const k = Math.exp(e.deltaY * 0.0015);
    const w = Math.min(Math.max(view.w * k, 0.5), 5000);
    const f = w / view.w;
    view = { x: mx - (mx - view.x) * f, y: my - (my - view.y) * f, w, h: view.h * f };
    applyView();
  }

  let drag: { px: number; py: number; vx: number; vy: number } | null = null;
  function onUp(e: PointerEvent): void {
    const d = drag;
    drag = null;
    if (!d || !reply || diffOpen) return;
    if (Math.hypot(e.clientX - d.px, e.clientY - d.py) > 4) return;
    const [x, y] = toMm(e.clientX, e.clientY);
    probe(partAt(x, y)?.reference ?? null);
  }
  function onDown(e: PointerEvent): void {
    drag = { px: e.clientX, py: e.clientY, vx: view.x, vy: view.y };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function onMove(e: PointerEvent): void {
    if (!drag) return;
    const { s } = scaleOf();
    view = { ...view, x: drag.vx - (e.clientX - drag.px) / s, y: drag.vy - (e.clientY - drag.py) / s };
    applyView();
  }

  function centreOn(c: KicadChange): void {
    marker = { x: c.x, y: c.y };
    const w = Math.min(view.w, 60);
    const f = w / view.w;
    view = { x: c.x - w / 2, y: c.y - (view.h * f) / 2, w, h: view.h * f };
    svgEl()?.querySelectorAll("circle[stroke='#38bdf8']").forEach((n) => n.remove());
    applyView();
    drawMarker();
  }

  function toggleLayer(l: string): void {
    const h = new Set(hidden);
    if (h.has(l)) h.delete(l);
    else h.add(l);
    hidden = h;
    void load();
  }

  function onChanged(e: Event): void {
    const path = (e as CustomEvent<{ path: string }>).detail?.path;
    if (path === column.path || branch.some(sheet => sheet.path === path)) void load();
  }

  onMount(() => {
    window.addEventListener("mn:file-changed", onChanged);
    if (!column.diff) void load();
  });
  onDestroy(() => window.removeEventListener("mn:file-changed", onChanged));

  const summary = $derived(reply?.summary ?? null);
  const statLine = $derived(
    summary
      ? Object.entries(summary.stats)
          .map(([k, c]) => `${k} +${c.added} −${c.removed}${c.changed ? ` ~${c.changed}` : ""}`)
          .join(" · ")
      : "",
  );
  const colour = { added: "#22c55e", removed: "#ef4444", modified: "#f59e0b" } as const;
</script>

<section class="col" class:focused={app.columns[app.focused]?.id === column.id} onfocusin={() => (app.focused = index)} style="--col-w: 820px">
  <header>
    <span class="name" title={column.path}>{name}</span>
    {#if reply}<span class="faint mono small">{reply.kind === "pcb" ? "PCB" : "schematic"}</span>{/if}
    {#if busy}<span class="amber small">rendering…</span>{/if}
    <span class="spacer"></span>
    {#if reply?.kind === "sch" && !diffOpen}<button class="ghost" class:on={bomOpen} onclick={toggleBom} title="Bill of materials from this schematic">BOM</button>{/if}
    <button class="ghost" onclick={fit} title="Fit the whole drawing">Fit</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  {#if branch.length || reply?.sheets?.length}
    <nav class="bar" aria-label="Schematic sheets">
      <button disabled={!branch.length} onclick={() => navigate([])}>{name}</button>
      {#each branch as sheet, i}
        <button disabled={i === branch.length - 1} onclick={() => navigate(branch.slice(0, i + 1))}>{sheet.name}</button>
      {/each}
      {#each reply?.sheets ?? [] as child}
        <button disabled={!!child.error} title={child.error ?? child.name} onclick={() => navigate([...branch, child])}>{child.name}{child.error ? " · " + child.error : ""}</button>
      {/each}
    </nav>
  {/if}
  <div class="bar">
    {#if !diffOpen}
      <button class="ghost" onclick={startDiff} title="Compare with an earlier version in version control">Diff vs…</button>
    {:else}
      <label class="faint">Diff vs
        <select value={rev} onchange={(event) => { rev = event.currentTarget.value; navigate([]); }} disabled={busy} aria-label="Revision">
          <option value="">{revLabel}</option>
          {#each commits as c (c.id)}<option value={c.id}>{c.short} · {when(c.time)} · {c.summary.slice(0, 40)}</option>{/each}
        </select>
      </label>
      <span class="legend mono"><span style="color:#6b7280">■ unchanged</span> <span style="color:#ef4444">■ removed</span> <span style="color:#22c55e">■ added</span> <span style="color:#f59e0b">■ modified</span></span>
      <span class="spacer"></span>
      <button class="ghost" onclick={stopDiff} title="Back to the normal view">✕ Close diff</button>
    {/if}
  </div>
  {#if isPcb && allLayers.length}
    <div class="bar layers" role="group" aria-label="Layers">
      {#each allLayers as l (l)}
        <label class="faint"><input type="checkbox" checked={!hidden.has(l)} onchange={() => toggleLayer(l)} /> {l}</label>
      {/each}
    </div>
  {/if}
  {#if !diffOpen && reply}
    <div class="bar probe small">
      {#if selected}
        <b class="mono">{selected}</b>
        {#if picked[0]}<span>{picked[0].value}</span>{#if picked[0].footprint}<span class="faint mono">{picked[0].footprint.split(":").pop()}</span>{/if}{/if}
        {#if pickedNets.length}<span class="faint">nets: <span class="mono">{pickedNets.slice(0, 8).join(", ")}{pickedNets.length > 8 ? ` +${pickedNets.length - 8}` : ""}</span></span>{/if}
        <span class="spacer"></span>
        {#if sibling && !app.columns.some((c) => c.kind === "kicad" && c.path === sibling)}<button class="ghost" onclick={() => sibling && openKicad(sibling)}>Show on {reply.kind === "pcb" ? "schematic" : "board"}</button>{/if}
        <button class="ghost" onclick={() => probe(null)}>Clear</button>
      {:else}
        <span class="faint">Click a {reply.kind === "pcb" ? "footprint" : "symbol"} to {sibling ? `find it on the ${reply.kind === "pcb" ? "schematic" : "board"}` : "see its nets"}.</span>
      {/if}
    </div>
  {/if}
  {#if error}<div class="notice err">{error}</div>{/if}
  {#if summary}
    <div class="sum mono">{summary.identical ? (branch.length || reply?.sheets?.length ? "No differences on this sheet" : "No differences") : statLine}</div>
  {/if}
  <div class="body">
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="view" bind:this={host} onwheel={onWheel} onpointerdown={onDown} onpointermove={onMove} onpointerup={onUp}>
      {#if reply}{@html reply.svg}{/if}
    </div>
    {#if bomOpen && !diffOpen}
      <div class="bom">
        <div class="bar"><b class="small">BOM · {bom.reduce((n, l) => n + (l.dnp ? 0 : l.qty), 0)} parts, {bom.filter((l) => !l.dnp).length} lines</b><span class="spacer"></span><button class="ghost" onclick={saveBom}>Save CSV</button></div>
        <table class="small">
          <thead><tr><th>Refs</th><th>Qty</th><th>Value</th><th>MPN</th></tr></thead>
          <tbody>
            {#each bom as l, i (i)}
              <tr class:dnp={l.dnp} class:sel={!!selected && l.references.includes(selected)} onclick={() => probe(l.references[0])} title={[l.footprint, l.manufacturer, l.datasheet].filter(Boolean).join(" · ")}>
                <td class="mono">{l.references.join(" ")}</td><td>{l.qty}</td><td>{l.value}{l.dnp ? " (DNP)" : ""}</td><td class="mono">{l.mpn}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
    {#if summary && summary.changes.length}
      <ul class="changes">
        {#each summary.changes as c, i (i)}
          <li>
            <button class="ghost item" onclick={() => centreOn(c)} title="Centre on this change">
              <span class="dot" style="color:{colour[c.status]}">■</span>
              <span class="mono">{c.key || c.kind}</span>
              <span class="faint small">{c.status === "modified" ? c.detail : `${c.status} ${c.kind}${c.detail ? ` · ${c.detail}` : ""}`}</span>
            </button>
          </li>
        {/each}
        {#if summary.truncated}<li class="faint small pad">List capped; counts above are complete.</li>{/if}
      </ul>
    {/if}
  </div>
</section>

<style>
  .bar {
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 2px 8px;
    border-bottom: 1px solid var(--border);
    font-size: 12px;
    flex-wrap: wrap;
  }
  .layers label {
    white-space: nowrap;
  }
  .spacer {
    flex: 1;
  }
  .amber {
    color: var(--amber);
  }
  .small {
    font-size: 11px;
  }
  .sum {
    padding: 3px 8px;
    font-size: 11px;
    border-bottom: 1px solid var(--border);
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .view {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    cursor: grab;
    touch-action: none;
  }
  .view :global(svg) {
    display: block;
    width: 100%;
    height: 100%;
  }
  .changes {
    list-style: none;
    margin: 0;
    padding: 0;
    width: 260px;
    overflow: auto;
    border-left: 1px solid var(--border);
  }
  .item {
    display: flex;
    gap: 6px;
    align-items: baseline;
    width: 100%;
    text-align: left;
    padding: 3px 8px;
  }
  .pad {
    padding: 6px 8px;
  }
  .on {
    color: var(--amber);
  }
  .probe {
    min-height: 24px;
  }
  .bom {
    width: 320px;
    overflow: auto;
    border-left: 1px solid var(--border);
  }
  .bom table {
    width: 100%;
    border-collapse: collapse;
  }
  .bom th,
  .bom td {
    text-align: left;
    padding: 2px 6px;
    border-bottom: 1px solid var(--border);
    vertical-align: top;
  }
  .bom tr {
    cursor: pointer;
  }
  .bom tr.sel {
    background: color-mix(in srgb, #38bdf8 15%, transparent);
  }
  .bom tr.dnp {
    opacity: 0.55;
  }
</style>
