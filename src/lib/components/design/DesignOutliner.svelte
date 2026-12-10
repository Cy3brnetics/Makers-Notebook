<script lang="ts">
  import type { DesignDoc, DesignObject } from "../../design/doc";
  import { label } from "../../design/compile";

  // Scene tree: click to select (Shift adds), double-click to rename, drag a
  // row onto a group to move it in (onto the empty area: back to the top),
  // eye to hide in the viewport, 🤖 marks objects an AI added.
  let {
    doc,
    selection,
    hidden,
    onselect,
    onrename,
    onreparent,
    ontogglehide,
  }: {
    doc: DesignDoc;
    selection: string[];
    hidden: Set<string>;
    onselect: (id: string, add: boolean) => void;
    onrename: (id: string, name: string) => void;
    onreparent: (id: string, parent: string | null) => void;
    ontogglehide: (id: string) => void;
  } = $props();

  let editing = $state<string | null>(null);
  let draft = $state("");
  let dragId: string | null = null;
  let over = $state<string | null>(null);

  interface Row {
    o: DesignObject;
    depth: number;
  }

  const rows = $derived.by(() => {
    const out: Row[] = [];
    const ids = new Set(doc.objects.map((o) => o.id));
    const walk = (parent: string | undefined, depth: number, seen: Set<string>) => {
      for (const o of doc.objects) {
        const p = o.parent && ids.has(o.parent) ? o.parent : undefined;
        if (p !== parent || seen.has(o.id)) continue;
        seen.add(o.id);
        out.push({ o, depth });
        walk(o.id, depth + 1, seen);
      }
    };
    walk(undefined, 0, new Set());
    return out;
  });

  function icon(o: DesignObject): string {
    const s = o.source;
    if (s.kind === "group") return s.op === "difference" ? "⊖" : s.op === "intersection" ? "⊗" : s.op === "union" ? "⊕" : "▣";
    if (s.kind === "primitive") return { cube: "◻", sphere: "○", cylinder: "▭", cone: "△", torus: "◎" }[s.shape] ?? "◻";
    if (s.kind === "file") return "📄";
    return "⚙";
  }

  function commit(id: string): void {
    const n = draft.trim();
    editing = null;
    onrename(id, n);
  }

  function drop(e: DragEvent, target: DesignObject | null): void {
    e.preventDefault();
    over = null;
    const id = dragId ?? e.dataTransfer?.getData("application/x-blade-object") ?? null;
    dragId = null;
    if (!id || id === target?.id) return;
    if (target && target.source.kind !== "group") return;
    onreparent(id, target?.id ?? null);
  }
</script>

<div
  class="tree"
  role="tree"
  aria-label="Scene"
  tabindex="-1"
  ondragover={(e) => e.preventDefault()}
  ondrop={(e) => drop(e, null)}
>
  {#if !rows.length}
    <p class="faint small pad">Empty. Drag a primitive or a library part into the view.</p>
  {/if}
  {#each rows as r (r.o.id)}
    {@const o = r.o}
    <div
      class="row"
      class:on={selection.includes(o.id)}
      class:over={over === o.id}
      class:dim={hidden.has(o.id) || o.hidden}
      style:padding-left="{6 + r.depth * 12}px"
      role="treeitem"
      aria-selected={selection.includes(o.id)}
      tabindex="0"
      draggable="true"
      ondragstart={(e) => {
        dragId = o.id;
        e.dataTransfer?.setData("application/x-blade-object", o.id);
      }}
      ondragover={(e) => {
        if (o.source.kind === "group") {
          e.preventDefault();
          e.stopPropagation();
          over = o.id;
        }
      }}
      ondragleave={() => (over = over === o.id ? null : over)}
      ondrop={(e) => {
        e.stopPropagation();
        drop(e, o);
      }}
      onclick={(e) => onselect(o.id, e.shiftKey || e.ctrlKey)}
      onkeydown={(e) => {
        if (e.key === "Enter") onselect(o.id, false);
        if (e.key === "F2") {
          editing = o.id;
          draft = o.name ?? "";
        }
      }}
      ondblclick={() => {
        editing = o.id;
        draft = o.name ?? label(o);
      }}
    >
      <span class="ic">{icon(o)}</span>
      {#if editing === o.id}
        <!-- svelte-ignore a11y_autofocus -->
        <input
          class="ren"
          bind:value={draft}
          autofocus
          onclick={(e) => e.stopPropagation()}
          onkeydown={(e) => {
            e.stopPropagation();
            if (e.key === "Enter") commit(o.id);
            if (e.key === "Escape") editing = null;
          }}
          onblur={() => commit(o.id)}
        />
      {:else}
        <span class="nm" title="{o.id}{o.by ? ` · added by ${o.by}` : ''}">{label(o)}</span>
      {/if}
      {#if o.origin === "ai"}<span class="ai" title="Added by an AI{o.by ? ` (${o.by})` : ''}">🤖</span>{/if}
      {#if o.locks && Object.values(o.locks).some(Boolean)}<span class="faint" title="Locked: {Object.keys(o.locks).join(', ')}">🔒</span>{/if}
      <button
        class="ghost eye"
        title={hidden.has(o.id) ? "Show" : "Hide in the view"}
        onclick={(e) => {
          e.stopPropagation();
          ontogglehide(o.id);
        }}>{hidden.has(o.id) ? "◌" : "●"}</button
      >
    </div>
  {/each}
</div>

<style>
  .tree {
    display: flex;
    flex-direction: column;
    min-height: 60px;
    font-size: 12px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 2px 6px;
    cursor: default;
    border-radius: 3px;
    user-select: none;
  }
  .row:hover {
    background: var(--hover, rgba(255, 255, 255, 0.04));
  }
  .row.on {
    background: rgba(59, 130, 246, 0.22);
  }
  .row.over {
    outline: 1px dashed var(--cyan);
  }
  .row.dim .nm {
    opacity: 0.45;
  }
  .ic {
    width: 14px;
    text-align: center;
    opacity: 0.8;
  }
  .nm {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ren {
    flex: 1;
    min-width: 0;
    font-size: 12px;
    padding: 0 3px;
  }
  .ai {
    font-size: 11px;
  }
  .eye {
    min-height: 0;
    padding: 0 4px;
    font-size: 10px;
  }
  .pad {
    padding: 6px;
  }
  .small {
    font-size: 11px;
  }
</style>
