<script lang="ts">
  import { onMount } from "svelte";
  import { bleApi, eng, onBleClosed, onBleData, Stats, type BleChar, type BleDevice, type BleDriver, type Reading } from "../bleapi";
  import { PlotModel, niceStep } from "../plot";
  import { app, closeColumn, errorText, toast } from "../state.svelte";
  import { api } from "../api";
  import { captureCsv, crackChecksum, framing, parseHex, variability, type ChecksumHit, type Framing } from "../bleanalysis";

  // Bench devices (Phase 10): Bluetooth LE meters and sensors. Scan, connect,
  // decode with a driver (live readout, plot, CSV log) or explore raw GATT.
  let { index }: { index: number } = $props();
  type Tab = "devices" | "meter" | "explorer";
  let tab = $state<Tab>("devices");

  let devices = $state<BleDevice[]>([]);
  let drivers = $state<BleDriver[]>([]);
  let driverProblems = $state<string[]>([]);
  let scanning = $state(false);
  let busy = $state(false);

  let session = $state<number | null>(null);
  let device = $state<BleDevice | null>(null);
  let chars = $state<BleChar[]>([]);
  let streaming = $state<string | null>(null); // characteristic uuid
  let driverId = $state<string>("");
  let logPath = $state<string | null>(null);

  let reading = $state<Reading | null>(null);
  let lastRaw = $state("");
  let rate = $state(0);
  let rawLog = $state<string[]>([]);
  // Raw packets kept for analysis (explorer).
  const captured: { ms: number; raw: string }[] = [];
  let analysis = $state<{ f: Framing; vary: number[]; hits: ChecksumHit[]; n: number } | null>(null);
  let reads = $state<Record<string, string>>({});
  const stats = new Stats();
  let statsView = $state({ n: 0, min: "–", max: "–", mean: "–" });
  const plot = new PlotModel(600, 1);
  let canvas: HTMLCanvasElement | undefined = $state();
  let frame = 0;
  let times: number[] = [];

  function analyse(): void {
    const pkts = (captured.length ? captured.map((c) => c.raw) : rawLog.map((l) => l.split("  ")[1] ?? "")).map(parseHex).filter((p) => p.length);
    const f = framing(pkts);
    analysis = { f, vary: variability(pkts.filter((p) => p.length === f.length)), hits: crackChecksum(pkts), n: pkts.length };
  }

  async function exportCapture(): Promise<void> {
    const rows = captured.length ? captured : rawLog.slice().reverse().map((l) => ({ ms: Number(l.split("s")[0]) * 1000, raw: l.split("  ")[1] ?? "" }));
    const p = `logs/ble-capture-${new Date().toISOString().replace(/[-:]/g, "").slice(0, 15)}.csv`;
    try {
      await api.writeFile(p, captureCsv(rows), "utf-8", "lf");
      toast(`Saved ${p}`, "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function guard(f: () => Promise<unknown>): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = false;
    }
  }

  async function scan(): Promise<void> {
    scanning = true;
    try {
      devices = await bleApi.scan(5);
      if (!devices.length) toast("Nothing found. Is the device on and awake, and the Bluetooth adapter plugged in?", "info", 6000);
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      scanning = false;
    }
  }

  const connect = (d: BleDevice) =>
    guard(async () => {
      if (session != null) await disconnect();
      const c = await bleApi.connect(d.id);
      session = c.session;
      device = { ...d, ...c.device, name: c.device.name ?? d.name, driver: c.device.driver ?? d.driver };
      chars = c.characteristics;
      reads = {};
      rawLog = [];
      const drv = drivers.find((x) => x.id === device!.driver);
      if (drv && chars.some((ch) => ch.uuid.toLowerCase() === drv.notify.toLowerCase())) {
        driverId = drv.id;
        await start(drv.notify);
        tab = "meter";
      } else {
        driverId = "";
        tab = "explorer";
      }
    });

  async function start(uuid: string): Promise<void> {
    if (session == null) return;
    await bleApi.stream(session, uuid, driverId || null);
    streaming = uuid;
    reading = null;
    stats.reset();
    plot.clear();
  }

  async function stop(): Promise<void> {
    if (session != null) await bleApi.stop(session);
    streaming = null;
  }

  async function disconnect(): Promise<void> {
    if (session == null) return;
    const s = session;
    session = null;
    streaming = null;
    logPath = null;
    await bleApi.disconnect(s).catch(() => {});
  }

  const toggleLog = () =>
    guard(async () => {
      if (session == null) return;
      if (logPath) {
        const p = await bleApi.log(session, false, null);
        logPath = null;
        if (p) toast(`Log saved: ${p}`, "ok", 5000);
        window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      } else {
        logPath = await bleApi.log(session, true, null);
      }
    });

  function draw(): void {
    frame = 0;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    const dpr = window.devicePixelRatio || 1;
    if (canvas.width !== Math.round(w * dpr)) canvas.width = Math.round(w * dpr);
    if (canvas.height !== Math.round(h * dpr)) canvas.height = Math.round(h * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    const s = plot.series[0];
    if (!s || s.data.length < 2) return;
    const [lo, hi] = plot.range();
    const y = (v: number) => h - 14 - ((v - lo) / (hi - lo)) * (h - 22);
    const style = getComputedStyle(canvas);
    ctx.strokeStyle = style.getPropertyValue("--border") || "#333";
    ctx.fillStyle = style.getPropertyValue("--fg-dim") || "#888";
    ctx.font = "10px monospace";
    const step = niceStep(hi - lo, 4);
    for (let t = Math.ceil(lo / step) * step; t <= hi; t += step) {
      ctx.beginPath();
      ctx.moveTo(46, y(t));
      ctx.lineTo(w, y(t));
      ctx.stroke();
      ctx.fillText(eng(t, reading?.base_unit ?? ""), 0, y(t) + 3);
    }
    ctx.strokeStyle = style.getPropertyValue("--cyan") || "#06b6d4";
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    const n = s.data.length;
    let pen = false;
    for (let i = 0; i < n; i++) {
      const v = s.data.at(i);
      const x = 46 + (i / Math.max(n - 1, 1)) * (w - 46);
      if (!Number.isFinite(v)) {
        pen = false;
        continue;
      }
      if (pen) ctx.lineTo(x, y(v));
      else ctx.moveTo(x, y(v));
      pen = true;
    }
    ctx.stroke();
  }

  onMount(() => {
    void bleApi.drivers().then((r) => {
      drivers = r.drivers;
      driverProblems = r.problems;
    });
    const offs = [
      onBleData((d) => {
        if (d.session !== session) return;
        lastRaw = d.raw;
        const now = performance.now();
        times = [...times.filter((t) => now - t < 5000), now];
        rate = times.length / 5;
        if (tab === "explorer" || !d.readings.length) {
          rawLog = [`${(d.ms / 1000).toFixed(2)}s  ${d.raw}`, ...rawLog].slice(0, 300);
          captured.push({ ms: d.ms, raw: d.raw });
          if (captured.length > 5000) captured.splice(0, captured.length - 5000);
        }
        const r = d.readings[0];
        if (!r) return;
        reading = r;
        if (stats.add(r)) plot.clear();
        plot.push([{ label: r.base_unit || "value", value: r.base_value ?? Number.NaN }]);
        statsView = { n: stats.n, min: eng(Number.isFinite(stats.min) ? stats.min : null, r.base_unit), max: eng(Number.isFinite(stats.max) ? stats.max : null, r.base_unit), mean: eng(stats.mean, r.base_unit) };
        if (!frame) frame = requestAnimationFrame(draw);
      }),
      onBleClosed((s, error) => {
        if (s !== session) return;
        streaming = null;
        if (error) {
          toast(`${device?.name ?? "Device"}: ${error}`, "error", 8000);
          logPath = null;
        }
      }),
    ];
    return () => {
      cancelAnimationFrame(frame);
      for (const o of offs) void o.then((f) => f());
      // The connection belongs to this column.
      void disconnect();
    };
  });

  const FLAG_NAMES: Record<string, string> = { hold: "HOLD", rel: "REL", min: "MIN", max: "MAX", auto: "AUTO", low_battery: "LOW BATT", diode: "DIODE", continuity: "BEEP" };
</script>

<section class="col" class:focused={app.columns[app.focused]?.kind === "ble"} style="--col-w: 620px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Bench devices</span>
    {#each [["devices", "Devices"], ["meter", "Meter"], ["explorer", "Explorer"]] as [id, label] (id)}
      <button class="ghost" class:on={tab === id} onclick={() => (tab = id as Tab)}>{label}</button>
    {/each}
    <span class="spacer"></span>
    {#if device && session != null}<span class="small faint">{device.name ?? device.id}{streaming ? ` · ${rate.toFixed(1)}/s` : ""}</span>{/if}
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body">
    {#if tab === "devices"}
      <div class="row">
        <button class="primary" onclick={scan} disabled={scanning || busy}>{scanning ? "Scanning…" : "Scan (5 s)"}</button>
        <span class="faint small">Bluetooth LE devices nearby. Devices with a driver show a live reading.</span>
      </div>
      {#each devices as d (d.id)}
        <div class="dev row">
          <b>{d.name ?? "(no name)"}</b>
          <span class="mono faint small">{d.id}</span>
          {#if d.rssi != null}<span class="faint small">{d.rssi} dBm</span>{/if}
          {#if d.driver}<span class="tag">{drivers.find((x) => x.id === d.driver)?.name.split(" (")[0] ?? d.driver}</span>{/if}
          <span class="spacer"></span>
          <button onclick={() => connect(d)} disabled={busy || (session != null && device?.id === d.id)}>{session != null && device?.id === d.id ? "Connected" : "Connect"}</button>
        </div>
      {:else}<p class="faint small">{scanning ? "Listening…" : "No devices yet."}</p>{/each}
      {#if session != null}
        <div class="row"><span>Connected to <b>{device?.name ?? device?.id}</b></span><span class="spacer"></span><button onclick={() => guard(disconnect)}>Disconnect</button></div>
      {/if}
      <h5>Drivers</h5>
      {#each drivers as d (d.id)}<div class="small">{d.name} <span class="faint">({d.source})</span></div>{/each}
      {#each driverProblems as p (p)}<div class="small bad">{p}</div>{/each}
      <p class="hint">Add your own drivers as <span class="mono">.maker-ble-driver.json</span> files in the project's <span class="mono">.maker/ble-drivers/</span>. Devices are only read: nothing is ever written to them. A meter that is connected here cannot be used by its phone app at the same time.</p>
    {:else if tab === "meter"}
      {#if !session}
        <p class="faint">Connect a device on the Devices tab.</p>
      {:else}
        <div class="readout" class:stale={!streaming}>
          <div class="big mono">{reading ? (reading.overload ? "OL" : reading.text) : "–"}<span class="unit">{reading?.unit ?? ""}</span></div>
          <div class="sub">
            {#if reading?.acdc}<span class="tag">{reading.acdc}</span>{/if}
            {#if reading}<span class="faint">{reading.function}</span>{/if}
            {#each reading?.flags ?? [] as f (f)}<span class="tag amber">{FLAG_NAMES[f] ?? f}</span>{/each}
            {#if !streaming}<span class="tag bad">not streaming</span>{/if}
          </div>
        </div>
        <canvas bind:this={canvas} class="plot" aria-label="Reading plot"></canvas>
        <div class="row small stats mono">
          <span>n {statsView.n}</span><span>min {statsView.min}</span><span>max {statsView.max}</span><span>mean {statsView.mean}</span>
          <button class="ghost tiny" onclick={() => { stats.reset(); plot.clear(); statsView = { n: 0, min: "–", max: "–", mean: "–" }; draw(); }}>reset</button>
        </div>
        <div class="row">
          <button class:primary={!logPath} onclick={toggleLog} disabled={busy}>{logPath ? "Stop logging" : "Log to CSV"}</button>
          {#if logPath}<span class="mono small ok">● {logPath}</span>{/if}
          <span class="spacer"></span>
          {#if streaming}<button class="ghost" onclick={() => guard(stop)}>Pause</button>{:else if driverId}<button class="ghost" onclick={() => guard(() => start(drivers.find((x) => x.id === driverId)!.notify))}>Resume</button>{/if}
          <button class="ghost" onclick={() => guard(disconnect)}>Disconnect</button>
        </div>
        <p class="hint">Raw: <span class="mono">{lastRaw}</span>. Readings are published as <span class="mono">on_ble_value</span> (on each change, at least once a second), so calendar triggers and flows can react to them.</p>
      {/if}
    {:else}
      {#if !session}
        <p class="faint">Connect a device on the Devices tab to see its services.</p>
      {:else}
        <div class="row small">
          <span>Decode with</span>
          <select bind:value={driverId} aria-label="Driver"><option value="">raw bytes only</option>{#each drivers as d (d.id)}<option value={d.id}>{d.name}</option>{/each}</select>
        </div>
        <table class="t">
          <thead><tr><th>Characteristic</th><th>Service</th><th>Can</th><th></th></tr></thead>
          <tbody>
            {#each chars as c (c.service + c.uuid)}
              <tr>
                <td class="mono small">{c.uuid}{#if reads[c.uuid]}<div class="ok">{reads[c.uuid]}</div>{/if}</td>
                <td class="mono small faint">{c.service.slice(0, 8)}</td>
                <td class="small">{c.properties.join(", ")}</td>
                <td>
                  {#if c.properties.includes("read")}<button class="ghost tiny" onclick={() => guard(async () => { reads[c.uuid] = await bleApi.read(session!, c.uuid); })}>read</button>{/if}
                  {#if c.properties.includes("notify") || c.properties.includes("indicate")}
                    {#if streaming === c.uuid}<button class="ghost tiny" onclick={() => guard(stop)}>stop</button>
                    {:else}<button class="ghost tiny" onclick={() => guard(() => start(c.uuid))}>subscribe</button>{/if}
                  {/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
        <div class="row small">
          <h5>Packets</h5>
          <span class="spacer"></span>
          <button class="ghost tiny" onclick={toggleLog} disabled={!streaming}>{logPath ? "stop CSV" : "log CSV"}</button>
          <button class="ghost tiny" onclick={analyse} disabled={rawLog.length < 3}>analyse</button>
          <button class="ghost tiny" onclick={exportCapture} disabled={!rawLog.length}>export CSV</button>
          <button class="ghost tiny" onclick={() => ((rawLog = []), (captured.length = 0), (analysis = null))}>clear</button>
        </div>
        {#if analysis}
          <div class="analysis small" data-analysis>
            <div>{analysis.n} packets · length {analysis.f.length ?? "?"} ({Math.round(analysis.f.share * 100)} %) · header <span class="mono">{analysis.f.header.map((b) => b.toString(16).padStart(2, "0")).join(" ") || "none"}</span></div>
            <div class="bytes mono">{#each analysis.vary as v, i (i)}<span class:dyn={v > 1} class:hit={analysis.hits.some((h) => i >= h.at && i < h.at + (h.order ? 2 : 1))} title="byte {i}: {v} distinct value(s)">{i}</span>{/each}</div>
            {#if analysis.hits.length}
              {#each analysis.hits.slice(0, 3) as h, k (k)}<div class="crc">checksum: <b>{h.algo}</b>{h.order ? ` (${h.order})` : ""} at byte {h.at} over bytes {h.from}–{h.at - 1}, matches all {h.matched}</div>{/each}
            {:else}
              <div class="faint">No common checksum matched (the packet may be obfuscated, as the AN9002 is, or carry none).</div>
            {/if}
          </div>
        {/if}
        <pre class="raw mono">{rawLog.join("\n") || "Subscribe to a characteristic to see its packets."}</pre>
        <p class="hint">Use this to work out a new device: subscribe, change what the device shows, and watch which bytes change. Then describe it in a driver file.</p>
      {/if}
    {/if}
  </div>
</section>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .spacer {
    flex: 1;
  }
  .dev {
    border-bottom: 1px solid var(--border);
    padding: 3px 0;
  }
  .tag {
    font-size: 10px;
    padding: 0 5px;
    border: 1px solid var(--border);
    border-radius: 8px;
    color: var(--cyan);
  }
  .tag.amber {
    color: var(--amber);
  }
  .tag.bad {
    color: var(--red);
  }
  .readout {
    text-align: center;
    padding: 10px 0 6px;
  }
  .readout.stale {
    opacity: 0.55;
  }
  .big {
    font-size: 56px;
    line-height: 1.1;
    letter-spacing: 0.04em;
  }
  .unit {
    font-size: 28px;
    margin-left: 8px;
    color: var(--fg-dim);
  }
  .sub {
    display: flex;
    gap: 6px;
    justify-content: center;
    align-items: center;
    min-height: 18px;
  }
  .plot {
    width: 100%;
    height: 180px;
    background: var(--panel-2);
    border: 1px solid var(--border);
  }
  .stats {
    gap: 14px;
  }
  .raw {
    max-height: 220px;
    overflow: auto;
    font-size: 11px;
    background: var(--panel-2);
    padding: 4px;
    margin: 0;
  }
  .small {
    font-size: 11px;
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  .analysis {
    border: 1px solid var(--border);
    padding: 4px 6px;
    margin: 4px 0;
    border-radius: 4px;
  }
  .bytes {
    display: flex;
    gap: 2px;
    flex-wrap: wrap;
    margin: 3px 0;
  }
  .bytes span {
    min-width: 18px;
    text-align: center;
    background: var(--panel-2);
    color: var(--fg-faint);
    border-radius: 2px;
  }
  .bytes span.dyn {
    color: #4ade80;
  }
  .bytes span.hit {
    outline: 1px solid var(--amber);
  }
  .crc {
    color: var(--amber);
  }
  button.on {
    color: var(--amber);
  }
  h5 {
    margin: 8px 0 2px;
  }
</style>
