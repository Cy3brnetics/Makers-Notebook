<script lang="ts">
  import {
    app,
    columnLabel,
    dockAdd,
    dockClose,
    dockColumn,
    dockShow,
    saveDock,
    undockColumn,
    type DockTab,
  } from "../state.svelte";
  import SerialPanel from "./SerialPanel.svelte";
  import { terminalHost } from "../terminalhost.svelte";
  import NotesPanel from "./NotesPanel.svelte";
  import ColumnView from "./ColumnView.svelte";

  let menu = $state(false);
  let dragging: { y: number; h: number } | null = null;

  const open = $derived(app.dock.mode === "open");

  function label(t: DockTab): string {
    if (t.kind === "column") return columnLabel(t.column);
    if (t.kind === "serial") return "Serial";
    if (t.kind === "notes") return "Notes";
    const n = app.dock.tabs.filter((x) => x.kind === "terminal");
    return n.length > 1 ? `Terminal ${n.indexOf(t) + 1}` : "Terminal";
  }

  function pick(t: DockTab): void {
    // Clicking the active tab of a minimized dock restores it.
    dockShow(t.id);
  }

  function setMode(m: "open" | "minimized" | "hidden"): void {
    app.dock.mode = m;
    saveDock();
  }

  function startResize(e: PointerEvent): void {
    dragging = { y: e.clientY, h: app.dock.height };
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
  }

  function onResize(e: PointerEvent): void {
    if (!dragging) return;
    const max = Math.round(window.innerHeight * 0.8);
    app.dock.height = Math.min(max, Math.max(120, dragging.h + dragging.y - e.clientY));
  }

  function endResize(): void {
    if (dragging) saveDock();
    dragging = null;
  }

  function add(kind: "serial" | "terminal" | "notes"): void {
    menu = false;
    dockAdd(kind, kind === "terminal");
  }

  function moveHere(i: number): void {
    menu = false;
    dockColumn(i);
  }
</script>

<svelte:window onclick={(e) => menu && !(e.target as Element).closest(".add") && (menu = false)} />

<section
  class="dock"
  class:minimized={app.dock.mode === "minimized"}
  class:hidden={app.dock.mode === "hidden"}
  style:height={open ? `${app.dock.height}px` : undefined}
  onfocusin={() => (app.focused = -1)}
