<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../../api";
  import { align, calibrate, diff, fmtLength, focusStack, type Img } from "../../microscope";
  import { errorText, toast } from "../../state.svelte";

  // Microscope studio: live USB microscope (UVC camera) or images from the
  // project; captures; calibrated measurements; focus stacking; golden-
  // sample comparison.
  interface Cap { name: string; img: Img; url: string; pick: boolean }

  let devices = $state<MediaDeviceInfo[]>([]);
  let deviceId = $state("");
  let stream: MediaStream | null = null;
  let video: HTMLVideoElement | undefined = $state();
  let live = $state(false);
  let caps = $state<Cap[]>([]);
  let shown = $state<number | null>(null);
  let canvas: HTMLCanvasElement | undefined = $state();
  let mode = $state<"measure" | "calibrate">("measure");
  let lines = $state<[number, number, number, number][]>([]);
  let drag: [number, number, number, number] | null = $state(null);
  let pxPerMm = $state<number | null>(null);
  let preset = $state("default");
  let presets = $state<Record<string, number>>({});
  let golden = $state<number | null>(null);
  let result = $state<{ changed: number; regions: { x: number; y: number; w: number; h: number }[]; dx: number; dy: number } | null>(null);
  let path = $state("");
  let busy = $state(false);

  const CAL = ".maker/microscope.json";

  onMount(() => {
    api.readFile(CAL).then((f) => { presets = JSON.parse(f.text ?? "{}"); pxPerMm = presets[preset] ?? null; }).catch(() => {});
    navigator.mediaDevices?.enumerateDevices?.().then((d) => (devices = d.filter((x) => x.kind === "videoinput"))).catch(() => {});
    return () => stopCam();
  });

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

  const startCam = () =>
    guard(async () => {
      if (!navigator.mediaDevices?.getUserMedia) throw new Error("this window has no camera access; open images from the project instead");
      stream = await navigator.mediaDevices.getUserMedia({ video: { deviceId: deviceId || undefined, width: { ideal: 1920 }, height: { ideal: 1080 }, frameRate: { ideal: 60 } } });
      live = true;
      shown = null;
      requestAnimationFrame(() => video && ((video.srcObject = stream), void video.play()));
    });

  function stopCam(): void {
    stream?.getTracks().forEach((t) => t.stop());
    stream = null;
    live = false;
  }

  function toImg(src: CanvasImageSource, w: number, h: number): Img {
    const c = new OffscreenCanvas(w, h);
    const ctx = c.getContext("2d")!;
    ctx.drawImage(src, 0, 0, w, h);
    const d = ctx.getImageData(0, 0, w, h);
    return { width: w, height: h, data: d.data };
  }

  function urlOf(im: Img): string {
    const c = document.createElement("canvas");
    c.width = im.width;
    c.height = im.height;
    c.getContext("2d")!.putImageData(new ImageData(new Uint8ClampedArray(im.data), im.width, im.height), 0, 0);
    return c.toDataURL("image/png");
  }

  function add(name: string, img: Img): void {
    caps.push({ name, img, url: urlOf(img), pick: false });
    shown = caps.length - 1;
    lines = [];
    result = null;
    requestAnimationFrame(draw);
  }

  function capture(): void {
    if (!video || !video.videoWidth) return;
    add(`capture ${caps.length + 1}`, toImg(video, video.videoWidth, video.videoHeight));
  }

  const openImage = () =>
    guard(async () => {
      const bytes = await api.readBytes(path.trim());
      const bmp = await createImageBitmap(new Blob([bytes]));
      add(path.trim().split("/").pop() ?? "image", toImg(bmp, bmp.width, bmp.height));
    });

  function draw(): void {
    if (!canvas || shown == null) return;
    const c = caps[shown];
    canvas.width = c.img.width;
    canvas.height = c.img.height;
    const ctx = canvas.getContext("2d")!;
    ctx.putImageData(new ImageData(new Uint8ClampedArray(c.img.data), c.img.width, c.img.height), 0, 0);
    const lw = Math.max(1.5, c.img.width / 600);
    ctx.lineWidth = lw;
    ctx.font = `${Math.max(12, c.img.width / 70)}px Inter, sans-serif`;
    for (const l of [...lines, ...(drag ? [drag] : [])]) {
      ctx.strokeStyle = mode === "calibrate" && l === drag ? "#facc15" : "#22d3ee";
      ctx.beginPath();
      ctx.moveTo(l[0], l[1]);
      ctx.lineTo(l[2], l[3]);
      ctx.stroke();
      const len = Math.hypot(l[2] - l[0], l[3] - l[1]);
      ctx.fillStyle = "#000b";
      const t = fmtLength(len, pxPerMm);
      const x = (l[0] + l[2]) / 2 + 6, y = (l[1] + l[3]) / 2 - 6;
      ctx.fillText(t, x + 1, y + 1);
      ctx.fillStyle = "#22d3ee";
      ctx.fillText(t, x, y);
    }
    if (result) {
      ctx.strokeStyle = "#ff3b3b";
      ctx.lineWidth = lw * 1.5;
      for (const r of result.regions) ctx.strokeRect(r.x, r.y, r.w, r.h);
    }
  }

  $effect(() => {
    void shown;
    void pxPerMm;
    void lines.length;
    requestAnimationFrame(draw);
  });

  function pt(e: PointerEvent): [number, number] {
    const r = canvas!.getBoundingClientRect();
    return [((e.clientX - r.left) / r.width) * canvas!.width, ((e.clientY - r.top) / r.height) * canvas!.height];
  }
  function down(e: PointerEvent): void {
    const [x, y] = pt(e);
    drag = [x, y, x, y];
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent): void {
    if (!drag) return;
    const [x, y] = pt(e);
    drag = [drag[0], drag[1], x, y];
    draw();
  }
  async function up(): Promise<void> {
    if (!drag) return;
    const l = drag;
    drag = null;
    const len = Math.hypot(l[2] - l[0], l[3] - l[1]);
    if (len < 3) return draw();
    if (mode === "calibrate") {
      const mm = Number(prompt(`That line is ${len.toFixed(1)} px. How long is it in mm?`, "1.27"));
      const k = calibrate(len, mm);
      if (!k) return draw();
      pxPerMm = k;
      presets = { ...presets, [preset]: k };
      await api.writeFile(CAL, JSON.stringify(presets, null, 2) + "\n", "utf-8", "lf").catch((e) => toast(errorText(e), "error"));
      toast(`Calibrated "${preset}": ${k.toFixed(2)} px/mm`, "ok");
      mode = "measure";
    } else lines = [...lines, l];
    draw();
  }

  async function savePng(name: string, url: string): Promise<string> {
    const p = `microscope/${name.replace(/[^A-Za-z0-9._-]+/g, "-")}-${new Date().toISOString().replace(/[-:]/g, "").slice(0, 15)}.png`;
    await api.writeBytes(p, url.split(",")[1]);
    return p;
  }

  const stack = () =>
    guard(async () => {
      const sel = caps.filter((c) => c.pick);
      if (sel.length < 2) throw new Error("tick two or more captures (same view, different focus)");
      const out = focusStack(sel.map((c) => c.img));
      add(`stack of ${sel.length}`, out);
      toast(`Saved ${await savePng("stack", caps[caps.length - 1].url)}`, "ok");
    });

  const compare = () =>
    guard(async () => {
      if (golden == null || shown == null || golden === shown) throw new Error("pick a golden sample and show a different capture");
      const g = caps[golden].img, t = caps[shown].img;
      if (g.width !== t.width || g.height !== t.height) throw new Error("golden and test images must be the same size");
      const { dx, dy } = align(g, t, 48);
      const d = diff(g, t, dx, dy);
      result = { changed: d.changed, regions: d.regions, dx, dy };
      add(`diff vs ${caps[golden].name}`, d.overlay);
      result = { changed: d.changed, regions: d.regions, dx, dy };
      requestAnimationFrame(draw);
    });
