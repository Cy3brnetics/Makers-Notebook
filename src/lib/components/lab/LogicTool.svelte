<script lang="ts">
  import { onMount } from "svelte";
  import { describe, firstEdge, fmtTime, levelAt, logicApi, type Ann, type Decoder, type Opened } from "../../logicapi";
  import { errorText, toast } from "../../state.svelte";

  // Logic analyzer: open or capture, zoom/pan the waveforms, add protocol
  // decoders whose annotations draw under the channels.
  let path = $state("");
  let rate = $state("");
  let cap = $state<Opened | null>(null);
  let busy = $state(false);
  let view = $state({ a: 0, b: 1 }); // visible sample range
  let decoders = $state<{ d: Decoder; rows: { row: string; anns: Ann[] }[] }[]>([]);
  let adding = $state<Decoder["type"] | "">("");
  let form = $state({ ch: 0, ch2: 1, ch3: 2, ch4: -1, cs: -1, baud: "9600", bitrate: "250000", parity: "none" as "none" | "even" | "odd", cpol: false, cpha: false, bits: "8" });
  let canvas: HTMLCanvasElement | undefined = $state();
  let hoverX = $state<number | null>(null);
  let markA = $state<number | null>(null);
  let markB = $state<number | null>(null);
  let showCapture = $state(false);
  let sr = $state({ driver: "fx2lafw", rate: "1m", samples: "1000000", channels: "" });
  let devices = $state<string[]>([]);

  const ROW = 28, LABEL = 90, AXIS = 20;
  const names = $derived(cap?.overview.channels.map((c) => c.name) ?? []);
  const sps = $derived(cap?.overview.samplerate ?? 1);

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

  function loaded(o: Opened): void {
    cap = o;
    view = { a: 0, b: Math.max(o.overview.length, 2) };
    decoders = [];
    markA = markB = null;
    if (o.overview.channels.some((c) => c.truncated)) toast("Very busy channels are shown up to 250 000 edges.", "info", 6000);
    requestAnimationFrame(draw);
  }

  const open = () => guard(async () => loaded(await logicApi.open(path.trim(), rate.trim() ? Number(rate) : null)));
  const demo = () => guard(async () => loaded(await logicApi.demo()));
  const scan = () => guard(async () => (devices = await logicApi.scan()));
  const capture = () => guard(async () => loaded(await logicApi.capture(sr.driver.trim(), sr.rate.trim(), Number(sr.samples), sr.channels.trim() || null)));

  function build(): Decoder | null {
    const opt = (i: number) => (i < 0 ? null : i);
    switch (adding) {
      case "uart": return { type: "uart", ch: form.ch, baud: Number(form.baud), bits: Number(form.bits), parity: form.parity, invert: false };
      case "i2c": return { type: "i2c", sda: form.ch, scl: form.ch2 };
      case "spi": return { type: "spi", sck: form.ch, mosi: opt(form.ch2), miso: opt(form.ch3), cs: opt(form.cs), cpol: form.cpol, cpha: form.cpha, bits: Number(form.bits), lsb_first: false };
      case "can": return { type: "can", ch: form.ch, bitrate: Number(form.bitrate) };
      default: return null;
    }
  }

  const addDecoder = () =>
    guard(async () => {
      const d = build();
      if (!d || !cap) return;
      const rows = await logicApi.decode(cap.id, d);
      decoders.push({ d, rows });
      adding = "";
      const n = rows.reduce((k, r) => k + r.anns.length, 0);
      toast(`${describe(d, names)}: ${n} annotation${n === 1 ? "" : "s"}`, n ? "ok" : "info");
      requestAnimationFrame(draw);
    });

  const exportCsv = () =>
    guard(async () => {
      if (!cap) return;
      const base = (cap.path ?? "captures/demo").replace(/\.[^./]+$/, "");
      const out = await logicApi.exportCsv(cap.id, decoders.map((x) => x.d), `${base}-decoded.csv`);
      toast(`Saved ${out}`, "ok");
    });

  // ---- drawing

  function draw(): void {
    if (!canvas || !cap) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const dpr = window.devicePixelRatio || 1;
    const rows = cap.overview.channels.length + decoders.reduce((k, d) => k + d.rows.length, 0);
    const w = canvas.clientWidth, h = AXIS + rows * ROW + 4;
    canvas.style.height = `${h}px`;
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = "#0a0a0c";
    ctx.fillRect(0, 0, w, h);
    const pw = w - LABEL;
    const span = view.b - view.a;
    const X = (s: number) => LABEL + ((s - view.a) / span) * pw;
    // Time axis
    ctx.font = "10px JetBrains Mono, monospace";
    ctx.fillStyle = "#71717a";
    ctx.strokeStyle = "#1f1f23";
    const secSpan = span / sps;
    const step = 10 ** Math.floor(Math.log10(secSpan / 6));
    const tick = [1, 2, 5, 10].map((m) => m * step).find((t) => secSpan / t <= 8) ?? step * 10;
    for (let t = Math.ceil(view.a / sps / tick) * tick; t <= view.b / sps; t += tick) {
      const x = X(t * sps);
      ctx.beginPath();
      ctx.moveTo(x, AXIS - 4);
      ctx.lineTo(x, h);
      ctx.stroke();
      ctx.fillText(fmtTime(t), x + 2, 12);
    }
    let y = AXIS;
    cap.overview.channels.forEach((c, ci) => {
      ctx.fillStyle = "#a1a1aa";
      ctx.fillText(c.name.slice(0, 12), 6, y + ROW / 2 + 3);
      const hi = y + 5, lo = y + ROW - 5;
      ctx.strokeStyle = ["#22d3ee", "#a3e635", "#f59e0b", "#c084fc", "#f472b6", "#60a5fa", "#34d399", "#fbbf24"][ci % 8];
      ctx.lineWidth = 1.2;
      ctx.beginPath();
      let level = levelAt(c, view.a);
      let px = LABEL;
      ctx.moveTo(px, level ? hi : lo);
      let k = firstEdge(c.edges, Math.ceil(view.a));
      let lastPx = -1;
      while (k < c.edges.length && c.edges[k] <= view.b) {
        const ex = X(c.edges[k]);
        if (Math.floor(ex) === lastPx) {
          // Several edges in one pixel: a solid bar, then carry on at the new level.
          level = !level;
          ctx.moveTo(ex, hi);
          ctx.lineTo(ex, lo);
          ctx.moveTo(ex, level ? hi : lo);
          k++;
          continue;
        }
        ctx.lineTo(ex, level ? hi : lo);
        level = !level;
        ctx.lineTo(ex, level ? hi : lo);
        lastPx = Math.floor(ex);
        px = ex;
        k++;
      }
      ctx.lineTo(w, level ? hi : lo);
      ctx.stroke();
      y += ROW;
    });
    // Annotation rows
    for (const dec of decoders) {
      for (const r of dec.rows) {
        ctx.fillStyle = "#a1a1aa";
        ctx.fillText(r.row.slice(0, 12), 6, y + ROW / 2 + 3);
        for (const a of r.anns) {
          if (a.end < view.a || a.start > view.b) continue;
          const x0 = Math.max(LABEL, X(a.start)), x1 = Math.min(w, Math.max(X(a.end), X(a.start) + 2));
          ctx.fillStyle = a.error ? "#7f1d1d" : "#1e3a5f";
          ctx.strokeStyle = a.error ? "#ef4444" : "#3b82f6";
          ctx.fillRect(x0, y + 4, x1 - x0, ROW - 8);
          ctx.strokeRect(x0 + 0.5, y + 4.5, x1 - x0 - 1, ROW - 9);
          if (x1 - x0 > ctx.measureText(a.text).width + 6) {
            ctx.fillStyle = "#e4e4e7";
            ctx.fillText(a.text, x0 + 3, y + ROW / 2 + 3);
          } else if (x1 - x0 > 14) {
            ctx.fillStyle = "#e4e4e7";
            ctx.fillText(a.text.slice(0, Math.floor((x1 - x0 - 6) / 6)), x0 + 3, y + ROW / 2 + 3);
          }
        }
        y += ROW;
      }
    }
    // Markers
    for (const [m, col] of [[markA, "#facc15"], [markB, "#f472b6"]] as const) {
      if (m == null || m < view.a || m > view.b) continue;
      ctx.strokeStyle = col;
      ctx.beginPath();
      ctx.moveTo(X(m), AXIS);
      ctx.lineTo(X(m), h);
      ctx.stroke();
    }
    if (hoverX != null && hoverX > LABEL) {
      ctx.strokeStyle = "#52525b";
      ctx.beginPath();
      ctx.moveTo(hoverX, AXIS);
      ctx.lineTo(hoverX, h);
      ctx.stroke();
    }
  }

  function sampleAt(clientX: number): number {
    const r = canvas!.getBoundingClientRect();
    return view.a + ((clientX - r.left - LABEL) / (r.width - LABEL)) * (view.b - view.a);
  }

  function onWheel(e: WheelEvent): void {
    if (!cap) return;
    e.preventDefault();
    const at = sampleAt(e.clientX);
    if (e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)) {
      const d = ((e.deltaX || e.deltaY) / 600) * (view.b - view.a);
      pan(d);
      return;
    }
    const k = Math.exp(e.deltaY * 0.002);
    const span = Math.min(cap.overview.length, Math.max(8, (view.b - view.a) * k));
    let a = at - (at - view.a) * (span / (view.b - view.a));
    a = Math.max(0, Math.min(a, cap.overview.length - span));
    view = { a, b: a + span };
    draw();
  }

  function pan(d: number): void {
    if (!cap) return;
    const span = view.b - view.a;
    const a = Math.max(0, Math.min(view.a + d, cap.overview.length - span));
    view = { a, b: a + span };
    draw();
  }

  let drag: { x: number; a: number; moved: boolean } | null = null;
  function down(e: PointerEvent): void {
    drag = { x: e.clientX, a: view.a, moved: false };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent): void {
    const r = canvas!.getBoundingClientRect();
    hoverX = e.clientX - r.left;
    if (drag) {
      const dx = e.clientX - drag.x;
      if (Math.abs(dx) > 3) drag.moved = true;
      if (drag.moved) {
        const span = view.b - view.a;
        const a = Math.max(0, Math.min(drag.a - (dx / (r.width - LABEL)) * span, (cap?.overview.length ?? 0) - span));
        view = { a, b: a + span };
      }
    }
    draw();
  }
  function up(e: PointerEvent): void {
    if (drag && !drag.moved && e.clientX - canvas!.getBoundingClientRect().left > LABEL) {
      const s = Math.round(sampleAt(e.clientX));
      if (e.shiftKey) markB = s;
      else markA = s;
      draw();
    }
    drag = null;
  }

  function zoom(f: number): void {
    if (!cap) return;
    const mid = (view.a + view.b) / 2;
    const span = Math.min(cap.overview.length, Math.max(8, (view.b - view.a) * f));
    const a = Math.max(0, Math.min(mid - span / 2, cap.overview.length - span));
    view = { a, b: a + span };
    draw();
  }

  onMount(() => {
    const ro = new ResizeObserver(() => draw());
    if (canvas) ro.observe(canvas);
    return () => ro.disconnect();
  });
