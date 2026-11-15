<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { errorText, toast } from "../../state.svelte";

  // CAN (slcan / SocketCAN + DBC) and Modbus RTU/TCP. Sending and writing
  // always ask first.
  interface Sig { name: string; value: number; unit: string; label: string | null }
  interface Rx { ms: number; id: number; ext: boolean; rtr: boolean; data: number[]; msg: string | null; signals: Sig[] | null }
  interface Row { id: number; ext: boolean; data: number[]; count: number; last: number; period: number | null; msg: string | null; signals: Sig[] | null }

  let tab = $state<"can" | "modbus">("can");
  let busy = $state(false);

  // ---- CAN
  let canKind = $state<"slcan" | "socketcan">("slcan");
  let canPort = $state("");
  let canIface = $state("can0");
  let bitrate = $state(500000);
  let listenOnly = $state(true);
  let canOpen = $state(false);
  let dbcPath = $state("");
  let dbcMsgs = $state(0);
  let rows = $state<Record<string, Row>>({});
  let trace = $state<Rx[]>([]);
  let showTrace = $state(false);
  let total = $state(0);
  let logPath = $state<string | null>(null);
  let txId = $state("7DF");
  let txExt = $state(false);
  let txData = $state("02 01 0C");
  let txPeriod = $state("100");
  let cyclic = $state(0);

  // ---- Modbus
  let mbAddr = $state("");
  let mbBaud = $state(9600);
  let mbOpen = $state(false);
  let unit = $state(1);
  let table = $state<"holding_registers" | "input_registers" | "coils" | "discrete_inputs">("holding_registers");
  let start = $state(0);
  let count = $state(10);
  let kind = $state("u16");
  let swap = $state(false);
  let result = $state<{ words: number[]; values: number[] } | null>(null);
  let mbPoll = $state(false);
  let pollTimer: ReturnType<typeof setTimeout> | undefined;
  let wCoil = $state(false);
  let wAddr = $state(0);
  let wValue = $state(0);

  async function guard(f: () => Promise<unknown>): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 7000);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    const u1 = listen<Rx[]>("can://frames", (e) => {
      for (const f of e.payload) {
        const k = `${f.ext ? "x" : "s"}${f.id}`;
        const r = rows[k];
        if (r) {
          r.period = f.ms - r.last;
          r.last = f.ms;
          r.count++;
          r.data = f.data;
          r.signals = f.signals;
          r.msg = f.msg;
        } else rows[k] = { id: f.id, ext: f.ext, data: f.data, count: 1, last: f.ms, period: null, msg: f.msg, signals: f.signals };
        total++;
      }
      if (showTrace) {
        trace.push(...e.payload);
        if (trace.length > 300) trace.splice(0, trace.length - 300);
      }
    });
    const u2 = listen<{ error: string | null }>("can://closed", (e) => {
      // A deliberate Close already set canOpen = false: no error to report then.
      if (canOpen && e.payload.error) toast(`CAN closed: ${e.payload.error}`, "error", 7000);
      canOpen = false;
    });
    const u3 = listen<{ error: string }>("can://error", (e) => toast(`CAN send failed: ${e.payload.error}`, "error"));
    return () => {
      clearTimeout(pollTimer);
      [u1, u2, u3].forEach((u) => u.then((f) => f()));
      void invoke("can_close");
      void invoke("modbus_close");
    };
  });

  const hexId = (id: number, ext: boolean) => id.toString(16).toUpperCase().padStart(ext ? 8 : 3, "0");
  const hexData = (d: number[]) => d.map((b) => b.toString(16).toUpperCase().padStart(2, "0")).join(" ");
  const sorted = $derived(Object.values(rows).sort((a, b) => a.id - b.id));

  const openCan = () =>
    guard(async () => {
      const link = canKind === "slcan" ? { type: "slcan", port: canPort.trim(), bitrate, listen_only: listenOnly } : { type: "socketcan", iface: canIface.trim() };
      await invoke("can_open", { link });
      canOpen = true;
      rows = {};
      total = 0;
    });

  const closeCan = () =>
    guard(async () => {
      canOpen = false;
      await invoke("can_close");
      cyclic = 0;
      logPath = null;
    });

  const loadDbc = () =>
    guard(async () => {
      const list = await invoke<unknown[]>("can_dbc", { path: dbcPath.trim() });
      dbcMsgs = list.length;
      toast(dbcPath.trim() ? `DBC loaded: ${list.length} messages (applies to new frames)` : "DBC cleared", "ok");
    });

  const toggleLog = () =>
    guard(async () => {
      if (logPath) {
        const p = await invoke<string | null>("can_log", { enable: false });
        toast(`Saved ${p}`, "ok");
        logPath = null;
      } else logPath = await invoke<string | null>("can_log", { enable: true });
    });

  function parseTx(): { id: number; extended: boolean; data: number[] } {
    const id = parseInt(txId.trim(), 16);
    const data = txData.trim() ? txData.trim().split(/[\s,]+/).map((x) => parseInt(x, 16)) : [];
    if (!Number.isFinite(id) || data.some((b) => !Number.isFinite(b) || b < 0 || b > 255)) throw new Error("ID and data are hex bytes, e.g. 7DF and 02 01 0C");
    return { id, extended: txExt || id > 0x7ff, data };
  }

  const sendOnce = () =>
    guard(async () => {
      const f = parseTx();
      if (listenOnly && canKind === "slcan") throw new Error("The adapter is in listen-only mode; reopen it without listen-only to send.");
      if (!confirm(`Send frame ${hexId(f.id, f.extended)} [${hexData(f.data)}] on the bus?\n\nFrames can make devices on the bus act (motors, relays, ECUs).`)) return;
      await invoke("can_send", { ...f, confirmed: true });
    });

  const startCyclic = () =>
    guard(async () => {
      const f = parseTx();
      const p = Number(txPeriod);
      if (!confirm(`Send ${hexId(f.id, f.extended)} [${hexData(f.data)}] every ${p} ms until you press Stop?`)) return;
      await invoke("can_cyclic", { ...f, periodMs: p, confirmed: true });
      cyclic++;
    });

  const stopCyclic = () => guard(async () => ((await invoke("can_cyclic_stop", { index: null })), (cyclic = 0)));

  // ---- Modbus
  const openMb = () =>
    guard(async () => {
      const a = mbAddr.trim();
      const link = /^(\/dev\/|COM\d)/i.test(a) ? { type: "rtu", port: a, baud: mbBaud } : { type: "tcp", addr: a };
      await invoke("modbus_connect", { link });
      mbOpen = true;
    });

  const closeMb = () =>
    guard(async () => {
      mbPoll = false;
      clearTimeout(pollTimer);
      await invoke("modbus_close");
      mbOpen = false;
      result = null;
    });

  async function readOnce(): Promise<void> {
    result = await invoke("modbus_read", { unit, table, addr: start, count, kind, swap });
  }

  const read = () => guard(readOnce);

  async function poll(): Promise<void> {
    if (!mbPoll) return;
    try {
      await readOnce();
    } catch (e) {
      mbPoll = false;
      toast(errorText(e), "error");
      return;
    }
    pollTimer = setTimeout(poll, 1000);
  }

  const write = () =>
    guard(async () => {
      if (!confirm(`Write ${wCoil ? (wValue ? "ON" : "OFF") : wValue} to ${wCoil ? "coil" : "holding register"} ${wAddr} of unit ${unit}?\n\nThis can switch outputs on the device.`)) return;
      await invoke("modbus_write", { unit, coil: wCoil, addr: wAddr, value: wValue, confirmed: true });
      toast("Written", "ok");
    });

  const bits = $derived(table === "coils" || table === "discrete_inputs");
  const step = $derived(!bits && ["u32", "i32", "f32"].includes(kind) ? 2 : 1);
