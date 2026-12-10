<script lang="ts">
  import type { BoolOp, DesignDoc, DesignObject, ParamValue, Vec3 } from "../../design/doc";
  import { label } from "../../design/compile";
  import { align, arrayLinear, arrayPolar, booleanOp, byId, distribute, group, mirror, patchObject, setParam, setTransform, ungroup, worldBounds, type Axis } from "../../design/ops";
  import { boxCenter, unionBoxes } from "../../design/math";
  import { DEFAULT_COLOR } from "../../design/scene";
  import { api, type CadParam } from "../../api";
  import { designDir } from "../../design/doc";
  import { resolveFrom } from "../../design/files";
  import ScadCustomizer from "../ScadCustomizer.svelte";

  // Numeric transform fields, colour, locks and parameters for the selection,
  // plus the arrange ops (align, distribute, mirror, arrays, booleans).
  let { doc, selection, onchange, onselect, designPath = "" }: { doc: DesignDoc; selection: string[]; onchange: (next: DesignDoc) => void; onselect: (ids: string[]) => void; designPath?: string } = $props();

  const first = $derived<DesignObject | null>(selection.length ? (byId(doc, selection[0]) ?? null) : null);
  const many = $derived(selection.length > 1);
  let arrCount = $state(3);
  let arrStep = $state<Vec3>([20, 0, 0]);
  let polCount = $state(6);
  let polAngle = $state(360);
  let axis = $state<Axis>("x");

  const fmt = (n: number) => String(Math.round(n * 1000) / 1000);

  function setVec(kind: "position" | "rotation" | "scale", i: number, v: number): void {
    if (!first || !Number.isFinite(v)) return;
    const cur = [...first.transform[kind]] as Vec3;
    cur[i] = v;
    onchange(setTransform(doc, first.id, { [kind]: cur }));
  }

  function setP(name: string, raw: string, was: ParamValue): void {
    if (!first) return;
    let v: ParamValue = raw;
    if (typeof was === "number") v = Number(raw);
    else if (typeof was === "boolean") v = raw === "true";
    else if (Array.isArray(was)) v = raw.split(",").map((x) => Number(x.trim()));
    if (typeof v === "number" && !Number.isFinite(v)) return;
    onchange(setParam(doc, first.id, name, v));
  }

  // ---- customizer of a placed .scad part (its own top-level variables)
  let partParams = $state.raw<CadParam[]>([]);
  let partParamsFor = $state("");
  let partErr = $state("");
  const scadFile = $derived(first?.source.kind === "file" && !first.source.call && /\.scad$/i.test(first.source.path) ? resolveFrom(designDir(designPath), first.source.path) : null);
  $effect(() => {
    const f = scadFile;
    if (!f) {
      partParams = [];
      partParamsFor = "";
      return;
    }
    if (f === partParamsFor) return;
    partParamsFor = f;
    partErr = "";
    void api
      .readFile(f)
      .then((r) => api.cadParams(r.text ?? ""))
      .then(
        (ps) => {
          if (partParamsFor === f) partParams = ps;
        },
        (e) => {
          partParams = [];
          partErr = String(e);
        },
      );
  });

  function setPartParam(name: string, v: unknown): void {
    if (!first || first.source.kind !== "file") return;
    const params = { ...(first.source.params ?? {}), [name]: v as ParamValue };
    const src = { ...first.source, params };
    onchange({ ...doc, objects: doc.objects.map((o) => (o.id === first.id ? { ...o, source: src } : o)) });
  }

  function resetPartParams(): void {
    if (!first || first.source.kind !== "file") return;
    const { params: _drop, ...src } = first.source;
    void _drop;
    onchange({ ...doc, objects: doc.objects.map((o) => (o.id === first.id ? { ...o, source: src } : o)) });
  }

  function setCall(call: string): void {
    if (!first || (first.source.kind !== "library" && first.source.kind !== "file")) return;
    const src = { ...first.source, call: call.trim() };
    onchange({ ...doc, objects: doc.objects.map((o) => (o.id === first.id ? { ...o, source: src } : o)) });
  }

  function toggleLock(k: "move" | "rotate" | "scale" | "delete"): void {
    if (!first) return;
    const locks = { ...(first.locks ?? {}) };
    if (locks[k]) delete locks[k];
    else locks[k] = true;
    onchange(patchObject(doc, first.id, { locks }));
  }

  function bool(op: BoolOp): void {
    const r = booleanOp(doc, selection, op);
    onchange(r.doc);
    onselect([r.id]);
  }

  function doGroup(): void {
    const r = group(doc, selection);
    onchange(r.doc);
    onselect([r.id]);
  }

  function centre(): Vec3 {
    const b = unionBoxes(selection.map((id) => worldBounds(doc, id)));
    return b ? boxCenter(b) : [0, 0, 0];
  }

  const defaults: Record<string, Record<string, ParamValue>> = {
    cube: { size: [10, 10, 10], center: false },
    sphere: { r: 5 },
    cylinder: { h: 10, r: 5, center: false },
    cone: { h: 10, r1: 5, r2: 0, center: false },
    torus: { R: 10, r: 2 },
  };
  const params = $derived.by(() => {
    if (first?.source.kind !== "primitive") return [] as [string, ParamValue][];
    const d = defaults[first.source.shape] ?? {};
    return Object.entries({ ...d, ...first.source.params });
  });
