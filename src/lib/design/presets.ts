// Hard-coded motion presets for demos and simple sims. Each one adds joints,
// tracks or camera keys to the document's animation section; nothing is
// generated freely, so a small model picking "gear_pair" gets the same
// result as a person clicking it. The Rust ops (mn-design) mirror these.
import type { Animation, DesignDoc, Joint, Key, Track, Vec3 } from "./doc";
import { teethOf } from "./anim";
import { byId, nextId, worldBounds, worldMatrix } from "./ops";
import { applyPoint, boxCenter, invert, length, sub, unionBoxes } from "./math";

function withAnim(doc: DesignDoc, duration: number): Animation {
  const a = doc.animation;
  return a ? { ...a, duration: Math.max(a.duration, duration), tracks: [...a.tracks] } : { duration, fps: 30, loop: true, tracks: [] };
}

function setTrack(anim: Animation, track: Track): void {
  anim.tracks = anim.tracks.filter((t) => !(t.target === track.target && t.property === track.property));
  anim.tracks.push(track);
}

function addJoint(doc: DesignDoc, j: Omit<Joint, "id">): { doc: DesignDoc; id: string } {
  const id = nextId(doc, "j");
  const joints = (doc.joints ?? []).filter((x) => x.child !== j.child);
  return { doc: { ...doc, joints: [...joints, { id, ...j }] }, id };
}

const worldPos = (doc: DesignDoc, id: string): Vec3 => applyPoint(worldMatrix(doc, id), [0, 0, 0]);

function topLevelParts(doc: DesignDoc): string[] {
  return doc.objects.filter((o) => !o.parent).map((o) => o.id);
}

export interface ExplodeOpts {
  ids?: string[];
  factor?: number;
  duration?: number;
  mode?: "explode" | "assemble" | "both";
}

/** Move each part out along its offset from the assembly centre, and back. */
export function explode(doc: DesignDoc, o: ExplodeOpts = {}): DesignDoc {
  const ids = (o.ids?.length ? o.ids : topLevelParts(doc)).filter((id) => byId(doc, id));
  const factor = o.factor ?? 1;
  const dur = o.duration ?? 2;
  const all = unionBoxes(ids.map((id) => worldBounds(doc, id)));
  if (!all) return doc;
  const c = boxCenter(all);
  const anim = withAnim(doc, dur);
  for (const id of ids) {
    const obj = byId(doc, id)!;
    const off = sub(boxCenter(worldBounds(doc, id)), c).map((x) => x * factor) as Vec3;
    // A world offset in the parent's frame.
    let local = off;
    if (obj.parent) {
      const inv = invert(worldMatrix(doc, obj.parent));
      local = [inv[0] * off[0] + inv[4] * off[1] + inv[8] * off[2], inv[1] * off[0] + inv[5] * off[1] + inv[9] * off[2], inv[2] * off[0] + inv[6] * off[1] + inv[10] * off[2]];
    }
    const rest = obj.transform.position;
    const out: Vec3 = [rest[0] + local[0], rest[1] + local[1], rest[2] + local[2]];
    const mode = o.mode ?? "both";
    const keys: Key[] =
      mode === "explode"
        ? [{ t: 0, value: [...rest] }, { t: dur, value: out, ease: "ease-in-out" }]
        : mode === "assemble"
          ? [{ t: 0, value: out }, { t: dur, value: [...rest], ease: "ease-in-out" }]
          : [{ t: 0, value: [...rest] }, { t: dur / 2, value: out, ease: "ease-in-out" }, { t: dur, value: [...rest], ease: "ease-in-out" }];
    setTrack(anim, { target: id, property: "position", keys });
  }
  return { ...doc, animation: anim };
}

export interface TurntableOpts {
  duration?: number;
  turns?: number;
  radius?: number;
  height?: number;
  center?: Vec3;
}

