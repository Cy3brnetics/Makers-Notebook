<script lang="ts">
  import { onDestroy } from "svelte";
  import { capProblem, emptyRun, evalApi, FAMILIES, fold, matrixRows, type EvalInfo, type RunView } from "../../eval/eval";
  import { errorText } from "../../state.svelte";

  // Blade eval: the same golden tasks on every model, graded by fixed checks.
  let info = $state<EvalInfo | null>(null);
  let problem = $state<string | null>(null);
  let picked = $state<Record<string, boolean>>({});
  let fams = $state<Record<string, boolean>>(Object.fromEntries(FAMILIES.map((f) => [f, true])));
  let cap = $state(1.5);
  let run = $state<RunView | null>(null);
  let running = $state(false);

  async function load(): Promise<void> {
    try {
      info = await evalApi.info();
      running = info.running;
      cap = info.default_cap_usd;
      for (const s of info.slots) if (picked[s.model_ref] === undefined) picked[s.model_ref] = s.installed && !s.paid && s.tier !== "9b";
    } catch (e) {
      problem = errorText(e);
    }
  }

  const unlisten = evalApi.onProgress((p) => {
    run = fold(run ?? emptyRun(), p);
    if (run.finished) {
      running = false;
      void load();
    }
  });
  onDestroy(() => void unlisten.then((u) => u()));

  $effect(() => {
    void load();
  });

  const models = $derived(Object.keys(picked).filter((k) => picked[k]));
  const families = $derived(FAMILIES.filter((f) => fams[f]));
  const paid = $derived(!!info?.slots.some((s) => s.paid && picked[s.model_ref]));
  const capErr = $derived(capProblem(cap, info?.spent_usd ?? 0, paid));
  const taskCount = $derived(info ? info.tasks.filter((t) => fams[t.family]).length : 0);
  const rows = $derived(info?.matrix ? matrixRows(info.matrix) : []);

  async function start(): Promise<void> {
    problem = null;
    run = emptyRun();
    try {
      await evalApi.run(models, families, cap);
      running = true;
    } catch (e) {
      problem = errorText(e);
      run = null;
    }
  }
</script>

<section class="eval">
  <p class="faint">Each task has one prompt for every model and a fixed check. Local models run on this machine. Haiku costs money and stops at the cap.</p>
  {#if problem}<div class="notice err">{problem}</div>{/if}
  {#if info}
    <h4>Models</h4>
    <div class="grid">
      {#each info.slots as s (s.model_ref)}
        <label class:off={!s.installed}>
          <input type="checkbox" bind:checked={picked[s.model_ref]} disabled={running || (!s.installed && s.tier !== "6b")} />
          {s.label} <span class="faint">{s.tier}{s.paid ? ", paid" : ""}{s.installed ? "" : ", not installed"}</span>
        </label>
      {/each}
    </div>
    <h4>Task families</h4>
    <div class="row">
      {#each FAMILIES as f (f)}
        <label><input type="checkbox" bind:checked={fams[f]} disabled={running} /> {f}</label>
      {/each}
      <span class="faint">{taskCount} tasks</span>
    </div>
    <div class="row">
      <label>Cap $ <input type="number" min="0" max="20" step="0.05" bind:value={cap} disabled={running} style:width="6em" /></label>
      <span>Spent so far: ${info.spent_usd.toFixed(4)}</span>
      <span class="spacer"></span>
      {#if running}
        <button onclick={() => void evalApi.cancel()}>Stop</button>
      {:else}
        <button class="primary" onclick={start} disabled={!models.length || !families.length || !!capErr}>Run</button>
      {/if}
    </div>
    {#if capErr}<p class="notice err">{capErr}</p>{/if}

    {#if run}
      <h4>Progress</h4>
      <p>
        {run.done}/{run.total} done, {run.pass}/{run.graded} passed{run.current ? `, running ${run.current}` : ""}. Cost so far ${run.spent.toFixed(4)}.
      </p>
      {#if run.error}<div class="notice err">{run.error}</div>{/if}
      <pre class="log">{run.lines.join("\n")}</pre>
    {/if}

    <h4>Results {info.matrix_date ? `(${info.matrix_date})` : ""}</h4>
    {#if rows.length}
      <div class="table-wrap">
        <table>
          <thead><tr>{#each rows[0] as h, i (i)}<th>{h}</th>{/each}</tr></thead>
          <tbody>
            {#each rows.slice(1) as r, j (j)}
              <tr>{#each r as c, i (i)}<td>{c}</td>{/each}</tr>
            {/each}
          </tbody>
        </table>
      </div>
      <details><summary>Failure reasons</summary><pre class="log">{info.matrix?.split("## Failures and skips")[1]?.trim() ?? ""}</pre></details>
    {:else}
      <p class="faint">No results yet.</p>
    {/if}
  {:else if !problem}
    <p class="faint">Loading…</p>
  {/if}
</section>

<style>
  .eval {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: 4px;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    align-items: center;
  }
  .spacer {
    flex: 1;
  }
  .off {
    opacity: 0.6;
  }
  .log {
    max-height: 240px;
    overflow: auto;
    font-size: 0.85em;
    white-space: pre-wrap;
  }
  .table-wrap {
    overflow-x: auto;
  }
  table {
    border-collapse: collapse;
    font-size: 0.85em;
  }
  th,
  td {
    border: 1px solid var(--border, #444);
    padding: 2px 6px;
    text-align: left;
  }
</style>
