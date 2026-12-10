<script lang="ts">
  import { onMount } from "svelte";
  import { invApi, money, qty, type AuditReport, type CountItem, type Location } from "../invapi";
  import { errorText, toast } from "../state.svelte";

  // Storage tree with Gridfinity baseplates, and blind cycle counts.
  let { onchange }: { onchange: () => void } = $props();

  let locs = $state<Location[]>([]);
  let picked = $state<Location | null>(null);
  let path = $state("");
  let plateW = $state<number | null>(null);
  let plateH = $state<number | null>(null);
  let gx = $state<number | null>(null);
  let gy = $state<number | null>(null);
  let gw = $state(1);
  let gh = $state(1);
  let led = $state<number | null>(null);
  let busy = $state(false);

  let audit = $state<{ id: number; items: CountItem[] } | null>(null);
  let counts = $state<Record<number, string>>({});
  let report = $state<AuditReport | null>(null);
  let scope = $state("");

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
    locs = await invApi.locations().catch(() => []);
    if (picked) picked = locs.find((l) => l.id === picked!.id) ?? null;
  }

  const depth = (p: string) => p.split("/").length - 1;
  const leaf = (p: string) => p.split("/").pop();
  const bins = (plate: Location) => locs.filter((l) => l.grid && l.path.startsWith(`${plate.path}/`) && depth(l.path) === depth(plate.path) + 1);

  function pick(l: Location): void {
    picked = l;
    path = l.path;
    plateW = l.plate?.[0] ?? null;
    plateH = l.plate?.[1] ?? null;
    gx = l.grid?.x ?? null;
    gy = l.grid?.y ?? null;
    gw = l.grid?.w ?? 1;
    gh = l.grid?.h ?? 1;
    led = l.led_index;
    scope = l.path;
  }

  const save = () =>
    guard(async () => {
      if (!path.trim()) throw "Enter a path like Lab/Rack A/Drawer 3.";
      const l = await invApi.locationUpsert({
        path,
        plate: plateW && plateH ? [plateW, plateH] : null,
        grid: gx != null && gy != null ? { x: gx, y: gy, w: gw, h: gh } : null,
        kind: plateW && plateH ? "baseplate" : gx != null ? "bin" : null,
        led_index: led,
      });
      await load();
      pick(l);
    }, "Location saved");

  const del = () =>
    guard(async () => {
      if (!picked || !confirm(`Delete ${picked.path} and everything below it? Only empty locations can be deleted.`)) return;
      await invApi.locationDelete(picked.path);
      picked = null;
      await load();
    }, "Deleted");

  /** Click an empty cell on a baseplate: prefill a new bin there. */
  function placeAt(plate: Location, x: number, y: number): void {
    picked = null;
    path = `${plate.path}/`;
    plateW = plateH = null;
    gx = x;
    gy = y;
    gw = gh = 1;
    led = null;
  }

  const start = () =>
    guard(async () => {
      report = null;
      const [id, items] = await invApi.auditStart(scope);
      audit = { id, items };
      counts = {};
    });

  const finish = () =>
    guard(async () => {
      if (!audit) return;
      for (const it of audit.items) {
        const v = counts[it.lot_id];
        if (v !== undefined && v.trim() !== "") await invApi.auditCount(audit.id, it.lot_id, Number(v));
      }
      report = await invApi.auditFinish(audit.id);
      audit = null;
      onchange();
    });

  onMount(load);
</script>

