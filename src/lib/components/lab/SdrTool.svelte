<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { errorText, toast } from "../../state.svelte";
  import { lut } from "../../thermal";

  // SDR lab: rtl_tcp receiver (waterfall, spectrum, click to tune, audio,
  // I/Q recording), ADS-B from a dump1090/readsb SBS feed, and rtl_433.
  type Mode = "nfm" | "wfm" | "am" | "usb" | "lsb";
  interface Plane { hex: string; callsign: string; altitude: number | null; speed: number | null; track: number | null; lat: number | null; lon: number | null; vrate: number | null; squawk: string; seen: number; messages: number }

  let tab = $state<"rx" | "adsb" | "433">("rx");
  let addr = $state("127.0.0.1:1234");
  let freqMHz = $state("145.800");
  let rate = $state(1_024_000);
  let gain = $state("auto");
  let mode = $state<Mode>("nfm");
  let offset = $state(0);
  let running = $state(false);
  let audioOn = $state(false);
  let volume = $state(0.6);
  let squelch = $state<number | null>(null);
  let recPath = $state<string | null>(null);
  let center = $state(0);
  let spec = $state<number[]>([]);
  let water: HTMLCanvasElement | undefined = $state();
  let specCanvas: HTMLCanvasElement | undefined = $state();
  let floor = $state(-70);
  let ceil = $state(-10);
  let actx: AudioContext | null = null;
  let gainNode: GainNode | null = null;
  let playAt = 0;
  let adsbAddr = $state("127.0.0.1:30003");
  let planes = $state<Plane[]>([]);
  let adsbOn = $state(false);
  let r433On = $state(false);
  let r433Freq = $state("433.92M");
  let events = $state<Record<string, unknown>[]>([]);
  const L = lut("inferno");

  const BANDS: [number, number, string][] = [
    [88e6, 108e6, "FM broadcast"], [108e6, 137e6, "Airband"], [144e6, 148e6, "2 m"], [156e6, 162.025e6, "Marine"], [162.4e6, 162.55e6, "NOAA WX"],
    [137e6, 138e6, "Weather sats"], [420e6, 450e6, "70 cm"], [433.05e6, 434.79e6, "ISM 433"], [446e6, 446.2e6, "PMR446"], [863e6, 870e6, "ISM 868"], [902e6, 928e6, "ISM 915"], [1089e6, 1091e6, "ADS-B"],
  ];

  async function guard(f: () => Promise<unknown>): Promise<void> {
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }

  onMount(() => {
    const us = [
      listen<{ center: number; rate: number; db: number[] }>("sdr://spectrum", (e) => {
        center = e.payload.center;
        spec = e.payload.db;
        drawSpec();
        drawWater();
      }),
      listen<number[]>("sdr://audio", (e) => play(e.payload)),
      listen<{ path: string }>("sdr://recorded", (e) => toast(`Recorded ${e.payload.path}`, "ok")),
      listen<{ error: string | null }>("sdr://closed", (e) => {
        running = false;
        if (e.payload.error) toast(e.payload.error, "error");
      }),
      listen<Plane[]>("adsb://planes", (e) => (planes = e.payload)),
      listen("adsb://closed", () => (adsbOn = false)),
      listen<Record<string, unknown>>("r433://event", (e) => {
        events.unshift(e.payload);
        if (events.length > 200) events.length = 200;
      }),
      listen("r433://closed", () => (r433On = false)),
    ];
    return () => {
      us.forEach((u) => u.then((f) => f()));
      void invoke("sdr_stop");
      void invoke("adsb_stop");
      void invoke("r433_stop");
      void actx?.close();
    };
  });

  function play(pcm: number[]): void {
    if (!actx || !gainNode) return;
    const b = actx.createBuffer(1, pcm.length, 48000);
    b.copyToChannel(Float32Array.from(pcm), 0);
    const src = actx.createBufferSource();
    src.buffer = b;
    src.connect(gainNode);
    const now = actx.currentTime;
    if (playAt < now || playAt > now + 0.5) playAt = now + 0.08;
    src.start(playAt);
    playAt += b.duration;
  }

  const hz = () => Math.round(Number(freqMHz) * 1e6);
  const g = () => (gain === "auto" ? null : Math.round(Number(gain) * 10));

  const start = () =>
    guard(async () => {
      const r = await invoke<{ tuner: number; gains: number }>("sdr_start", { addr: addr.trim(), freq: hz(), rate, gain: g(), mode, offset });
      running = true;
      toast(`rtl_tcp connected (tuner type ${r.tuner}, ${r.gains} gain steps)`, "ok");
    });
  const stop = () => guard(async () => ((await invoke("sdr_stop")), (running = false), (audioOn = false)));
  const tune = (o: Record<string, unknown>) => running && guard(() => invoke("sdr_tune", { freq: null, offset: null, mode: null, gain: null, squelch: null, audio: null, ...o }));

  async function toggleAudio(): Promise<void> {
    audioOn = !audioOn;
    if (audioOn && !actx) {
      actx = new AudioContext({ sampleRate: 48000 });
      gainNode = actx.createGain();
      gainNode.gain.value = volume;
      gainNode.connect(actx.destination);
    }
    await tune({ audio: audioOn });
  }
  $effect(() => {
    if (gainNode) gainNode.gain.value = volume;
  });

  const record = () =>
    guard(async () => {
      if (recPath) {
        await invoke("sdr_record", { on: false, freq: center });
        recPath = null;
      } else recPath = await invoke<string | null>("sdr_record", { on: true, freq: center });
    });

  function drawSpec(): void {
    if (!specCanvas || !spec.length) return;
    const w = specCanvas.clientWidth, h = 120;
    specCanvas.width = w;
    specCanvas.height = h;
    const ctx = specCanvas.getContext("2d")!;
    ctx.fillStyle = "#0a0a0c";
    ctx.fillRect(0, 0, w, h);
    // Band plan overlay.
    const f0 = center - rate / 2;
    ctx.font = "10px Inter, sans-serif";
    for (const [a, b, name] of BANDS) {
      const x0 = ((a - f0) / rate) * w, x1 = ((b - f0) / rate) * w;
      if (x1 < 0 || x0 > w) continue;
      ctx.fillStyle = "#3b82f620";
      ctx.fillRect(Math.max(0, x0), 0, Math.min(w, x1) - Math.max(0, x0), h);
      ctx.fillStyle = "#60a5fa";
      ctx.fillText(name, Math.max(2, x0 + 2), 11);
    }
    ctx.strokeStyle = "#facc15";
    ctx.beginPath();
    spec.forEach((d, i) => {
      const x = (i / (spec.length - 1)) * w, y = h - ((d - floor) / (ceil - floor)) * h;
      if (i) ctx.lineTo(x, y);
      else ctx.moveTo(x, y);
    });
    ctx.stroke();
    // Tuned channel.
    const cx = (0.5 + offset / rate) * w;
    const bw: Record<Mode, number> = { nfm: 12.5e3, wfm: 180e3, am: 10e3, usb: 3e3, lsb: 3e3 };
    const half = (bw[mode] / rate) * w;
    ctx.fillStyle = "#22d3ee22";
    ctx.fillRect(mode === "usb" ? cx : mode === "lsb" ? cx - half : cx - half / 2, 0, mode === "usb" || mode === "lsb" ? half : half, h);
    ctx.strokeStyle = "#22d3ee";
    ctx.beginPath();
    ctx.moveTo(cx, 0);
    ctx.lineTo(cx, h);
    ctx.stroke();
  }

  function drawWater(): void {
    if (!water || !spec.length) return;
    const w = water.clientWidth, h = 220;
    if (water.width !== w || water.height !== h) {
      water.width = w;
      water.height = h;
    }
    const ctx = water.getContext("2d")!;
    ctx.drawImage(water, 0, 0, w, h - 1, 0, 1, w, h - 1);
    const row = ctx.createImageData(w, 1);
    for (let x = 0; x < w; x++) {
      const d = spec[Math.floor((x / w) * spec.length)];
      const k = Math.max(0, Math.min(255, Math.round(((d - floor) / (ceil - floor)) * 255)));
      row.data.set([L[k * 3], L[k * 3 + 1], L[k * 3 + 2], 255], x * 4);
    }
    ctx.putImageData(row, 0, 0);
  }

  function clickTune(e: MouseEvent): void {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const f = ((e.clientX - r.left) / r.width - 0.5) * rate;
    const step = mode === "wfm" ? 100e3 : mode === "usb" || mode === "lsb" ? 100 : 12.5e3 / 2;
    offset = Math.round(f / step) * step;
    void tune({ offset });
    drawSpec();
  }

  const tunedMHz = $derived(((center + offset) / 1e6).toFixed(mode === "usb" || mode === "lsb" ? 4 : 3));
