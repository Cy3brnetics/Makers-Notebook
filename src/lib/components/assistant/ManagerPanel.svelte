<script lang="ts">
  // Blade as manager (M3): the on/off switch, the autonomy level (set in the
  // Overview tab), the queue (step → worker → why), recent decisions, and
  // "Run one tick" / "Standup now". Blade is the project manager; you give
  // ideas and tune the results.
  import { onDestroy, onMount } from "svelte";
  import { AUTONOMY_TEXT, actionLine, managerApi, onManagerChanged, queueRows, when, workerBadge, type ManagerView, type StandupView } from "../../manager";
  import { errorText, toast } from "../../state.svelte";
  import { speak } from "../../assistant/voicebus.svelte";
  import DaemonSection from "./DaemonSection.svelte";

  let view = $state<ManagerView | null>(null);
  let standup = $state<StandupView | null>(null);
  let busy = $state(false);
  let error = $state("");
  let showWorkers = $state(false);
  let unlisten: (() => void) | undefined;

  async function refresh(): Promise<void> {
    try {
      view = await managerApi.get();
      error = "";
    } catch (e) {
      error = errorText(e);
    }
  }

  async function toggle(on: boolean): Promise<void> {
    try {
      view = await managerApi.setEnabled(on);
      toast(on ? "Manager on. It works inside the autonomy level." : "Manager off. Nothing starts on its own.", "info");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function tickOnce(): Promise<void> {
    busy = true;
    try {
      const actions = await managerApi.tick();
      if (!actions.length) toast("Nothing to do right now.", "info");
      for (const a of actions.slice(0, 3)) toast(actionLine(a), a.action === "error" ? "error" : "info", 6000);
      await refresh();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      busy = false;
    }
  }

  async function approve(plan: string, step: number): Promise<void> {
    try {
      await managerApi.approve(plan, step);
      toast(`Step ${step} approved. It starts on the next tick.`, "ok");
      await refresh();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function standupNow(): Promise<void> {
    try {
      standup = await managerApi.standup();
      void speak({ agent: "Blade", text: standup.text, priority: "normal", kind: "standup" });
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(() => {
    void refresh();
    void onManagerChanged(() => void refresh()).then((u) => (unlisten = u));
  });
  onDestroy(() => unlisten?.());

  const rows = $derived(view ? queueRows(view.queue) : []);
</script>

<div class="mgr">
  {#if error}<p class="err small">{error}</p>{/if}
  {#if view}
    <div class="row">
      <label class="switch"><input type="checkbox" checked={view.enabled} onchange={(e) => void toggle(e.currentTarget.checked)} /> Manager {view.enabled ? "on" : "off"}</label>
      <span class="badge" title={AUTONOMY_TEXT[view.autonomy].text}>Autonomy: {AUTONOMY_TEXT[view.autonomy].label}</span>
      <span class="spacer"></span>
      <button disabled={busy} onclick={() => void tickOnce()}>{busy ? "Working…" : "Run one tick"}</button>
      <button class="ghost" onclick={() => void standupNow()}>Standup now</button>
    </div>
    <p class="dim small">{AUTONOMY_TEXT[view.autonomy].text} Change the level in Overview. {view.enabled ? "" : "While off, only work you hand out (\"… for sub agents\") runs."}{view.skills_file ? "" : " No skill cards yet: routing uses the default tier table."}</p>

    <h4>Queue</h4>
    {#if rows.length}
      <table class="small">
        <thead><tr><th>Step</th><th>Worker</th><th>Why</th><th></th></tr></thead>
        <tbody>
          {#each rows as r (`${r.plan}#${r.step}`)}
            <tr class:running={r.state === "running"}>
              <td><span class="faint">{r.plan}</span> #{r.step} {r.title}</td>
              <td>{r.worker ?? "you"}</td>
              <td class="dim">{r.why}</td>
              <td>{#if r.state === "waiting"}<button class="ghost" onclick={() => void approve(r.plan, r.step)}>Approve</button>{:else}<span class="faint">{r.state}</span>{/if}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="faint small">No AI steps are ready. Write a plan, or ask Blade to split a draft up ("… for sub agents").</p>
    {/if}
    {#if view.batches.length}
      <p class="small dim">Handing out: {view.batches.map((b) => b.plan + (b.prefer ? ` (to ${b.prefer})` : "")).join(", ")}</p>
    {/if}

    {#if standup}
      <h4>Standup</h4>
      <pre class="standup small">{standup.text}</pre>
    {/if}

    <h4>Recent decisions</h4>
    {#if view.decisions.length}
      <ul class="decisions small">
        {#each view.decisions.slice(0, 20) as d, i (i)}
          <li><span class="faint">{when(d.at_ms)}</span> {d.text}</li>
        {/each}
      </ul>
    {:else}
      <p class="faint small">No decisions yet.</p>
    {/if}

    <details bind:open={showWorkers}>
      <summary class="small">Workers ({view.workers.length})</summary>
      {#if showWorkers}
        <ul class="small">
          {#each view.workers as w (w.id)}
            <li><b>{w.label}</b> <span class="dim">{workerBadge(w, Date.now())}</span></li>
          {/each}
        </ul>
      {/if}
    </details>
  {:else if !error}
    <p class="faint">Loading…</p>
  {/if}
  <DaemonSection />
</div>

<style>
  .mgr {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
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
  .badge {
    border: 1px solid var(--border);
    padding: 1px 6px;
    border-radius: 8px;
    font-size: 11px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
  }
  th,
  td {
    text-align: left;
    vertical-align: top;
    padding: 2px 4px;
    border-bottom: 1px solid var(--border);
  }
  tr.running td {
    background: var(--panel-2);
  }
  .decisions {
    margin: 0;
    padding-left: 16px;
  }
  .standup {
    white-space: pre-wrap;
    background: var(--panel-2);
    padding: 6px 8px;
    margin: 0;
  }
  .err {
    color: var(--red, #e66);
  }
  h4 {
    margin: 6px 0 2px;
  }
</style>