/** The camera orbits the assembly (keys every 10°, linear). */
export function turntable(doc: DesignDoc, o: TurntableOpts = {}): DesignDoc {
  const dur = o.duration ?? 6;
  const turns = o.turns ?? 1;
  const box = unionBoxes(doc.objects.map((x) => worldBounds(doc, x.id)));
  const c = o.center ?? (box ? boxCenter(box) : [0, 0, 0]);
  const diag = box ? length(sub(box.max, box.min)) : 100;
  const r = o.radius ?? Math.max(diag * 1.6, 20);
  const h = o.height ?? r * 0.5;
  const steps = Math.max(4, Math.round(36 * turns));
  const anim = withAnim(doc, dur);
  anim.camera = [];
  for (let i = 0; i <= steps; i++) {
    const a = (i / steps) * turns * 2 * Math.PI;
    anim.camera.push({ t: (i / steps) * dur, position: [c[0] + r * Math.cos(a), c[1] + r * Math.sin(a), c[2] + h], target: [...c], ...(i ? { ease: "linear" as const } : {}) });
  }
  return { ...doc, animation: anim };
}

function spin(anim: Animation, joint: string, degrees: number, dur: number): void {
  setTrack(anim, { target: `joint:${joint}`, property: "value", keys: [{ t: 0, value: 0 }, { t: dur, value: degrees, ease: "linear" }] });
}

export interface RotateOpts {
  axis?: Vec3;
  pivot?: Vec3;
  turns?: number;
  duration?: number;
  parent?: string;
}

/** Spin a part about an axis through a pivot (default: its origin). */
export function rotateAbout(doc: DesignDoc, id: string, o: RotateOpts = {}): DesignDoc {
  if (!byId(doc, id)) return doc;
  const dur = o.duration ?? 4;
  const j = addJoint(doc, { kind: "revolute", child: id, ...(o.parent ? { parent: o.parent } : {}), origin: o.pivot ?? worldPos(doc, id), axis: o.axis ?? [0, 0, 1] });
  const anim = withAnim(j.doc, dur);
  spin(anim, j.id, 360 * (o.turns ?? 1), dur);
  return { ...j.doc, animation: anim };
}

export interface SlideOpts {
  axis?: Vec3;
  distance?: number;
  duration?: number;
  parent?: string;
}

/** Slide out along an axis and back. */
export function linearSlide(doc: DesignDoc, id: string, o: SlideOpts = {}): DesignDoc {
  if (!byId(doc, id)) return doc;
  const dur = o.duration ?? 2;
  const d = o.distance ?? 20;
  const j = addJoint(doc, { kind: "prismatic", child: id, ...(o.parent ? { parent: o.parent } : {}), origin: worldPos(doc, id), axis: o.axis ?? [1, 0, 0], min: Math.min(0, d), max: Math.max(0, d) });
  const anim = withAnim(j.doc, dur);
  setTrack(anim, { target: `joint:${j.id}`, property: "value", keys: [{ t: 0, value: 0 }, { t: dur / 2, value: d, ease: "ease-in-out" }, { t: dur, value: 0, ease: "ease-in-out" }] });
  return { ...j.doc, animation: anim };
}

export interface GearOpts {
  ratio?: number;
  turns?: number;
  duration?: number;
  axis?: Vec3;
}

/** Two meshing gears: the driver turns, the driven one follows at -teeth_a/teeth_b (or `ratio`). */
export function gearPair(doc: DesignDoc, driver: string, driven: string, o: GearOpts = {}): DesignDoc {
  if (!byId(doc, driver) || !byId(doc, driven)) return doc;
  const ta = teethOf(byId(doc, driver));
  const tb = teethOf(byId(doc, driven));
  const ratio = o.ratio ?? (ta && tb ? -ta / tb : -1);
  const dur = o.duration ?? 4;
  const axis = o.axis ?? [0, 0, 1];
  const a = addJoint(doc, { kind: "revolute", child: driver, origin: worldPos(doc, driver), axis });
  const b = addJoint(a.doc, { kind: "revolute", child: driven, origin: worldPos(a.doc, driven), axis });
  const anim = withAnim(b.doc, dur);
  spin(anim, a.id, 360 * (o.turns ?? 1), dur);
  anim.couplings = [...(anim.couplings ?? []).filter((c) => c.driven !== b.id), { kind: "gear", driver: a.id, driven: b.id, ratio }];
  return { ...b.doc, animation: anim };
}

export interface DriveOpts {
  /** Millimetres of travel per turn (lead screw lead, or pulley circumference for a belt). */
  pitch: number;
  axis?: Vec3;
  turns?: number;
  duration?: number;
}