</script>

<div class="sdr">
  <div class="row">
    <button class="ghost" class:on={tab === "rx"} onclick={() => (tab = "rx")}>Receiver</button>
    <button class="ghost" class:on={tab === "adsb"} onclick={() => (tab = "adsb")}>ADS-B</button>
    <button class="ghost" class:on={tab === "433"} onclick={() => (tab = "433")}>rtl_433</button>
  </div>

  {#if tab === "rx"}
    <div class="row">
      <input class="mid mono" bind:value={addr} aria-label="rtl_tcp address" disabled={running} />
      <label class="small">MHz <input class="num mono" bind:value={freqMHz} aria-label="Centre MHz" onchange={() => tune({ freq: hz() })} /></label>
      <select bind:value={rate} disabled={running} aria-label="Sample rate">{#each [250000, 1024000, 1536000, 2048000, 2400000] as r (r)}<option value={r}>{r / 1e6} MS/s</option>{/each}</select>
      <label class="small">gain <select bind:value={gain} onchange={() => tune({ gain: g() })}><option value="auto">auto</option>{#each [0, 9.7, 19.7, 29.7, 38.6, 49.6] as v (v)}<option value={String(v)}>{v} dB</option>{/each}</select></label>
      <select bind:value={mode} onchange={() => (tune({ mode }), drawSpec())} aria-label="Mode">{#each ["nfm", "wfm", "am", "usb", "lsb"] as m (m)}<option value={m}>{m.toUpperCase()}</option>{/each}</select>
      {#if running}<button onclick={stop}>Stop</button>{:else}<button class="primary" onclick={start}>Start</button>{/if}
    </div>
    {#if running}
      <div class="row small">
        <b class="mono tuned" data-tuned={tunedMHz}>{tunedMHz} MHz</b>
        <button class:on={audioOn} onclick={toggleAudio}>{audioOn ? "🔊 Audio on" : "Audio"}</button>
        <label>vol <input type="range" min="0" max="1.5" step="0.05" bind:value={volume} /></label>
        <label>squelch <input type="range" min="-60" max="0" step="1" value={squelch ?? -60} oninput={(e) => { const v = Number(e.currentTarget.value); squelch = v <= -60 ? null : v; void tune({ squelch }); }} /></label>
        <button class:on={!!recPath} onclick={record}>{recPath ? "● Recording" : "Record I/Q"}</button>
        <label>floor <input class="tiny" type="number" bind:value={floor} /></label>
        <label>top <input class="tiny" type="number" bind:value={ceil} /></label>
      </div>
    {/if}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="disp" onclick={clickTune} title="Click to tune">
      <canvas bind:this={specCanvas} class="spec"></canvas>
      <canvas bind:this={water} class="water"></canvas>
    </div>
    {#if !running}<p class="small faint">Run <span class="mono">rtl_tcp</span> next to an RTL-SDR dongle (on this machine or a Raspberry Pi), then Start. Click the waterfall to tune within the band; recordings are SigMF files in <span class="mono">signals/</span> that the Audio & I/Q inspector opens.</p>{/if}
  {:else if tab === "adsb"}
    <div class="row">
      <input class="mid mono" bind:value={adsbAddr} aria-label="SBS feed address" />
      {#if adsbOn}<button onclick={() => invoke("adsb_stop").then(() => (adsbOn = false))}>Stop</button>{:else}<button class="primary" onclick={() => guard(async () => ((await invoke("adsb_start", { addr: adsbAddr })), (adsbOn = true)))}>Connect</button>{/if}
      <span class="small faint">dump1090 / readsb BaseStation output (port 30003)</span>
    </div>
    <table class="small mono planes">
      <thead><tr><th>hex</th><th>callsign</th><th>alt ft</th><th>kt</th><th>trk</th><th>lat</th><th>lon</th><th>sqk</th><th>msgs</th></tr></thead>
      <tbody>{#each planes as p (p.hex)}<tr data-hex={p.hex}><td>{p.hex}</td><td>{p.callsign}</td><td>{p.altitude ?? ""}</td><td>{p.speed ?? ""}</td><td>{p.track ?? ""}</td><td>{p.lat?.toFixed(4) ?? ""}</td><td>{p.lon?.toFixed(4) ?? ""}</td><td>{p.squawk}</td><td>{p.messages}</td></tr>{:else}<tr><td colspan="9" class="faint">No aircraft yet.</td></tr>{/each}</tbody>
    </table>
  {:else}
    <div class="row">
      <label class="small">frequency <input class="num mono" bind:value={r433Freq} aria-label="rtl_433 frequency" /></label>
      {#if r433On}<button onclick={() => invoke("r433_stop").then(() => (r433On = false))}>Stop</button>{:else}<button class="primary" onclick={() => guard(async () => ((await invoke("r433_start", { freq: r433Freq })), (r433On = true)))}>Start rtl_433</button>{/if}
      <span class="small faint">Decodes weather stations, sensors, remotes (uses the dongle directly; stop the receiver first).</span>
    </div>
    <table class="small mono events">
      <thead><tr><th>time</th><th>model</th><th>id</th><th>data</th></tr></thead>
      <tbody>{#each events as ev, i (i)}<tr data-model={ev.model}><td>{String(ev.time ?? "")}</td><td>{String(ev.model ?? "")}</td><td>{String(ev.id ?? "")}</td><td>{Object.entries(ev).filter(([k]) => !["time", "model", "id", "mic", "mod", "freq", "rssi", "snr", "noise"].includes(k)).map(([k, v]) => `${k}=${v}`).join(" ")}</td></tr>{:else}<tr><td colspan="4" class="faint">No events yet.</td></tr>{/each}</tbody>
    </table>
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
  .mid {
    width: 160px;
  }
  .num {
    width: 90px;
  }
  .tiny {
    width: 50px;
  }
  .small {
    font-size: 11px;
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .on {
    color: var(--amber);
  }
  .tuned {
    font-size: 16px;
    color: var(--cyan);
  }
  .disp {
    border: 1px solid var(--border);
    cursor: crosshair;
  }
  .spec,
  .water {
    width: 100%;
    display: block;
  }
  .spec {
    height: 120px;
  }
  .water {
    height: 220px;
  }
  table {
    border-collapse: collapse;
    width: 100%;
  }
  td,
  th {
    padding: 1px 6px;
    text-align: left;
    border-bottom: 1px solid var(--border);
  }
</style>
