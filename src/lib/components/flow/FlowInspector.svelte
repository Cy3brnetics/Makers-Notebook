<script lang="ts">
  import { untrack } from "svelte";
  import { CATALOG, CATEGORY_VAR, inputPorts, outputPorts, param, spec } from "../../flow/catalog";
  import { allNodes, connect, disconnect, duplicateNode, edgesFrom, findNode, isTrigger, removeNode, setLabel, setParam, toggleDisabled } from "../../flow/graph";
  import type { Flow, Json, ParamSpec, Problem, ToolRow } from "../../flow/types";

  // Inspector generated from the node's catalog schema. With nothing
  // selected it edits the flow's name and description and lists problems.
  let {
    flow,
    nodeId,
    tools,
    problems,
    breakpoints,
    readonly = false,
    canRun = false,
    onchange,
    onselect,
    ontogglebreakpoint,
    onrunfrom,
    onwebhooktoken,
  }: {
    flow: Flow;
    nodeId: string | null;
    tools: ToolRow[];
    problems: Problem[];
    breakpoints: Set<string>;
    readonly?: boolean;
    canRun?: boolean;
    onchange: (f: Flow) => void;
    onselect: (id: string | null) => void;
    ontogglebreakpoint: (id: string) => void;
    onrunfrom: (trigger: string, payload: Json) => void;
    onwebhooktoken: (trigger: string) => void;
  } = $props();

  const node = $derived(nodeId ? findNode(flow, nodeId) : undefined);
  const s = $derived(node ? spec(node.type) : undefined);
  const mine = $derived(problems.filter((p) => p.at === nodeId));
  let jsonDraft = $state<Record<string, string>>({});
  let jsonErr = $state<Record<string, string>>({});
  let connectErr = $state("");
  let payloadText = $state("");
  let payloadErr = $state("");

  $effect(() => {
    // reset drafts when the selection changes (not on every edit)
    const id = nodeId;
    untrack(() => {
      jsonDraft = {};
      jsonErr = {};
      connectErr = "";
      payloadErr = "";
      const n = id ? findNode(flow, id) : undefined;
      payloadText = n && isTrigger(flow, n.id) ? JSON.stringify(n.type === "trigger.manual" ? param(n, "payload") : (spec(n.type)?.sample ?? {}), null, 2) : "";
    });
  });

  const toolGroups = $derived.by(() => {
    const m = new Map<string, ToolRow[]>();
    for (const t of tools) m.set(t.group, [...(m.get(t.group) ?? []), t]);
    return [...m.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  });

  function set(name: string, value: Json | null): void {
    if (!node || readonly) return;
    onchange(setParam(flow, node.id, name, value));
  }

  function num(p: ParamSpec, raw: string): void {
    if (raw.trim() === "") return set(p.name, null);
    const v = Number(raw);
    if (!Number.isFinite(v)) return;
    set(p.name, p.kind === "int" ? Math.round(v) : v);
  }

  function json(p: ParamSpec): void {
    const raw = jsonDraft[p.name];
    if (raw === undefined) return;
    try {
      set(p.name, raw.trim() ? (JSON.parse(raw) as Json) : null);
      jsonErr = { ...jsonErr, [p.name]: "" };
    } catch (e) {
      jsonErr = { ...jsonErr, [p.name]: e instanceof Error ? e.message : "not JSON" };
    }
  }

  const asMap = (v: Json): [string, string][] => (v && typeof v === "object" && !Array.isArray(v) ? Object.entries(v).map(([k, x]) => [k, typeof x === "string" ? x : JSON.stringify(x)]) : []);

  function setMap(p: ParamSpec, rows: [string, string][]): void {
    const o: Record<string, Json> = {};
    for (const [k, v] of rows) if (k.trim()) o[k.trim()] = v;
    set(p.name, Object.keys(o).length ? o : null);
  }

  const asList = (v: Json): string => (Array.isArray(v) ? v.join(", ") : typeof v === "string" ? v : "");

  function setList(p: ParamSpec, raw: string): void {
    const items = raw
      .split(",")
      .map((x) => x.trim())
      .filter(Boolean);
    set(p.name, items.length ? items : null);
  }

  const shown = (v: Json): string => (v === null ? "" : typeof v === "string" ? v : JSON.stringify(v));

  function link(from: string, to: string): void {
    try {
      onchange(connect(flow, from, to));
      connectErr = "";
    } catch (e) {
      connectErr = e instanceof Error ? e.message : String(e);
    }
  }

  const targets = $derived(
    node
      ? allNodes(flow)
          .filter((n) => n.id !== node.id && !isTrigger(flow, n.id))
          .flatMap((n) => inputPorts(n).map((p) => `${n.id}.${p.name}`))
      : [],
  );

  function runFrom(): void {
    if (!node) return;
    try {
      const v = payloadText.trim() ? (JSON.parse(payloadText) as Json) : {};
      payloadErr = "";
      onrunfrom(node.id, v);
    } catch (e) {
      payloadErr = e instanceof Error ? e.message : "not JSON";
    }
  }

  const recipe = $derived(node?.type === "ai.loop" ? CATALOG.recipes.find((r) => r.name === param(node, "recipe")) : undefined);
</script>

{#snippet editor(p: ParamSpec)}
  {@const v = node ? param(node, p.name) : null}
  {@const id = `fp-${nodeId}-${p.name}`}
  <div class="row">
    <label for={id}>{p.name.replace(/_/g, " ")}{p.required ? " *" : ""}</label>
    {#if p.kind === "bool"}
      <input {id} type="checkbox" checked={v === true} disabled={readonly} onchange={(e) => set(p.name, (e.currentTarget as HTMLInputElement).checked)} />
    {:else if p.kind === "enum"}
      <select {id} value={shown(v)} disabled={readonly} onchange={(e) => set(p.name, (e.currentTarget as HTMLSelectElement).value)}>
        {#each p.options ?? [] as o (o)}<option value={o}>{o}</option>{/each}
      </select>
    {:else if p.kind === "number" || p.kind === "int"}
      <input {id} type="number" value={shown(v)} min={p.min} max={p.max} step={p.kind === "int" ? 1 : "any"} disabled={readonly} onchange={(e) => num(p, (e.currentTarget as HTMLInputElement).value)} />
    {:else if p.kind === "tool"}
      {#if tools.length}
        <select {id} value={shown(v)} disabled={readonly} onchange={(e) => set(p.name, (e.currentTarget as HTMLSelectElement).value)}>
          <option value="">(pick a tool)</option>
          {#each toolGroups as [group, list] (group)}
            <optgroup label={group}>
              {#each list as t (t.name)}<option value={t.name}>{t.name}{t.safety === "actuating" ? " (hardware)" : t.safety === "state_changing" ? " (changes things)" : ""}</option>{/each}
            </optgroup>
          {/each}
        </select>
      {:else}
        <input {id} type="text" class="mono" value={shown(v)} placeholder="tool name, e.g. run_check" disabled={readonly} onchange={(e) => set(p.name, (e.currentTarget as HTMLInputElement).value.trim() || null)} />
      {/if}
    {:else if p.kind === "topic"}
      <select {id} value={shown(v)} disabled={readonly} onchange={(e) => set(p.name, (e.currentTarget as HTMLSelectElement).value)}>
        {#each CATALOG.topics as t (t.name)}<option value={t.name} disabled={!t.available}>{t.name}{!t.available ? " (not in this build)" : t.produced ? "" : " (nothing publishes it)"}</option>{/each}
      </select>
    {:else if p.kind === "subflow"}
      <select {id} value={shown(v)} disabled={readonly} onchange={(e) => set(p.name, (e.currentTarget as HTMLSelectElement).value)}>
        <option value="">(pick a sub-flow)</option>
        {#each flow.subflows ?? [] as sf (sf.id)}<option value={sf.id}>{sf.name}</option>{/each}
      </select>
    {:else if p.kind === "secret"}
      <div class="secret">
        <span class={v ? "ok" : "amber"}>{v ? "Token set (only its hash is stored)" : "No token yet: the webhook stays off"}</span>
        <button disabled={readonly || !canRun} onclick={() => node && onwebhooktoken(node.id)} title="Generate a new secret token (shown once)">New token…</button>
      </div>
    {:else if p.kind === "map"}
      {@const rows = asMap(v)}
      <div class="map" id={id}>
        {#each rows as [k, x], i (i)}
          <div class="pair">
            <input type="text" class="mono key" value={k} aria-label="{p.name} name {i + 1}" disabled={readonly} onchange={(e) => setMap(p, rows.map((r, j) => (j === i ? [(e.currentTarget as HTMLInputElement).value, r[1]] : r)))} />
            <input type="text" class="mono" value={x} aria-label="{p.name} value {i + 1}" disabled={readonly} onchange={(e) => setMap(p, rows.map((r, j) => (j === i ? [r[0], (e.currentTarget as HTMLInputElement).value] : r)))} />
            <button class="ghost" aria-label="Remove {k}" disabled={readonly} onclick={() => setMap(p, rows.filter((_, j) => j !== i))}>✕</button>
          </div>
        {/each}
        <button class="ghost add" disabled={readonly} onclick={() => setMap(p, [...rows, [`name${rows.length + 1}`, ""]])}>+ add</button>
      </div>
    {:else if p.kind === "list"}
      <input {id} type="text" value={asList(v)} placeholder="a, b, c" disabled={readonly} onchange={(e) => setList(p, (e.currentTarget as HTMLInputElement).value)} />
    {:else if p.kind === "json"}
      <textarea
        {id}
        class="mono"
        rows="4"
        value={jsonDraft[p.name] ?? JSON.stringify(v, null, 2)}
        disabled={readonly}
        oninput={(e) => (jsonDraft = { ...jsonDraft, [p.name]: (e.currentTarget as HTMLTextAreaElement).value })}
        onblur={() => json(p)}
      ></textarea>
      {#if jsonErr[p.name]}<span class="bad small">{jsonErr[p.name]}</span>{/if}
    {:else if p.kind === "long_text" || p.kind === "code" || (p.kind === "template" && shown(v).length > 40)}
      <textarea {id} class:mono={p.kind === "code"} rows={p.kind === "code" ? 6 : 3} value={shown(v)} disabled={readonly} onchange={(e) => set(p.name, (e.currentTarget as HTMLTextAreaElement).value || null)}></textarea>
    {:else}
      <input
        {id}
        type="text"
        class:mono={p.kind === "expr" || p.kind === "regex" || p.kind === "glob" || p.kind === "cron"}
        value={shown(v)}
        disabled={readonly}
        onchange={(e) => set(p.name, (e.currentTarget as HTMLInputElement).value === "" ? null : (e.currentTarget as HTMLInputElement).value)}
      />
    {/if}
    <span class="about">{p.about}{p.min !== undefined && p.max !== undefined ? ` (${p.min}–${p.max})` : ""}</span>
  </div>
{/snippet}

<div class="inspector">
  {#if node && s}
    <header style="--cat: {CATEGORY_VAR[s.category]}">
      <span class="sw" aria-hidden="true"></span>
      <div>
        <div class="t">{s.title}</div>
        <div class="faint mono small">{node.id} · {node.type}</div>
      </div>
    </header>
    <p class="about-node">{s.about}</p>
    {#if s.needs}<p class="needs small">Needs: {s.needs}</p>{/if}
    {#each mine as p (p.message)}<p class="prob {p.severity} small">{p.message}</p>{/each}

    <div class="row">
      <label for="fp-label">label</label>
      <input id="fp-label" type="text" value={node.label ?? ""} placeholder={s.title} disabled={readonly} onchange={(e) => onchange(setLabel(flow, node.id, (e.currentTarget as HTMLInputElement).value))} />
    </div>
    {#each s.params as p (p.name)}
      {@render editor(p)}
    {/each}
    {#if recipe}
      <p class="small dim">{recipe.about}{recipe.params.length ? ` Inputs: ${recipe.params.map((p) => p.name + (p.required ? "*" : "")).join(", ")}.` : ""}</p>
    {/if}

    {#if isTrigger(flow, node.id)}
      <h4>Test run</h4>
      <label class="small dim" for="fp-payload">Payload for a run from this trigger</label>
      <textarea id="fp-payload" class="mono" rows="4" bind:value={payloadText}></textarea>
      {#if payloadErr}<span class="bad small">{payloadErr}</span>{/if}
      <button class="primary" disabled={!canRun} onclick={runFrom} title={canRun ? "Run now, with you watching" : "Running needs the desktop app"}>▶ Run from here</button>
    {/if}

    {#if outputPorts(node).length}
      <h4>Connections</h4>
      {#each outputPorts(node) as port (port)}
        <div class="conn">
          <span class="mono small">{port} →</span>
          {#each edgesFrom(flow, node.id, port) as e (e.to)}
            <span class="chip">
              <button class="link" onclick={() => onselect(e.to.split(".")[0])}>{e.to}</button>
              <button class="ghost x" aria-label="Disconnect {e.from} from {e.to}" disabled={readonly} onclick={() => onchange(disconnect(flow, e))}>✕</button>
            </span>
          {/each}
          <select
            aria-label="Connect {port} to"
            disabled={readonly}
            value=""
            onchange={(e) => {
              const t = (e.currentTarget as HTMLSelectElement).value;
              if (t) link(`${node.id}.${port}`, t);
              (e.currentTarget as HTMLSelectElement).value = "";
            }}
          >
            <option value="">connect to…</option>
            {#each targets as t (t)}<option value={t}>{t}</option>{/each}
          </select>
        </div>
      {/each}
      {#if connectErr}<p class="bad small">{connectErr}</p>{/if}
    {/if}

    <div class="actions">
      {#if !isTrigger(flow, node.id)}
        <button class:on={breakpoints.has(node.id)} onclick={() => ontogglebreakpoint(node.id)} title="Pause before this node (B on the canvas)">{breakpoints.has(node.id) ? "● Breakpoint" : "○ Breakpoint"}</button>
      {/if}
      <button disabled={readonly} onclick={() => onchange(toggleDisabled(flow, node.id))} title="A disabled node passes its message straight on">{node.disabled ? "Enable" : "Disable"}</button>
      <button
        disabled={readonly}
        onclick={() => {
          const d = duplicateNode(flow, node.id);
          onchange(d.flow);
          onselect(d.id);
        }}>Duplicate</button
      >
      <button
        class="warn"
        disabled={readonly}
        onclick={() => {
          onchange(removeNode(flow, node.id));
          onselect(null);
        }}>Delete</button
      >
    </div>
  {:else}
    <h4>Flow</h4>
    <div class="row">
      <label for="fp-name">name</label>
      <input id="fp-name" type="text" value={flow.name} disabled={readonly} onchange={(e) => onchange({ ...flow, name: (e.currentTarget as HTMLInputElement).value.trim() || flow.name })} />
    </div>
    <div class="row">
      <label for="fp-desc">description</label>
      <textarea id="fp-desc" rows="3" value={flow.description ?? ""} disabled={readonly} onchange={(e) => onchange({ ...flow, description: (e.currentTarget as HTMLTextAreaElement).value })}></textarea>
    </div>
    <p class="small dim">{flow.triggers.length} trigger(s), {flow.nodes.length} node(s), {flow.edges.length} wire(s). Select a node to edit it.</p>
    {#if problems.length}
      <h4>Problems</h4>
      <ul class="problems">
        {#each problems as p, i (i)}
          <li class="prob {p.severity} small">
            {#if p.at && findNode(flow, p.at)}<button class="link" onclick={() => onselect(p.at)}>{p.at}</button>:{/if}
            {p.message}
          </li>
        {/each}
      </ul>
    {/if}
    <h4>Keys</h4>
    <ul class="keys small dim">
      <li><kbd>Tab</kbd> to a node, arrows move it (<kbd>Shift</kbd> more)</li>
      <li><kbd>Delete</kbd> removes the node or wire, <kbd>B</kbd> breakpoint</li>
      <li><kbd>F</kbd> fit, <kbd>+</kbd>/<kbd>-</kbd> zoom, drag empty space to pan</li>
      <li><kbd>Ctrl</kbd>+<kbd>Z</kbd> undo, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Z</kbd> redo</li>
    </ul>
  {/if}
</div>

<style>
  .inspector {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
  }
  header {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .sw {
    width: 6px;
    align-self: stretch;
    border-radius: 3px;
    background: var(--cat);
  }
  .t {
    font-weight: 600;
    font-size: 13px;
  }
  .about-node {
    margin: 0;
    color: var(--fg-dim);
  }
  .needs {
    margin: 0;
    color: var(--warn-fg);
  }
  h4 {
    margin: 10px 0 2px;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--fg-dim);
  }
  .row {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .row label {
    color: var(--fg-dim);
    font-size: 11px;
  }
  .row input[type="text"],
  .row input[type="number"],
  .row select,
  .row textarea,
  textarea {
    width: 100%;
    box-sizing: border-box;
  }
  textarea {
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    color: var(--fg);
    padding: 4px 6px;
    font: inherit;
    resize: vertical;
  }
  .row input[type="checkbox"] {
    align-self: flex-start;
  }
  .about {
    color: var(--fg-faint);
    font-size: 11px;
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
  .map {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .pair {
    display: grid;
    grid-template-columns: 34% 1fr auto;
    gap: 3px;
  }
  .pair input {
    min-width: 0;
  }
  .add {
    align-self: flex-start;
  }
  .secret {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .conn {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    align-items: center;
  }
  .conn select {
    flex: 1;
    min-width: 120px;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    border: 1px solid var(--border);
    border-radius: 10px;
    padding-left: 6px;
  }
  .link {
    min-height: 0;
    padding: 0;
    border: none;
    background: none;
    color: var(--accent);
    font-family: var(--mono);
    font-size: 11px;
  }
  .x {
    min-height: 18px;
    padding: 0 4px;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin-top: 10px;
  }
  .actions .on {
    color: var(--red);
  }
  .prob {
    margin: 0;
    padding: 3px 6px;
    border-radius: var(--radius);
  }
  .prob.error {
    background: color-mix(in srgb, var(--red) 12%, transparent);
    color: var(--err-fg);
  }
  .prob.warning {
    background: var(--amber-dim);
    color: var(--warn-fg);
  }
  .problems,
  .keys {
    margin: 0;
    padding-left: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .bad {
    color: var(--red);
  }
</style>
