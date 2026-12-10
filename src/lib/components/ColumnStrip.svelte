<script lang="ts">
  import { app, closeAllColumns, closeColumn, columnLabel, COL_MAX_W, COL_MIN_W, dockColumn, focusColumn, moveColumnTo, stackBelow, toggleMaximize, unstack, type Column } from "../state.svelte";
  import { showMenu } from "../contextmenu.svelte";
  import { pathItems } from "../filemenu";

  async function closeWhere(keep: (i: number) => boolean): Promise<void> {
    const ids = app.columns.filter((_, i) => !keep(i)).map((c) => c.id);
    for (const id of ids) {
      const i = app.columns.findIndex((c) => c.id === id);
      if (i >= 0) await closeColumn(i);
    }
  }

  function tabMenu(e: MouseEvent, i: number): void {
    const col = app.columns[i];
    const path = "path" in col && typeof col.path === "string" && col.path ? col.path : null;
    const n = app.columns.length;
    showMenu(e, [
      { label: "Close", shortcut: "Ctrl+K W", action: () => closeColumn(i) },
      { label: "Close others", disabled: n < 2, action: () => closeWhere((k) => k === i) },
      { label: "Close to the right", disabled: i >= n - 1, action: () => closeWhere((k) => k <= i) },
      { label: "Close all", action: () => closeAllColumns() },
      "separator",
      { label: app.maximized === col.id ? "Restore size" : "Maximize", shortcut: "Ctrl+K F", action: () => toggleMaximize(i) },
      col.below ? { label: "Unstack", shortcut: "Ctrl+K ↑", action: () => unstack(i) } : { label: "Stack the next column under this one", shortcut: "Ctrl+K ↓", disabled: i >= n - 1 || !!app.columns[i + 1]?.below, action: () => stackBelow(i) },
      { label: "Move to the dock", shortcut: "Ctrl+K D", action: () => dockColumn(i) },
      { label: "Move left", disabled: i === 0, action: () => moveColumnTo(i, i - 1) },
      { label: "Move right", disabled: i >= n - 1, action: () => moveColumnTo(i, i + 2) },
      ...(path ? ["separator" as const, ...pathItems(path, false).filter((x) => !(x && x !== "separator" && x.label === "Open"))] : []),
    ]);
  }
  import { decay, releaseVelocity, type Sample } from "../kinetic";
  import ColumnView from "./ColumnView.svelte";

  // ---- vertical stacks: drag the gutter to resize
  let resizing: { col: Column; top: number; height: number } | null = null;
  function startResize(e: PointerEvent, col: Column): void {
    const stack = (e.currentTarget as HTMLElement).parentElement!;
    const r = stack.getBoundingClientRect();
    resizing = { col, top: r.top, height: r.height };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function onResize(e: PointerEvent): void {
    if (!resizing) return;
    resizing.col.split = Math.min(0.85, Math.max(0.15, (e.clientY - resizing.top) / resizing.height));
  }

  // ---- column width: drag the divider on a column's right edge
  let widening: { col: Column; x: number; w: number } | null = $state.raw(null);
  const clampW = (w: number) => Math.round(Math.min(COL_MAX_W, Math.max(COL_MIN_W, w)));
  /** The box whose width the grip controls: the stack, or the lane's column. */
  function gripTarget(grip: HTMLElement): HTMLElement | null {
    const host = grip.parentElement;
    if (!host) return null;
    return host.classList.contains("stack") ? host : host.querySelector<HTMLElement>(":scope > section.col");
  }
  function startWiden(e: PointerEvent, col: Column): void {
    if (e.button !== 0) return;
    const grip = e.currentTarget as HTMLElement;
    const box = gripTarget(grip);
    if (!box) return;
    e.preventDefault();
    e.stopPropagation();
    widening = { col, x: e.clientX, w: box.getBoundingClientRect().width };
    grip.setPointerCapture(e.pointerId);
    document.body.classList.add("col-resizing");
  }
  function onWiden(e: PointerEvent): void {
    if (!widening) return;
    widening.col.width = clampW(widening.w + (e.clientX - widening.x));
  }
  function endWiden(): void {
    if (!widening) return;
    widening = null;
    document.body.classList.remove("col-resizing");
  }
  function gripKey(e: KeyboardEvent, col: Column): void {
    const step = e.shiftKey ? 128 : 32;
    const box = gripTarget(e.currentTarget as HTMLElement);
    const w = col.width ?? box?.getBoundingClientRect().width ?? 640;
    if (e.key === "ArrowLeft") col.width = clampW(w - step);
    else if (e.key === "ArrowRight") col.width = clampW(w + step);
    else if (e.key === "Home") delete col.width;
    else return;
    e.preventDefault();
  }

  // ---- momentum panning: middle-button drag anywhere, or drag on empty strip background
  let pan: { start: number; scroll: number; samples: Sample[] } | null = null;
  let glide = 0;
  function panStart(e: PointerEvent): void {
    const onBackground = e.target === strip;
    if (!strip || !(e.button === 1 || (e.button === 0 && onBackground))) return;
    e.preventDefault();
    cancelAnimationFrame(glide);
    pan = { start: e.clientX, scroll: strip.scrollLeft, samples: [{ x: e.clientX, t: performance.now() }] };
    strip.setPointerCapture(e.pointerId);
  }
  function panMove(e: PointerEvent): void {
    if (!pan || !strip) return;
    strip.scrollLeft = pan.scroll - (e.clientX - pan.start);
    pan.samples.push({ x: e.clientX, t: performance.now() });
    if (pan.samples.length > 20) pan.samples.shift();
  }
  function panEnd(): void {
    if (!pan || !strip) return;
    let v = -releaseVelocity(pan.samples, performance.now());
    pan = null;
    let last = performance.now();
    const step = (now: number) => {
      if (!strip || v === 0) return;
      strip.scrollLeft += v * (now - last);
      v = decay(v, now - last);
      last = now;
      glide = requestAnimationFrame(step);
    };
    glide = requestAnimationFrame(step);
  }
  /** A vertical wheel over the tab bar scrolls it sideways. */
  function tabWheel(e: WheelEvent): void {
    const bar = e.currentTarget as HTMLElement;
    if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
      bar.scrollLeft += e.deltaY;
      e.preventDefault();
    }
  }

  // ---- tab drag to reorder
  let dragFrom: number | null = null;

  let strip: HTMLDivElement | undefined = $state();

  // Keep the focused column in view when focus moves by keyboard. Scroll
  // only the strip: scrollIntoView would also scroll every ancestor, which
  // slid the file tree and serial dock sideways with the columns.
  $effect(() => {
    void app.columns.length;
    // Lanes use `display: contents`, so measure the column inside them.
    const lane = strip?.children[app.focused] as HTMLElement | undefined;
    const el = (lane?.classList.contains("lane") ? lane.querySelector("section.col") : lane) as HTMLElement | null | undefined;
    if (!strip || !el) return;
    const left = el.offsetLeft - strip.offsetLeft;
    const right = left + el.offsetWidth;
    const view = { from: strip.scrollLeft, to: strip.scrollLeft + strip.clientWidth };
    let target: number | null = null;
    if (left < view.from) target = left;
    else if (right > view.to) target = Math.min(left, right - strip.clientWidth);
    if (target !== null) strip.scrollTo({ left: target, behavior: "smooth" });
  });

  // Cull columns more than two screens away from the visible strip: they
  // skip layout and paint. Columns on or near screen are never culled, so
  // canvases, CodeMirror and measured layouts there always see real sizes.
  $effect(() => {
    void app.columns.length;
    void app.columns.map((c) => c.below?.id);
    if (!strip || typeof IntersectionObserver === "undefined") return;
    const io = new IntersectionObserver(
      (entries) => {
        for (const e of entries) e.target.classList.toggle("far", !e.isIntersecting);
      },
      { root: strip, rootMargin: "0px 200% 0px 200%" },
    );
    const cols = strip.querySelectorAll("section.col");
    cols.forEach((c) => io.observe(c));
    return () => {
      io.disconnect();
      cols.forEach((c) => c.classList.remove("far"));
    };
  });
