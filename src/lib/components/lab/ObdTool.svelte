<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { errorText, toast } from "../../state.svelte";
  import XYChart from "../XYChart.svelte";

  // OBD-II through an ELM327/STN adapter: live PIDs as gauges, CSV logging,
  // trouble codes, and a guarded clear.
  interface PidInfo { key: string; name: string; unit: string; min?: number; max?: number }
  interface Info { adapter: string; protocol: string; vin: string | null; supported: string[]; mil: boolean | null; dtc_count: number | null }
  interface Dtc { code: string; description: string | null; generic: boolean }
  interface Codes { confirmed: Dtc[]; pending: Dtc[]; permanent: Dtc[] }

  let addr = $state("");
  let baud = $state(38400);
  let busy = $state(false);
  let info = $state<Info | null>(null);
  let standard = $state<PidInfo[]>([]);
  let custom = $state<PidInfo[]>([]);
  let problems = $state<string[]>([]);
  let chosen = $state<string[]>(["rpm", "speed", "coolant_temp", "module_voltage"]);
  let values = $state<Record<string, number | { error: string }>>({});
  let history = $state<Record<string, [number, number][]>>({});
  let polling = $state(false);
  let imperial = $state(false);
  let logPath = $state<string | null>(null);
  let codes = $state<Codes | null>(null);
  let version = $state(0);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let t0 = 0;

  const all = $derived([...standard, ...custom]);
  const meta = (k: string) => all.find((p) => p.key === k);

  onMount(() => {
    invoke<{ standard: PidInfo[]; custom: PidInfo[]; problems: string[] }>("obd_pids").then((r) => ((standard = r.standard), (custom = r.custom), (problems = r.problems))).catch(() => {});
    return () => {
      clearTimeout(timer);
      void invoke("obd_disconnect");
    };
  });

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

  function link(): unknown {
    const a = addr.trim();
    if (/^(\/dev\/|COM\d)/i.test(a)) return { type: "serial", port: a, baud };
    return { type: "tcp", addr: a || "192.168.0.10:35000" };
  }

  const connect = () =>
    guard(async () => {
      info = await invoke<Info>("obd_connect", { link: link() });
      const sup = new Set(info.supported);
      chosen = chosen.filter((k) => sup.has(k) || custom.some((c) => c.key === k));
      if (!chosen.length) chosen = info.supported.slice(0, 4);
    });

  const disconnect = () =>
    guard(async () => {
      stop();
      await invoke("obd_disconnect");
      info = null;
      codes = null;
      logPath = null;
    });

  function stop(): void {
    polling = false;
    clearTimeout(timer);
  }

  async function poll(): Promise<void> {
    if (!polling) return;
    try {
      values = await invoke("obd_read", { keys: chosen });
      const t = (performance.now() - t0) / 1000;
      for (const [k, v] of Object.entries(values)) {
        if (typeof v !== "number") continue;
        (history[k] ??= []).push([t, v]);
        if (history[k].length > 600) history[k].splice(0, history[k].length - 600);
      }
      version++;
    } catch (e) {
      stop();
      toast(errorText(e), "error");
      return;
    }
    timer = setTimeout(poll, 250);
  }

  function togglePoll(): void {
    if (polling) return stop();
    polling = true;
    t0 = performance.now();
    history = {};
    void poll();
  }

  const toggleLog = () =>
    guard(async () => {
      if (logPath) {
        const p = await invoke<string | null>("obd_log", { enable: false, keys: [] });
        toast(`Log saved: ${p}`, "ok");
        logPath = null;
      } else {
        logPath = await invoke<string | null>("obd_log", { enable: true, keys: chosen });
        if (!polling) togglePoll();
      }
    });

  const readCodes = () => guard(async () => (codes = await invoke<Codes>("obd_codes")));

  const clearCodes = () =>
    guard(async () => {
      if (!confirm("Clear all trouble codes and turn off the check-engine light?\n\nThis also resets the emissions readiness monitors (an inspection may fail until the car has been driven enough to set them again).")) return;
      if (!confirm("Are you sure? The engine should be off (ignition on) or idling with the car stopped.")) return;
      await invoke("obd_clear", { confirmed: true });
      toast("Codes cleared", "ok");
      if (info) info = { ...info, mil: false, dtc_count: 0 };
      codes = await invoke<Codes>("obd_codes");
    });

  function shown(k: string, v: number): [string, string] {
    const u = meta(k)?.unit ?? "";
    if (!imperial) return [String(+v.toFixed(2)), u];
    if (u === "°C") return [String(+(v * 1.8 + 32).toFixed(1)), "°F"];
    if (u === "km/h") return [String(+(v / 1.609344).toFixed(1)), "mph"];
    if (u === "kPa") return [String(+(v * 0.145038).toFixed(2)), "psi"];
    if (u === "km") return [String(+(v / 1.609344).toFixed(1)), "mi"];
    return [String(+v.toFixed(2)), u];
  }

  function toggleChosen(k: string): void {
    chosen = chosen.includes(k) ? chosen.filter((x) => x !== k) : [...chosen, k].slice(0, 16);
  }

  const supported = $derived(info ? standard.filter((p) => info!.supported.includes(p.key)) : []);
  const colors = ["#f59e0b", "#22d3ee", "#a3e635", "#f472b6"];
  const chart = $derived(chosen.slice(0, 2).map((k, i) => ({ name: meta(k)?.name ?? k, color: colors[i], unit: meta(k)?.unit, right: i === 1, points: history[k] ?? [] })));
