<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { app, errorText, openFile, toast } from "../../state.svelte";
  import XYChart from "../XYChart.svelte";

  // TinyML: record labelled samples from the serial plotter stream, look at
  // and relabel them, train a small classifier, export a C header.
  interface Sample { label: string; file: string; rows: number }
  interface Report { train_acc: number; test_acc: number; test_acc_int8: number; confusion: number[][]; train_n: number; test_n: number }

  let datasets = $state<string[]>([]);
  let name = $state("gestures");
  let meta = $state<{ channels: string[]; rate: number } | null>(null);
  let samples = $state<Sample[]>([]);
  let label = $state("idle");
  let seconds = $state(2);
  let recording = $state(false);
  let busy = $state(false);
  let picked = $state<string | null>(null);
  let rows = $state<number[][]>([]);
  let bands = $state("2, 5, 10");
  let hidden = $state(16);
  let epochs = $state(200);
  let result = $state<{ report: Report; labels: string[]; features: number; weights_bytes: number } | null>(null);
  let importPath = $state("");
  let ver = $state(0);

  async function guard(f: () => Promise<unknown>): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 7000);
    } finally {
      busy = false;
    }
  }

  async function refresh(): Promise<void> {
    datasets = await invoke<string[]>("ml_datasets").catch(() => []);
    const d = await invoke<{ meta: typeof meta; samples: Sample[] }>("ml_dataset", { name }).catch(() => ({ meta: null, samples: [] }));
    meta = d.meta;
    samples = d.samples;
  }

  onMount(() => {
    void refresh();
    const u = listen<{ dataset: string; result: { file: string; rows: number } | null; error: string | null }>("ml://captured", (e) => {
      recording = false;
      if (e.payload.error) toast(e.payload.error, "error", 7000);
      else toast(`Saved ${e.payload.result?.file} (${e.payload.result?.rows} rows)`, "ok");
      void refresh();
    });
    return () => void u.then((f) => f());
  });

  const record = () =>
    guard(async () => {
      await invoke("ml_record", { name, label, seconds });
      recording = true;
    });

  const show = (file: string) => guard(async () => ((picked = file), (rows = await invoke<number[][]>("ml_sample", { name, file })), ver++));
  const relabel = (file: string) =>
    guard(async () => {
      const l = prompt("New label:", file.split("/")[0]);
      if (!l?.trim()) return;
      await invoke("ml_relabel", { name, file, label: l.trim() });
      await refresh();
    });
  const remove = (file: string) => guard(async () => (confirm(`Delete ${file}?`) && (await invoke("ml_delete", { name, file })), await refresh()));
  const importCsv = () => guard(async () => ((await invoke("ml_import", { name, label, path: importPath.trim(), rate: 50 })), await refresh()));
  const trainNow = () =>
    guard(async () => {
      result = await invoke("ml_train", { name, bands: bands.split(/[\s,]+/).map(Number).filter((b) => b > 0), hidden, epochs });
    });
  const exportC = () => guard(async () => { const p = await invoke<string>("ml_export", { name, out: null }); toast(`Wrote ${p}`, "ok"); openFile(p); });

  const counts = $derived(Object.entries(samples.reduce<Record<string, number>>((m, s) => ((m[s.label] = (m[s.label] ?? 0) + 1), m), {})));
  const colors = ["#f59e0b", "#22d3ee", "#a3e635", "#f472b6", "#c084fc", "#60a5fa"];
  const series = $derived((meta?.channels ?? []).map((c, i) => ({ name: c, color: colors[i % colors.length], points: rows.map((r, k) => [k / (meta?.rate || 1), r[i]] as [number, number]) })));
  const pct = (v: number) => `${(v * 100).toFixed(1)} %`;
</script>

