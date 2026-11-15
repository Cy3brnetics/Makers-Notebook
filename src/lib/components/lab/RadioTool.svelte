<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { errorText, toast } from "../../state.svelte";

  // Radio programmer: edit a codeplug (channel list) as a grid, open/save
  // JSON or CHIRP CSV, check and adapt it for a target radio, and read a
  // Quansheng UV-K5 over its cable (read only).
  interface Channel { number: number; name: string; rx_hz: number; duplex: string; offset_hz: number; mode: string; tx_tone: number | null; rx_tone: number | null; dcs: number | null; power: string; skip: boolean; comment: string }
  interface Codeplug { format: number; name: string; radio: string; channels: Channel[] }
  interface Issue { channel: number; level: "error" | "warn"; message: string }
  interface Profile { id: string; name: string; channels: number; name_len: number }
  const TONES = [67.0, 69.3, 71.9, 74.4, 77.0, 79.7, 82.5, 85.4, 88.5, 91.5, 94.8, 97.4, 100.0, 103.5, 107.2, 110.9, 114.8, 118.8, 123.0, 127.3, 131.8, 136.5, 141.3, 146.2, 150.0, 151.4, 156.7, 159.8, 162.2, 165.5, 167.9, 171.3, 173.8, 177.3, 179.9, 183.5, 186.2, 189.9, 192.8, 196.6, 199.5, 203.5, 206.5, 210.7, 218.1, 225.7, 229.1, 233.6, 241.8, 250.3];

  let path = $state("radio/channels.maker-radio-codeplug.json");
  let cp = $state<Codeplug>({ format: 1, name: "channels", radio: "", channels: [] });
  let issues = $state<Issue[]>([]);
  let profiles = $state<Profile[]>([]);
  let target = $state("baofeng-uv5r");
  let preview = $state<{ codeplug: Codeplug; issues: Issue[] } | null>(null);
  let port = $state("");
  let progress = $state<number | null>(null);
  let busy = $state(false);

  onMount(() => {
    invoke<Profile[]>("radio_profiles").then((p) => (profiles = p));
    const u = listen<number>("radio://progress", (e) => (progress = e.payload));
    return () => void u.then((f) => f());
  });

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

  const open = () => guard(async () => { const r = await invoke<{ codeplug: Codeplug; issues: Issue[] }>("codeplug_load", { path: path.trim() }); cp = r.codeplug; issues = r.issues; preview = null; });
  const save = (as?: string) => guard(async () => { const p = as ?? path.trim(); const r = await invoke<{ issues: Issue[] }>("codeplug_save", { path: p, codeplug: cp }); issues = r.issues; toast(`Saved ${p}`, "ok"); });
  const check = () => guard(async () => (preview = await invoke("codeplug_check", { codeplug: cp, profile: target })));
  const apply = () => { if (preview) { cp = preview.codeplug; issues = []; preview = null; toast("Adapted for the radio", "ok"); } };
  const readK5 = () => guard(async () => {
    progress = 0;
    const r = await invoke<{ version: string; image: string; codeplug: Codeplug }>("uvk5_read", { port: port.trim() });
    cp = r.codeplug;
    progress = null;
    toast(`Read ${r.codeplug.channels.length} channels from firmware ${r.version}; image saved to ${r.image}`, "ok", 8000);
  }).finally(() => (progress = null));

  function add(): void {
    const n = Math.max(0, ...cp.channels.map((c) => c.number)) + 1;
    cp.channels.push({ number: n, name: "", rx_hz: 146_520_000, duplex: "", offset_hz: 0, mode: "FM", tx_tone: null, rx_tone: null, dcs: null, power: "High", skip: false, comment: "" });
  }

  const mhz = (hz: number) => (hz / 1e6).toFixed(5).replace(/0+$/, "").replace(/\.$/, ".0");
  const setMhz = (c: Channel, k: "rx_hz" | "offset_hz", v: string) => { const n = Number(v); if (Number.isFinite(n)) c[k] = Math.round(n * 1e6); };
  const toneOf = (c: Channel) => (c.dcs != null ? `D${c.dcs}` : c.rx_tone != null ? `T${c.rx_tone}` : c.tx_tone != null ? `E${c.tx_tone}` : "");
  function setTone(c: Channel, v: string): void {
    c.tx_tone = c.rx_tone = c.dcs = null;
    if (v.startsWith("E")) c.tx_tone = Number(v.slice(1));
    else if (v.startsWith("T")) c.tx_tone = c.rx_tone = Number(v.slice(1));
  }
  const issueFor = (n: number) => [...issues, ...(preview?.issues ?? [])].filter((i) => i.channel === n);
</script>

