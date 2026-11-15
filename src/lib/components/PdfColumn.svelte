<script lang="ts">
  import { onMount, tick } from "svelte";
  import { api } from "../api";
  import { COLORS, dragRect, newId, notesPath, parseNotes, serialize, toMarkdown, type NotesFile, type PdfNote } from "../pdfnotes";
  import { app, closeColumn, errorText, toast, type Column } from "../state.svelte";
  import type { PDFDocumentProxy } from "pdfjs-dist";

  // PDF datasheet viewer and annotator (Phase 10). Pages render lazily; drag
  // a box in Highlight mode to add a note. Notes live in `<file>.notes.json`.
  let { column, index }: { column: Extract<Column, { kind: "pdf" }>; index: number } = $props();

  let doc: PDFDocumentProxy | null = null;
  let pages = $state<{ n: number; w: number; h: number }[]>([]);
  let zoom = $state(1);
  let fitWidth = $state(true);
  let error = $state<string | null>(null);
  let notes = $state<NotesFile>({ version: 1, pdf: "", notes: [] });
  let mode = $state<"read" | "mark">("read");
  let color = $state(COLORS[0]);
  let selected = $state<string | null>(null);
  let drag = $state<{ page: number; x0: number; y0: number; x1: number; y1: number } | null>(null);
  let q = $state("");
  let hits = $state<{ page: number; rect: [number, number, number, number] }[]>([]);
  let searching = $state(false);
  let scroller: HTMLDivElement | undefined = $state();
  let current = $state(1);
  const rendered = new Map<number, number>(); // page → scale it was drawn at
  const canvases = new Map<number, HTMLCanvasElement>();
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  const name = $derived(column.path.split("/").pop() ?? column.path);
  const scale = $derived(zoom);

  async function load(): Promise<void> {
    try {
      const pdfjs = await import("pdfjs-dist");
      const worker = (await import("pdfjs-dist/build/pdf.worker.min.mjs?url")).default;
      pdfjs.GlobalWorkerOptions.workerSrc = worker;
      const bytes = await api.readBytes(column.path);
      doc = await pdfjs.getDocument({ data: new Uint8Array(bytes) }).promise;
      const out: { n: number; w: number; h: number }[] = [];
      for (let n = 1; n <= doc.numPages; n++) {
        const vp = (await doc.getPage(n)).getViewport({ scale: 1 });
        out.push({ n, w: vp.width, h: vp.height });
      }
      pages = out;
      try {
        notes = parseNotes((await api.readFile(notesPath(column.path))).text, column.path);
      } catch {
        notes = { version: 1, pdf: column.path, notes: [] };
      }
      await tick();
      fit();
    } catch (e) {
      error = errorText(e);
    }
  }

  function fit(): void {
    if (!fitWidth || !scroller || !pages.length) return;
    const widest = Math.max(...pages.map((p) => p.w));
    zoom = Math.max(0.3, Math.min(4, (scroller.clientWidth - 24) / widest));
  }

  // Render pages near the viewport at the current zoom.
  async function renderVisible(): Promise<void> {
    if (!doc || !scroller) return;
    const top = scroller.scrollTop, bottom = top + scroller.clientHeight;
    for (const el of scroller.querySelectorAll<HTMLElement>(".page")) {
      const n = Number(el.dataset.page);
      const near = el.offsetTop < bottom + 800 && el.offsetTop + el.offsetHeight > top - 800;
      if (el.offsetTop <= top + scroller.clientHeight / 3) current = n;
      if (!near || rendered.get(n) === scale) continue;
      rendered.set(n, scale);
      const cv = canvases.get(n);
      if (!cv) continue;
      const page = await doc.getPage(n);
      const dpr = window.devicePixelRatio || 1;
      const vp = page.getViewport({ scale: scale * dpr });
      cv.width = Math.floor(vp.width);
      cv.height = Math.floor(vp.height);
      const ctx = cv.getContext("2d");
      if (ctx) await page.render({ canvas: cv, canvasContext: ctx, viewport: vp }).promise.catch(() => rendered.delete(n));
    }
  }

  $effect(() => {
    void scale;
    void pages.length;
    tick().then(renderVisible);
  });

  function canvasFor(el: HTMLCanvasElement, n: number) {
    canvases.set(n, el);
    rendered.delete(n);
    return { destroy: () => canvases.delete(n) };
  }

  function frac(e: PointerEvent, el: HTMLElement): [number, number] {
    const r = el.getBoundingClientRect();
    return [(e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height];
  }

  function down(e: PointerEvent, page: number): void {
    if (mode !== "mark" || e.button !== 0) return;
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const [x, y] = frac(e, el);
    drag = { page, x0: x, y0: y, x1: x, y1: y };
  }

  function move(e: PointerEvent): void {
    if (!drag) return;
    const [x, y] = frac(e, e.currentTarget as HTMLElement);
    drag.x1 = x;
    drag.y1 = y;
  }

  async function up(): Promise<void> {
    if (!drag) return;
    const r = dragRect(drag.x0, drag.y0, drag.x1, drag.y1);
    const page = drag.page;
    drag = null;
    if (!r) return;
    const n: PdfNote = { id: newId(), page, rect: r, color, text: "", created: new Date().toISOString() };
    notes.notes.push(n);
    selected = n.id;
    save();
    await tick();
    document.querySelector<HTMLTextAreaElement>(`[data-note="${n.id}"] textarea`)?.focus();
  }

  function save(): void {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      try {
        await api.writeFile(notesPath(column.path), serialize(notes), "utf-8", "lf");
      } catch (e) {
        toast(`Couldn't save notes: ${errorText(e)}`, "error");
      }
    }, 400);
  }

  function remove(id: string): void {
    notes.notes = notes.notes.filter((n) => n.id !== id);
    if (selected === id) selected = null;
    save();
  }

  function goto(page: number, y = 0): void {
    const el = scroller?.querySelector<HTMLElement>(`.page[data-page="${page}"]`);
    if (el && scroller) scroller.scrollTo({ top: el.offsetTop + y * el.offsetHeight - 40, behavior: "instant" as ScrollBehavior });
  }

  function pick(n: PdfNote): void {
    selected = n.id;
    goto(n.page, n.rect[1]);
  }

  async function search(e?: SubmitEvent): Promise<void> {
    e?.preventDefault();
    hits = [];
    const t = q.trim().toLowerCase();
    if (!doc || !t) return;
    searching = true;
    try {
      for (let n = 1; n <= doc.numPages; n++) {
        const page = await doc.getPage(n);
        const vp = page.getViewport({ scale: 1 });
        const tc = await page.getTextContent();
        for (const it of tc.items) {
          if (!("str" in it) || !it.str.toLowerCase().includes(t)) continue;
          const [, , , d, x, y] = it.transform as number[];
          const h = Math.abs(d) || it.height || 8;
          const [x0, y0, x1, y1] = vp.convertToViewportRectangle([x, y, x + it.width, y + h]);
          const r = dragRect(x0 / vp.width, y0 / vp.height, x1 / vp.width, y1 / vp.height, 0);
          if (r) hits.push({ page: n, rect: r });
        }
      }
      if (hits.length) goto(hits[0].page, hits[0].rect[1]);
      else toast(`"${q}" not found`, "info");
    } finally {
      searching = false;
    }
  }

  async function copyMarkdown(): Promise<void> {
    try {
      await navigator.clipboard.writeText(toMarkdown(notes));
      toast("Notes copied as Markdown", "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  const hitPages = $derived([...new Set(hits.map((h) => h.page))]);
  const sorted = $derived([...notes.notes].sort((a, b) => a.page - b.page || a.rect[1] - b.rect[1]));
  const pct = (v: number) => `${(v * 100).toFixed(3)}%`;

  onMount(() => {
    void load();
    const ro = new ResizeObserver(() => fit());
    if (scroller) ro.observe(scroller);
    return () => {
      ro.disconnect();
      clearTimeout(saveTimer);
      void doc?.destroy();
    };
  });
</script>

<section class="col" class:focused={app.columns[app.focused]?.id === column.id} style="--col-w: 900px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name" title={column.path}>{name}</span>
    <span class="faint small">{pages.length ? `p.${current}/${pages.length}` : ""}</span>
    <button class="ghost" class:on={mode === "mark"} onclick={() => (mode = mode === "mark" ? "read" : "mark")} title="Drag a box on the page to add a note">Highlight</button>
    {#if mode === "mark"}
      {#each COLORS as c (c)}<button class="swatch" class:on={color === c} style:background={c} onclick={() => (color = c)} aria-label="Colour {c}"></button>{/each}
    {/if}
    <button class="ghost" onclick={() => { fitWidth = false; zoom = Math.max(0.3, zoom / 1.2); }} title="Zoom out">−</button>
    <span class="small mono">{Math.round(zoom * 100)}%</span>
    <button class="ghost" onclick={() => { fitWidth = false; zoom = Math.min(4, zoom * 1.2); }} title="Zoom in">+</button>
    <button class="ghost" class:on={fitWidth} onclick={() => { fitWidth = true; fit(); }}>Fit</button>
    <span class="spacer"></span>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body pdf">
    <div class="pages" bind:this={scroller} onscroll={renderVisible}>
      {#if error}<p class="bad">{error}</p>{/if}
      {#each pages as p (p.n)}
        <div class="page" data-page={p.n} style:width="{p.w * scale}px" style:height="{p.h * scale}px">
          <canvas use:canvasFor={p.n}></canvas>
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <div class="overlay" class:mark={mode === "mark"} onpointerdown={(e) => down(e, p.n)} onpointermove={move} onpointerup={up}>
            {#each notes.notes.filter((n) => n.page === p.n) as n (n.id)}
              <button class="hl" class:sel={selected === n.id} style:left={pct(n.rect[0])} style:top={pct(n.rect[1])} style:width={pct(n.rect[2])} style:height={pct(n.rect[3])} style:--c={n.color} title={n.text} onclick={() => (selected = n.id)} onpointerdown={(e) => mode === "read" && e.stopPropagation()} aria-label="Note: {n.text || 'highlight'}"></button>
            {/each}
            {#each hits.filter((h) => h.page === p.n) as h, i (i)}
              <i class="hit" style:left={pct(h.rect[0])} style:top={pct(h.rect[1])} style:width={pct(h.rect[2])} style:height={pct(h.rect[3])}></i>
            {/each}
            {#if drag && drag.page === p.n}
              {@const r = dragRect(drag.x0, drag.y0, drag.x1, drag.y1, 0)}
              {#if r}<i class="draft" style:left={pct(r[0])} style:top={pct(r[1])} style:width={pct(r[2])} style:height={pct(r[3])} style:--c={color}></i>{/if}
            {/if}
          </div>
        </div>
      {/each}
    </div>
    <aside>
      <form onsubmit={search} class="find">
        <input type="search" placeholder="Find in PDF" bind:value={q} aria-label="Find in PDF" />
        <button type="submit" disabled={searching || !q.trim()}>{searching ? "…" : "Find"}</button>
      </form>
      {#if hitPages.length}
        <div class="hitpages small">{hits.length} match{hits.length === 1 ? "" : "es"}: {#each hitPages as pg (pg)}<button class="ghost tiny" onclick={() => goto(pg)}>p.{pg}</button>{/each}</div>
      {/if}
      <div class="nhead"><b class="small">Notes ({notes.notes.length})</b><span class="spacer"></span>{#if notes.notes.length}<button class="ghost tiny" onclick={copyMarkdown}>Copy as Markdown</button>{/if}</div>
      {#each sorted as n (n.id)}
        <div class="note" class:sel={selected === n.id} data-note={n.id} style:--c={n.color}>
          <div class="nrow"><button class="ghost tiny" onclick={() => pick(n)}>p.{n.page}</button><span class="spacer"></span><button class="ghost tiny" onclick={() => remove(n.id)} aria-label="Delete note">✕</button></div>
          <textarea rows="2" placeholder="Note…" bind:value={n.text} oninput={save} onfocus={() => (selected = n.id)}></textarea>
        </div>
      {:else}
        <p class="faint small">Turn on Highlight and drag a box over a pin table, a max rating or a register to note it. Notes are saved in {notesPath(name)}.</p>
      {/each}
    </aside>
  </div>
</section>

<style>
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  .on {
    color: var(--amber);
  }
  .swatch {
    width: 14px;
    height: 14px;
    min-height: 0;
    padding: 0;
    border-radius: 50%;
    border: 2px solid transparent;
  }
  .swatch.on {
    border-color: var(--fg);
  }
  .pdf {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 230px;
    min-height: 0;
    padding: 0;
  }
  .pages {
    overflow: auto;
    background: #26262b;
    padding: 12px;
    min-height: 0;
  }
  .page {
    position: relative;
    margin: 0 auto 12px;
    background: #fff;
    box-shadow: 0 1px 6px #0008;
  }
  .page canvas {
    width: 100%;
    height: 100%;
    display: block;
  }
  .overlay {
    position: absolute;
    inset: 0;
  }
  .overlay.mark {
    cursor: crosshair;
  }
  .hl,
  .draft,
  .hit {
    position: absolute;
    display: block;
    padding: 0;
    min-height: 0;
    border: 1px solid var(--c, #facc15);
    background: color-mix(in srgb, var(--c, #facc15) 28%, transparent);
    mix-blend-mode: multiply;
    border-radius: 2px;
  }
  .hl.sel {
    outline: 2px solid var(--c);
    outline-offset: 1px;
  }
  .hit {
    --c: #f97316;
    pointer-events: none;
  }
  .draft {
    pointer-events: none;
  }
  aside {
    border-left: 1px solid var(--border);
    padding: 8px;
    overflow: auto;
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-height: 0;
  }
  .find {
    display: flex;
    gap: 4px;
  }
  .find input {
    flex: 1;
    min-width: 0;
  }
  .nhead,
  .nrow {
    display: flex;
    align-items: center;
  }
  .note {
    border-left: 3px solid var(--c);
    padding-left: 6px;
  }
  .note.sel {
    background: var(--panel-2);
  }
  .note textarea {
    width: 100%;
    resize: vertical;
    font-size: 12px;
  }
  .bad {
    color: var(--red);
  }
</style>
