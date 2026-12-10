<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { api, onBus, onSerial } from "../api";
  import { PlotModel, niceStep } from "../plot";
  import { app, errorText, refreshPorts, toast } from "../state.svelte";
  import { configBaud } from "../appevents";

  const MAX_LINES = 2000;
  const COLORS = ["#22d3ee", "#a3e635", "#f59e0b", "#c084fc", "#f472b6", "#60a5fa", "#34d399", "#fbbf24"];
  const BAUDS = [4800, 9600, 19200, 38400, 57600, 74880, 115200, 230400, 250000, 921600];

  interface Line { t: number; text: string; sent?: boolean }
  let lines = $state<Line[]>([]);
  let showTime = $state(false);
  let dtr = $state(true);
  let rts = $state(true);
  let probing = $state(false);
  let names = $state<string[]>([]);
  let connected = $state(false);
  // Starts at the project's serial.baud (Settings) and follows it while disconnected.
  const cfgBaud = $derived(configBaud(app.project?.loaded.config));
  let baud = $state(configBaud(app.project?.loaded.config));
  $effect(() => {
    const b = cfgBaud;
    if (!untrack(() => connected)) baud = b;
  });
  let input = $state("");
  let logPath = $state<string | null>(null);
  let canvas: HTMLCanvasElement | undefined = $state();
  let logEl: HTMLDivElement | undefined = $state();
  let pending = false;

  // Plot data is not reactive; the canvas is redrawn once per frame instead.
  const plot = new PlotModel(400, 8);

  function scheduleDraw(): void {
    if (pending) return;
    pending = true;
    requestAnimationFrame(() => {
      pending = false;
      draw();
    });
  }

  function draw(): void {
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const dpr = window.devicePixelRatio || 1;
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(h * dpr);
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = "#0a0a0c";
    ctx.fillRect(0, 0, w, h);
    if (plot.series.length === 0) {
      ctx.fillStyle = "#52525b";
      ctx.font = "12px Inter, sans-serif";
      ctx.fillText("Print numbers as 'label:value' or 'value1 value2' to plot them.", 12, 20);
      return;
    }
    const [lo, hi] = plot.range();
    const pad = { l: 44, r: 8, t: 8, b: 14 };
    const pw = w - pad.l - pad.r;
    const ph = h - pad.t - pad.b;
    const y = (v: number) => pad.t + ph - ((v - lo) / (hi - lo)) * ph;

    ctx.strokeStyle = "#27272a";
    ctx.fillStyle = "#71717a";
    ctx.font = "11px JetBrains Mono, monospace";
    ctx.lineWidth = 1;
    const step = niceStep(hi - lo);
    for (let v = Math.ceil(lo / step) * step; v <= hi; v += step) {
      ctx.beginPath();
      ctx.moveTo(pad.l, y(v));
      ctx.lineTo(w - pad.r, y(v));
      ctx.stroke();
      ctx.fillText(String(Number(v.toFixed(6))), 4, y(v) + 4);
    }

    const cap = plot.capacity;
    plot.series.forEach((s, si) => {
      ctx.strokeStyle = COLORS[si % COLORS.length];
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      let pen = false;
      const n = s.data.length;
      for (let i = 0; i < n; i++) {
        const v = s.data.at(i);
        if (!Number.isFinite(v)) {
          pen = false;
          continue;
        }
        // Newest sample sits at the right edge; the window scrolls left.
        const x = pad.l + ((cap - n + i) / (cap - 1)) * pw;
        if (pen) ctx.lineTo(x, y(v));
        else ctx.moveTo(x, y(v));
        pen = true;
      }
      ctx.stroke();
    });
  }

  function clearAll(): void {
    lines = [];
    plot.clear();
    names = [];
    scheduleDraw();
  }

  async function connect(): Promise<void> {
    if (!app.port) return toast("Pick a port in the top bar first.", "error");
    try {
      await api.serialOpen(app.port, baud);
      connected = true;
      app.serialConnected = true;
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
  }

  async function disconnect(): Promise<void> {
    await api.serialClose();
    connected = false;
    app.serialConnected = false;
  }

  async function send(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!input) return;
    const eol = app.project?.loaded.config.serial.line_ending === "crlf" ? "\r\n" : "\n";
    try {
      await api.serialWrite(input + eol);
      lines.push({ t: Date.now(), text: `> ${input}`, sent: true });
      input = "";
    } catch (err) {
      toast(errorText(err), "error");
    }
  }

  async function toggleLog(): Promise<void> {
    try {
      if (logPath) {
        await api.serialLogStop();
        toast(`Log saved to ${logPath}`, "ok");
        logPath = null;
      } else {
        logPath = await api.serialLogStart();
      }
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
  }

  /** Local wall-clock time with milliseconds: 14:03:07.125 */
  function stamp(t: number): string {
    const d = new Date(t);
    const p = (n: number, w = 2) => String(n).padStart(w, "0");
    return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`;
  }

  async function setLine(which: "dtr" | "rts", v: boolean): Promise<void> {
    try {
      await api.serialLines(which === "dtr" ? v : null, which === "rts" ? v : null);
      if (which === "dtr") dtr = v;
      else rts = v;
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function autoBaud(): Promise<void> {
    if (!app.port) return toast("Pick a port in the top bar first.", "error");
    probing = true;
    try {
      const r = await api.serialAutoBaud(app.port);
      if (r.baud) {
        baud = r.baud;
        toast(`Detected ${r.baud} baud`, "ok");
      } else {
        const heard = r.tries.some((t) => t.bytes > 0);
        toast(heard ? "Couldn't find a rate that gives readable text." : "The device sent nothing at any rate. Reset it or make it print, then try again.", "error", 7000);
      }
    } catch (e) {
      toast(errorText(e), "error", 6000);
    } finally {
      probing = false;
    }
  }

  onMount(() => {
    void refreshPorts();
    api.serialStatus().then((s) => {
      if (s) {
        connected = true;
        app.serialConnected = true;
        baud = s.baud;
      }
    });
    const unsubs: Array<Promise<() => void>> = [];
    unsubs.push(
      onSerial((ev) => {
        if (ev.type === "line") {
          lines.push({ t: ev.t ?? Date.now(), text: ev.text });
          if (lines.length > MAX_LINES) lines.splice(0, lines.length - MAX_LINES);
          plot.push(ev.plot);
          if (plot.series.length !== names.length) names = plot.series.map((s) => s.name);
          if (logEl) logEl.scrollTop = logEl.scrollHeight;
          scheduleDraw();
        } else {
          connected = false;
          app.serialConnected = false;
          toast(`Serial disconnected: ${ev.reason}`, "error", 6000);
        }
      }),
    );
    // The upload handoff releases and reopens the port in Rust; follow it here.
    unsubs.push(
      onBus((ev) => {
        if (ev.topic === "on_serial_connect") {
          connected = true;
          app.serialConnected = true;
        } else if (ev.topic === "on_serial_disconnect") {
          connected = false;
          app.serialConnected = false;
        }
      }),
    );
    const onResize = () => scheduleDraw();
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("resize", onResize);
      unsubs.forEach((p) => p.then((f) => f()));
    };
  });
</script>

<section class="serial">
  <header>
    <span class="dot" class:on={connected}></span>
    <span class="mono faint">{connected ? `${app.port} @ ${baud}` : "disconnected"}</span>

    <select bind:value={baud} disabled={connected} title="Baud rate">
      {#each BAUDS as b (b)}<option value={b}>{b}</option>{/each}
      {#if !BAUDS.includes(baud)}<option value={baud}>{baud}</option>{/if}
    </select>

    {#if !connected}
      <button class="ghost" onclick={autoBaud} disabled={!app.port || probing} title="Listen at common baud rates and pick the one that gives readable text">{probing ? "Detecting…" : "Auto"}</button>
    {/if}
    {#if connected}
      <button onclick={disconnect}>Disconnect</button>
    {:else}
      <button class="primary" onclick={connect} disabled={!app.port}>Connect</button>
    {/if}
    <button onclick={() => api.serialReset().catch((e) => toast(errorText(e), "error"))} disabled={!connected} title="Pulse DTR to reset the board">Reset</button>
    <label class="line" title="Data Terminal Ready line"><input type="checkbox" checked={dtr} disabled={!connected} onchange={(e) => setLine("dtr", e.currentTarget.checked)} />DTR</label>
    <label class="line" title="Request To Send line"><input type="checkbox" checked={rts} disabled={!connected} onchange={(e) => setLine("rts", e.currentTarget.checked)} />RTS</label>
    <label class="line" title="Show the time each line arrived"><input type="checkbox" bind:checked={showTime} />Time</label>
    <button class="ghost" onclick={toggleLog} title="Log parsed plot rows to logs/*.csv">
      {logPath ? "● Logging" : "Log CSV"}
    </button>
    <span class="spacer"></span>
    <button class="ghost" onclick={clearAll} title="Clear monitor and plot">Clear</button>
  </header>

  <div class="panes">
    <div class="log mono" bind:this={logEl}>
      {#each lines as line, i (i)}
        <div class:sent={line.sent}>{#if showTime}<span class="ts">{stamp(line.t)} </span>{/if}{line.text}</div>
      {:else}
        <div class="faint">No output yet.</div>
      {/each}
    </div>

    <div class="plot">
      <canvas bind:this={canvas}></canvas>
      {#if names.length}
        <div class="legend mono">
          {#each names as n, i (n)}
            <span><i style:background={COLORS[i % COLORS.length]}></i>{n}</span>
          {/each}
        </div>
      {/if}
    </div>
  </div>

  <form class="send" onsubmit={send}>
    <input type="text" class="mono" placeholder={connected ? "Send a line…" : "Connect to send"} bind:value={input} disabled={!connected} />
    <button type="submit" disabled={!connected || !input}>Send</button>
  </form>
</section>

<style>
  .serial {
    height: 100%;
    min-width: 0;
    overflow: clip;
    display: flex;
    flex-direction: column;
    background: var(--panel);
    min-height: 0;
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 8px 4px 12px;
    border-bottom: 1px solid var(--border);
    min-height: var(--row);
    flex: none;
    /* One row; scroll sideways in a narrow window instead of wrapping and
       pushing the log over the send box. */
    flex-wrap: nowrap;
    overflow-x: auto;
    overflow-y: hidden;
    white-space: nowrap;
    scrollbar-width: none;
  }
  header > :global(*) {
    flex: none;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--fg-faint);
  }
  .dot.on {
    background: var(--green);
    box-shadow: 0 0 6px var(--green);
  }
  .spacer {
    flex: 1;
  }
  .panes {
    flex: 1;
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    min-height: 0;
    overflow: hidden;
  }
  .log {
    min-height: 0;
    overflow: auto;
    padding: 6px 10px;
    font-size: 12px;
    border-right: 1px solid var(--border);
    white-space: pre;
  }
  .log .ts {
    color: var(--fg-faint);
  }
  .line {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .log .sent {
    color: var(--cyan);
  }
  .plot {
    position: relative;
    min-width: 0;
  }
  canvas {
    width: 100%;
    height: 100%;
    display: block;
  }
  .legend {
    position: absolute;
    top: 6px;
    right: 10px;
    display: flex;
    gap: 10px;
    font-size: 11px;
    color: var(--fg-dim);
  }
  .legend i {
    display: inline-block;
    width: 8px;
    height: 8px;
    border-radius: 2px;
    margin-right: 4px;
  }
  .send {
    flex: none;
    display: flex;
    gap: 6px;
    padding: 6px 8px;
    border-top: 1px solid var(--border);
  }
  .send input {
    flex: 1;
  }
</style>
