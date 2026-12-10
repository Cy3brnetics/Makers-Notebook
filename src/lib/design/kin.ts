// A small kinematic solver: revolute and prismatic joints with limits on a
// parent/child chain. No physics; each body's motion is its parent body's
// motion times its own joint, evaluated in a fixed order with cycle guards,
// so the same joint values always give the same poses.
import type { DesignDoc, DesignObject, Joint, Vec3 } from "./doc";
import type { Frame } from "./anim";
import { type Mat4, composeTRS, identity, multiply, normalize, rotateAboutPivot, translation } from "./math";

export function clampJoint(j: Joint, v: number): number {
  let x = v;
  if (typeof j.min === "number") x = Math.max(j.min, x);
  if (typeof j.max === "number") x = Math.min(j.max, x);
  return x;
}

/** The joint's own motion at value v (world frame, at rest). */
export function jointMatrix(j: Joint, v: number): Mat4 {
  const x = clampJoint(j, v);
  if (j.kind === "prismatic") {
    const a = normalize(j.axis);
    return translation([a[0] * x, a[1] * x, a[2] * x]);
  }
  return rotateAboutPivot(j.origin, j.axis, x);
}

/**
 * World-space motion of every object for the given joint values (missing:
 * the joint's stored value). Apply as `motion * restWorld`.
 */
export function solve(doc: DesignDoc, values: Map<string, number>): Map<string, Mat4> {
  const byChild = new Map<string, Joint>();
  for (const j of doc.joints ?? []) if (!byChild.has(j.child)) byChild.set(j.child, j);
  const objs = new Map(doc.objects.map((o) => [o.id, o] as const));
  const memo = new Map<string, Mat4>();
  const visiting = new Set<string>();
  const motion = (id: string): Mat4 => {
    const hit = memo.get(id);
    if (hit) return hit;
    if (visiting.has(id)) return identity();
    visiting.add(id);
    const o = objs.get(id);
    const j = byChild.get(id);
    const parent = j?.parent ?? o?.parent;
    let m = parent && objs.has(parent) ? motion(parent) : identity();
    if (j) m = multiply(m, jointMatrix(j, values.get(j.id) ?? j.value ?? 0));
    visiting.delete(id);
    memo.set(id, m);
    return m;
  };
  for (const o of doc.objects) motion(o.id);
  return memo;
}

function posedLocal(o: DesignObject, frame: Frame | null): Mat4 {
  const p = frame?.objects.get(o.id);
  const t = o.transform;
  return composeTRS((p?.position ?? t.position) as Vec3, (p?.rotation ?? t.rotation) as Vec3, (p?.scale ?? t.scale) as Vec3);
}

/** Final world matrix of every object at a timeline frame: joints × animated transforms × groups. */
export function posedWorld(doc: DesignDoc, frame: Frame | null): Map<string, Mat4> {
  const objs = new Map(doc.objects.map((o) => [o.id, o] as const));
  const rest = new Map<string, Mat4>();
  const restOf = (id: string, depth = 0): Mat4 => {
    const hit = rest.get(id);
    if (hit) return hit;
    const o = objs.get(id)!;
    const local = posedLocal(o, frame);
    const m = o.parent && objs.has(o.parent) && depth < 64 ? multiply(restOf(o.parent, depth + 1), local) : local;
    rest.set(id, m);
    return m;
  };
  const motion = solve(doc, frame?.joints ?? new Map());
  const out = new Map<string, Mat4>();
  for (const o of doc.objects) out.set(o.id, multiply(motion.get(o.id) ?? identity(), restOf(o.id)));
  return out;
}
