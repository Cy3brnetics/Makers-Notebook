<script lang="ts">
  import { routeOf } from "../../uibuilder/ops";
  import type { Catalog, Design, Op } from "../../uibuilder/types";

  // Pages and routes: title, path (with :params), whether the layout shell
  // wraps it, SEO description, nav visibility; and the shell's slots.
  let { design, catalog, pageId, apply, open }: { design: Design; catalog: Catalog; pageId: string; apply: (op: Op) => void; open: (id: string) => void } = $props();
  let newTitle = $state("");
</script>

<div class="pages">
  <h5>Pages and routes</h5>
  {#each design.pages as p, i (p.id)}
    <div class="page" class:on={p.id === pageId}>
      <div class="line">
        <button class="link" onclick={() => open(p.id)} title="Show on the canvas"><code>{routeOf(design, p.id)}</code></button>
        <span class="spacer"></span>
        {#if design.pages.length > 1}<button class="ghost small" onclick={() => apply({ op: "remove_page", id: p.id })} aria-label="Remove page {p.title}">✕</button>{/if}
      </div>
      <div class="grid">
        <label for="uib-pg-t-{p.id}">title</label>
        <input id="uib-pg-t-{p.id}" value={p.title} onchange={(e) => apply({ op: "set_page", id: p.id, title: e.currentTarget.value })} />
        <label for="uib-pg-p-{p.id}">path</label>
        <input id="uib-pg-p-{p.id}" class="mono" value={p.path ?? ""} placeholder={i === 0 ? "/" : "/" + p.id.replace(/_/g, "-")} spellcheck="false" onchange={(e) => apply({ op: "set_page", id: p.id, path: e.currentTarget.value.trim() })} title="/about, /items/:id (params start with :)" />
        <label for="uib-pg-d-{p.id}">description</label>
        <input id="uib-pg-d-{p.id}" value={p.description ?? ""} placeholder="for search engines" onchange={(e) => apply({ op: "set_page", id: p.id, description: e.currentTarget.value })} />
      </div>
      <div class="line small">
        <label><input type="checkbox" checked={p.layout !== false} onchange={(e) => apply({ op: "set_page", id: p.id, layout: e.currentTarget.checked })} /> layout shell</label>
        <label><input type="checkbox" checked={p.hidden === true} onchange={(e) => apply({ op: "set_page", id: p.id, hidden: e.currentTarget.checked })} /> hide from nav</label>
      </div>
    </div>
  {/each}
  <form
    class="line"
    onsubmit={(e) => {
      e.preventDefault();
      if (newTitle.trim()) apply({ op: "add_page", title: newTitle.trim() });
      newTitle = "";
    }}
  >
    <input class="grow" bind:value={newTitle} placeholder="New page title" aria-label="New page title" />
    <button class="small" type="submit" disabled={!newTitle.trim()}>Add page</button>
  </form>

  <h5>Layout shell</h5>
  <p class="faint small">Areas shared by every page that uses the shell: put a navbar in the header, a sidebar nav, a footer or a tab bar.</p>
  {#each catalog.slots as slot (slot)}
    <label class="line small"><input type="checkbox" checked={!!design.shell?.[slot]} onchange={(e) => apply({ op: "set_shell", slot, enabled: e.currentTarget.checked })} /> {slot}</label>
  {/each}
</div>

<style>
  .pages {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
  }
  h5 {
    margin: 6px 0 0;
    font-size: 11px;
    color: var(--fg-dim);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .page {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .page.on {
    border-color: var(--accent);
  }
  .grid {
    display: grid;
    grid-template-columns: 76px 1fr;
    gap: 4px 6px;
    align-items: center;
  }
  .grid label {
    color: var(--fg-dim);
  }
  .line {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .spacer {
    flex: 1;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    color: var(--accent);
    cursor: pointer;
  }
  .mono {
    font-family: var(--mono, monospace);
  }
  .small {
    font-size: 12px;
    margin: 0;
  }
</style>
