<script lang="ts">
  // Sources: project wikis, shared folders and ZIM archives, with health,
  // enable/disable, privacy level and write permission.
  import { onMount } from "svelte";
  import { open as pick } from "@tauri-apps/plugin-dialog";
  import { app, errorText, toast } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import type { Privacy, SourceHealth } from "../../wiki/types";

  let { project, onchanged }: { project: string | null; onchanged: () => void } = $props();

  let rows = $state<SourceHealth[]>([]);
  let error = $state("");
  let gh = $state<{ url: string; dir: string } | null>(null);

  const PRIVACY: { id: Privacy; label: string; hint: string }[] = [
    { id: "Shared", label: "Shared", hint: "Every project (and its AI context) may use it" },
    { id: "ProjectOnly", label: "This project only", hint: "Only its own project sees it in context and AI tools" },
    { id: "LocalOnly", label: "Shared, local models only", hint: "Never sent to cloud models" },
  ];

  async function load(): Promise<void> {
    try {
      rows = await wikiApi.sources(project);
      error = "";
    } catch (e) {
      error = errorText(e);
    }
  }

  async function act(f: () => Promise<unknown>, ok?: string): Promise<void> {
    try {
      await f();
      if (ok) toast(ok, "ok");
      await load();
      onchanged();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function addFolder(): Promise<void> {
    const dir = await pick({ directory: true, title: "Add a wiki or notes folder" });
    if (typeof dir === "string") await act(() => wikiApi.addSource({ path: dir, kind: "Vault" }), "Folder added");
  }

  async function addZim(): Promise<void> {
    const f = await pick({ multiple: false, title: "Add an offline archive (.zim)", filters: [{ name: "ZIM archives", extensions: ["zim"] }] });
    if (typeof f === "string") await act(() => wikiApi.addSource({ path: f, kind: "Zim" }), "Archive added");
  }

  async function addProjects(): Promise<void> {
    const roots = [...new Set([project, ...app.recent].filter((x): x is string => !!x))];
    await act(async () => {
      const added = await wikiApi.discover(roots);
      toast(added.length ? `Added ${added.length} project wiki(s)` : "All known projects are already added", "ok");
    });
  }

  async function connectGithub(): Promise<void> {
    if (!gh) return;
    const g = gh;
    await act(() => wikiApi.gitConnect(g.dir, g.url, null), "Wiki cloned and added");
    gh = null;
  }

  const when = (t: number | null) => (t ? new Date(t * 1000).toLocaleTimeString() : "—");

  onMount(load);
</script>

<div class="panel">
  <div class="row">
    <button onclick={addProjects} title="Add the wiki folder of the open and recent projects">Add project wikis</button>
    <button onclick={addFolder}>Add folder…</button>
    <button onclick={addZim}>Add ZIM archive…</button>
    <button class="ghost" onclick={() => (gh = { url: "", dir: "" })}>Connect GitHub wiki…</button>
    <button class="ghost" onclick={() => act(() => wikiApi.refresh(null), "Re-indexed")}>Re-index all</button>
  </div>
  {#if gh}
    <div class="gh">
      <div class="row"><label for="gh-url" class="dim">Wiki URL</label><input id="gh-url" class="wide" placeholder="https://github.com/owner/repo.wiki.git" bind:value={gh.url} /></div>
      <div class="row">
        <label for="gh-dir" class="dim">New folder</label><input id="gh-dir" class="wide" placeholder="/path/to/new/folder" bind:value={gh.dir} />
        <button class="ghost" onclick={async () => { const d = await pick({ directory: true, title: "Parent folder" }); if (typeof d === "string" && gh) gh.dir = `${d}/${(gh.url.split("/").pop() ?? "wiki").replace(/\.git$/, "")}`; }}>Choose…</button>
      </div>
      <div class="row"><button class="primary" disabled={!gh.url || !gh.dir} onclick={connectGithub}>Clone & add</button><button class="ghost" onclick={() => (gh = null)}>Cancel</button><span class="faint small">Uses the app's VCS layer (git init + pull); your SSH agent and credential helpers apply.</span></div>
    </div>
  {/if}
  {#if error}<p class="notice err">{error}</p>{/if}
  <table class="src">
    <thead><tr><th>Source</th><th>Health</th><th>Privacy</th><th title="Rename and promotion may rewrite links here">Writes</th><th></th></tr></thead>
    <tbody>
      {#each rows as s (s.id)}
        <tr class:off={!s.enabled}>
          <td>
            <label class="row"><input type="checkbox" checked={s.enabled} onchange={(e) => act(() => wikiApi.updateSource(s.id, { enabled: (e.target as HTMLInputElement).checked }))} aria-label="Enabled" /> <strong>{s.name}</strong></label>
            <div class="faint small">{s.kind === "ProjectWiki" ? "project wiki" : s.kind === "Vault" ? "folder" : "offline archive"}{s.github_style ? " · GitHub style" : ""} · <span class="mono" title={s.path}>{s.path}</span></div>
            {#if s.project_root}<div class="faint small">project: <span class="mono">{s.project_root}</span>{project && s.project_root === project ? " (open)" : ""}</div>{/if}
            {#if s.error}<div class="bad small">{s.error}</div>{/if}
          </td>
          <td class="small">
            {#if s.zim}
              {s.zim.articles} articles · {s.zim.fulltext_index ? "title search (full-text index not read)" : "title search"}
            {:else}
              {s.pages} pages
              {#if s.broken}<span class="badge bad">{s.broken} broken</span>{/if}
              {#if s.orphans}<span class="badge warn">{s.orphans} orphans</span>{/if}
              {#if s.duplicates}<span class="badge warn">{s.duplicates} dup</span>{/if}
              {#if s.hidden}<span class="badge" title="Hidden from this project by the owner's privacy policy">{s.hidden} hidden</span>{/if}
              {#if s.skipped}<span class="badge" title="Too large or unreadable">{s.skipped} skipped</span>{/if}
              <div class="faint">indexed {when(s.last_indexed)}</div>
            {/if}
          </td>
          <td>
            <select value={s.privacy} onchange={(e) => act(() => wikiApi.updateSource(s.id, { privacy: (e.target as HTMLSelectElement).value as Privacy }))} aria-label="Privacy for {s.name}">
              {#each PRIVACY as p (p.id)}<option value={p.id} title={p.hint}>{p.label}</option>{/each}
            </select>
          </td>
          <td>
            {#if s.kind !== "Zim"}<input type="checkbox" checked={s.allow_writes} onchange={(e) => act(() => wikiApi.updateSource(s.id, { allow_writes: (e.target as HTMLInputElement).checked }))} aria-label="Allow link rewrites in {s.name}" />{/if}
          </td>
          <td><button class="ghost small" onclick={() => confirm(`Remove "${s.name}" from the wiki list? Files are not touched.`) && act(() => wikiApi.removeSource(s.id), "Removed")}>Remove</button></td>
        </tr>
      {:else}
        <tr><td colspan="5" class="faint">No sources yet. Add the project wikis, a notes folder, or an offline archive.</td></tr>
      {/each}
    </tbody>
  </table>
</div>

<style>
  .gh {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 8px;
    margin: 8px 0;
    display: grid;
    gap: 6px;
  }
  .wide {
    flex: 1;
    min-width: 240px;
  }
  .src {
    width: 100%;
    border-collapse: collapse;
    margin-top: 10px;
    font-size: 12.5px;
  }
  .src th {
    text-align: left;
    font-weight: 600;
    color: var(--fg-dim);
    border-bottom: 1px solid var(--border);
    padding: 4px;
  }
  .src td {
    border-bottom: 1px solid var(--border);
    padding: 6px 4px;
    vertical-align: top;
  }
  tr.off {
    opacity: 0.55;
  }
  .small {
    font-size: 11.5px;
  }
  .mono {
    font-family: var(--mono);
    word-break: break-all;
  }
</style>
