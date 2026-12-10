// Timeline evaluation: easing presets, keyframe sampling, joint values with
// couplings (gear ratios, lead screws) and the camera path. Pure and
// deterministic, so a frame at time t is the same in the viewport, in an
// export and in a test.
import type { CameraKey, DesignDoc, DesignObject, Easing, Key, TrackValue, Vec3 } from "./doc";
import { callArg } from "./ops";

export const EASINGS: Easing[] = ["linear", "ease-in", "ease-out", "ease-in-out", "smooth", "step"];

export function ease(e: Easing | undefined, x: number): number {
  const t = Math.max(0, Math.min(1, x));
  switch (e ?? "linear") {
    case "ease-in":
      return t * t * t;
    case "ease-out":
      return 1 - (1 - t) ** 3;
    case "ease-in-out":
      return t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2;
    case "smooth":
      return t * t * (3 - 2 * t);
    case "step":
      return t >= 1 ? 1 : 0;
    default:
      return t;
  }
}

function hexLerp(a: string, b: string, f: number): string {
  const pa = parseInt(a.slice(1), 16);
  const pb = parseInt(b.slice(1), 16);
  let out = "#";
  for (const sh of [16, 8, 0]) {
    const x = (pa >> sh) & 255;
    const y = (pb >> sh) & 255;
    out += Math.round(x + (y - x) * f)
      .toString(16)
      .padStart(2, "0");
  }
  return out;
}

function lerpValue(a: TrackValue, b: TrackValue, f: number): TrackValue {
  if (typeof a === "number" && typeof b === "number") return a + (b - a) * f;
  if (Array.isArray(a) && Array.isArray(b) && a.length === b.length) return a.map((x, i) => x + ((b[i] as number) - x) * f);
  if (typeof a === "string" && typeof b === "string" && /^#[0-9a-f]{6}$/i.test(a) && /^#[0-9a-f]{6}$/i.test(b)) return hexLerp(a.toLowerCase(), b.toLowerCase(), f);
  // Booleans and anything else hold until the next key.
  return f >= 1 ? b : a;
}

/** Index of the last key at or before t (keys sorted by t). */
function keyIndex(keys: { t: number }[], t: number): number {
  let lo = 0;
  let hi = keys.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (keys[mid].t <= t) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/** Value of a track at time t: held before the first key and after the last. */
export function sampleTrack<V extends TrackValue>(keys: Key<V>[], t: number): V {
  if (!keys.length) throw new Error("empty track");
  if (t <= keys[0].t) return keys[0].value;
  const last = keys[keys.length - 1];
  if (t >= last.t) return last.value;
  const i = keyIndex(keys, t);
  const a = keys[i];
  const b = keys[i + 1];
  const span = b.t - a.t;
  const f = span > 0 ? ease(b.ease, (t - a.t) / span) : 1;
  return lerpValue(a.value, b.value, f) as V;
}

export function sampleCamera(keys: CameraKey[], t: number): { position: Vec3; target: Vec3 } | null {
  if (!keys.length) return null;
  const pos = sampleTrack(
    keys.map((k) => ({ t: k.t, value: k.position as number[], ease: k.ease })),
    t,
  ) as number[];
  const tgt = sampleTrack(
    keys.map((k) => ({ t: k.t, value: k.target as number[], ease: k.ease })),
    t,
  ) as number[];
  return { position: [pos[0], pos[1], pos[2]], target: [tgt[0], tgt[1], tgt[2]] };
}

export interface ObjectPose {
  position?: Vec3;
  rotation?: Vec3;
  scale?: Vec3;
  visible?: boolean;
  color?: string;
}

export interface Frame {
  objects: Map<string, ObjectPose>;
  joints: Map<string, number>;
  camera: { position: Vec3; target: Vec3 } | null;
}

/** Everything the timeline sets at time t (looping is the caller's choice of t). */
export function evaluate(doc: DesignDoc, t: number): Frame {
  const objects = new Map<string, ObjectPose>();
  const joints = new Map<string, number>();
  for (const j of doc.joints ?? []) joints.set(j.id, j.value ?? 0);
  const a = doc.animation;
  if (a) {
    for (const tr of a.tracks) {
      if (!tr.keys.length) continue;
      const v = sampleTrack(tr.keys, t);
      if (tr.target.startsWith("joint:")) {
        if (typeof v === "number") joints.set(tr.target.slice(6), v);
        continue;
      }
      const pose = objects.get(tr.target) ?? {};
      if ((tr.property === "position" || tr.property === "rotation" || tr.property === "scale") && Array.isArray(v) && v.length === 3) pose[tr.property] = [v[0], v[1], v[2]];
      else if (tr.property === "visible") pose.visible = Boolean(v);
      else if (tr.property === "color" && typeof v === "string") pose.color = v;
      objects.set(tr.target, pose);
    }
    // Couplings run in document order, so a chain (motor → gear → screw) resolves in one pass.
    for (const c of a.couplings ?? []) {
      const d = joints.get(c.driver);
      if (d === undefined) continue;
      joints.set(c.driven, c.kind === "gear" ? d * c.ratio : (d / 360) * c.pitch);
    }
  }
  return { objects, joints, camera: a?.camera?.length ? sampleCamera(a.camera, t) : null };
}

/** Tooth count of a gear part: a `teeth=`, `number_of_teeth=` or `z=` argument of its call. */
export function teethOf(o: DesignObject | undefined): number | null {
  const s = o?.source;
  if (!s || (s.kind !== "library" && s.kind !== "file") || !s.call) return null;
  if (s.kind === "library" && !/gear|sprocket|pinion|rack/i.test(s.name + s.call)) return null;
  for (const k of ["teeth", "number_of_teeth", "num_teeth", "z"]) {
    const v = callArg(s.call, k);
    const n = v === null ? NaN : Number(v);
    if (Number.isFinite(n) && n > 0) return n;
  }
  return null;
}

/** Wrap a playhead into the timeline (looping) or clamp it. */
export function playhead(t: number, duration: number, loop: boolean): number {
  if (duration <= 0) return 0;
  if (loop) return ((t % duration) + duration) % duration;
  return Math.max(0, Math.min(duration, t));
}
