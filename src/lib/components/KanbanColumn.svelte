<script lang="ts">
  import { onMount } from "svelte";
  import { api, type FileView, type KanbanBoard, type KanbanOp } from "../api";
  import { app, editorIsDirty, errorText, openFile, toast, type Column , closeColumn } from "../state.svelte";

  let { column, index }: { column: Extract<Column, { kind: "kanban" }>; index: number } = $props();

  let file = $state<FileView | null>(null);
  let board = $state<KanbanBoard | null>(null);
  let raw = $state(false);
  let drag = $state<{ col: number; index: number } | null>(null);
  let over = $state<{ col: number; index: number } | null>(null);
  let adding = $state<Record<number, string>>({});
  let newColumn = $state("");
  let busy = false;

  async function load(): Promise<void> {
    try {
      file = await api.readFile(column.path);
      if (file.text === null) throw new Error("Not a text file.");
      board = await api.mdKanban(file.text);
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
  }

  /** Apply one edit: transform the text in Rust, then write it back with the file's own encoding. */
  async function edit(op: KanbanOp): Promise<void> {
    if (!file || file.text === null || busy) return;
    if (editorIsDirty(column.path)) {
      toast("Save the editor first; the board would overwrite your unsaved changes.", "error");
      return;
    }
    busy = true;
    try {
      const next = await api.mdKanbanEdit(file.text, op);
      const eol = file.line_ending === "crlf" ? "crlf" : file.line_ending === "cr" ? "cr" : "lf";
      await api.writeFile(column.path, next, file.encoding, eol);
      window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: column.path, from: "kanban" } }));
      await load();
    } catch (e) {
      toast(errorText(e), "error", 6000);
    } finally {
      busy = false;
    }
  }

  function drop(col: number, at: number): void {
    const from = drag;
    drag = over = null;
    if (!from) return;
    // Dropping below the original position in the same column shifts by one.
    const to = from.col === col && from.index < at ? at - 1 : at;
    if (from.col === col && from.index === to) return;
    void edit({ op: "move_card", from_col: from.col, from_index: from.index, to_col: col, to_index: to });
  }

  async function addCard(col: number): Promise<void> {
    const t = (adding[col] ?? "").trim();
    if (!t) return;
    adding[col] = "";
    await edit({ op: "add_card", col, text: t });
  }

  // Reload when the editor saves this file; ignore our own writes.
  function onChanged(e: Event): void {
    const d = (e as CustomEvent<{ path: string; from: string }>).detail;
    if (d.path === column.path && d.from !== "kanban") void load();
  }

  onMount(() => {
    void load();
    window.addEventListener("mn:file-changed", onChanged);
    return () => window.removeEventListener("mn:file-changed", onChanged);
  });
</script>

