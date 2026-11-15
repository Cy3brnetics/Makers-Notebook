<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { errorText, toast } from "../../state.svelte";

  // Debug probe studio: CMSIS-SVD register explorer with live reads, a
  // memory viewer, RTT console, flash and reset (via probe-rs).
  interface Field { name: string; description: string; lsb: number; width: number; access: string; values: [number, string, string][] }
  interface Reg { name: string; description: string; address: number; size: number; reset: number; access: string; fields: Field[] }
  interface Periph { name: string; description: string; base: number; group: string; registers: Reg[] }
  interface Device { name: string; cpu: string; peripherals: Periph[] }

  let chip = $state(localStorage.getItem("mn.probe.chip") ?? "");
  let probes = $state<string[]>([]);
  let svdPath = $state("");
  let dev = $state<Device | null>(null);
  let filter = $state("");
  let periph = $state<Periph | null>(null);
  let reg = $state<Reg | null>(null);
  let value = $state("0x00000000");
  let memAddr = $state("0x20000000");
  let memWords = $state(64);
  let mem = $state<number[] | null>(null);
  let memBase = 0;
  let autoMem = $state(false);
  let memTimer: ReturnType<typeof setInterval> | undefined;
  let elf = $state("");
  let rtt = $state<string[]>([]);
  let rttOn = $state(false);
  let busy = $state(false);

  async function guard(f: () => Promise<unknown>): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    const us = [
      listen<{ line: string; stderr?: boolean }>("probe://rtt", (e) => {
        rtt.push((e.payload.stderr ? "! " : "") + e.payload.line);
        if (rtt.length > 2000) rtt.splice(0, rtt.length - 2000);
      }),
      listen("probe://rtt-closed", () => (rttOn = false)),
    ];
    return () => {
      clearInterval(memTimer);
      us.forEach((u) => u.then((f) => f()));
      void invoke("rtt_stop");
    };
  });

  $effect(() => localStorage.setItem("mn.probe.chip", chip));

  const hex = (n: number, w = 8) => "0x" + (n >>> 0).toString(16).toUpperCase().padStart(w, "0");
  const loadSvd = () => guard(async () => ((dev = await invoke<Device>("svd_load", { path: svdPath.trim() })), (periph = null), (reg = null)));
  const list = () => guard(async () => (probes = await invoke<string[]>("probe_list")));
  const parsed = $derived(Number.parseInt(value.replace(/_/g, ""), value.trim().toLowerCase().startsWith("0x") ? 16 : 10));

  function pickReg(r: Reg): void {
    reg = r;
    value = hex(r.reset, r.size / 4);
  }

  const readReg = () =>
    guard(async () => {
      if (!reg) return;
      const [v] = await invoke<number[]>("probe_read", { chip: chip.trim(), address: reg.address, words: 1 });
      value = hex(v, reg.size / 4);
    });

  function fieldVal(f: Field, v: number): number {
    return Math.floor(v / 2 ** f.lsb) % 2 ** f.width;
  }

  const readMem = () =>
    guard(async () => {
      memBase = Number.parseInt(memAddr, 16);
      mem = await invoke<number[]>("probe_read", { chip: chip.trim(), address: memBase, words: memWords });
    });

  function toggleAuto(): void {
    autoMem = !autoMem;
    clearInterval(memTimer);
    if (autoMem) memTimer = setInterval(() => !busy && void readMem(), 1000);
  }

  const startRtt = () => guard(async () => ((await invoke("rtt_start", { chip: chip.trim(), elf: elf.trim() || null })), (rttOn = true), (rtt = [])));
  const stopRtt = () => guard(async () => ((await invoke("rtt_stop")), (rttOn = false)));
  const flash = () => guard(async () => { if (!confirm(`Flash ${elf} to the ${chip} target? Its current firmware is overwritten.`)) return; toast(await invoke<string>("probe_flash", { chip: chip.trim(), path: elf.trim(), confirmed: true }), "ok"); });
  const reset = () => guard(async () => { if (!confirm(`Reset the ${chip} target?`)) return; await invoke("probe_reset", { chip: chip.trim(), confirmed: true }); toast("Target reset", "ok"); });

  const shownPeriphs = $derived(dev ? dev.peripherals.filter((p) => !filter.trim() || p.name.toLowerCase().includes(filter.toLowerCase()) || p.registers.some((r) => r.name.toLowerCase().includes(filter.toLowerCase()))) : []);
  const rows = $derived(mem ? Array.from({ length: Math.ceil(mem.length / 4) }, (_, i) => mem!.slice(i * 4, i * 4 + 4)) : []);
  const ascii = (ws: number[]) => ws.map((w) => [0, 8, 16, 24].map((s) => { const c = (w >>> s) & 0xff; return c >= 32 && c < 127 ? String.fromCharCode(c) : "."; }).join("")).join("");
