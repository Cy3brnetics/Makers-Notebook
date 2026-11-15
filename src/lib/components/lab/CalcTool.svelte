<script lang="ts">
  import { antenna, batteryLife, divider, dividerPair, fmt, ledResistor, nearestE, ohms, parseEng, rcFilter, stepsBelt, stepsCorrect, stepsLeadscrew, traceWidth, type Series } from "../../calc";

  // Engineering calculators. Inputs accept engineering notation (4k7, 100n,
  // 2.2u, 433MHz); results update as you type.
  const n = (s: string): number | null => parseEng(s);
  const u = (v: number | null): number | undefined => v ?? undefined;

  // Ohm's law: fill any two.
  let oV = $state("12"), oI = $state(""), oR = $state("24"), oP = $state("");
  const oRes = $derived(ohms({ v: u(n(oV)), i: u(n(oI)), r: u(n(oR)), p: u(n(oP)) }));

  let dVin = $state("12"), dR1 = $state("10k"), dR2 = $state("4k7"), dWant = $state("3.3"), dSeries = $state<Series>(24);
  const dRes = $derived.by(() => { const [a, b, c] = [n(dVin), n(dR1), n(dR2)]; return a != null && b != null && c != null ? divider(a, b, c) : null; });
  const dPair = $derived.by(() => { const [a, w] = [n(dVin), n(dWant)]; return a != null && w != null ? dividerPair(a, w, dSeries) : null; });

  let lVs = $state("5"), lVf = $state("2.0"), lI = $state("20m"), lN = $state("1");
  const lRes = $derived.by(() => { const [a, b, c, d] = [n(lVs), n(lVf), n(lI), n(lN)]; return a != null && b != null && c != null && d != null ? ledResistor(a, b, c, Math.max(1, Math.round(d))) : null; });

  let bCap = $state("2000"), bAct = $state("20"), bActT = $state("1"), bSleep = $state("10u"), bSleepT = $state("59"), bDerate = $state("0.85");
  // Currents are typed in mA (so "10u" means 10 µA → 0.01 mA).
  const bRes = $derived.by(() => {
    const v = [n(bCap), n(bAct), n(bActT), n(bSleep), n(bSleepT), n(bDerate)];
    if (v.some((x) => x == null)) return null;
    const [capacity, active, activeTime, sleepRaw, sleepTime, derate] = v as number[];
    const sleep = /[uµn]/.test(bSleep) ? sleepRaw * 1000 : sleepRaw;
    return batteryLife({ capacity, active, activeTime, sleep, sleepTime, derate });
  });

  let sSteps = $state("200"), sMicro = $state("16"), sPitch = $state("2"), sTeeth = $state("20"), sLead = $state("8"), sCur = $state("80"), sCmd = $state("100"), sMeas = $state("98");
  const nums = (...xs: string[]): number[] | null => { const v = xs.map(n); return v.every((x) => x != null) ? (v as number[]) : null; };
  const sBelt = $derived.by(() => { const v = nums(sSteps, sMicro, sPitch, sTeeth); return v ? stepsBelt(v[0], v[1], v[2], v[3]) : null; });
  const sScrew = $derived.by(() => { const v = nums(sSteps, sMicro, sLead); return v ? stepsLeadscrew(v[0], v[1], v[2]) : null; });
  const sFix = $derived.by(() => { const v = nums(sCur, sCmd, sMeas); return v ? stepsCorrect(v[0], v[1], v[2]) : null; });

  let tI = $state("1"), tRise = $state("10"), tOz = $state("1"), tOuter = $state(true), tLen = $state("50");
  const tRes = $derived.by(() => { const v = nums(tI, tRise, tOz, tLen); return v ? traceWidth(v[0], v[1], v[2], tOuter, v[3]) : null; });

  let aF = $state("433.92MHz"), aVf = $state("0.95");
  const aRes = $derived.by(() => { const v = nums(aF, aVf); return v ? antenna(v[0], v[1]) : null; });

  let rR = $state("10k"), rC = $state("100n"), rE = $state("4600"), rSeries = $state<Series>(24);
  const rRes = $derived.by(() => { const v = nums(rR, rC); return v ? rcFilter(v[0], v[1]) : null; });
  const eRes = $derived.by(() => { const v = n(rE); return v == null ? null : { near: nearestE(v, rSeries), up: nearestE(v, rSeries, "up"), down: nearestE(v, rSeries, "down") }; });

  const m = (v: number | null | undefined, digits = 4) => fmt(v, "m", digits);
