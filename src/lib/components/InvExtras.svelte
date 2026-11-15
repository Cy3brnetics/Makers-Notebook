<script lang="ts">
  import { onMount } from "svelte";
  import { invApi, money, qty, type Alerts, type EventKind, type ScrapStat, type Spool, type WebhookView } from "../invapi";
  import { app, errorText, toast } from "../state.svelte";

  // Spools, alerts, scrap analytics, bench counting tools, webhooks and export.
  let { onchange }: { onchange: () => void } = $props();

  let spools = $state<Spool[]>([]);
  let alerts = $state<Alerts | null>(null);
  let scrap = $state<ScrapStat[]>([]);
  let hooks = $state<WebhookView[]>([]);
  let busy = $state(false);

  let sp = $state({ material: "PLA", brand: "", color_name: "", color_hex: "", initial_g: 1000, tare_g: null as number | null, nfc_uid: "", location: "" });
  let tape = $state({ length: 100, pkg: "0603", pitch: null as number | null, out: "" });
  let scale = $state({ sample: 0, n: 10, total: 0, tare: 0, res: 0.1, out: "" });
  let hook = $state({ url: "", secret: "", events: ["low_stock_alert"] as EventKind[] });
  const ALL: EventKind[] = ["stock_changed", "low_stock_alert", "bom_reserved", "part_scanned", "spool_depleted", "cycle_count_mismatch"];

  async function guard(f: () => Promise<unknown>, ok?: string): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
      if (ok) toast(ok, "ok", 1800);
    } catch (e) {
      toast(errorText(e), "error", 7000);
    } finally {
      busy = false;
    }
  }

  async function load(): Promise<void> {
    [spools, alerts, scrap, hooks] = await Promise.all([invApi.spools(), invApi.alerts(), invApi.scrapStats(), invApi.webhooks()]).catch(() => [[], null, [], []] as const as [Spool[], null, ScrapStat[], WebhookView[]]);
  }

  const addSpool = () =>
    guard(async () => {
      const b = (s: string) => s.trim() || null;
      await invApi.spoolAdd({ material: sp.material, brand: b(sp.brand), color_name: b(sp.color_name), color_hex: b(sp.color_hex), initial_g: sp.initial_g, tare_g: sp.tare_g, nfc_uid: b(sp.nfc_uid), location: b(sp.location) });
      await load();
    }, "Spool added");

  const spoolAct = (s: Spool, action: "deduct" | "weigh" | "slot") =>
    guard(async () => {
      const q = action === "slot" ? prompt("Slot (AMS1-1, MMU-3); empty to unload:", s.slot ?? "") : prompt(action === "weigh" ? "Gross weight on the scale (g):" : "Grams used:", "");
      if (q === null) return;
      await invApi.spoolUpdate(s.id, action, action === "slot" ? null : Number(q), action === "slot" ? q : null);
      await load();
    });

  const calcTape = () =>
    guard(async () => {
      const r = await invApi.calcTape(tape.length, tape.pkg, tape.pitch);
      tape.out = `${r.count} parts (${r.pitch_mm} mm pitch)`;
    });

  const calcScale = () =>
    guard(async () => {
      const r = await invApi.calcScale(scale.sample, scale.n, scale.total, scale.tare, scale.res);
      scale.out = `${r.count} pieces (±${Math.ceil(r.uncertainty)}), ${r.piece_g.toFixed(4)} g each`;
    });

  const addHook = () =>
    guard(async () => {
      await invApi.webhookAdd(hook.url, hook.secret, hook.events);
      hook.url = hook.secret = "";
      await load();
    }, "Webhook added");

  const testHook = (id: number) => guard(async () => toast(`Test delivery: HTTP ${await invApi.webhookTest(id)}`, "info"));

  const exportSnap = () =>
    guard(async () => {
      const p = await invApi.exportJson("inventory/stockroom.json");
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      toast(`Stockroom snapshot written to ${p}`, "ok");
    });

  function randomSecret(): void {
    const b = crypto.getRandomValues(new Uint8Array(24));
    hook.secret = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
  }

  onMount(load);
</script>

