<script lang="ts">
  import { untrack } from "svelte";
  import { api } from "../api";
  import { app, errorText, toast } from "../state.svelte";
  import { sync, syncApi, since } from "../syncapi.svelte";

  // Settings → Sync (ADR 0017). Server, project, device and on/off are
  // saved to the device-local config; the token goes to the OS keychain.
  type SyncCfg = { enabled?: boolean; server?: string; project?: string; device?: string; include?: string[] };
  const cfg = $derived(((app.project?.loaded.config as Record<string, unknown> | undefined)?.sync ?? {}) as SyncCfg);

  let server = $state("");
  let project = $state("");
  let device = $state("");
  let token = $state("");
  let hasToken = $state(false);
  let busy = $state(false);
  let tested = $state<string | null>(null);

  // Load the saved values when the project changes, not on every keystroke.
  $effect(() => {
    void app.project?.root;
    untrack(() => {
      server = cfg.server ?? "";
      project = cfg.project ?? "";
      device = cfg.device ?? "";
      if (!device) void syncApi.deviceDefault().then((d) => (device = d), () => undefined);
    });
  });
  $effect(() => {
    const s = server.trim(), p = project.trim();
    if (s && p) void syncApi.hasToken(s, p).then((h) => (hasToken = h), () => (hasToken = false));
    else hasToken = false;
  });

  async function guard(f: () => Promise<void>): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = false;
    }
  }

  const test = () =>
    guard(async () => {
      const r = await syncApi.test(server.trim(), project.trim(), token.trim() || null);
      tested = `Connected: ${r.files} files on the server (revision ${r.rev}).`;
    });

  const saveAndEnable = (enabled: boolean) =>
    guard(async () => {
      const s = server.trim().replace(/\/+$/, ""), p = project.trim();
      if (enabled && (!s || !p)) throw "Enter the server address and project first.";
      if (token.trim()) {
        await syncApi.setToken(s, p, token.trim());
        token = "";
        hasToken = true;
      }
      app.project = await api.saveLocalConfig({ sync: { enabled, server: s, project: p, device: device.trim() } });
      if (enabled) {
        const st = await syncApi.now();
        sync.status = st;
        if (st.state === "error") throw st.error ?? "Sync failed";
        toast(st.state === "inactive" ? "Sync is on, but this project is under version control: see below." : "Sync is on.", "ok");
      } else {
        sync.status = await syncApi.status();
        toast("Sync is off for this project on this computer.", "info");
      }
    });

  const forget = () =>
    guard(async () => {
      await syncApi.setToken(server.trim(), project.trim(), null);
      hasToken = false;
      toast("Token removed from the OS keychain.", "info");
    });

  const st = $derived(sync.status);
</script>

<h4>Sync <span class="faint small">(this computer)</span></h4>
<p class="hint">Keeps this project's files in step with your own Maker's Notebook server. Edits save locally first and sync in the background. Projects under Git or another version control system sync through it instead; only ignored paths listed in <span class="mono">sync.include</span> sync here (ADR 0017).</p>
<label class="field"><span>Server</span><input class="mono" placeholder="http://pi.local:8080" bind:value={server} aria-label="Sync server" /></label>
<label class="field"><span>Project on server</span><input class="mono" placeholder="bench" bind:value={project} aria-label="Sync project" /></label>
<label class="field"><span>This device</span><input bind:value={device} aria-label="Sync device name" /></label>
<label class="field">
  <span>Device token</span>
  <input type="password" placeholder={hasToken ? "saved in the OS keychain" : "mnt_… (create one on the server)"} bind:value={token} aria-label="Sync token" autocomplete="off" />
</label>
<div class="row">
  <button onclick={test} disabled={busy || !server.trim() || !project.trim()}>Test connection</button>
  {#if cfg.enabled}
    <button class="primary" onclick={() => saveAndEnable(true)} disabled={busy}>Save &amp; sync now</button>
    <button class="ghost" onclick={() => saveAndEnable(false)} disabled={busy}>Turn off</button>
  {:else}
    <button class="primary" onclick={() => saveAndEnable(true)} disabled={busy}>Turn on sync</button>
  {/if}
  {#if hasToken}<button class="ghost" onclick={forget} disabled={busy}>Forget token</button>{/if}
</div>
{#if tested}<p class="hint ok" data-sync-test>{tested}</p>{/if}
{#if st && cfg.enabled}
  <p class="hint" data-sync-state={st.state}>
    {#if st.state === "idle"}Last synced {since(st.last_ok)}{#if st.last} (revision {st.last.rev}){/if}.
    {:else if st.state === "syncing"}Syncing…
    {:else if st.state === "inactive"}This project is in a {st.vcs} working tree, so Git (or your VCS) syncs it. To sync ignored folders here too, add them to <span class="mono">sync.include</span> in <span class="mono">.maker/config.json</span>, e.g. <span class="mono">["captures/**"]</span>.
    {:else if st.state === "error"}<span class="err-text">{st.error}</span>
    {:else if st.state === "unconfigured"}Enter the server and project.
    {/if}
  </p>
  {#if st.conflicts.length}
    <div class="notice" data-sync-conflicts>
      <strong>{st.conflicts.length} conflict{st.conflicts.length === 1 ? "" : "s"}.</strong> Both sides changed these files; the server's version kept the name and yours was saved next to it:
      <ul>{#each st.conflicts as [p, copy] (copy)}<li class="mono">{p} → {copy}</li>{/each}</ul>
      <button class="ghost" onclick={() => syncApi.dismiss()}>Dismiss</button>
    </div>
  {/if}
  {#if st.last?.skipped.length}
    <details class="hint"><summary>{st.last.skipped.length} file(s) not synced</summary><ul>{#each st.last.skipped as [p, why] (p)}<li><span class="mono">{p}</span>: {why}</li>{/each}</ul></details>
  {/if}
{/if}

<style>
  .row {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
    margin: 6px 0;
  }
  .small {
    font-size: 11px;
    font-weight: normal;
  }
  .ok {
    color: var(--green);
  }
  .err-text {
    color: var(--red);
  }
  ul {
    margin: 4px 0;
    padding-left: 18px;
  }
</style>
