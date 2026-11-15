<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { api } from "../../api";
  import { fmt } from "../../calc";
  import { errorText, toast } from "../../state.svelte";
  import XYChart from "../XYChart.svelte";

  // Audio & I/Q inspector: spectrogram and playback for audio files with
  // DTMF / CTCSS / CW / APRS decoders; spectrum, occupied bandwidth and a
  // constellation for baseband I/Q recordings.
  interface Sg { pixels: number[]; columns: number; bins: number; seconds_per_column: number; hz_per_bin: number; db_min: number; db_max: number }
  interface AudioView { kind: "audio"; rate: number; channels: number; seconds: number; spectrogram: Sg; spectrum: [number, number][] }
  interface IqView { kind: "iq"; rate: number; center_hz: number; datatype: string; iq: { spectrum: [number, number][]; obw_hz: number; obw_low: number; obw_high: number; constellation: [number, number][]; seconds: number } }

  let path = $state("");
  let asIq = $state(false);
  let rate = $state("2048000");
  let center = $state("0");
  let busy = $state(false);
  let view = $state<AudioView | IqView | null>(null);
  let audioUrl = $state<string | null>(null);
  let results = $state<{ name: string; text: string }[]>([]);
  let sgCanvas: HTMLCanvasElement | undefined = $state();
  let conCanvas: HTMLCanvasElement | undefined = $state();
  let ver = $state(0);

  const needsRate = $derived(/\.(cu8|ci8|cs16|ci16|cf32|iq)$/i.test(path.trim()));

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

  onMount(() => () => {
    if (audioUrl) URL.revokeObjectURL(audioUrl);
  });

  // Inferno-like palette.
  function color(v: number): [number, number, number] {
    const t = v / 255;
    return [Math.min(255, 40 + 600 * t * t), Math.max(0, Math.min(255, 400 * (t - 0.3))), Math.max(0, Math.min(255, 255 * Math.sin(Math.PI * t) * (1 - t) * 1.5 + (t > 0.85 ? 400 * (t - 0.85) : 0)))];
  }

  function drawSg(): void {
    if (!sgCanvas || view?.kind !== "audio") return;
    const sg = view.spectrogram;
    sgCanvas.width = sg.columns;
    sgCanvas.height = sg.bins;
    const ctx = sgCanvas.getContext("2d");
    if (!ctx) return;
    const img = ctx.createImageData(sg.columns, sg.bins);
    for (let c = 0; c < sg.columns; c++) {
      for (let b = 0; b < sg.bins; b++) {
        const [r, g, bl] = color(sg.pixels[c * sg.bins + b]);
        const o = ((sg.bins - 1 - b) * sg.columns + c) * 4;
        img.data[o] = r;
        img.data[o + 1] = g;
        img.data[o + 2] = bl;
        img.data[o + 3] = 255;
      }
    }
    ctx.putImageData(img, 0, 0);
  }

  function drawCon(): void {
    if (!conCanvas || view?.kind !== "iq") return;
    const size = conCanvas.clientWidth;
    const dpr = window.devicePixelRatio || 1;
    conCanvas.width = conCanvas.height = size * dpr;
    conCanvas.style.height = `${size}px`;
    const ctx = conCanvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = "#0a0a0c";
    ctx.fillRect(0, 0, size, size);
    const pts = view.iq.constellation;
    const m = Math.max(1e-6, ...pts.map(([i, q]) => Math.max(Math.abs(i), Math.abs(q)))) * 1.1;
    ctx.strokeStyle = "#27272a";
    ctx.beginPath();
    ctx.moveTo(size / 2, 0);
    ctx.lineTo(size / 2, size);
    ctx.moveTo(0, size / 2);
    ctx.lineTo(size, size / 2);
    ctx.stroke();
    ctx.fillStyle = "rgba(34, 211, 238, 0.5)";
    for (const [i, q] of pts) ctx.fillRect(size / 2 + (i / m) * (size / 2) - 1, size / 2 - (q / m) * (size / 2) - 1, 2, 2);
  }

  const open = () =>
    guard(async () => {
      results = [];
      const v = await invoke<AudioView | IqView>("signal_open", { path: path.trim(), asIq, rate: needsRate ? Number(rate) : null, centerHz: Number(center) || 0, datatype: null });
      view = v;
      if (audioUrl) URL.revokeObjectURL(audioUrl);
      audioUrl = null;
      if (v.kind === "audio") {
        const bytes = await api.readBytes(path.trim());
        const ext = path.trim().split(".").pop()?.toLowerCase() ?? "";
        const mime: Record<string, string> = { wav: "audio/wav", flac: "audio/flac", ogg: "audio/ogg", mp3: "audio/mpeg" };
        audioUrl = URL.createObjectURL(new Blob([bytes], { type: mime[ext] ?? "application/octet-stream" }));
      }
      ver++;
      requestAnimationFrame(() => (drawSg(), drawCon()));
    });

  const demo = () =>
    guard(async () => {
      path = await invoke<string>("signal_demo");
      asIq = false;
      busy = false;
      await open();
    });

  const decode = (name: string) =>
    guard(async () => {
      const r = await invoke<unknown>("signal_decode", { decoder: name });
      let text: string;
      if (name === "dtmf") text = (r as { digit: string }[]).map((d) => d.digit).join("") || "no DTMF digits";
      else if (name === "ctcss") text = r ? `${(r as { tone: number; confidence: number }).tone} Hz (${Math.round((r as { confidence: number }).confidence * 100)} %)` : "no CTCSS tone";
      else if (name === "cw") text = r ? `${(r as { text: string }).text}  · ${(r as { wpm: number }).wpm} wpm at ${(r as { tone_hz: number }).tone_hz} Hz` : "no CW found";
      else text = (r as { text: string; start_s: number }[]).map((p) => `${p.start_s.toFixed(2)} s  ${p.text}`).join("\n") || "no APRS packets";
      results = [{ name, text }, ...results.filter((x) => x.name !== name)];
    });

  const specSeries = $derived(view?.kind === "audio" ? [{ name: "spectrum", color: "#22d3ee", unit: "dB", points: view.spectrum.filter((_, i) => i % 2 === 0).map(([f, d]) => [f, d] as [number, number]) }] : view?.kind === "iq" ? [{ name: "spectrum", color: "#facc15", unit: "dB", points: view.iq.spectrum.map(([f, d]) => [f / 1e6, d] as [number, number]) }] : []);
