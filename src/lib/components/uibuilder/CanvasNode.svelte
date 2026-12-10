<script lang="ts">
  import CanvasNode from "./CanvasNode.svelte";
  import { pointerDrag, startDrag, endDrag } from "../../uibuilder/drag.svelte";
  import type { Catalog, Json, UiNode } from "../../uibuilder/types";

  // One node of the design canvas: a wireframe of the component that reads
  // like the real thing, a drop zone if it is a container, selectable and draggable.
  let { node, catalog, selected, unsupported, select, depth = 0 }: { node: UiNode; catalog: Catalog; selected: string | null; unsupported: Set<string>; select: (id: string) => void; depth?: number } = $props();

  const comp = $derived(catalog.components.find((c) => c.id === node.type));
  /** A prop's text for the wireframe: {var} when bound. */
  function p(name: string): string {
    const b = node.bindings?.[name];
    if (b) return `{${b}}`;
    const v: Json | undefined = node.props?.[name] ?? comp?.props.find((x) => x.name === name)?.default;
    if (Array.isArray(v)) return v.join(", ");
    return v === null || v === undefined ? "" : String(v);
  }
  const flow = $derived(node.type === "grid" ? "grid" : node.type === "stack" && p("direction") === "row" ? "row" : "column");
  const cols = $derived(Number(p("columns")) || 2);
  const widthStyle = $derived(node.style?.width && /px$/.test(node.style.width) ? `width:${node.style.width};max-width:100%;` : "");
  const options = $derived(p("options").split(",").map((s) => s.trim()).filter(Boolean));
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<div
  class="n t-{node.type}"
  class:sel={selected === node.id}
  class:container={comp?.container}
  class:bad={unsupported.has(node.id)}
  class:fill={node.style?.width === "fill"}
  class:hug={node.style?.width === "hug"}
  style={widthStyle}
  data-uib-id={node.id}
  role="treeitem"
  aria-selected={selected === node.id}
  tabindex="-1"
  draggable={node.type !== "page"}
  ondragstart={(e) => {
    e.stopPropagation();
    startDrag(e, { kind: "move", id: node.id });
  }}
  ondragend={endDrag}
  onpointerdown={(e) => {
    if (node.type !== "page") {
      e.stopPropagation();
      pointerDrag(e, { kind: "move", id: node.id });
    }
  }}
  onclick={(e) => {
    e.stopPropagation();
    select(node.id);
  }}
  title={unsupported.has(node.id) ? `${comp?.title ?? node.type} is not available for this target` : `${comp?.title ?? node.type} · ${node.id}`}