</script>

<div class="logic">
  <div class="row">
    <input class="grow mono" placeholder="captures/run.vcd · .sr · .csv (project path)" bind:value={path} aria-label="Capture path" />
    {#if path.trim().toLowerCase().endsWith(".csv")}<input class="num" placeholder="rate Hz" bind:value={rate} title="Sample rate, if the CSV has no time column" />{/if}
    <button onclick={open} disabled={busy || !path.trim()}>Open</button>
    <button class="ghost" onclick={demo} disabled={busy} title="UART, I2C, SPI and CAN example signals">Demo signals</button>
    <button class="ghost" class:on={showCapture} onclick={() => (showCapture = !showCapture)}>Capture…</button>
  </div>
  {#if showCapture}
    <div class="row card">
      <label class="small">driver <input class="mid mono" bind:value={sr.driver} /></label>
      <label class="small">rate <input class="num mono" bind:value={sr.rate} /></label>
      <label class="small">samples <input class="mid mono" bind:value={sr.samples} /></label>
      <label class="small">channels <input class="mid mono" placeholder="D0,D1" bind:value={sr.channels} /></label>
      <button onclick={scan} disabled={busy}>Scan</button>
      <button class="primary" onclick={capture} disabled={busy}>{busy ? "Capturing…" : "Capture"}</button>
      {#if devices.length}<div class="small faint devs">{devices.join(" · ")}</div>{/if}
      <div class="small faint devs">Runs <span class="mono">sigrok-cli</span> as a separate program and saves the capture to <span class="mono">captures/</span>.</div>
    </div>
  {/if}

  {#if cap}
    <div class="row small">
      <span class="mono">{cap.path ?? "demo"}</span>
      <span class="faint">{cap.overview.channels.length} ch · {(cap.overview.samplerate / 1e6).toPrecision(4)} MS/s · {fmtTime(cap.overview.length / sps)}</span>
      <span class="spacer"></span>
      <span class="faint mono">view {fmtTime((view.b - view.a) / sps)}</span>
      {#if markA != null && markB != null}<span class="mono">Δ {fmtTime(Math.abs(markB - markA) / sps)} ({(sps / Math.max(1, Math.abs(markB - markA))).toPrecision(4)} Hz)</span>{/if}
      <button class="ghost tiny" onclick={() => zoom(0.5)}>+</button>
      <button class="ghost tiny" onclick={() => zoom(2)}>−</button>
      <button class="ghost tiny" onclick={() => cap && ((view = { a: 0, b: cap.overview.length }), draw())}>Fit</button>
    </div>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <canvas bind:this={canvas} class="wave" onwheel={onWheel} onpointerdown={down} onpointermove={move} onpointerup={up} onpointerleave={() => ((hoverX = null), draw())}></canvas>
    <p class="small faint">Wheel to zoom, drag or Shift+wheel to pan. Click sets marker A, Shift+click marker B.</p>

    <div class="row">
      {#each decoders as dec, i (i)}
        <span class="chip small">{describe(dec.d, names)} <button class="ghost tiny" onclick={() => (decoders.splice(i, 1), requestAnimationFrame(draw))} aria-label="Remove decoder">✕</button></span>
      {/each}
      <select bind:value={adding} aria-label="Add decoder">
        <option value="">+ Decoder…</option>
        <option value="uart">UART</option>
        <option value="i2c">I2C</option>
        <option value="spi">SPI</option>
        <option value="can">CAN</option>
      </select>
      {#if decoders.length}<button class="ghost" onclick={exportCsv} disabled={busy}>Export CSV</button>{/if}
    </div>
    {#if adding}
      {#snippet pick(label: string, key: "ch" | "ch2" | "ch3" | "cs", optional = false)}
        <label class="small">{label} <select bind:value={form[key]} aria-label={label}>{#if optional}<option value={-1}>–</option>{/if}{#each names as n, i (i)}<option value={i}>{n}</option>{/each}</select></label>
      {/snippet}
      <div class="row card">
        {#if adding === "uart"}
          {@render pick("RX/TX", "ch")}
          <label class="small">baud <input class="num" bind:value={form.baud} aria-label="baud" /></label>
          <label class="small">bits <input class="tinyn" bind:value={form.bits} /></label>
          <label class="small">parity <select bind:value={form.parity}><option value="none">none</option><option value="even">even</option><option value="odd">odd</option></select></label>
        {:else if adding === "i2c"}
          {@render pick("SDA", "ch")}
          {@render pick("SCL", "ch2")}
        {:else if adding === "spi"}
          {@render pick("SCK", "ch")}
          {@render pick("MOSI", "ch2", true)}
          {@render pick("MISO", "ch3", true)}
          {@render pick("CS", "cs", true)}
          <label class="small"><input type="checkbox" bind:checked={form.cpol} />CPOL</label>
          <label class="small"><input type="checkbox" bind:checked={form.cpha} />CPHA</label>
          <label class="small">bits <input class="tinyn" bind:value={form.bits} /></label>
        {:else if adding === "can"}
          {@render pick("CAN RX", "ch")}
          <label class="small">bit/s <input class="mid" bind:value={form.bitrate} aria-label="bitrate" /></label>
        {/if}
        <button class="primary" onclick={addDecoder} disabled={busy}>Decode</button>
      </div>
    {/if}
  {:else}
    <p class="faint small">Open a VCD, sigrok <span class="mono">.sr</span> or CSV capture from the project, capture from a sigrok-supported analyzer, or load the demo signals to try the decoders.</p>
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
    min-width: 200px;
  }
  .num {
    width: 80px;
  }
  .mid {
    width: 110px;
  }
  .tinyn {
    width: 36px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .tiny {
    min-height: 0;
    padding: 0 5px;
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px 8px;
    background: var(--panel-2);
  }
  .devs {
    width: 100%;
  }
  .wave {
    width: 100%;
    display: block;
    border: 1px solid var(--border);
    cursor: crosshair;
    touch-action: none;
  }
  .chip {
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 0 0 0 8px;
  }
  .on {
    color: var(--amber);
  }
</style>
