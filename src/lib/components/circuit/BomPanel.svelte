<script lang="ts">
  import { badge } from "../../circuit/logic";
  import type { Bundle } from "../../circuit/types";

  // Bill of materials grouped by part and value, with who placed each part,
  // and the export buttons (files land next to the circuit).
  let { bundle, onExport, onPick }: { bundle: Bundle; onExport: (kind: string) => void; onPick: (ref: string) => void } = $props();

  const groups = $derived.by(() => {
    const m = new Map<string, { part: string; value: string; refs: string[]; by: string[] }>();
    for (const p of bundle.circuit.parts) {
      const k = `${p.part}|${p.value}`;
      const g = m.get(k) ?? { part: p.part, value: p.value, refs: [], by: [] };
      g.refs.push(p.ref);
      const b = badge(p.origin);
      if (!g.by.includes(b)) g.by.push(b);
      m.set(k, g);
    }
    return [...m.values()];
  });
  const total = $derived(bundle.circuit.parts.length);
</script>

<div class="bom">
  <div class="bar small">
    <b>{total} parts, {groups.length} lines</b>
    <span class="spacer"></span>
    {#each [["bom", "BOM CSV + note"], ["pnp", "Pick & place"], ["kicad", "KiCad"], ["gerbers", "Gerbers + drill"], ["dsn", "Specctra (Freerouting)"], ["svg", "SVG"], ["png", "PNG"], ["wiring", "Wiring note"], ["all", "Everything"]] as [k, l] (k)}
      <button class="ghost" onclick={() => onExport(k)}>{l}</button>
    {/each}
  </div>
  <table class="small">
    <thead><tr><th>Qty</th><th>Refs</th><th>Part</th><th>Value</th><th>Placed by</th></tr></thead>
    <tbody>
      {#each groups as g (g.part + g.value)}
        <tr>
          <td>{g.refs.length}</td>
          <td>{#each g.refs as r (r)}<button class="link mono" onclick={() => onPick(r)}>{r}</button> {/each}</td>
          <td class="mono">{g.part}</td>
          <td>{g.value}</td>
          <td class="faint">{g.by.join(", ")}</td>
        </tr>
      {/each}
    </tbody>
  </table>
  <p class="faint small">Freerouting is not bundled: export Specctra, route it in Freerouting yourself, and import the session in KiCad. The built-in router needs nothing extra.</p>
</div>

<style>
  .bom {
    overflow: auto;
    padding: 6px;
  }
  .bar {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
    align-items: center;
    margin-bottom: 6px;
  }
  .spacer {
    flex: 1;
  }
  table {
    width: 100%;
    border-collapse: collapse;
  }
  th,
  td {
    text-align: left;
    padding: 3px 6px;
    border-bottom: 1px solid var(--border);
  }
  .link {
    background: none;
    border: none;
    color: var(--accent);
    padding: 0;
    cursor: pointer;
  }
</style>
