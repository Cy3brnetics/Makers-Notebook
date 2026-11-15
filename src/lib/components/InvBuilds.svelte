<script lang="ts">
  import { onMount } from "svelte";
  import { invApi, money, qty, type Build, type Plan } from "../invapi";
  import { errorText, toast } from "../state.svelte";

  // BOM buildability and the build workflow: planned -> prototype (reserve) -> built (consume).
  let { onchange }: { onchange: () => void } = $props();

  let path = $state(localStorage.getItem("mn.inv.bom") ?? "bom.md");
  let variant = $state<string>("");
  let variants = $state<string[]>([]);
  let units = $state(1);
  let plan = $state<Plan | null>(null);
  let planFor = $state<string>("");
  let builds = $state<Build[]>([]);
  let all = $state(false);
  let busy = $state(false);

  async function guard(f: () => Promise<unknown>, ok?: string): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
      if (ok) toast(ok, "ok", 1800);
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = false;
    }
  }

  const check = () =>
    guard(async () => {
      localStorage.setItem("mn.inv.bom", path);
      const r = await invApi.bomPlan(path, variant || null, units);
      plan = r.plan;
      variants = r.variants;
      planFor = `${path}${variant ? ` [${variant}]` : ""} × ${units}`;
    });

  async function loadBuilds(): Promise<void> {
    builds = await invApi.builds(all).catch(() => []);
  }

  const create = () =>
    guard(async () => {
      await invApi.buildCreate(path, variant || null, units);
      await loadBuilds();
    }, "Build created");

  const act = (b: Build, what: "reserve" | "release" | "complete" | "cancel" | "plan") =>
    guard(async () => {
      if (what === "plan") {
        plan = await invApi.buildPlan(b.id);
        planFor = `build #${b.id}`;
        return;
      }
      if (what === "reserve") {
        try {
          await invApi.buildReserve(b.id, false);
        } catch (e) {
          if (!confirm(`${errorText(e)}\n\nReserve what is there anyway?`)) return;
          await invApi.buildReserve(b.id, true);
        }
      } else if (what === "release") await invApi.buildRelease(b.id);
      else if (what === "cancel") {
        if (!confirm(`Cancel build #${b.id}? Its reservations are released.`)) return;
        await invApi.buildCancel(b.id);
      } else {
        if (!confirm(`Mark build #${b.id} (${b.units} × ${b.bom}) as built?\n\nThis removes the parts from stock.`)) return;
        let cost: number;
        try {
          cost = await invApi.buildComplete(b.id, false);
        } catch (e) {
          if (!confirm(`${errorText(e)}\n\nRecord it as built anyway? Stock goes negative for the short parts.`)) return;
          cost = await invApi.buildComplete(b.id, true);
        }
        toast(`Built. Material cost ${money(cost)}`, "ok", 5000);
      }
      await loadBuilds();
      onchange();
    });

  onMount(loadBuilds);
</script>

