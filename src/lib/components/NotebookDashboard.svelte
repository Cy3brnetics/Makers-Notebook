<script lang="ts">
  import { nbApi, type NbCell } from "../notebook.svelte";
  import { app, errorText } from "../state.svelte";
  let { path, text, change, run }: { path: string; text: string; change: (text: string) => void; run: (line: number) => Promise<boolean> } = $props();
  let cells = $state<NbCell[]>([]);
  let parsed = $state("");
  let error = $state("");
  let busy = $state(false);
  let order = $state<string[]>([]);
  let sizes = $state<Record<string, [number, number]>>({});
  const storageKey = $derived("mn.notebook.dashboard." + JSON.stringify([app.project?.root, path]));
  $effect(() => {
    let layout;
    try { layout = JSON.parse(localStorage.getItem(storageKey) ?? "null"); } catch {}
    order = Array.isArray(layout?.order) ? layout.order.filter((v: unknown) => typeof v === "string") : [];
    sizes = Object.fromEntries(Object.entries(layout?.sizes ?? {}).filter((entry): entry is [string, [number, number]] => {
      const s = entry[1];
      return Array.isArray(s) && s.length === 2 && s.every(v => Number.isFinite(v) && v > 0);
    }));
  });
  function saveLayout() {
    try { localStorage.setItem(storageKey, JSON.stringify({ order, sizes })); } catch {}
  }
  function rememberSize(node: HTMLElement, id: string) {
    // CSS resize writes the user's requested dimensions to the inline style.
    const observer = new MutationObserver(() => {
      const w = parseFloat(node.style.width), h = parseFloat(node.style.height);
      if (w > 0 && h > 0 && (sizes[id]?.[0] !== w || sizes[id]?.[1] !== h)) {
        sizes = { ...sizes, [id]: [w, h] };
        saveLayout();
      }
    });
    observer.observe(node, { attributes: true, attributeFilter: ["style"] });
    return { destroy: () => observer.disconnect() };
  }
  let dragging = "";
  $effect(() => {
    let live = true;
    const snapshot = text;
    nbApi.info(path, snapshot).then(info => {
      if (live) { cells = info.cells; parsed = snapshot; error = ""; }
    }).catch(e => { if (live) error = errorText(e); });
    return () => { live = false; };
  });
  function config(cell: NbCell) {
    try { return JSON.parse(cell.code) ?? {}; } catch { return {}; }
  }
  async function execute(cell: NbCell, value?: string | number | boolean) {
    if (parsed !== text || busy) return;
    busy = true;
    try {
      if (value !== undefined) {
        const lines = text.split("\n");
        lines.splice(cell.line + 1, cell.end - cell.line - 2, JSON.stringify({ ...config(cell), value }));
        change(lines.join("\n"));
      }
      await run(cell.line);
    } finally { busy = false; }
  }
  function move(target: string) {
    if (dragging === target || !dragging) return;
    const ids = sorted.map(c => c.id).filter(id => id !== dragging);
    ids.splice(ids.indexOf(target), 0, dragging);
    order = ids;
    saveLayout();
    dragging = "";
  }
  const sorted = $derived([...cells].sort((a,b) => {
    const rank = (c: NbCell) => order.includes(c.id) ? order.indexOf(c.id) : order.length + c.index;
    return rank(a) - rank(b);
  }));
</script>

<div class="dashboard" role="list" aria-label="Notebook cells">
  {#if error}<p role="alert">{error}</p>{/if}
  {#each sorted as cell (JSON.stringify([path, cell.id, cell.index]))}
    {@const cfg = config(cell)}
    <section use:rememberSize={cell.id} style:width={sizes[cell.id]?.[0] ? sizes[cell.id][0] + "px" : undefined} style:height={sizes[cell.id]?.[1] ? sizes[cell.id][1] + "px" : undefined} role="listitem" draggable="true" ondragstart={() => dragging = cell.id} ondragend={() => dragging = ""} ondragover={e => e.preventDefault()} ondrop={() => move(cell.id)}>
      <strong>{cell.id}</strong>
      <fieldset disabled={busy || text !== parsed}>
        {#if cell.lang === "@toggle"}
          <label><input type="checkbox" checked={cfg.value === true} onchange={e => execute(cell, e.currentTarget.checked)} /> {cfg.label ?? cell.id}</label>
        {:else if cell.lang === "@dropdown"}
          <label>{cfg.label ?? cell.id} <select value={cfg.value} onchange={e => execute(cell, e.currentTarget.value)}>
            {#each Array.isArray(cfg.options) ? cfg.options : [] as option}<option value={option}>{option}</option>{/each}
          </select></label>
        {:else if cell.lang === "@slider" || cell.lang === "@knob"}
          <label>{cfg.label ?? cell.id} · {cfg.value}
            <input class:knob={cell.lang === "@knob"} type="range" min={cfg.min ?? 0} max={cfg.max ?? 100} step={cfg.step ?? 1} value={cfg.value} onchange={e => execute(cell, e.currentTarget.valueAsNumber)} />
          </label>
        {:else}
          <pre>{cell.code}</pre>
        {/if}
        <button onclick={() => execute(cell)}>Run</button>
      </fieldset>
      {#if cell.output}<pre>{parsed.split("\n").slice(cell.output[0]+1, cell.output[1]-1).join("\n")}</pre>{/if}
    </section>
  {/each}
</div>
<style>
  .dashboard { flex: 1; overflow: auto; padding: .75rem; display: grid; grid-template-columns: repeat(auto-fit,minmax(min(100%,15rem),1fr)); align-content: start; gap: .75rem; }
  section { border: 1px solid currentColor; padding: .65rem; resize: both; overflow: auto; min-width: 0; max-width: 100%; box-sizing: border-box; }
  fieldset { padding: .4rem 0; border: 0; }
  pre { white-space: pre-wrap; overflow-wrap: anywhere; }
  .knob { writing-mode: vertical-lr; direction: rtl; height: 4rem; }
</style>
