<script lang="ts">
  // AI context transparency for the open project: which sources feed the
  // AI here and at what privacy level (editable in place), pinned pages,
  // and a preview of exactly what the AI would receive for a question.
  import { onMount } from "svelte";
  import { errorText, toast } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import type { Include, PageRef, Privacy, Snippet, SourceHealth } from "../../wiki/types";

  let { project, onopen, onchanged }: { project: string | null; onopen: (r: PageRef) => void; onchanged: () => void } = $props();

  let rows = $state<SourceHealth[]>([]);
  let pins = $state<Include[]>([]);
  let query = $state("");
  let budget = $state(2000);
  let cloud = $state(true);
  let preview = $state<Snippet[] | null>(null);
  let error = $state("");

  /** Whether a source feeds this project's AI context (mirrors Hub::source_visible). */
  function feeds(s: SourceHealth): { yes: boolean; why: string } {
    if (!s.enabled) return { yes: false, why: "disabled" };
    const own = !!project && s.project_root === project;
    if (s.privacy === "ProjectOnly") return own ? { yes: true, why: "this project's own wiki" } : { yes: false, why: "limited to its own project" };
    if (s.privacy === "LocalOnly") return { yes: true, why: own ? "this project's own wiki" : "local models only (flagged, never sent to cloud models)" };
    return { yes: true, why: own ? "this project's own wiki" : "shared" };
  }

  async function load(): Promise<void> {
    try {
      rows = await wikiApi.sources(project);
      pins = project ? await wikiApi.includes(project) : [];
      error = "";
    } catch (e) {
      error = errorText(e);
    }
  }

  async function set(id: string, patch: { enabled?: boolean; privacy?: Privacy }): Promise<void> {
    try {
      await wikiApi.updateSource(id, patch);
      await load();
      onchanged();
      if (preview) await run();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function unpin(p: Include): Promise<void> {
    if (!project) return;
    try {
      await wikiApi.exclude(project, p.source, p.page);
      await load();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function run(): Promise<void> {
    if (!query.trim()) return;
    try {
      preview = await wikiApi.contextPreview(query, project, budget, [], cloud);
    } catch (e) {
      error = errorText(e);
    }
  }

  const total = $derived((preview ?? []).reduce((n, s) => n + s.tokens, 0));
  onMount(load);
</script>

<div class="panel">
  {#if !project}<p class="notice warn">No project is open: only shared sources apply.</p>{/if}
  {#if error}<p class="notice err">{error}</p>{/if}
  <h3>Sources for AI context in this project</h3>
  <table class="ctx">
    <thead><tr><th>Source</th><th>Used here?</th><th>Privacy</th><th>Enabled</th></tr></thead>
    <tbody>
      {#each rows as s (s.id)}
        {@const f = feeds(s)}
        <tr>
          <td><strong>{s.name}</strong> <span class="faint small">{s.kind === "Zim" ? "offline archive" : s.kind === "Vault" ? "folder" : "project wiki"}</span></td>
          <td class:ok={f.yes} class:dim={!f.yes}>{f.yes ? "yes" : "no"} <span class="faint small">— {f.why}</span></td>
          <td>
            <select value={s.privacy} onchange={(e) => set(s.id, { privacy: (e.target as HTMLSelectElement).value as Privacy })} aria-label="Privacy for {s.name}">
              <option value="Shared">Shared</option>
              <option value="ProjectOnly">Its project only</option>
              <option value="LocalOnly">Local models only</option>
            </select>
          </td>
          <td><input type="checkbox" checked={s.enabled} onchange={(e) => set(s.id, { enabled: (e.target as HTMLInputElement).checked })} aria-label="Enable {s.name}" /></td>
        </tr>
      {/each}
    </tbody>
  </table>
  <p class="faint small">Each project's own privacy policy (.maker/config.json: blacklist, local_only, #encrypted) still applies to its pages; hidden pages never reach the AI.</p>

  <h3>Pinned pages <span class="faint">({pins.length})</span></h3>
  {#each pins as p (p.source + p.page)}
    <div class="row"><button class="link" onclick={() => onopen({ source: p.source, path: p.page })}>{p.source}:{p.page}</button><button class="ghost small" onclick={() => unpin(p)}>Unpin</button></div>
  {:else}<p class="faint small">Pin shared pages from the page view ("Pin") to always include them.</p>{/each}

  <h3>What the AI would see</h3>
  <div class="row">
    <input class="q" placeholder="Ask something, e.g. motor driver wiring" bind:value={query} onkeydown={(e) => e.key === "Enter" && run()} aria-label="Preview question" />
    <label class="small">Budget <input type="number" min="100" max="16000" step="100" bind:value={budget} class="num" /> tokens</label>
    <label class="small"><input type="checkbox" bind:checked={cloud} /> cloud model</label>
    <button onclick={run}>Preview</button>
  </div>
  {#if preview}
    <p class="faint small">{preview.length} snippets · {total} tokens{cloud ? " · local-only content removed" : ""}</p>
    {#each preview as s, i (i)}
      <div class="snip">
        <div class="row">
          <span class="n">{i + 1}</span>
          <button class="link" onclick={() => s.kind === "page" && onopen({ source: s.source, path: s.page })}>{s.title}</button>
          <span class="faint small">{s.project ?? s.source_name}{s.heading ? ` · § ${s.heading}` : ""} · {s.tokens} tokens</span>
          {#if s.local_only}<span class="badge warn">local only</span>{/if}
        </div>
        <div class="why small">{s.why}</div>
        <pre>{s.text}</pre>
      </div>
    {:else}<p class="faint">Nothing matched.</p>{/each}
  {/if}
</div>

<style>
  .ctx {
    width: 100%;
    border-collapse: collapse;
    font-size: 12.5px;
  }
  .ctx th,
  .ctx td {
    text-align: left;
    padding: 4px;
    border-bottom: 1px solid var(--border);
  }
  .small {
    font-size: 11.5px;
  }
  .q {
    flex: 1;
    min-width: 200px;
  }
  .num {
    width: 72px;
  }
  .snip {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 6px 8px;
    margin: 6px 0;
  }
  .n {
    font-family: var(--mono);
    color: var(--fg-faint);
  }
  .why {
    color: var(--fg-dim);
  }
  .snip pre {
    white-space: pre-wrap;
    font-size: 11.5px;
    max-height: 180px;
    overflow: auto;
    margin: 4px 0 0;
  }
</style>
