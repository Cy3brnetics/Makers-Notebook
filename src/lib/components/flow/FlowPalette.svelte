<script lang="ts">
  import { CATEGORY_VAR, NODE_MIME, paletteGroups } from "../../flow/catalog";

  // Searchable node palette, colour-coded by category. Click (or Enter on
  // the search) adds the node; drag it onto the canvas or between blocks.
  let { variant = "nodes", onadd }: { variant?: "nodes" | "blocks"; onadd: (type: string) => void } = $props();
  let q = $state("");
  const groups = $derived(paletteGroups(q));

  function drag(e: DragEvent, type: string): void {
    e.dataTransfer?.setData(NODE_MIME, type);
    e.dataTransfer?.setData("text/plain", type);
    if (e.dataTransfer) e.dataTransfer.effectAllowed = "copy";
  }
</script>

<div class="palette" class:blocks={variant === "blocks"}>
  <input
    type="search"
    bind:value={q}
    placeholder="Search nodes…"
    aria-label="Search nodes"
    spellcheck="false"
    onkeydown={(e) => {
      const first = groups[0]?.items[0];
      if (e.key === "Enter" && first) onadd(first.type);
    }}
  />
  {#each groups as g (g.category)}
    <section style="--cat: {CATEGORY_VAR[g.category]}" aria-label={g.title}>
      <h5><span class="sw" aria-hidden="true"></span>{g.title}</h5>
      <div class="items">
        {#each g.items as s (s.type)}
          <button class="item" draggable="true" ondragstart={(e) => drag(e, s.type)} onclick={() => onadd(s.type)} title="{s.about}{s.needs ? `\nNeeds: ${s.needs}` : ''}">
            {s.title}
          </button>
        {/each}
      </div>
    </section>
  {:else}
    <p class="faint">No node matches.</p>
  {/each}
</div>

<style>
  .palette {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  input {
    width: 100%;
  }
  h5 {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0 0 4px;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--fg-dim);
  }
  .sw {
    width: 10px;
    height: 10px;
    border-radius: 2px;
    background: var(--cat);
  }
  .items {
    display: flex;
    flex-wrap: wrap;
    gap: 3px;
  }
  .item {
    min-height: 24px;
    font-size: 12px;
    padding: 0 8px;
    border-radius: var(--flow-radius, var(--radius));
    border: 1px solid color-mix(in srgb, var(--cat) 50%, var(--border));
    border-left: 3px solid var(--cat);
    background: var(--panel);
    cursor: grab;
  }
  .item:hover {
    background: color-mix(in srgb, var(--cat) 14%, var(--panel));
  }
  .blocks .item {
    border-radius: 6px 6px 6px 6px;
    border: none;
    background: var(--cat);
    color: var(--on-accent);
    font-weight: 600;
  }
  .blocks .item:hover {
    filter: brightness(1.08);
    background: var(--cat);
  }
  .faint {
    color: var(--fg-faint);
    font-size: 12px;
  }
</style>