>
  {#if comp?.container}
    {#if node.type !== "page"}<div class="tag">{comp.title}{#if node.type === "card" && p("title")}: {p("title")}{/if}{#if node.type === "tabs"}: {p("labels")}{/if}{#if node.type === "modal"}: {p("title")}{/if}</div>{/if}
    <div class="kids flow-{flow}" style={flow === "grid" ? `grid-template-columns:repeat(${cols}, minmax(0,1fr))` : ""} data-uib-container={node.id} data-flow={flow}>
      {#each node.children ?? [] as c (c.id)}
        <CanvasNode node={c} {catalog} {selected} {unsupported} {select} depth={depth + 1} />
      {:else}
        <div class="empty">Drop components here</div>
      {/each}
    </div>
    {#if node.type === "form"}<div class="btn primary small">{p("submit_label")}</div>{/if}
  {:else if node.type === "heading"}
    <div class="h h{p('level')}">{p("text")}</div>
  {:else if node.type === "text"}
    <div class="txt" class:dim={p("muted") === "true"}>{p("text") || "(empty text)"}</div>
  {:else if node.type === "button"}
    <div class="btn {p('variant')}">{p("label")}</div>
  {:else if node.type === "toggle"}
    <div class="row"><span class="sw" class:on={p("value") === "true"}></span>{p("label")}</div>
  {:else if node.type === "checkbox"}
    <div class="row"><span class="box">{p("value") === "true" ? "✓" : ""}</span>{p("label")}</div>
  {:else if node.type === "slider"}
    <div class="lbl">{p("label")} <b>{p("value")}</b>{p("unit")}</div>
    <div class="track"><span style="width:{Math.max(0, Math.min(100, ((Number(p('value')) - Number(p('min'))) / (Number(p('max')) - Number(p('min')) || 1)) * 100)) || 50}%"></span></div>
  {:else if node.type === "number_input" || node.type === "text_input" || node.type === "color_picker" || node.type === "file_upload" || node.type === "select"}
    <div class="lbl">{p("label")}</div>
    <div class="input">
      {#if node.type === "color_picker"}<span class="swatch" style="background:{/^#[0-9a-f]{6}$/i.test(p('value')) ? p('value') : 'transparent'}"></span>{/if}
      {node.type === "file_upload" ? "Choose file…" : p("value") || p("placeholder") || " "}{node.type === "select" ? " ▾" : ""}{node.type === "number_input" ? ` ${p("unit")}` : ""}
    </div>
  {:else if node.type === "radio"}
    <div class="lbl">{p("label")}</div>
    <div class="row wrap">{#each options as o (o)}<span class="radio" class:on={o === p("value")}></span>{o}{/each}</div>
  {:else if node.type === "gauge"}
    <svg viewBox="0 0 120 70" class="gauge"><path d="M10 64 A50 50 0 0 1 110 64" class="trk" /><path d="M10 64 A50 50 0 0 1 110 64" class="fil" pathLength="100" stroke-dasharray="55 100" /></svg>
    <div class="center"><b>{p("value")}</b>{p("unit")} <span class="dim">{p("label")}</span></div>
  {:else if node.type === "progress"}
    <div class="lbl">{p("label")}</div>
    <div class="track"><span style="width:40%"></span></div>
  {:else if node.type === "led"}
    <div class="row"><span class="dot {p('color')}" class:on={p("value") === "true" || p("value").startsWith("{")}></span>{p("label")}</div>
  {:else if node.type === "readout"}
    <div class="lbl">{p("label")}</div>
    <div class="big">{p("value")}<small> {p("unit")}</small></div>
  {:else if node.type === "chart"}
    <div class="lbl">{p("label")} <span class="dim">{p("value")}</span></div>
    <svg viewBox="0 0 200 40" preserveAspectRatio="none" class="chart"><polyline points="0,30 30,24 60,28 90,12 120,18 150,8 200,14" /></svg>
  {:else if node.type === "table"}
    <div class="tbl"><div class="tr th">{#each p("columns").split(",") as c, i (i)}<span>{c.trim()}</span>{/each}</div><div class="tr"><span class="dim">{p("value").split("\n")[0]}</span></div></div>
  {:else if node.type === "log"}
    <div class="lbl">{p("label")}</div>
    <div class="log">{p("value") || "…"}</div>
  {:else if node.type === "image"}
    <div class="img">🖼 {p("alt") || p("src")}</div>
  {:else if node.type === "icon"}
    <div class="row"><span class="ico">◆</span>{p("name")}</div>
  {:else if node.type === "divider"}
    <hr />
  {:else if node.type === "spacer"}
    <div class="spacer">spacer · {p("size")}</div>
  {:else if node.type === "joystick"}
    <div class="lbl">{p("label")}</div>
    <div class="joy" class:dpad={p("mode") === "dpad"}><span></span></div>
  {:else}
    {@const main = ["brand", "title", "text", "label", "quote", "name", "collection"].map((k) => p(k)).find((v) => v) ?? ""}
    <div class="generic">
      <span class="gtag">{comp?.title ?? node.type}</span>
      {#if main}<span class="gmain">{main}</span>{/if}
      {#if node.props?.collection}<span class="gdata">⛁ {p("collection")}{p("link_to") ? ` → ${p("link_to")}` : ""}</span>{/if}
    </div>
  {/if}
  {#if node.events && Object.keys(node.events).length}<span class="ev" title={Object.entries(node.events).map(([e, h]) => `${e} → ${h}`).join(", ")}>⚡</span>{/if}
</div>

<style>
  .n {
    position: relative;
    border: 1px dashed transparent;
    border-radius: var(--radius);
    padding: 4px 6px;
    min-width: 0;
    cursor: default;
    font-size: 12px;
  }
  .n:hover {
    border-color: var(--border-strong);
  }
  .n.sel {
    border: 1px solid var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .n.bad {
    opacity: 0.55;
    border-color: var(--red, #e5534b);
  }
  .n.fill {
    flex: 1 1 0;
  }
  .n.hug {
    align-self: flex-start;
  }
  .container {
    border-color: var(--border);
    background: color-mix(in srgb, var(--panel) 60%, transparent);
  }
  .t-page {
    border: none;
    background: transparent;
    padding: 0;
  }
  .t-card {
    background: var(--panel-2, var(--panel));
    border-style: solid;
  }
  .tag {
    font-size: 10px;
    color: var(--fg-faint, var(--fg-dim));
    margin-bottom: 2px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .kids {
    display: flex;
    gap: 6px;
    min-height: 28px;
  }
  .flow-column {
    flex-direction: column;
  }
  .flow-row {
    flex-direction: row;
    flex-wrap: wrap;
    align-items: center;
  }
  .flow-grid {
    display: grid;
  }
  .empty {
    flex: 1;
    color: var(--fg-faint, var(--fg-dim));
    font-size: 11px;
    padding: 6px;
    text-align: center;
    border: 1px dashed var(--border);
    border-radius: var(--radius);
  }
  .h {
    font-weight: 700;
    line-height: 1.2;
  }
  .h1 {
    font-size: 20px;
  }
  .h2 {
    font-size: 16px;
  }
  .h3 {
    font-size: 14px;
  }
  .txt {
    white-space: pre-line;
  }
  .dim {
    color: var(--fg-dim);
  }
  .lbl {
    color: var(--fg-dim);
    font-size: 11px;
  }
  .btn {
    display: inline-block;
    padding: 3px 10px;
    border-radius: var(--radius);
    background: var(--accent);
    color: var(--on-accent, #fff);
    font-weight: 600;
  }
  .btn.secondary {
    background: var(--panel-2, var(--panel));
    color: var(--fg);
    border: 1px solid var(--border);
  }
  .btn.danger {
    background: var(--red, #e5534b);
  }
  .btn.ghost {
    background: transparent;
    color: var(--accent);
  }
  .btn.small {
    margin-top: 4px;
    font-size: 11px;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .wrap {
    flex-wrap: wrap;
  }
  .sw {
    width: 26px;
    height: 14px;
    border-radius: 7px;
    background: var(--border-strong);
    position: relative;
  }
  .sw::after {
    content: "";
    position: absolute;
    left: 2px;
    top: 2px;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--fg);
  }
  .sw.on {
    background: var(--accent);
  }
  .sw.on::after {
    left: 14px;
  }
  .box,
  .radio {
    width: 12px;
    height: 12px;
    border: 1px solid var(--border-strong);
    border-radius: 2px;
    display: inline-grid;
    place-items: center;
    font-size: 10px;
  }
  .radio {
    border-radius: 50%;
  }
  .radio.on {
    background: var(--accent);
  }
  .track {
    height: 6px;
    border-radius: 3px;
    background: var(--border);
    margin-top: 4px;
    overflow: hidden;
  }
  .track span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .input {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 2px 6px;
    background: var(--bg);
    min-height: 20px;
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .swatch {
    width: 14px;
    height: 14px;
    border-radius: 3px;
    border: 1px solid var(--border);
  }
  .gauge {
    width: 90px;
    display: block;
    margin: 0 auto;
  }
  .gauge path {
    fill: none;
    stroke-width: 10;
    stroke-linecap: round;
  }
  .trk {
    stroke: var(--border);
  }
  .fil {
    stroke: var(--accent);
  }
  .center {
    text-align: center;
  }
  .dot {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--border-strong);
  }
  .dot.on.green {
    background: #3ecf8e;
  }
  .dot.on.red {
    background: #ff4d4d;
  }
  .dot.on.amber {
    background: #ffb000;
  }
  .dot.on.blue {
    background: #4f9dff;
  }
  .big {
    font-size: 18px;
    font-weight: 700;
  }
  .chart {
    width: 100%;
    height: 32px;
    background: var(--bg);
    border-radius: var(--radius);
  }
  .chart polyline {
    fill: none;
    stroke: var(--accent);
    stroke-width: 2;
    vector-effect: non-scaling-stroke;
  }
  .tbl {
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .tr {
    display: flex;
    gap: 8px;
    padding: 1px 4px;
  }
  .th {
    color: var(--fg-dim);
    border-bottom: 1px solid var(--border);
  }
  .log {
    font-family: var(--mono, monospace);
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 2px 4px;
    min-height: 24px;
    color: var(--fg-dim);
  }
  .img {
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius);
    padding: 8px;
    text-align: center;
    color: var(--fg-dim);
  }
  .ico {
    color: var(--accent);
  }
  hr {
    border: none;
    border-top: 1px solid var(--border-strong);
    margin: 4px 0;
  }
  .spacer {
    color: var(--fg-faint, var(--fg-dim));
    font-size: 10px;
    border: 1px dotted var(--border);
    text-align: center;
  }
  .joy {
    width: 54px;
    height: 54px;
    border-radius: 50%;
    border: 1px solid var(--border-strong);
    display: grid;
    place-items: center;
    margin: 2px auto;
  }
  .joy span {
    width: 22px;
    height: 22px;
    border-radius: 50%;
    background: var(--accent);
  }
  .joy.dpad {
    border-radius: var(--radius);
  }
  .generic {
    display: flex;
    flex-direction: column;
    gap: 2px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px 6px;
    background: var(--panel);
  }
  .gtag {
    font-size: 10px;
    color: var(--fg-faint, var(--fg-dim));
    text-transform: uppercase;
  }
  .gmain {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .gdata {
    font-size: 11px;
    color: var(--accent);
  }
  .ev {
    position: absolute;
    top: 1px;
    right: 3px;
    font-size: 10px;
    color: var(--accent);
  }
</style>