<div class="ml">
  <div class="row">
    <label class="small">dataset <input class="mid mono" list="ml-ds" bind:value={name} onchange={refresh} aria-label="Dataset" /></label>
    <datalist id="ml-ds">{#each datasets as d (d)}<option value={d}></option>{/each}</datalist>
    {#if meta}<span class="small faint">{meta.channels.join(", ")} · {meta.rate} Hz · {samples.length} samples</span>{/if}
  </div>

  <section class="card">
    <h4>Record from the serial monitor</h4>
    <div class="row">
      <label class="small">label <input class="mid mono" bind:value={label} aria-label="Label" /></label>
      <label class="small">seconds <input class="tiny" type="number" step="0.5" bind:value={seconds} /></label>
      <button class="primary" onclick={record} disabled={busy || recording}>{recording ? "Recording…" : "Record sample"}</button>
      {#if !app.serialConnected}<span class="small faint">Connect the serial monitor; the board should print numbers (e.g. <span class="mono">ax:0.1,ay:0.9</span>).</span>{/if}
    </div>
    <div class="row">
      <input class="grow mono" placeholder="data/wave.csv (header row = channels)" bind:value={importPath} aria-label="CSV to import" />
      <button onclick={importCsv} disabled={busy || !importPath.trim()}>Import CSV as "{label}"</button>
    </div>
  </section>

  {#if samples.length}
    <div class="row small">{#each counts as [l, n] (l)}<span class="chip">{l}: {n}</span>{/each}</div>
    <div class="grid2">
      <div class="list">
        {#each samples as s (s.file)}
          <div class="srow" class:sel={picked === s.file}>
            <button class="ghost tiny" onclick={() => show(s.file)}>{s.file}</button>
            <span class="faint small">{s.rows}</span>
            <span class="spacer"></span>
            <button class="ghost tiny" onclick={() => relabel(s.file)}>label</button>
            <button class="ghost tiny" onclick={() => remove(s.file)} aria-label="Delete sample">✕</button>
          </div>
        {/each}
      </div>
      <div>{#if rows.length}<XYChart {series} xLabel="s" height={180} version={ver} />{/if}</div>
    </div>

    <section class="card">
      <h4>Train</h4>
      <div class="row">
        <label class="small">band Hz <input class="mid mono" bind:value={bands} aria-label="Bands" /></label>
        <label class="small">hidden <input class="tiny" type="number" bind:value={hidden} /></label>
        <label class="small">epochs <input class="tiny" type="number" bind:value={epochs} /></label>
        <button class="primary" onclick={trainNow} disabled={busy || counts.length < 2}>{busy ? "Training…" : "Train"}</button>
        {#if result}<button onclick={exportC} disabled={busy}>Export C header</button>{/if}
      </div>
      {#if result}
        <p class="small mono" data-acc={result.report.test_acc}>test {pct(result.report.test_acc)} (INT8 {pct(result.report.test_acc_int8)}) · train {pct(result.report.train_acc)} · {result.report.train_n}/{result.report.test_n} samples · {result.features} features · {result.weights_bytes} weight bytes</p>
        <table class="small mono conf">
          <thead><tr><th>true ↓ / predicted →</th>{#each result.labels as l (l)}<th>{l}</th>{/each}</tr></thead>
          <tbody>{#each result.report.confusion as r, i (i)}<tr><th>{result.labels[i]}</th>{#each r as n, j (j)}<td class:ok={i === j && n > 0} class:bad={i !== j && n > 0}>{n}</td>{/each}</tr>{/each}</tbody>
        </table>
      {/if}
    </section>
  {:else}
    <p class="small faint">No samples yet. Record a few seconds per gesture or state (at least 5 per label), or import CSV files.</p>
  {/if}
</div>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .grow {
    flex: 1;
    min-width: 180px;
  }
  .mid {
    width: 130px;
  }
  .tiny {
    width: 60px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px 10px;
    margin: 8px 0;
    background: var(--panel-2);
  }
  h4 {
    margin: 0 0 4px;
    font-size: 12px;
  }
  .chip {
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 0 8px;
  }
  .grid2 {
    display: grid;
    grid-template-columns: minmax(200px, 280px) 1fr;
    gap: 8px;
  }
  .list {
    max-height: 220px;
    overflow: auto;
  }
  .srow {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .srow.sel {
    background: var(--cyan-dim);
  }
  button.tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  .conf {
    border-collapse: collapse;
  }
  .conf td,
  .conf th {
    border: 1px solid var(--border);
    padding: 1px 8px;
    text-align: center;
  }
  .conf td.ok {
    color: var(--green);
  }
  .conf td.bad {
    color: var(--red);
  }
</style>
