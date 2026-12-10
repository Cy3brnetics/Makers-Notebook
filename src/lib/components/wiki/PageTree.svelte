<script lang="ts">
  // All wikis grouped by source, with a filter and keyboard navigation.
  import type { PageRef, Tree, TreePage } from "../../wiki/types";

  let { trees, selected, onopen, onnew }: { trees: Tree[]; selected: PageRef | null; onopen: (r: PageRef) => void; onnew: (source: string, folder?: string) => void } = $props();

  let filter = $state("");
  let collapsed = $state<Record<string, boolean>>({});
  let cursor = $state(-1);
  let listEl: HTMLDivElement | undefined = $state();

  interface Row {
    source: string;
    page: TreePage;
    depth: number;
  }

  const q = $derived(filter.trim().toLowerCase());
  const groups = $derived(
    trees.map((t) => {
      const pages = t.pages
        .filter((p) => !q || p.title.toLowerCase().includes(q) || p.path.toLowerCase().includes(q) || p.tags.some((g) => g.toLowerCase().includes(q)))
        .slice()
        .sort((a, b) => (a.path === t.home ? -1 : b.path === t.home ? 1 : 0) || a.folder.localeCompare(b.folder) || a.title.localeCompare(b.title));
      return { tree: t, pages };
    }),
  );
  const rows = $derived<Row[]>(groups.flatMap((g) => (collapsed[g.tree.source] && !q ? [] : g.pages.map((p) => ({ source: g.tree.source, page: p, depth: p.folder ? p.folder.split("/").length : 0 })))));

  function keydown(e: KeyboardEvent): void {
    if (!rows.length) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      cursor = Math.max(0, Math.min(rows.length - 1, cursor + (e.key === "ArrowDown" ? 1 : -1)));
      listEl?.querySelector<HTMLElement>(`[data-i="${cursor}"]`)?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter" && cursor >= 0) {
      e.preventDefault();
      const r = rows[cursor];
      onopen({ source: r.source, path: r.page.path });
    }
  }

  const rowIndex = (source: string, path: string) => rows.findIndex((r) => r.source === source && r.page.path === path);
</script>

<aside class="tree">
  <input class="filter" placeholder="Filter pages…" bind:value={filter} onkeydown={keydown} aria-label="Filter pages" />
  <div class="list" bind:this={listEl} role="tree" aria-label="Wiki pages" tabindex="0" onkeydown={keydown}>
    {#each groups as g (g.tree.source)}
      <div class="group" role="group">
        <div class="ghead">
          <button class="toggle" onclick={() => (collapsed[g.tree.source] = !collapsed[g.tree.source])} aria-expanded={!collapsed[g.tree.source]} title={g.tree.project_root ?? ""}>
            <span class="caret">{collapsed[g.tree.source] && !q ? "▸" : "▾"}</span>
            <span class="gname">{g.tree.name}</span>
          </button>
          {#if g.tree.own}<span class="badge" title="The open project">this project</span>{:else if g.tree.kind === "Vault"}<span class="badge">shared</span>{:else}<span class="badge" title="Another project's wiki: read-only here">other</span>{/if}
          <span class="count faint">{g.pages.length}</span>
          <button class="add" title="New page in {g.tree.name}" onclick={() => onnew(g.tree.source)}>+</button>
        </div>
        {#if !collapsed[g.tree.source] || q}
          {#each g.pages as p (p.path)}
            {@const i = rowIndex(g.tree.source, p.path)}
            <button
              class="item"
              role="treeitem"
              aria-selected={selected?.source === g.tree.source && selected?.path === p.path}
              class:sel={selected?.source === g.tree.source && selected?.path === p.path}
              class:cur={i === cursor}
              class:hidden={p.hidden}
              data-i={i}
              style="padding-left: {10 + (p.folder ? p.folder.split('/').length : 0) * 10}px"
              title={p.hidden ? "Hidden by that project's privacy policy" : `${p.path} · ${p.backlinks} backlinks`}
              onclick={() => {
                cursor = i;
                onopen({ source: g.tree.source, path: p.path });
              }}
            >
              {#if p.path === g.tree.home}<span class="faint">⌂</span>{/if}
              {#if p.folder}<span class="folder faint">{p.folder}/</span>{/if}{p.title}
              {#if p.hidden}<span class="faint">🔒</span>{/if}
            </button>
          {/each}
        {/if}
      </div>
    {/each}
    {#if !trees.length}<p class="faint pad">No Markdown wikis registered.</p>{/if}
  </div>
</aside>

<style>
  .tree {
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-right: 1px solid var(--border);
    background: var(--panel);
  }
  .filter {
    margin: 6px;
  }
  .list {
    overflow: auto;
    flex: 1;
    min-height: 0;
    padding-bottom: 12px;
    outline: none;
  }
  .ghead {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 6px 6px 2px;
    position: sticky;
    top: 0;
    background: var(--panel);
  }
  .toggle {
    border: none;
    background: none;
    min-height: 0;
    padding: 0;
    display: flex;
    gap: 4px;
    align-items: center;
    flex: 1;
    min-width: 0;
    color: var(--fg);
    font-weight: 600;
    font-size: 12px;
  }
  .gname {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .caret {
    width: 10px;
    color: var(--fg-dim);
  }
  .count {
    font-size: 11px;
  }
  .add {
    min-height: 0;
    padding: 0 5px;
    border: 1px solid transparent;
    background: none;
    color: var(--fg-dim);
  }
  .add:hover {
    border-color: var(--border);
  }
  .item {
    display: block;
    width: 100%;
    text-align: left;
    border: none;
    background: none;
    min-height: 0;
    padding: 2px 8px;
    font-size: 12.5px;
    color: var(--fg);
    border-radius: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .item:hover {
    background: var(--hover);
  }
  .item.cur {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .item.hidden {
    color: var(--fg-faint);
  }
  .folder {
    font-size: 11px;
  }
  .pad {
    padding: 8px;
  }
</style>
