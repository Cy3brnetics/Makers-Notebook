<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { errorText, toast } from "../../state.svelte";
  import { tryTwice } from "../../appevents";

  // Ham station: rig (rigctld) with a hold-to-talk PTT and watchdog, rotator
  // (rotctld), satellite passes and tracking, ADIF logbook, space weather.
  interface Station { call: string; locator: string; alt_m: number }
  interface RigStatus { freq: number; mode: string; passband: number; ptt: boolean; strength: number | null }
  interface Look { az: number; el: number; range_km: number; range_rate: number; sub_lat: number; sub_lon: number; alt_km: number }
  interface SatRow { name: string; epoch: string; look: Look | null }
  interface Pass { aos: string; tca: string; los: string; max_el: number; aos_az: number; los_az: number }
  interface Wx { kp: number | null; kp_time: string | null; a_index: number | null; sfi: number | null; ssn: number | null; ssn_month: string | null; conditions: string | null }

  let busy = $state(false);
  let station = $state<Station>({ call: "", locator: "", alt_m: 0 });
  let rigAddr = $state("localhost:4532");
  let rig = $state<RigStatus | null>(null);
  let tune = $state("");
  let mode = $state("USB");
  let keyed = $state(false);
  let beat: ReturnType<typeof setInterval> | undefined;
  let poll: ReturnType<typeof setInterval> | undefined;
  let rotAddr = $state("localhost:4533");
  let rot = $state<number[] | null>(null);
  let az = $state("180"), el = $state("0");
  let sats = $state<SatRow[]>([]);
  let chosen = $state("");
  let passes = $state<Pass[]>([]);
  let tracking = $state(false);
  let trackRot = $state(false);
  let downlink = $state("145.800");
  let trackLook = $state<{ look: Look; rx_hz: number | null } | null>(null);
  let qso = $state({ call: "", freq: "", mode: "SSB", rst_sent: "59", rst_rcvd: "59", gridsquare: "", comment: "" });
  let log = $state<{ record: Record<string, string>; km: number | null; bearing: number | null }[]>([]);
  let wx = $state<Wx | null>(null);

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
    invoke<Station>("ham_station", { set: null }).then((s) => (station = s)).catch(() => {});
    void refreshSats();
    void refreshLog();
    const u1 = listen<{ keyed: boolean; reason?: string }>("ham://ptt", (e) => {
      keyed = e.payload.keyed;
      if (!e.payload.keyed) {
        clearInterval(beat);
        if (e.payload.reason && e.payload.reason !== "released") toast(`PTT dropped: ${e.payload.reason}`, "error", 6000);
      }
    });
    const u2 = listen<{ look: Look; rx_hz: number | null }>("ham://track", (e) => (trackLook = e.payload));
    return () => {
      clearInterval(beat);
      clearInterval(poll);
      // Release PTT before disconnecting, retrying once. If it still fails the
      // transmitter may be keyed: say so loudly instead of swallowing it.
      const wasKeyed = keyed;
      void tryTwice(() => invoke("rig_ptt", { on: false, confirmed: false })).then((e) => {
        if (e && wasKeyed) toast(`${e}. The transmitter may still be keyed: check the radio now.`, "error", 10 * 60_000);
        void invoke("sat_track_stop").catch(() => {});
        void invoke("rig_disconnect").catch(() => {});
      });
      u1.then((f) => f());
      u2.then((f) => f());
    };
  });

  const saveStation = () => guard(async () => ((station = await invoke<Station>("ham_station", { set: station })), toast("Station saved", "ok"), refreshSats()));

  const connectRig = () =>
    guard(async () => {
      rig = await invoke<RigStatus>("rig_connect", { addr: rigAddr });
      poll = setInterval(() => invoke<RigStatus>("rig_status").then((r) => (rig = r)).catch(() => {}), 1000);
    });

  const doTune = () =>
    guard(async () => {
      const f = Number(tune) * 1e6;
      await invoke("rig_tune", { freq: Number.isFinite(f) && f > 0 ? f : null, mode, passband: 0 });
      rig = await invoke<RigStatus>("rig_status");
    });

  async function pttDown(e: PointerEvent): Promise<void> {
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    try {
      await invoke("rig_ptt", { on: true, confirmed: true });
      clearInterval(beat);
      beat = setInterval(() => void invoke("rig_ptt_beat"), 500);
    } catch (err) {
      toast(errorText(err), "error");
    }
  }

  function pttUp(): void {
    clearInterval(beat);
    void tryTwice(() => invoke("rig_ptt", { on: false, confirmed: false })).then((e) => {
      if (e) toast(`${e}. The transmitter may still be keyed: check the radio now.`, "error", 10 * 60_000);
    });
  }

  const connectRot = () => guard(async () => (rot = await invoke<number[]>("rot_connect", { addr: rotAddr })));
  const moveRot = () =>
    guard(async () => {
      if (!confirm(`Turn the rotator to azimuth ${az}°, elevation ${el}°?`)) return;
      await invoke("rot_move", { az: Number(az), el: Number(el), confirmed: true });
    });

  async function refreshSats(): Promise<void> {
    try {
      sats = await invoke<SatRow[]>("sat_list");
    } catch {
      sats = [];
    }
  }

  const updateTles = () => guard(async () => ((await invoke<number>("tle_update").then((n) => toast(`${n} amateur satellites from Celestrak`, "ok"))), refreshSats()));
  const showPasses = (name: string) => guard(async () => ((chosen = name), (passes = await invoke<Pass[]>("sat_passes", { name, hours: 24, minEl: 0 }))));

  const startTrack = () =>
    guard(async () => {
      const d = Number(downlink) * 1e6;
      if (!confirm(`Track ${chosen}${trackRot ? ", turning the rotator" : ""}${d ? ` and retuning the rig to the Doppler-corrected ${downlink} MHz downlink` : ""} every 2 s until you press Stop?`)) return;
      await invoke("sat_track", { name: chosen, rotator: trackRot, downlinkHz: d > 0 ? d : null, confirmed: true });
      tracking = true;
    });
  const stopTrack = () => guard(async () => ((await invoke("sat_track_stop")), (tracking = false)));

  async function refreshLog(): Promise<void> {
    try {
      log = await invoke("log_list");
    } catch {
      log = [];
    }
  }

  const logQso = () =>
    guard(async () => {
      const r: Record<string, string> = { CALL: qso.call, FREQ: qso.freq, MODE: qso.mode, RST_SENT: qso.rst_sent, RST_RCVD: qso.rst_rcvd, GRIDSQUARE: qso.gridsquare, COMMENT: qso.comment };
      if (!r.FREQ && rig) r.FREQ = (rig.freq / 1e6).toFixed(6);
      const n = await invoke<number>("log_qso", { record: r });
      toast(`Logged ${qso.call.toUpperCase()} (${n} QSOs in logs/logbook.adi)`, "ok");
      qso = { ...qso, call: "", gridsquare: "", comment: "" };
      await refreshLog();
    });

  const getWx = () => guard(async () => (wx = await invoke<Wx>("space_weather")));
  const t = (s: string) => new Date(s).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
