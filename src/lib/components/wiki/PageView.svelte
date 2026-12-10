<script lang="ts">
  // One wiki page, rendered exactly like the editor preview (src/lib/markdown.ts).
  // Pages from other projects are read-only here, with "Open project" and
  // "Copy into this project"; pages hidden by their project's privacy policy
  // show why instead of their content.
  import { onDestroy, onMount, tick } from "svelte";
  import { api } from "../../api";
  import { classifyHref, createRenderer } from "../../markdown";
  import { app, errorText, openFile, openProject, toast } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import type { PageRef, PageView } from "../../wiki/types";
  import RelatedPanel from "./RelatedPanel.svelte";

  let {
    page,
    project,
    related,
    onopen,
    onzim,
    onrename,
    onpromote,
    oncreate,
    onchanged,
    ontogglerelated,
  }: {
    page: PageRef;
    project: string | null;
    related: boolean;
    onopen: (r: PageRef) => void;
    onzim: (source: string, path: string) => void;
    onrename: (r: PageRef) => void;
    onpromote: (r: PageRef) => void;
    oncreate: (source: string | null, title: string) => void;
    onchanged: () => void;
    ontogglerelated: () => void;
  } = $props();

  let view = $state<PageView | null>(null);
  let error = $state("");
  let html = $state("");
  let sidebarHtml = $state("");
  let footerHtml = $state("");
  let articleEl: HTMLElement | undefined = $state();
  const urls: string[] = [];
  const md = createRenderer();

  async function load(): Promise<void> {
    try {
      view = await wikiApi.page(page.source, page.path, project);
      error = "";
      html = view.text != null ? md.render(view.text) : "";
      sidebarHtml = view.sidebar ? md.render(view.sidebar) : "";
      footerHtml = view.footer ? md.render(view.footer) : "";
      await tick();
      void loadImages();
    } catch (e) {
      error = errorText(e);
    }
  }

  async function loadImages(): Promise<void> {
    const imgs = articleEl?.querySelectorAll<HTMLImageElement>("img[data-mn-src]") ?? [];
    for (const img of imgs) {
      const src = img.dataset.mnSrc ?? "";
      const wiki = img.classList.contains("embed");
      try {
        const r = await wikiApi.resolveLink(page.source, page.path, wiki ? src : src.replace(/ /g, "%20"), wiki, project);
        if (r.kind === "asset" && r.project_path) {
          const bytes = await api.readBytes(r.project_path);
          const url = URL.createObjectURL(new Blob([bytes]));
          urls.push(url);
          img.src = url;
          img.removeAttribute("data-mn-src");
          continue;
        }
        img.title = r.kind === "asset" ? "Image from another project (open that project to see it)" : "Image not found";
      } catch {
        img.title = "Image not found";
      }
      img.classList.add("missing");
    }
  }

  async function follow(target: string, wiki: boolean): Promise<void> {
    try {
      const r = await wikiApi.resolveLink(page.source, page.path, target, wiki, project);
      switch (r.kind) {
        case "page":
          return onopen(r.page);
        case "zim":
          return onzim(r.source, r.path);
        case "asset":
          if (r.project_path) return openFile(r.project_path);
          toast(`File in another project: ${r.abs_path}`, "info");
          return;
        case "missing":
          if (view?.writable && confirm(`No page "${r.name}". Create it?`)) oncreate(r.source, r.suggested_title);
          else if (!view?.writable) toast(`No page "${r.name}"`, "info");
      }
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  function onClick(e: MouseEvent): void {
    const a = (e.target as HTMLElement).closest("a");
    if (!a) return;
    e.preventDefault();
    const href = a.getAttribute("href") ?? "";
    switch (classifyHref(href)) {
      case "wiki":
        void follow(decodeURIComponent(href.slice("mn-wiki:".length)), true);
        return;
      case "note":
        void follow(href, false);
        return;
      case "anchor": {
        const slug = decodeURIComponent(href.slice(1)).toLowerCase();
        const h = view?.headings.find((x) => x.slug === slug || x.text.toLowerCase() === slug);
        if (h) articleEl?.querySelector<HTMLElement>(`[data-line="${h.line}"]`)?.scrollIntoView({ block: "start" });
        return;
      }
      case "external":
        void navigator.clipboard.writeText(href).catch(() => undefined);
        toast(`Link copied: ${href}`, "info");
        return;
      default:
        return;
    }
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Enter") {
      const a = (e.target as HTMLElement).closest("a");
      if (a) onClick(e as unknown as MouseEvent);
    }
  }

  async function copyIntoProject(): Promise<void> {
    if (!view?.text || !app.project) return;
    const name = view.page.path.split("/").pop() ?? "page.md";
    const dest = prompt(`Copy "${view.title}" into ${app.project.name} as:`, `notes/${name}`);
    if (!dest) return;
    try {
      await api.createFile(dest);
      const from = view.project ? ` from ${view.project}` : "";
      await api.writeFile(dest, `${view.text.trimEnd()}\n\n> Copied${from} (${view.source_name}: ${view.page.path}).\n`, "utf-8", "lf");
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      openFile(dest);
      onchanged();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function toc(): Promise<void> {
    try {
      const g = await wikiApi.insertToc(page.source, page.path, false);
      if (!confirm(`Insert or refresh a "Contents" section in ${page.path}?\n\n${g.text.split("\n").filter((l) => /^\s*- \[/.test(l)).slice(0, 12).join("\n")}`)) return;
      const w = await wikiApi.insertToc(page.source, page.path, true);
      toast(w.written ? "Table of contents updated" : "Already up to date", "ok");
      onchanged();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function pin(): Promise<void> {
    if (!project) return;
    try {
      await wikiApi.include(project, page.source, page.path);
      toast("Pinned: this page is now part of this project's AI context", "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(load);
  onDestroy(() => urls.forEach((u) => URL.revokeObjectURL(u)));
</script>

<div class="pv" class:with-related={related}>
  <div class="page">
    {#if error}
      <p class="notice err">{error}</p>
    {:else if view}
      <div class="bar">
        <div class="meta">
          <strong class="title">{view.title}</strong>
          <span class="faint small">{view.source_name}{view.project && view.project !== view.source_name ? ` · ${view.project}` : ""} · {view.page.path}</span>
          {#if !view.own && view.project_root}<span class="badge" title="Another project's page: read-only here">other project</span>{/if}
          {#if !view.writable}<span class="badge">read-only</span>{/if}
          {#each view.tags as t (t)}<span class="badge">#{t}</span>{/each}
        </div>
        <div class="row actions">
          {#if view.project_path}
            <button onclick={() => openFile(view!.project_path!)} title="Open in the editor">Edit</button>
          {:else if view.project_root && !view.own}
            <button onclick={() => confirm(`Switch to project ${view!.project}?`) && openProject(view!.project_root!)} title="Switch to that project">Open project</button>
            {#if app.project && view.text}<button onclick={copyIntoProject} title="Copy this page into the open project">Copy into this project</button>{/if}
          {/if}
          {#if view.writable && view.text != null}
            <button class="ghost" onclick={() => onrename(page)} title="Rename and update every link (Shift+F2)">Rename</button>
            <button class="ghost" onclick={() => onpromote(page)} title="Move or copy to a shared wiki">Promote</button>
            <button class="ghost" onclick={toc} title="Insert table of contents">TOC</button>
          {/if}
          {#if project && !view.own && view.text != null}<button class="ghost" onclick={pin} title="Include this page in this project's AI context">Pin</button>{/if}
          <button class="ghost" class:on={related} onclick={ontogglerelated} aria-pressed={related} title="Related pages across projects (what the AI would see)">Related</button>
        </div>
      </div>
      {#if view.hidden_reason}
        <div class="hidden-note">
          <p><strong>Hidden</strong>: {view.hidden_reason}.</p>
          <p class="faint">That project's privacy policy keeps this page out of other projects. Open the project to read it.</p>
        </div>
      {:else}
        {#if sidebarHtml}
          <details class="sidebar">
            <summary>Sidebar</summary>
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div class="md small" onclick={onClick} onkeydown={onKey}>{@html sidebarHtml}</div>
          </details>
        {/if}
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <article class="md" bind:this={articleEl} onclick={onClick} onkeydown={onKey}>{@html html}</article>
        {#if footerHtml}
          <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
          <footer class="md small faint" onclick={onClick} onkeydown={onKey}>{@html footerHtml}</footer>
        {/if}
        <div class="links">
          <section>
            <h3>Backlinks <span class="faint">({view.backlinks.length})</span></h3>
            {#each view.backlinks as b (b.source + b.path + b.line)}
              <div class="lk">
                <button class="link" onclick={() => onopen({ source: b.source, path: b.path })}>{b.title}</button>
                {#if b.source !== page.source}<span class="badge">{b.source}</span>{/if}
                <div class="ctx faint">{b.context}</div>
              </div>
            {:else}<p class="faint small">No other page links here.</p>{/each}
          </section>
          <section>
            <h3>Links <span class="faint">({view.outlinks.length})</span></h3>
            {#each view.outlinks as b (b.source + b.path + b.line)}
              <div class="lk">
                <button class="link" onclick={() => onopen({ source: b.source, path: b.path })}>{b.title}</button>
                {#if b.source !== page.source}<span class="badge">{b.source}</span>{/if}
              </div>
            {:else}<p class="faint small">No links to other pages.</p>{/each}
          </section>
        </div>
      {/if}
    {:else}
      <p class="faint pad">Loading…</p>
    {/if}
  </div>
  {#if related && view && view.text != null}
    <RelatedPanel page={view.page} title={view.title} text={view.text} {project} {onopen} {onzim} />
  {/if}
</div>

<style>
  .pv {
    display: grid;
    grid-template-columns: 1fr;
    min-height: 100%;
  }
  .pv.with-related {
    grid-template-columns: 1fr minmax(220px, 300px);
  }
  .page {
    padding: 10px 18px 40px;
    min-width: 0;
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 12px;
    align-items: center;
    justify-content: space-between;
    border-bottom: 1px solid var(--border);
    padding-bottom: 8px;
    margin-bottom: 6px;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: baseline;
    min-width: 0;
  }
  .title {
    font-size: 14px;
  }
  .small {
    font-size: 12px;
  }
  .actions button {
    font-size: 12px;
  }
  .actions button.on {
    border-color: var(--accent);
    color: var(--accent);
  }
  .hidden-note {
    padding: 16px;
    border: 1px dashed var(--border);
    border-radius: var(--radius);
    margin-top: 12px;
  }
  .sidebar {
    float: right;
    max-width: 220px;
    margin: 0 0 8px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px 8px;
    background: var(--panel);
  }
  .md {
    line-height: 1.6;
  }
  .md :global(h1),
  .md :global(h2) {
    border-bottom: 1px solid var(--border);
    padding-bottom: 3px;
  }
  .md :global(a) {
    color: var(--accent);
    cursor: pointer;
  }
  .md :global(a.wiki) {
    text-decoration: none;
    border-bottom: 1px dotted var(--accent);
  }
  .md :global(code) {
    font-family: var(--mono);
    background: var(--panel-2, var(--panel));
    padding: 0 3px;
    border-radius: 3px;
  }
  .md :global(pre) {
    background: var(--panel-2, var(--panel));
    padding: 8px 10px;
    overflow: auto;
    border-radius: var(--radius);
  }
  .md :global(pre code) {
    background: none;
    padding: 0;
  }
  .md :global(table) {
    border-collapse: collapse;
  }
  .md :global(th),
  .md :global(td) {
    border: 1px solid var(--border);
    padding: 3px 7px;
  }
  .md :global(blockquote) {
    margin: 8px 0;
    padding: 2px 12px;
    border-left: 3px solid var(--border);
    color: var(--fg-dim);
  }
  .md :global(img) {
    max-width: 100%;
  }
  .md :global(img.missing) {
    outline: 1px dashed var(--red);
    min-width: 40px;
    min-height: 20px;
  }
  .links {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 16px;
    border-top: 1px solid var(--border);
    margin-top: 24px;
  }
  .lk {
    margin: 4px 0;
  }
  .ctx {
    font-size: 11.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pad {
    padding: 12px;
  }
  footer {
    margin-top: 20px;
    border-top: 1px solid var(--border);
  }
</style>
