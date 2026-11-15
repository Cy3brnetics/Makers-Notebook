<script lang="ts">
  import { invApi, money, qty, type Receipt, type ReceiveReport, type StockRow } from "../invapi";
  import { ioApi } from "../invapi";
  import { errorText, toast } from "../state.svelte";

  // Receiving: paste or load a packing slip CSV, or scan bag barcodes with a
  // USB scanner (it types into the box; one scan per line).
  let { onchange }: { onchange: () => void } = $props();

  let kind = $state<"barcode" | "csv">("barcode");
  let text = $state("");
  let receipts = $state<Receipt[]>([]);
  let location = $state("Inbox");
  let createMissing = $state(true);
  let report = $state<ReceiveReport | null>(null);
  let lookup = $state("");
  let found = $state<StockRow | null | undefined>(undefined);
  let busy = $state(false);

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

  const parse = () =>
    guard(async () => {
      report = null;
      receipts = await invApi.ingestParse(text, kind);
    });

  const commit = () =>
    guard(async () => {
      report = await invApi.ingestCommit(receipts, location || null, createMissing, kind === "barcode");
      toast(`Received ${report.received.length} line${report.received.length === 1 ? "" : "s"}`, "ok");
      receipts = report.unmatched;
      text = "";
      onchange();
    });

  async function loadFile(e: Event): Promise<void> {
    const f = (e.currentTarget as HTMLInputElement).files?.[0];
    if (!f) return;
    kind = "csv";
    text = await f.text();
    await parse();
  }

  // Barcode images and the webcam: decoded text goes into the scan box like a USB scanner's.
  let imagePath = $state("");
  let video: HTMLVideoElement | undefined = $state();
  let stream = $state<MediaStream | null>(null);

  function addCodes(codes: { text: string }[]): void {
    // Control characters (GS, RS, EOT) are shown as tokens the parser also accepts.
    const lines = codes.map((c) => c.text.replaceAll("\u001d", "<GS>").replaceAll("\u001e", "<RS>").replaceAll("\u0004", "<EOT>"));
    kind = "barcode";
    text = [text.trim(), ...lines].filter(Boolean).join("\n");
    toast(`${codes.length} code${codes.length === 1 ? "" : "s"} read`, "ok", 3000);
  }

  const decodeFile = () => guard(async () => addCodes((await ioApi.decodeImage(imagePath.trim(), null)).codes));

  async function camera(): Promise<void> {
    if (stream) {
      stream.getTracks().forEach((t) => t.stop());
      stream = null;
      return;
    }
    try {
      if (!navigator.mediaDevices?.getUserMedia) throw new Error("this window has no camera access (use a photo of the label instead)");
      stream = await navigator.mediaDevices.getUserMedia({ video: { width: { ideal: 1920 }, height: { ideal: 1080 } } });
      queueMicrotask(() => {
        if (video && stream) {
          video.srcObject = stream;
          void video.play();
        }
      });
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }

  const capture = () =>
    guard(async () => {
      if (!video) return;
      const c = document.createElement("canvas");
      c.width = video.videoWidth;
      c.height = video.videoHeight;
      c.getContext("2d")!.drawImage(video, 0, 0);
      addCodes((await ioApi.decodeImage(null, c.toDataURL("image/png"))).codes);
    });

  const find = () =>
    guard(async () => {
      found = await invApi.scanLookup(lookup);
    });
</script>

<div class="row">
  <button class="ghost" class:on={kind === "barcode"} onclick={() => (kind = "barcode")}>Scan barcodes</button>
  <button class="ghost" class:on={kind === "csv"} onclick={() => (kind = "csv")}>Packing slip CSV</button>
  {#if kind === "csv"}<label class="ghost small">Load file… <input type="file" accept=".csv,text/csv" onchange={loadFile} hidden /></label>{/if}
</div>
<textarea
  class="mono"
  rows="5"
  bind:value={text}
  placeholder={kind === "barcode" ? "Scan DigiKey / Mouser DataMatrix or LCSC QR labels here, one per line." : "Paste a DigiKey, Mouser or LCSC order CSV."}
  aria-label="Receiving input"></textarea>
<div class="row">
  <button onclick={parse} disabled={busy || !text.trim()}>Read</button>
  <span class="spacer"></span>
  <label class="small">into <input bind:value={location} class="loc" aria-label="Receive into location" /></label>
  <label class="small" title="Unknown parts are created with SKU = MPN and category Uncategorized"><input type="checkbox" bind:checked={createMissing} /> create unknown parts</label>
  <button class="primary" onclick={commit} disabled={busy || !receipts.length}>Receive {receipts.length || ""}</button>
</div>

{#if receipts.length}
  <table class="t">
    <thead><tr><th>From</th><th>MPN</th><th>Distributor PN</th><th>Your PN</th><th>Qty</th><th>$/u</th><th>Lot</th></tr></thead>
    <tbody>
      {#each receipts as r, i (i)}
        <tr><td>{r.distributor ?? ""}</td><td class="mono">{r.mpn ?? ""}</td><td class="mono small">{r.distributor_pn ?? ""}</td><td class="mono small">{r.customer_ref ?? ""}</td><td>{qty(r.quantity)}</td><td>{money(r.unit_cost)}</td><td class="small">{[r.lot_code, r.date_code].filter(Boolean).join(" / ")}</td></tr>
      {/each}
    </tbody>
  </table>
{/if}
{#if report}
  <div class="small ok">Received: {report.received.map((r) => `${r.sku} +${qty(r.quantity)}${r.created_part ? " (new part)" : ""}`).join(", ") || "nothing"}</div>
  {#if report.unmatched.length}<div class="small amber">{report.unmatched.length} line(s) matched no part; tick "create unknown parts" or add the parts first.</div>{/if}
{/if}

<h5>Look up a scan</h5>
<div class="row">
  <input class="mono" bind:value={lookup} placeholder="scan or type a SKU, MPN or barcode" onkeydown={(e) => e.key === "Enter" && find()} aria-label="Lookup code" />
  <button onclick={find} disabled={busy || !lookup.trim()}>Find</button>
</div>
{#if found === null}<div class="small bad">No matching part.</div>{:else if found}<div class="small"><b class="mono">{found.part.sku}</b> {found.part.name}: {qty(found.on_hand)} on hand, {qty(found.available)} available{found.locations.length ? ` · ${found.locations.join(", ")}` : ""}</div>{/if}
<h5>From a photo or the camera</h5>
<div class="row">
  <input class="mono" bind:value={imagePath} placeholder="label-photo.jpg in the project" aria-label="Barcode image" />
  <button onclick={decodeFile} disabled={busy || !imagePath.trim()}>Read image</button>
  <button class="ghost" onclick={camera}>{stream ? "Stop camera" : "Camera"}</button>
  {#if stream}<button class="primary" onclick={capture} disabled={busy}>Capture</button>{/if}
</div>
<!-- svelte-ignore a11y_media_has_caption -->
{#if stream}<video bind:this={video} class="cam" muted playsinline></video>{/if}
<p class="hint">DigiKey and Mouser DataMatrix, LCSC QR and 1D codes are decoded on this computer. A USB or Bluetooth barcode scanner also works: it types into the scan box.</p>

<style>
  .cam {
    width: 100%;
    max-height: 300px;
    background: #000;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .row input.mono {
    flex: 1;
  }
  .spacer {
    flex: 1;
  }
  textarea {
    width: 100%;
    box-sizing: border-box;
  }
  .loc {
    width: 140px;
  }
  .t {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  .t th,
  .t td {
    text-align: left;
    padding: 2px 4px;
    border-bottom: 1px solid var(--border);
  }
  .small {
    font-size: 11px;
  }
  button.on {
    color: var(--amber);
  }
  h5 {
    margin: 10px 0 2px;
  }
</style>
