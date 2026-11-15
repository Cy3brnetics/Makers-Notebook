<script lang="ts">
  import { onMount } from "svelte";
  import { api, type ArchiveEntry, type BinaryDiff, type EntryPreview, type GridPage, type HexPage, type TypeView } from "../api";
  import { app, errorText, openFile, type Column , closeColumn } from "../state.svelte";

  let { column, index }: { column: Extract<Column, { kind: "inspect" }>; index: number } = $props();

  const ARCHIVE = /\.(zip|tar|tgz|tar\.gz|gz|zst|tar\.zst|xz|txz|tar\.xz|7z|rar)$/i;
  const GRID = /\.(csv|tsv|json|jsonl|ndjson|parquet)$/i;
  const ROWS = 64;
  const PAGE = 200;

  const name = $derived(column.path.split("/").pop() ?? column.path);
  const available = $derived([
    ...(ARCHIVE.test(column.path) ? (["archive"] as const) : []),
    ...(GRID.test(column.path) ? (["grid"] as const) : []),
    "hex" as const,
  ]);
  let mode = $state<"archive" | "grid" | "hex">("hex");
  let error = $state<string | null>(null);

  // archive
  let archive = $state<{ kind: string; entries: ArchiveEntry[] } | null>(null);
  let selected = $state<string | null>(null);
  let preview = $state<EntryPreview | null>(null);
  // hex
  let hex = $state<HexPage | null>(null);
  let gotoText = $state("");
  let cursor = $state<number | null>(null);
  let types = $state<TypeView | null>(null);
  let entropy = $state<number[]>([]);
  let diffWith = $state("");
  let diff = $state<BinaryDiff | null>(null);
  // grid
  let grid = $state<GridPage | null>(null);
  let filter = $state("");

  $effect(() => {
    const want = column.mode && column.mode !== "auto" ? column.mode : available[0];
    if (available.includes(want as never)) mode = want as typeof mode;
  });

  $effect(() => {
    void mode;
    void load();
  });

  async function guard(f: () => Promise<void>): Promise<void> {
    error = null;
    try {
      await f();
    } catch (e) {
      error = errorText(e);
    }
  }

  function load(): Promise<void> {
    return guard(async () => {
      if (mode === "archive" && !archive) archive = await api.ftArchiveList(column.path);
      if (mode === "grid" && !grid) grid = await api.ftGrid(column.path, 0, PAGE);
      if (mode === "hex" && !hex) {
        hex = await api.ftHex(column.path, 0, ROWS);
        entropy = await api.ftEntropy(column.path);
      }
    });
  }

  const pickEntry = (e: ArchiveEntry) =>
    guard(async () => {
      if (e.is_dir) return;
      selected = e.path;
      preview = null;
      preview = await api.ftArchivePreview(column.path, e.path);
    });

  const hexAt = (offset: number) =>
    guard(async () => {
      hex = await api.ftHex(column.path, Math.max(0, offset), ROWS);
    });

  function goto(): void {
    const n = gotoText.trim().toLowerCase().startsWith("0x") ? parseInt(gotoText, 16) : parseInt(gotoText, 10);
    if (Number.isFinite(n)) void hexAt(n);
  }

  const pickByte = (offset: number) =>
    guard(async () => {
      cursor = offset;
      types = await api.ftInspect(column.path, offset);
    });

  const runDiff = () => guard(async () => void (diff = await api.ftDiff(column.path, diffWith.trim())));

  const gridAt = (offset: number) => guard(async () => void (grid = await api.ftGrid(column.path, Math.max(0, offset), PAGE)));

  const fmtSize = (n: number) => (n < 1024 ? `${n} B` : n < 1 << 20 ? `${(n / 1024).toFixed(1)} KiB` : `${(n / (1 << 20)).toFixed(1)} MiB`);
  const hexOff = (n: number) => n.toString(16).padStart(8, "0");

  const entropyPath = $derived(
    entropy.length ? entropy.map((v, i) => `${(i / Math.max(1, entropy.length - 1)) * 100},${40 - (v / 8) * 40}`).join(" ") : "",
  );
  const shownRows = $derived(
    grid && filter ? grid.rows.filter((r) => r.some((c) => c.toLowerCase().includes(filter.toLowerCase()))) : (grid?.rows ?? []),
  );

  onMount(load);
</script>

