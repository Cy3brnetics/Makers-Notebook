<script lang="ts">
  import { scopeApi, type Wave } from "../../scpiapi";
  import { fmt } from "../../calc";
  import { fmtTime } from "../../logicapi";
  import { errorText, toast } from "../../state.svelte";
  import XYChart from "../XYChart.svelte";

  // Oscilloscope: read the on-screen trace of a channel, chart it, save CSV.
  let { id, ch }: { id: number; ch: number } = $props();
  let wave = $state<Wave | null>(null);
  let busy = $state(false);
  let version = $state(0);

  async function capture(save: boolean): Promise<void> {
    busy = true;
    try {
      const out = save ? `captures/scope-ch${ch}-${new Date().toISOString().replace(/[-:]/g, "").slice(0, 15)}.csv` : null;
      wave = await scopeApi.wave(id, ch, out);
      version++;
      if (out) toast(`Saved ${out}`, "ok");
    } catch (e) {
      toast(errorText(e), "error", 7000);
    } finally {
      busy = false;
    }
  }
</script>

<section class="card" data-card="scope">
  <h4>Waveform <span class="faint small">channel {ch}</span></h4>
  <div class="row">
    <button class="primary" onclick={() => capture(false)} disabled={busy}>{busy ? "Reading…" : "Capture"}</button>
    <button onclick={() => capture(true)} disabled={busy}>Capture &amp; save CSV</button>
    {#if wave}
      <span class="small mono">{wave.points} pts · {fmtTime(wave.dt)}/pt · min {fmt(wave.min, "V")} · max {fmt(wave.max, "V")} · p-p {fmt(wave.max - wave.min, "V")} · mean {fmt(wave.mean, "V")}</span>
    {/if}
  </div>
  {#if wave}<XYChart series={[{ name: `CH${wave.channel}`, color: "#facc15", unit: "V", points: wave.trace }]} xLabel="s" height={200} {version} />{/if}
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
  .small {
    font-size: 11px;
  }
</style>