</script>

<div class="sig">
  <div class="row">
    <input class="grow mono" placeholder="recording.wav · .flac · .ogg · .mp3 · .sigmf-meta · .cu8/.cs16/.cf32" bind:value={path} aria-label="Recording path" />
    <label class="small"><input type="checkbox" bind:checked={asIq} /> stereo WAV is I/Q</label>
    {#if needsRate || asIq}
      {#if needsRate}<label class="small">rate <input class="num" bind:value={rate} /></label>{/if}
      <label class="small">centre Hz <input class="num" bind:value={center} /></label>
    {/if}
    <button class="primary" onclick={open} disabled={busy || !path.trim()}>Open</button>
    <button class="ghost" onclick={demo} disabled={busy} title="Writes signals/demo-signals.wav with DTMF, CW and an APRS packet">Demo recording</button>
  </div>

  {#if view?.kind === "audio"}
    <p class="small faint">{view.channels} ch · {view.rate} Hz · {view.seconds.toFixed(2)} s · spectrogram 0–{fmt(view.spectrogram.hz_per_bin * view.spectrogram.bins, "Hz", 3)}, {view.spectrogram.db_min.toFixed(0)} to {view.spectrogram.db_max.toFixed(0)} dB</p>
    <canvas bind:this={sgCanvas} class="sg"></canvas>
    {#if audioUrl}<audio controls loop src={audioUrl} class="player"></audio>{/if}
    <XYChart series={specSeries} xLabel="Hz" height={120} version={ver} />
    <div class="row">
      <span class="small">Decode:</span>
      <button onclick={() => decode("dtmf")} disabled={busy}>DTMF</button>
      <button onclick={() => decode("ctcss")} disabled={busy}>CTCSS</button>
      <button onclick={() => decode("cw")} disabled={busy}>CW</button>
      <button onclick={() => decode("aprs")} disabled={busy}>APRS (AFSK 1200)</button>
    </div>
    {#each results as r (r.name)}
      <div class="result" data-decoder={r.name}><b class="small">{r.name.toUpperCase()}</b><pre class="mono">{r.text}</pre></div>
    {/each}
  {:else if view?.kind === "iq"}
    <p class="small faint">I/Q {view.datatype} · {fmt(view.rate, "S/s", 4)} · centre {fmt(view.center_hz, "Hz", 7)} · {view.iq.seconds.toFixed(3)} s</p>
    <p class="small obw">99 % occupied bandwidth {fmt(view.iq.obw_hz, "Hz", 4)} ({fmt(view.iq.obw_low, "Hz", 7)} – {fmt(view.iq.obw_high, "Hz", 7)})</p>
    <XYChart series={specSeries} xLabel="MHz" height={160} version={ver} />
    <div class="con"><canvas bind:this={conCanvas}></canvas><span class="small faint">constellation (I → right, Q ↑), 4000 samples</span></div>
  {:else}
    <p class="small faint">Open an audio recording (a radio's speaker output, a scanner recording) or an SDR I/Q capture from the project, or make the demo recording to try the decoders.</p>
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
    min-width: 220px;
  }
  .num {
    width: 90px;
  }
  .small {
    font-size: 11px;
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .sg {
    width: 100%;
    height: 220px;
    image-rendering: pixelated;
    border: 1px solid var(--border);
    display: block;
  }
  .player {
    width: 100%;
    margin: 4px 0;
  }
  .result pre {
    margin: 2px 0 6px;
    font-size: 12px;
    white-space: pre-wrap;
    color: var(--cyan);
  }
  .obw {
    color: var(--green);
  }
  .con {
    width: 260px;
  }
  .con canvas {
    width: 100%;
    border: 1px solid var(--border);
    display: block;
  }
</style>