>
  {#if open}
    <div
      class="grip"
      role="separator"
      aria-orientation="horizontal"
      aria-label="Resize dock"
      onpointerdown={startResize}
      onpointermove={onResize}
      onpointerup={endResize}
      ondblclick={() => {
        app.dock.height = 280;
        saveDock();
      }}
    ></div>
  {/if}
  <nav class="tabs">
    {#each app.dock.tabs as t (t.id)}
      <div class="tab" class:on={t.id === app.dock.active}>
        <button class="tl" onclick={() => pick(t)} title={t.kind === "column" && "path" in t.column ? t.column.path : label(t)}>
          {label(t)}{t.kind === "column" && app.dirty[t.column.id] ? " •" : ""}
        </button>
        {#if t.kind === "column" || t.kind === "terminal"}
          <button class="tx" onclick={() => undockColumn(t.id)} title="Move back to the column strip">↑</button>
        {/if}
        <button class="tx" onclick={() => dockClose(t.id)} title={t.kind === "terminal" ? "Close (ends the shell)" : "Close"}>✕</button>
      </div>
    {/each}
    <div class="add">
      <button class="tx plus" onclick={() => (menu = !menu)} title="Add a panel" aria-haspopup="menu" aria-expanded={menu}>+</button>
      {#if menu}
        <div class="menu" role="menu">
          <button role="menuitem" onclick={() => add("serial")}>Serial monitor</button>
          <button role="menuitem" onclick={() => add("terminal")}>New terminal</button>
          <button role="menuitem" onclick={() => add("notes")}>Notepad</button>
          {#if app.columns.length}
            <div class="sep faint">Move a column here</div>
            {#each app.columns as c, i (c.id)}
              <button role="menuitem" onclick={() => moveHere(i)}>{columnLabel(c)}</button>
            {/each}
          {/if}
        </div>
      {/if}
    </div>
    <span class="spacer"></span>
    {#if open}
      <button class="tx" onclick={() => setMode("minimized")} title="Minimize (Ctrl+K M)">▾</button>
    {:else}
      <button class="tx" onclick={() => setMode("open")} title="Restore (Ctrl+K M)">▴</button>
    {/if}
    <button class="tx" onclick={() => setMode("hidden")} title="Hide the dock (sessions keep running)">✕</button>
  </nav>

  <div class="body" class:collapsed={!open}>
    {#each app.dock.tabs as t (t.id)}
      <div class="panel" class:active={t.id === app.dock.active}>
        {#if t.kind === "serial"}
          <SerialPanel />
        {:else if t.kind === "terminal"}
          <div style="height:100%" use:terminalHost={{ id: t.id, visible: open && t.id === app.dock.active }}></div>
        {:else if t.kind === "notes"}
          <NotesPanel />
        {:else if t.kind === "column"}
          <ColumnView col={t.column} index={-1} />
        {/if}
      </div>
    {/each}
    {#if !app.dock.tabs.length}
      <p class="faint empty">Empty dock. Use + to add a serial monitor, terminal, notepad or any column.</p>
    {/if}
  </div>
</section>

<style>
  .dock {
    position: relative;
    flex: none;
    min-width: 0;
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--border);
    background: var(--panel);
    overflow: clip;
  }
  .dock.hidden {
    display: none;
  }
  .grip {
    position: absolute;
    top: -3px;
    left: 0;
    right: 0;
    height: 6px;
    cursor: ns-resize;
    z-index: 5;
  }
  .grip:hover {
    background: var(--cyan-dim);
  }
  .tabs {
    flex: none;
    display: flex;
    align-items: stretch;
    gap: 2px;
    padding: 0 6px;
    height: 30px;
    border-bottom: 1px solid var(--border);
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
  }
  .minimized .tabs {
    border-bottom: none;
  }
  .tab {
    display: flex;
    align-items: center;
    flex: none;
    border-bottom: 2px solid transparent;
  }
  .tab.on {
    border-bottom-color: var(--cyan);
  }
  .tl {
    min-height: 0;
    height: 100%;
    border: none;
    background: transparent;
    font-size: 12px;
    padding: 0 6px 0 8px;
    color: var(--fg-dim);
    white-space: nowrap;
  }
  .tab.on .tl {
    color: var(--fg);
  }
  .tx {
    min-height: 0;
    height: 22px;
    align-self: center;
    border: none;
    background: transparent;
    padding: 0 5px;
    font-size: 11px;
    color: var(--fg-faint);
    flex: none;
  }
  .tx:hover {
    color: var(--fg);
  }
  .plus {
    font-size: 14px;
  }
  .add {
    position: relative;
    display: flex;
    align-items: center;
  }
  .menu {
    position: fixed;
    margin-top: 0;
    transform: translateY(-100%);
    z-index: 50;
    display: flex;
    flex-direction: column;
    min-width: 200px;
    max-height: 60vh;
    overflow: auto;
    background: var(--panel-2);
    border: 1px solid var(--border-strong);
    border-radius: 6px;
    padding: 4px;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5);
  }
  .menu button {
    justify-content: flex-start;
    border: none;
    background: transparent;
    font-size: 12px;
    min-height: 26px;
  }
  .menu button:hover {
    background: var(--cyan-dim);
  }
  .sep {
    font-size: 10px;
    text-transform: uppercase;
    padding: 6px 8px 2px;
    border-top: 1px solid var(--border);
    margin-top: 4px;
  }
  .spacer {
    flex: 1;
  }
  .body {
    flex: 1;
    min-height: 0;
    position: relative;
  }
  .body.collapsed {
    display: none;
  }
  .panel {
    position: absolute;
    inset: 0;
    display: none;
    min-width: 0;
  }
  .panel.active {
    display: flex;
  }
  .panel > :global(*) {
    flex: 1 1 auto;
    min-width: 0;
  }
  /* A column moved here fills the dock instead of keeping its strip width. */
  .panel > :global(.col) {
    flex: 1 1 auto;
    max-width: none;
    border-right: none;
  }
  .empty {
    padding: 12px;
  }
</style>
