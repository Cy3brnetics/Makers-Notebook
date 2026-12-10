<script lang="ts">
  import { designOptions, parseInput, propField, showValue } from "../../uibuilder/schema";
  import type { Catalog, Design, Op, Problem, UiNode } from "../../uibuilder/types";

  // Properties of the selected node: inputs generated from the catalog's prop
  // schema, a variable to bind each prop to, events → handlers, and style
  // tokens (no free CSS).
  let { design, catalog, node, problems, apply, newHandler }: { design: Design; catalog: Catalog; node: UiNode; problems: Problem[]; apply: (op: Op) => void; newHandler: (node: string, event: string) => void } = $props();

  const comp = $derived(catalog.components.find((c) => c.id === node.type));
  const fields = $derived(comp?.props.map(propField) ?? []);
  const mine = $derived(problems.filter((p) => p.at === node.id));
  let pxWidth = $state("");
  $effect(() => {
    pxWidth = /px$/.test(node.style?.width ?? "") ? node.style!.width.replace("px", "") : "";
  });

  function setProp(name: string, raw: string | boolean, input: Parameters<typeof parseInput>[0]): void {
    apply({ op: "set_prop", id: node.id, prop: name, value: parseInput(input, raw) });
  }
</script>

<div class="props">
  <div class="head">
    <strong>{comp?.title ?? node.type}</strong> <code>{node.id}</code>
  </div>
  {#if comp?.about}<p class="faint small">{comp.about}</p>{/if}
  {#each mine as p, i (i)}<p class="small" class:err={p.severity === "error"} class:warn={p.severity === "warning"}>{p.message}</p>{/each}

  {#if fields.length}<h5>Properties</h5>{/if}
  {#each fields as f (f.name)}
    {@const bound = node.bindings?.[f.name]}
    {@const value = node.props?.[f.name] ?? f.default}
    {@const vars = design.state.filter((v) => f.bindable.includes(v.type))}
    <div class="field">
      <label for="uib-{node.id}-{f.name}" title={f.help}>{f.label}</label>
      <div class="ctl">
        {#if bound}
          <span class="boundto">⇄ {bound}</span>
        {:else if f.input === "checkbox"}
          <input id="uib-{node.id}-{f.name}" type="checkbox" checked={showValue(f, value) === true} onchange={(e) => setProp(f.name, e.currentTarget.checked, f)} />
        {:else if f.input === "page" || f.input === "collection" || f.input === "field"}
          <select id="uib-{node.id}-{f.name}" value={String(value ?? "")} onchange={(e) => setProp(f.name, e.currentTarget.value, f)}>
            <option value="">(none)</option>
            {#each designOptions(f.input, design, node) as o (o)}<option value={o}>{o}</option>{/each}
          </select>
        {:else if f.input === "pages" || f.input === "fields"}
          <input id="uib-{node.id}-{f.name}" value={showValue(f, value)} placeholder={designOptions(f.input, design, node).join(", ") || (f.input === "fields" ? "pick a collection first" : "")} onchange={(e) => setProp(f.name, e.currentTarget.value, f)} />
        {:else if f.input === "data"}
          <span class="faint">bind a {f.bindable[0]} variable →</span>
        {:else if f.input === "select"}
          <select id="uib-{node.id}-{f.name}" value={String(value)} onchange={(e) => setProp(f.name, e.currentTarget.value, f)}>
            {#each f.options as o (o)}<option value={o}>{o}</option>{/each}
          </select>
        {:else if f.input === "number"}
          <input id="uib-{node.id}-{f.name}" type="number" min={f.min} max={f.max} step={f.step ?? "any"} value={showValue(f, value)} onchange={(e) => setProp(f.name, e.currentTarget.value, f)} />
        {:else if f.input === "color"}
          <input id="uib-{node.id}-{f.name}" type="color" value={String(value)} onchange={(e) => setProp(f.name, e.currentTarget.value, f)} />
        {:else if f.input === "textarea"}
          <textarea id="uib-{node.id}-{f.name}" rows="3" value={String(showValue(f, value))} onchange={(e) => setProp(f.name, e.currentTarget.value, f)}></textarea>
        {:else}
          <input id="uib-{node.id}-{f.name}" value={showValue(f, value)} placeholder={f.input === "list" ? "a, b, c" : ""} onchange={(e) => setProp(f.name, e.currentTarget.value, f)} />
        {/if}
        <select class="bind" title="Show a state variable here{comp?.value === f.name ? ' (and write it back when the user changes it)' : ''}" value={bound ?? ""} onchange={(e) => apply({ op: "bind", id: node.id, prop: f.name, var: e.currentTarget.value })} aria-label="Bind {f.label} to a variable">
          <option value="">{bound ? "unbind" : "⇄"}</option>
          {#each vars as v (v.name)}<option value={v.name}>{v.name} ({v.type})</option>{/each}
        </select>
      </div>
    </div>
  {/each}

  {#if comp?.events.length}
    <h5>Events</h5>
    {#each comp.events as ev (ev)}
      <div class="field">
        <label for="uib-{node.id}-ev-{ev}">on {ev}</label>
        <div class="ctl">
          <select id="uib-{node.id}-ev-{ev}" value={node.events?.[ev] ?? ""} onchange={(e) => apply({ op: "connect", id: node.id, event: ev, handler: e.currentTarget.value })}>
            <option value="">(nothing)</option>
            {#each design.handlers.filter((h) => h.kind !== "timer") as h (h.id)}<option value={h.id}>{h.id} · {h.kind}</option>{/each}
          </select>
          <button class="ghost small" onclick={() => newHandler(node.id, ev)} title="Create a handler for this event">+ new</button>
        </div>
      </div>
    {/each}
  {/if}

  <h5>Style</h5>
    {#each catalog.style as [key, tokens] (key)}
      <div class="field">
        <label for="uib-{node.id}-st-{key}">{key}</label>
        <div class="ctl">
          <select id="uib-{node.id}-st-{key}" value={/px$/.test(node.style?.[key] ?? "") ? "px" : (node.style?.[key] ?? "")} onchange={(e) => e.currentTarget.value !== "px" && apply({ op: "set_style", id: node.id, key, value: e.currentTarget.value })}>
            <option value="">default</option>
            {#each tokens as t (t)}<option value={t}>{t}</option>{/each}
            {#if key === "width"}<option value="px">px…</option>{/if}
          </select>
          {#if key === "width"}
            <input class="px" type="number" min="16" max="2000" placeholder="px" bind:value={pxWidth} onchange={() => pxWidth && apply({ op: "set_style", id: node.id, key, value: `${Math.round(Number(pxWidth))}px` })} aria-label="Width in pixels" />
          {/if}
        </div>
      </div>
    {/each}
  <h5>Responsive</h5>
  <p class="faint small">Overrides for phones (sm), tablets (md) and wide screens (lg).</p>
  {#each catalog.breakpoints as bp (bp)}
    <div class="field">
      <span class="bp">{bp}</span>
      <div class="ctl wrap">
        {#each catalog.responsive as [key, tokens] (key)}
          <select title="{key} on {bp}" aria-label="{key} on {bp}" value={node.responsive?.[bp]?.[key] ?? ""} onchange={(e) => apply({ op: "set_responsive", id: node.id, bp, key, value: e.currentTarget.value })}>
            <option value="">{key}</option>
            {#each tokens as t (t)}<option value={t}>{key}: {t}</option>{/each}
          </select>
        {/each}
      </div>
    </div>
  {/each}
  {#if comp?.a11y}<p class="faint small">Accessibility: {comp.a11y}</p>{/if}
</div>

<style>
  .props {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
  }
  .head {
    display: flex;
    gap: 6px;
    align-items: baseline;
  }
  h5 {
    margin: 6px 0 0;
    font-size: 11px;
    color: var(--fg-dim);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .field {
    display: grid;
    grid-template-columns: 84px 1fr;
    gap: 6px;
    align-items: center;
  }
  .field label {
    color: var(--fg-dim);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ctl {
    display: flex;
    gap: 4px;
    align-items: center;
    min-width: 0;
  }
  .ctl > input:not([type="checkbox"]):not([type="color"]),
  .ctl > select:not(.bind),
  .ctl > textarea {
    flex: 1;
    min-width: 0;
  }
  .wrap {
    flex-wrap: wrap;
  }
  .wrap select {
    max-width: 92px;
    font-size: 11px;
  }
  .bp {
    color: var(--fg-dim);
    font-family: var(--mono, monospace);
  }
  .bind {
    width: 64px;
    flex: 0 0 auto;
  }
  .px {
    width: 64px;
  }
  .boundto {
    flex: 1;
    color: var(--accent);
    font-family: var(--mono, monospace);
  }
  .small {
    font-size: 12px;
    margin: 0;
  }
  .err {
    color: var(--err-fg, var(--red, #e5534b));
  }
  .warn {
    color: var(--warn-fg, var(--accent-2));
  }
</style>