</script>

<div class="calcs">
  <section class="card" data-calc="ohms">
    <h3>Ohm's law <span class="faint">fill any two</span></h3>
    <div class="grid">
      <label>V <input bind:value={oV} placeholder="volts" /></label>
      <label>I <input bind:value={oI} placeholder="amps" /></label>
      <label>R <input bind:value={oR} placeholder="ohms" /></label>
      <label>P <input bind:value={oP} placeholder="watts" /></label>
    </div>
    <p class="out mono">{#if oRes}{fmt(oRes.v, "V")} · {fmt(oRes.i, "A")} · {fmt(oRes.r, "Ω")} · {fmt(oRes.p, "W")}{:else}<span class="faint">enter two values</span>{/if}</p>
  </section>

  <section class="card" data-calc="divider">
    <h3>Voltage divider</h3>
    <div class="grid">
      <label>Vin <input bind:value={dVin} /></label>
      <label>R1 (top) <input bind:value={dR1} /></label>
      <label>R2 (bottom) <input bind:value={dR2} /></label>
    </div>
    <p class="out mono">{#if dRes}Vout {fmt(dRes.vout, "V")} · {fmt(dRes.i, "A")} · R1 {fmt(dRes.p1, "W")} · R2 {fmt(dRes.p2, "W")}{:else}–{/if}</p>
    <div class="grid">
      <label>Want Vout <input bind:value={dWant} /></label>
      <label>Series <select bind:value={dSeries}>{#each [6, 12, 24, 48, 96] as s (s)}<option value={s}>E{s}</option>{/each}</select></label>
    </div>
    <p class="out mono">{#if dPair}R1 {fmt(dPair.r1, "Ω", 3)}, R2 {fmt(dPair.r2, "Ω", 3)} → {fmt(dPair.vout, "V")} ({(dPair.error * 100).toFixed(2)} %){:else}<span class="faint">Vout must be between 0 and Vin</span>{/if}</p>
  </section>

  <section class="card" data-calc="led">
    <h3>LED resistor</h3>
    <div class="grid">
      <label>Supply <input bind:value={lVs} /></label>
      <label>LED Vf <input bind:value={lVf} /></label>
      <label>Current <input bind:value={lI} /></label>
      <label>LEDs in series <input bind:value={lN} /></label>
    </div>
    <p class="out mono">{#if lRes}{fmt(lRes.r, "Ω")} → use {fmt(lRes.e24, "Ω", 3)} (E24, next up): {fmt(lRes.iActual, "A")}, resistor {fmt(lRes.pR, "W")}{:else}<span class="faint">supply must be above the LED drop</span>{/if}</p>
  </section>

  <section class="card" data-calc="battery">
    <h3>Battery life</h3>
    <div class="grid">
      <label>Capacity mAh <input bind:value={bCap} /></label>
      <label>Awake mA <input bind:value={bAct} /></label>
      <label>Awake s <input bind:value={bActT} /></label>
      <label>Asleep mA (10u = 10 µA) <input bind:value={bSleep} /></label>
      <label>Asleep s <input bind:value={bSleepT} /></label>
      <label>Usable fraction <input bind:value={bDerate} /></label>
    </div>
    <p class="out mono">{#if bRes}average {fmt(bRes.avg / 1000, "A")} → {bRes.hours < 48 ? `${bRes.hours.toFixed(1)} h` : `${bRes.days.toFixed(1)} days`}{:else}–{/if}</p>
  </section>

  <section class="card" data-calc="steps">
    <h3>Steps per mm</h3>
    <div class="grid">
      <label>Motor steps/rev <input bind:value={sSteps} /></label>
      <label>Microsteps <input bind:value={sMicro} /></label>
      <label>Belt pitch mm <input bind:value={sPitch} /></label>
      <label>Pulley teeth <input bind:value={sTeeth} /></label>
      <label>Leadscrew lead mm <input bind:value={sLead} /></label>
    </div>
    <p class="out mono">belt {sBelt != null ? +sBelt.toFixed(4) : "–"} · leadscrew {sScrew != null ? +sScrew.toFixed(4) : "–"} steps/mm</p>
    <div class="grid">
      <label>Current steps/mm <input bind:value={sCur} /></label>
      <label>Commanded mm <input bind:value={sCmd} /></label>
      <label>Measured mm <input bind:value={sMeas} /></label>
    </div>
    <p class="out mono">corrected {sFix != null ? +sFix.toFixed(3) : "–"} steps/mm</p>
  </section>

  <section class="card" data-calc="trace">
    <h3>PCB trace width <span class="faint">IPC-2221 formula</span></h3>
    <div class="grid">
      <label>Current A <input bind:value={tI} /></label>
      <label>Temp rise °C <input bind:value={tRise} /></label>
      <label>Copper oz <input bind:value={tOz} /></label>
      <label>Length mm <input bind:value={tLen} /></label>
      <label class="check"><input type="checkbox" bind:checked={tOuter} /> outer layer</label>
    </div>
    <p class="out mono">{#if tRes}{tRes.widthMm.toFixed(3)} mm ({tRes.widthMil.toFixed(1)} mil) · {fmt(tRes.r, "Ω")} · drop {fmt(tRes.drop, "V")} · {fmt(tRes.p, "W")}{:else}–{/if}</p>
    <p class="note faint">IPC-2152 replaced this curve with charts; treat the result as a first estimate and check against your fab's rules.</p>
  </section>

  <section class="card" data-calc="antenna">
    <h3>Antenna length</h3>
    <div class="grid">
      <label>Frequency <input bind:value={aF} /></label>
      <label>Velocity factor <input bind:value={aVf} /></label>
    </div>
    <p class="out mono">{#if aRes}λ {m(aRes.lambda)} · ½λ dipole {m(aRes.half)} · ¼λ {m(aRes.quarter)} · ⅝λ {m(aRes.fiveEighths)}{:else}–{/if}</p>
  </section>

  <section class="card" data-calc="rc">
    <h3>RC filter &amp; standard values</h3>
    <div class="grid">
      <label>R <input bind:value={rR} /></label>
      <label>C <input bind:value={rC} /></label>
    </div>
    <p class="out mono">{#if rRes}fc {fmt(rRes.fc, "Hz")} · τ {fmt(rRes.tau, "s")}{:else}–{/if}</p>
    <div class="grid">
      <label>Value <input bind:value={rE} /></label>
      <label>Series <select bind:value={rSeries}>{#each [6, 12, 24, 48, 96] as s (s)}<option value={s}>E{s}</option>{/each}</select></label>
    </div>
    <p class="out mono">{#if eRes}nearest {fmt(eRes.near, "", 3)} · below {fmt(eRes.down, "", 3)} · above {fmt(eRes.up, "", 3)}{:else}–{/if}</p>
  </section>
</div>

<style>
  .calcs {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(280px, 1fr));
    gap: 10px;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 8px 10px;
    background: var(--panel-2);
  }
  h3 {
    margin: 0 0 6px;
    font-size: 13px;
  }
  h3 .faint {
    font-weight: normal;
    font-size: 11px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(110px, 1fr));
    gap: 4px 8px;
  }
  label {
    display: flex;
    flex-direction: column;
    font-size: 11px;
    color: var(--fg-dim);
  }
  label.check {
    flex-direction: row;
    align-items: center;
    gap: 4px;
  }
  input:not([type="checkbox"]),
  select {
    width: 100%;
  }
  .out {
    margin: 6px 0;
    font-size: 12px;
    color: var(--cyan);
  }
  .note {
    font-size: 10px;
    margin: 0;
  }
</style>
