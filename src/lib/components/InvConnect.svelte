<script lang="ts">
  import { onMount } from "svelte";
  import { ioApi, type Integrations } from "../invapi";
  import { errorText, toast } from "../state.svelte";

  // Connections (Phase 9): distributor keys, Spoolman, InvenTree, PartKeepr,
  // WLED pick-to-light, the local API, and bench devices (scale, NFC reader).
  let { onchange }: { onchange: () => void } = $props();
  let s = $state<Integrations | null>(null);
  let f = $state({ mouser_key: "", nexar_client_id: "", nexar_client_secret: "", spoolman_url: "", inventree_url: "", inventree_token: "", wled_host: "", api_port: 7319, api_lan: false });
  let pkPath = $state("");
  let scale = $state({ port: "/dev/ttyUSB0", baud: 9600, command: "" });
  let lastWeight = $state<string | null>(null);
  let lastTag = $state<string | null>(null);
  let busy = $state(false);

  async function guard(fn: () => Promise<unknown>, ok?: string): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await fn();
      if (ok) toast(ok, "ok", 3000);
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = false;
    }
  }

  function fill(x: Integrations): void {
    s = x;
    f = { ...f, spoolman_url: x.spoolman_url ?? "", inventree_url: x.inventree_url ?? "", wled_host: x.wled_host ?? "", api_port: x.api_port, api_lan: x.api_lan, mouser_key: "", nexar_client_id: "", nexar_client_secret: "", inventree_token: "" };
  }

  /** Save non-secret fields always, secrets only when typed. */
  async function persist(): Promise<void> {
      const patch: Record<string, unknown> = { spoolman_url: f.spoolman_url, inventree_url: f.inventree_url, wled_host: f.wled_host, api_port: Number(f.api_port), api_lan: f.api_lan };
      for (const k of ["mouser_key", "nexar_client_id", "nexar_client_secret", "inventree_token"] as const) if (f[k].trim()) patch[k] = f[k];
      fill(await ioApi.setIntegrations(patch));
  }
  const save = () => guard(persist, "Saved");

  const clearSecret = (k: string) => guard(async () => fill(await ioApi.setIntegrations({ [k]: "" })), "Removed");

  onMount(() => void ioApi.integrations().then(fill).catch(() => {}));
</script>

