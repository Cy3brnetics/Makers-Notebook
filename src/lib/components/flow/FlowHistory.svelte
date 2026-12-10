<script lang="ts">
  import type { RunSummary } from "../../flow/types";

  // Run history: every run of this flow (newest first). View loads a run's
  // record onto the canvas (badges, wire values); Replay runs it again from
  // its recorded effects, without side effects; Run again repeats it for real
  // with the same trigger payload.
  let {
    runs,
    offline,
    viewing,
    onview,
    onreplay,
    onrerun,
    onrefresh,
  }: {
    runs: RunSummary[];
    offline: boolean;
    viewing: string | null;
    onview: (runId: string) => void;
    onreplay: (runId: string) => void;
    onrerun: (runId: string) => void;
    onrefresh: () => void;
  } = $props();

  const when = (ms: number) => new Date(ms).toLocaleString();
  const dur = (r: RunSummary) => (r.finished_at_ms ? `${Math.max(0, Math.round((r.finished_at_ms - r.started_at_ms) / 100) / 10)} s` : "…");
  const kind = (s: string) => s.split(":")[0].split(" ")[0];
</script>

<div class="hist">
  <div class="top">
    <h4>Runs</h4>
    <button class="ghost" onclick={onrefresh} disabled={offline} title="Reload the run history">Refresh</button>
  </div>
  {#if offline}
    <p class="small dim">Run history needs the desktop app.</p>
  {:else if !runs.length}
    <p class="small dim">No runs yet. Runs are kept in .maker/flows/runs/.</p>
  {:else}
    <ul>
      {#each runs as r (r.run_id)}
        <li class={kind(r.status)} class:viewing={viewing === r.run_id}>
          <div class="line">
            <span class="st">{r.status}</span>
          </div>
          <div class="meta small faint">
            {when(r.started_at_ms)} · {dur(r)} · {r.trigger}{r.unattended ? " · unattended" : ""}{r.replay_of ? ` · replay of ${r.replay_of}` : ""}
            {#if r.usage.model_calls}· {r.usage.model_calls} calls, {r.usage.tokens} tok{r.usage.cost_usd > 0 ? `, $${r.usage.cost_usd.toFixed(2)}` : ""}{/if}
          </div>
          <div class="acts">
            <button class="ghost" onclick={() => onview(r.run_id)} title="Show this run on the canvas">View</button>
            <button class="ghost" onclick={() => onreplay(r.run_id)} title="Step through it again from its recorded results: no tools or models are called">Replay</button>
            <button class="ghost" onclick={() => onrerun(r.run_id)} title="Run it again for real with the same trigger payload">Run again</button>
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .hist {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  h4 {
    margin: 0;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--fg-dim);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  li {
    padding: 6px;
    border: 1px solid var(--border);
    border-left: 3px solid var(--fg-faint);
    border-radius: var(--radius);
  }
  li.done {
    border-left-color: var(--green);
  }
  li.failed,
  li.stopped {
    border-left-color: var(--red);
  }
  li.waiting,
  li.paused {
    border-left-color: var(--accent-2);
  }
  li.viewing {
    background: var(--cyan-dim);
  }
  .st {
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    gap: 2px;
    margin-top: 2px;
  }
  .acts button {
    min-height: 22px;
    padding: 0 6px;
    font-size: 11px;
  }
  .small {
    font-size: 11px;
  }
  .faint {
    color: var(--fg-faint);
  }
  .dim {
    color: var(--fg-dim);
  }
</style>
