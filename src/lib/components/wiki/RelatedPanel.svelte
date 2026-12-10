<script lang="ts">
  // "Related across projects": the same ranking as the AI's cross_context,
  // with the reason each item was picked, so the human sees what the AI sees.
  import { onMount } from "svelte";
  import { errorText } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import type { PageRef, Snippet } from "../../wiki/types";

  let { page, title, text, project, onopen, onzim }: { page: PageRef | null; title: string; text: string; project: string | null; onopen: (r: PageRef) => void; onzim: (s: string, p: string) => void } = $props();

  let items = $state<Snippet[]>([]);
  let error = $state("");
  let loading = $state(true);
  let open = $state<string | null>(null);

  onMount(async () => {
    try {
      items = await wikiApi.related(page, title, text, project, 2000);
    } catch (e) {
      error = errorText(e);
    } finally {
      loading = false;
    }
  });

  const tierName = ["this project", "shared wiki", "other project", "offline archive"];
</script>

<aside class="related" aria-label="Related across projects">
  <h3>Related across projects</h3>
  {#if loading}<p class="faint">Looking…</p>{/if}
  {#if error}<p class="notice err">{error}</p>{/if}
  {#each items as s (s.source + s.page)}
    <div class="item">
      <div class="row">
        <button class="link" onclick={() => (s.kind === "zim" ? onzim(s.source, s.page) : onopen({ source: s.source, path: s.page }))}>{s.title}</button>
        {#if s.local_only}<span class="badge warn" title="Never sent to cloud models">local only</span>{/if}
      </div>
      <div class="faint small">{s.project ?? s.source_name} · {tierName[s.tier] ?? ""}{s.heading ? ` · § ${s.heading}` : ""}</div>
      <div class="why small">{s.why}</div>
      <button class="link small" onclick={() => (open = open === s.source + s.page ? null : s.source + s.page)} aria-expanded={open === s.source + s.page}>{open === s.source + s.page ? "Hide" : "Show"} excerpt ({s.tokens} tokens)</button>
      {#if open === s.source + s.page}<pre class="excerpt">{s.text}</pre>{/if}
    </div>
  {:else}
    {#if !loading}<p class="faint small">Nothing related found in the sources this project may use.</p>{/if}
  {/each}
</aside>

<style>
  .related {
    border-left: 1px solid var(--border);
    padding: 10px;
    background: var(--panel);
    min-width: 0;
    overflow: auto;
  }
  .item {
    padding: 6px 0;
    border-bottom: 1px solid var(--border);
  }
  .small {
    font-size: 11.5px;
  }
  .why {
    color: var(--fg-dim);
  }
  .excerpt {
    white-space: pre-wrap;
    font-size: 11.5px;
    max-height: 220px;
    overflow: auto;
    background: var(--bg);
    padding: 6px;
    border: 1px solid var(--border);
  }
</style>
