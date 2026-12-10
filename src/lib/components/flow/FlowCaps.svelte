<script lang="ts">
  import { describeCapability } from "../../flow/catalog";
  import type { Flow, FlowView, Limits } from "../../flow/types";

  // What this flow may do, granted by you (roadmap §3.18.3a). New and
  // imported flows start with nothing. Grants are recorded on this machine;
  // a flow file that lists capabilities you never granted here gets none of
  // them. When a trigger starts the flow nobody is watching: it can never
  // drive hardware, and it changes things only where you allowed that.
  let {
    view,
    flow,
    offline,
    ongrant,
    onrevoke,
    onlimits,
  }: {
    view: FlowView | null;
    flow: Flow;
    offline: boolean;
    ongrant: (cap: string) => void;
    onrevoke: (cap: string) => void;
    onlimits: (l: Partial<Limits>) => void;
  } = $props();

  const effective = $derived(new Set(view?.effective ?? []));
  const report = $derived(view?.report);
  let draft = $state<Limits | null>(null);
  $effect(() => {
    draft = { ...flow.limits };
  });

  const LIMITS: { key: keyof Limits; label: string; step: number; scale?: number; unit?: string }[] = [
    { key: "max_runtime_ms", label: "Max run time", step: 1, scale: 60_000, unit: "min" },
    { key: "max_model_calls", label: "Max model calls", step: 1 },
    { key: "max_tokens", label: "Max tokens", step: 1000 },
    { key: "max_cost_usd", label: "Max spend on paid models", step: 0.05, unit: "$" },
    { key: "max_iterations", label: "Max loop rounds", step: 1 },
    { key: "max_node_runs", label: "Max node runs", step: 10 },
  ];

  function saveLimits(): void {
    if (!draft) return;
    const patch: Partial<Limits> = {};
    for (const l of LIMITS) if (draft[l.key] !== flow.limits[l.key]) (patch as Record<string, number>)[l.key] = draft[l.key];
    if (Object.keys(patch).length) onlimits(patch);
  }
</script>

<div class="caps">
  {#if offline}
    <p class="notice-box">Granting capabilities needs the desktop app. Without them a flow can be drawn and checked but runs nothing.</p>
  {/if}
  {#if report}
    <p class="summary">{report.summary}</p>
    {#if view?.changed_since_grant}
      <p class="warnbox">This flow changed since you last granted something. Look over what it may do.</p>
    {/if}
    {#if view?.requested.length}
      <p class="warnbox">The file lists capabilities never granted on this machine: {view.requested.join(", ")}. They have no effect until you grant them.</p>
    {/if}

    <h4>It needs</h4>
    {#if report.needs.length}
      <ul class="needs">
        {#each report.needs as n (n.capability)}
          {@const on = effective.has(n.capability)}
          <li class:on>
            <label>
              <input type="checkbox" checked={on} disabled={offline} onchange={(e) => ((e.currentTarget as HTMLInputElement).checked ? ongrant(n.capability) : onrevoke(n.capability))} />
              <span class="cap mono">{n.capability}</span>
            </label>
            <span class="what">{describeCapability(n.capability)}</span>
            <span class="why small faint">{n.why} ({n.nodes.join(", ")})</span>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="small dim">Nothing: this flow only uses logic and data nodes.</p>
    {/if}

    {#if report.extra.length}
      <h4>Granted but not used</h4>
      <ul class="needs">
        {#each report.extra as c (c)}
          <li class="on">
            <span class="cap mono">{c}</span>
            <button class="ghost" disabled={offline} onclick={() => onrevoke(c)}>Revoke</button>
          </li>
        {/each}
      </ul>
    {/if}

    <h4>When it starts by itself</h4>
    {#if report.unattended_can.length}
      <p class="small">It can:</p>
      <ul class="plain small">{#each report.unattended_can as l (l)}<li class="ok">✓ {l}</li>{/each}</ul>
    {/if}
    {#if report.unattended_never.length}
      <p class="small">It will not:</p>
      <ul class="plain small">{#each report.unattended_never as l (l)}<li class="bad">✕ {l}</li>{/each}</ul>
    {/if}
    <p class="small faint">Hardware (power, heat, motion, flashing) never runs unattended, whatever is granted. Runs you start yourself still ask before tools that change things.</p>
  {:else}
    <p class="small dim">Open or save the flow to see what it needs.</p>
  {/if}

  <h4>Limits</h4>
  {#if draft}
    <div class="limits">
      {#each LIMITS as l (l.key)}
        <label>
          <span>{l.label}{l.unit ? ` (${l.unit})` : ""}</span>
          <input
            type="number"
            min="0"
            step={l.step}
            value={l.scale ? draft[l.key] / l.scale : draft[l.key]}
            disabled={offline}
            onchange={(e) => {
              const v = Number((e.currentTarget as HTMLInputElement).value);
              if (Number.isFinite(v) && v >= 0 && draft) draft = { ...draft, [l.key]: l.scale ? Math.round(v * l.scale) : v };
            }}
          />
        </label>
      {/each}
      <button class="primary" disabled={offline} onclick={saveLimits}>Save limits</button>
    </div>
    {#if flow.limits.max_cost_usd <= 0}<p class="small faint">The cost limit is $0, so paid steps cannot run.</p>{/if}
  {/if}
</div>

<style>
  .caps {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
  }
  .summary {
    margin: 0;
    padding: 8px;
    border-radius: var(--radius);
    background: var(--panel-2);
    line-height: 1.45;
  }
  .warnbox,
  .notice-box {
    margin: 0;
    padding: 6px 8px;
    border-radius: var(--radius);
    background: var(--amber-dim);
    color: var(--warn-fg);
  }
  h4 {
    margin: 8px 0 2px;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--fg-dim);
  }
  .needs,
  .plain {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .needs li {
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: 4px 6px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .needs li.on {
    border-color: color-mix(in srgb, var(--green) 50%, var(--border));
  }
  .needs label {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .cap {
    font-weight: 600;
  }
  .what {
    color: var(--fg-dim);
  }
  .limits {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .limits label {
    display: grid;
    grid-template-columns: 1fr 96px;
    gap: 6px;
    align-items: center;
  }
  .limits button {
    align-self: flex-start;
  }
  .ok {
    color: var(--ok-fg);
  }
  .bad {
    color: var(--err-fg);
  }
  .mono {
    font-family: var(--mono);
  }
  .small {
    font-size: 11px;
  }
  .faint {
    color: var(--fg-faint);
  }
  .dim {
    color: var(--fg-dim);
  }
</style>