</script>

<div class="bus">
  <div class="row">
    <button class="ghost" class:on={tab === "can"} onclick={() => (tab = "can")}>CAN</button>
    <button class="ghost" class:on={tab === "modbus"} onclick={() => (tab = "modbus")}>Modbus</button>
  </div>

  {#if tab === "can"}
    {#if !canOpen}
      <div class="row">
        <select bind:value={canKind} aria-label="CAN interface type"><option value="slcan">slcan adapter (serial)</option><option value="socketcan">SocketCAN (Linux)</option></select>
        {#if canKind === "slcan"}
          <input class="mid mono" placeholder="/dev/ttyACM0" bind:value={canPort} aria-label="CAN serial port" />
          <select bind:value={bitrate} aria-label="Bit rate">{#each [10000, 20000, 50000, 100000, 125000, 250000, 500000, 800000, 1000000] as b (b)}<option value={b}>{b / 1000} kbit/s</option>{/each}</select>
          <label class="small"><input type="checkbox" bind:checked={listenOnly} /> listen only</label>
        {:else}
          <input class="mid mono" bind:value={canIface} aria-label="CAN interface" />
        {/if}
        <button class="primary" onclick={openCan} disabled={busy}>Open</button>
      </div>
      <p class="small faint">Listen-only (slcan) means the adapter never acknowledges or sends. SocketCAN interfaces must already be up (<span class="mono">ip link set can0 up type can bitrate 500000</span>).</p>
    {:else}
      <div class="row">
        <span class="dot"></span><span class="small">{total} frames · {sorted.length} IDs</span>
        <input class="mid mono" placeholder="vehicle.dbc (project path)" bind:value={dbcPath} aria-label="DBC path" />
        <button onclick={loadDbc} disabled={busy}>Load DBC</button>
        {#if dbcMsgs}<span class="small faint">{dbcMsgs} messages</span>{/if}
        <button class="ghost" onclick={toggleLog}>{logPath ? "● Logging" : "Log CSV"}</button>
        <label class="small"><input type="checkbox" bind:checked={showTrace} /> trace</label>
        <span class="spacer"></span>
        <button class="ghost" onclick={() => ((rows = {}), (trace = []), (total = 0))}>Clear</button>
        <button class="ghost" onclick={closeCan}>Close</button>
      </div>
      <table class="small frames">
        <thead><tr><th>ID</th><th>data</th><th>count</th><th>period</th><th>decoded</th></tr></thead>
        <tbody>
          {#each sorted as r (`${r.ext}${r.id}`)}
            <tr data-can-id={hexId(r.id, r.ext)}>
              <td class="mono">{hexId(r.id, r.ext)}</td>
              <td class="mono">{hexData(r.data)}</td>
              <td>{r.count}</td>
              <td>{r.period != null ? `${r.period.toFixed(0)} ms` : ""}</td>
              <td>{#if r.msg}<b>{r.msg}</b> {#each r.signals ?? [] as sg (sg.name)}<span class="sig">{sg.name} {sg.label ?? +sg.value.toFixed(3)}{sg.label ? "" : ` ${sg.unit}`}</span>{/each}{/if}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      {#if showTrace}<pre class="trace mono">{trace.map((f) => `${(f.ms / 1000).toFixed(3)}  ${hexId(f.id, f.ext)}  [${f.data.length}]  ${hexData(f.data)}`).join("\n")}</pre>{/if}
      <section class="card">
        <h4>Transmit</h4>
        <div class="row">
          <label class="small">ID <input class="tiny mono" bind:value={txId} aria-label="TX ID" /></label>
          <label class="small"><input type="checkbox" bind:checked={txExt} /> 29-bit</label>
          <label class="small">data <input class="mid mono" bind:value={txData} aria-label="TX data" /></label>
          <button onclick={sendOnce} disabled={busy}>Send…</button>
          <label class="small">every <input class="tiny" bind:value={txPeriod} /> ms</label>
          <button onclick={startCyclic} disabled={busy}>Start cyclic…</button>
          {#if cyclic}<button class="danger" onclick={stopCyclic}>Stop {cyclic} cyclic</button>{/if}
        </div>
      </section>
    {/if}
  {:else}
    {#if !mbOpen}
      <div class="row">
        <input class="grow mono" placeholder="192.168.1.20:502 (TCP) · /dev/ttyUSB0 (RTU)" bind:value={mbAddr} aria-label="Modbus address" />
        {#if /^(\/dev\/|COM)/i.test(mbAddr.trim())}<label class="small">baud <input class="mid" type="number" bind:value={mbBaud} /></label>{/if}
        <button class="primary" onclick={openMb} disabled={busy || !mbAddr.trim()}>Connect</button>
      </div>
    {:else}
      <div class="row">
        <label class="small">unit <input class="tiny" type="number" bind:value={unit} aria-label="Unit" /></label>
        <select bind:value={table} aria-label="Table"><option value="holding_registers">holding registers (4x)</option><option value="input_registers">input registers (3x)</option><option value="coils">coils (0x)</option><option value="discrete_inputs">discrete inputs (1x)</option></select>
        <label class="small">start <input class="tiny" type="number" bind:value={start} aria-label="Start address" /></label>
        <label class="small">count <input class="tiny" type="number" bind:value={count} aria-label="Count" /></label>
        {#if !bits}
          <select bind:value={kind} aria-label="Type">{#each ["u16", "i16", "u32", "i32", "f32"] as k (k)}<option value={k}>{k}</option>{/each}</select>
          {#if step === 2}<label class="small"><input type="checkbox" bind:checked={swap} /> swap words</label>{/if}
        {/if}
        <button onclick={read} disabled={busy}>Read</button>
        <button class="ghost" class:on={mbPoll} onclick={() => ((mbPoll = !mbPoll), mbPoll && poll())}>{mbPoll ? "Stop polling" : "Poll 1 s"}</button>
        <span class="spacer"></span>
        <button class="ghost" onclick={closeMb}>Disconnect</button>
      </div>
      {#if result}
        <table class="small regs">
          <thead><tr><th>address</th><th>value</th>{#if !bits}<th>raw</th>{/if}</tr></thead>
          <tbody>
            {#each result.values as v, i (i)}
              <tr data-reg={start + i * step}><td class="mono">{start + i * step}</td><td class="mono">{+v.toPrecision(7)}</td>{#if !bits}<td class="mono faint">{result.words.slice(i * step, i * step + step).map((w) => w.toString(16).toUpperCase().padStart(4, "0")).join(" ")}</td>{/if}</tr>
            {/each}
          </tbody>
        </table>
      {/if}
      <section class="card">
        <h4>Write</h4>
        <div class="row">
          <label class="small"><input type="checkbox" bind:checked={wCoil} /> coil</label>
          <label class="small">address <input class="tiny" type="number" bind:value={wAddr} aria-label="Write address" /></label>
          <label class="small">value <input class="tiny" type="number" bind:value={wValue} aria-label="Write value" /></label>
          <button onclick={write} disabled={busy}>Write…</button>
        </div>
      </section>
    {/if}
  {/if}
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
    min-width: 200px;
  }
  .mid {
    width: 160px;
  }
  .tiny {
    width: 70px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .on {
    color: var(--amber);
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--green);
  }
  table {
    border-collapse: collapse;
    width: 100%;
    margin: 6px 0;
  }
  th,
  td {
    text-align: left;
    padding: 2px 6px;
    border-bottom: 1px solid var(--border);
  }
  .sig {
    margin-left: 8px;
    color: var(--cyan);
  }
  .trace {
    max-height: 200px;
    overflow: auto;
    font-size: 11px;
    background: var(--panel-2);
    padding: 4px;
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
</style>
