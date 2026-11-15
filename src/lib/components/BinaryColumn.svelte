<script lang="ts">
  import { onMount } from "svelte";
  import { codeApi, type BinaryView, type Symbol } from "../codeapi";
  import { app, errorText, openInspector, toast , closeColumn } from "../state.svelte";

  // Firmware inspector: flash/RAM use, sections, biggest symbols, disassembly.
  // `path` empty = the ELF from the last successful Verify.
  let { column, index }: { column: { id: number; kind: "binary"; path: string }; index: number } = $props();
  let view = $state<BinaryView | null>(null);
  let error = $state<string | null>(null);
  let filter = $state("");
  let picked = $state<Symbol | null>(null);
  let asm = $state<string | null>(null);
  let busy = $state(false);

  const title = $derived(column.path ? (column.path.split("/").pop() ?? column.path) : "last build");
  const syms = $derived((view?.elf?.symbols ?? []).filter((s) => !filter || s.name.toLowerCase().includes(filter.toLowerCase())).slice(0, 300));
  const kb = (n: number) => (n >= 10240 ? `${(n / 1024).toFixed(1)} KiB` : `${n.toLocaleString()} B`);
  const hexa = (n: number) => `0x${n.toString(16).padStart(8, "0")}`;

  async function load(): Promise<void> {
    error = null;
    try {
      view = await codeApi.binaryInspect(column.path);
    } catch (e) {
      error = errorText(e);
    }
  }

  async function disasm(s: Symbol | null): Promise<void> {
    if (busy) return;
    busy = true;
    picked = s;
    try {
      asm = await codeApi.binaryDisassemble(column.path, s?.name ?? null);
    } catch (e) {
      asm = null;
      toast(errorText(e), "error", 6000);
    } finally {
      busy = false;
    }
  }

  onMount(load);
</script>

<section class="col" style="--col-w: 720px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name" title={view?.path}>{title}</span>
    {#if view?.elf}<span class="faint">{view.elf.machine} · ELF{view.elf.class === 2 ? "64" : "32"}</span>{/if}
    <span class="spacer"></span>
    {#if column.path}<button class="ghost" onclick={() => openInspector(column.path, "hex")}>Hex</button>{/if}
    <button class="ghost" onclick={load}>⟳</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body">
    {#if error}<div class="notice err">{error}</div>{/if}
    {#if view}
      <div class="faint small">{view.path} · {kb(view.bytes)} on disk</div>
      {#if view.elf}
        {@const s = view.elf.summary}
        <div class="sum">
          <div><b>Flash</b> {kb(s.flash)} <span class="faint">(code {kb(s.text)}, constants {kb(s.rodata)}, initial data {kb(s.data)})</span></div>
          <div><b>RAM</b> {kb(s.ram)} <span class="faint">(.data {kb(s.data)} + .bss {kb(s.bss)}, static only: stack and heap come on top)</span></div>
          <div class="bars">
            {#each [["text", s.text], ["rodata", s.rodata], ["data", s.data]] as [k, v] (k)}
              <span class="seg {k}" style:flex={Math.max(Number(v), 1)} title="{k}: {kb(Number(v))}"></span>
            {/each}
          </div>
        </div>
        <h5>Sections</h5>
        <table class="t mono">
          <thead><tr><th>Name</th><th>Address</th><th>Size</th><th>Kind</th></tr></thead>
          <tbody>
            {#each view.elf.sections.filter((x) => x.class !== "other") as sec (sec.name + sec.addr)}
              <tr><td>{sec.name}</td><td>{hexa(sec.addr)}</td><td>{kb(sec.size)}</td><td class="c-{sec.class}">{sec.class} {sec.flags}</td></tr>
            {/each}
          </tbody>
        </table>
        <div class="row">
          <h5>Symbols ({view.elf.symbols.length})</h5>
          <input type="search" placeholder="filter" bind:value={filter} aria-label="Filter symbols" />
          <button class="ghost" onclick={() => disasm(null)} disabled={busy || !view.objdump} title={view.objdump ?? "no objdump for this architecture"}>Disassemble all</button>
        </div>
        {#if !view.elf.symbols.length}<p class="faint small">No symbol table (stripped binary).</p>{/if}
        <div class="syms">
          {#each syms as sy (sy.name + sy.addr)}
            <button class="sym" class:sel={picked === sy} onclick={() => sy.kind === "func" && disasm(sy)} title={sy.kind === "func" ? "Disassemble" : sy.section}>
              <span class="mono nm">{sy.name}</span>
              <span class="faint small">{sy.kind} · {sy.section}</span>
              <span class="mono sz">{kb(sy.size)}</span>
              <span class="w" style:width="{Math.min(100, (sy.size / (view.elf.symbols[0]?.size || 1)) * 100)}%"></span>
            </button>
          {/each}
        </div>
        {#if !view.objdump}<p class="hint">No objdump found for {view.elf.machine}. Install the board's toolchain (Boards & libraries) or put a matching objdump on PATH.</p>{/if}
        {#if asm}
          <h5>{picked ? picked.name : "Disassembly"}</h5>
          <pre class="asm">{asm}</pre>
        {/if}
      {:else if view.hex}
        <h5>Intel HEX</h5>
        <div>{kb(view.hex.bytes)} of data{view.hex.entry != null ? ` · entry ${hexa(view.hex.entry)}` : ""}</div>
        <table class="t mono"><tbody>{#each view.hex.segments as [a, n] (a)}<tr><td>{hexa(a)}</td><td>{kb(n)}</td></tr>{/each}</tbody></table>
      {:else}
        <p class="faint">Raw binary: no sections or symbols. Open the matching .elf for details.</p>
      {/if}
    {/if}
  </div>
</section>

<style>
  .sum {
    margin: 6px 0;
    font-size: 12px;
  }
  .bars {
    display: flex;
    height: 8px;
    margin-top: 4px;
    gap: 1px;
  }
  .seg.text {
    background: var(--cyan);
  }
  .seg.rodata {
    background: var(--amber);
  }
  .seg.data {
    background: var(--green);
  }
  .t {
    width: 100%;
    border-collapse: collapse;
    font-size: 11px;
  }
  .t td,
  .t th {
    text-align: left;
    padding: 1px 4px;
    border-bottom: 1px solid var(--border);
  }
  .c-text {
    color: var(--cyan);
  }
  .c-bss,
  .c-data {
    color: var(--green);
  }
  .c-rodata {
    color: var(--amber);
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .syms {
    max-height: 280px;
    overflow: auto;
  }
  .sym {
    position: relative;
    display: grid;
    grid-template-columns: 1fr auto auto;
    gap: 8px;
    width: 100%;
    text-align: left;
    background: none;
    border: none;
    min-height: 0;
    padding: 2px 4px;
    font: inherit;
  }
  .sym.sel {
    background: var(--panel-2);
  }
  .sym .nm {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sym .w {
    position: absolute;
    left: 0;
    bottom: 0;
    height: 2px;
    background: var(--cyan);
    opacity: 0.6;
  }
  .asm {
    font-size: 11px;
    max-height: 420px;
    overflow: auto;
    background: var(--panel-2);
    padding: 6px;
  }
  .small {
    font-size: 11px;
  }
  h5 {
    margin: 8px 0 2px;
  }
</style>
