<script lang="ts">
  import { onMount } from "svelte";
  import { invApi, money, qty, type Alternative, type InvInfo, type PartDetail, type PartInput, type StockRow } from "../invapi";
  import { app, errorText, toast , closeColumn } from "../state.svelte";
  import InvBuilds from "./InvBuilds.svelte";
  import InvReceive from "./InvReceive.svelte";
  import InvStorage from "./InvStorage.svelte";
  import InvExtras from "./InvExtras.svelte";
  import InvConnect from "./InvConnect.svelte";
  import { ioApi, type Offer } from "../invapi";
  import { openCad } from "../state.svelte";

  // Stockroom (Phase 9). One database per user by default, shared by every
  // project; see Settings > info line for its path.
  let { index }: { index: number } = $props();

  type Tab = "stock" | "builds" | "receive" | "storage" | "more" | "connect";
  let tab = $state<Tab>("stock");
  let info = $state<InvInfo | null>(null);
  let query = $state("");
  let inStock = $state(false);
  let rows = $state<StockRow[]>([]);
  let selected = $state<string | null>(null);
  let detail = $state<PartDetail | null>(null);
  let alts = $state<Alternative[] | null>(null);
  let editing = $state<PartInput | null>(null);
  let busy = $state(false);

  // Small forms on the detail pane.
  let recvQty = $state(0);
  let recvLoc = $state("");
  let recvCost = $state<number | null>(null);
  let useQty = $state(0);
  let useReason = $state("");
  let scrapCause = $state("");

  async function guard(f: () => Promise<unknown>, ok?: string): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
      if (ok) toast(ok, "ok", 1800);
    } catch (e) {
      toast(errorText(e), "error", 6000);
    } finally {
      busy = false;
    }
  }

  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  function search(): void {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(async () => {
      try {
        rows = await invApi.search(query, inStock);
      } catch (e) {
        toast(errorText(e), "error");
      }
    }, 120);
  }

  async function refresh(): Promise<void> {
    info = await invApi.info().catch(() => null);
    search();
    if (selected) await select(selected);
  }

  async function select(sku: string): Promise<void> {
    if (sku !== selected) offers = null;
    selected = sku;
    alts = null;
    editing = null;
    try {
      detail = await invApi.partGet(sku);
      recvLoc = detail.stock.locations[0] ?? "";
    } catch (e) {
      detail = null;
      toast(errorText(e), "error");
    }
  }

  function newPart(): void {
    selected = null;
    detail = null;
    editing = { sku: "", name: "", category: "Resistor", value: "", package: "" };
  }

  function edit(): void {
    if (!detail) return;
    const p = detail.stock.part;
    editing = {
      sku: p.sku, name: p.name, category: p.category, mpn: p.mpn, manufacturer: p.manufacturer, package: p.package, description: p.description,
      datasheet_url: p.datasheet_url, lifecycle: p.lifecycle, unit_cost: p.unit_cost, min_stock: p.min_stock, msl: p.msl, value: p.value_text,
      tolerance_pct: p.tolerance_pct, voltage_v: p.voltage_v, power_w: p.power_w, dielectric: p.dielectric,
      fastener: p.thread ? `${p.thread}${p.length_mm ? `x${p.length_mm}` : ""}` : null, pin_group: p.pin_group,
    };
  }

  const blank = (v: unknown) => (typeof v === "string" && !v.trim() ? null : v);
  const save = () =>
    guard(async () => {
      if (!editing) return;
      const clean = Object.fromEntries(Object.entries(editing).map(([k, v]) => [k, blank(v)])) as unknown as PartInput;
      const p = await invApi.partUpsert(clean);
      editing = null;
      await select(p.sku);
      search();
    }, "Part saved");

  const receive = () =>
    guard(async () => {
      if (!selected || !(recvQty > 0)) throw "Enter a quantity.";
      await invApi.receive({ sku: selected, quantity: recvQty, location: recvLoc || null, unit_cost: recvCost });
      recvQty = 0;
      await refresh();
    }, "Received");

  const consume = () =>
    guard(async () => {
      if (!selected || !(useQty > 0)) throw "Enter a quantity.";
      await invApi.consume(selected, useQty, useReason);
      useQty = 0;
      await refresh();
    }, "Stock updated");

  const scrap = () =>
    guard(async () => {
      if (!selected || !(useQty > 0)) throw "Enter the quantity damaged.";
      const c = await invApi.scrap(selected, useQty, scrapCause, useReason || null);
      toast(`Scrap recorded (${money(c)})`, "info");
      useQty = 0;
      await refresh();
    });

  const setLot = (id: number, current: number) =>
    guard(async () => {
      const v = prompt("Counted quantity in this lot:", String(current));
      if (v === null) return;
      await invApi.lotSet(id, Number(v));
      await refresh();
    });

  const moveLot = (id: number, current: number) =>
    guard(async () => {
      const to = prompt("Move to location (path):", recvLoc);
      if (!to) return;
      const n = prompt("How many?", String(current));
      if (n === null) return;
      await invApi.lotMove(id, Number(n), to);
      await refresh();
    });

  const mslAction = (lot: number, action: "open" | "reseal" | "bake") =>
    guard(async () => {
      if (action === "bake") {
        const t = prompt("Bake temperature (°C):", "125");
        const h = prompt("Hours:", "24");
        if (!t || !h) return;
        await invApi.msl(lot, "bake", Number(t), Number(h));
      } else await invApi.msl(lot, action);
      await refresh();
    });

  const findAlts = () =>
    guard(async () => {
      if (!detail) return;
      alts = await invApi.alternatives(detail.stock.part.sku, 1);
    });

  const remove = () =>
    guard(async () => {
      if (!selected || !confirm(`Delete ${selected}? Only parts without stock or history can be deleted.`)) return;
      await invApi.partDelete(selected);
      selected = null;
      detail = null;
      search();
    }, "Deleted");

  let offers = $state<Offer[] | null>(null);
  let offerErrors = $state<string[]>([]);
  const prices = () =>
    guard(async () => {
      const r = await ioApi.sourcing(selected!);
      offers = r.offers;
      offerErrors = r.errors;
    });
  const useOffer = (o: Offer) =>
    guard(async () => {
      const at = Math.max(o.moq ?? 1, detail?.stock.part.min_stock ?? 1);
      const p = o.breaks.filter(([q]) => q <= at).pop()?.[1] ?? o.breaks[0]?.[1] ?? null;
      await ioApi.sourcingApply(selected!, o.lifecycle === "unknown" ? null : o.lifecycle, o.datasheet, p);
      await select(selected!);
    }, "Part updated from the offer");

  async function makeLabel(kind: "tape" | "gridfinity"): Promise<void> {
    if (!selected) return;
    await guard(async () => {
      const svg = await invApi.label(selected!, kind, kind === "tape" ? 12 : null, kind === "gridfinity" ? 1 : null);
      const path = `labels/${selected!.replace(/[^\w.-]+/g, "_")}-${kind}.svg`;
      const { api } = await import("../api");
      await api.writeFile(path, svg, "utf-8", "lf");
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      toast(`Label written to ${path}`, "ok");
    });
  }

  const date = (ms: number | null) => (ms ? new Date(ms).toLocaleDateString() : "");

  onMount(() => {
    void refresh();
    const onFocus = () => void refresh();
    window.addEventListener("mn:inventory-changed", onFocus);
    return () => window.removeEventListener("mn:inventory-changed", onFocus);
  });
