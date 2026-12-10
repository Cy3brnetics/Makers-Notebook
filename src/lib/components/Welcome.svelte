<script lang="ts">
  import { open } from "@tauri-apps/plugin-dialog";
  import { api } from "../api";
  import { app, errorText, openFile, openProject, recentFiles, toast } from "../state.svelte";
  import WorkspaceCard from "./WorkspaceCard.svelte";
  import { libraryApi } from "../library.svelte";
  import ProjectVaultColumn from "./ProjectVaultColumn.svelte";
  let showVault = $state(false);

  const files = recentFiles().slice(0, 8);
  async function openRecentFile(root: string, path: string): Promise<void> {
    await openProject(root);
    openFile(path);
  }

  // Project dashboard: recent projects and new projects from templates.
  let { onOpenProject }: { onOpenProject: () => void } = $props();

  // The desktop backend has the full starter list (ADR 0029); these four also work in the browser version.
  let TEMPLATES = $state([
    { id: "blank", name: "Notebook", about: "Notes, Kanban plan, no build" },
    { id: "arduino", name: "Arduino sketch", about: "Uno sketch with serial output, build enabled" },
    { id: "cad", name: "OpenSCAD part", about: "Parametric enclosure with customizer" },
    { id: "arduino_cad", name: "Arduino + enclosure", about: "Sketch plus a parametric case" },
  ]);
  $effect(() => {
    if (!import.meta.env.MN_WEB) void libraryApi.projectTemplates().then((t) => t.length && (TEMPLATES = t)).catch(() => undefined);
  });
  let name = $state("");
  let template = $state("arduino");
  let git = $state(true);
  let parent = $state<string>(typeof localStorage !== "undefined" ? (localStorage.getItem("mn.newParent") ?? "") : "");
  let busy = $state(false);

  async function pickParent(): Promise<void> {
    const d = await open({ directory: true, title: "Create the project inside…" });
    if (typeof d === "string") {
      parent = d;
      localStorage.setItem("mn.newParent", d);
    }
  }

  const WEB = import.meta.env.MN_WEB;
  async function create(): Promise<void> {
    if (!WEB && !parent) await pickParent();
    if (!WEB && !parent) return;
    busy = true;
    try {
      const root = await api.projectCreate(WEB ? "" : parent, name, template, WEB ? false : git);
      toast(`Created ${root}`, "ok");
      name = "";
      await openProject(root);
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = false;
    }
  }

  async function forget(r: string): Promise<void> {
    app.recent = app.recent.filter((x) => x !== r);
    localStorage.setItem("mn.recent.v1", JSON.stringify(app.recent));
  }
</script>

<section class="dash">
  <div class="hero">
    <img src="/icon.svg" alt="" width="48" height="48" />
    <div>
      <h1>Maker's Notebook</h1>
      <p class="dim">{#if WEB}{app.info?.milestone === "server" ? "Browser version · projects on your server" : "Browser version · projects stored in this browser, works offline"}{:else}Desktop {app.desktop + 1} · local-first, works offline, no account.{/if}</p>
    </div>
  </div>

  <div class="grid">
    <div class="card">
      <h2>Recent</h2>
      {#each app.recent as r (r)}
        <div class="recent">
          <button class="link" onclick={() => openProject(r)} title={r}>
            <strong>{r.split("/").pop()}</strong><span class="faint mono small">{r}</span>
          </button>
          <button class="ghost tiny" onclick={() => forget(r)} title="Remove from the list (the folder is not touched)">✕</button>
        </div>
      {:else}
        <p class="faint">No projects yet.</p>
      {/each}
      <button class="primary" onclick={onOpenProject}>{WEB ? "Open project…" : "Open folder…"}</button>
      {#if files.length}
        <h2 class="files-h">Recent files</h2>
        {#each files as f (f.root + f.path)}
          <button class="link file" onclick={() => openRecentFile(f.root, f.path)} title="{f.root}/{f.path}">
            <span class="mono">{f.path.split("/").pop()}</span> <span class="faint small">{f.root.split("/").pop()}/{f.path}</span>
          </button>
        {/each}
      {/if}
    </div>

    <form class="card" onsubmit={(e) => { e.preventDefault(); void create(); }}>
      <h2>New project</h2>
      <input bind:value={name} placeholder="Project name (e.g. Line Follower)" aria-label="Project name" />
      <div class="templates">
        {#each TEMPLATES as t (t.id)}
          <label class="tpl" class:on={template === t.id}>
            <input type="radio" name="tpl" value={t.id} bind:group={template} />
            <strong>{t.name}</strong><span class="faint small">{t.about}</span>
          </label>
        {/each}
      </div>
      {#if !WEB}<label class="small"><input type="checkbox" bind:checked={git} /> Create a Git repository</label>{/if}
      <div class="row">
        {#if WEB}<span class="faint small">{app.info?.milestone === "server" ? "On this server" : "Stored in this browser"}</span>{:else}<button type="button" class="ghost" onclick={pickParent}>{parent ? `In ${parent}` : "Choose where…"}</button>{/if}
        <button class="primary" type="submit" disabled={busy || !name.trim()}>Create</button>
      </div>
    </form>
    {#if !WEB}
      <WorkspaceCard />
      <div class="card vaultcard">
        <h2>Project vault</h2>
        <p class="faint small">Finished projects packed into one VHDX file on a big drive, searchable without unpacking.</p>
        <button onclick={() => (showVault = !showVault)}>{showVault ? "Hide vault" : "Open project vault…"}</button>
      </div>
    {/if}
  </div>
  {#if showVault}<div class="vaultpane"><ProjectVaultColumn index={-1} onclose={() => (showVault = false)} /></div>{/if}

  <div class="status faint">
    {#if app.info}{app.info.milestone} · v{app.info.version} · arduino-cli {app.info.arduino_cli ?? "not found"}{/if}
  </div>
</section>

<style>
  .vaultcard {
    grid-column: 1 / -1;
  }
  .vaultpane {
    margin-top: 12px;
    border: 1px solid var(--border);
    border-radius: 8px;
    max-height: 70vh;
    overflow: auto;
  }
  .files-h {
    margin-top: 14px;
  }
  .file {
    display: block;
    text-align: left;
    padding: 2px 0;
  }
  .dash {
    margin: auto;
    width: min(880px, 100%);
    padding: 24px;
  }
  .hero {
    display: flex;
    gap: 14px;
    align-items: center;
    margin-bottom: 18px;
  }
  h1 {
    margin: 0;
    font-size: 22px;
  }
  h2 {
    font-size: 13px;
    color: var(--fg-dim);
    margin: 0 0 8px;
  }
  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 14px;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    background: var(--panel);
  }
  .recent {
    display: flex;
    align-items: center;
  }
  .link {
    flex: 1;
    flex-direction: column;
    align-items: flex-start;
    border: none;
    background: transparent;
    min-height: 0;
    padding: 4px;
    overflow: hidden;
  }
  .link .mono {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .templates {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
  }
  .tpl {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 6px;
    cursor: pointer;
  }
  .tpl.on {
    border-color: var(--cyan);
  }
  .tpl input {
    display: none;
  }
  .row {
    display: flex;
    gap: 6px;
    justify-content: space-between;
  }
  .small {
    font-size: 11px;
  }
  .tiny {
    min-height: 0;
    padding: 1px 6px;
  }
  .status {
    margin-top: 18px;
    font-size: 11px;
    text-align: center;
  }
</style>
