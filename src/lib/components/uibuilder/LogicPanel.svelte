<script lang="ts">
  import { untrack } from "svelte";
  import { esp32Pins, paramFields, parseParam, type ParamField } from "../../uibuilder/schema";
  import { isIdent } from "../../uibuilder/ops";
  import type { Catalog, Design, Json, Op, Problem, Settings, StateType } from "../../uibuilder/types";

  // State variables, handlers (kind-specific forms, GPIO pin pickers), theme and settings.
  let {
    design,
    catalog,
    problems,
    apply,
    setSettings,
    pending = $bindable(null),
  }: {
    design: Design;
    catalog: Catalog;
    problems: Problem[];
    apply: (op: Op) => void;
    setSettings: (patch: Partial<Settings>) => void;
    /** A handler to create for a node's event (from the properties panel). */
    pending?: { node: string; event: string } | null;
  } = $props();

  // ---- state
  let vName = $state("");
  let vType = $state<StateType>("bool");
  let vDefault = $state("");
  function addVar(): void {
    const def: Json = vType === "bool" ? vDefault === "true" : vType === "string" ? vDefault : Number(vDefault || 0);
    apply({ op: "add_state", name: vName.trim(), type: vType, default: def });
    vName = "";
    vDefault = "";
  }

  // ---- handlers
  let editing = $state<string | null>(null);
  let hId = $state("");
  let hKind = $state("set_state");
  let hParams = $state<Record<string, string>>({});
  const kind = $derived(catalog.handler_kinds.find((k) => k.kind === hKind));
  const fields = $derived(kind ? paramFields(kind) : []);

  function edit(id: string | null): void {
    editing = id;
    const h = design.handlers.find((x) => x.id === id);
    hId = h?.id ?? "";
    hKind = h?.kind ?? hKind;
    hParams = {};
    for (const [k, v] of Object.entries(h?.params ?? {})) {
      if (k === "code" && v && typeof v === "object") for (const [t, c] of Object.entries(v)) hParams[`code:${t}`] = String(c);
      else hParams[k] = typeof v === "string" ? v : JSON.stringify(v);
    }
  }

  $effect(() => {
    const p = pending;
    if (p)
      untrack(() => {
        edit(null);
        editing = "";
        hId = `${p.node}_${p.event}`.replace(/[^a-z0-9_]/g, "_").slice(0, 40);
      });
  });

  function save(): void {
    const params: Record<string, Json> = {};
    for (const f of fields) {
      if (f.type === "map") {
        const code: Record<string, Json> = {};
        for (const t of catalog.targets) if (hParams[`code:${t.id}`]?.trim()) code[t.id] = hParams[`code:${t.id}`];
        if (Object.keys(code).length) params.code = code;
        continue;
      }
      const v = parseParam(f, hParams[f.name] ?? "");
      if (v !== undefined) params[f.name] = v;
    }
    const id = hId.trim() && isIdent(hId.trim()) ? hId.trim() : undefined;
    apply({ op: "add_handler", kind: hKind, params, id });
    if (pending && id) apply({ op: "connect", id: pending.node, event: pending.event, handler: id });
    pending = null;
    editing = null;
  }

  function choices(f: ParamField): { value: string; label: string }[] {
    if (f.type === "var") return design.state.map((v) => ({ value: v.name, label: `${v.name} (${v.type})` }));
    if (f.type === "page") return design.pages.map((p) => ({ value: p.id, label: p.title }));
    if (f.type === "handler") return design.handlers.filter((h) => h.kind !== "timer" && h.id !== hId).map((h) => ({ value: h.id, label: `${h.id} · ${h.kind}` }));
    if (f.type === "collection") return (design.collections ?? []).map((c) => ({ value: c.name, label: c.label || c.name }));
    if (f.type === "pin") return esp32Pins(hKind === "gpio_write").map((p) => ({ value: String(p.pin), label: `GPIO ${p.pin}${p.note ? ` · ${p.note}` : ""}` }));
    if (f.type === "enum") return f.options.map((o) => ({ value: o, label: o }));
    return [];
  }
  const describe = (params: Record<string, Json>) =>
    Object.entries(params)
      .filter(([k]) => k !== "code")
      .map(([k, v]) => `${k}=${typeof v === "string" ? v : JSON.stringify(v)}`)
      .join(" ");
</script>

