<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { app, closeColumn, errorText, toast } from "../../state.svelte";
  import { circuitApi, me } from "../../circuit/api";
  import { UndoStack, netlistTarget, nextRot, offBoardWarning, projectRelative, summarizeIssues, wireColors, WIRE_HEX } from "../../circuit/logic";
  import type { Bundle, CatalogEntry, Issue, Op, OriginFilter, RouteProgress, Tab } from "../../circuit/types";
  import BreadboardView from "./BreadboardView.svelte";
  import SchematicView from "./SchematicView.svelte";
  import PcbView from "./PcbView.svelte";
  import Palette from "./Palette.svelte";
  import BomPanel from "./BomPanel.svelte";
  import ChecksPanel from "./ChecksPanel.svelte";

  // Circuit editor (crate mn-circuit): Breadboard · Schematic · PCB · BOM ·
  // Checks over one circuits/<name>.circuit.json. Every change is an op
  // applied by the backend as you; what Blade or the router made is badged
  // and can be filtered. The file is reloaded when an AI tool changes it.
  let { column, index }: { column: { id: number; kind: "circuit"; path: string; tab?: Tab }; index: number } = $props();

  // svelte-ignore state_referenced_locally
  let path = $state(column.path || "circuits/main.circuit.json");
  // svelte-ignore state_referenced_locally
  let tab = $state<Tab>(column.tab ?? "breadboard");
  let bundle = $state.raw<Bundle | null>(null);
  let catalog = $state.raw<CatalogEntry[]>([]);
  let loadError = $state("");
  let newName = $state("");
  let busy = $state(false);
  let picked = $state<string | null>(null);
  let placeRot = $state(0);
  let wireColor = $state("yellow");
  let filter = $state<OriginFilter>("all");
  let badges = $state(true);
  let pinNames = $state(true);
  /** Parts sitting off the board (no pin in a hole). */
  const floating = $derived((bundle?.breadboard.parts ?? []).filter((p) => p.pins.length && p.pins.every((q) => !q.hole)).map((p) => p.reference));

  /** Picking a breadboard part with no board yet adds a full breadboard first, so the click has a hole to land in. */
  async function pickPart(id: string | null): Promise<void> {
    placeRot = 0;
    picked = id;
    const entry = id ? catalog.find((c) => c.id === id) : null;
    if (entry?.breadboard_friendly && bundle && !bundle.breadboard.boards.length) {
      await run([{ op: "add_breadboard", kind: "full" }]);
      toast("Added a full breadboard to place it on", "info", 4000);
    }
  }
  let highlight = $state<string[]>([]);
  let routing = $state<RouteProgress | null>(null);
  let boardW = $state(70);
  let boardH = $state(50);
  const undo = new UndoStack();
  let undoSize = $state(0);

  const name = $derived(path.split("/").pop() ?? path);
  const erc = $derived(summarizeIssues(bundle?.erc ?? []));
  const drc = $derived(summarizeIssues(bundle?.drc ?? []));
  /** Footprints outside the board outline (DRC), e.g. parked there because the board was too small. */
  const offBoard = $derived([...new Set((bundle?.drc ?? []).filter((i) => i.code === "off_board").flatMap((i) => i.at))]);
  const unrouted = $derived({ bb: bundle?.breadboard.ratsnest.length ?? 0, sch: bundle?.schematic.ratsnest.length ?? 0, pcb: bundle?.pcb.ratsnest.length ?? 0 });

  onMount(() => {
    void (async () => {
      try {
        catalog = await circuitApi.catalog();
      } catch (e) {
        loadError = errorText(e);
      }
      await load();
    })();
    window.addEventListener("mn:file-changed", onChanged);
  });
  onDestroy(() => window.removeEventListener("mn:file-changed", onChanged));

  function onChanged(e: Event): void {
    const p = (e as CustomEvent<{ path: string }>).detail?.path;
    if (p === path && !busy) void load(true);
  }

  async function load(quiet = false): Promise<void> {
    try {
      const b = await circuitApi.load(path);
      if (quiet && bundle && b.circuit.rev === bundle.circuit.rev) return;
      bundle = b;
      loadError = "";
      if (b.pcb.board) [boardW, boardH] = b.pcb.board;
    } catch (e) {
      bundle = null;
      // A missing file just means "not made yet": the create form below says so.
      const msg = errorText(e);
      loadError = /No such file|not found|os error 2/i.test(msg) ? "" : msg;
      newName = name.replace(/\.circuit\.json$/, "").replace(/[_-]+/g, " ");
    }
  }

  async function create(): Promise<void> {
    if (!/\.circuit\.json$/.test(path)) path = `circuits/${path.replace(/\.json$/, "")}.circuit.json`;
    try {
      bundle = await circuitApi.create(path, newName.trim() || "circuit");
      loadError = "";
      undo.clear();
      undoSize = 0;
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }

  /** Apply ops as you; failures are shown with the nearest valid names. */
  async function run(ops: Op[]): Promise<void> {
    if (!bundle || busy) return;
    busy = true;
    const before = JSON.stringify(bundle.circuit);
    try {
      const r = await circuitApi.apply(path, ops, me());
      if (r.report.applied) {
        undo.push(before, r.bundle.circuit.rev);
        undoSize = undo.size;
      }
      bundle = r.bundle;
      const warn = offBoardWarning(r.report.results);
      if (warn) toast(warn, "error", 9000);
      for (const f of r.report.errors) toast(f.error.message + (f.error.suggestions.length ? ` — did you mean ${f.error.suggestions.join(", ")}?` : ""), "error", 7000);
    } catch (e) {
      toast(errorText(e), "error", 7000);
    } finally {
      busy = false;
    }
  }

  /** Pick a KiCad netlist (.net) in the project and make circuits/<name>.circuit.json from it. */
  async function importNetlist(): Promise<void> {
    if (busy) return;
    const root = app.project?.root;
    if (!root) return void toast("Open a project first.", "error");
    const picked = await openDialog({ title: "Import a KiCad netlist", defaultPath: root, filters: [{ name: "KiCad netlist", extensions: ["net"] }] });
    if (!picked || Array.isArray(picked)) return;
    const net = projectRelative(root, String(picked));
    if (!net) return void toast(`${picked} is outside the project: copy it into the project first.`, "error", 8000);
    const out = netlistTarget(net);
    const exists = await circuitApi.load(out).then(() => true, () => false);
    if (exists && !confirm(`${out} already exists. Replace it with the circuit from ${net}?`)) return;
    busy = true;
    try {
      const b = await circuitApi.importNetlist(net, out);
      path = out;
      bundle = b;
      loadError = "";
      undo.clear();
      undoSize = 0;
      if (b.pcb.board) [boardW, boardH] = b.pcb.board;
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      toast(`Imported ${net}: ${b.circuit.parts.length} parts, ${b.nets.length} nets → ${out}`, "ok", 7000);
    } catch (e) {
      toast(`Could not import ${net}: ${errorText(e)}`, "error", 9000);
    } finally {
      busy = false;
    }
  }

  async function doUndo(): Promise<void> {
    if (!bundle) return;
    const snap = undo.pop(bundle.circuit.rev);
    undoSize = undo.size;
    if (!snap) {
      toast("The circuit changed since (Blade or another window edited it), so undo would discard that. Use the file history instead.", "info", 7000);
      return;
    }
    try {
      bundle = await circuitApi.restore(path, snap);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function autoroute(): Promise<void> {
    if (!bundle || busy) return;
    busy = true;
    routing = { pass: 0, done: 0, total: bundle.nets.length, net: "", failed: 0 };
    try {
      const r = await circuitApi.autoroute(path, null, (p) => (routing = p));
      bundle = r.bundle;
      const rep = r.report;
      toast(rep.failed.length ? `Routed ${rep.routed.length} nets; could not route ${rep.failed.join(", ")} (left as ratsnest).` : `Routed every net: ${rep.traces} traces, ${rep.vias} vias in ${rep.elapsed_ms} ms.`, rep.failed.length ? "error" : "ok", 8000);
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      routing = null;
      busy = false;
    }
  }

  async function exportKind(kind: string): Promise<void> {
    try {
      const files = await circuitApi.exportFiles(path, kind);
      toast(`Wrote ${files.length} file${files.length === 1 ? "" : "s"}: ${files.slice(0, 3).join(", ")}${files.length > 3 ? "…" : ""}`, "ok", 6000);
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  function show(i: Issue, t: Tab): void {
    highlight = [...i.at.map((a) => a.split(".")[0]), ...i.at];
    tab = t;
  }

  function key(e: KeyboardEvent): void {
    if ((e.ctrlKey || e.metaKey) && e.key === "z") {
      e.preventDefault();
      void doUndo();
    } else if (picked && (e.key === "r" || e.key === "R")) {
      placeRot = nextRot(placeRot);
    } else if (picked && e.key === "Escape") picked = null;
  }

  const tabs: [Tab, string][] = [["breadboard", "Breadboard"], ["schematic", "Schematic"], ["pcb", "PCB"], ["bom", "BOM"], ["checks", "Checks"]];
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section class="col" class:focused={app.columns[app.focused]?.id === column.id} onfocusin={() => (app.focused = index)} onkeydown={key} style="--col-w: 1040px" aria-label="Circuit {name}">
  <header>
    <span class="name" title={path}>{name}</span>
    {#if bundle}<span class="faint small">rev {bundle.circuit.rev}</span>{/if}
    {#if busy}<span class="amber small">{routing ? `routing ${routing.done}/${routing.total}${routing.pass > 1 ? ` (pass ${routing.pass})` : ""}…` : "working…"}</span>{/if}
    <span class="spacer"></span>
    <button class="ghost" onclick={importNetlist} disabled={busy} title="Make a circuit from a KiCad netlist (.net) in this project">Import netlist…</button>
    <button class="ghost" onclick={doUndo} disabled={!undoSize} title="Undo (Ctrl+Z)">Undo</button>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  {#if !bundle}
    <div class="empty">
      {#if loadError}<div class="notice">{loadError}</div>{/if}
      <label class="small">File <input bind:value={path} aria-label="Circuit file" /></label>
      <label class="small">Name <input bind:value={newName} placeholder="mp3 player" aria-label="Circuit name" /></label>
      <button class="primary" onclick={create}>Create circuit</button>
      <button class="ghost" onclick={importNetlist} disabled={busy}>Import a KiCad netlist (.net)…</button>
    </div>
  {:else}
    <div class="bar" role="tablist" aria-label="Views">
      {#each tabs as [t, label] (t)}
        <button role="tab" aria-selected={tab === t} class="tab" class:on={tab === t} onclick={() => (tab = t)}>
          {label}
          {#if t === "breadboard" && unrouted.bb}<span class="cnt" title="unrouted here">{unrouted.bb}</span>{/if}
          {#if t === "schematic" && unrouted.sch}<span class="cnt" title="unrouted here">{unrouted.sch}</span>{/if}
          {#if t === "pcb" && unrouted.pcb}<span class="cnt" title="unrouted">{unrouted.pcb}</span>{/if}
          {#if t === "checks" && erc.errors + drc.errors}<span class="cnt err">{erc.errors + drc.errors}</span>{:else if t === "checks" && erc.warnings + drc.warnings}<span class="cnt">{erc.warnings + drc.warnings}</span>{/if}
        </button>
      {/each}
      <span class="spacer"></span>
      <label class="small faint">Show
        <select bind:value={filter} aria-label="Filter by who made it">
          <option value="all">everything</option>
          <option value="manual">made by you</option>
          <option value="ai">made by AI</option>
          <option value="tool">made by tools</option>
        </select>
      </label>
      <label class="small faint"><input type="checkbox" bind:checked={badges} /> badges</label>
    </div>
    <div class="tools bar small">
      {#if tab === "breadboard"}
        <button class="ghost" onclick={() => run([{ op: "add_breadboard", kind: "full" }])}>+ Full board</button>
        <button class="ghost" onclick={() => run([{ op: "add_breadboard", kind: "half" }])}>+ Half</button>
        <button class="ghost" onclick={() => run([{ op: "auto_breadboard" }])} title="Place unplaced parts and wire every connection">Auto breadboard</button>
        <span class="faint">Wire</span>
        <span class="swatches" role="radiogroup" aria-label="Wire colour">
          {#each wireColors as c (c)}
            <button role="radio" aria-checked={wireColor === c} aria-label={c} title={c} class="sw" class:on={wireColor === c} style="background:{WIRE_HEX[c]}" onclick={() => (wireColor = c)}></button>
          {/each}
        </span>
        {#if picked}<span class="amber">placing {picked} · rot {placeRot}° (R) · Esc cancels</span>{/if}
      {:else if tab === "schematic"}
        <button class="ghost" onclick={() => run([{ op: "autoplace", view: "schematic" }])}>Tidy layout</button>
        <button class="ghost" onclick={() => run([{ op: "autoroute", view: "schematic" }])} disabled={!unrouted.sch}>Draw missing connections</button>
      {:else if tab === "pcb"}
        <button class="ghost" onclick={() => run([{ op: "convert_to_pcb", w: boardW, h: boardH }])}>{bundle.pcb.board ? "Re-place from breadboard" : "Convert to PCB"}</button>
        <label class="faint">Board <input type="number" min="5" max="500" bind:value={boardW} aria-label="Board width mm" /> × <input type="number" min="5" max="500" bind:value={boardH} aria-label="Board height mm" /> mm</label>
        <button class="ghost" onclick={() => run([{ op: "set_board_size", w: boardW, h: boardH }])} disabled={!bundle.pcb.board}>Set size</button>
        <button class="primary" onclick={autoroute} disabled={!bundle.pcb.board || busy}>Autoroute</button>
        {#if routing}<progress max={routing.total || 1} value={routing.done}></progress><button class="ghost" onclick={() => circuitApi.cancelRoute(path)}>Stop</button>{/if}
      {/if}
      <span class="spacer"></span>
      <span class="faint origins" title={bundle.origins.text}>{bundle.origins.text}</span>
    </div>
    <div class="main" class:with-palette={tab === "breadboard"}>
      {#if tab === "breadboard"}
        <aside class="side">
          <Palette {catalog} {picked} onPick={pickPart} onAdd={(id) => { run([{ op: "place_part", part: id }]); picked = null; }} />
        </aside>
        <div class="view">
          <BreadboardView model={bundle.breadboard} placing={picked ? { id: picked, rot: placeRot } : null} {wireColor} {filter} {badges} {highlight} {pinNames} {run} onPlaced={() => (picked = null)} />
          {#if !bundle.breadboard.boards.length}
            <div class="bb-empty">
              <p><b>No breadboard yet.</b> {bundle.breadboard.parts.length ? "Parts off a board show orange pins (not connected)." : "Add one, then pick parts on the left and click a hole."}</p>
              <div class="row">
                <button onclick={() => run([{ op: "add_breadboard", kind: "full" }])}>+ Full breadboard</button>
                <button class="ghost" onclick={() => run([{ op: "add_breadboard", kind: "half" }])}>+ Half</button>
                {#if bundle.breadboard.parts.length}<button class="ghost" onclick={() => run([{ op: "add_breadboard", kind: "full" }, { op: "auto_breadboard" }])} title="Add a board, place every part on it and wire the connections">Board + auto layout</button>{/if}
              </div>
            </div>
          {:else if floating.length}
            <div class="bb-hint small">{floating.join(", ")} {floating.length === 1 ? "is" : "are"} not on the board (orange pins): drag onto the holes, or <button class="link" onclick={() => run([{ op: "auto_breadboard" }])}>auto layout</button>.</div>
          {/if}
        </div>
      {:else if tab === "schematic"}
        <div class="view"><SchematicView model={bundle.schematic} {filter} {badges} {highlight} {run} /></div>
      {:else if tab === "pcb"}
        <div class="view">
          {#if bundle.pcb.board || bundle.pcb.footprints.length}
            <PcbView model={bundle.pcb} drc={bundle.drc} {filter} {badges} {highlight} {run} />
            {#if bundle.pcb.board && offBoard.length}
              <div class="bb-hint small" role="status">{offBoard.join(", ")} {offBoard.length === 1 ? "is" : "are"} outside the board outline: make the board bigger, then <button class="link" onclick={() => run([{ op: "convert_to_pcb", w: boardW, h: boardH }])}>re-place</button>.</div>
            {/if}
          {:else}
            <div class="empty faint">No board yet. Set the size and press “Convert to PCB”: footprints are placed from their breadboard positions.</div>
          {/if}
        </div>
      {:else if tab === "bom"}
        <div class="view"><BomPanel {bundle} onExport={exportKind} onPick={(r) => ((highlight = [r]), (tab = "breadboard"))} /></div>
      {:else}
        <div class="view"><ChecksPanel erc={bundle.erc} drc={bundle.drc} onShow={show} /></div>
      {/if}
    </div>
  {/if}
</section>

<style>
  .empty {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px;
    max-width: 420px;
  }
  .bar {
    display: flex;
    gap: 6px;
    align-items: center;
    padding: 3px 8px;
    border-bottom: 1px solid var(--border);
    flex-wrap: wrap;
  }
  .tab {
    padding: 1px 10px;
    background: transparent;
    border: 1px solid transparent;
    border-radius: var(--radius);
    color: var(--fg-dim);
  }
  .tab.on {
    color: var(--fg);
    border-color: var(--border-strong);
    background: var(--panel-2);
  }
  .cnt {
    margin-left: 4px;
    font-size: 10px;
    padding: 0 5px;
    border-radius: 8px;
    background: var(--amber-dim, var(--hover));
    color: var(--warn-fg, var(--fg));
  }
  .cnt.err {
    background: color-mix(in srgb, var(--red) 25%, transparent);
    color: var(--err-fg, var(--fg));
  }
  .spacer {
    flex: 1;
  }
  .tools input[type="number"] {
    width: 4.5em;
  }
  .swatches {
    display: inline-flex;
    gap: 2px;
  }
  .sw {
    width: 14px;
    height: 14px;
    padding: 0;
    border-radius: 50%;
    border: 1px solid var(--border-strong);
  }
  .sw.on {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .origins {
    max-width: 45%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .main {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 6px;
    padding: 6px;
  }
  .main.with-palette {
    grid-template-columns: minmax(160px, 220px) minmax(0, 1fr);
  }
  .side {
    min-height: 0;
    overflow: hidden;
  }
  .view {
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .view > :global(*) {
    flex: 1;
  }
  .view {
    position: relative;
  }
  .bb-empty {
    position: absolute;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);
    max-width: 380px;
    padding: 14px 16px;
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    box-shadow: 0 8px 24px rgb(0 0 0 / 0.3);
  }
  .bb-empty p {
    margin: 0 0 10px;
  }
  .bb-empty .row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .bb-hint {
    position: absolute;
    left: 8px;
    bottom: 8px;
    right: 8px;
    padding: 4px 8px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    color: var(--amber, orange);
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    min-height: 0;
    color: var(--accent);
    text-decoration: underline;
    cursor: pointer;
    font-size: inherit;
  }
  @container (max-width: 640px) {
    .main.with-palette {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
