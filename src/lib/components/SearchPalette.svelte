<script lang="ts">
  import { onMount } from "svelte";
  import { api, type SearchHit } from "../api";
  import { app, errorText, openFile, toast } from "../state.svelte";

  let query = $state(app.searchSeed);
  app.searchSeed = "";
  let hits = $state<SearchHit[]>([]);
  let indexing = $state(false);
  let active = $state(0);
  let input: HTMLInputElement | undefined = $state();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let seq = 0;

  // FTS5 wraps matches in the control characters \u0001 and \u0002 (see mn-search).
  function parts(snippet: string): { text: string; hit: boolean }[] {
    const out: { text: string; hit: boolean }[] = [];
    let hit = false;
    let buf = "";
    for (const ch of snippet) {
      if (ch === "\u0001" || ch === "\u0002") {
        if (buf) out.push({ text: buf, hit });
        buf = "";
        hit = ch === "\u0001";
      } else buf += ch;
    }
    if (buf) out.push({ text: buf, hit });
    return out;
  }

  function run(): void {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      const my = ++seq;
      try {
        const r = await api.search(query);
        if (my !== seq) return;
        indexing = r.status === "indexing";
        hits = r.status === "ready" ? r.hits : [];
        active = 0;
      } catch (e) {
        app.toasts = [...app.toasts, { id: -my, kind: "error", text: errorText(e) }];
      }
    }, 120);
  }

  function choose(h: SearchHit | undefined): void {
    if (!h) return;
    openFile(h.path);
    app.searchOpen = false;
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Escape") app.searchOpen = false;
    else if (e.key === "ArrowDown") {
      e.preventDefault();
      active = Math.min(active + 1, hits.length - 1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      active = Math.max(active - 1, 0);
    } else if (e.key === "Enter") choose(hits[active]);
  }

  // Rebuild the whole index from the files on disk (after outside edits).
  let rebuilding = $state(false);
  async function rebuild(): Promise<void> {
    rebuilding = true;
    try {
      const r = await api.reindex();
      toast(`Search index rebuilt: ${r.indexed} files indexed, ${r.skipped} skipped.`, "ok");
      if (query.trim()) run();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      rebuilding = false;
    }
  }

  onMount(() => input?.focus());
</script>

<div class="scrim" onclick={() => (app.searchOpen = false)} role="presentation">
  <div class="palette" onclick={(e) => e.stopPropagation()} role="dialog" aria-label="Search" tabindex="-1" onkeydown={onKey}>
    <input
      bind:this={input}
      type="search"
      placeholder="Search notes and code…"
      bind:value={query}
      oninput={run}
    />
    <ul>
      {#if indexing}
        <li class="hint">Indexing the project…</li>
      {:else if query.trim() && !hits.length}
        <li class="hint">No matches. Use 3+ characters for full matching.</li>
      {/if}
      {#each hits as h, i (h.path + i)}
        <li>
          <button class="hit" class:active={i === active} onclick={() => choose(h)} onmouseenter={() => (active = i)}>
            <span class="path mono">{h.path}</span>
            <span class="snip mono">{#each parts(h.snippet) as p, j (j)}{#if p.hit}<mark>{p.text}</mark>{:else}{p.text}{/if}{/each}</span>
          </button>
        </li>
      {/each}
    </ul>
    <footer class="faint">
      <span><kbd>↑↓</kbd> move <kbd>Enter</kbd> open <kbd>Esc</kbd> close</span>
      <button class="ghost rebuild" disabled={rebuilding || !app.project} onclick={rebuild} title="Re-read every project file into the search index">{rebuilding ? "Rebuilding…" : "Rebuild index"}</button>
    </footer>
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.5);
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 12vh;
    z-index: 50;
  }
  .palette {
    width: min(640px, 92vw);
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: 10px;
    box-shadow: 0 20px 60px rgba(0, 0, 0, 0.6);
    overflow: hidden;
  }
  input {
    width: 100%;
    min-height: 44px;
    padding: 0 14px;
    border: none;
    border-bottom: 1px solid var(--border);
    border-radius: 0;
    font-size: 15px;
  }
  .hint {
    display: block;
    padding: 8px 10px;
    color: var(--fg-faint);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 4px;
    max-height: 50vh;
    overflow: auto;
  }
  .hit {
    width: 100%;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    padding: 6px 10px;
    border: none;
    border-radius: 6px;
    background: transparent;
    min-height: auto;
    text-align: left;
  }
  .hit.active {
    background: var(--cyan-dim);
  }
  .path {
    color: var(--cyan);
    font-size: 12px;
  }
  .snip {
    color: var(--fg-dim);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 100%;
  }
  mark {
    background: var(--amber-dim);
    color: var(--warn-fg);
    border-radius: 2px;
  }
  footer {
    padding: 6px 12px;
    font-size: 11px;
    border-top: 1px solid var(--border);
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .rebuild {
    margin-left: auto;
    font-size: 11px;
  }
</style>