<h5>Alerts</h5>
{#if alerts}
  {#each alerts.low as r (r.part.id)}<div class="small amber">Low: {r.part.sku} {qty(r.on_hand)} on hand (reorder below {qty(r.part.min_stock)})</div>{/each}
  {#each alerts.msl as m (m.lot_id)}<div class="small" class:bad={m.state === "expired"} class:amber={m.state === "warning"}>MSL {m.level}: {m.sku} lot {m.lot_id}, {m.remaining_h != null ? `${m.remaining_h.toFixed(0)} h floor life left` : ""}{m.state === "expired" ? " (bake before reflow)" : ""}</div>{/each}
  {#each alerts.expiring as x (x.lot_id)}<div class="small" class:bad={x.expired}>{x.expired ? "Expired" : `Expires in ${x.days_left.toFixed(0)} days`}: {x.sku} lot {x.lot_id}</div>{/each}
  {#if !alerts.low.length && !alerts.msl.length && !alerts.expiring.length}<div class="small faint">Nothing low, open or expiring.</div>{/if}
{/if}

<h5>Spools</h5>
<table class="t">
  <tbody>
    {#each spools as s (s.id)}
      <tr>
        <td><span class="sw" style:background={s.color_hex ?? "transparent"}></span> {s.material} {s.brand ?? ""} {s.color_name ?? ""}</td>
        <td class:bad={s.remaining_g < 50}>{qty(Math.round(s.remaining_g))} / {qty(s.initial_g)} g</td>
        <td class="small">{s.slot ? `slot ${s.slot}` : (s.location ?? "")}{s.nfc_uid ? " · NFC" : ""}</td>
        <td><button class="ghost tiny" onclick={() => spoolAct(s, "deduct")}>use</button><button class="ghost tiny" onclick={() => spoolAct(s, "weigh")} disabled={s.tare_g == null}>weigh</button><button class="ghost tiny" onclick={() => spoolAct(s, "slot")}>slot</button></td>
      </tr>
    {:else}<tr><td class="faint small">No spools.</td></tr>{/each}
  </tbody>
</table>
<div class="row small">
  <input bind:value={sp.material} class="s" aria-label="Material" /> <input bind:value={sp.brand} placeholder="brand" class="s" /> <input bind:value={sp.color_name} placeholder="colour" class="s" />
  <input bind:value={sp.color_hex} placeholder="#RRGGBB" class="s" /> <input type="number" bind:value={sp.initial_g} class="n" aria-label="Initial grams" />g
  tare <input type="number" bind:value={sp.tare_g} class="n" aria-label="Tare grams" /> <input bind:value={sp.nfc_uid} placeholder="NFC UID" class="s" />
  <button onclick={addSpool} disabled={busy}>Add spool</button>
</div>

<h5>Counting tools</h5>
<div class="row small">
  Cut tape <input type="number" bind:value={tape.length} class="n" aria-label="Tape length mm" /> mm of <input bind:value={tape.pkg} class="s" aria-label="Package" />
  pitch <input type="number" bind:value={tape.pitch} class="n" placeholder="auto" aria-label="Pitch mm" /> <button onclick={calcTape}>Count</button> <b>{tape.out}</b>
</div>
<div class="row small">
  Scale: sample <input type="number" bind:value={scale.sample} class="n" aria-label="Sample grams" /> g of <input type="number" bind:value={scale.n} class="n" aria-label="Sample count" /> pcs, total
  <input type="number" bind:value={scale.total} class="n" aria-label="Total grams" /> g, tare <input type="number" bind:value={scale.tare} class="n" aria-label="Tare grams" />, step
  <input type="number" bind:value={scale.res} class="n" aria-label="Scale resolution" /> <button onclick={calcScale}>Count</button> <b>{scale.out}</b>
</div>

<h5>Scrap and yield</h5>
{#each scrap as s (s.sku)}<div class="small">{s.sku}: {qty(s.scrapped)} scrapped vs {qty(s.used_in_builds)} built in ({(s.failure_rate * 100).toFixed(1)}%), {money(s.cost)} · {s.causes.map(([c, n]) => `${c} ${qty(n)}`).join(", ")}</div>{:else}<div class="small faint">No scrap recorded.</div>{/each}

<h5>Webhooks</h5>
{#each hooks as h (h.id)}
  <div class="row small">
    <span class="mono">{h.url}</span> <span class="faint">{h.events.join(", ")} · secret {h.secret}</span>
    <button class="ghost tiny" onclick={() => guard(async () => { await invApi.webhookSet(h.id, !h.enabled); await load(); })}>{h.enabled ? "disable" : "enable"}</button>
    <button class="ghost tiny" onclick={() => testHook(h.id)}>test</button>
    <button class="ghost tiny" onclick={() => guard(async () => { await invApi.webhookSet(h.id, null, true); await load(); })}>delete</button>
  </div>
{/each}
<div class="row small">
  <input bind:value={hook.url} placeholder="https://… (Home Assistant, n8n, Node-RED)" class="url" aria-label="Webhook URL" />
  <input bind:value={hook.secret} placeholder="HMAC secret (16+ chars)" class="s" aria-label="Webhook secret" /> <button class="ghost tiny" onclick={randomSecret}>generate</button>
</div>
<div class="row small">
  {#each ALL as k (k)}<label><input type="checkbox" checked={hook.events.includes(k)} onchange={(e) => (hook.events = e.currentTarget.checked ? [...hook.events, k] : hook.events.filter((x) => x !== k))} /> {k}</label>{/each}
  <button onclick={addHook} disabled={busy || !hook.url}>Add webhook</button>
</div>
<p class="hint">Each POST carries <span class="mono">X-Maker-Signature: sha256=…</span> (HMAC-SHA256 of the body) and is retried after 1 s, 5 s, 30 s, 2 min and 10 min. The inbound listener and WebSocket stream are not built yet.</p>

<h5>Backup</h5>
<div class="row"><button class="ghost" onclick={exportSnap} disabled={busy || !app.project}>Write JSON snapshot to inventory/stockroom.json</button></div>
<button class="ghost" onclick={() => { void load(); onchange(); }}>⟳</button>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .n {
    width: 64px;
  }
  .s {
    width: 96px;
  }
  .url {
    flex: 1;
  }
  .sw {
    display: inline-block;
    width: 10px;
    height: 10px;
    border: 1px solid var(--border);
  }
  .t {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  .t td {
    padding: 2px 4px;
    border-bottom: 1px solid var(--border);
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  .small {
    font-size: 11px;
  }
  h5 {
    margin: 10px 0 2px;
  }
</style>