/** A lead screw or belt: the screw turns, the carriage travels pitch mm per turn along the axis. */
export function beltDrive(doc: DesignDoc, screw: string, carriage: string, o: DriveOpts): DesignDoc {
  if (!byId(doc, screw) || !byId(doc, carriage)) return doc;
  const dur = o.duration ?? 4;
  const axis = o.axis ?? [1, 0, 0];
  const a = addJoint(doc, { kind: "revolute", child: screw, origin: worldPos(doc, screw), axis });
  const b = addJoint(a.doc, { kind: "prismatic", child: carriage, origin: worldPos(a.doc, carriage), axis });
  const anim = withAnim(b.doc, dur);
  spin(anim, a.id, 360 * (o.turns ?? 1), dur);
  anim.couplings = [...(anim.couplings ?? []).filter((c) => c.driven !== b.id), { kind: "screw", driver: a.id, driven: b.id, pitch: o.pitch }];
  return { ...b.doc, animation: anim };
}

export interface HingeOpts {
  pivot?: Vec3;
  axis?: Vec3;
  angle?: number;
  duration?: number;
}

/** Open to `angle` and close again, limited to [0, angle]. */
export function hinge(doc: DesignDoc, id: string, o: HingeOpts = {}): DesignDoc {
  if (!byId(doc, id)) return doc;
  const dur = o.duration ?? 2;
  const ang = o.angle ?? 90;
  const j = addJoint(doc, { kind: "revolute", child: id, origin: o.pivot ?? worldPos(doc, id), axis: o.axis ?? [1, 0, 0], min: Math.min(0, ang), max: Math.max(0, ang) });
  const anim = withAnim(j.doc, dur);
  setTrack(anim, { target: `joint:${j.id}`, property: "value", keys: [{ t: 0, value: 0 }, { t: dur / 2, value: ang, ease: "ease-in-out" }, { t: dur, value: 0, ease: "ease-in-out" }] });
  return { ...j.doc, animation: anim };
}

/** Set limits on an existing joint (the "simple joint limits" preset). */
export function limitJoint(doc: DesignDoc, jointId: string, min: number, max: number): DesignDoc {
  return { ...doc, joints: (doc.joints ?? []).map((j) => (j.id === jointId ? { ...j, min: Math.min(min, max), max: Math.max(min, max) } : j)) };
}

export const PRESETS = ["explode", "turntable", "rotate", "slide", "gear_pair", "belt_drive", "hinge"] as const;
export type PresetName = (typeof PRESETS)[number];

/** Add or replace the key at time t on a track (made if missing). */
export function setKey(doc: DesignDoc, target: string, property: Track["property"], t: number, value: Key["value"], ease: Key["ease"] = "ease-in-out"): DesignDoc {
  const anim = withAnim(doc, Math.max(t, doc.animation?.duration ?? 4));
  const old = anim.tracks.find((x) => x.target === target && x.property === property);
  const keys = (old?.keys ?? []).filter((k) => Math.abs(k.t - t) > 1e-3);
  keys.push({ t, value, ...(keys.length ? { ease } : {}) });
  keys.sort((a, b) => a.t - b.t);
  setTrack(anim, { target, property, keys });
  return { ...doc, animation: anim };
}

/** Add or replace a camera key at time t. */
export function setCameraKey(doc: DesignDoc, t: number, position: Vec3, target: Vec3, ease: Key["ease"] = "ease-in-out"): DesignDoc {
  const anim = withAnim(doc, Math.max(t, doc.animation?.duration ?? 4));
  const keys = (anim.camera ?? []).filter((k) => Math.abs(k.t - t) > 1e-3);
  keys.push({ t, position: [...position], target: [...target], ...(keys.length ? { ease } : {}) });
  keys.sort((a, b) => a.t - b.t);
  anim.camera = keys;
  return { ...doc, animation: anim };
}

export function removeTrack(doc: DesignDoc, target: string, property: Track["property"]): DesignDoc {
  if (!doc.animation) return doc;
  return { ...doc, animation: { ...doc.animation, tracks: doc.animation.tracks.filter((t) => !(t.target === target && t.property === property)) } };
}
