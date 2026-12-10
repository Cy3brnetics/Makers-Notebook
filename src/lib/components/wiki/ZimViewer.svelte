<script lang="ts">
  // Offline wiki viewer for Kiwix ZIM archives. Articles arrive sanitized
  // (no scripts, images inlined from the archive); internal links navigate
  // inside the archive, external links are copied, never opened.
  import { onMount, tick } from "svelte";
  import { api } from "../../api";
  import { app, errorText, openFile, toast } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import { move } from "../../wiki/searchnav";
  import type { SourceHealth, TitleHit, ZimArticle, ZimInfo } from "../../wiki/types";

  let { project, initial }: { project: string | null; initial: { source: string; path: string } | null } = $props();

  let archives = $state<SourceHealth[]>([]);
  let source = $state("");
  let info = $state<ZimInfo | null>(null);
  let query = $state("");
  let hits = $state<TitleHit[]>([]);
  let sel = $state(-1);
  let article = $state<ZimArticle | null>(null);
  let error = $state("");
  let history = $state<string[]>([]);
  let pos = $state(-1);
  let articleEl: HTMLElement | undefined = $state();
  let timer: ReturnType<typeof setTimeout> | undefined;

  async function pickSource(id: string): Promise<void> {
    source = id;
    history = [];
    pos = -1;
    hits = [];
    try {
      info = await wikiApi.zimInfo(id);
      await go("");
    } catch (e) {
      error = errorText(e);
    }
  }

  async function go(path: string, push = true): Promise<void> {
    try {
      article = await wikiApi.zimArticle(source, path);
      error = "";
      if (push) {
        history = [...history.slice(0, pos + 1), article.path];
        pos = history.length - 1;
      }
      await tick();
      articleEl?.scrollTo({ top: 0 });
    } catch (e) {
      error = errorText(e);
    }
  }

  function search(): void {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      if (!query.trim() || !source) {
        hits = [];
        return;
      }
      try {
        hits = await wikiApi.zimSearch(source, query, 40);
        sel = hits.length ? 0 : -1;
      } catch (e) {
        error = errorText(e);
      }
    }, 120);
  }

  function keydown(e: KeyboardEvent): void {
    if (["ArrowDown", "ArrowUp", "PageDown", "PageUp"].includes(e.key)) {
      e.preventDefault();
      sel = move(sel, e.key, hits.length);
    } else if (e.key === "Enter" && hits[sel]) {
      e.preventDefault();
      void go(hits[sel].path);
      hits = [];
    } else if (e.key === "Escape") {
      hits = [];
    }
  }

  function onClick(e: MouseEvent): void {
    const a = (e.target as HTMLElement).closest("a");
    if (!a) return;
    e.preventDefault();
    const z = a.getAttribute("data-zim");
    const ext = a.getAttribute("data-ext");
    const href = a.getAttribute("href") ?? "";
    if (z) void go(z);
    else if (ext) {
      void navigator.clipboard.writeText(ext).catch(() => undefined);
      toast(`External link copied (not opened): ${ext}`, "info");
    } else if (href.startsWith("#") && href.length > 1) {
      articleEl?.querySelector(`[id="${CSS.escape(href.slice(1))}"]`)?.scrollIntoView({ block: "start" });
    }
  }

  async function copyMarkdown(): Promise<void> {
    if (!article) return;
    try {
      const g = await wikiApi.zimMarkdown(source, article.path);
      await navigator.clipboard.writeText(g.text);
      toast("Copied as Markdown", "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function saveNote(): Promise<void> {
    if (!article || !app.project) return;
    try {
      const g = await wikiApi.zimMarkdown(source, article.path);
      const dest = prompt("Save as note:", `notes/offline/${g.path}`);
      if (!dest) return;
      await api.createFile(dest);
      await api.writeFile(dest, g.text, "utf-8", "lf");
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      openFile(dest);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(async () => {
    try {
      archives = (await wikiApi.sources(project)).filter((s) => s.kind === "Zim" && s.enabled);
    } catch (e) {
      error = errorText(e);
    }
    const first = initial?.source ?? archives[0]?.id;
    if (first) {
      await pickSource(first);
      if (initial?.path) await go(initial.path);
    }
  });
</script>

<div class="zv">
  <div class="top row">
    <select value={source} onchange={(e) => pickSource((e.target as HTMLSelectElement).value)} aria-label="Archive">
      {#each archives as a (a.id)}<option value={a.id}>{a.zim?.title || a.name}</option>{/each}
    </select>
    <button class="ghost" disabled={pos <= 0} onclick={() => { pos--; void go(history[pos], false); }} aria-label="Back" title="Back">←</button>
    <button class="ghost" disabled={pos >= history.length - 1} onclick={() => { pos++; void go(history[pos], false); }} aria-label="Forward" title="Forward">→</button>
    <button class="ghost" onclick={() => go("")} title="Main page">⌂</button>
    <div class="searchbox">
      <input placeholder="Search titles…" bind:value={query} oninput={search} onkeydown={keydown} aria-label="Search article titles" aria-controls="zim-hits" />
      {#if hits.length}
        <div class="hits" id="zim-hits" role="listbox">
          {#each hits as h, i (h.path)}
            <button class="hit" class:sel={i === sel} role="option" aria-selected={i === sel} onmouseenter={() => (sel = i)} onclick={() => { void go(h.path); hits = []; }}>{h.title}{#if h.redirect}<span class="faint"> ↪</span>{/if}</button>
          {/each}
        </div>
      {/if}
    </div>
    <span class="spacer"></span>
    {#if article}
      <button class="ghost" onclick={copyMarkdown}>Copy as Markdown</button>
      {#if app.project}<button class="ghost" onclick={saveNote}>Save to note</button>{/if}
    {/if}
  </div>
  {#if info}<div class="info faint">{info.title || info.path} · {info.article_count} articles · {info.language} · {info.date} · {info.search}</div>{/if}
  {#if error}<p class="notice err">{error}</p>{/if}
  {#if !archives.length}
    <div class="empty"><p>No offline archives yet.</p><p class="faint">Add a <code>.zim</code> file (offline Wikipedia, iFixit, Arch wiki, Stack Exchange …) in Sources. Archives open from disk; nothing is downloaded.</p></div>
  {/if}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <article class="zim" bind:this={articleEl} onclick={onClick} onkeydown={(e) => e.key === "Enter" && onClick(e as unknown as MouseEvent)}>
    {#if article}
      {#if article.redirected_from}<p class="faint small">Redirected from {article.redirected_from}</p>{/if}
      {@html article.html}
    {/if}
  </article>
</div>

<style>
  .zv {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
  }
  .top {
    padding: 6px 8px;
    border-bottom: 1px solid var(--border);
  }
  .spacer {
    flex: 1;
  }
  .searchbox {
    position: relative;
    flex: 1;
    min-width: 180px;
  }
  .searchbox input {
    width: 100%;
  }
  .hits {
    position: absolute;
    top: 100%;
    left: 0;
    right: 0;
    z-index: 5;
    background: var(--panel);
    border: 1px solid var(--border);
    max-height: 320px;
    overflow: auto;
    box-shadow: var(--shadow, 0 4px 12px rgb(0 0 0 / 0.2));
  }
  .hit {
    display: block;
    width: 100%;
    text-align: left;
    border: none;
    border-radius: 0;
    background: none;
    min-height: 0;
    padding: 4px 8px;
    color: var(--fg);
  }
  .info {
    font-size: 11px;
    padding: 3px 10px;
    border-bottom: 1px solid var(--border);
  }
  .zim {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 12px 20px 40px;
    line-height: 1.6;
    font-size: 14.5px;
  }
  .zim :global(img) {
    max-width: 100%;
    height: auto;
  }
  .zim :global(a) {
    color: var(--accent);
    cursor: pointer;
  }
  .zim :global(a.ext)::after {
    content: " ↗";
    font-size: 0.8em;
    color: var(--fg-faint);
  }
  .zim :global(table) {
    border-collapse: collapse;
    max-width: 100%;
    display: block;
    overflow-x: auto;
  }
  .zim :global(td),
  .zim :global(th) {
    border: 1px solid var(--border);
    padding: 3px 6px;
    vertical-align: top;
  }
  .zim :global(pre),
  .zim :global(code) {
    font-family: var(--mono);
    background: var(--panel);
  }
  .zim :global(.img-missing) {
    color: var(--fg-faint);
    font-size: 0.85em;
  }
  .empty {
    padding: 24px;
  }
  .small {
    font-size: 11px;
  }
</style>
