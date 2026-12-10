<script lang="ts">
  // Cross-project search: grouped by project/source, arrow keys move, the
  // selection previews, Enter opens (own pages in the editor, others
  // read-only in the wiki, ZIM articles in the offline viewer).
  import { onMount, tick } from "svelte";
  import { createRenderer } from "../../markdown";
  import { errorText, openFile } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import { flatten, groupHits, highlight, move } from "../../wiki/searchnav";
  import type { Hit, PageRef, PageView, Scope, SourceHealth, ZimArticle } from "../../wiki/types";

  let { project, onopen, onzim }: { project: string | null; onopen: (r: PageRef) => void; onzim: (s: string, p: string) => void } = $props();

  let query = $state("");
  let scopeKind = $state<"all" | "project" | "pick">("all");
  let picked = $state<string[]>([]);
  let sources = $state<SourceHealth[]>([]);
  let hits = $state<Hit[]>([]);
  let sel = $state(-1);
  let error = $state("");
  let preview = $state<{ kind: "page"; v: PageView; html: string } | { kind: "zim"; a: ZimArticle } | null>(null);
  let inputEl: HTMLInputElement | undefined = $state();
  let listEl: HTMLDivElement | undefined = $state();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pTimer: ReturnType<typeof setTimeout> | undefined;
  let seq = 0;
  const md = createRenderer();

  const groups = $derived(groupHits(hits));
  const flat = $derived(flatten(groups));
  const scope = $derived<Scope>(scopeKind === "pick" ? picked : scopeKind);

  function run(): void {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      const my = ++seq;
      if (!query.trim()) {
        hits = [];
        sel = -1;
        preview = null;
        return;
      }
      try {
        const r = await wikiApi.search(query, scope, project, 80);
        if (my !== seq) return;
        hits = r;
        error = "";
        sel = r.length ? 0 : -1;
        showPreview();
      } catch (e) {
        error = errorText(e);
      }
    }, 150);
  }

  function showPreview(): void {
    clearTimeout(pTimer);
    const h = flat[sel];
    if (!h) {
      preview = null;
      return;
    }
    pTimer = setTimeout(async () => {
      try {
        if (h.kind === "zim") preview = { kind: "zim", a: await wikiApi.zimArticle(h.source, h.path) };
        else {
          const v = await wikiApi.page(h.source, h.path, project);
          preview = { kind: "page", v, html: v.text != null ? md.render(v.text) : "" };
        }
      } catch {
        preview = null;
      }
    }, 120);
  }

  function openHit(h: Hit): void {
    if (h.kind === "zim") return onzim(h.source, h.path);
    void wikiApi
      .page(h.source, h.path, project)
      .then((v) => (v.project_path ? openFile(v.project_path, h.line != null ? { line: h.line + 1, column: 1 } : undefined) : onopen({ source: h.source, path: h.path })))
      .catch(() => onopen({ source: h.source, path: h.path }));
  }

  async function keydown(e: KeyboardEvent): Promise<void> {
    if (["ArrowDown", "ArrowUp", "PageDown", "PageUp"].includes(e.key) || ((e.key === "Home" || e.key === "End") && e.ctrlKey)) {
      e.preventDefault();
      sel = move(sel, e.key, flat.length);
      showPreview();
      await tick();
      listEl?.querySelector<HTMLElement>(`[data-i="${sel}"]`)?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter" && flat[sel]) {
      e.preventDefault();
      openHit(flat[sel]);
    } else if (e.key === "Escape") {
      query = "";
      run();
    }
  }

  onMount(async () => {
    inputEl?.focus();
    try {
      sources = await wikiApi.sources(project);
    } catch {
      sources = [];
    }
  });
</script>