<section class="col" class:focused={app.columns[app.focused]?.id === column.id} style="--col-w: 900px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">{board?.title ?? column.path.split("/").pop()} · board</span>
    <span class="spacer"></span>
    <button class="ghost" onclick={() => openFile(column.path)} title="Open the Markdown source">Source</button>
    <button class="ghost" onclick={load} title="Reload from disk">⟳</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  {#if board}
    <div class="board">
      {#each board.columns as col, ci (col.line)}
        <div class="lane" ondragover={(e) => { e.preventDefault(); over = { col: ci, index: col.cards.length }; }} ondrop={() => drop(ci, over?.index ?? col.cards.length)} role="list">
          <div class="lane-head">
            <input
              class="lane-title"
              type="text"
              value={col.title}
              onchange={(e) => edit({ op: "rename_column", col: ci, title: e.currentTarget.value })}
              aria-label="Column title"
            />
            <span class="faint mono">{col.cards.length}</span>
            <button class="ghost" disabled={ci === 0} onclick={() => edit({ op: "move_column", from: ci, to: ci - 1 })} title="Move column left">‹</button>
            <button class="ghost" disabled={ci === board.columns.length - 1} onclick={() => edit({ op: "move_column", from: ci, to: ci + 1 })} title="Move column right">›</button>
          </div>

          {#each col.cards as card, k (card.line)}
            <div
              class="card"
              class:done={card.checked}
              class:over={over?.col === ci && over?.index === k && drag !== null}
              draggable="true"
              role="listitem"
              ondragstart={() => (drag = { col: ci, index: k })}
              ondragend={() => (drag = over = null)}
              ondragover={(e) => { e.preventDefault(); e.stopPropagation(); over = { col: ci, index: k }; }}
              ondrop={(e) => { e.stopPropagation(); drop(ci, k); }}
            >
              <div class="row">
                {#if card.checked !== null}
                  <input type="checkbox" checked={card.checked} onchange={(e) => edit({ op: "toggle", line: card.line, checked: e.currentTarget.checked })} aria-label="Done" />
                {/if}
                <span class="title">{card.title}</span>
                <button class="ghost x" onclick={() => edit({ op: "delete_card", col: ci, index: k })} title="Delete card">✕</button>
              </div>
              {#if card.meta.priority || card.meta.due || card.meta.tags.length || card.subtasks[1]}
                <div class="chips">
                  {#if card.meta.priority}<span class="chip p{card.meta.priority}">{["", "high", "medium", "low"][card.meta.priority]}</span>{/if}
                  {#if card.meta.due}<span class="chip due">{card.meta.due}</span>{/if}
                  {#each card.meta.tags as t (t)}<span class="chip tag">#{t}</span>{/each}
                  {#if card.subtasks[1]}
                    <span class="chip sub" title="sub-tasks done">{card.subtasks[0]}/{card.subtasks[1]}</span>
                  {/if}
                </div>
              {/if}
            </div>
          {/each}

          <form class="add" onsubmit={(e) => { e.preventDefault(); void addCard(ci); }}>
            <input type="text" placeholder="Add card…" bind:value={adding[ci]} />
          </form>
        </div>
      {/each}

      <form class="lane new" onsubmit={(e) => { e.preventDefault(); const t = newColumn.trim(); if (t) { newColumn = ""; void edit({ op: "add_column", title: t }); } }}>
        <input type="text" placeholder="New column…" bind:value={newColumn} />
      </form>
    </div>
  {:else}
    <div class="col-body faint">Loading…</div>
  {/if}
</section>

<style>
  .board {
    flex: 1;
    min-height: 0;
    display: flex;
    gap: 10px;
    padding: 10px;
    overflow: auto;
    align-items: flex-start;
  }
  .lane {
    flex: 0 0 240px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-height: 100%;
    overflow: auto;
  }
  .lane.new {
    background: transparent;
    border-style: dashed;
  }
  .lane-head {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .lane-title {
    flex: 1;
    border-color: transparent;
    background: transparent;
    font-weight: 600;
  }
  .card {
    background: var(--panel-2);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px 8px;
    cursor: grab;
  }
  .card.over {
    border-color: var(--cyan);
    box-shadow: 0 -2px 0 var(--cyan);
  }
  .card.done .title {
    color: var(--fg-faint);
    text-decoration: line-through;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: flex-start;
  }
  .title {
    flex: 1;
    overflow-wrap: anywhere;
  }
  .x {
    min-height: auto;
    padding: 0 4px;
    opacity: 0.4;
  }
  .card:hover .x {
    opacity: 1;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin-top: 4px;
  }
  .chip {
    font-size: 11px;
    padding: 0 6px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
  }
  .chip.p1 {
    color: var(--red);
    border-color: rgba(239, 68, 68, 0.5);
  }
  .chip.p2 {
    color: var(--amber);
    border-color: color-mix(in srgb, var(--accent-2) 50%, transparent);
  }
  .chip.due {
    color: var(--cyan);
  }
  .add input,
  .new input {
    width: 100%;
  }
</style>
