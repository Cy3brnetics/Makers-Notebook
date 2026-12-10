<script lang="ts">
  // Squirrel: a container manager for the human. No AI anywhere — every
  // action is deterministic code in crates/mn-squirrel, and agents have no
  // access to it. Hosts: this computer plus Remote Lab SSH hosts.
  import { onDestroy, onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { sq, onSq, SQ_EVENTS } from "../../squirrel/api";
  import { squirrel } from "../../squirrel/store.svelte";
  import { isVaultLocked, refreshFor, type Tab as RTab } from "../../squirrel/events";
  import type { ContainerRow, EngineEvent, HostStatus, ImageRow, NetworkRow, StackRow, VolumeRow } from "../../squirrel/types";
  import { app, closeColumn, errorText, openSingleton, toast } from "../../state.svelte";
  import ContainersTab from "./ContainersTab.svelte";
  import StacksTab from "./StacksTab.svelte";
  import ImagesTab from "./ImagesTab.svelte";
  import VolumesTab from "./VolumesTab.svelte";
  import NetworksTab from "./NetworksTab.svelte";
  import EventsTab from "./EventsTab.svelte";
  import SystemTab from "./SystemTab.svelte";
  import ChecksTab from "./ChecksTab.svelte";
  import ConfirmDialog from "./ConfirmDialog.svelte";
  import ProgressList from "./ProgressList.svelte";

  let { index, tab: initialTab }: { index: number; tab?: string } = $props();

  const TABS = ["Containers", "Stacks", "Images", "Volumes", "Networks", "Events", "System", "Checks"] as const;
  type Tab = (typeof TABS)[number];
  let tab = $state<Tab>(TABS.find((t) => t.toLowerCase() === initialTab) ?? "Containers");

  let containers = $state<ContainerRow[]>([]);
  let stacks = $state<StackRow[]>([]);
  let images = $state<ImageRow[]>([]);
  let volumes = $state<VolumeRow[]>([]);
  let networks = $state<NetworkRow[]>([]);
  let events = $state<EngineEvent[]>([]);
  let volSizes = $state(false);
  let loading = $state(false);
  let showSettings = $state(false);
  let eventsStream: number | null = null;
  let unlisten: (() => void)[] = [];
  let pendingRefresh = new Set<RTab>();
  let timer: ReturnType<typeof setTimeout> | undefined;

  const status = $derived<HostStatus>(squirrel.current?.status ?? { state: "disconnected" });
  const connected = $derived(status.state === "connected");

  async function refresh(which: Tab | RTab = tab): Promise<void> {
    const h = squirrel.host;
    if (!connected) return;
    loading = true;
    try {
      const w = which.toString().toLowerCase();
      if (w === "containers" || w === "stacks" || w === "system") {
        containers = await sq.containers(h, true);
        if (w === "stacks") stacks = await sq.stacks(h);
      } else if (w === "images") images = await sq.images(h);
      else if (w === "volumes") volumes = await sq.volumes(h, volSizes);
      else if (w === "networks") networks = await sq.networks(h);
    } catch (e) {
      toast(errorText(e), "error");
    }
    loading = false;
  }

  function queueRefresh(tabs: RTab[]): void {
    for (const t of tabs) pendingRefresh.add(t);
    clearTimeout(timer);
    timer = setTimeout(() => {
      const cur = tab.toLowerCase() as RTab;
      if (pendingRefresh.has(cur)) void refresh(tab);
      pendingRefresh.clear();
    }, 600);
  }

  async function startEvents(): Promise<void> {
    if (eventsStream != null) await sq.stopStream(eventsStream).catch(() => {});
    eventsStream = null;
    if (!connected) return;
    try {
      eventsStream = (await sq.eventsWatch(squirrel.host)).stream;
    } catch {
      // shown by the host status
    }
  }

  // SSH hosts whose key lives in the Remote Lab key vault need it unlocked.
  // Try the passphrase saved in the OS keychain once; otherwise ask here.
  let vaultAsk = $state<null | { exists: boolean }>(null);
  let vaultPass = $state("");
  let vaultRemember = $state(false);
  let vaultBusy = $state(false);
  let vaultError = $state("");
  let triedKeychain = false;

  /** True when the vault was opened from the keychain and the connect should be retried. */
  async function vaultLocked(): Promise<boolean> {
    const st = await invoke<{ exists: boolean; unlocked: boolean }>("vault_status").catch(() => ({ exists: false, unlocked: false }));
    if (st.unlocked) return true;
    if (st.exists && !triedKeychain) {
      triedKeychain = true;
      try {
        if (await invoke<boolean>("vault_open_keychain")) return true;
      } catch (e) {
        vaultError = errorText(e);
      }
    }
    vaultAsk = { exists: st.exists };
    return false;
  }

  async function unlockVault(): Promise<void> {
    if (!vaultPass) return;
    vaultBusy = true;
    vaultError = "";
    try {
      await invoke("vault_open", { passphrase: vaultPass, create: false });
      if (vaultRemember) await invoke("keychain_set", { name: "keyvault", secret: vaultPass }).catch((e) => toast(errorText(e), "error"));
      vaultPass = "";
      vaultAsk = null;
      await connect();
    } catch (e) {
      vaultError = errorText(e);
    } finally {
      vaultBusy = false;
    }
  }

  async function connect(host = squirrel.host, accept?: string): Promise<void> {
    try {
      const r = await sq.connect(host, accept);
      if (r.status === "unknown_host" && r.fingerprint) {
        const ok = confirm(`First connection to this host.\n\nIts SSH host key fingerprint is:\n${r.fingerprint}\n\nCompare it with the server (ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub) and accept only if it matches.`);
        if (ok) return connect(host, r.fingerprint);
      } else if (r.status === "error") {
        if (isVaultLocked(r.message)) {
          if (await vaultLocked()) return connect(host, accept);
        } else toast(r.message ?? "connection failed", "error", 8000);
      } else vaultAsk = null;
    } catch (e) {
      if (isVaultLocked(errorText(e)) && (await vaultLocked())) return connect(host, accept);
      if (!isVaultLocked(errorText(e))) toast(errorText(e), "error");
    }
    await squirrel.loadHosts();
    events = [];
    await startEvents();
    await refresh(tab);
  }

  async function switchHost(id: string): Promise<void> {
    squirrel.host = id;
    containers = [];
    stacks = [];
    images = [];
    volumes = [];
    networks = [];
    events = [];
    const h = squirrel.current;
    if (h && h.status.state !== "connected") await connect(id);
    else {
      await startEvents();
      await refresh(tab);
    }
  }

  async function setReadOnly(v: boolean): Promise<void> {
    squirrel.hosts = await sq.hostSettings(squirrel.host, { read_only: v });
  }

  async function setSetting(s: { allow_file_writes?: boolean; transport?: string; remote_cli?: string; socket_path?: string }): Promise<void> {
    try {
      squirrel.hosts = await sq.hostSettings(squirrel.host, s);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(async () => {
    unlisten.push(
      await onSq<{ stream: number; event?: EngineEvent; done?: boolean }>(SQ_EVENTS.events, (p) => {
        if (p.stream !== eventsStream || !p.event) return;
        events = [p.event, ...events].slice(0, 1000);
        queueRefresh(refreshFor(p.event));
      }),
      await onSq<{ host: string; status: HostStatus }>(SQ_EVENTS.host, (p) => {
        const h = squirrel.hosts.find((x) => x.id === p.host);
        if (h) h.status = p.status;
      }),
    );
    try {
      await squirrel.loadHosts();
      await connect(squirrel.host);
    } catch (e) {
      toast(errorText(e), "error");
    }
  });

  onDestroy(() => {
    if (eventsStream != null) void sq.stopStream(eventsStream);
    clearTimeout(timer);
    for (const u of unlisten) u();
  });

  $effect(() => {
    void tab;
    void refresh(tab);
  });

  function onKey(e: KeyboardEvent): void {
    if (e.altKey && /^[1-8]$/.test(e.key)) {
      tab = TABS[Number(e.key) - 1];
      e.preventDefault();
    } else if (e.altKey && e.key.toLowerCase() === "r") {
      void refresh(tab);
      e.preventDefault();
    }
  }

  const dotTone = $derived(status.state === "connected" ? "ok" : status.state === "error" ? "bad" : status.state === "connecting" ? "warn" : "dim");
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (column-wide Alt+1..8 shortcuts) -->
<section class="col sq" style:--col-w="760px" onfocusin={() => (app.focused = index)} onkeydown={onKey} aria-label="Squirrel container manager">
  <header>
    <span class="name">Squirrel</span>
    <span class="faint small">containers · no AI</span>
    <span class="spacer"></span>
    <span class="dot sq-tone-{dotTone}" title={status.state}></span>
    <select value={squirrel.host} onchange={(e) => switchHost((e.target as HTMLSelectElement).value)} aria-label="Host">
      {#each squirrel.hosts as h (h.id)}<option value={h.id}>{h.name}{h.kind === "ssh" ? ` (${h.address})` : ""}</option>{/each}
    </select>
    {#if !connected}<button class="ghost" onclick={() => connect()}>Connect</button>{/if}
    <button class="ghost" class:ro={squirrel.readOnly} onclick={() => setReadOnly(!squirrel.readOnly)} title={squirrel.readOnly ? "Read-only: no changes on this host. Click to allow changes." : "Changes allowed. Click to make this host read-only."}>{squirrel.readOnly ? "🔒 read-only" : "🔓 read-write"}</button>
    <button class="ghost" onclick={() => (showSettings = !showSettings)} aria-expanded={showSettings} title="Host settings">⚙</button>
    <button class="ghost" onclick={() => refresh(tab)} disabled={loading} title="Refresh (Alt+R)">↻</button>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  {#if vaultAsk && (status.state !== "connected")}
    <form class="notice warn vault" onsubmit={(e) => { e.preventDefault(); void unlockVault(); }}>
      {#if vaultAsk.exists}
        <span>🔑 This host's SSH key is in the key vault, which is locked.</span>
        <!-- svelte-ignore a11y_autofocus -->
        <input type="password" bind:value={vaultPass} placeholder="Vault passphrase" aria-label="Vault passphrase" autocomplete="current-password" autofocus disabled={vaultBusy} />
        <label class="small"><input type="checkbox" bind:checked={vaultRemember} /> remember in OS keychain</label>
        <button type="submit" disabled={vaultBusy || !vaultPass}>{vaultBusy ? "Unlocking…" : "Unlock & connect"}</button>
      {:else}
        <span>🔑 This host needs a key from the key vault, but no vault exists yet.</span>
        <button type="button" onclick={() => openSingleton("remote")}>Set it up in Remote Lab</button>
      {/if}
      {#if vaultError}<span class="bad small">{vaultError}</span>{/if}
    </form>
  {:else if status.state === "error"}<div class="notice err">{status.message}</div>{/if}
  {#if status.note}<div class="notice warn">{status.note}</div>{/if}
  {#if showSettings && squirrel.current}
    <div class="settings small">
      <span class="faint">Endpoint</span><span class="mono">{status.endpoint ?? "—"}{status.version ? ` · ${status.engine} ${status.version} · API ${status.api_version}` : ""}</span>
      {#if squirrel.current.kind === "ssh"}
        <span class="faint">Transport</span>
        <select value={squirrel.current.transport_pref} onchange={(e) => setSetting({ transport: (e.target as HTMLSelectElement).value })}>
          <option value="auto">auto (stream-local, then dial-stdio)</option><option value="streamlocal">SSH stream-local to the socket</option><option value="dial-stdio">docker system dial-stdio</option>
        </select>
        <span class="faint">Remote CLI</span>
        <select value={squirrel.current.remote_cli} onchange={(e) => setSetting({ remote_cli: (e.target as HTMLSelectElement).value })}><option>docker</option><option>podman</option></select>
        <span class="faint">Compose files</span>
        <label><input type="checkbox" checked={squirrel.current.allow_file_writes} onchange={(e) => setSetting({ allow_file_writes: (e.target as HTMLInputElement).checked })} /> allow editing compose files on this host</label>
      {/if}
      <span class="faint">Actions</span><span>Every change is recorded in the audit log (System tab). Destructive ones ask for confirmation.</span>
    </div>
  {/if}
  <div class="tabs" role="tablist" aria-label="Squirrel sections">
    {#each TABS as t, i (t)}<button role="tab" aria-selected={tab === t} class:on={tab === t} onclick={() => (tab = t)} title="Alt+{i + 1}">{t}</button>{/each}
  </div>
  <div class="col-body body">
    {#if !connected}
      <p class="faint">{status.state === "connecting" ? "Connecting…" : "Not connected."}</p>
    {:else if tab === "Containers"}
      <ContainersTab rows={containers} reload={() => refresh("Containers")} />
    {:else if tab === "Stacks"}
      <StacksTab {stacks} {containers} reload={() => refresh("Stacks")} />
    {:else if tab === "Images"}
      <ImagesTab rows={images} reload={() => refresh("Images")} />
    {:else if tab === "Volumes"}
      <VolumesTab rows={volumes} bind:sizes={volSizes} reload={() => refresh("Volumes")} />
    {:else if tab === "Networks"}
      <NetworksTab rows={networks} reload={() => refresh("Networks")} />
    {:else if tab === "Events"}
      <EventsTab {events} onclear={() => (events = [])} />
    {:else if tab === "System"}
      <SystemTab names={containers.map((c) => c.name)} />
    {:else}
      <ChecksTab />
    {/if}
  </div>
  <ProgressList />
  <ConfirmDialog />
</section>

<style>
  .small {
    font-size: 11px;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: currentColor;
    flex: none;
  }
  header select {
    max-width: 220px;
    min-height: 24px;
  }
  .ro {
    color: var(--warn-fg);
  }
  .tabs {
    display: flex;
    gap: 2px;
    padding: 2px 8px;
    border-bottom: 1px solid var(--border);
    background: var(--panel);
    overflow-x: auto;
    flex: none;
  }
  .tabs button {
    min-height: 24px;
    padding: 0 8px;
    background: transparent;
    border-color: transparent;
    font-size: 12px;
  }
  .tabs button.on {
    border-color: var(--border-strong);
    background: var(--panel-2);
    color: var(--accent-fg);
  }
  .body {
    display: flex;
    flex-direction: column;
    padding: 8px;
  }
  .body > :global(*) {
    flex: 1;
    min-height: 0;
  }
  .vault {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .vault input[type="password"] {
    width: 200px;
  }
  .settings {
    display: grid;
    grid-template-columns: 110px 1fr;
    gap: 4px 8px;
    padding: 6px 12px;
    border-bottom: 1px solid var(--border);
    background: var(--panel-2);
    align-items: center;
  }

  /* Shared pieces for the Squirrel children (scoped to the column). */
  .sq :global(.sq-toolbar) {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
    margin-bottom: 4px;
  }
  .sq :global(.sq-toolbar .spacer) {
    flex: 1;
  }
  .sq :global(.sq-toolbar label) {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 12px;
  }
  .sq :global(table.sq-t) {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  .sq :global(table.sq-t th) {
    text-align: left;
    font-weight: 500;
    color: var(--fg-dim);
    border-bottom: 1px solid var(--border-strong);
    position: sticky;
    top: 0;
    background: var(--bg);
    padding: 2px 6px;
    white-space: nowrap;
  }
  .sq :global(table.sq-t td) {
    padding: 2px 6px;
    border-bottom: 1px solid var(--border);
    vertical-align: middle;
  }
  .sq :global(table.sq-t tbody tr:hover) {
    background: var(--hover);
  }
  .sq :global(table.sq-t tr.cursor) {
    outline: 1px solid var(--accent);
    outline-offset: -1px;
  }
  .sq :global(table.sq-t tr.sel) {
    background: var(--cyan-dim);
  }
  .sq :global(button.th) {
    background: transparent;
    border: none;
    padding: 0;
    min-height: 0;
    color: inherit;
    font: inherit;
  }
  .sq :global(.sq-badge) {
    display: inline-block;
    font-size: 10px;
    line-height: 14px;
    padding: 0 5px;
    margin-left: 4px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    color: var(--fg-dim);
    white-space: nowrap;
  }
  .sq :global(.sq-badge.ok) {
    border-color: var(--green);
    color: var(--ok-fg);
  }
  .sq :global(.sq-badge.warn) {
    border-color: var(--accent-2);
    color: var(--warn-fg);
  }
  .sq :global(.sq-badge.bad) {
    border-color: var(--red);
    color: var(--err-fg);
  }
  .sq :global(.sq-tone-ok) {
    color: var(--green);
  }
  .sq :global(.sq-tone-bad) {
    color: var(--red);
  }
  .sq :global(.sq-tone-warn) {
    color: var(--amber);
  }
  .sq :global(.sq-tone-dim) {
    color: var(--fg-faint);
  }
  .sq :global(.sq-subtabs) {
    display: flex;
    gap: 2px;
    padding: 2px 8px;
    border-bottom: 1px solid var(--border);
    flex-wrap: wrap;
  }
  .sq :global(.sq-subtabs button) {
    min-height: 22px;
    padding: 0 7px;
    font-size: 11px;
    background: transparent;
    border-color: transparent;
  }
  .sq :global(.sq-subtabs button.on) {
    border-color: var(--border-strong);
    background: var(--panel-2);
  }
</style>