<div class="logic">
  <h5>State</h5>
  {#each design.state as v (v.name)}
    <div class="line">
      <code>{v.name}</code> <span class="faint">{v.type} = {JSON.stringify(v.default)}</span>
      <span class="spacer"></span>
      <button class="ghost small" onclick={() => apply({ op: "remove_state", name: v.name })} aria-label="Remove {v.name}" title="Remove (unbinds it everywhere)">✕</button>
    </div>
  {:else}
    <p class="faint small">No variables yet. Bind them to props to show device values or keep what users enter.</p>
  {/each}
  <form
    class="line"
    onsubmit={(e) => {
      e.preventDefault();
      addVar();
    }}
  >
    <input class="grow" bind:value={vName} placeholder="name" aria-label="Variable name" spellcheck="false" />
    <select bind:value={vType} aria-label="Type">{#each catalog.state_types as t (t)}<option value={t}>{t}</option>{/each}</select>
    {#if vType === "bool"}
      <select bind:value={vDefault} aria-label="Default"><option value="">false</option><option value="true">true</option></select>
    {:else}
      <input class="def" bind:value={vDefault} placeholder="default" aria-label="Default" />
    {/if}
    <button class="small" type="submit" disabled={!isIdent(vName.trim())}>Add</button>
  </form>

  <h5>Handlers <button class="ghost small" onclick={() => (edit(null), (editing = ""))}>+ new</button></h5>
  {#each design.handlers as h (h.id)}
    {@const bad = problems.filter((p) => p.at === h.id)}
    <div class="line" class:on={editing === h.id}>
      <button class="link" onclick={() => edit(h.id)}><code>{h.id}</code></button>
      <span class="faint ell">{h.kind} {describe(h.params)}</span>
      <span class="spacer"></span>
      <button class="ghost small" onclick={() => apply({ op: "remove_handler", id: h.id })} aria-label="Remove {h.id}">✕</button>
    </div>
    {#each bad as p, i (i)}<p class="small" class:err={p.severity === "error"} class:warn={p.severity === "warning"}>{p.message}</p>{/each}
  {/each}

  {#if editing !== null}
    <div class="editor">
      {#if pending}<p class="small faint">For <code>{pending.node}</code> on {pending.event}</p>{/if}
      <div class="grid">
        <label for="uib-h-id">id</label>
        <input id="uib-h-id" bind:value={hId} placeholder="auto" spellcheck="false" disabled={!!editing} />
        <label for="uib-h-kind">kind</label>
        <select id="uib-h-kind" bind:value={hKind}>{#each catalog.handler_kinds as k (k.kind)}<option value={k.kind}>{k.kind}</option>{/each}</select>
      </div>
      {#if kind}<p class="small faint">{kind.about}</p>{/if}
      <div class="grid">
        {#each fields as f (f.name)}
          {#if f.type === "map"}
            <label for="uib-h-code" class="span">code for {design.target}{f.optional ? "" : " *"}</label>
            <textarea id="uib-h-code" class="span mono" rows="6" spellcheck="false" bind:value={hParams[`code:${design.target}`]} placeholder="Code inserted in a user-code region. State: s_name (C++), state[&quot;name&quot;] (Python), MN.get/MN.set (HTML), ui.name / set() (Svelte)."></textarea>
          {:else}
            <label for="uib-h-{f.name}">{f.name}{f.optional ? "" : " *"}</label>
            {#if f.type === "mapping"}
              <input id="uib-h-{f.name}" class="mono" bind:value={hParams[f.name]} placeholder={'{"id": "selected_id"}'} spellcheck="false" />
            {:else if choices(f).length || ["var", "page", "handler", "pin", "enum", "collection"].includes(f.type)}
              <select id="uib-h-{f.name}" bind:value={hParams[f.name]}>
                <option value="">{f.optional ? "(default)" : "choose…"}</option>
                {#each choices(f) as c (c.value)}<option value={c.value}>{c.label}</option>{/each}
              </select>
            {:else}
              <input id="uib-h-{f.name}" type={f.type === "int" || f.type === "number" ? "number" : "text"} bind:value={hParams[f.name]} spellcheck="false" />
            {/if}
          {/if}
        {/each}
      </div>
      <div class="line">
        <button class="primary small" onclick={save}>{editing ? "Save" : "Add handler"}</button>
        <button class="ghost small" onclick={() => ((editing = null), (pending = null))}>Cancel</button>
      </div>
    </div>
  {/if}

  <h5>Theme</h5>
  <div class="grid">
    <label for="uib-th-p">preset</label>
    <select id="uib-th-p" value={design.theme.preset} onchange={(e) => apply({ op: "set_theme", preset: e.currentTarget.value })}>{#each catalog.themes as t (t)}<option value={t}>{t}</option>{/each}</select>
    <label for="uib-th-m">mode</label>
    <select id="uib-th-m" value={design.theme.mode ?? ""} onchange={(e) => apply({ op: "set_theme", mode: e.currentTarget.value })}>
      <option value="">preset's</option>
      {#each catalog.modes as m (m)}<option value={m}>{m === "auto" ? "follow the system" : m}</option>{/each}
    </select>
    {#if design.theme.preset === "brand"}
      <label for="uib-th-h">brand hue</label>
      <input id="uib-th-h" type="range" min="0" max="360" value={design.theme.hue ?? 220} onchange={(e) => apply({ op: "set_theme", hue: Number(e.currentTarget.value) })} style="accent-color: hsl({design.theme.hue ?? 220} 70% 45%)" />
    {/if}
    <label for="uib-th-a">accent</label>
    <div class="line">
      <input id="uib-th-a" type="color" value={design.theme.accent || "#4f9dff"} onchange={(e) => apply({ op: "set_theme", accent: e.currentTarget.value })} />
      {#if design.theme.accent}<button class="ghost small" onclick={() => apply({ op: "set_theme", accent: "" })}>preset's</button>{/if}
    </div>
    <label for="uib-th-r">corners</label>
    <select id="uib-th-r" value={design.theme.radius} onchange={(e) => apply({ op: "set_theme", radius: e.currentTarget.value })}>{#each catalog.radii as t (t)}<option value={t}>{t}</option>{/each}</select>
    <label for="uib-th-f">font</label>
    <select id="uib-th-f" value={design.theme.font} onchange={(e) => apply({ op: "set_theme", font: e.currentTarget.value })}>{#each catalog.fonts as t (t)}<option value={t}>{t}</option>{/each}</select>
  </div>

  <h5>Website</h5>
  <div class="grid">
    <label for="uib-s-site">site URL</label>
    <input id="uib-s-site" value={design.settings.site_url ?? ""} placeholder="https://example.com" onchange={(e) => setSettings({ site_url: e.currentTarget.value.trim() })} spellcheck="false" />
    <label for="uib-s-desc">description</label>
    <input id="uib-s-desc" value={design.settings.description ?? ""} placeholder="for search engines" onchange={(e) => setSettings({ description: e.currentTarget.value })} />
  </div>

  <h5>Device link</h5>
  <div class="grid">
    <label for="uib-s-api" title="HTML/Svelte: talk to a device running this design's ESP32/MicroPython/Python output">device URL</label>
    <input id="uib-s-api" value={design.settings.api_base ?? ""} placeholder="empty = simulate GPIO" onchange={(e) => setSettings({ api_base: e.currentTarget.value.trim() })} spellcheck="false" />
    <label for="uib-s-poll">poll ms</label>
    <input id="uib-s-poll" type="number" min="200" value={design.settings.poll_ms} onchange={(e) => setSettings({ poll_ms: Math.max(200, Number(e.currentTarget.value) || 1000) })} />
    <label for="uib-s-host" title="Device targets: Wi-Fi access point name when the network is not found">AP name</label>
    <input id="uib-s-host" value={design.settings.hostname ?? ""} placeholder="mn-<design>" onchange={(e) => setSettings({ hostname: e.currentTarget.value.trim() })} spellcheck="false" />
  </div>
</div>

<style>
  .logic {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
  }
  h5 {
    margin: 6px 0 0;
    font-size: 11px;
    color: var(--fg-dim);
    text-transform: uppercase;
    letter-spacing: 0.04em;
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .line {
    display: flex;
    gap: 4px;
    align-items: center;
    min-width: 0;
  }
  .line.on {
    color: var(--accent);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .def {
    width: 70px;
  }
  .ell {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  .spacer {
    flex: 1;
  }
  .grid {
    display: grid;
    grid-template-columns: 76px 1fr;
    gap: 4px 6px;
    align-items: center;
  }
  .grid label {
    color: var(--fg-dim);
  }
  .span {
    grid-column: 1 / -1;
  }
  .mono {
    font-family: var(--mono, monospace);
    font-size: 12px;
  }
  .editor {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    background: var(--panel);
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    color: var(--accent);
    cursor: pointer;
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
