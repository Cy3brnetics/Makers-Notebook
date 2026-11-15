<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../../api";
  import { onBattery, onBatteryDone, scopeApi, scpiApi, sohSeries, type BatSample, type BatteryJob } from "../../scpiapi";
  import { errorText, toast } from "../../state.svelte";
  import XYChart from "../XYChart.svelte";

  // Battery cycler: discharge (CC/CP/CR) and internal resistance with a load,
  // CC/CV charge with a supply. Every run is confirmed, has hard stops, and
  // switches the instrument off at the end.
  let { id, ch, kind }: { id: number; ch: number; kind: "load" | "psu" } = $props();
  let cell = $state("cell-1");
  let mode = $state<"cc" | "cp" | "cr">("cc");
  let setpoint = $state("1.0");
  let cutoff = $state("3.0");
  let maxCurrent = $state("3");
  let maxHours = $state("6");
  let cv = $state("4.2");
  let cc = $state("1.0");
  let term = $state("0.1");
  let i1 = $state("0.2");
  let i2 = $state("1.0");
  let running = $state<"discharge" | "charge" | "resistance" | null>(null);
  let samples = $state<BatSample[]>([]);
  let result = $state<string | null>(null);
  let soh = $state<[number, number][]>([]);
  let version = $state(0);

  const n = (s: string) => {
    const v = Number(s);
    return Number.isFinite(v) ? v : NaN;
  };
  const last = $derived(samples.at(-1) ?? null);
  const unit = $derived(mode === "cc" ? "A" : mode === "cp" ? "W" : "Ω");

  async function loadSoh(): Promise<void> {
    try {
      const f = await api.readFile("logs/battery-cells.csv");
      soh = sohSeries(f.text ?? "", cell.trim());
    } catch {
      soh = [];
    }
  }

  onMount(() => {
    void loadSoh();
    const u1 = onBattery((i, s) => {
      if (i !== id) return;
      samples.push(s);
      if (samples.length > 20000) samples.splice(0, samples.length - 20000);
      version++;
    });
    const u2 = onBatteryDone((i, r, error, log) => {
      if (i !== id) return;
      const what = running;
      running = null;
      if (error) {
        result = `${what} ended: ${error} (instrument switched off). Log: ${log}`;
        toast(result, "error", 8000);
        return;
      }
      if (r && "ohms" in r) result = `Internal resistance ${(Number(r.ohms) * 1000).toFixed(1)} mΩ`;
      else if (r) result = `${what}: ${Number(r.mah).toFixed(1)} mAh, ${Number(r.wh).toFixed(3)} Wh in ${Math.round(Number(r.seconds))} s (${r.reason}). Log: ${log}`;
      toast(result ?? "done", "ok", 8000);
      void loadSoh();
    });
    return () => {
      u1.then((f) => f());
      u2.then((f) => f());
    };
  });

  async function start(job: BatteryJob, msg: string): Promise<void> {
    if (!confirm(msg)) return;
    try {
      samples = [];
      result = null;
      version++;
      await scopeApi.battery(id, job, cell, true);
      running = job.kind;
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }

  function discharge(): void {
    const job: BatteryJob = { kind: "discharge", channel: ch, mode, setpoint: n(setpoint), cutoff_v: n(cutoff), max_s: Math.round(n(maxHours) * 3600), sample_ms: 1000, max_current: n(maxCurrent) };
    void start(job, `Discharge "${cell}" at ${setpoint} ${unit} until ${cutoff} V (at most ${maxHours} h, current limit ${maxCurrent} A)?\n\nThe load input is switched on now and off when the test ends or is stopped.`);
  }

  function resistance(): void {
    const job: BatteryJob = { kind: "resistance", channel: ch, i1: n(i1), i2: n(i2), settle_ms: 2000, max_current: n(maxCurrent) };
    void start(job, `Measure the internal resistance of "${cell}" with steps of ${i1} A and ${i2} A (2 s each)?`);
  }

  function charge(): void {
    const job: BatteryJob = { kind: "charge", channel: ch, cv_volts: n(cv), cc_amps: n(cc), term_amps: n(term), max_s: Math.round(n(maxHours) * 3600), sample_ms: 1000 };
    void start(job, `Charge "${cell}" CC/CV: ${cc} A to ${cv} V, stop below ${term} A or after ${maxHours} h?\n\nOnly for a single lithium cell. Stay near it; the supply output is switched off when charging ends or is stopped.`);
  }

  const stop = () => scpiApi.sweepStop(id);
  const vSeries = $derived([
    { name: "voltage", color: "#f59e0b", unit: "V", points: samples.map((s) => [s.s / 60, s.volts] as [number, number]) },
    { name: "capacity", color: "#22d3ee", unit: "mAh", right: true, points: samples.map((s) => [s.s / 60, s.mah] as [number, number]) },
  ]);
</script>

<section class="card" data-card="battery">
  <h4>Battery <span class="faint small">{kind === "load" ? "discharge test and internal resistance" : "CC/CV charge (single lithium cell)"}</span></h4>
  <div class="row">
    <label class="small">cell <input class="mid" bind:value={cell} onchange={loadSoh} aria-label="Cell label" /></label>
    <label class="small">max hours <input class="num" bind:value={maxHours} /></label>
    {#if kind === "load"}<label class="small">current limit A <input class="num" bind:value={maxCurrent} /></label>{/if}
  </div>
  {#if kind === "load"}
    <div class="row">
      <select bind:value={mode} aria-label="Discharge mode"><option value="cc">constant current</option><option value="cp">constant power</option><option value="cr">constant resistance</option></select>
      <label class="small">{unit} <input class="num" bind:value={setpoint} aria-label="Setpoint" /></label>
      <label class="small">cutoff V <input class="num" bind:value={cutoff} aria-label="Cutoff" /></label>
      {#if running === "discharge"}<button class="danger" onclick={stop}>Stop</button>{:else}<button class="primary" onclick={discharge} disabled={!!running}>Start discharge…</button>{/if}
    </div>
    <div class="row">
      <label class="small">I1 A <input class="num" bind:value={i1} /></label>
      <label class="small">I2 A <input class="num" bind:value={i2} /></label>
      <button onclick={resistance} disabled={!!running}>Measure R<sub>dc</sub>…</button>
    </div>
  {:else}
    <div class="row">
      <label class="small">CV V <select bind:value={cv}><option value="4.2">4.20 (Li-ion / LiPo)</option><option value="4.35">4.35 (LiHV)</option><option value="3.65">3.65 (LiFePO4)</option></select></label>
      <label class="small">CC A <input class="num" bind:value={cc} /></label>
      <label class="small">stop below A <input class="num" bind:value={term} /></label>
      {#if running === "charge"}<button class="danger" onclick={stop}>Stop</button>{:else}<button class="primary" onclick={charge} disabled={!!running}>Start charge…</button>{/if}
    </div>
  {/if}
  {#if last}<p class="small mono">{last.volts.toFixed(3)} V · {last.amps.toFixed(3)} A · {last.mah.toFixed(1)} mAh · {last.wh.toFixed(3)} Wh · {Math.round(last.s)} s</p>{/if}
  {#if samples.length}<XYChart series={vSeries} xLabel="min" height={170} {version} />{/if}
  {#if result}<p class="small">{result}</p>{/if}
  {#if soh.length}
    <p class="small faint">Capacity of "{cell}" over its completed discharge tests (state of health): first {soh[0][1].toFixed(0)} mAh, latest {soh.at(-1)?.[1].toFixed(0)} mAh ({((100 * (soh.at(-1)?.[1] ?? 0)) / soh[0][1]).toFixed(1)} %).</p>
    <XYChart series={[{ name: "capacity per test", color: "#a3e635", unit: "mAh", points: soh }]} xLabel="test #" height={120} version={soh.length} />
  {/if}
</section>

<style>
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
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .num {
    width: 64px;
  }
  .mid {
    width: 100px;
  }
  .small {
    font-size: 11px;
  }
</style>
