<script lang="ts">
  // Wiki column: project wikis, shared vaults and offline ZIM archives
  // across projects (docs/wiki-manager.md).
  import { onMount } from "svelte";
  import { app, closeColumn, errorText, toast } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import type { WikiTab } from "../../wiki/commands";
  import type { PageRef, Tree } from "../../wiki/types";
  import PageTree from "./PageTree.svelte";
  import PageView from "./PageView.svelte";
  import CrossSearch from "./CrossSearch.svelte";
  import GraphView from "./GraphView.svelte";
  import HealthPanel from "./HealthPanel.svelte";
  import SourcesPanel from "./SourcesPanel.svelte";
  import ZimViewer from "./ZimViewer.svelte";
  import ContextPanel from "./ContextPanel.svelte";
  import RenameDialog from "./RenameDialog.svelte";
  import NewPageDialog from "./NewPageDialog.svelte";

  type WikiColumnState = { tab?: string; source?: string; page?: string; action?: string; zim?: string; zimPath?: string };
  let { column = {}, index }: { column?: WikiColumnState; index: number } = $props();

  const TABS: { id: WikiTab; label: string }[] = [
    { id: "pages", label: "Pages" },
    { id: "search", label: "Search" },
    { id: "graph", label: "Graph" },
    { id: "health", label: "Health" },
    { id: "sources", label: "Sources" },
    { id: "offline", label: "Offline" },
    { id: "context", label: "AI context" },
  ];

  // The column object only seeds the initial view.
  const init = () => ({
    tab: (column.tab as WikiTab) ?? "pages",
    selected: column.source && column.page ? { source: column.source, path: column.page } : null,
    zim: column.zim ? { source: column.zim, path: column.zimPath ?? "" } : null,
    related: column.action === "related",
    action: column.action,
  });
  const seed = init();
  let tab = $state<WikiTab>(seed.tab);
  let selected = $state<PageRef | null>(seed.selected);
  let zim = $state<{ source: string; path: string } | null>(seed.zim);
  let trees = $state<Tree[]>([]);
  let loading = $state(false);
  let dialog = $state<null | { kind: "rename" | "promote"; page: PageRef } | { kind: "new"; source?: string; title?: string; folder?: string }>(null);
  let related = $state(seed.related);
  let reloadKey = $state(0);

  const project = $derived(app.project?.root ?? null);

  async function loadTrees(): Promise<void> {
    loading = true;
    try {
      trees = await wikiApi.tree(project);
      if (!selected) {
        const own = trees.find((t) => t.own) ?? trees[0];
        const first = own?.home ?? own?.pages.find((p) => !p.hidden)?.path;
        if (own && first) selected = { source: own.source, path: first };
      }
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      loading = false;
    }
  }

  function openPage(r: PageRef): void {
    selected = r;
    tab = "pages";
  }

  function openZim(source: string, path: string): void {
    zim = { source, path };
    tab = "offline";
  }

  function changed(): void {
    reloadKey++;
    void loadTrees();
  }

  function onTabKey(e: KeyboardEvent): void {
    const i = TABS.findIndex((t) => t.id === tab);
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      e.preventDefault();
      const n = (i + (e.key === "ArrowRight" ? 1 : TABS.length - 1)) % TABS.length;
      tab = TABS[n].id;
      document.getElementById(`wiki-tab-${index}-${tab}`)?.focus();
    }
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "F2" && e.shiftKey && selected) {
      e.preventDefault();
      dialog = { kind: "rename", page: selected };
    }
  }

  onMount(() => {
    void (async () => {
      // First run: register the wikis of known projects (read-only discovery).
      try {
        const roots = [...new Set([project, ...app.recent].filter((x): x is string => !!x))];
        if (roots.length) await wikiApi.discover(roots);
      } catch {
        // registry unreadable: the Sources tab shows why
      }
      await loadTrees();
      if (seed.action === "new-page") dialog = { kind: "new" };
      if (seed.action === "rename" && selected) dialog = { kind: "rename", page: selected };
      if (seed.action === "promote" && selected) dialog = { kind: "promote", page: selected };
      if (seed.action === "toc" && selected) {
        try {
          const g = await wikiApi.insertToc(selected.source, selected.path, true);
          toast(g.written ? "Table of contents inserted" : "Table of contents is up to date", "ok");
          changed();
        } catch (e) {
          toast(errorText(e), "error");
        }
      }
    })();
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section class="col wiki" onfocusin={() => (app.focused = index)} onkeydown={onKey} style="--col-w: 980px" aria-label="Wiki">
  <header>
    <span class="name">Wiki</span>
    <div class="tabs" role="tablist" aria-label="Wiki views" tabindex="-1" onkeydown={onTabKey}>
      {#each TABS as t (t.id)}
        <button
          id={`wiki-tab-${index}-${t.id}`}
          role="tab"
          class="tab"
          class:on={tab === t.id}
          aria-selected={tab === t.id}
          tabindex={tab === t.id ? 0 : -1}
          onclick={() => (tab = t.id)}>{t.label}</button
        >
      {/each}
    </div>
    <span class="spacer"></span>
    {#if loading}<span class="faint small">indexing…</span>{/if}
    <button class="ghost" title="New page from a template (Ctrl+Alt+N)" onclick={() => (dialog = { kind: "new", source: selected?.source })}>New</button>
    <button class="ghost" title="Re-read all sources" onclick={async () => { await wikiApi.refresh(null).catch((e) => toast(errorText(e), "error")); changed(); }}>↻</button>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close">✕</button>
  </header>
  <div class="body" role="tabpanel">
    {#if tab === "pages"}
      <div class="split">
        <PageTree {trees} {selected} onopen={openPage} onnew={(source, folder) => (dialog = { kind: "new", source, folder })} />
        <div class="main">
          {#if selected}
            {#key `${selected.source}:${selected.path}:${reloadKey}`}
              <PageView
                page={selected}
                {project}
                {related}
                onopen={openPage}
                onzim={openZim}
                onrename={(p) => (dialog = { kind: "rename", page: p })}
                onpromote={(p) => (dialog = { kind: "promote", page: p })}
                oncreate={(source, title) => (dialog = { kind: "new", source: source ?? undefined, title })}
                onchanged={changed}
                ontogglerelated={() => (related = !related)}
              />
            {/key}
          {:else if !loading}
            <div class="empty">
              <p>No wiki pages yet.</p>
              <p class="faint">Add a project wiki, a notes folder or an offline archive in <button class="link" onclick={() => (tab = "sources")}>Sources</button>.</p>
            </div>
          {/if}
        </div>
      </div>
    {:else if tab === "search"}
      <CrossSearch {project} onopen={openPage} onzim={openZim} />
    {:else if tab === "graph"}
      <GraphView {project} onopen={openPage} />
    {:else if tab === "health"}
      <HealthPanel {project} {trees} onopen={openPage} onrename={(p) => (dialog = { kind: "rename", page: p })} oncreate={(source, title) => (dialog = { kind: "new", source: source ?? undefined, title })} onchanged={changed} />
    {:else if tab === "sources"}
      <SourcesPanel {project} onchanged={changed} />
    {:else if tab === "offline"}
      <ZimViewer {project} initial={zim} />
    {:else if tab === "context"}
      <ContextPanel {project} onopen={openPage} onchanged={changed} />
    {/if}
  </div>
  {#if dialog && (dialog.kind === "rename" || dialog.kind === "promote")}
    <RenameDialog
      mode={dialog.kind}
      page={dialog.page}
      {trees}
      onclose={() => (dialog = null)}
      ondone={(to) => {
        dialog = null;
        if (to) selected = to;
        changed();
      }}
    />
  {:else if dialog && dialog.kind === "new"}
    <NewPageDialog
      {trees}
      {project}
      source={dialog.source}
      title={dialog.title}
      folder={dialog.folder}
      onclose={() => (dialog = null)}
      ondone={(r) => {
        dialog = null;
        selected = r;
        tab = "pages";
        changed();
      }}
    />
  {/if}
</section>

<style>
  .wiki .tabs {
    display: flex;
    gap: 2px;
    overflow-x: auto;
  }
  .wiki .tab {
    border: none;
    background: transparent;
    color: var(--fg-dim);
    padding: 3px 8px;
    border-bottom: 2px solid transparent;
    border-radius: 0;
    min-height: 0;
    font-size: 12px;
  }
  .wiki .tab.on {
    color: var(--fg);
    border-bottom-color: var(--accent);
  }
  .wiki .tab:focus-visible {
    outline: 1px solid var(--accent);
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .split {
    display: grid;
    grid-template-columns: minmax(180px, 260px) 1fr;
    flex: 1;
    min-height: 0;
  }
  .main {
    min-width: 0;
    min-height: 0;
    overflow: auto;
  }
  .empty {
    padding: 24px;
  }
  .small {
    font-size: 11px;
  }
  .wiki :global(.faint) {
    color: var(--fg-faint);
  }
  .wiki :global(.dim) {
    color: var(--fg-dim);
  }
  .wiki :global(button.link) {
    border: none;
    background: none;
    padding: 0;
    min-height: 0;
    color: var(--accent);
    cursor: pointer;
    text-align: left;
  }
  .wiki :global(button.link:hover) {
    text-decoration: underline;
  }
  .wiki :global(.badge) {
    display: inline-block;
    font-size: 10px;
    padding: 0 5px;
    border-radius: 8px;
    border: 1px solid var(--border);
    color: var(--fg-dim);
    vertical-align: middle;
    white-space: nowrap;
  }
  .wiki :global(.badge.warn) {
    color: var(--amber);
    border-color: var(--amber);
  }
  .wiki :global(.badge.bad) {
    color: var(--red);
    border-color: var(--red);
  }
  .wiki :global(.panel) {
    padding: 10px 12px;
    overflow: auto;
    flex: 1;
    min-height: 0;
  }
  .wiki :global(.row) {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .wiki :global(.sel) {
    background: var(--hover);
    outline: 1px solid var(--accent);
  }
  .wiki :global(h3) {
    font-size: 13px;
    margin: 14px 0 6px;
  }
  @media (max-width: 720px) {
    .split {
      grid-template-columns: 1fr;
    }
  }
</style>
