<script lang="ts">
  // New page from a template (wiki templates and the note templates).
  import { onMount } from "svelte";
  import { errorText, toast } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import type { Created, PageRef, TemplateInfo, Tree } from "../../wiki/types";

  let { trees, project, source, title, folder, onclose, ondone }: { trees: Tree[]; project: string | null; source?: string; title?: string; folder?: string; onclose: () => void; ondone: (r: PageRef) => void } = $props();

  const writable = $derived(trees.filter((t) => t.own || t.kind === "Vault"));
  let src = $state("");
  let name = $state("");
  let dir = $state("");
  let template = $state("wiki/page");
  let templates = $state<TemplateInfo[]>([]);
  let preview = $state<Created | null>(null);
  let error = $state("");
  let inputEl: HTMLInputElement | undefined = $state();

  async function dry(): Promise<void> {
    if (!src || !name.trim()) return;
    try {
      preview = await wikiApi.createPage(src, name, template, dir.trim() || null, true);
      error = "";
    } catch (e) {
      preview = null;
      error = errorText(e);
    }
  }

  async function create(): Promise<void> {
    try {
      const c = await wikiApi.createPage(src, name, template, dir.trim() || null, false);
      toast(`Created ${c.page.path}`, "ok");
      ondone(c.page);
    } catch (e) {
      error = errorText(e);
    }
  }

  onMount(async () => {
    src = source && trees.some((t) => t.source === source) ? source : (writable.find((t) => t.own) ?? writable[0])?.source ?? "";
    name = title ?? "";
    dir = folder ?? "";
    try {
      templates = await wikiApi.templates(project);
    } catch {
      templates = [];
    }
    inputEl?.focus();
    if (name) void dry();
  });
</script>

<div class="backdrop" role="presentation" onclick={(e) => e.target === e.currentTarget && onclose()}>
  <div class="dlg" role="dialog" aria-modal="true" aria-labelledby="np-title" tabindex="-1" onkeydown={(e) => e.key === "Escape" && onclose()}>
    <h2 id="np-title">New wiki page</h2>
    <div class="grid">
      <label for="np-name">Title</label>
      <input id="np-name" bind:this={inputEl} bind:value={name} oninput={() => (preview = null)} onkeydown={(e) => e.key === "Enter" && (e.preventDefault(), preview ? create() : dry())} />
      <label for="np-src">Wiki</label>
      <select id="np-src" bind:value={src} onchange={() => (preview = null)}>
        {#each writable as t (t.source)}<option value={t.source}>{t.name}{t.own ? " (this project)" : ""}</option>{/each}
      </select>
      <label for="np-dir">Folder</label>
      <input id="np-dir" bind:value={dir} placeholder="(top level)" oninput={() => (preview = null)} />
      <label for="np-tpl">Template</label>
      <select id="np-tpl" bind:value={template} onchange={() => (preview = null)}>
        <optgroup label="Wiki">
          {#each templates.filter((t) => !t.note_template) as t (t.id)}<option value={t.id}>{t.title}</option>{/each}
        </optgroup>
        <optgroup label="Notes">
          {#each templates.filter((t) => t.note_template) as t (t.id)}<option value={t.id}>{t.title}</option>{/each}
        </optgroup>
      </select>
    </div>
    {#if error}<p class="notice err">{error}</p>{/if}
    {#if preview}
      <p class="small faint">{preview.page.source}:{preview.page.path}</p>
      <pre class="pv">{preview.text}</pre>
    {/if}
    <div class="row end">
      <button class="ghost" onclick={onclose}>Cancel</button>
      <button onclick={dry} disabled={!name.trim() || !src}>Preview</button>
      <button class="primary" onclick={create} disabled={!preview}>Create</button>
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.4);
    display: grid;
    place-items: center;
    z-index: 50;
  }
  .dlg {
    width: min(560px, 94vw);
    max-height: 88vh;
    overflow: auto;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg, 8px);
    padding: 14px 16px;
  }
  h2 {
    font-size: 15px;
    margin: 0 0 8px;
  }
  .grid {
    display: grid;
    grid-template-columns: 80px 1fr;
    gap: 6px 8px;
    align-items: center;
    font-size: 12.5px;
  }
  .pv {
    max-height: 240px;
    overflow: auto;
    background: var(--bg);
    border: 1px solid var(--border);
    padding: 8px;
    font-size: 12px;
    white-space: pre-wrap;
  }
  .small {
    font-size: 11.5px;
  }
  .end {
    justify-content: flex-end;
    margin-top: 10px;
  }
</style>