</script>

{#if app.columns.length}
  <nav class="col-tabs" aria-label="Open tabs" onwheel={tabWheel}>
    {#each app.columns as col, i (col.id)}
      <div
        role="tab"
        tabindex="-1"
        aria-selected={i === app.focused}
        class="ctab"
        class:on={i === app.focused}
        class:max={app.maximized === col.id}
        draggable="true"
        ondragstart={(e) => {
          dragFrom = i;
          e.dataTransfer?.setData("text/plain", String(i));
        }}
        ondragover={(e) => e.preventDefault()}
        ondrop={(e) => {
          e.preventDefault();
          if (dragFrom !== null) moveColumnTo(dragFrom, i > dragFrom ? i + 1 : i);
          dragFrom = null;
        }}
        ondblclick={() => toggleMaximize(i)}
        oncontextmenu={(e) => tabMenu(e, i)}
        onauxclick={(e) => {
          if (e.button === 1) {
            e.preventDefault();
            void closeColumn(i);
          }
        }}
      >
        <button class="ctl" onclick={() => focusColumn(i)} title={"path" in col && typeof col.path === "string" ? col.path : columnLabel(col)}>
          {columnLabel(col)}{col.below ? ` + ${columnLabel(col.below)}` : ""}{app.dirty[col.id] || (col.below && app.dirty[col.below.id]) ? " •" : ""}
        </button>
        <button class="ctx" onclick={() => closeColumn(i)} aria-label="Close {columnLabel(col)}" title="Close (Ctrl+K W)">✕</button>
      </div>
    {/each}
    <span class="spacer"></span>
    {#if app.columns.length > 1}
      <button class="ctx all" onclick={() => closeAllColumns()} title="Close all open columns">Close all</button>
    {/if}
  </nav>
{/if}

<!-- Straddles the divider line on a column's right edge: drag to set the width, double-click to reset. -->
{#snippet grip(col: Column)}
  {#if app.maximized === null}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div
      class="wgrip"
      class:active={widening?.col === col}
      role="separator"
      aria-orientation="vertical"
      aria-label="Resize {columnLabel(col)}"
      aria-valuemin={COL_MIN_W}
      aria-valuemax={COL_MAX_W}
      aria-valuenow={col.width ?? 640}
      tabindex="-1"
      title="Drag to resize; double-click to reset"
      onpointerdown={(e) => startWiden(e, col)}
      onpointermove={onWiden}
      onpointerup={endWiden}
      onpointercancel={endWiden}
      onlostpointercapture={endWiden}
      ondblclick={() => delete col.width}
      onkeydown={(e) => gripKey(e, col)}
    ></div>
  {/if}
{/snippet}

<div
  class="strip"
  class:maxed={app.maximized !== null}
  bind:this={strip}
  role="presentation"
  onpointerdown={panStart}
  onpointermove={panMove}
  onpointerup={panEnd}
  onpointercancel={panEnd}>
  {#each app.columns as col, i (col.id)}
    {@const userW = col.width ? `${col.width}px` : null}
    <!-- Columns stay mounted when another is maximized (editors keep their state). -->
    {#if col.below}
      <div class="stack" class:hide={app.maximized !== null && app.maximized !== col.id} class:max={app.maximized === col.id} style:--col-user-w={userW} role="presentation" onpointermove={onResize} onpointerup={() => (resizing = null)}>
        <div class="cell" style:flex={col.split ?? 0.5}><ColumnView {col} index={i} /></div>
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div class="gutter" onpointerdown={(e) => startResize(e, col)} ondblclick={() => unstack(i)} title="Drag to resize; double-click to unstack (Ctrl+K ↑)"></div>
        <div class="cell" style:flex={1 - (col.split ?? 0.5)}><ColumnView col={col.below} index={i} /></div>
        {@render grip(col)}
      </div>
    {:else}
      <div class="lane" class:hide={app.maximized !== null && app.maximized !== col.id} class:max={app.maximized === col.id} style:--col-user-w={userW}>
        <ColumnView {col} index={i} />
        {@render grip(col)}
      </div>
    {/if}
  {/each}
  {#if !app.columns.length}
    <div class="empty">
      <p>Open a file from the tree on the left.</p>
      <p class="faint">Ctrl+K P searches notes and code. Ctrl+K S opens project settings.</p>
    </div>
  {/if}
</div>

<style>
  .col-tabs {
    flex: none;
    display: flex;
    align-items: stretch;
    gap: 2px;
    padding: 0 6px;
    height: 28px;
    border-bottom: 1px solid var(--border);
    background: var(--panel);
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
  }
  .ctab {
    display: flex;
    align-items: center;
    flex: none;
    border-bottom: 2px solid transparent;
  }
  .ctab.on {
    border-bottom-color: var(--cyan);
  }
  .ctl {
    min-height: 0;
    height: 100%;
    border: none;
    background: transparent;
    font-size: 12px;
    padding: 0 4px 0 8px;
    color: var(--fg-dim);
    white-space: nowrap;
  }
  .ctab.on .ctl {
    color: var(--fg);
  }
  .ctx {
    min-height: 0;
    height: 20px;
    align-self: center;
    border: none;
    background: transparent;
    padding: 0 5px;
    font-size: 11px;
    color: var(--fg-faint);
    flex: none;
  }
  .ctx:hover {
    color: var(--fg);
  }
  .ctx.all {
    padding: 0 8px;
  }
  .spacer {
    flex: 1;
  }
  .strip {
    flex: 1;
    min-height: 0;
    min-width: 0;
    position: relative;
    display: flex;
    overflow-x: auto;
    overflow-y: hidden;
    scroll-snap-type: x proximity;
    /* Geometry tokens let a design float the columns as cards (app.css, designs.css). */
    padding: var(--strip-pad);
  }
  /* A lane is transparent to layout; it only carries hide/max state. */
  .lane {
    display: contents;
  }
  .lane.hide,
  .stack.hide {
    display: none;
  }
  .lane.max > :global(section.col) {
    flex: 1 1 auto;
  }
  .stack {
    flex: 0 0 var(--col-user-w, 640px);
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-right: 1px solid var(--border);
    margin-right: var(--col-gap);
    position: relative;
  }
  /* Width grip: a hit area centred on the column's right border, taking no layout space.
     In card designs it is the gap between two columns instead. */
  .wgrip {
    flex: 0 0 var(--grip-w);
    margin: 0 var(--grip-m);
    align-self: stretch;
    position: relative;
    z-index: 5;
    cursor: col-resize;
    touch-action: none;
  }
  .stack > .wgrip {
    position: absolute;
    top: 0;
    bottom: 0;
    right: var(--stack-grip-r);
    width: var(--grip-w);
    margin: 0;
  }
  .wgrip::after {
    content: "";
    position: absolute;
    top: 0;
    bottom: 0;
    left: calc(50% - 1px);
    width: 2px;
    background: transparent;
    transition: background 0.1s;
  }
  .wgrip:hover::after,
  .wgrip.active::after,
  .wgrip:focus-visible::after {
    background: var(--cyan);
  }
  .wgrip:focus-visible {
    outline: none;
  }
  .stack.max {
    flex: 1 1 auto;
  }
  .stack .cell {
    min-height: 0;
    display: flex;
  }
  .stack .cell > :global(section.col) {
    flex: 1 1 auto;
    min-width: 0;
    border-right: none;
  }
  .gutter {
    flex: 0 0 5px;
    cursor: row-resize;
    background: var(--border);
  }
  .gutter:hover {
    background: var(--cyan);
  }
  /* Columns far off screen skip layout and paint until scrolled near. */
  .strip:not(.maxed) :global(section.col.far) {
    content-visibility: auto;
    contain-intrinsic-size: auto 640px auto 600px;
  }
  .ctab.max .ctl {
    color: var(--amber);
  }
  .empty {
    margin: auto;
    text-align: center;
    color: var(--fg-dim);
  }
</style>
