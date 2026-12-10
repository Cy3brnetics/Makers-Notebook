<script lang="ts">
  import { isIdent } from "../../uibuilder/ops";
  import type { Catalog, Design, Field, Json, Op, Problem } from "../../uibuilder/types";

  // Collections: typed records with validation rules (the backends, the API
  // client and the forms all use them), and their seed records.
  let { design, catalog, problems, apply }: { design: Design; catalog: Catalog; problems: Problem[]; apply: (op: Op) => void } = $props();
  let newName = $state("");
  let openColl = $state<string | null>(null);
  let seedText = $state("");
  let seedError = $state("");

  const num = (v: string): number | undefined => (v.trim() === "" || Number.isNaN(Number(v)) ? undefined : Number(v));
  function setField(coll: string, f: Field, patch: Partial<Field>): void {
    const next: Field = { ...f, ...patch };
    for (const k of Object.keys(next) as (keyof Field)[]) if (next[k] === undefined || next[k] === "" || (Array.isArray(next[k]) && !(next[k] as string[]).length)) delete next[k];
    apply({ op: "add_field", collection: coll, field: next });
  }
  function addField(coll: string): void {
    const c = design.collections?.find((x) => x.name === coll);
    let i = (c?.fields.length ?? 0) + 1;
    while (c?.fields.some((f) => f.name === "field_" + i)) i++;
    apply({ op: "add_field", collection: coll, field: { name: "field_" + i, type: "text" } });
  }
  function toggle(name: string): void {
    openColl = openColl === name ? null : name;
    const c = design.collections?.find((x) => x.name === name);
    seedText = JSON.stringify(c?.seed ?? [], null, 1);
    seedError = "";
  }
  function saveSeed(coll: string): void {
    try {
      const v = JSON.parse(seedText) as Json;
      if (!Array.isArray(v)) throw new Error("seed must be a JSON array of records");
      apply({ op: "set_seed", collection: coll, records: v as Record<string, Json>[] });
      seedError = "";
    } catch (e) {
      seedError = e instanceof Error ? e.message : String(e);
    }
  }
</script>

<div class="data">
  <h5>Collections</h5>
  {#if !(design.collections ?? []).length}<p class="faint small">Collections are typed records (products, notes, parts…). Lists, tables, card grids and record forms show them; backends store them in SQLite.</p>{/if}
  {#each design.collections ?? [] as c (c.name)}
    {@const bad = problems.filter((p) => p.at === c.name)}
    <div class="coll">
      <div class="line">
        <button class="link" onclick={() => toggle(c.name)} aria-expanded={openColl === c.name}><code>{c.name}</code></button>
        <span class="faint">{c.fields.length} fields · {c.seed?.length ?? 0} records</span>
        <span class="spacer"></span>
        <button class="ghost small" onclick={() => apply({ op: "remove_collection", name: c.name })} aria-label="Remove collection {c.name}">✕</button>
      </div>
      {#each bad as p, i (i)}<p class="small" class:err={p.severity === "error"} class:warn={p.severity === "warning"}>{p.message}</p>{/each}
      {#if openColl === c.name}
        <table class="fields">
          <thead><tr><th>field</th><th>type</th><th title="required">req</th><th>min</th><th>max</th><th>options / ref</th><th></th></tr></thead>
          <tbody>
            {#each c.fields as f (f.name)}
              <tr>
                <td><input class="mono" value={f.name} aria-label="Field name" onchange={(e) => { const n = e.currentTarget.value.trim(); if (isIdent(n) && n !== f.name) { apply({ op: "remove_field", collection: c.name, name: f.name }); apply({ op: "add_field", collection: c.name, field: { ...f, name: n } }); } }} /></td>
                <td><select value={f.type} aria-label="Type of {f.name}" onchange={(e) => setField(c.name, f, { type: e.currentTarget.value, options: e.currentTarget.value === "enum" ? (f.options?.length ? f.options : ["a", "b"]) : undefined, ref: e.currentTarget.value === "ref" ? (design.collections ?? []).find((x) => x.name !== c.name)?.name ?? c.name : undefined })}>{#each catalog.field_types as t (t)}<option value={t}>{t}</option>{/each}</select></td>
                <td><input type="checkbox" checked={!!f.required} aria-label="{f.name} required" onchange={(e) => setField(c.name, f, { required: e.currentTarget.checked || undefined })} /></td>
                <td><input class="n" type="number" value={f.min ?? ""} aria-label="{f.name} minimum" onchange={(e) => setField(c.name, f, { min: num(e.currentTarget.value) })} /></td>
                <td><input class="n" type="number" value={f.max ?? ""} aria-label="{f.name} maximum" onchange={(e) => setField(c.name, f, { max: num(e.currentTarget.value) })} /></td>
                <td>
                  {#if f.type === "enum"}<input value={(f.options ?? []).join(", ")} aria-label="{f.name} options" onchange={(e) => setField(c.name, f, { options: e.currentTarget.value.split(",").map((x) => x.trim()).filter(Boolean) })} />
                  {:else if f.type === "ref"}<select value={f.ref ?? ""} aria-label="{f.name} refers to" onchange={(e) => setField(c.name, f, { ref: e.currentTarget.value })}>{#each design.collections ?? [] as o (o.name)}<option value={o.name}>{o.name}</option>{/each}</select>{/if}
                </td>
                <td><button class="ghost small" onclick={() => apply({ op: "remove_field", collection: c.name, name: f.name })} aria-label="Remove field {f.name}">✕</button></td>
              </tr>
            {/each}
          </tbody>
        </table>
        <div class="line"><button class="small" onclick={() => addField(c.name)}>+ field</button><span class="faint small">min/max: length for text, value for numbers</span></div>
        <label class="small faint" for="uib-seed-{c.name}">Seed records (JSON)</label>
        <textarea id="uib-seed-{c.name}" class="mono" rows="6" bind:value={seedText} spellcheck="false"></textarea>
        <div class="line"><button class="small" onclick={() => saveSeed(c.name)}>Save seed</button>{#if seedError}<span class="err small">{seedError}</span>{/if}</div>
      {/if}
    </div>
  {/each}
  <form
    class="line"
    onsubmit={(e) => {
      e.preventDefault();
      apply({ op: "add_collection", name: newName.trim(), fields: [{ name: "name", type: "text", required: true }] });
      openColl = newName.trim();
      seedText = "[]";
      newName = "";
    }}
  >
    <input class="grow mono" bind:value={newName} placeholder="collection name, e.g. parts" aria-label="New collection name" spellcheck="false" />
    <button class="small" type="submit" disabled={!isIdent(newName.trim())}>Add</button>
  </form>
</div>

<style>
  .data {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
  }
  h5 {
    margin: 6px 0 0;
    font-size: 11px;
    color: var(--fg-dim);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .coll {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .line {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .spacer {
    flex: 1;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .fields {
    width: 100%;
    border-collapse: collapse;
  }
  .fields th {
    text-align: left;
    color: var(--fg-dim);
    font-weight: 500;
  }
  .fields td {
    padding: 1px 2px;
  }
  .fields input:not([type="checkbox"]),
  .fields select {
    width: 100%;
    min-width: 0;
    font-size: 11px;
  }
  .n {
    max-width: 52px;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    color: var(--accent);
    cursor: pointer;
  }
  .mono {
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
