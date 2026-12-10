<script lang="ts">
  // Compose stacks: detected from labels; up/down/pull/restart; logs; the
  // compose file (edit locally, read-only on remote hosts unless allowed);
  // validate; new stack from a Wolfi template.
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { sq } from "../../squirrel/api";
  import { squirrel } from "../../squirrel/store.svelte";
  import type { ContainerRow, LogLine, StackRow, TemplateInfo } from "../../squirrel/types";
  import { errorText, toast } from "../../state.svelte";

  let { stacks, containers, reload }: { stacks: StackRow[]; containers: ContainerRow[]; reload: () => void } = $props();

  let sel = $state<string | null>(null);
  let file = $state<{ path: string; text: string; writable: boolean } | null>(null);
  let draft = $state("");
  let logs = $state<LogLine[] | null>(null);
  let validation = $state<{ ok: boolean; message: string } | null>(null);
  let showNew = $state(false);
  let templates = $state<TemplateInfo[]>([]);
  let nt = $state({ dir: "", project: "", template: "node", port: "" });
  const host = $derived(squirrel.host);
  const stack = $derived(stacks.find((s) => s.project === sel) ?? null);
  const members = $derived(containers.filter((c) => c.compose_project === sel));
  const dirty = $derived(!!file && draft !== file.text);

  async function select(s: StackRow): Promise<void> {
    sel = s.project;
    file = null;
    logs = null;
    validation = null;
    if (s.config_files[0]) {
      try {
        file = await sq.composeRead(host, s.config_files[0]);
        draft = file.text;
      } catch (e) {
        toast(errorText(e), "error");
      }
    }
  }

  async function run(action: string): Promise<void> {
    if (!stack) return;
    let confirm: string | undefined;
    let remove_volumes = false;
    if (action === "down") {
      const c = await squirrel.confirm({ host, action: "stack.down", target: stack.project, title: `Bring stack ${stack.project} down?`, detail: "Stops and removes its containers and networks.", option: "Also remove its named volumes (data loss)" });
      if (!c) return;
      confirm = c.token;
      remove_volumes = c.option;
    }
    try {
      const r = await sq.stackAction(host, stack.project, action, { confirm, remove_volumes });
      const done = await squirrel.track(r.stream, `compose ${action} ${stack.project}`);
      toast(done.ok ? `compose ${action} ${stack.project}: done` : `compose ${action} failed: ${done.message}`, done.ok ? "ok" : "error", 6000);
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
    reload();
  }

  async function validate(): Promise<void> {
    if (!file) return;
    try {
      validation = await sq.composeValidate(host, file.path);
    } catch (e) {
      validation = { ok: false, message: errorText(e) };
    }
  }

  async function saveFile(): Promise<void> {
    if (!file || !dirty) return;
    const c = await squirrel.confirm({ host, action: "compose.write", target: file.path, title: `Save ${file.path}?`, detail: "The previous version is kept in the app data folder." });
    if (!c) return;
    try {
      const r = await sq.composeWrite(host, file.path, draft, c.token);
      file = { ...file, text: draft };
      toast(`Saved${r.backup ? `; previous version kept at ${r.backup}` : ""}`, "ok", 6000);
      await validate();
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }

  async function loadLogs(): Promise<void> {
    if (!stack) return;
    try {
      logs = await sq.stackLogs(host, stack.project, 200);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function newStack(): Promise<void> {
    showNew = !showNew;
    if (showNew && !templates.length) templates = await sq.templates().catch(() => []);
  }

  async function pickDir(): Promise<void> {
    const d = await openDialog({ directory: true });
    if (typeof d === "string") nt.dir = d;
  }

  async function create(): Promise<void> {
    try {
      const r = await sq.stackCreate(nt.dir, nt.project, nt.template, nt.port ? Number(nt.port) : undefined);
      const issues = r.lint.findings.filter((f) => f.severity !== "info");
      toast(`Created ${r.files.length} files in ${r.dir}${issues.length ? ` — lint: ${issues.length} issue(s), e.g. ${issues[0].rule}` : " — lint passed"}`, "ok", 8000);
      if (confirm(`Build and start ${nt.project} now (docker compose up)?`)) {
        const s = await sq.stackAction("local", nt.project, "up", { config_file: r.compose, working_dir: r.dir });
        await squirrel.track(s.stream, `compose up ${nt.project}`);
        reload();
      }
      showNew = false;
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }
</script>

<div class="split">
  <div class="list">
    <div class="sq-toolbar"><strong>Stacks</strong><span class="spacer"></span><button class="ghost" onclick={newStack} disabled={host !== "local"} title={host !== "local" ? "New stacks are created on this computer" : "New stack from a Wolfi template"}>New…</button></div>
    {#if showNew}
      <form class="new" onsubmit={(e) => (e.preventDefault(), create())}>
        <label>Template <select bind:value={nt.template}>{#each templates as t (t.id)}<option value={t.id} title={t.summary}>{t.name}</option>{/each}</select></label>
        <label>Project <input type="text" bind:value={nt.project} placeholder="my-app" pattern="[a-z0-9][a-z0-9_\-]*" required /></label>
        <label>Port <input type="number" bind:value={nt.port} placeholder="default" min="1" max="65535" /></label>
        <label>Folder <span class="row"><input type="text" class="mono" bind:value={nt.dir} placeholder="/path/to/empty/folder" required /><button type="button" onclick={pickDir}>…</button></span></label>
        <p class="faint small">Writes a hardened Dockerfile, .dockerignore and compose.yaml (read-only root, no capabilities, nonroot, port on 127.0.0.1). Existing files are never overwritten.</p>
        <button class="primary" type="submit" disabled={!nt.dir || !nt.project}>Create</button>
      </form>
    {/if}
    {#each stacks as s (s.project)}
      <button class="item" class:on={sel === s.project} onclick={() => select(s)}>
        <span class="mono">{s.project}</span>
        <span class="sq-badge {s.status === 'running' ? 'ok' : s.status === 'partial' ? 'warn' : ''}">{s.running}/{s.total}</span>
      </button>
    {:else}
      <p class="faint small">No compose stacks (found from com.docker.compose.* labels).</p>
    {/each}
  </div>
  <div class="detail">
    {#if stack}
      <div class="sq-toolbar">
        <strong class="mono">{stack.project}</strong>
        <span class="spacer"></span>
        <button disabled={squirrel.readOnly} onclick={() => run("up")}>Up</button>
        <button disabled={squirrel.readOnly} onclick={() => run("pull")}>Pull</button>
        <button disabled={squirrel.readOnly} onclick={() => run("restart")}>Restart</button>
        <button disabled={squirrel.readOnly} class="warn" onclick={() => run("down")}>Down…</button>
        <button class="ghost" onclick={loadLogs}>Logs</button>
      </div>
      <table class="sq-t"><tbody>{#each members as c (c.id)}<tr><td class="mono">{c.compose_service}</td><td class="mono small">{c.name}</td><td class="sq-tone-{c.state === 'running' ? 'ok' : 'dim'}">{c.state}</td><td class="small">{c.status}</td></tr>{/each}</tbody></table>
      {#if logs}
        <pre class="mono out">{logs.map((l) => `${l.container}  ${l.text}`).join("\n") || "(no logs)"}</pre>
      {/if}
      {#if file}
        <div class="sq-toolbar">
          <span class="mono small ell" title={file.path}>{file.path}</span>
          <span class="spacer"></span>
          <button class="ghost" onclick={validate}>Validate</button>
          {#if file.writable}<button class="primary" disabled={!dirty} onclick={saveFile}>Save</button>{:else}<span class="faint small">read-only</span>{/if}
        </div>
        {#if validation}<p class="small" class:ok={validation.ok} class:bad={!validation.ok}>{validation.ok ? "Valid compose file" : validation.message}</p>{/if}
        <textarea class="mono editor" bind:value={draft} readonly={!file.writable} spellcheck="false" aria-label="Compose file"></textarea>
      {:else if stack.config_files.length === 0}
        <p class="faint small">No compose file label on this stack.</p>
      {/if}
    {:else}
      <p class="faint">Pick a stack.</p>
    {/if}
  </div>
</div>

<style>
  .split {
    display: grid;
    grid-template-columns: minmax(150px, 30%) 1fr;
    gap: 8px;
    height: 100%;
    min-height: 0;
  }
  .list,
  .detail {
    overflow: auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .item {
    justify-content: space-between;
    width: 100%;
  }
  .item.on {
    border-color: var(--accent);
  }
  .new {
    display: flex;
    flex-direction: column;
    gap: 4px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 6px;
  }
  .new label {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 11px;
  }
  .row {
    display: flex;
    gap: 4px;
  }
  .row input {
    flex: 1;
  }
  .editor {
    flex: 1;
    min-height: 220px;
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 6px;
    font-size: 12px;
    resize: vertical;
  }
  .out {
    max-height: 220px;
    overflow: auto;
    font-size: 11px;
    white-space: pre-wrap;
    background: var(--term-bg, var(--bg));
    padding: 4px 6px;
    border-radius: var(--radius);
  }
  .small {
    font-size: 11px;
  }
  .ell {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 60%;
  }
</style>