</script>

<div class="insp">
  {#if !first}
    <p class="faint small">Select an object (click it, Shift-click to add, or use the box tool). Drop parts from the palette or the Library.</p>
  {:else}
    <div class="title">
      <strong>{many ? `${selection.length} selected` : label(first)}</strong>
      {#if !many && first.origin === "ai"}<span class="badge ai" title="Added by an AI{first.by ? `: ${first.by}` : ''}">🤖 AI</span>{/if}
      <span class="faint small mono">{many ? "" : first.id}</span>
    </div>
    {#if !many}
      {#each [["position", "Position (mm)"], ["rotation", "Rotation (°)"], ["scale", "Scale"]] as const as [k, title] (k)}
        <div class="vec">
          <span class="lbl">{title}</span>
          {#each [0, 1, 2] as i (i)}
            <input
              type="number"
              step={k === "rotation" ? 15 : k === "scale" ? 0.1 : doc.grid.size || 1}
              value={fmt(first.transform[k][i])}
              disabled={(k === "position" && first.locks?.move) || (k === "rotation" && first.locks?.rotate) || (k === "scale" && first.locks?.scale)}
              aria-label="{k} {'xyz'[i]}"
              onchange={(e) => setVec(k, i, +e.currentTarget.value)}
            />
          {/each}
        </div>
      {/each}
      <div class="rowf">
        <span class="lbl">Colour</span>
        <input type="color" value={first.color ?? DEFAULT_COLOR} onchange={(e) => onchange(patchObject(doc, first.id, { color: e.currentTarget.value }))} />
        <span class="lbl">Locks</span>
        {#each ["move", "rotate", "scale", "delete"] as const as k (k)}
          <button class="ghost tiny" class:on={first.locks?.[k]} onclick={() => toggleLock(k)} title="Lock {k}">{k}</button>
        {/each}
      </div>
      {#if first.source.kind === "primitive"}
        <h5>{first.source.shape}</h5>
        {#each params as [n, v] (n)}
          <label class="rowf">
            <span class="lbl">{n}</span>
            {#if typeof v === "boolean"}
              <input type="checkbox" checked={v} onchange={(e) => setP(n, String(e.currentTarget.checked), v)} />
            {:else}
              <input class="mono" value={Array.isArray(v) ? v.join(", ") : String(v)} onchange={(e) => setP(n, e.currentTarget.value, v)} />
            {/if}
          </label>
        {/each}
      {:else if first.source.kind === "library" || first.source.kind === "file"}
        <h5>{first.source.kind === "library" ? `${first.source.lib ?? "library"} part` : first.source.path}</h5>
        <textarea class="mono call" rows="2" value={first.source.call ?? ""} onchange={(e) => setCall(e.currentTarget.value)} title="The module call; edit an argument and press Tab to re-render this part only"></textarea>
        {#if scadFile && partParams.length && first.source.kind === "file"}
          <div class="pc-head"><h5>Customizer</h5><button class="ghost tiny" onclick={resetPartParams} title="Back to the file's defaults for this part">Reset</button></div>
          <ScadCustomizer params={partParams} values={first.source.params ?? {}} onset={setPartParam} />
          <p class="faint small">Values apply to this placed copy only; the file keeps its defaults.</p>
        {:else if scadFile && partErr}
          <p class="faint small">Could not read {scadFile}: {partErr}</p>
        {/if}
        {#if first.source.kind === "library"}<div class="faint small mono">{first.source.includes.join(" · ")}</div>{/if}
      {:else if first.source.kind === "group"}
        <h5>{first.source.op ? `${first.source.op} (first part is the base)` : "group"}</h5>
        <button class="ghost small" onclick={() => onchange(ungroup(doc, first.id))}>Ungroup</button>
      {/if}
    {/if}

    <h5>Arrange</h5>
    <div class="rowf">
      <select bind:value={axis} aria-label="Axis">
        <option value="x">X</option><option value="y">Y</option><option value="z">Z</option>
      </select>
      {#if many}
        <button class="ghost tiny" onclick={() => onchange(align(doc, selection, axis, "min"))} title="Align minimum faces">⇤ min</button>
        <button class="ghost tiny" onclick={() => onchange(align(doc, selection, axis, "center"))} title="Align centres">↔ mid</button>
        <button class="ghost tiny" onclick={() => onchange(align(doc, selection, axis, "max"))} title="Align maximum faces">⇥ max</button>
        <button class="ghost tiny" disabled={selection.length < 3} onclick={() => onchange(distribute(doc, selection, axis))} title="Equal spacing (3 or more)">Distribute</button>
      {/if}
      <button class="ghost tiny" onclick={() => { const r = mirror(doc, selection, axis, centre()["xyz".indexOf(axis)]); onchange(r.doc); onselect(r.ids); }} title="Mirrored copy across the selection's centre plane">Mirror</button>
    </div>
    {#if !many}
      <div class="rowf">
        <span class="lbl">Array</span>
        <input type="number" min="2" max="500" bind:value={arrCount} aria-label="Count" class="n" />
        {#each [0, 1, 2] as i (i)}<input type="number" bind:value={arrStep[i]} aria-label="Step {'xyz'[i]}" class="n" />{/each}
        <button class="ghost tiny" onclick={() => { const r = arrayLinear(doc, first.id, arrCount, arrStep); onchange(r.doc); }}>Linear</button>
      </div>
      <div class="rowf">
        <span class="lbl">Polar</span>
        <input type="number" min="2" max="500" bind:value={polCount} aria-label="Count" class="n" />
        <input type="number" bind:value={polAngle} aria-label="Angle" class="n" />°
        <button class="ghost tiny" onclick={() => { const r = arrayPolar(doc, first.id, polCount, { center: [0, 0, 0], axis, angle: polAngle }); onchange(r.doc); }} title="Copies around the {axis.toUpperCase()} axis through the origin">Around {axis.toUpperCase()}</button>
      </div>
    {:else}
      <div class="rowf">
        <button class="ghost tiny" onclick={doGroup} title="Group (Ctrl+G)">Group</button>
        <button class="ghost tiny" onclick={() => bool("union")}>Union</button>
        <button class="ghost tiny" onclick={() => bool("difference")} title="The first selected is the base">Difference</button>
        <button class="ghost tiny" onclick={() => bool("intersection")}>Intersect</button>
      </div>
    {/if}
  {/if}
</div>

<style>
  .pc-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .insp {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12px;
  }
  .title {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .badge.ai {
    font-size: 10px;
    padding: 0 5px;
    border-radius: 8px;
    border: 1px solid var(--border);
  }
  .vec,
  .rowf {
    display: flex;
    gap: 4px;
    align-items: center;
    flex-wrap: wrap;
  }
  .vec input {
    width: 62px;
  }
  .n {
    width: 52px;
  }
  .lbl {
    min-width: 58px;
    color: var(--fg-dim, #9ca3af);
    font-size: 11px;
  }
  .call {
    width: 100%;
    font-size: 11px;
  }
  h5 {
    margin: 6px 0 0;
    font-size: 11px;
    color: var(--fg-dim, #9ca3af);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .tiny {
    min-height: 0;
    padding: 1px 6px;
  }
  .on {
    color: var(--amber, #f59e0b);
  }
  .small {
    font-size: 11px;
  }
</style>
