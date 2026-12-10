<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { app, closeColumn, errorText, toast } from "../../state.svelte";
  import { uibApi } from "../../uibuilder/api";
  import { allNodes, contains, createdId, findNode, History, parentOf } from "../../uibuilder/ops";
  import { dropIndex, indicator, nudge, type Flow, type Rect } from "../../uibuilder/dnd";
  import { dragState, endDrag, DRAG_MIME, type DragItem } from "../../uibuilder/drag.svelte";
  import type { Catalog, Design, Op, Plan, Problem, Settings, Starter } from "../../uibuilder/types";
  import CanvasNode from "./CanvasNode.svelte";
  import Palette from "./Palette.svelte";
  import Outline from "./Outline.svelte";
  import PropsPanel from "./PropsPanel.svelte";
  import LogicPanel from "./LogicPanel.svelte";
  import GeneratePanel from "./GeneratePanel.svelte";
  import PagesPanel from "./PagesPanel.svelte";
  import DataPanel from "./DataPanel.svelte";

  // UI builder: drag catalog components onto a canvas, set their properties,
  // wire events to handlers, and generate code for a target from hand-written
  // templates (crate mn-uibuilder). The design is ui/<name>.ui.json.
  let { column, index }: { column: { id: number; kind: "uibuilder"; path: string }; index: number } = $props();

  // svelte-ignore state_referenced_locally
  let path = $state(column.path || "ui/dashboard.ui.json");
  let design = $state.raw<Design | null>(null);
  let catalog = $state.raw<Catalog | null>(null);
  let starters = $state.raw<Starter[]>([]);
  let loadError = $state("");
  let newName = $state("");
  const history = new History();
  let version = $state(0); // bumps on every change (undo/redo buttons, autosave)
  let selected = $state<string | null>(null);
  let pageId = $state("");
  let problems = $state.raw<Problem[]>([]);
  let previewHtml = $state("");
  let view = $state<"canvas" | "split" | "preview">("split");
  let left = $state<"palette" | "outline">("palette");
  let right = $state<"props" | "logic" | "pages" | "data">("props");
  let device = $state<"phone" | "tablet" | "desktop">("desktop");
  const WIDTHS = { phone: "390px", tablet: "820px", desktop: "100%" } as const;
  let plan = $state.raw<Plan | null>(null);
  let genTarget = $state("");
  let busy = $state(false);
  let pending = $state<{ node: string; event: string } | null>(null);
  let hint = $state<{ parent: string; index: number; x: number; y: number; w: number; h: number } | null>(null);
  let canvasEl = $state<HTMLDivElement>();
  let rootEl = $state<HTMLElement>();

  const page = $derived(design?.pages.find((p) => p.id === pageId) ?? design?.pages[0]);
  const node = $derived(design && selected ? findNode(design, selected) : undefined);
  const unsupported = $derived(new Set(problems.filter((p) => p.message.includes("not available")).map((p) => p.at)));
  const errors = $derived(problems.filter((p) => p.severity === "error").length);
  const warnings = $derived(problems.length - errors);

  onMount(() => {
    void (async () => {
      try {
        [catalog, starters] = await Promise.all([uibApi.catalog(), uibApi.starters()]);
      } catch (e) {
        loadError = errorText(e);
        return;
      }
      await load();
    })();
    const up = (e: PointerEvent) => {
      if (!dragState.pointer || !dragState.item) return;
      const t = targetAt(e.clientX, e.clientY, document.elementFromPoint(e.clientX, e.clientY));
      const item = dragState.item;
      endDrag();
      hint = null;
      if (t) drop(item, t.parent, t.index);
    };
    window.addEventListener("pointerup", up);
    return () => window.removeEventListener("pointerup", up);
  });

  async function load(): Promise<void> {
    try {
      design = await uibApi.load(path);
      loadError = "";
      history.clear();
      afterLoad();
    } catch (e) {
      design = null;
      loadError = errorText(e);
      newName = path.replace(/^.*\//, "").replace(/\.ui\.json$/, "").replace(/[_-]+/g, " ");
    }
  }

  function afterLoad(): void {
    if (!design) return;
    pageId = design.pages[0]?.id ?? "";
    genTarget = design.target;
    selected = null;
    version++;
    refresh();
  }

  async function create(starter: string | null): Promise<void> {
    try {
      design = await uibApi.newDesign(newName.trim() || "Dashboard", starter);
      if (!/\.ui\.json$/.test(path)) path = `ui/${path.replace(/\.json$/, "")}.ui.json`;
      await uibApi.save(path, design);
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      loadError = "";
      history.clear();
      afterLoad();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }

  // ---- changes: save, validate and preview, debounced
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let checkTimer: ReturnType<typeof setTimeout> | undefined;
  function refresh(save = false): void {
    const d = design;
    if (!d) return;
    if (save) {
      clearTimeout(saveTimer);
      saveTimer = setTimeout(() => void uibApi.save(path, d).catch((e) => toast(errorText(e), "error")), 500);
    }
    clearTimeout(checkTimer);
    checkTimer = setTimeout(async () => {
      try {
        const [p, html] = await Promise.all([uibApi.validate(d, genTarget || d.target), view === "canvas" ? Promise.resolve(previewHtml) : uibApi.preview(d, pageId || null)]);
        problems = p;
        previewHtml = html;
      } catch (e) {
        problems = [{ severity: "error", at: "", message: errorText(e) }];
      }
    }, 250);
  }

  function commit(next: Design): void {
    design = next;
    version++;
    if (selected && !findNode(next, selected)) selected = null;
    if (!next.pages.some((p) => p.id === pageId)) pageId = next.pages[0]?.id ?? "";
    refresh(true);
  }

  function apply(op: Op): void {
    if (!design || !catalog) return;
    try {
      const before = design;
      const next = history.apply(before, op, catalog);
      const made = op.op === "add_node" || op.op === "duplicate_node" ? createdId(before, next) : null;
      if (op.op === "add_page") pageId = next.pages[next.pages.length - 1].id;
      commit(next);
      if (made) selected = made;
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
  }

  function setSettings(patch: Partial<Settings>): void {
    if (!design) return;
    const before = design;
    history.record(before, { op: "set_target", target: before.target });
    commit({ ...before, settings: { ...before.settings, ...patch } });
  }

  function undo(): void {
    const d = design && history.undo(design);
    if (d) commit(d);
  }
  function redo(): void {
    const d = design && history.redo(design);
    if (d) commit(d);
  }

  /** Palette click / Enter: into the selected container, else after the selected node, else the page. */
  function add(type: string): void {
    if (!design || !page) return;
    const sel = node;
    const isC = (t: string) => !!catalog?.components.find((c) => c.id === t)?.container;
    if (sel && isC(sel.type)) return apply({ op: "add_node", parent: sel.id, type });
    const at = sel ? parentOf(design, sel.id) : undefined;
    if (at) return apply({ op: "add_node", parent: at.parent.id, type, index: at.index + 1 });
    apply({ op: "add_node", parent: page.root.id, type });
  }

  function drop(item: DragItem, parent: string, index: number): void {
    if (item.kind === "new") apply({ op: "add_node", parent, type: item.type, index });
    else apply({ op: "move_node", id: item.id, parent, index });
  }

  // ---- drag and drop on the canvas
  function rel(r: DOMRect): Rect {
    const c = canvasEl!.getBoundingClientRect();
    return { left: r.left - c.left + canvasEl!.scrollLeft, top: r.top - c.top + canvasEl!.scrollTop, width: r.width, height: r.height };
  }

  function targetAt(x: number, y: number, el: Element | null): { parent: string; index: number } | null {
    if (!canvasEl || !design || !el || !canvasEl.contains(el)) return (hint = null);
    const cont = el.closest("[data-uib-container]") as HTMLElement | null;
    if (!cont) return (hint = null);
    const parent = cont.dataset.uibContainer!;
    const item = dragState.item;
    if (item?.kind === "move") {
      const moving = findNode(design, item.id);
      if (!moving || contains(moving, parent)) return (hint = null);
    }
    const flow = (cont.dataset.flow ?? "column") as Flow;
    const kids = [...cont.children].filter((c) => (c as HTMLElement).dataset.uibId) as HTMLElement[];
    const rects = kids.map((k) => rel(k.getBoundingClientRect()));
    const c = canvasEl.getBoundingClientRect();
    const px = x - c.left + canvasEl.scrollLeft;
    const py = y - c.top + canvasEl.scrollTop;
    const i = dropIndex(flow, rects, px, py);
    hint = { parent, index: i, ...indicator(flow, rects, i, rel(cont.getBoundingClientRect())) };
    return { parent, index: i };
  }

  function itemOf(e: DragEvent): DragItem | null {
    const raw = e.dataTransfer?.getData(DRAG_MIME);
    if (raw) {
      try {
        return JSON.parse(raw) as DragItem;
      } catch {
        /* use the shared state */
      }
    }
    return dragState.item;
  }

  // Pointer fallback (touch, pen): follow the pointer while dragging.
  $effect(() => {
    if (dragState.pointer && dragState.item) {
      const { x, y } = dragState;
      untrack(() => targetAt(x, y, document.elementFromPoint(x, y)));
    }
  });

  // ---- keyboard
  function siblings(id: string): { list: string[]; i: number; parent: string } | null {
    const at = design && parentOf(design, id);
    if (!at) return null;
    return { list: at.parent.children!.map((c) => c.id), i: at.index, parent: at.parent.id };
  }

  function key(e: KeyboardEvent): void {
    const t = e.target as HTMLElement;
    if (t.closest("input, textarea, select, [contenteditable=true]")) return;
    const mod = e.ctrlKey || e.metaKey;
    if (mod && e.key.toLowerCase() === "z" && !e.shiftKey) return void (e.preventDefault(), undo());
    if (mod && (e.key.toLowerCase() === "y" || (e.key.toLowerCase() === "z" && e.shiftKey))) return void (e.preventDefault(), redo());
    if (!design || !selected) return;
    const s = siblings(selected);
    if (mod && e.key.toLowerCase() === "d") return void (e.preventDefault(), apply({ op: "duplicate_node", id: selected }));
    if (e.key === "Delete" || e.key === "Backspace") {
      if (!s) return;
      e.preventDefault();
      const next = s.list[s.i + 1] ?? s.list[s.i - 1] ?? s.parent;
      apply({ op: "remove_node", id: selected });
      selected = next;
      return;
    }
    if (e.key === "Escape") return void (selected = null);
    if ((e.key === "ArrowUp" || e.key === "ArrowDown") && s) {
      e.preventDefault();
      const d = e.key === "ArrowUp" ? -1 : 1;
      if (e.altKey) {
        const to = nudge(s.i, s.list.length, d);
        if (to !== null) apply({ op: "move_node", id: selected, parent: s.parent, index: to });
      } else selected = s.list[s.i + d] ?? selected;
    }
    if (e.key === "ArrowLeft" && s) return void (e.preventDefault(), (selected = s.parent));
    if (e.key === "ArrowRight") {
      const kids = findNode(design, selected)?.children;
      if (kids?.length) {
        e.preventDefault();
        selected = kids[0].id;
      }
    }
  }

  function select(id: string): void {
    selected = id;
    right = "props";
    rootEl?.focus({ preventScroll: true });
  }

  // Add container files (hardened Wolfi Dockerfile, compose.yaml), written once.
  let withContainers = $state(globalThis.localStorage?.getItem("mn.uib.containers") === "1");
  $effect(() => {
    try {
      globalThis.localStorage?.setItem("mn.uib.containers", withContainers ? "1" : "0");
    } catch {
      /* private window */
    }
  });

  async function generate(): Promise<void> {
    if (!design) return;
    busy = true;
    try {
      clearTimeout(saveTimer);
      await uibApi.save(path, design);
      plan = await uibApi.generate(path, design, genTarget || design.target, null, withContainers);
    } catch (e) {
      toast(errorText(e), "error", 10000);
    } finally {
      busy = false;
    }
  }

  async function writeFiles(): Promise<void> {
    if (!design || !plan) return;
    busy = true;
    try {
      const target = genTarget || design.target;
      const written = await uibApi.write(path, design, target, null, withContainers);
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      toast(`Wrote ${written.length} file${written.length === 1 ? "" : "s"} to ${plan.out_dir}`, "ok", 4000);
      plan = await uibApi.generate(path, design, target, null, withContainers);
    } catch (e) {
      toast(errorText(e), "error", 10000);
    } finally {
      busy = false;
    }
  }

  $effect(() => {
    // Preview again when switching back from canvas-only.
    if (view !== "canvas") untrack(() => refresh());
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (keyboard shortcuts for the canvas selection) -->
<section class="col" bind:this={rootEl} tabindex="-1" onfocusin={() => (app.focused = index)} onkeydown={key} aria-label="UI builder">
  <header>
    <span class="name" title={path}>UI · {path.replace(/^.*\//, "")}</span>
    <span class="spacer"></span>
    {#if design}
      {#key version}
        <button class="ghost small" disabled={!history.canUndo} onclick={undo} title="Undo (Ctrl+Z)" aria-label="Undo">↶</button>
        <button class="ghost small" disabled={!history.canRedo} onclick={redo} title="Redo (Ctrl+Y)" aria-label="Redo">↷</button>
      {/key}
      <div class="seg" role="group" aria-label="View">
        {#each [["canvas", "Canvas"], ["split", "Both"], ["preview", "Preview"]] as [v, l] (v)}
          <button class:on={view === v} onclick={() => (view = v as typeof view)}>{l}</button>
        {/each}
      </div>
      {#if catalog}
        <select bind:value={genTarget} title="Generate for" aria-label="Target" onchange={() => genTarget && !catalog?.backends.includes(genTarget) || genTarget === "python-fastapi" ? apply({ op: "set_target", target: genTarget }) : refresh()}>
          {#each [...catalog.domains, ["backend", "Backend only"]] as [dom, label] (dom)}
            <optgroup {label}>
              {#each catalog.targets.filter((t) => (dom === "webapp" ? t.family === "webapp" || t.id === "python-fastapi" : dom === "backend" ? t.family === "backend" && t.id !== "python-fastapi" : t.family === dom)) as t (t.id)}<option value={t.id}>{t.title}</option>{/each}
            </optgroup>
          {/each}
        </select>
        {#if catalog.targets.find((t) => t.id === genTarget)?.pairs && genTarget !== "python-fastapi"}
          <select value={design.backend ?? ""} title="Backend for the collections" aria-label="Backend" onchange={(e) => apply({ op: "set_backend", backend: e.currentTarget.value })}>
            <option value="">no backend</option>
            {#each catalog.backends as b (b)}<option value={b}>+ {catalog.targets.find((t) => t.id === b)?.title ?? b}</option>{/each}
          </select>
        {/if}
      {/if}
      <label class="small" title="Add a hardened Wolfi Dockerfile, .dockerignore and compose.yaml (written once: your pins and edits stay)"><input type="checkbox" bind:checked={withContainers} /> containers</label>
      <button class="primary small" disabled={busy || errors > 0} onclick={generate} title={errors ? "Fix the errors first" : "Generate code (shows the changes before writing)"}>Generate</button>
    {/if}
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  <div class="col-body body">
    {#if !app.project}
      <p class="faint small pad">Open a project to build a UI.</p>
    {:else if !design}
      <div class="start">
        <h4>New UI design</h4>
        {#if loadError && !/no such file|not found|cannot find/i.test(loadError)}<p class="err small">{loadError}</p>{/if}
        <div class="bar">
          <input class="grow" bind:value={newName} placeholder="Name, e.g. Greenhouse dashboard" />
          <input class="grow mono small" bind:value={path} aria-label="File" spellcheck="false" />
          <button onclick={() => create(null)}>Empty</button>
        </div>
        {#each catalog?.domains ?? [["website", "Website"], ["webapp", "Web app"], ["app", "Desktop/Mobile app"], ["device", "Device (ESP32/MCU)"]] as [dom, label] (dom)}
          {#if starters.some((s) => s.domain === dom)}
            <h5 class="domain">{label}</h5>
            <div class="starters">
              {#each starters.filter((s) => s.domain === dom) as s (s.id)}
                <button class="starter" onclick={() => create(s.id)}>
                  <strong>{s.title}</strong>
                  <span class="faint small">{s.about}</span>
                </button>
              {/each}
            </div>
          {/if}
        {/each}
        <p class="faint small">Designs are saved as <code>ui/&lt;name&gt;.ui.json</code>. Code is generated from hand-written templates: static websites, HTML, React, Vue, Svelte/SvelteKit and Tauri apps with Express, FastAPI or Axum backends, and ESP32, MicroPython and LVGL devices; your code in <code>user-code</code> regions survives regeneration.</p>
      </div>
    {:else if catalog}
      <div class="layout">
        <aside class="left">
          <div class="tabs" role="tablist">
            <button role="tab" aria-selected={left === "palette"} class:on={left === "palette"} onclick={() => (left = "palette")}>Components</button>
            <button role="tab" aria-selected={left === "outline"} class:on={left === "outline"} onclick={() => (left = "outline")}>Outline</button>
          </div>
          {#if left === "palette"}
            <Palette {catalog} target={design.target} {add} />
          {:else}
            <Outline {design} {catalog} {selected} {select} {drop} />
          {/if}
        </aside>

        <main class="center">
          <div class="pages">
            {#each design.pages as p (p.id)}
              <button class="ptab" class:on={page?.id === p.id} onclick={() => ((pageId = p.id), (selected = p.root.id), refresh())} title={p.path || ""}>{p.title}</button>
            {/each}
            <button class="ghost small" onclick={() => apply({ op: "add_page", title: `Page ${design!.pages.length + 1}` })} title="Add a page">+ page</button>
            {#if design.pages.length > 1 && page}<button class="ghost small" onclick={() => apply({ op: "remove_page", id: page!.id })} title="Remove this page">− page</button>{/if}
            <span class="spacer"></span>
            <button class="status" class:bad={errors > 0} onclick={() => (right = "logic")} title={problems.map((p) => `${p.at ? p.at + ": " : ""}${p.message}`).join("\n") || "No problems"}>
              {errors ? `${errors} error${errors > 1 ? "s" : ""}` : "✓"}{warnings ? ` · ${warnings} warning${warnings > 1 ? "s" : ""}` : ""}
            </button>
          </div>
          <div class="stage" class:split={view === "split"}>
            {#if view !== "preview" && page}
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div
                class="canvas"
                bind:this={canvasEl}
                role="tree"
                tabindex="-1"
                aria-label="Design canvas"
                onclick={() => (selected = null)}
                onkeydown={() => {}}
                ondragover={(e) => {
                  if (!dragState.item) return;
                  if (targetAt(e.clientX, e.clientY, e.target as Element)) {
                    e.preventDefault();
                    if (e.dataTransfer) e.dataTransfer.dropEffect = dragState.item.kind === "new" ? "copy" : "move";
                  }
                }}
                ondragleave={(e) => !canvasEl?.contains(e.relatedTarget as Node) && (hint = null)}
                ondrop={(e) => {
                  e.preventDefault();
                  const item = itemOf(e);
                  const t = hint;
                  hint = null;
                  endDrag();
                  if (item && t) drop(item, t.parent, t.index);
                }}
              >
                {#if page.layout !== false && design.shell?.header}<div class="slotlabel">header</div><CanvasNode node={design.shell.header} {catalog} {selected} {unsupported} {select} />{/if}
                <div class="shellrow">
                  {#if page.layout !== false && design.shell?.sidebar}<div class="side"><div class="slotlabel">sidebar</div><CanvasNode node={design.shell.sidebar} {catalog} {selected} {unsupported} {select} /></div>{/if}
                  <div class="pagearea"><CanvasNode node={page.root} {catalog} {selected} {unsupported} {select} /></div>
                </div>
                {#if page.layout !== false && design.shell?.footer}<div class="slotlabel">footer</div><CanvasNode node={design.shell.footer} {catalog} {selected} {unsupported} {select} />{/if}
                {#if hint}<div class="hint" style="left:{hint.x}px;top:{hint.y}px;width:{hint.w}px;height:{hint.h}px"></div>{/if}
              </div>
            {/if}
            {#if view !== "canvas"}
              <div class="pv">
                <div class="seg devices" role="group" aria-label="Preview width">
                  {#each [["phone", "Phone"], ["tablet", "Tablet"], ["desktop", "Desktop"]] as [v, l] (v)}
                    <button class:on={device === v} onclick={() => (device = v as typeof device)}>{l}</button>
                  {/each}
                </div>
                <iframe class="preview" style="width:{WIDTHS[device]}" title="Live preview" sandbox="allow-scripts" srcdoc={previewHtml}></iframe>
              </div>
            {/if}
          </div>
          {#if plan}
            <GeneratePanel {plan} {catalog} {busy} write={writeFiles} close={() => (plan = null)} />
          {/if}
        </main>

        <aside class="right">
          <div class="tabs" role="tablist">
            <button role="tab" aria-selected={right === "props"} class:on={right === "props"} onclick={() => (right = "props")}>Properties</button>
            <button role="tab" aria-selected={right === "logic"} class:on={right === "logic"} onclick={() => (right = "logic")}>Logic</button>
            <button role="tab" aria-selected={right === "pages"} class:on={right === "pages"} onclick={() => (right = "pages")}>Pages</button>
            <button role="tab" aria-selected={right === "data"} class:on={right === "data"} onclick={() => (right = "data")}>Data</button>
          </div>
          {#if right === "props"}
            {#if node}
              <PropsPanel {design} {catalog} {node} {problems} {apply} newHandler={(n, ev) => ((pending = { node: n, event: ev }), (right = "logic"))} />
            {:else}
              <p class="faint small">Select a component on the canvas or in the outline. Arrows move the selection, Alt+arrows reorder, Delete removes, Ctrl+D duplicates, Ctrl+Z / Ctrl+Y undo and redo.</p>
              <p class="faint small">{allNodes(design).length} nodes · {design.state.length} variables · {design.handlers.length} handlers</p>
            {/if}
          {:else if right === "logic"}
            <LogicPanel {design} {catalog} {problems} {apply} {setSettings} bind:pending />
          {:else if right === "pages"}
            <PagesPanel {design} {catalog} {pageId} {apply} open={(id) => ((pageId = id), refresh())} />
          {:else}
            <DataPanel {design} {catalog} {problems} {apply} />
          {/if}
        </aside>
      </div>
    {/if}
  </div>
</section>

<style>
  .body {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 8px 10px;
    overflow: auto;
    min-height: 0;
    container-type: inline-size;
  }
  .layout {
    display: grid;
    grid-template-columns: minmax(150px, 210px) minmax(0, 1fr) minmax(200px, 270px);
    gap: 8px;
    min-height: 0;
    flex: 1;
  }
  @container (max-width: 760px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
      flex: none;
    }
    .left {
      max-height: 200px;
    }
    .right {
      overflow: visible;
    }
    .stage.split {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .left,
  .right {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
    overflow: auto;
  }
  .center {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
    min-height: 0;
  }
  .tabs,
  .seg {
    display: inline-flex;
    gap: 2px;
  }
  .tabs button,
  .seg button,
  .ptab {
    padding: 1px 8px;
    font-size: 12px;
    background: transparent;
    border: 1px solid transparent;
    border-radius: var(--radius);
  }
  .tabs button.on,
  .seg button.on,
  .ptab.on {
    border-color: var(--accent);
    color: var(--accent);
  }
  .pages {
    display: flex;
    gap: 4px;
    align-items: center;
    flex-wrap: wrap;
  }
  .status {
    font-size: 11px;
    padding: 0 8px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    background: transparent;
    color: var(--green, var(--fg-dim));
  }
  .status.bad {
    color: var(--err-fg, var(--red, #e5534b));
    border-color: currentColor;
  }
  .stage {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 8px;
    flex: 1;
    min-height: 320px;
  }
  .stage.split {
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  }
  .canvas {
    position: relative;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg);
    padding: 8px;
    min-height: 300px;
    outline: none;
  }
  .hint {
    position: absolute;
    background: var(--accent);
    border-radius: 1px;
    pointer-events: none;
    box-shadow: 0 0 0 1px var(--bg);
  }
  .pv {
    display: flex;
    flex-direction: column;
    gap: 4px;
    align-items: center;
    min-width: 0;
  }
  .devices {
    align-self: flex-end;
  }
  .slotlabel {
    font-size: 10px;
    color: var(--fg-faint, var(--fg-dim));
    text-transform: uppercase;
    margin: 2px 0;
  }
  .shellrow {
    display: flex;
    gap: 6px;
  }
  .side {
    flex: 0 0 30%;
    min-width: 0;
  }
  .pagearea {
    flex: 1;
    min-width: 0;
  }
  .domain {
    margin: 6px 0 0;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .preview {
    max-width: 100%;
    height: 100%;
    min-height: 300px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: #fff;
  }
  .start {
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-width: 760px;
  }
  .bar {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .grow {
    flex: 1;
    min-width: 140px;
  }
  .starters {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(200px, 1fr));
    gap: 8px;
  }
  .starter {
    display: flex;
    flex-direction: column;
    gap: 4px;
    text-align: left;
    padding: 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel);
    cursor: pointer;
  }
  .starter:hover {
    border-color: var(--accent);
  }
  h4 {
    margin: 0;
    font-size: 13px;
  }
  .small {
    font-size: 12px;
  }
  .mono {
    font-family: var(--mono, monospace);
  }
  .err {
    color: var(--err-fg, var(--red, #e5534b));
  }
  .pad {
    margin: 0;
    padding: 4px 2px;
  }
</style>