</script>

<div class="probe">
  <div class="row">
    <label class="small">chip <input class="mid mono" placeholder="STM32F411CEUx · RP2040 · nRF52840_xxAA" bind:value={chip} aria-label="Chip" /></label>
    <button class="ghost" onclick={list} disabled={busy}>List probes</button>
    {#if probes.length}<span class="small faint">{probes.join(" · ")}</span>{/if}
  </div>

  <section class="card">
    <h4>Registers (CMSIS-SVD)</h4>
    <div class="row">
      <input class="grow mono" placeholder="svd/STM32F411.svd (project path)" bind:value={svdPath} aria-label="SVD path" />
      <button onclick={loadSvd} disabled={busy || !svdPath.trim()}>Load SVD</button>
      {#if dev}<span class="small faint">{dev.name} {dev.cpu} · {dev.peripherals.length} peripherals</span>{/if}
    </div>
    {#if dev}
      <div class="svd">
        <div class="tree">
          <input class="mono" placeholder="filter" bind:value={filter} aria-label="Filter registers" />
          {#each shownPeriphs as p (p.name)}
            <button class="ghost item" class:on={periph === p} onclick={() => ((periph = p), (reg = null))} title={p.description}><b>{p.name}</b> <span class="faint mono">{hex(p.base)}</span></button>
            {#if periph === p}
              {#each p.registers.filter((r) => !filter.trim() || r.name.toLowerCase().includes(filter.toLowerCase()) || p.name.toLowerCase().includes(filter.toLowerCase())) as r (r.name)}
                <button class="ghost item sub" class:on={reg === r} onclick={() => pickReg(r)} title={r.description}>{r.name} <span class="faint mono">{hex(r.address)}</span></button>
              {/each}
            {/if}
          {/each}
        </div>
        <div class="detail">
          {#if reg}
            <div class="row"><b class="mono">{periph?.name}.{reg.name}</b><span class="faint small mono">{hex(reg.address)} · {reg.size} bit · {reg.access} · reset {hex(reg.reset, reg.size / 4)}</span></div>
            <p class="small">{reg.description}</p>
            <div class="row">
              <input class="mid mono" bind:value={value} aria-label="Register value" />
              <button onclick={readReg} disabled={busy || !chip.trim()}>Read from target</button>
            </div>
            <div class="bits mono small">
              {#each Array.from({ length: reg.size }, (_, i) => reg!.size - 1 - i) as b (b)}<span class:one={Number.isFinite(parsed) && Math.floor(parsed / 2 ** b) % 2 === 1} title="bit {b}">{Number.isFinite(parsed) ? Math.floor(parsed / 2 ** b) % 2 : "?"}</span>{/each}
            </div>
            <table class="small fields">
              <thead><tr><th>field</th><th>bits</th><th>value</th><th>meaning</th></tr></thead>
              <tbody>
                {#each reg.fields as f (f.name)}
                  {@const v = Number.isFinite(parsed) ? fieldVal(f, parsed) : NaN}
                  <tr data-field={f.name} title={f.description}><td class="mono">{f.name}</td><td class="mono">{f.width === 1 ? f.lsb : `${f.lsb + f.width - 1}:${f.lsb}`}</td><td class="mono">{Number.isFinite(v) ? (f.width > 4 ? hex(v, Math.ceil(f.width / 4)) : v) : "?"}</td><td>{f.values.find((e) => e[0] === v)?.[1] ?? f.description}</td></tr>
                {/each}
              </tbody>
            </table>
          {:else}
            <p class="small faint">Pick a peripheral and register.</p>
          {/if}
        </div>
      </div>
    {/if}
  </section>

  <section class="card">
    <h4>Memory</h4>
    <div class="row">
      <input class="mid mono" bind:value={memAddr} aria-label="Memory address" />
      <label class="small">words <input class="tiny" type="number" bind:value={memWords} /></label>
      <button onclick={readMem} disabled={busy || !chip.trim()}>Read</button>
      <button class="ghost" class:on={autoMem} onclick={toggleAuto} disabled={!chip.trim()}>{autoMem ? "Live ●" : "Live"}</button>
    </div>
    {#if mem}
      <pre class="hex mono small">{rows.map((r, i) => `${hex(memBase + i * 16)}  ${r.map((w) => hex(w).slice(2)).join(" ")}  ${ascii(r)}`).join("\n")}</pre>
    {/if}
  </section>

  <section class="card">
    <h4>RTT console, flash and reset</h4>
    <div class="row">
      <input class="grow mono" placeholder="target/thumbv7em-none-eabihf/release/app (ELF)" bind:value={elf} aria-label="ELF path" />
      {#if rttOn}<button onclick={stopRtt}>Stop RTT</button>{:else}<button onclick={startRtt} disabled={busy || !chip.trim()}>Attach RTT</button>{/if}
      <button onclick={flash} disabled={busy || !chip.trim() || !elf.trim()}>Flash…</button>
      <button onclick={reset} disabled={busy || !chip.trim()}>Reset…</button>
    </div>
    <pre class="rtt mono small">{rtt.slice(-400).join("\n")}</pre>
  </section>
  <p class="small faint">Probe access runs the <span class="mono">probe-rs</span> command-line tool (CMSIS-DAP, ST-Link, J-Link, ESP USB-JTAG). Breakpoints and stepping: use <span class="mono">probe-rs gdb</span> or your IDE's debugger for now.</p>
</div>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .grow {
    flex: 1;
    min-width: 180px;
  }
  .mid {
    width: 220px;
  }
  .tiny {
    width: 60px;
  }
  .small {
    font-size: 11px;
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px 10px;
    margin: 8px 0;
    background: var(--panel-2);
  }
  h4 {
    margin: 0 0 4px;
    font-size: 12px;
  }
  .svd {
    display: grid;
    grid-template-columns: 240px 1fr;
    gap: 8px;
  }
  .tree {
    max-height: 360px;
    overflow: auto;
    display: flex;
    flex-direction: column;
  }
  .item {
    justify-content: flex-start;
    text-align: left;
    min-height: 20px;
    font-size: 12px;
    padding: 1px 4px;
  }
  .item.sub {
    padding-left: 16px;
  }
  .on {
    color: var(--amber);
  }
  .bits {
    display: flex;
    gap: 1px;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .bits span {
    width: 14px;
    text-align: center;
    background: var(--panel);
    color: var(--fg-faint);
  }
  .bits span.one {
    color: var(--cyan);
  }
  .fields {
    border-collapse: collapse;
    width: 100%;
  }
  .fields td,
  .fields th {
    text-align: left;
    padding: 1px 6px;
    border-bottom: 1px solid var(--border);
  }
  .hex,
  .rtt {
    max-height: 220px;
    overflow: auto;
    margin: 0;
    background: var(--panel);
    padding: 4px;
  }
</style>