</script>

<div class="obd">
  {#if !info}
    <div class="row">
      <input class="grow mono" placeholder="192.168.0.10:35000 (Wi-Fi) · /dev/ttyUSB0 · COM5" bind:value={addr} aria-label="Adapter address" />
      {#if /^(\/dev\/|COM)/i.test(addr.trim())}<label class="small">baud <input class="num" type="number" bind:value={baud} /></label>{/if}
      <button class="primary" onclick={connect} disabled={busy}>{busy ? "Connecting…" : "Connect"}</button>
    </div>
    <p class="small faint">Plug the adapter into the car's OBD port with the ignition on. Bluetooth adapters show up as a serial port once paired (rfcomm on Linux, a COM port on Windows). Vehicle-specific PIDs go in <span class="mono">.maker/obd/*.maker-obd-profile.json</span>, extra code descriptions in <span class="mono">.maker/obd/dtc.csv</span>.</p>
    {#each problems as p (p)}<p class="small bad">{p}</p>{/each}
  {:else}
    <div class="row">
      <span class="dot"></span>
      <b class="small">{info.adapter}</b>
      <span class="small faint">{info.protocol}</span>
      {#if info.vin}<span class="small mono">VIN {info.vin}</span>{/if}
      {#if info.mil}<span class="small mil">● check engine ({info.dtc_count} code{info.dtc_count === 1 ? "" : "s"})</span>{:else if info.mil === false}<span class="small faint">MIL off</span>{/if}
      <span class="spacer"></span>
      <button class="ghost" onclick={disconnect} disabled={busy}>Disconnect</button>
    </div>

    <div class="row">
      <button onclick={togglePoll} class:on={polling}>{polling ? "Stop" : "Live data"}</button>
      <button class="ghost" onclick={toggleLog} disabled={busy}>{logPath ? "● Logging" : "Log CSV"}</button>
      <label class="small"><input type="checkbox" bind:checked={imperial} /> imperial units</label>
      {#if logPath}<span class="small faint mono">{logPath}</span>{/if}
    </div>

    <div class="gauges">
      {#each chosen as k (k)}
        {@const v = values[k]}
        {@const m = meta(k)}
        <div class="gauge" data-pid={k}>
          <div class="gname small">{m?.name ?? k}</div>
          {#if typeof v === "number"}
            {@const [txt, unit] = shown(k, v)}
            <div class="gval mono">{txt}<span class="gunit">{unit}</span></div>
            {#if m?.min != null && m?.max != null}<div class="bar"><i style:width="{Math.max(0, Math.min(100, ((v - m.min) / (m.max - m.min)) * 100))}%"></i></div>{/if}
          {:else if v}
            <div class="small bad">{v.error}</div>
          {:else}
            <div class="gval faint">–</div>
          {/if}
        </div>
      {/each}
    </div>
    {#if Object.keys(history).length}<XYChart series={chart} xLabel="s" height={150} {version} />{/if}

    <details>
      <summary class="small">PIDs ({chosen.length} shown)</summary>
      <div class="pids">
        {#each supported as p (p.key)}<label class="small"><input type="checkbox" checked={chosen.includes(p.key)} onchange={() => toggleChosen(p.key)} /> {p.name}</label>{/each}
        {#each custom as p (p.key)}<label class="small"><input type="checkbox" checked={chosen.includes(p.key)} onchange={() => toggleChosen(p.key)} /> {p.name} <span class="faint">(profile)</span></label>{/each}
      </div>
    </details>

    <section class="card">
      <h4>Trouble codes</h4>
      <div class="row">
        <button onclick={readCodes} disabled={busy}>Read codes</button>
        {#if codes && (codes.confirmed.length || codes.pending.length)}<button class="danger" onclick={clearCodes} disabled={busy}>Clear codes…</button>{/if}
      </div>
      {#if codes}
        {#each [["Confirmed", codes.confirmed], ["Pending", codes.pending], ["Permanent", codes.permanent]] as [label, list] (label)}
          {#if (list as Dtc[]).length}
            <h5 class="small">{label}</h5>
            <table class="small">
              <tbody>
                {#each list as Dtc[] as d (d.code)}<tr><td class="mono">{d.code}</td><td>{d.description ?? (d.generic ? "Generic code (no description in the built-in list)" : "Manufacturer-specific code")}</td></tr>{/each}
              </tbody>
            </table>
          {/if}
        {/each}
        {#if !codes.confirmed.length && !codes.pending.length && !codes.permanent.length}<p class="small">No trouble codes stored.</p>{/if}
      {/if}
    </section>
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
    min-width: 220px;
  }
  .num {
    width: 80px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--green);
  }
  .mil {
    color: var(--amber);
  }
  .bad {
    color: var(--red);
  }
  .on {
    color: var(--amber);
  }
  .gauges {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 8px;
    margin: 8px 0;
  }
  .gauge {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px 8px;
    background: var(--panel-2);
  }
  .gval {
    font-size: 26px;
  }
  .gunit {
    font-size: 12px;
    color: var(--fg-dim);
    margin-left: 4px;
  }
  .bar {
    height: 4px;
    background: var(--border);
    border-radius: 2px;
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: var(--cyan);
  }
  .pids {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: 2px 8px;
    padding: 4px 0;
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
  h5 {
    margin: 6px 0 2px;
  }
  table {
    border-collapse: collapse;
    width: 100%;
  }
  td {
    padding: 2px 6px;
    border-bottom: 1px solid var(--border);
  }
</style>