</script>

<div class="mic">
  <div class="row">
    {#if devices.length}<select bind:value={deviceId} aria-label="Camera">{#each devices as d (d.deviceId)}<option value={d.deviceId}>{d.label || "camera"}</option>{/each}</select>{/if}
    {#if live}
      <button class="primary" onclick={capture}>Capture</button>
      <button onclick={stopCam}>Stop camera</button>
    {:else}
      <button onclick={startCam} disabled={busy}>Start camera</button>
    {/if}
    <input class="grow mono" placeholder="photos/board.jpg (project path)" bind:value={path} aria-label="Image path" />
    <button class="ghost" onclick={openImage} disabled={busy || !path.trim()}>Open image</button>
  </div>
  <div class="row small">
    <button class="ghost" class:on={mode === "measure"} onclick={() => (mode = "measure")}>Measure</button>
    <button class="ghost" class:on={mode === "calibrate"} onclick={() => (mode = "calibrate")} title="Drag along something of known length (a 1.27 mm pin pitch, a ruler)">Calibrate</button>
    <label>preset <input class="mid" list="mic-presets" bind:value={preset} onchange={() => (pxPerMm = presets[preset] ?? null)} aria-label="Calibration preset" /></label>
    <datalist id="mic-presets">{#each Object.keys(presets) as p (p)}<option value={p}></option>{/each}</datalist>
    <span class="faint">{pxPerMm ? `${pxPerMm.toFixed(2)} px/mm` : "not calibrated (lengths in px)"}</span>
    {#if lines.length}<button class="ghost" onclick={() => (lines = [])}>clear lines</button>{/if}
  </div>

  <div class="stage">
    <!-- svelte-ignore a11y_media_has_caption -->
    <video bind:this={video} class:hidden={!live || shown != null} muted playsinline></video>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <canvas bind:this={canvas} class:hidden={shown == null} onpointerdown={down} onpointermove={move} onpointerup={up}></canvas>
    {#if !live && shown == null}<p class="faint small pad">Start a USB microscope (any UVC camera) or open an image.</p>{/if}
  </div>
  {#if live && shown != null}<button class="ghost small" onclick={() => (shown = null)}>Back to live view</button>{/if}

  {#if caps.length}
    <div class="caps">
      {#each caps as c, i (i)}
        <div class="cap" class:sel={shown === i} class:gold={golden === i}>
          <button class="thumb" onclick={() => ((shown = i), (lines = []), (result = null))} title={c.name}><img src={c.url} alt={c.name} /></button>
          <label class="small"><input type="checkbox" bind:checked={c.pick} /> {c.name}</label>
          <div class="row">
            <button class="ghost tiny" onclick={() => (golden = i)}>{golden === i ? "★ golden" : "set golden"}</button>
            <button class="ghost tiny" onclick={() => guard(async () => toast(`Saved ${await savePng(c.name, c.url)}`, "ok"))}>save</button>
          </div>
        </div>
      {/each}
    </div>
    <div class="row">
      <button onclick={stack} disabled={busy}>Focus-stack ticked</button>
      <button onclick={compare} disabled={busy || golden == null}>Compare shown with golden</button>
      {#if result}<span class="small mono" data-changed={result.changed}>{result.regions.length} difference region(s), {result.changed} px changed, offset {result.dx},{result.dy}</span>{/if}
    </div>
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
    width: 110px;
  }
  .small {
    font-size: 11px;
  }
  .on {
    color: var(--amber);
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .stage {
    border: 1px solid var(--border);
    background: #000;
    min-height: 120px;
  }
  .stage video,
  .stage canvas {
    width: 100%;
    display: block;
  }
  .stage canvas {
    cursor: crosshair;
    touch-action: none;
  }
  .hidden {
    display: none !important;
  }
  .pad {
    padding: 12px;
  }
  .caps {
    display: flex;
    gap: 8px;
    overflow-x: auto;
    padding: 6px 0;
  }
  .cap {
    width: 130px;
    flex: none;
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 4px;
  }
  .cap.sel {
    border-color: var(--cyan);
  }
  .cap.gold {
    box-shadow: inset 0 0 0 1px var(--amber);
  }
  .thumb {
    padding: 0;
    border: none;
    width: 100%;
    min-height: 0;
  }
  .thumb img {
    width: 100%;
    display: block;
  }
  button.tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
</style>
