<script lang="ts">
  // OpenSCAD customizer controls, shared by the CAD Render view (the whole file)
  // and the Assembly view's part panel (one placed .scad part).
  import type { CadParam } from "../api";

  let { params, values, onset }: { params: CadParam[]; values: Record<string, unknown>; onset: (name: string, v: unknown) => void } = $props();

  const groups = $derived([...new Set(params.map((p) => p.group))]);
  const current = (p: CadParam): unknown => (p.name in values ? values[p.name] : p.default);
  const setValue = (n: string, v: unknown): void => onset(n, v);
</script>

  {#each groups as g (g)}
    <details open>
      <summary>{g}</summary>
      {#each params.filter((p) => p.group === g) as p (p.name)}
        <label class="param" title={p.description || p.name}>
          <span class="pname">{p.description || p.name}</span>
          {#if p.widget.type === "slider"}
            <span class="row">
              <input type="range" min={p.widget.min} max={p.widget.max} step={p.widget.step} value={Number(current(p))} oninput={(e) => setValue(p.name, +e.currentTarget.value)} aria-label={p.name} />
              <input type="number" class="num" min={p.widget.min} max={p.widget.max} step={p.widget.step} value={Number(current(p))} onchange={(e) => setValue(p.name, +e.currentTarget.value)} />
            </span>
          {:else if p.widget.type === "dropdown"}
            <select value={JSON.stringify(current(p))} onchange={(e) => setValue(p.name, JSON.parse(e.currentTarget.value))} aria-label={p.name}>
              {#each p.widget.choices as c (JSON.stringify(c.value))}<option value={JSON.stringify(c.value)}>{c.label}</option>{/each}
            </select>
          {:else if p.widget.type === "checkbox"}
            <input type="checkbox" checked={Boolean(current(p))} onchange={(e) => setValue(p.name, e.currentTarget.checked)} aria-label={p.name} />
          {:else if p.widget.type === "number"}
            <input type="number" class="num" value={Number(current(p))} step="any" onchange={(e) => setValue(p.name, +e.currentTarget.value)} aria-label={p.name} />
          {:else if p.widget.type === "text"}
            <input type="text" value={String(current(p))} maxlength={p.widget.max_length ?? undefined} onchange={(e) => setValue(p.name, e.currentTarget.value)} aria-label={p.name} />
          {:else if p.widget.type === "vector"}
            <span class="row">
              {#each current(p) as number[] as v, i (i)}
                <input type="number" class="num" value={v} step={p.widget.step ?? "any"} min={p.widget.min ?? undefined} max={p.widget.max ?? undefined}
                  onchange={(e) => { const arr = [...(current(p) as number[])]; arr[i] = +e.currentTarget.value; setValue(p.name, arr); }} />
              {/each}
            </span>
          {/if}
        </label>
      {/each}
    </details>
  {/each}

<style>
  details {
    margin: 4px 0;
  }
  summary {
    cursor: pointer;
    color: var(--fg-dim);
  }
  .param {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin: 6px 0;
  }
  .pname {
    color: var(--fg-dim);
  }
  .row {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .row input[type="range"] {
    flex: 1;
    min-width: 0;
  }
  .num {
    width: 64px;
  }
</style>
