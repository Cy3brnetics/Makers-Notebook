<script lang="ts">
  import { treeDrop } from "../../uibuilder/dnd";
  import { dragState, endDrag, startDrag, DRAG_MIME, type DragItem } from "../../uibuilder/drag.svelte";
  import type { Catalog, Design, UiNode } from "../../uibuilder/types";

  // The design as a tree: click to select, drag to reorder or nest.
  let { design, catalog, selected, select, drop }: { design: Design; catalog: Catalog; selected: string | null; select: (id: string) => void; drop: (item: DragItem, parent: string, index: number) => void } = $props();

  type Row = { node: UiNode; depth: number; parent: string | null; index: number; page: string };
  const rows = $derived.by(() => {
    const out: Row[] = [];
    for (const p of design.pages) {
      const walk = (n: UiNode, depth: number, parent: string | null, index: number) => {
        out.push({ node: n, depth, parent, index, page: p.title });
        n.children?.forEach((c, i) => walk(c, depth + 1, n.id, i));
      };
      walk(p.root, 0, null, 0);
    }
    return out;
  });
  const isContainer = (t: string) => !!catalog.components.find((c) => c.id === t)?.container;
  let hint = $state<{ id: string; where: "before" | "inside" | "after" } | null>(null);

  function itemOf(e: DragEvent): DragItem | null {
    const raw = e.dataTransfer?.getData(DRAG_MIME);
    if (raw) {
      try {
        return JSON.parse(raw) as DragItem;
      } catch {
        /* fall through */
      }
    }
    return dragState.item;
  }

  function over(e: DragEvent, r: Row): void {
    if (!dragState.item) return;
    e.preventDefault();
    const box = (e.currentTarget as HTMLElement).getBoundingClientRect();
    let where = treeDrop(box.top, box.height, e.clientY, isContainer(r.node.type));
    if (!r.parent) where = "inside"; // page roots only take children
    hint = { id: r.node.id, where };
  }

  function dropOn(e: DragEvent, r: Row): void {
    e.preventDefault();
    const item = itemOf(e);
    const h = hint;
    hint = null;
    endDrag();
    if (!item || !h) return;
    if (h.where === "inside") drop(item, r.node.id, r.node.children?.length ?? 0);
    else if (r.parent) drop(item, r.parent, h.where === "before" ? r.index : r.index + 1);
  }
</script>

<div class="outline" role="tree" aria-label="Design outline">
  {#each rows as r (r.node.id)}
    <div
      class="row"
      class:sel={selected === r.node.id}
      class:before={hint?.id === r.node.id && hint.where === "before"}
      class:after={hint?.id === r.node.id && hint.where === "after"}
      class:inside={hint?.id === r.node.id && hint.where === "inside"}
      style="padding-left:{4 + r.depth * 12}px"
      role="treeitem"
      aria-selected={selected === r.node.id}
      tabindex="-1"
      draggable={!!r.parent}
      ondragstart={(e) => startDrag(e, { kind: "move", id: r.node.id })}
      ondragend={() => {
        hint = null;
        endDrag();
      }}
      ondragover={(e) => over(e, r)}
      ondragleave={() => hint?.id === r.node.id && (hint = null)}
      ondrop={(e) => dropOn(e, r)}
      onclick={() => select(r.node.id)}
      onkeydown={(e) => e.key === "Enter" && select(r.node.id)}
    >
      {#if !r.parent}<strong>{r.page}</strong>{:else}<span class="ty">{catalog.components.find((c) => c.id === r.node.type)?.title ?? r.node.type}</span>{/if}
      <span class="id">{r.node.id}</span>
      {#if r.node.bindings}<span class="b" title="Bound to {Object.values(r.node.bindings).join(', ')}">⇄</span>{/if}
      {#if r.node.events}<span class="b" title="Runs {Object.values(r.node.events).join(', ')}">⚡</span>{/if}
    </div>
  {/each}
</div>

<style>
  .outline {
    display: flex;
    flex-direction: column;
    font-size: 12px;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    padding: 1px 4px;
    border-radius: var(--radius);
    cursor: pointer;
    border: 1px solid transparent;
  }
  .row:hover {
    background: var(--hover);
  }
  .row.sel {
    background: var(--hover);
    color: var(--accent);
  }
  .row.before {
    border-top-color: var(--accent);
  }
  .row.after {
    border-bottom-color: var(--accent);
  }
  .row.inside {
    border-color: var(--accent);
  }
  .id {
    color: var(--fg-faint, var(--fg-dim));
    font-family: var(--mono, monospace);
    font-size: 11px;
  }
  .b {
    color: var(--accent);
    font-size: 10px;
  }
</style>
