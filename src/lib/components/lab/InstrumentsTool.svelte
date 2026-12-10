<script lang="ts">
  import { onMount } from "svelte";
  import { guessTransport, onSweepDone, onSweepPoint, scpiApi, type Connected, type OpenInstrument, type ScpiProfile, type SweepPoint } from "../../scpiapi";
  import { fmt } from "../../calc";
  import { errorText, toast } from "../../state.svelte";
  import XYChart from "../XYChart.svelte";
  import BatteryCard from "./BatteryCard.svelte";
  import ScopeCard from "./ScopeCard.svelte";

  // SCPI bench instruments: connect over TCP (port 5025), USB serial or
  // USBTMC; read live; set a supply (with confirmation); run attended sweeps.
  let profiles = $state<ScpiProfile[]>([]);
  let problems = $state<string[]>([]);
  let addr = $state("");
  let baud = $state(9600);
  let profileId = $state("");
  let busy = $state(false);
  let inst = $state<Connected | null>(null);
  let ch = $state(1);
  let dmmFn = $state("measure_voltage");
  let polling = $state(false);
  let live = $state<Record<string, number>>({});
  let liveV = $state<[number, number][]>([]);
  let liveI = $state<[number, number][]>([]);
  let t0 = 0;
  let pollTimer: ReturnType<typeof setTimeout> | undefined;
  let setV = $state("5");
  let setI = $state("0.5");
  let output = $state<boolean | null>(null);
  let sw = $state({ start: "0", stop: "5", step: "0.5", dwell: "300", limit: "0.5", ceiling: "5" });
  let sweeping = $state(false);
  let sweepLog = $state<string | null>(null);
  let pts = $state<SweepPoint[]>([]);
  let consoleLine = $state("");
  let consoleOut = $state<string[]>([]);
  let version = $state(0);
  /** Connections the backend already holds (opened earlier, or from another Lab tools window). */
  let open = $state<OpenInstrument[]>([]);
  const refreshOpen = () => scpiApi.list().then((l) => (open = l)).catch(() => (open = []));

  const prof = $derived(inst?.profile ?? null);
  const kind = $derived(prof?.kind ?? null);
  const unit = $derived(kind === "load" ? "A" : "V");

  onMount(() => {
    scpiApi.profiles().then((r) => ((profiles = r.profiles), (problems = r.problems))).catch(() => {});
    void refreshOpen();
    const u1 = onSweepPoint((id, p) => {
      if (id !== inst?.id) return;
      pts.push(p);
      version++;
    });
    const u2 = onSweepDone((id, ok, error, log) => {
      if (id !== inst?.id) return;
      sweeping = false;
      output = false;
      sweepLog = log;
      toast(ok ? `Sweep done: ${log}` : `Sweep ended (${error}); output switched off. Log: ${log}`, ok ? "ok" : "error", 7000);
    });
    return () => {
      clearTimeout(pollTimer);
      u1.then((f) => f());
      u2.then((f) => f());
      if (inst) void scpiApi.disconnect(inst.id);
    };
  });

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

  const connect = () =>
    guard(async () => {
      const t = guessTransport(addr, baud);
      if (!t) throw new Error("Enter an address: 192.168.1.50 (LAN, port 5025), /dev/ttyACM0 or COM3 (USB serial), /dev/usbtmc0.");
      inst = await scpiApi.connect(t, profileId || null);
      ch = 1;
      output = null;
      pts = [];
      if (!inst.profile) toast("Connected, but no profile matched this instrument: pick one.", "info", 6000);
    });

  const disconnect = () =>
    guard(async () => {
      stopPoll();
      if (inst) await scpiApi.disconnect(inst.id);
      inst = null;
      live = {};
      liveV = [];
      liveI = [];
      await refreshOpen();
    });

  /** Take over a connection the backend already has open. */
  function adopt(o: OpenInstrument): void {
    inst = { id: o.id, idn: o.idn, transport: o.transport, profile: profiles.find((p) => p.id === o.profile) ?? null };
    ch = 1;
    output = null;
    pts = [];
  }

  const closeOpen = (o: OpenInstrument) =>
    guard(async () => {
      if (!confirm(`Disconnect ${o.idn} (${o.transport})? Anything using it, such as an AI agent's measurements, loses it.`)) return;
      await scpiApi.disconnect(o.id);
      await refreshOpen();
    });

  const pickProfile = (id: string) =>
    guard(async () => {
      if (!inst) return;
      inst.profile = await scpiApi.setProfile(inst.id, id);
    });

  function stopPoll(): void {
    polling = false;
    clearTimeout(pollTimer);
  }

  async function poll(): Promise<void> {
    if (!polling || !inst) return;
    try {
      live = await scpiApi.measure(inst.id, ch, kind === "dmm" ? dmmFn : null);
      const t = (performance.now() - t0) / 1000;
      const first = Object.values(live)[0];
      if (live.voltage != null) liveV.push([t, live.voltage]);
      else if (first != null) liveV.push([t, first]);
      if (live.current != null) liveI.push([t, live.current]);
      if (liveV.length > 600) liveV.splice(0, liveV.length - 600);
      if (liveI.length > 600) liveI.splice(0, liveI.length - 600);
      version++;
    } catch (e) {
      stopPoll();
      toast(errorText(e), "error");
      return;
    }
    pollTimer = setTimeout(poll, 500);
  }

  function togglePoll(): void {
    if (polling) return stopPoll();
    polling = true;
    t0 = performance.now();
    liveV = [];
    liveI = [];
    void poll();
  }

  const num = (s: string) => {
    const v = Number(s);
    return Number.isFinite(v) && v >= 0 ? v : null;
  };

  const apply = () =>
    guard(async () => {
      if (!inst) return;
      const v = num(setV), i = num(setI);
      if (kind === "psu" && v == null) throw new Error("Voltage must be a number ≥ 0.");
      if (i == null && prof?.cmd.set_current) throw new Error("Current must be a number ≥ 0.");
      const what = kind === "load" ? `current ${i} A` : `${v} V, current limit ${i} A`;
      if (!confirm(`Set ${prof?.name} channel ${ch} to ${what}?`)) return;
      if (prof?.cmd.set_current && i != null) await scpiApi.set(inst.id, ch, "set_current", i, true);
      if (kind === "psu" && v != null) await scpiApi.set(inst.id, ch, "set_voltage", v, true);
      toast("Settings sent", "ok", 2000);
    });

  const setOutput = (on: boolean) =>
    guard(async () => {
      if (!inst) return;
      if (on && !confirm(`Switch ${prof?.name} channel ${ch} output ON?`)) return;
      await scpiApi.set(inst.id, ch, on ? "output_on" : "output_off", null, true);
      output = on;
    });

  const startSweep = () =>
    guard(async () => {
      if (!inst) return;
      const plan = { channel: ch, start: num(sw.start), stop: num(sw.stop), step: num(sw.step), dwell_ms: Math.round(num(sw.dwell) ?? 0), limit: kind === "psu" ? num(sw.limit) : null, ceiling: num(sw.ceiling) };
      if ([plan.start, plan.stop, plan.step, plan.ceiling].some((x) => x == null)) throw new Error("Fill in start, stop, step and ceiling.");
      const msg = `Sweep ${prof?.name} channel ${ch} from ${plan.start} to ${plan.stop} ${unit} in ${plan.step} ${unit} steps (${plan.dwell_ms} ms each)${plan.limit != null ? `, current limit ${plan.limit} A` : ""}?\n\nThe output is switched ON for the sweep and OFF when it ends or is stopped. Nothing above ${plan.ceiling} ${unit} will be sent.`;
      if (!confirm(msg)) return;
      pts = [];
      version++;
      sweepLog = await scpiApi.sweep(inst.id, plan as never, true);
      sweeping = true;
      output = true;
    });

  async function stopSweep(): Promise<void> {
    if (inst) await scpiApi.sweepStop(inst.id);
  }

  const send = (e: SubmitEvent) => {
    e.preventDefault();
    const line = consoleLine.trim();
    if (!line || !inst) return;
    void guard(async () => {
      consoleOut.push(`> ${line}`);
      const r = await scpiApi.console(inst!.id, line);
      if (r != null) consoleOut.push(r);
      consoleLine = "";
    });
  };

  const sweepSeries = $derived([
    { name: kind === "load" ? "measured V" : "measured I", color: kind === "load" ? "#f59e0b" : "#22d3ee", unit: kind === "load" ? "V" : "A", points: pts.filter((p) => (kind === "load" ? p.volts : p.amps) != null).map((p) => [p.set, (kind === "load" ? p.volts : p.amps) as number] as [number, number]) },
    ...(kind === "psu" ? [{ name: "measured V", color: "#f59e0b", unit: "V", right: true, points: pts.filter((p) => p.volts != null).map((p) => [p.set, p.volts as number] as [number, number]) }] : []),
  ]);
  const liveSeries = $derived([
    { name: kind === "dmm" ? dmmFn.replace("measure_", "") : "voltage", color: "#f59e0b", points: liveV },
    ...(liveI.length ? [{ name: "current", color: "#22d3ee", unit: "A", right: true, points: liveI }] : []),
  ]);
