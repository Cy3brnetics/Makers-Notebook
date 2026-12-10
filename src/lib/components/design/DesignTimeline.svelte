<script lang="ts">
  import type { DesignDoc, Easing, Vec3 } from "../../design/doc";
  import { EASINGS, teethOf } from "../../design/anim";
  import { byId, worldBounds } from "../../design/ops";
  import { beltDrive, explode, gearPair, hinge, limitJoint, linearSlide, removeTrack, rotateAbout, setCameraKey, setKey, turntable, PRESETS, type PresetName } from "../../design/presets";
  import { label } from "../../design/compile";

  // Timeline: play / scrub / loop, keyframes for the selection and the
  // camera, the hard-coded motion presets, joint sliders (the kinematic
  // sim driven by a parameter) and export.
  let {
    doc,
    selection,
    t = $bindable(0),
    playing = $bindable(false),
    followCamera = $bindable(true),
    jointValues,
    camera,
    onchange,
    onjoint,
    onexport,
    exportKind,
    exporting,
  }: {
    doc: DesignDoc;
    selection: string[];
    t: number;
    playing: boolean;
    followCamera: boolean;
    jointValues: Map<string, number>;
    camera: () => { position: Vec3; target: Vec3 };
    onchange: (next: DesignDoc) => void;
    onjoint: (id: string, value: number | null) => void;
    onexport: () => void;
    exportKind: string;
    exporting: boolean;
  } = $props();

  const anim = $derived(doc.animation);
  const duration = $derived(anim?.duration ?? 4);
  let easing = $state<Easing>("ease-in-out");
  let preset = $state<PresetName>("explode");
  let axis = $state<"x" | "y" | "z">("z");
  let amount = $state(1);
  let turns = $state(1);
  let pitch = $state(8);

  const axisVec = (a: "x" | "y" | "z"): Vec3 => (a === "x" ? [1, 0, 0] : a === "y" ? [0, 1, 0] : [0, 0, 1]);

  function keySelection(): void {
    let d = doc;
    for (const id of selection) {
      const o = byId(d, id);
      if (!o) continue;
      d = setKey(d, id, "position", t, [...o.transform.position], easing);
      d = setKey(d, id, "rotation", t, [...o.transform.rotation], easing);
    }
    onchange(d);
  }

  function keyVisibility(on: boolean): void {
    let d = doc;
    for (const id of selection) d = setKey(d, id, "visible", t, on, "step");
    onchange(d);
  }

  function keyCamera(): void {
    const c = camera();
    onchange(setCameraKey(doc, t, c.position, c.target, easing));
  }

  function setAnim(patch: Partial<NonNullable<DesignDoc["animation"]>>): void {
    const a = anim ?? { duration: 4, fps: 30, loop: true, tracks: [] };
    onchange({ ...doc, animation: { ...a, ...patch } });
  }

  const presetHelp: Record<PresetName, string> = {
    explode: "Parts move out from the assembly centre and back (amount = distance factor). Uses the selection, or every top-level part.",
    turntable: "The camera orbits the assembly (amount = turns).",
    rotate: "The selected part spins about an axis through its origin (amount = turns).",
    slide: "The selected part slides along an axis and back (amount = mm).",
    gear_pair: "Select the driving gear, then the driven one: the ratio comes from their tooth counts.",
    belt_drive: "Select the screw (or pulley), then the carriage: travel = turns × pitch.",
    hinge: "The selected part swings open about an axis through its lowest edge (amount = degrees).",
  };

  function applyPreset(): void {
    const id = selection[0];
    const dur = duration;
    let d = doc;
    switch (preset) {
      case "explode":
        d = explode(doc, { ids: selection.length ? selection : undefined, factor: amount, duration: dur });
        break;
      case "turntable":
        d = turntable(doc, { duration: dur, turns: Math.max(0.25, amount) });
        break;
      case "rotate":
        if (id) d = rotateAbout(doc, id, { axis: axisVec(axis), turns: amount, duration: dur });
        break;
      case "slide":
        if (id) d = linearSlide(doc, id, { axis: axisVec(axis), distance: amount, duration: dur });
        break;
      case "gear_pair":
        if (selection.length >= 2) d = gearPair(doc, selection[0], selection[1], { turns, duration: dur, axis: axisVec(axis) });
        break;
      case "belt_drive":
        if (selection.length >= 2) d = beltDrive(doc, selection[0], selection[1], { pitch, axis: axisVec(axis), turns, duration: dur });
        break;
      case "hinge":
        if (id) {
          const b = worldBounds(doc, id);
          d = hinge(doc, id, { pivot: [b.min[0], b.min[1], b.min[2]], axis: axisVec(axis), angle: amount, duration: dur });
        }
        break;
    }
    onchange(d);
  }

  const needs = $derived(preset === "gear_pair" || preset === "belt_drive" ? 2 : preset === "explode" || preset === "turntable" ? 0 : 1);
  const gearInfo = $derived(preset === "gear_pair" && selection.length >= 2 ? `${teethOf(byId(doc, selection[0])) ?? "?"} : ${teethOf(byId(doc, selection[1])) ?? "?"} teeth` : "");
  const trackLabel = (target: string) => (target.startsWith("joint:") ? `joint ${target.slice(6)}` : label(byId(doc, target) ?? { id: target, source: { kind: "group" }, transform: { position: [0, 0, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }, origin: "manual" }));
  const fmtT = (x: number) => x.toFixed(2);
</script>

<div class="tl">
  <div class="bar">
    <button class="ghost" onclick={() => (playing = !playing)} title="Play / pause (Space)">{playing ? "⏸" : "▶"}</button>
    <button class="ghost" onclick={() => { playing = false; t = 0; }} title="Back to the start">⏮</button>
    <input class="scrub" type="range" min="0" max={duration} step={1 / (anim?.fps ?? 30)} bind:value={t} oninput={() => (playing = false)} aria-label="Time" />
    <span class="mono small">{fmtT(t)} / {fmtT(duration)} s</span>
    <label class="small"><input type="checkbox" checked={anim?.loop ?? true} onchange={(e) => setAnim({ loop: e.currentTarget.checked })} /> loop</label>
    <label class="small" title="Use the camera keys during playback"><input type="checkbox" bind:checked={followCamera} /> camera</label>
    <label class="small">len <input class="n" type="number" min="0.5" max="600" step="0.5" value={duration} onchange={(e) => setAnim({ duration: Math.max(0.5, +e.currentTarget.value) })} /></label>
    <span class="spacer"></span>
    <button class="ghost small" disabled={exporting || !anim} onclick={onexport} title="Saved under renders/ in the project">{exporting ? "Exporting…" : `Export ${exportKind}`}</button>
  </div>
  <div class="bar">
    <select bind:value={easing} aria-label="Easing">
      {#each EASINGS as e (e)}<option value={e}>{e}</option>{/each}
    </select>
    <button class="ghost small" disabled={!selection.length} onclick={keySelection} title="Key the selection's position and rotation at the playhead">◆ Key</button>
    <button class="ghost small" disabled={!selection.length} onclick={() => keyVisibility(false)}>Key hide</button>
    <button class="ghost small" disabled={!selection.length} onclick={() => keyVisibility(true)}>Key show</button>
    <button class="ghost small" onclick={keyCamera} title="Key the current view at the playhead">🎥 Key camera</button>
    <span class="sep"></span>
    <select bind:value={preset} aria-label="Motion preset" title={presetHelp[preset]}>
      {#each PRESETS as p (p)}<option value={p}>{p.replace("_", " ")}</option>{/each}
    </select>
    {#if preset !== "explode" && preset !== "turntable"}
      <select bind:value={axis} aria-label="Axis"><option value="x">X</option><option value="y">Y</option><option value="z">Z</option></select>
    {/if}
    {#if preset === "gear_pair" || preset === "belt_drive"}
      <label class="small">turns <input class="n" type="number" step="0.5" bind:value={turns} /></label>
      {#if preset === "belt_drive"}<label class="small">pitch <input class="n" type="number" step="0.5" bind:value={pitch} /> mm</label>{/if}
      <span class="faint small">{gearInfo}</span>
    {:else}
      <label class="small">amount <input class="n" type="number" step="any" bind:value={amount} /></label>
    {/if}
    <button class="ghost small" disabled={selection.length < needs} onclick={applyPreset} title={presetHelp[preset]}>Add</button>
  </div>
  {#if anim?.tracks.length || anim?.camera?.length}
    <div class="tracks">
      {#if anim?.camera?.length}
        <div class="track">
          <span class="tname">camera</span>
          <div class="lane">
            {#each anim.camera as k (k.t)}<button class="key cam" style:left="{(k.t / duration) * 100}%" title="{fmtT(k.t)} s" onclick={() => (t = k.t)} aria-label="Camera key at {fmtT(k.t)} s"></button>{/each}
          </div>
          <button class="ghost tiny" onclick={() => setAnim({ camera: undefined })} title="Remove the camera path">✕</button>
        </div>
      {/if}
      {#each anim?.tracks ?? [] as tr (tr.target + tr.property)}
        <div class="track">
          <span class="tname" title={tr.target}>{trackLabel(tr.target)} · {tr.property}</span>
          <div class="lane">
            {#each tr.keys as k (k.t)}<button class="key" style:left="{(k.t / duration) * 100}%" title="{fmtT(k.t)} s{k.ease ? ` · ${k.ease}` : ''}" onclick={() => (t = k.t)} aria-label="Key at {fmtT(k.t)} s"></button>{/each}
          </div>
          <button class="ghost tiny" onclick={() => onchange(removeTrack(doc, tr.target, tr.property))} title="Remove this track">✕</button>
        </div>
      {/each}
      <div class="playhead" style:left="calc(110px + (100% - 140px) * {t / duration})"></div>
    </div>
  {/if}
  {#if doc.joints?.length}
    <div class="joints">
      {#each doc.joints as j (j.id)}
        {@const lo = j.min ?? (j.kind === "revolute" ? -180 : -100)}
        {@const hi = j.max ?? (j.kind === "revolute" ? 180 : 100)}
        <div class="joint">
          <span class="tname" title="{j.kind} joint on {j.child}">{j.id} · {label(byId(doc, j.child) ?? { id: j.child, source: { kind: "group" }, transform: { position: [0, 0, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }, origin: "manual" })}</span>
          <input type="range" min={lo} max={hi} step={j.kind === "revolute" ? 1 : 0.1} value={jointValues.get(j.id) ?? j.value ?? 0} oninput={(e) => onjoint(j.id, +e.currentTarget.value)} aria-label="Joint {j.id}" />
          <span class="mono small">{(jointValues.get(j.id) ?? j.value ?? 0).toFixed(1)}{j.kind === "revolute" ? "°" : " mm"}</span>
          <label class="small">min <input class="n" type="number" value={j.min ?? ""} onchange={(e) => onchange(limitJoint(doc, j.id, +e.currentTarget.value, j.max ?? hi))} /></label>
          <label class="small">max <input class="n" type="number" value={j.max ?? ""} onchange={(e) => onchange(limitJoint(doc, j.id, j.min ?? lo, +e.currentTarget.value))} /></label>
          {#if jointValues.has(j.id)}<button class="ghost tiny" onclick={() => onjoint(j.id, null)} title="Back to the timeline">↺</button>{/if}
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .tl {
    border-top: 1px solid var(--border);
    padding: 4px 8px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
    max-height: 34vh;
    overflow: auto;
  }
  .bar {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .scrub {
    flex: 1;
    min-width: 120px;
  }
  .n {
    width: 52px;
  }
  .sep {
    width: 1px;
    height: 16px;
    background: var(--border);
  }
  .spacer {
    flex: 1;
  }
  .tracks {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .track,
  .joint {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .tname {
    width: 104px;
    flex: none;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--fg-dim, #9ca3af);
    font-size: 11px;
  }
  .lane {
    position: relative;
    flex: 1;
    height: 14px;
    background: rgba(255, 255, 255, 0.04);
    border-radius: 3px;
  }
  .key {
    position: absolute;
    top: 2px;
    width: 9px;
    height: 9px;
    min-height: 0;
    padding: 0;
    transform: translateX(-50%) rotate(45deg);
    background: var(--amber, #f59e0b);
    border: none;
  }
  .key.cam {
    background: var(--cyan, #22d3ee);
  }
  .playhead {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 1px;
    background: #f43f5e;
    pointer-events: none;
  }
  .joints input[type="range"] {
    flex: 1;
  }
  .tiny {
    min-height: 0;
    padding: 1px 6px;
  }
  .small {
    font-size: 11px;
  }
</style>