<section class="col" class:focused={app.columns[app.focused]?.id === column.id} onfocusin={() => (app.focused = index)} style="--col-w: 720px">
  <header>
    <span class="name" title={column.path}>{name}</span>
    <span class="spacer"></span>
    {#each available as m (m)}
      <button class="ghost" class:on={mode === m} onclick={() => (mode = m)}>{m}</button>
    {/each}
    <button class="ghost" onclick={() => openFile(column.path, { line: 1, column: 1 })} title="Open as text">Text</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  {#if error}<div class="notice err">{error}</div>{/if}

  <div class="col-body">
    {#if mode === "archive" && archive}
      <p class="faint">{archive.kind} · {archive.entries.length} entries · read in place, nothing extracted to disk</p>
      <div class="split">
        <div class="list">
          {#each archive.entries as e (e.path)}
            <button class="entry mono" class:sel={selected === e.path} class:dir={e.is_dir} onclick={() => pickEntry(e)}>
              <span class="p">{e.path}</span><span class="faint">{e.is_dir ? "" : fmtSize(e.size)}</span>
            </button>
          {/each}
        </div>
        <div class="pv">
          {#if preview}
            <p class="faint">{fmtSize(preview.size)} · {preview.kind} · entropy {preview.entropy.toFixed(2)} bits/byte</p>
            {#if preview.text !== null}
              <pre class="mono">{preview.text.slice(0, 200_000)}</pre>
            {:else}
              {#each preview.hex as r (r.offset)}<div class="hexrow mono"><span class="faint">{hexOff(r.offset)}</span> {r.hex} <span class="faint">{r.ascii}</span></div>{/each}
            {/if}
          {:else if selected}
            <p class="faint">Loading…</p>
          {:else}
            <p class="faint">Pick an entry to preview it.</p>
          {/if}
        </div>
      </div>
    {:else if mode === "grid" && grid}
      <div class="bar">
        <span class="faint">{grid.total_rows} rows · {grid.columns.length} columns · rows {grid.offset + 1}–{grid.offset + grid.rows.length}</span>
        <span class="spacer"></span>
        <input bind:value={filter} placeholder="filter this page" aria-label="Filter rows" />
        <button class="ghost" disabled={grid.offset === 0} onclick={() => gridAt(grid!.offset - PAGE)}>‹</button>
        <button class="ghost" disabled={grid.offset + PAGE >= grid.total_rows} onclick={() => gridAt(grid!.offset + PAGE)}>›</button>
      </div>
      <div class="table-wrap">
        <table class="grid mono">
          <thead><tr><th>#</th>{#each grid.columns as c, i (i)}<th>{c}</th>{/each}</tr></thead>
          <tbody>
            {#each shownRows as r, i (i)}
              <tr><td class="faint">{grid.offset + i + 1}</td>{#each r as c, j (j)}<td>{c}</td>{/each}</tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else if mode === "hex" && hex}
      <div class="bar">
        <span class="faint">{fmtSize(hex.file_size)}</span>
        <span class="spacer"></span>
        <input class="mono" bind:value={gotoText} placeholder="offset (0x…)" onkeydown={(e) => e.key === "Enter" && goto()} aria-label="Go to offset" />
        <button class="ghost" disabled={hex.offset === 0} onclick={() => hexAt(hex!.offset - ROWS * 16)}>‹</button>
        <button class="ghost" disabled={hex.offset + ROWS * 16 >= hex.file_size} onclick={() => hexAt(hex!.offset + ROWS * 16)}>›</button>
      </div>
      {#if entropyPath}
        <figure class="entropy" title="Shannon entropy across the file. Near 8 = compressed or encrypted; near 0 = padding.">
          <svg viewBox="0 0 100 40" preserveAspectRatio="none" role="img" aria-label="Entropy graph">
            <line x1="0" x2="100" y1="10" y2="10" class="ref" />
            <polyline points={entropyPath} />
          </svg>
          <figcaption class="faint">entropy, 0–8 bits/byte (dashed line at 6)</figcaption>
        </figure>
      {/if}
      <div class="hexgrid mono">
        {#each hex.rows as r (r.offset)}
          <div class="hexrow">
            <span class="faint">{hexOff(r.offset)}</span>
            <span class="bytes">
              {#each r.hex.split(" ") as b, i (i)}
                <button class="byte" class:cur={cursor === r.offset + i} onclick={() => pickByte(r.offset + i)}>{b}</button>
              {/each}
            </span>
            <span class="faint ascii">{r.ascii}</span>
          </div>
        {/each}
      </div>
      {#if types}
        <h4>At 0x{cursor?.toString(16)}</h4>
        <table class="types mono"><tbody>
          {#each Object.entries(types) as [k, v] (k)}
            {#if v !== null}<tr><th>{k}</th><td>{v}</td></tr>{/if}
          {/each}
        </tbody></table>
      {/if}
      <h4>Binary diff</h4>
      <div class="bar">
        <input class="mono grow" bind:value={diffWith} placeholder="other file, relative to the project" aria-label="Compare with" />
        <button onclick={runDiff} disabled={!diffWith.trim()}>Compare</button>
      </div>
      {#if diff}
        <p class="faint">
          {diff.differing_bytes} differing bytes in {diff.ranges.length}{diff.truncated ? "+" : ""} ranges · sizes {diff.size_a} / {diff.size_b}
        </p>
        {#if diff.edits}
          <p class="faint">
            {diff.edits.length} edit{diff.edits.length === 1 ? "" : "s"} with inserts and deletes aligned
          </p>
          {#each diff.edits.slice(0, 100) as e (e.a_offset + ":" + e.b_offset)}
            <button class="ghost mono edit" onclick={() => hexAt(e.a_offset)} title="offsets: this file / other file">
              {e.kind} 0x{e.a_offset.toString(16)}{e.a_len ? ` −${e.a_len}` : ""} → 0x{e.b_offset.toString(16)}{e.b_len ? ` +${e.b_len}` : ""}
            </button>
          {/each}
          <details><summary class="faint">Byte-aligned ranges</summary>
            {#each diff.ranges.slice(0, 100) as r (r.offset)}
              <button class="ghost mono" onclick={() => hexAt(r.offset)}>0x{r.offset.toString(16)} (+{r.len})</button>
            {/each}
          </details>
        {:else}
          <p class="faint">Files over 2 MiB: byte-aligned comparison only.</p>
          {#each diff.ranges.slice(0, 100) as r (r.offset)}
            <button class="ghost mono" onclick={() => hexAt(r.offset)}>0x{r.offset.toString(16)} (+{r.len})</button>
          {/each}
        {/if}
      {/if}
    {/if}
  </div>
</section>

<style>
  .on {
    color: var(--cyan);
  }
  .bar {
    display: flex;
    gap: 6px;
    align-items: center;
    margin-bottom: 6px;
  }
  .grow {
    flex: 1;
  }
  .split {
    display: grid;
    grid-template-columns: minmax(200px, 40%) 1fr;
    gap: 8px;
    min-height: 0;
  }
  .list {
    max-height: 70vh;
    overflow: auto;
  }
  .entry {
    width: 100%;
    display: flex;
    justify-content: space-between;
    gap: 8px;
    border: none;
    background: transparent;
    font-size: 12px;
    min-height: 22px;
  }
  .entry.sel {
    background: var(--cyan-dim);
  }
  .entry.dir .p {
    color: var(--fg-dim);
  }
  .p {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pv pre {
    white-space: pre-wrap;
    font-size: 12px;
    max-height: 70vh;
    overflow: auto;
  }
  .hexgrid {
    font-size: 12px;
  }
  .hexrow {
    display: flex;
    gap: 10px;
    white-space: pre;
  }
  .byte {
    min-height: 0;
    padding: 0 2px;
    border: none;
    background: transparent;
    font: inherit;
  }
  .byte:hover,
  .byte.cur {
    background: var(--amber-dim);
  }
  .entropy svg {
    width: 100%;
    height: 48px;
    background: var(--panel);
  }
  .entropy polyline {
    fill: none;
    stroke: var(--cyan);
    stroke-width: 1.5;
    vector-effect: non-scaling-stroke;
  }
  .entropy .ref {
    stroke: var(--fg-faint);
    stroke-dasharray: 2 2;
    vector-effect: non-scaling-stroke;
  }
  .entropy {
    margin: 0 0 8px;
  }
  figcaption {
    font-size: 11px;
  }
  .types th {
    text-align: left;
    font-weight: normal;
    color: var(--fg-dim);
    padding-right: 12px;
  }
  .table-wrap {
    overflow: auto;
    max-height: 75vh;
  }
  .grid {
    border-collapse: collapse;
    font-size: 12px;
  }
  .grid th,
  .grid td {
    border: 1px solid var(--border);
    padding: 2px 6px;
    white-space: nowrap;
    text-align: left;
  }
  .grid th {
    position: sticky;
    top: 0;
    background: var(--panel-2);
  }
  h4 {
    margin: 12px 0 4px;
    font-size: 12px;
    color: var(--fg-dim);
  }
</style>