<div class="cs">
  <div class="top row">
    <input bind:this={inputEl} class="q" placeholder="Search all wikis and offline archives…" bind:value={query} oninput={run} onkeydown={keydown} aria-label="Search wikis" aria-controls="wiki-search-results" />
    <select bind:value={scopeKind} onchange={run} aria-label="Scope">
      <option value="all">All sources</option>
      <option value="project">This project</option>
      <option value="pick">Choose…</option>
    </select>
  </div>
  {#if scopeKind === "pick"}
    <div class="row pick">
      {#each sources.filter((s) => s.enabled) as s (s.id)}
        <label class="chk"><input type="checkbox" checked={picked.includes(s.id)} onchange={(e) => { picked = (e.target as HTMLInputElement).checked ? [...picked, s.id] : picked.filter((x) => x !== s.id); run(); }} /> {s.name}</label>
      {/each}
    </div>
  {/if}
  {#if error}<p class="notice err">{error}</p>{/if}
  <div class="res">
    <div class="list" id="wiki-search-results" bind:this={listEl} role="listbox" aria-label="Results">
      {#each groups as g (g.key)}
        <div class="ghead">{g.label} <span class="faint">({g.hits.length})</span></div>
        {#each g.hits as h (h.source + h.path)}
          {@const i = flat.indexOf(h)}
          <button
            class="hit"
            class:sel={i === sel}
            role="option"
            aria-selected={i === sel}
            data-i={i}
            onmouseenter={() => { sel = i; showPreview(); }}
            onclick={() => openHit(h)}
          >
            <div class="t">
              {#each highlight(h.title, query) as seg, k (k)}{#if seg.hit}<mark>{seg.text}</mark>{:else}{seg.text}{/if}{/each}
              {#if h.local_only}<span class="badge warn">local only</span>{/if}
              {#if h.kind === "zim"}<span class="badge">offline</span>{/if}
            </div>
            {#if h.snippet}<div class="s faint">{#if h.heading}<span class="dim">§ {h.heading} — </span>{/if}{#each highlight(h.snippet, query) as seg, k (k)}{#if seg.hit}<mark>{seg.text}</mark>{:else}{seg.text}{/if}{/each}</div>{/if}
          </button>
        {/each}
      {:else}
        {#if query.trim()}<p class="faint pad">No matches.</p>{:else}<p class="faint pad">Type to search page titles and text in every enabled wiki, and article titles in offline archives. ↑↓ to move, Enter to open.</p>{/if}
      {/each}
    </div>
    <div class="preview" aria-live="polite">
      {#if preview?.kind === "page"}
        <div class="faint small">{preview.v.source_name} · {preview.v.page.path}</div>
        {#if preview.v.hidden_reason}<p class="faint">Hidden: {preview.v.hidden_reason}</p>{:else}<article class="md">{@html preview.html}</article>{/if}
      {:else if preview?.kind === "zim"}
        <div class="faint small">{preview.a.source} · {preview.a.path}</div>
        <article class="md">{@html preview.a.html}</article>
      {:else}
        <p class="faint pad">Preview</p>
      {/if}
    </div>
  </div>
</div>

<style>
  .cs {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
  }
  .top {
    padding: 8px;
    border-bottom: 1px solid var(--border);
  }
  .q {
    flex: 1;
    min-width: 200px;
  }
  .pick {
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
    font-size: 12px;
  }
  .chk {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .res {
    display: grid;
    grid-template-columns: minmax(240px, 1fr) 1.2fr;
    flex: 1;
    min-height: 0;
  }
  .list {
    overflow: auto;
    border-right: 1px solid var(--border);
  }
  .ghead {
    position: sticky;
    top: 0;
    background: var(--panel);
    font-size: 11px;
    font-weight: 600;
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
  }
  .hit {
    display: block;
    width: 100%;
    text-align: left;
    border: none;
    border-radius: 0;
    background: none;
    padding: 5px 10px;
    min-height: 0;
    color: var(--fg);
  }
  .hit:hover {
    background: var(--hover);
  }
  .t {
    font-size: 13px;
  }
  .s {
    font-size: 11.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  mark {
    background: color-mix(in srgb, var(--accent) 25%, transparent);
    color: inherit;
  }
  .preview {
    overflow: auto;
    padding: 10px 14px;
    font-size: 13px;
  }
  .preview :global(img) {
    max-width: 100%;
  }
  .small {
    font-size: 11px;
  }
  .pad {
    padding: 10px;
  }
  @media (max-width: 760px) {
    .res {
      grid-template-columns: 1fr;
    }
    .preview {
      display: none;
    }
  }
</style>
