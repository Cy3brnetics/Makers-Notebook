<script lang="ts">
  import { onMount } from "svelte";
  import { ai } from "../../ai.svelte";
  import { aiControlsApi, budgetSegments, indexRows, pathVerdictText, usedPercent, LOCAL_DEFAULTS, type EmbeddingModel, type PathVerdict, type IndexStatus, type LocalSettings, type Pack } from "../../aicontrols";
  import { currentFocus, openFiles } from "../../editorfocus";
  import { errorText, openFile, toast } from "../../state.svelte";

  // "What the AI would see": the context pack the next chat turn would carry
  // for a question, item by item with the reason, and what was left out.
  let query = $state("");
  let pack = $state.raw<Pack | null>(null);
  let busy = $state(false);
  let error = $state("");
  let expanded = $state<Record<number, boolean>>({});
  let index = $state.raw<IndexStatus | null>(null);
  let indexError = $state("");
  let rebuilding = $state(false);
  let usedFocus = $state<string | null>(null);

  async function preview(): Promise<void> {
    if (!query.trim()) return;
    busy = true;
    const focus = currentFocus();
    usedFocus = focus ? `${focus.path}${focus.cursor_line ? `:${focus.cursor_line}` : ""}${focus.selection ? " (with selection)" : ""}` : null;
    try {
      pack = await aiControlsApi.contextPreview(query.trim(), { focus, open_files: openFiles(), model_ref: ai.modelRef || null });
      expanded = {};
      error = "";
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function loadIndex(): Promise<void> {
    try {
      index = await aiControlsApi.indexStatus();
      indexError = "";
    } catch (e) {
      indexError = errorText(e);
    }
  }

  async function rebuild(): Promise<void> {
    rebuilding = true;
    try {
      await aiControlsApi.indexRebuild();
      toast("Index rebuild started.", "ok", 2500);
      await loadIndex();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      rebuilding = false;
    }
  }

  // Semantic search: an embedding model from the installed engine models.
  let local = $state<LocalSettings>({ ...LOCAL_DEFAULTS });
  let embedModels = $state.raw<EmbeddingModel[]>([]);
  let embedRunning = $state<string | null>(null);
  let embedError = $state("");

  async function loadEmbedding(): Promise<void> {
    try {
      local = await aiControlsApi.localGet();
      embedModels = await aiControlsApi.embeddingModels();
      embedRunning = await aiControlsApi.embedStatus();
      embedError = "";
    } catch (e) {
      embedError = errorText(e);
    }
  }

  async function setEmbedding(id: string): Promise<void> {
    try {
      local = await aiControlsApi.localSet({ ...$state.snapshot(local), embedding_model: id || null });
      toast(id ? "Semantic search on: chunks are embedded in the background (the index is rebuilt)." : "Semantic search off: keyword search only.", "ok", 4000);
      if (id) await aiControlsApi.indexRebuild();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  // Privacy firewall: is one path allowed before anyone attaches it?
  let checkPath = $state("");
  let verdict = $state.raw<PathVerdict | null>(null);

  async function runCheck(): Promise<void> {
    if (!checkPath.trim()) return;
    try {
      verdict = await aiControlsApi.checkPath(checkPath.trim());
    } catch (e) {
      verdict = null;
      toast(errorText(e), "error");
    }
  }

  async function stopEmbed(): Promise<void> {
    try {
      await aiControlsApi.embedStop();
      embedRunning = await aiControlsApi.embedStatus();
      toast("Embeddings server stopped.", "info", 2000);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(() => {
    void loadIndex();
    void loadEmbedding();
  });

  const segs = $derived(pack ? budgetSegments(pack) : []);
  const isPath = (s: string) => /[./]/.test(s) && !/\s/.test(s);
</script>

<section class="group">
  <h4>What the AI would see</h4>
  <p class="dim small">Type a question to see exactly which parts of the project the next chat message would carry, and why. Nothing is sent to any model.</p>
  <form
    class="q"
    onsubmit={(e) => {
      e.preventDefault();
      void preview();
    }}
  >
    <input type="search" bind:value={query} placeholder="e.g. why does the servo jitter?" aria-label="Question" />
    <button type="submit" class="primary" disabled={busy || !query.trim()}>{busy ? "Working…" : "Preview"}</button>
  </form>
  <p class="faint small">Model: <span class="mono">{ai.modelRef || "default"}</span> · Focus: {usedFocus ?? "no editor focused"}</p>
  {#if error}<div class="notice err">{error}</div>{/if}

  {#if pack}
    <div class="budget">
      <div class="bar" role="img" aria-label="{pack.total_tokens} of {pack.budget} tokens used">
        {#each segs as s, i (i)}<span class="seg k-{s.kind}" style="width:{s.pct}%" title="{s.source}: {s.tokens} tokens"></span>{/each}
      </div>
      <p class="small">
        <strong>{pack.total_tokens.toLocaleString()}</strong> of {pack.budget.toLocaleString()} tokens ({usedPercent(pack)}%) · {pack.items.length} items · intent <span class="mono">{pack.intent}</span> · window class <span class="mono">{pack.class}</span>
        {#if pack.saved_tokens} · squeezing saved {pack.saved_tokens.toLocaleString()} tokens{/if}
      </p>
    </div>
    <table>
      <thead><tr><th>Source</th><th>Kind</th><th class="num">Tokens</th><th>Why</th></tr></thead>
      <tbody>
        {#each pack.items as it, i (i)}
          <tr>
            <td>
              {#if isPath(it.source)}
                <button class="ghost link mono" onclick={() => openFile(it.source.split("#")[0])} title="Open {it.source}">{it.source}</button>
              {:else}
                <span class="mono">{it.source}</span>
              {/if}
              <div class="faint small">{it.title}</div>
            </td>
            <td><span class="kind k-{it.kind}">{it.kind}</span></td>
            <td class="num mono">{it.tokens}{#if it.raw_tokens > it.tokens}<div class="faint small">of {it.raw_tokens}</div>{/if}</td>
            <td class="small">
              {it.why}
              <div><button class="ghost tiny" onclick={() => (expanded = { ...expanded, [i]: !expanded[i] })} aria-expanded={!!expanded[i]}>{expanded[i] ? "Hide text" : "Show text"}</button></div>
            </td>
          </tr>
          {#if expanded[i]}
            <tr><td colspan="4"><pre class="text">{it.text}</pre></td></tr>
          {/if}
        {/each}
      </tbody>
    </table>
    {#if pack.dropped.length}
      <h5>Left out ({pack.dropped.length})</h5>
      <ul class="dropped">
        {#each pack.dropped as d, i (i)}<li class="small"><span class="mono">{d.source}</span> <span class="why">{d.why}</span></li>{/each}
      </ul>
    {/if}
  {/if}
</section>

<section class="group">
  <h4>Privacy check</h4>
  <p class="dim small">Would the privacy firewall let a file into a model's context? Uses the project's exclude and local-only rules.</p>
  <form
    class="q"
    onsubmit={(e) => {
      e.preventDefault();
      void runCheck();
    }}
  >
    <input type="text" class="mono" bind:value={checkPath} placeholder="e.g. secrets/.env or notes/plan.md" aria-label="Project path" />
    <button type="submit" disabled={!checkPath.trim()}>Check</button>
  </form>
  {#if verdict}
    <p class="small" class:bad={!verdict.allowed} class:amber={verdict.allowed && verdict.local_only}>{pathVerdictText(verdict)}</p>
  {/if}
</section>

<section class="group">
  <div class="head">
    <h4>Project index</h4>
    <span class="spacer"></span>
    <button class="ghost" onclick={() => void loadIndex()}>Refresh</button>
    <button onclick={() => void rebuild()} disabled={rebuilding}>{rebuilding ? "Rebuilding…" : "Rebuild"}</button>
  </div>
  <p class="dim small">Symbols and search chunks the AI uses for quick lookups ("where is setServo defined") instead of reading whole files.</p>
  <label class="embed">Semantic search
    <select value={local.embedding_model ?? ""} onchange={(e) => void setEmbedding(e.currentTarget.value)}>
      <option value="">Off (keyword only)</option>
      {#each embedModels as m (m.id)}<option value={m.id}>{m.id}{m.architecture ? ` (${m.architecture})` : ""}</option>{/each}
      {#if local.embedding_model && !embedModels.some((m) => m.id === local.embedding_model)}<option value={local.embedding_model}>{local.embedding_model} (not found)</option>{/if}
    </select>
  </label>
  <p class="faint small">
    {#if !embedModels.length}No embedding model is installed (bge, nomic-embed, e5, gte …). Add one in the Models column; nothing is downloaded from here.{:else}A second model server starts when the index needs vectors and stops after 5 idle minutes{embedRunning ? ` (running: ${embedRunning})` : ""}.{/if}
    {#if embedRunning}<button class="ghost small" onclick={() => void stopEmbed()} title="Free its memory now; it starts again when new chunks or a question need vectors. Choose Off to stop it for good.">Stop server</button>{/if}
  </p>
  {#if embedError}<div class="notice err">{embedError}</div>{/if}
  {#if indexError}<div class="notice err">{indexError}</div>{/if}
  {#if index}
    <dl class="idx">
      {#each indexRows(index) as r (r.key)}<dt>{r.label}</dt><dd class="mono">{r.value}</dd>{/each}
    </dl>
  {/if}
</section>

<style>
  .embed {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .group {
    margin-bottom: 14px;
  }
  h4 {
    margin: 0 0 6px;
    font-size: 13px;
  }
  h5 {
    margin: 10px 0 4px;
    font-size: 12px;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .head h4 {
    margin: 0;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .q {
    display: flex;
    gap: 6px;
  }
  .q input {
    flex: 1;
  }
  .budget {
    margin: 8px 0;
  }
  .bar {
    display: flex;
    height: 12px;
    border-radius: 6px;
    overflow: hidden;
    background: var(--panel-2);
    border: 1px solid var(--border);
  }
  .seg {
    height: 100%;
    background: var(--accent);
    border-right: 1px solid var(--bg);
  }
  .seg.k-brief,
  .seg.k-tree {
    background: var(--fg-faint);
  }
  .seg.k-focus,
  .seg.k-selection {
    background: var(--accent-2);
  }
  .seg.k-tasks,
  .seg.k-notes,
  .seg.k-changes {
    background: var(--green);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  th {
    text-align: left;
    font-weight: 600;
    color: var(--fg-dim);
    font-size: 11px;
    border-bottom: 1px solid var(--border);
    padding: 3px 4px;
  }
  td {
    vertical-align: top;
    padding: 4px;
    border-bottom: 1px solid var(--border);
  }
  .num {
    text-align: right;
  }
  .link {
    padding: 0;
    min-height: 0;
    color: var(--accent-fg);
    white-space: normal;
    text-align: left;
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  .kind {
    font-size: 10px;
    padding: 0 5px;
    border-radius: 6px;
    background: var(--panel-2);
    color: var(--fg-dim);
  }
  .text {
    margin: 0;
    max-height: 260px;
    overflow: auto;
    white-space: pre-wrap;
    font-size: 11px;
    font-family: var(--mono);
    background: var(--panel-2);
    padding: 6px;
    border-radius: var(--radius);
  }
  .dropped {
    margin: 0;
    padding-left: 16px;
  }
  .why {
    color: var(--warn-fg);
  }
  .idx {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 2px 12px;
    font-size: 12px;
    margin: 6px 0;
  }
  .idx dt {
    color: var(--fg-dim);
  }
  .idx dd {
    margin: 0;
  }
</style>