{#if s}
  <h5>Distributor prices</h5>
  <div class="form">
    <label class="field"><span>Mouser API key</span><input type="password" bind:value={f.mouser_key} autocomplete="off" placeholder={s.mouser ? "(stored; type to replace)" : "Search API key"} /></label>
    <label class="field"><span>Nexar client id</span><input bind:value={f.nexar_client_id} placeholder={s.nexar ? "(stored)" : "Octopart / Nexar app"} /></label>
    <label class="field"><span>Nexar client secret</span><input type="password" bind:value={f.nexar_client_secret} autocomplete="off" placeholder={s.nexar ? "(stored)" : ""} /></label>
  </div>
  <div class="row small">
    {#if s.mouser}<button class="ghost tiny" onclick={() => clearSecret("mouser_key")}>forget Mouser key</button>{/if}
    {#if s.nexar}<button class="ghost tiny" onclick={() => { void clearSecret("nexar_client_id"); void clearSecret("nexar_client_secret"); }}>forget Nexar keys</button>{/if}
    <span class="faint">Prices are fetched only when you press "Prices" on a part.</span>
  </div>

  <h5>Spoolman</h5>
  <div class="row small">
    <input class="mono grow" bind:value={f.spoolman_url} placeholder="http://spoolman.local:7912" aria-label="Spoolman address" />
    <button onclick={() => guard(async () => { await persist(); const r = await ioApi.spoolmanImport(); toast(`Spoolman: ${r.added} added, ${r.updated} updated, ${r.skipped_archived} archived skipped`, "ok", 6000); onchange(); })} disabled={busy || !f.spoolman_url.trim()}>Import spools</button>
  </div>
  <p class="hint">Imported spools stay linked: filament you deduct here (by hand or after a print) is reported to Spoolman.</p>

  <h5>InvenTree</h5>
  <div class="row small">
    <input class="mono grow" bind:value={f.inventree_url} placeholder="https://inventree.example" aria-label="InvenTree address" />
    <input type="password" bind:value={f.inventree_token} placeholder={s.inventree_token ? "(token stored)" : "API token"} aria-label="InvenTree token" autocomplete="off" />
  </div>
  <div class="row small">
    <button onclick={() => guard(async () => { await persist(); const r = await ioApi.inventreePull(null); toast(`InvenTree: ${r.added} parts added, ${r.linked} already here${r.differences.length ? `, ${r.differences.length} with different counts` : ""}`, "ok", 8000); onchange(); })} disabled={busy || !f.inventree_url.trim()}>Pull parts</button>
    <button onclick={() => guard(async () => { const r = await ioApi.inventreePush(); toast(`InvenTree: ${r.pushed} counts pushed${r.skipped.length ? `, ${r.skipped.length} skipped (not exactly one stock item)` : ""}`, "ok", 8000); })} disabled={busy || !s.inventree_url}>Push counts</button>
  </div>

  <h5>PartKeepr import</h5>
  <div class="row small">
    <input class="mono grow" bind:value={pkPath} placeholder="partkeepr-export.csv in the project" aria-label="PartKeepr CSV" />
    <button onclick={() => guard(async () => { const r = await ioApi.partkeeprImport(pkPath); toast(`PartKeepr: ${r.added} added, ${r.already_present} already present, ${r.skipped.length} rows skipped`, "ok", 8000); onchange(); })} disabled={busy || !pkPath.trim()}>Import CSV</button>
  </div>

  <h5>Pick-to-light (WLED)</h5>
  <div class="row small">
    <input class="mono grow" bind:value={f.wled_host} placeholder="wled-shelf.local" aria-label="WLED address" />
    <button class="ghost" onclick={() => guard(async () => { await persist(); await ioApi.lightClear(); }, "Lights off")} disabled={busy || !f.wled_host.trim()}>All off</button>
  </div>
  <p class="hint">Give bins an LED index (Storage), then "Light" on a part or a build lights its bins.</p>

  <h5>Local API</h5>
  <div class="row small">
    <label><input type="checkbox" checked={!!s.api_running} onchange={() => guard(async () => fill(await ioApi.apiSet(!s!.api_running, false)))} /> Serve the inventory API</label>
    <input type="number" bind:value={f.api_port} style="width: 6em" aria-label="API port" />
    <label title="Off: only this computer can connect"><input type="checkbox" bind:checked={f.api_lan} onchange={save} /> whole network</label>
  </div>
  {#if s.api_running}
    <div class="small mono">http://{s.api_running}/api/v1/ · token <span class="tok">{s.api_token}</span> <button class="ghost tiny" onclick={() => guard(async () => fill(await ioApi.apiSet(true, true)), "New token")}>new token</button></div>
  {/if}
  <p class="hint">Read-only parts and stock, a WebSocket event stream (<span class="mono">/api/v1/events?token=…</span>) and inbound webhooks (<span class="mono">POST /api/v1/hooks/&lt;name&gt;</span>, published as <span class="mono">on_webhook_receive</span>). Every request needs the token; nothing can change stock or drive hardware through it.</p>

  <h5>Bench devices</h5>
  <div class="row small">
    <input class="mono" bind:value={scale.port} aria-label="Scale port" style="width: 10em" />
    <input type="number" bind:value={scale.baud} aria-label="Scale baud" style="width: 6em" />
    <input class="mono" bind:value={scale.command} placeholder="print cmd (opt.)" aria-label="Scale command" style="width: 8em" />
    <button onclick={() => guard(async () => { const r = await ioApi.scaleRead(scale.port, Number(scale.baud), scale.command || null); lastWeight = `${r.grams.toFixed(3)} g${r.stable ? "" : " (unstable)"}`; })} disabled={busy}>Read scale</button>
    {#if lastWeight}<span class="mono">{lastWeight}</span>{/if}
  </div>
  <div class="row small">
    <button onclick={() => guard(async () => { const r = await ioApi.nfcRead(); lastTag = `${r.uid} on ${r.reader}${r.spool ? " · matches a spool" : ""}`; })} disabled={busy}>Read NFC tag</button>
    {#if lastTag}<span class="mono">{lastTag}</span>{/if}
    <span class="faint">PC/SC readers (ACR122U and similar); Linux needs pcscd.</span>
  </div>

  <div class="row"><button onclick={save} disabled={busy}>Save settings</button><span class="faint small">Stored for this user on this machine (owner-only file), not in the project.</span></div>
{/if}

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
    min-width: 0;
  }
  .form {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 2px 10px;
  }
  .small {
    font-size: 11px;
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  .tok {
    user-select: all;
    color: var(--amber);
  }
  h5 {
    margin: 10px 0 2px;
  }
</style>