<div class="radio">
  <div class="row">
    <input class="grow mono" bind:value={path} aria-label="Codeplug path" />
    <button onclick={open} disabled={busy}>Open</button>
    <button onclick={() => save()} disabled={busy}>Save</button>
    <button class="ghost" onclick={() => save(path.replace(/\.(json|maker-radio-codeplug\.json)$/i, "") + ".csv")} disabled={busy} title="CHIRP-compatible CSV">Export CHIRP CSV</button>
  </div>
  <p class="small faint">Opens <span class="mono">.json</span> codeplugs or CHIRP / RepeaterBook CSV exports.</p>

  <table class="small grid">
    <thead><tr><th>#</th><th>name</th><th>RX MHz</th><th>duplex</th><th>offset / TX MHz</th><th>mode</th><th>tone</th><th>power</th><th>skip</th><th>comment</th><th></th></tr></thead>
    <tbody>
      {#each cp.channels as c, i (i)}
        <tr data-ch={c.number} class:bad={issueFor(c.number).some((x) => x.level === "error")}>
          <td><input class="n" type="number" bind:value={c.number} /></td>
          <td><input class="name" bind:value={c.name} aria-label="Name {c.number}" /></td>
          <td><input class="f mono" value={mhz(c.rx_hz)} onchange={(e) => setMhz(c, "rx_hz", e.currentTarget.value)} aria-label="RX {c.number}" /></td>
          <td><select bind:value={c.duplex}><option value="">simplex</option><option value="+">+</option><option value="-">−</option><option value="split">split</option><option value="off">RX only</option></select></td>
          <td><input class="f mono" value={mhz(c.offset_hz)} onchange={(e) => setMhz(c, "offset_hz", e.currentTarget.value)} disabled={!c.duplex || c.duplex === "off"} /></td>
          <td><select bind:value={c.mode}>{#each ["FM", "NFM", "AM", "DMR", "DV"] as m (m)}<option>{m}</option>{/each}</select></td>
          <td><select value={toneOf(c)} onchange={(e) => setTone(c, e.currentTarget.value)}><option value="">none</option>{#each TONES as t (t)}<option value="E{t}">TX {t}</option>{/each}{#each TONES as t (t)}<option value="T{t}">TSQL {t}</option>{/each}{#if c.dcs != null}<option value="D{c.dcs}">DCS {c.dcs}</option>{/if}</select></td>
          <td><input class="p" bind:value={c.power} /></td>
          <td><input type="checkbox" bind:checked={c.skip} /></td>
          <td><input class="cm" bind:value={c.comment} /></td>
          <td><button class="ghost tiny" onclick={() => cp.channels.splice(i, 1)} aria-label="Delete channel">✕</button></td>
        </tr>
        {#each issueFor(c.number) as x, k (k)}<tr class="issue {x.level}"><td></td><td colspan="10">{x.message}</td></tr>{/each}
      {/each}
    </tbody>
  </table>
  <button class="ghost" onclick={add}>+ Channel</button>

  <section class="card">
    <h4>Target radio</h4>
    <div class="row">
      <select bind:value={target} aria-label="Target radio">{#each profiles as p (p.id)}<option value={p.id}>{p.name} ({p.channels} ch, {p.name_len}-char names)</option>{/each}</select>
      <button onclick={check} disabled={busy}>Check for this radio</button>
      {#if preview}<span class="small" data-issues={preview.issues.length}>{preview.issues.length ? `${preview.issues.filter((i) => i.level === "error").length} won't fit, ${preview.issues.filter((i) => i.level === "warn").length} will change` : "Everything fits."}</span>{#if preview.issues.length}<button class="primary" onclick={apply}>Apply changes</button>{/if}{/if}
    </div>
  </section>

  <section class="card">
    <h4>Quansheng UV-K5 / K6 (read only)</h4>
    <div class="row">
      <input class="mid mono" placeholder="/dev/ttyUSB0" bind:value={port} aria-label="Radio port" />
      <button onclick={readK5} disabled={busy || !port.trim()}>Read from radio</button>
      {#if progress != null}<span class="small mono">{Math.round(progress * 100)} %</span>{/if}
    </div>
    <p class="small faint">Downloads the radio's memory with the programming cable and loads its channels here; the raw image is saved in <span class="mono">radio/</span>. Writing to radios and firmware flashing are not built yet. The channel layout is decoded from community documentation and has not been checked against every firmware, so compare with your radio.</p>
  </section>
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
  .mid {
    width: 160px;
  }
  .small {
    font-size: 11px;
  }
  .grid {
    border-collapse: collapse;
    width: 100%;
  }
  .grid td,
  .grid th {
    padding: 1px 3px;
    text-align: left;
    border-bottom: 1px solid var(--border);
  }
  .grid input:not([type="checkbox"]),
  .grid select {
    min-height: 0;
    height: 22px;
    font-size: 11px;
  }
  .n {
    width: 48px;
  }
  .name {
    width: 100px;
  }
  .f {
    width: 82px;
  }
  .p {
    width: 50px;
  }
  .cm {
    width: 110px;
  }
  tr.bad td {
    background: color-mix(in srgb, var(--red) 10%, transparent);
  }
  tr.issue td {
    font-size: 10px;
    padding-left: 8px;
  }
  tr.issue.error td {
    color: var(--red);
  }
  tr.issue.warn td {
    color: var(--amber);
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
  button.tiny {
    min-height: 0;
    padding: 0 4px;
  }
</style>