<div class="row">
  <input class="mono" bind:value={path} placeholder="bom.md or bom/main.csv" aria-label="BOM file" title="A Markdown note with @part-sku(SKU) x2 references, or a CSV with sku and qty columns" />
  {#if variants.length}
    <select bind:value={variant} aria-label="Variant"><option value="">base</option>{#each variants as v (v)}<option value={v}>{v}</option>{/each}</select>
  {/if}
  <label class="small">units <input type="number" min="1" bind:value={units} class="n" aria-label="Units" /></label>
  <button onclick={check} disabled={busy}>Check buildability</button>
  <button class="ghost" onclick={create} disabled={busy || !plan} title="Record a build of this BOM; reserve and complete it below">Create build</button>
</div>
<p class="hint">Markdown BOM: <span class="mono">- @part-sku(R-10K-0603) x4</span>, <span class="mono">@bom(sub.md) x2</span> for sub-assemblies, <span class="mono">[variant:pro]</span> on a line for one variant. CSV: <span class="mono">sku,qty,variant</span>.</p>

{#if plan}
  <div class="sum">
    <b>{planFor}</b>:
    {#if plan.unknown.length}<span class="bad">unknown parts: {plan.unknown.join(", ")}</span>{/if}
    <span class:bad={plan.max_units < plan.units} class:ok={plan.max_units >= plan.units}>stock allows <b>{plan.max_units}</b> unit{plan.max_units === 1 ? "" : "s"}</span>
    {#if plan.bottlenecks.length && plan.max_units < plan.units}<span>· bottleneck: {plan.bottlenecks.join(", ")}</span>{/if}
    {#if plan.cost_unknown.length >= plan.lines.length - plan.unknown.length}
      <span>· cost unknown (no lot or list costs)</span>
    {:else}
      <span>· {money(plan.unit_cost)} per unit{plan.cost_unknown.length ? ` (no cost for ${plan.cost_unknown.length} part${plan.cost_unknown.length === 1 ? "" : "s"})` : ""}</span>
    {/if}
  </div>
  {#if plan.lifecycle_warnings.length}<div class="notice warn small">{plan.lifecycle_warnings.join("; ")}</div>{/if}
  <table class="t">
    <thead><tr><th>Part</th><th>Per unit</th><th>Need</th><th>Available</th><th>Short</th><th>$/u</th><th>Line</th></tr></thead>
    <tbody>
      {#each plan.lines as l (l.key.id)}
        <tr class:shortrow={l.short > 0}>
          <td><span class="mono">{l.sku ?? l.key.id}</span> <span class="faint small">{l.name && l.name !== l.sku ? l.name : ""}</span></td>
          <td>{qty(l.per_unit)}</td><td>{qty(l.need)}</td>
          <td title="{qty(l.on_hand)} on hand, {qty(l.reserved_other)} reserved by other builds">{qty(l.available)}</td>
          <td class:bad={l.short > 0}>{l.short ? qty(l.short) : ""}</td><td>{money(l.unit_cost)}</td><td>{money(l.line_cost)}</td>
        </tr>
      {/each}
    </tbody>
  </table>
  {#if plan.cost_unknown.length < plan.lines.length}<div class="small faint">Volume cost per unit: {plan.cost_tiers.map(([n, c]) => `${n}: ${money(c)}`).join(" · ")} (from price breaks where parts have them)</div>{/if}
{/if}

<div class="row">
  <h5>Builds</h5>
  <label class="small"><input type="checkbox" bind:checked={all} onchange={loadBuilds} /> all projects</label>
</div>
<table class="t">
  <thead><tr><th>#</th><th>BOM</th><th>Units</th><th>Status</th><th></th></tr></thead>
  <tbody>
    {#each builds as b (b.id)}
      <tr>
        <td>{b.id}</td><td class="mono small">{b.bom}{b.variant ? ` [${b.variant}]` : ""}{all ? ` · ${b.project}` : ""}</td><td>{b.units}</td>
        <td><span class="st {b.status}">{b.status}</span></td>
        <td>
          <button class="ghost tiny" onclick={() => act(b, "plan")}>plan</button>
          {#if b.status === "planned"}<button class="ghost tiny" onclick={() => act(b, "reserve")} title="Reserve the parts (prototype)">reserve</button>{/if}
          {#if b.status === "prototype"}<button class="ghost tiny" onclick={() => act(b, "release")}>release</button>{/if}
          {#if b.status === "planned" || b.status === "prototype"}
            <button class="ghost tiny" onclick={() => act(b, "complete")} title="Consume the parts from stock">built</button>
            <button class="ghost tiny" onclick={() => act(b, "cancel")}>cancel</button>
          {/if}
        </td>
      </tr>
    {:else}<tr><td colspan="5" class="faint">No builds yet.</td></tr>{/each}
  </tbody>
</table>

<style>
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
    width: 64px;
  }
  .sum {
    margin: 6px 0;
    font-size: 12px;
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
  .shortrow {
    background: rgba(239, 68, 68, 0.08);
  }
  .st.prototype {
    color: var(--amber);
  }
  .st.built {
    color: var(--green);
  }
  .st.cancelled {
    color: var(--fg-faint);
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
    margin: 8px 0 2px;
  }
</style>
