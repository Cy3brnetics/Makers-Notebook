<script lang="ts">
  // The background service in the manager tab: is it running, what waits
  // for the user (approve or deny each), and which agent CLIs it may start
  // while the window is closed.
  import { onDestroy, onMount } from "svelte";
  import { daemonApi, pendingDetail, waitingItems, type DaemonSettings, type DaemonStatus, type PendingItem } from "../../assistant/daemonview";
  import { errorText, toast } from "../../state.svelte";

  let st = $state<DaemonStatus | null>(null);
  let items = $state<PendingItem[]>([]);
  let cfg = $state<DaemonSettings | null>(null);
  let error = $state("");
  let deciding = $state<number | null>(null);
  let timer: ReturnType<typeof setInterval> | undefined;

  const LABEL: Record<string, string> = { "claude-code": "Claude Code", antigravity: "Antigravity", codex: "Codex" };

  async function load(): Promise<void> {
    try {
      st = await daemonApi.status();
      cfg = await daemonApi.settings();
      items = st.running ? waitingItems(await daemonApi.pending()) : [];
      error = "";
    } catch (e) {
      error = errorText(e);
    }
  }

  async function decide(i: PendingItem, approve: boolean): Promise<void> {
    if (deciding !== null) return;
    deciding = i.n;
    try {
      const r = await daemonApi.decide(i.n, approve);
      toast(r.message || (approve ? "Approved." : "Denied."), "ok", 3000);
    } catch (e) {
      toast(`Item ${i.n}: ${errorText(e)}`, "error", 8000);
    } finally {
      deciding = null;
      await load();
    }
  }

  async function setWorker(id: string, on: boolean): Promise<void> {
    if (!cfg) return;
    const next = on ? [...new Set([...cfg.closed_workers, id])] : cfg.closed_workers.filter((w) => w !== id);
    try {
      const r = await daemonApi.workersSet(next);
      cfg = { ...cfg, closed_workers: r.closed_workers };
      await load();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }

  onMount(() => {
    void load();
    timer = setInterval(() => void load(), 5000);
  });
  onDestroy(() => clearInterval(timer));

  const workerNote = (id: string) => st?.status?.workers?.find((w) => w.id === id);
</script>

<h4>Background service</h4>
{#if error}<p class="err small">{error}</p>{/if}
{#if st}
  <p class="small dim">
    {#if st.running && st.status}
      Running (version {st.status.version}, pid {st.status.pid}). Manager {st.status.manager.plugged_in ? "on" : "off"}, {st.status.manager.ticks} ticks.
    {:else if st.embedded}
      Running inside the app: it stops when the window closes.
    {:else}
      Not running. Waiting items and closed-window work need it (see the docs on the background service).
    {/if}
  </p>
  {#if st.running}
    {#each items as i (i.n)}
      <div class="item">
        <div class="row"><b>#{i.n}</b> <span>{i.summary}</span><span class="spacer"></span><span class="faint small">{new Date(i.created_ms).toLocaleString()}</span></div>
        <div class="row small dim">{pendingDetail(i)} · from {i.origin}</div>
        {#if i.what.type === "message"}<pre class="small preview">{i.what.text.slice(0, 600)}</pre>{/if}
        <div class="row">
          <button class="primary small" disabled={deciding !== null} onclick={() => void decide(i, true)}>{deciding === i.n ? "…" : "Approve"}</button>
          <button class="ghost small" disabled={deciding !== null} onclick={() => void decide(i, false)}>Deny</button>
        </div>
      </div>
    {:else}
      <p class="faint small">Nothing waiting.</p>
    {/each}
  {/if}
  {#if cfg}
    <details>
      <summary class="small">Work while the window is closed</summary>
      <p class="small dim">
        The service may start these agent CLIs for ready plan steps. Each one sends project code to its cloud service, so it only runs when the assistant may send project data to the cloud.
        It uses the CLI's own permission prompts; the app's tool bridge and privacy file are not there. Built-in and pool models need the app open.
      </p>
      {#each cfg.choices as id (id)}
        {@const w = workerNote(id)}
        <label class="small row">
          <input type="checkbox" checked={cfg.closed_workers.includes(id)} onchange={(e) => void setWorker(id, e.currentTarget.checked)} />
          {LABEL[id] ?? id}
          {#if w && !w.ok}<span class="err">{w.note}</span>{/if}
        </label>
      {/each}
    </details>
  {/if}
{/if}

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .item {
    border-left: 3px solid var(--border-strong);
    background: var(--panel-2);
    padding: 4px 8px;
    margin-bottom: 4px;
  }
  .preview {
    white-space: pre-wrap;
    margin: 2px 0;
    max-height: 120px;
    overflow: auto;
  }
  .err {
    color: var(--red, #e66);
  }
  h4 {
    margin: 6px 0 2px;
  }
</style>