<div class="split">
  <div class="tree">
    {#each locs as l (l.id)}
      <button class="loc" class:sel={picked?.id === l.id} style:padding-left="{depth(l.path) * 12 + 4}px" onclick={() => pick(l)}>
        {leaf(l.path)} <span class="faint small">{l.plate ? `${l.plate[0]}×${l.plate[1]} plate` : l.grid ? `${l.grid.w}×${l.grid.h} bin` : l.kind}{l.led_index != null ? ` · LED ${l.led_index}` : ""}</span>
      </button>
    {:else}<p class="faint small">No locations yet. They are also created when you receive into a new path.</p>{/each}
  </div>
  <div>
    <h5>{picked ? "Edit location" : "New location"}</h5>
    <label class="field"><span>Path</span><input class="mono" bind:value={path} placeholder="Lab/Rack A/Drawer 3/Plate" /></label>
    <div class="row small">
      Baseplate <input type="number" min="1" bind:value={plateW} class="n" aria-label="Plate width" /> × <input type="number" min="1" bind:value={plateH} class="n" aria-label="Plate height" /> units (42 mm)
    </div>
    <div class="row small">
      Bin at <input type="number" min="0" bind:value={gx} class="n" aria-label="Bin x" />,<input type="number" min="0" bind:value={gy} class="n" aria-label="Bin y" /> size
      <input type="number" min="1" bind:value={gw} class="n" aria-label="Bin width" /> × <input type="number" min="1" bind:value={gh} class="n" aria-label="Bin depth" />
      LED <input type="number" min="0" bind:value={led} class="n" aria-label="LED index" />
    </div>
    <div class="row">
      <button onclick={save} disabled={busy}>Save</button>
      {#if picked}<button class="ghost" onclick={del}>Delete</button>{/if}
      <button class="ghost" onclick={() => { picked = null; path = ""; plateW = plateH = gx = gy = led = null; }}>New</button>
    </div>

    {#if picked?.plate}
      {@const [w, h] = picked.plate}
      <svg class="plate" viewBox="0 0 {w * 42} {h * 42}" width={Math.min(420, w * 42)} role="img" aria-label="Gridfinity baseplate">
        {#each Array.from({ length: w * h }, (_, i) => i) as i (i)}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <rect x={(i % w) * 42 + 1} y={Math.floor(i / w) * 42 + 1} width="40" height="40" class="cell" onclick={() => placeAt(picked!, i % w, Math.floor(i / w))}><title>Empty {i % w},{Math.floor(i / w)}: click to add a bin</title></rect>
        {/each}
        {#each bins(picked) as b (b.id)}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <g onclick={() => pick(b)}>
            <rect x={b.grid!.x * 42 + 2} y={b.grid!.y * 42 + 2} width={b.grid!.w * 42 - 4} height={b.grid!.h * 42 - 4} class="bin" rx="3" />
            <text x={b.grid!.x * 42 + 6} y={b.grid!.y * 42 + 16} class="bt">{leaf(b.path)}</text>
          </g>
        {/each}
      </svg>
    {/if}

    <h5>Blind cycle count</h5>
    {#if !audit}
      <div class="row">
        <input class="mono" bind:value={scope} placeholder="location subtree, empty = everything" aria-label="Audit scope" />
        <button onclick={start} disabled={busy}>Start count</button>
      </div>
      <p class="hint">The count sheet hides the recorded quantities. Lots left blank are not changed.</p>
    {:else}
      <table class="t">
        <thead><tr><th>Location</th><th>Part</th><th>Counted</th></tr></thead>
        <tbody>
          {#each audit.items as it (it.lot_id)}
            <tr><td class="small">{it.location ?? "–"}</td><td><span class="mono">{it.sku}</span> <span class="faint small">{it.name}</span></td><td><input type="number" min="0" step="any" bind:value={counts[it.lot_id]} class="n" aria-label="Count for {it.sku}" /></td></tr>
          {/each}
        </tbody>
      </table>
      <div class="row"><button class="primary" onclick={finish} disabled={busy}>Finish and reconcile</button><button class="ghost" onclick={() => (audit = null)} title="The audit stays open in the database; start a new one to recount">Close sheet</button></div>
    {/if}
    {#if report}
      <div class="small">Audit #{report.audit_id}: {report.counted} counted, {report.not_counted.length} skipped, {report.variances.length} difference{report.variances.length === 1 ? "" : "s"} ({money(report.variance_value)})</div>
      {#each report.variances as v (v.lot_id)}
        <div class="small" class:bad={v.variance < 0} class:ok={v.variance > 0}>{v.sku} @ {v.location ?? "–"}: expected {qty(v.expected)}, counted {qty(v.counted)} ({v.variance > 0 ? "+" : ""}{qty(v.variance)})</div>
      {/each}
    {/if}
  </div>
</div>

<style>
  .split {
    display: grid;
    grid-template-columns: 280px 1fr;
    gap: 10px;
  }
  .tree {
    display: flex;
    flex-direction: column;
    border-right: 1px solid var(--border);
  }
  .loc {
    text-align: left;
    background: none;
    border: none;
    min-height: 0;
    padding: 3px 4px;
    font: inherit;
    font-size: 12px;
  }
  .loc.sel {
    background: var(--panel-2);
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
  .n {
    width: 56px;
  }
  .plate {
    margin: 6px 0;
    background: var(--panel-2);
  }
  .cell {
    fill: transparent;
    stroke: var(--border);
    cursor: pointer;
  }
  .cell:hover {
    fill: color-mix(in srgb, var(--accent) 10%, transparent);
  }
  .bin {
    fill: color-mix(in srgb, var(--accent-2) 18%, transparent);
    stroke: var(--amber);
    cursor: pointer;
  }
  .bt {
    font-size: 10px;
    fill: var(--fg);
    pointer-events: none;
  }
  .t {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  .t td,
  .t th {
    text-align: left;
    padding: 2px 4px;
    border-bottom: 1px solid var(--border);
  }
  .small {
    font-size: 11px;
  }
  h5 {
    margin: 8px 0 2px;
  }
</style>
