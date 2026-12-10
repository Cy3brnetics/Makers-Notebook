<script lang="ts">
  import { endDrag, pointerDrag, startDrag } from "../../uibuilder/drag.svelte";
  import type { Catalog } from "../../uibuilder/types";

  // Searchable, grouped component palette. Drag onto the canvas or outline,
  // or press Enter / click to add into the selected container.
  let { catalog, target, add }: { catalog: Catalog; target: string; add: (type: string) => void } = $props();
  let q = $state("");

  const groups = $derived.by(() => {
    const words = q.trim().toLowerCase().split(/\s+/).filter(Boolean);
    const out = new Map<string, typeof catalog.components>();
    for (const c of catalog.components) {
      if (c.id === "page") continue;
      const hay = `${c.id} ${c.title} ${c.group} ${c.about}`.toLowerCase();
      if (!words.every((w) => hay.includes(w))) continue;
      out.set(c.group, [...(out.get(c.group) ?? []), c]);
    }
    return [...out.entries()];
  });
</script>

<div class="palette">
  <input class="q" bind:value={q} placeholder="Search components…" spellcheck="false" aria-label="Search components" />
  {#each groups as [group, items] (group)}
    <div class="group">
      <h5>{group}</h5>
      <div class="items">
        {#each items as c (c.id)}
          <button
            class="item"
            class:off={!c.targets.includes(target)}
            draggable="true"
            ondragstart={(e) => startDrag(e, { kind: "new", type: c.id })}
            ondragend={endDrag}
            onpointerdown={(e) => pointerDrag(e, { kind: "new", type: c.id })}
            onclick={() => add(c.id)}
            title="{c.about}{c.targets.includes(target) ? '' : ` (not available for ${target})`}{c.a11y ? `\n\nAccessibility: ${c.a11y}` : ''}"
          >{c.title}</button>
        {/each}
      </div>
    </div>
  {:else}
    <p class="faint small">No component matches.</p>
  {/each}
</div>

<style>
  .palette {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .q {
    width: 100%;
  }
  h5 {
    margin: 2px 0;
    font-size: 11px;
    color: var(--fg-dim);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .items {
    display: flex;
    flex-wrap: wrap;
    gap: 3px;
  }
  .item {
    font-size: 12px;
    padding: 2px 7px;
    border-radius: var(--radius);
    border: 1px solid var(--border);
    background: var(--panel);
    cursor: grab;
    touch-action: none;
  }
  .item:hover {
    border-color: var(--accent);
  }
  .item.off {
    opacity: 0.5;
    text-decoration: line-through;
  }
  .small {
    font-size: 12px;
  }
</style>
