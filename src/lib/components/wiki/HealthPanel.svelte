<script lang="ts">
  // Health checks with one-click fixes, plus maintenance: index pages,
  // static site export and GitHub wiki push/pull.
  import { onMount } from "svelte";
  import { open as pickDir } from "@tauri-apps/plugin-dialog";
  import { errorText, openFile, toast } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import type { Checks, GitWikiStatus, IndexKind, PageRef, Tree } from "../../wiki/types";

  let { project, trees, onopen, onrename, oncreate, onchanged }: { project: string | null; trees: Tree[]; onopen: (r: PageRef) => void; onrename: (r: PageRef) => void; oncreate: (source: string | null, title: string) => void; onchanged: () => void } = $props();

  let source = $state<string>("");
  let checks = $state<Checks | null>(null);
  let error = $state("");
  let busy = $state(false);
  let git = $state<GitWikiStatus | null>(null);
  let indexPreview = $state<{ kind: IndexKind; path: string; text: string } | null>(null);

  const tree = $derived(trees.find((t) => t.source === source) ?? null);

  async function load(): Promise<void> {
    busy = true;
    try {
      checks = await wikiApi.checks(source || null, project);
      git = source ? await wikiApi.gitStatus(source).catch(() => null) : null;
      error = "";
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function openAt(r: PageRef, line: number): Promise<void> {
    try {
      const v = await wikiApi.page(r.source, r.path, project);
      if (v.project_path) openFile(v.project_path, { line, column: 1 });
      else onopen(r);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function previewIndex(kind: IndexKind): Promise<void> {
    try {
      const g = await wikiApi.indexPage(source, kind, null, false);
      indexPreview = { kind, path: g.path, text: g.text };
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function saveIndex(): Promise<void> {
    if (!indexPreview) return;
    try {
      const g = await wikiApi.indexPage(source, indexPreview.kind, indexPreview.path, true);
      toast(`Wrote ${g.path}`, "ok");
      indexPreview = null;
      onchanged();
      void load();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function exportSite(): Promise<void> {
    const dir = await pickDir({ directory: true, title: "Export the wiki as a static site into…" });
    if (typeof dir !== "string") return;
    try {
      const r = await wikiApi.exportSite(source, dir, project);
      toast(`Exported ${r.pages} pages and ${r.assets} files to ${r.out_dir}${r.missing_links ? ` (${r.missing_links} missing links)` : ""}`, "ok", 7000);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function gitOp(op: "pull" | "push"): Promise<void> {
    try {
      const out = op === "pull" ? await wikiApi.gitPull(source) : await wikiApi.gitPush(source, prompt("Commit message:", "Update wiki") ?? "Update wiki");
      toast(out.trim().split("\n").slice(-2).join(" ") || `${op} done`, "ok", 6000);
      onchanged();
      void load();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(() => {
    source = trees.find((t) => t.own)?.source ?? "";
    void load();
  });
</script>

<div class="panel">
  <div class="row">
    <label for="hp-src" class="dim">Wiki</label>
    <select id="hp-src" bind:value={source} onchange={load}>
      <option value="">All wikis</option>
      {#each trees as t (t.source)}<option value={t.source}>{t.name}</option>{/each}
    </select>
    <button class="ghost" onclick={load} disabled={busy}>{busy ? "Checking…" : "Re-check"}</button>
  </div>
  {#if error}<p class="notice err">{error}</p>{/if}
  {#if checks}
    <h3>Broken links <span class="faint">({checks.broken.length})</span></h3>
    {#each checks.broken as b, i (i)}
      <div class="item">
        <code>{b.text}</code>
        <span class="faint small">in</span>
        <button class="link" onclick={() => openAt(b.from, b.line)}>{b.from.source}:{b.from.path}:{b.line}</button>
        <span class="row fixes">
          {#if b.suggestion}<span class="faint small">did you mean</span> <button class="link" onclick={() => onopen(b.suggestion!)}>{b.suggestion_title}</button>?{/if}
          {#if !b.embed && b.missing_in}<button class="ghost small" onclick={() => oncreate(b.missing_in, b.target.replace(/\.md$/i, "").split("/").pop() ?? b.target)}>Create page</button>{/if}
        </span>
      </div>
    {:else}<p class="ok small">No broken links.</p>{/each}

    <h3>Orphan pages <span class="faint">({checks.orphans.length})</span></h3>
    {#each checks.orphans as o (o.page.source + o.page.path)}
      <div class="item row">
        <button class="link" onclick={() => onopen(o.page)}>{o.title}</button>
        <span class="faint small">{o.page.source}:{o.page.path}</span>
        <button class="ghost small" onclick={() => onrename(o.page)}>Rename / move</button>
      </div>
    {:else}<p class="ok small">Every page is linked from somewhere.</p>{/each}

    <h3>Duplicate titles and names <span class="faint">({checks.duplicates.length})</span></h3>
    {#each checks.duplicates as d, i (i)}
      <div class="item">
        <span class="badge">{d.reason}</span> <strong>{d.value}</strong> <span class="faint small">in {d.source}</span>
        {#each d.pages as p (p.path)}
          <div class="row sub"><button class="link" onclick={() => onopen(p)}>{p.path}</button><button class="ghost small" onclick={() => onrename(p)}>Rename</button></div>
        {/each}
      </div>
    {:else}<p class="ok small">No duplicates.</p>{/each}
  {/if}

  {#if tree}
    <h3>Maintain “{tree.name}”</h3>
    <div class="row">
      <span class="dim small">Index pages:</span>
      <button class="ghost" onclick={() => previewIndex("a_to_z")}>A–Z</button>
      <button class="ghost" onclick={() => previewIndex("tags")}>By tag</button>
      <button class="ghost" onclick={() => previewIndex("recent")}>Recently changed</button>
      <button class="ghost" onclick={exportSite} title="Static HTML folder, no JavaScript">Export site…</button>
    </div>
    {#if indexPreview}
      <div class="preview">
        <div class="row"><label class="dim small" for="hp-ip">Save as</label><input id="hp-ip" bind:value={indexPreview.path} /><button class="primary" onclick={saveIndex}>Save</button><button class="ghost" onclick={() => (indexPreview = null)}>Cancel</button></div>
        <pre>{indexPreview.text}</pre>
      </div>
    {/if}
    <div class="row git">
      <span class="dim small">GitHub wiki:</span>
      {#if git?.is_repo && git.remote}
        <span class="small mono">{git.remote}</span>
        <span class="faint small">{git.branch ?? ""}{git.changes ? ` · ${git.changes} changed` : ""}</span>
        <button class="ghost" onclick={() => gitOp("pull")}>Pull</button>
        <button class="ghost" onclick={() => gitOp("push")}>Commit & push</button>
      {:else}
        <span class="faint small">not connected (connect a folder to <code>&lt;repo&gt;.wiki.git</code> in Sources)</span>
      {/if}
    </div>
  {/if}
</div>

<style>
  .item {
    padding: 4px 0;
    border-bottom: 1px solid var(--border);
    font-size: 12.5px;
  }
  .fixes {
    display: inline-flex;
    margin-left: 8px;
  }
  .sub {
    padding-left: 12px;
  }
  .small {
    font-size: 11.5px;
  }
  .preview pre {
    max-height: 260px;
    overflow: auto;
    background: var(--panel);
    border: 1px solid var(--border);
    padding: 8px;
    font-size: 12px;
  }
  .git {
    margin-top: 8px;
  }
  .mono {
    font-family: var(--mono);
  }
</style>