</script>

<section class="col" class:focused={app.columns[app.focused]?.kind === "inventory"} style="--col-w: 820px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Inventory</span>
    {#each [["stock", "Stock"], ["builds", "BOM & builds"], ["receive", "Receive"], ["storage", "Storage & audit"], ["more", "Spools & tools"], ["connect", "Connections"]] as [id, label] (id)}
      <button class="ghost" class:on={tab === id} onclick={() => (tab = id as Tab)}>{label}</button>
    {/each}
    <span class="spacer"></span>
    {#if info}<span class="faint small" title={info.path}>{info.scope === "user" ? "shared stockroom" : "project stockroom"} · {info.parts} parts</span>{/if}
    <button class="ghost" onclick={refresh} title="Reload">⟳</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  <div class="col-body">
    {#if tab === "stock"}
      <div class="split">
        <div class="list">
          <div class="row">
            <input type="search" placeholder="100nF 0402 X7R >=16V, M3x8, NE555…" bind:value={query} oninput={search} aria-label="Search parts" />
            <label class="small"><input type="checkbox" bind:checked={inStock} onchange={search} /> in stock</label>
            <button class="ghost" onclick={newPart}>+ Part</button>
          </div>
          {#each rows as r (r.part.id)}
            <button class="prow" class:sel={selected === r.part.sku} onclick={() => select(r.part.sku)}>
              <span class="mono sku">{r.part.sku}</span>
              <span class="nm">{r.part.value_text ? `${r.part.value_text} ` : ""}{r.part.package ?? ""} {r.part.name !== r.part.sku ? r.part.name : ""}</span>
              <span class="q" class:bad={r.available <= 0} class:amber={r.low}>{qty(r.available)}{r.reserved ? ` (+${qty(r.reserved)} res.)` : ""}</span>
            </button>
          {:else}
            <p class="faint small">{query ? "No match." : "No parts yet. Add one, or receive a packing slip."}</p>
          {/each}
        </div>

        <div class="detail">
          {#if editing}
            <h4>{editing.sku ? `Edit ${editing.sku}` : "New part"}</h4>
            <div class="form">
              <label class="field"><span>SKU</span><input class="mono" bind:value={editing.sku} placeholder="R-10K-0603" /></label>
              <label class="field"><span>Name</span><input bind:value={editing.name} /></label>
              <label class="field"><span>Category</span><input list="inv-cats" bind:value={editing.category} /></label>
              <datalist id="inv-cats">{#each ["Resistor", "Capacitor", "Inductor", "Diode", "Transistor", "IC", "MCU", "Regulator", "Connector", "Fastener", "Module", "Sensor", "Crystal", "Raw material", "Solder paste", "Consumable"] as c (c)}<option value={c}></option>{/each}</datalist>
              <label class="field"><span>Value</span><input class="mono" bind:value={editing.value} placeholder="4k7, 100nF, 10uH" /></label>
              <label class="field"><span>Package</span><input class="mono" bind:value={editing.package} placeholder="0603, SOIC-8" /></label>
              <label class="field"><span>Tolerance %</span><input type="number" step="any" bind:value={editing.tolerance_pct} /></label>
              <label class="field"><span>Voltage V</span><input type="number" step="any" bind:value={editing.voltage_v} /></label>
              <label class="field"><span>Power W</span><input type="number" step="any" bind:value={editing.power_w} /></label>
              <label class="field"><span>Dielectric</span><input class="mono" bind:value={editing.dielectric} placeholder="X7R, C0G" /></label>
              <label class="field"><span>Fastener</span><input class="mono" bind:value={editing.fastener} placeholder="M3x8" /></label>
              <label class="field"><span>MPN</span><input class="mono" bind:value={editing.mpn} /></label>
              <label class="field"><span>Manufacturer</span><input bind:value={editing.manufacturer} /></label>
              <label class="field"><span>Unit cost $</span><input type="number" step="any" bind:value={editing.unit_cost} /></label>
              <label class="field"><span>Reorder below</span><input type="number" step="any" bind:value={editing.min_stock} /></label>
              <label class="field"><span>MSL</span>
                <select bind:value={editing.msl}><option value={null}>–</option>{#each ["1", "2", "2a", "3", "4", "5", "5a", "6"] as m (m)}<option value={m}>{m}</option>{/each}</select>
              </label>
              <label class="field"><span>Lifecycle</span>
                <select bind:value={editing.lifecycle}>{#each ["active", "nrnd", "eol", "obsolete"] as l (l)}<option value={l}>{l}</option>{/each}</select>
              </label>
              <label class="field" title="Parts you declare pin-compatible share a group name. Alternatives for ICs are only suggested within a group."><span>Pin group</span><input class="mono" bind:value={editing.pin_group} /></label>
              <label class="field"><span>Datasheet</span><input bind:value={editing.datasheet_url} /></label>
              <label class="field wide"><span>Description</span><input bind:value={editing.description} /></label>
            </div>
            <div class="row">
              <button class="primary" onclick={save} disabled={busy}>Save part</button>
              <button class="ghost" onclick={() => (editing = null)}>Cancel</button>
            </div>
          {:else if detail}
            {@const s = detail.stock}
            {@const p = s.part}
            <div class="row">
              <h4 class="mono">{p.sku}</h4>
              {#if p.lifecycle !== "active"}<span class="tag bad">{p.lifecycle.toUpperCase()}</span>{/if}
              {#if s.low}<span class="tag amber">below {qty(p.min_stock)}</span>{/if}
              <span class="spacer"></span>
              <button class="ghost" onclick={edit}>Edit</button>
              <button class="ghost" onclick={() => makeLabel("tape")} title="12 mm tape label SVG into labels/">Tape label</button>
              <button class="ghost" onclick={() => makeLabel("gridfinity")} title="Gridfinity 1-unit bin label SVG into labels/">Bin label</button>
              <button class="ghost" onclick={() => guard(async () => openCad(await ioApi.label3d(selected!, 1)))} title="3D-printable bin label (OpenSCAD, two colours) into labels/">3D label</button>
              <button class="ghost" onclick={() => guard(async () => { const r = await ioApi.light([selected!], null); toast(r.lit ? `Lit ${r.lit} bin${r.lit === 1 ? "" : "s"}` : "No bin of this part has an LED index", r.lit ? "ok" : "info"); })} title="Light this part's bins (WLED)">Light</button>
              <button class="ghost" onclick={prices} title="Stock and prices from Mouser / Octopart (your API keys)">Prices</button>
              <button class="ghost" onclick={remove}>Delete</button>
            </div>
            <div class="small">{p.name}{p.value_text ? ` · ${p.value_text}` : ""}{p.package ? ` · ${p.package}` : ""}{p.tolerance_pct != null ? ` · ±${p.tolerance_pct}%` : ""}{p.voltage_v != null ? ` · ${p.voltage_v} V` : ""}{p.dielectric ? ` · ${p.dielectric}` : ""}{p.thread ? ` · ${p.thread}${p.length_mm ? `x${p.length_mm}` : ""}` : ""}</div>
            <div class="small faint">{p.category}{p.mpn ? ` · ${p.manufacturer ?? ""} ${p.mpn}` : ""}{p.msl ? ` · MSL ${p.msl}` : ""}{p.datasheet_url ? " · datasheet linked" : ""}</div>
            <div class="stats">
              <span>on hand <b>{qty(s.on_hand)}</b></span><span>reserved <b>{qty(s.reserved)}</b></span><span>available <b class:bad={s.available <= 0}>{qty(s.available)}</b></span>
              <span>locations {s.locations.join(", ") || "–"}</span>
            </div>

            <div class="box">
              <div class="row">
                <b class="small">Receive</b>
                <input type="number" min="0" step="any" bind:value={recvQty} aria-label="Quantity received" class="n" />
                <input placeholder="Lab/Drawer 3/C2" bind:value={recvLoc} aria-label="Location" />
                <input type="number" step="any" placeholder="$/unit" bind:value={recvCost} aria-label="Unit cost" class="n" />
                <button onclick={receive} disabled={busy}>Receive</button>
              </div>
              <div class="row">
                <b class="small">Use</b>
                <input type="number" min="0" step="any" bind:value={useQty} aria-label="Quantity used" class="n" />
                <input placeholder="reason / note" bind:value={useReason} aria-label="Reason" />
                <button onclick={consume} disabled={busy} title="Take from stock, oldest lot first">Use</button>
                <input placeholder="cause: bridge, ESD…" bind:value={scrapCause} aria-label="Scrap cause" />
                <button class="ghost" onclick={scrap} disabled={busy} title="Record damaged parts (magic smoke) and remove them from stock">Scrap</button>
              </div>
            </div>

            <h5>Lots</h5>
            <table class="t">
              <thead><tr><th>#</th><th>Location</th><th>Qty</th><th>$/u</th><th>Lot / date</th><th>From</th><th>Received</th><th></th></tr></thead>
              <tbody>
                {#each detail.lots.filter((l) => l.quantity !== 0) as l (l.id)}
                  <tr>
                    <td class="faint">{l.id}</td><td>{l.location ?? "–"}</td><td>{qty(l.quantity)}</td><td>{money(l.unit_cost)}</td>
                    <td class="mono small">{[l.lot_code, l.date_code].filter(Boolean).join(" / ")}</td><td class="small">{l.distributor ?? ""}</td><td class="small">{date(l.received_ms)}{l.expires_ms ? ` · exp ${date(l.expires_ms)}` : ""}</td>
                    <td>
                      <button class="ghost tiny" onclick={() => setLot(l.id, l.quantity)} title="Correct the count">count</button>
                      <button class="ghost tiny" onclick={() => moveLot(l.id, l.quantity)}>move</button>
                      {#if p.msl && p.msl !== "1"}
                        {#if l.opened_ms}<button class="ghost tiny" onclick={() => mslAction(l.id, "reseal")}>reseal</button>{:else}<button class="ghost tiny" onclick={() => mslAction(l.id, "open")}>open bag</button>{/if}
                        <button class="ghost tiny" onclick={() => mslAction(l.id, "bake")}>bake</button>
                      {/if}
                    </td>
                  </tr>
                {:else}<tr><td colspan="8" class="faint">No stock.</td></tr>{/each}
              </tbody>
            </table>
            {#each detail.msl as m (m.lot_id)}
              <div class="small" class:bad={m.state === "expired"} class:amber={m.state === "warning"}>
                Lot {m.lot_id}: MSL {m.level}, {m.open ? "open" : "sealed"}, {m.exposure_h.toFixed(1)} h of {m.floor_life_h} h used{m.state === "expired" ? " · floor life exceeded: bake before reflow" : ""}
              </div>
            {/each}

            <div class="row">
              <h5>Alternatives</h5>
              <button class="ghost" onclick={findAlts}>Find drop-in replacements</button>
              {#if offers}
                <h5>Offers</h5>
                {#each offerErrors as e (e)}<div class="small amber">{e}</div>{/each}
                <table class="t offers">
                  <thead><tr><th>Distributor</th><th>Stock</th><th>MOQ</th><th>Lead</th><th>Life</th><th>Price breaks</th><th></th></tr></thead>
                  <tbody>
                    {#each offers as o, i (i)}
                      <tr><td>{#if o.url}<a href={o.url} target="_blank" rel="noreferrer">{o.distributor}</a>{:else}{o.distributor}{/if}</td><td>{o.stock ?? "?"}</td><td>{o.moq ?? ""}</td><td>{o.lead_days != null ? `${o.lead_days} d` : ""}</td><td>{o.lifecycle}</td><td class="small mono">{o.breaks.slice(0, 4).map(([q, p]) => `${q}+ ${p}`).join(" · ")} {o.currency ?? ""}</td><td><button class="ghost tiny" onclick={() => useOffer(o)} title="Copy lifecycle, datasheet and the unit price into the part">use</button></td></tr>
                    {:else}<tr><td colspan="7" class="faint">No offers.</td></tr>{/each}
                  </tbody>
                </table>
              {/if}
            </div>
            {#if alts}
              {#each alts as a (a.sku)}
                <div class="alt">
                  <button class="link mono" onclick={() => select(a.sku)}>{a.sku}</button> <span class="small">{a.name} · {qty(a.available)} available</span>
                  <div class="small ok">{a.reasons.join("; ")}</div>
                  {#if a.warnings.length}<div class="small amber">{a.warnings.join("; ")}</div>{/if}
                </div>
              {:else}<p class="faint small">No in-stock drop-in found. Passives match on value, package and ratings; fasteners on thread and length; ICs only within a pin group you set.</p>{/each}
            {/if}

            <h5>History</h5>
            <div class="ledger">
              {#each detail.ledger as e (e.id)}
                <div class="small"><span class="faint">{new Date(e.ts_ms).toLocaleString()}</span> <b class:ok={e.delta > 0} class:bad={e.delta < 0}>{e.delta > 0 ? "+" : ""}{qty(e.delta)}</b> → {qty(e.balance)} · {e.reason}{e.project ? ` · ${e.project}` : ""}</div>
              {/each}
            </div>
          {:else}
            <p class="faint">Pick a part, or search by value and package: <span class="mono">10uF 0805 X7R &gt;=25V 10%</span>.</p>
          {/if}
        </div>
      </div>
    {:else if tab === "builds"}
      <InvBuilds onchange={refresh} />
    {:else if tab === "receive"}
      <InvReceive onchange={refresh} />
    {:else if tab === "storage"}
      <InvStorage onchange={refresh} />
    {:else if tab === "connect"}
      <InvConnect onchange={refresh} />
    {:else}
      <InvExtras onchange={refresh} />
    {/if}
  </div>
</section>

<style>
  .split {
    display: grid;
    grid-template-columns: 300px 1fr;
    gap: 10px;
    min-height: 0;
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    border-right: 1px solid var(--border);
    padding-right: 6px;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .row input:not([type="checkbox"]) {
    flex: 1;
    min-width: 80px;
  }
  .row input.n {
    flex: 0 0 72px;
  }
  .prow {
    display: grid;
    grid-template-columns: 1fr auto;
    text-align: left;
    background: none;
    border: none;
    padding: 4px;
    min-height: 0;
    font: inherit;
  }
  .prow.sel {
    background: var(--panel-2);
  }
  .prow .sku {
    font-size: 12px;
  }
  .prow .nm {
    grid-column: 1;
    font-size: 11px;
    color: var(--fg-dim);
  }
  .prow .q {
    grid-row: 1 / span 2;
    grid-column: 2;
    align-self: center;
    font-family: var(--mono);
  }
  .form {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 2px 10px;
  }
  .form .wide {
    grid-column: span 2;
  }
  .stats {
    display: flex;
    gap: 14px;
    margin: 6px 0;
    font-size: 12px;
    flex-wrap: wrap;
  }
  .box {
    border: 1px solid var(--border);
    padding: 4px 6px;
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
  .tag {
    font-size: 10px;
    border: 1px solid currentColor;
    padding: 0 4px;
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  .alt {
    margin: 4px 0;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    min-height: 0;
    color: var(--cyan);
    cursor: pointer;
  }
  .ledger {
    max-height: 200px;
    overflow: auto;
  }
  .small {
    font-size: 11px;
  }
  h4,
  h5 {
    margin: 6px 0 2px;
  }
  button.on {
    color: var(--amber);
  }
</style>