</script>

<div class="inst">
  {#if !inst}
    <div class="row">
      <input class="addr mono" placeholder="192.168.1.50 · /dev/ttyACM0 · COM3 · /dev/usbtmc0" bind:value={addr} aria-label="Instrument address" />
      {#if /^(\/dev\/tty|COM)/i.test(addr.trim())}<label class="small">baud <input class="num" type="number" bind:value={baud} /></label>{/if}
      <select bind:value={profileId} aria-label="Profile">
        <option value="">Profile: detect from *IDN?</option>
        {#each profiles as p (p.id)}<option value={p.id}>{p.name}{p.source !== "built in" ? ` (${p.source})` : ""}</option>{/each}
      </select>
      <button class="primary" onclick={connect} disabled={busy}>{busy ? "Connecting…" : "Connect"}</button>
    </div>
    <p class="faint small">LAN instruments listen on TCP port 5025 (add <span class="mono">:port</span> for another). Korad/Tenma supplies use their own command set: pick their profile before connecting. Add instruments as <span class="mono">.maker/scpi/*.maker-scpi.json</span>.</p>
    {#each problems as p (p)}<p class="small bad">{p}</p>{/each}
    <h4 class="small">Connected instruments</h4>
    {#each open as o (o.id)}
      <div class="row">
        <span class="dot on"></span>
        <b class="mono small">{o.idn}</b>
        <span class="faint small">{o.transport}{o.profile ? ` · ${profiles.find((p) => p.id === o.profile)?.name ?? o.profile}` : " · no profile"}</span>
        <span class="spacer"></span>
        <button class="ghost" onclick={() => adopt(o)} disabled={busy}>Use</button>
        <button class="ghost" onclick={() => closeOpen(o)} disabled={busy}>Disconnect</button>
      </div>
    {:else}
      <p class="faint small">None open. <button class="ghost small" onclick={() => void refreshOpen()}>Refresh</button></p>
    {/each}
  {:else}
    <div class="row">
      <span class="dot on"></span>
      <b class="mono small">{inst.idn}</b>
      <span class="faint small">{inst.transport}</span>
      <span class="spacer"></span>
      <button class="ghost" onclick={disconnect} disabled={busy}>Disconnect</button>
    </div>
    <div class="row">
      <select value={prof?.id ?? ""} onchange={(e) => pickProfile(e.currentTarget.value)} aria-label="Instrument profile">
        {#if !prof}<option value="">Pick a profile…</option>{/if}
        {#each profiles as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
      </select>
      {#if prof && prof.channels > 1}
        <label class="small">channel <select bind:value={ch}>{#each Array.from({ length: prof.channels }, (_, i) => i + 1) as c (c)}<option value={c}>{c}</option>{/each}</select></label>
      {/if}
      {#if kind === "dmm"}
        <select bind:value={dmmFn} aria-label="Function">
          {#each Object.keys(prof?.cmd ?? {}).filter((k) => k.startsWith("measure_")) as f (f)}<option value={f}>{f.replace("measure_", "").replace("_", " ")}</option>{/each}
        </select>
      {/if}
      {#if prof && kind !== "scope"}<button onclick={togglePoll} class:on={polling}>{polling ? "Stop reading" : "Read live"}</button>{/if}
    </div>

    {#if Object.keys(live).length}
      <div class="readout mono">
        {#each Object.entries(live) as [k, v] (k)}
          <div><span class="big">{fmt(v, k === "current" ? "A" : k === "resistance" ? "Ω" : k === "frequency" ? "Hz" : "V", 5)}</span><span class="faint small"> {k.replace("_", " ")}</span></div>
        {/each}
      </div>
    {/if}
    {#if polling || liveV.length}<XYChart series={liveSeries} xLabel="s" height={150} {version} />{/if}

    {#if kind === "psu" || kind === "load"}
      <section class="card">
        <h4>{kind === "psu" ? "Supply" : "Load"} settings</h4>
        <div class="row">
          {#if kind === "psu"}<label class="small">Voltage V <input class="num" bind:value={setV} /></label>{/if}
          {#if prof?.cmd.set_current}<label class="small">{kind === "psu" ? "Current limit A" : "Current A"} <input class="num" bind:value={setI} /></label>{/if}
          <button onclick={apply} disabled={busy || sweeping}>Apply…</button>
          <span class="spacer"></span>
          <span class="small" class:amber={output === true}>output {output == null ? "?" : output ? "ON" : "off"}</span>
          {#if prof?.cmd.output_on}<button onclick={() => setOutput(true)} disabled={busy || sweeping}>On…</button>{/if}
          <button onclick={() => setOutput(false)} disabled={busy}>Off</button>
        </div>
      </section>

      <section class="card">
        <h4>Sweep <span class="faint small">{kind === "psu" ? "voltage, measuring current" : "load current, measuring voltage"}</span></h4>
        <div class="row">
          <label class="small">start {unit} <input class="num" bind:value={sw.start} /></label>
          <label class="small">stop {unit} <input class="num" bind:value={sw.stop} /></label>
          <label class="small">step {unit} <input class="num" bind:value={sw.step} /></label>
          <label class="small">dwell ms <input class="num" bind:value={sw.dwell} /></label>
          {#if kind === "psu"}<label class="small">current limit A <input class="num" bind:value={sw.limit} /></label>{/if}
          <label class="small">ceiling {unit} <input class="num" bind:value={sw.ceiling} /></label>
          {#if sweeping}<button class="danger" onclick={stopSweep}>Stop sweep</button>{:else}<button class="primary" onclick={startSweep} disabled={busy}>Start sweep…</button>{/if}
        </div>
        {#if pts.length || sweeping}
          <XYChart series={sweepSeries} xLabel="set {unit}" height={200} {version} />
          <p class="small faint">{pts.length} points{sweepLog ? ` · ${sweepLog}` : ""}</p>
        {/if}
      </section>
    {/if}

    {#if kind === "scope"}<ScopeCard id={inst.id} {ch} />{/if}
    {#if kind === "load" || kind === "psu"}<BatteryCard id={inst.id} {ch} {kind} />{/if}

    <section class="card">
      <h4>Console</h4>
      <pre class="console mono">{consoleOut.slice(-200).join("\n")}</pre>
      <form class="row" onsubmit={send}>
        <input class="mono grow" placeholder="*IDN?  ·  lines ending in ? wait for a reply" bind:value={consoleLine} aria-label="SCPI command" />
        <button type="submit" disabled={busy || !consoleLine.trim()}>Send</button>
      </form>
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
  .addr,
  .grow {
    flex: 1;
    min-width: 200px;
  }
  .num {
    width: 70px;
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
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
  .readout {
    display: flex;
    gap: 24px;
    padding: 6px 0;
  }
  .big {
    font-size: 30px;
  }
  .console {
    max-height: 160px;
    overflow: auto;
    margin: 0;
    font-size: 11px;
    min-height: 2em;
  }
  .on,
  .amber {
    color: var(--amber);
  }
  .bad {
    color: var(--red);
  }
</style>