</script>

<div class="ham">
  <section class="card">
    <h4>Station</h4>
    <div class="row">
      <label class="small">call <input class="mid mono" bind:value={station.call} aria-label="Callsign" /></label>
      <label class="small">locator <input class="mid mono" bind:value={station.locator} aria-label="Locator" /></label>
      <label class="small">altitude m <input class="num" type="number" bind:value={station.alt_m} /></label>
      <button onclick={saveStation} disabled={busy}>Save</button>
    </div>
  </section>

  <section class="card">
    <h4>Rig <span class="faint small">Hamlib rigctld</span></h4>
    {#if !rig}
      <div class="row"><input class="mid mono" bind:value={rigAddr} aria-label="rigctld address" /><button onclick={connectRig} disabled={busy}>Connect</button></div>
    {:else}
      <div class="row">
        <span class="freq mono" data-rig-freq>{(rig.freq / 1e6).toFixed(6)}</span><span class="small">MHz {rig.mode} {rig.passband ? `${rig.passband} Hz` : ""}</span>
        {#if rig.strength != null}<span class="small mono">S {rig.strength >= 0 ? `9+${rig.strength}` : rig.strength} dB</span>{/if}
      </div>
      <div class="row">
        <input class="num mono" placeholder="MHz" bind:value={tune} aria-label="Tune MHz" />
        <select bind:value={mode}>{#each ["USB", "LSB", "CW", "FM", "AM", "PKTUSB", "RTTY"] as m (m)}<option>{m}</option>{/each}</select>
        <button onclick={doTune} disabled={busy}>Tune</button>
        <span class="spacer"></span>
        <button class="ptt" class:tx={keyed} onpointerdown={pttDown} onpointerup={pttUp} onpointercancel={pttUp} aria-label="Push to talk">{keyed ? "● TX" : "Hold to talk"}</button>
      </div>
      <p class="small faint">Transmit only while you hold the button; the app unkeys after 3 minutes or if it stops hearing from this window. A licence is required to transmit.</p>
    {/if}
  </section>

  <section class="card">
    <h4>Rotator <span class="faint small">rotctld</span></h4>
    {#if !rot}
      <div class="row"><input class="mid mono" bind:value={rotAddr} aria-label="rotctld address" /><button onclick={connectRot} disabled={busy}>Connect</button></div>
    {:else}
      <div class="row">
        <span class="small mono">now az {rot[0]?.toFixed(1)}° el {rot[1]?.toFixed(1)}°</span>
        <label class="small">az <input class="num" bind:value={az} /></label>
        <label class="small">el <input class="num" bind:value={el} /></label>
        <button onclick={moveRot} disabled={busy}>Move…</button>
        <button class="danger" onclick={() => invoke("rot_stop")}>Stop</button>
      </div>
    {/if}
  </section>

  <section class="card">
    <h4>Satellites</h4>
    <div class="row">
      <button onclick={updateTles} disabled={busy}>Update TLEs (Celestrak)</button>
      <span class="small faint">TLE files in <span class="mono">.maker/ham/*.tle</span>{station.locator ? "" : " · set your locator to see passes"}</span>
    </div>
    <table class="small">
      <tbody>
        {#each sats.slice(0, 60) as s (s.name)}
          <tr class:up={(s.look?.el ?? -1) > 0} class:sel={s.name === chosen}>
            <td><button class="ghost tiny" onclick={() => showPasses(s.name)}>{s.name}</button></td>
            <td class="mono">{s.look ? `az ${s.look.az.toFixed(0)}° el ${s.look.el.toFixed(0)}°` : ""}</td>
          </tr>
        {/each}
      </tbody>
    </table>
    {#if chosen}
      <h5 class="small">{chosen}: next 24 h</h5>
      <table class="small mono passes">
        <thead><tr><th>AOS</th><th>max el</th><th>LOS</th><th>az</th></tr></thead>
        <tbody>{#each passes as p (p.aos)}<tr><td>{t(p.aos)}</td><td>{p.max_el.toFixed(0)}° at {t(p.tca)}</td><td>{t(p.los)}</td><td>{p.aos_az.toFixed(0)}° → {p.los_az.toFixed(0)}°</td></tr>{:else}<tr><td colspan="4">No passes.</td></tr>{/each}</tbody>
      </table>
      <div class="row">
        <label class="small"><input type="checkbox" bind:checked={trackRot} /> turn rotator</label>
        <label class="small">downlink MHz <input class="num" bind:value={downlink} /></label>
        {#if tracking}<button class="danger" onclick={stopTrack}>Stop tracking</button>{:else}<button onclick={startTrack} disabled={busy}>Track…</button>{/if}
        {#if trackLook}<span class="small mono">az {trackLook.look.az.toFixed(1)}° el {trackLook.look.el.toFixed(1)}° {trackLook.rx_hz ? `rx ${(trackLook.rx_hz / 1e6).toFixed(5)} MHz` : ""}</span>{/if}
      </div>
    {/if}
  </section>

  <section class="card">
    <h4>Logbook <span class="faint small">logs/logbook.adi</span></h4>
    <div class="row">
      <input class="mid mono" placeholder="callsign" bind:value={qso.call} aria-label="QSO call" />
      <input class="num mono" placeholder="MHz" bind:value={qso.freq} aria-label="QSO MHz" />
      <select bind:value={qso.mode}>{#each ["SSB", "CW", "FM", "FT8", "FT4", "RTTY", "AM"] as m (m)}<option>{m}</option>{/each}</select>
      <input class="tinyn" bind:value={qso.rst_sent} title="RST sent" />
      <input class="tinyn" bind:value={qso.rst_rcvd} title="RST received" />
      <input class="num mono" placeholder="grid" bind:value={qso.gridsquare} aria-label="QSO grid" />
      <input class="grow" placeholder="comment" bind:value={qso.comment} />
      <button onclick={logQso} disabled={busy || !qso.call.trim()}>Log QSO</button>
    </div>
    <table class="small mono">
      <tbody>
        {#each log.slice(0, 20) as q, i (i)}
          <tr data-qso={q.record.CALL}><td>{q.record.QSO_DATE} {q.record.TIME_ON?.slice(0, 4)}</td><td>{q.record.CALL}</td><td>{q.record.FREQ ?? ""}</td><td>{q.record.MODE ?? ""}</td><td>{q.record.GRIDSQUARE ?? ""}</td><td>{q.km != null ? `${q.km} km @ ${q.bearing}°` : ""}</td></tr>
        {/each}
      </tbody>
    </table>
  </section>

  <section class="card">
    <h4>Space weather <span class="faint small">NOAA SWPC</span></h4>
    <div class="row">
      <button onclick={getWx} disabled={busy}>Refresh</button>
      {#if wx}<span class="small mono">Kp {wx.kp ?? "–"} · A {wx.a_index ?? "–"} · SFI {wx.sfi ?? "–"} · SSN {wx.ssn ?? "–"} ({wx.ssn_month})</span><span class="small">{wx.conditions}</span>{/if}
    </div>
  </section>
</div>

<style>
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
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .mid {
    width: 130px;
  }
  .num {
    width: 80px;
  }
  .tinyn {
    width: 36px;
  }
  .grow {
    flex: 1;
    min-width: 100px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  .freq {
    font-size: 26px;
  }
  .ptt {
    min-width: 120px;
    user-select: none;
    touch-action: none;
  }
  .ptt.tx {
    background: var(--red);
    color: #fff;
  }
  table {
    border-collapse: collapse;
    width: 100%;
  }
  td,
  th {
    padding: 1px 6px;
    text-align: left;
    border-bottom: 1px solid var(--border);
  }
  tr.up td {
    color: var(--green);
  }
  tr.sel {
    background: color-mix(in srgb, var(--cyan) 12%, transparent);
  }
</style>
