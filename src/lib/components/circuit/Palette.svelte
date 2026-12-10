<script lang="ts">
  import { groupCatalog } from "../../circuit/logic";
  import type { CatalogEntry } from "../../circuit/types";

  // Searchable part palette grouped by category. Pick a part, then click a
  // hole on the breadboard (or "Add without placing" for off-board parts).
  let { catalog, picked, onPick, onAdd }: { catalog: CatalogEntry[]; picked: string | null; onPick: (id: string | null) => void; onAdd: (id: string) => void } = $props();
  let q = $state("");
  let hover = $state<string | null>(null);
  const groups = $derived(groupCatalog(catalog, q));
  // The info panel shows the hovered part, else the picked one (no tooltip over the list).
  const sel = $derived(catalog.find((c) => c.id === (hover ?? picked)) ?? null);
</script>

<div class="pal">
  <input type="search" bind:value={q} placeholder="Search parts (esp32, 5691, i2s, servo…)" aria-label="Search parts" />
  <div class="list" role="listbox" aria-label="Parts">
    {#each groups as g (g.label)}
      <div class="grp small faint">{g.label}</div>
      {#each g.items as e (e.id)}
        <button role="option" aria-selected={picked === e.id} class="item" class:on={picked === e.id} onclick={() => onPick(picked === e.id ? null : e.id)} onmouseenter={() => (hover = e.id)} onmouseleave={() => (hover = null)} onfocus={() => (hover = e.id)} onblur={() => (hover = null)}>
          <span class="nm">{e.name}</span>
          {#if !e.breadboard_friendly}<span class="tagx small faint">off-board</span>{/if}
        </button>
      {/each}
    {:else}
      <div class="faint small pad">No part matches “{q}”.</div>
    {/each}
  </div>
  {#if sel}
    <div class="info small">
      <b>{sel.name}</b>
      <p>{sel.description}</p>
      <p class="faint">{sel.pins.length} pins · {sel.source}</p>
      {#if picked === sel.id}
        <div class="row">
          <span class="faint">Click a hole to place (R rotates).</span>
          <button class="ghost" onclick={() => onAdd(sel.id)}>Add without placing</button>
        </div>
      {:else}
        <p class="faint">Click to pick, then click a hole on the board.</p>
      {/if}
    </div>
  {/if}
</div>

<style>
  .pal {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-height: 0;
    height: 100%;
  }
  .list {
    overflow-y: auto;
    overflow-x: hidden;
    flex: 1;
    min-height: 80px;
  }
  .grp {
    margin: 6px 0 2px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .item {
    display: flex;
    justify-content: space-between;
    gap: 6px;
    width: 100%;
    text-align: left;
    background: transparent;
    border: 1px solid transparent;
    border-radius: var(--radius);
    padding: 2px 6px;
    color: var(--fg);
  }
  .nm {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tagx {
    flex: none;
  }
  .item:hover {
    background: var(--hover);
  }
  .item.on {
    border-color: var(--accent);
    background: var(--cyan-dim, var(--hover));
  }
  .info {
    border-top: 1px solid var(--border);
    padding-top: 6px;
  }
  .info p {
    margin: 4px 0;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .pad {
    padding: 6px;
  }
</style>
