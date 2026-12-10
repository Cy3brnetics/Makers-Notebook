// Pure scene operations on a design document. Every op returns a new
// document and leaves its input untouched, so undo is a stack of documents.
// The AI design tools (crates/mn-design) implement the same ops in Rust.
import type { BoolOp, DesignDoc, DesignObject, Locks, Origin, ParamValue, Source, Transform, Vec3 } from "./doc";
import { IDENTITY, canonObject } from "./doc";
import { literal } from "./compile";
import { type Box3, type Mat4, applyPoint, axisAngle, boxCenter, composeTRS, decompose, invert, multiply, transformBox, translation, unionBoxes } from "./math";

export type Axis = "x" | "y" | "z";
const AX: Record<Axis, number> = { x: 0, y: 1, z: 2 };

const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T;

export function byId(doc: DesignDoc, id: string): DesignObject | undefined {
  return doc.objects.find((o) => o.id === id);
}

/** The next free id: `o<n+1>` after the largest `o<n>` in use. */
export function nextId(doc: DesignDoc, prefix = "o"): string {
  let max = 0;
  const re = new RegExp(`^${prefix}(\\d+)$`);
  for (const o of doc.objects) {
    const m = re.exec(o.id);
    if (m) max = Math.max(max, Number(m[1]));
  }
  for (const j of doc.joints ?? []) {
    const m = re.exec(j.id);
    if (m) max = Math.max(max, Number(m[1]));
  }
  return `${prefix}${max + 1}`;
}

export interface NewObject {
  source: Source;
  transform?: Partial<Transform>;
  name?: string;
  color?: string;
  parent?: string;
  origin?: Origin;
  by?: string;
  hidden?: boolean;
  locks?: Locks;
  bounds?: Box3;
}

export function addObject(doc: DesignDoc, o: NewObject): { doc: DesignDoc; id: string } {
  const id = nextId(doc);
  const obj: DesignObject = canonObject({
    id,
    source: clone(o.source),
    transform: { ...clone(IDENTITY), ...clone(o.transform ?? {}) },
    origin: o.origin ?? "manual",
    name: o.name,
    color: o.color,
    parent: o.parent && byId(doc, o.parent) ? o.parent : undefined,
    by: o.by,
    hidden: o.hidden,
    locks: o.locks,
    bounds: o.bounds,
  });
  return { doc: { ...doc, objects: [...doc.objects, obj] }, id };
}

function mapObjects(doc: DesignDoc, ids: Iterable<string>, f: (o: DesignObject) => DesignObject): DesignDoc {
  const set = new Set(ids);
  return { ...doc, objects: doc.objects.map((o) => (set.has(o.id) ? f(clone(o)) : o)) };
}

export function setTransform(doc: DesignDoc, id: string, patch: Partial<Transform> & { locks?: Locks }): DesignDoc {
  return mapObjects(doc, [id], (o) => {
    const { locks, ...t } = patch;
    if (t.position && !o.locks?.move) o.transform.position = [...t.position];
    if (t.rotation && !o.locks?.rotate) o.transform.rotation = [...t.rotation];
    if (t.scale && !o.locks?.scale) o.transform.scale = [...t.scale];
    if ("locks" in patch) o.locks = locks;
    return o;
  });
}

export function patchObject(doc: DesignDoc, id: string, patch: Partial<Pick<DesignObject, "name" | "color" | "hidden" | "locks" | "bounds" | "origin" | "by">>): DesignDoc {
  return mapObjects(doc, [id], (o) => canonObject({ ...o, ...clone(patch) }));
}

export function translate(doc: DesignDoc, ids: string[], d: Vec3): DesignDoc {
  return mapObjects(doc, ids, (o) => {
    if (!o.locks?.move) o.transform.position = [o.transform.position[0] + d[0], o.transform.position[1] + d[1], o.transform.position[2] + d[2]];
    return o;
  });
}

export function children(doc: DesignDoc, id: string): DesignObject[] {
  return doc.objects.filter((o) => o.parent === id);
}

/** Every object under `id` (depth first, document order). */
export function descendants(doc: DesignDoc, id: string): DesignObject[] {
  const out: DesignObject[] = [];
  const seen = new Set<string>([id]);
  const walk = (p: string) => {
    for (const c of children(doc, p)) {
      if (seen.has(c.id)) continue;
      seen.add(c.id);
      out.push(c);
      walk(c.id);
    }
  };
  walk(id);
  return out;
}

export function ancestors(doc: DesignDoc, id: string): string[] {
  const out: string[] = [];
  let cur = byId(doc, id)?.parent;
  while (cur && !out.includes(cur) && cur !== id) {
    out.push(cur);
    cur = byId(doc, cur)?.parent;
  }
  return out;
}

export function localMatrix(o: DesignObject): Mat4 {
  return composeTRS(o.transform.position, o.transform.rotation, o.transform.scale);
}

/** Object → world, through its groups. */
export function worldMatrix(doc: DesignDoc, id: string): Mat4 {
  const o = byId(doc, id);
  if (!o) return composeTRS([0, 0, 0], [0, 0, 0], [1, 1, 1]);
  let m = localMatrix(o);
  for (const a of ancestors(doc, id)) {
    const p = byId(doc, a);
    if (p) m = multiply(localMatrix(p), m);
  }
  return m;
}

/** World-space box of an object: its bounds (or its children's), else a point at its origin. */
export function worldBounds(doc: DesignDoc, id: string): Box3 {
  const o = byId(doc, id);
  if (o?.source.kind === "group") {
    const kids = children(doc, id).map((c) => worldBounds(doc, c.id));
    const u = unionBoxes(kids);
    if (u) return u;
  }
  const m = worldMatrix(doc, id);
  if (o?.bounds) return transformBox(m, o.bounds);
  const p = applyPoint(m, [0, 0, 0]);
  return { min: [...p], max: [...p] };
}

/** Remove objects and everything grouped under them; delete-locked objects stay (with their parents). */
export function removeObjects(doc: DesignDoc, ids: string[]): DesignDoc {
  const kill = new Set<string>();
  for (const id of ids) {
    const o = byId(doc, id);
    if (!o || o.locks?.delete) continue;
    const sub = descendants(doc, id);
    if (sub.some((s) => s.locks?.delete)) continue;
    kill.add(id);
    sub.forEach((s) => kill.add(s.id));
  }
  const joints = (doc.joints ?? []).filter((j) => !kill.has(j.child) && !(j.parent && kill.has(j.parent)));
  const out: DesignDoc = { ...doc, objects: doc.objects.filter((o) => !kill.has(o.id)) };
  if (doc.joints) out.joints = joints;
  if (doc.animation) out.animation = { ...doc.animation, tracks: doc.animation.tracks.filter((t) => !kill.has(t.target)) };
  return out;
}

/** Copy objects (with their children), offset by `offset`. Returns the new top-level ids. */
export function duplicate(doc: DesignDoc, ids: string[], offset: Vec3 = [0, 0, 0]): { doc: DesignDoc; ids: string[] } {
  let d = doc;
  const tops: string[] = [];
  const roots = ids.filter((id) => !ancestors(doc, id).some((a) => ids.includes(a)));
  for (const id of roots) {
    const src = byId(doc, id);
    if (!src) continue;
    const map = new Map<string, string>();
    const copyOne = (o: DesignObject, parent: string | undefined, top: boolean) => {
      const t = clone(o.transform);
      if (top) t.position = [t.position[0] + offset[0], t.position[1] + offset[1], t.position[2] + offset[2]];
      const r = addObject(d, { source: o.source, transform: t, name: o.name, color: o.color, parent, origin: o.origin, by: o.by, hidden: o.hidden, bounds: o.bounds, locks: o.locks });
      d = r.doc;
      map.set(o.id, r.id);
      return r.id;
    };
    const topId = copyOne(src, src.parent, true);
    tops.push(topId);
    for (const s of descendants(doc, id)) copyOne(s, map.get(s.parent!), false);
  }
  return { doc: d, ids: tops };
}

function commonParent(doc: DesignDoc, ids: string[]): string | undefined {
  const ps = new Set(ids.map((id) => byId(doc, id)?.parent));
  return ps.size === 1 ? [...ps][0] : undefined;
}

/** Make `id` a child of `parent` (null: top level), keeping where it is in the world. Cycles are refused (no change). */
export function reparent(doc: DesignDoc, id: string, parent: string | null): DesignDoc {
  const o = byId(doc, id);
  if (!o) return doc;
  if (parent && (parent === id || ancestors(doc, parent).includes(id) || byId(doc, parent)?.source.kind !== "group")) return doc;
  const world = worldMatrix(doc, id);
  const pw = parent ? worldMatrix(doc, parent) : composeTRS([0, 0, 0], [0, 0, 0], [1, 1, 1]);
  const local = decompose(multiply(invert(pw), world));
  return mapObjects(doc, [id], (x) => {
    x.transform = { position: local.position, rotation: local.rotation, scale: local.scale };
    if (parent) x.parent = parent;
    else delete x.parent;
    return canonObject(x);
  });
}

/** Group objects under a new group (identity transform, so nothing moves). */
export function group(doc: DesignDoc, ids: string[], name?: string, op?: BoolOp): { doc: DesignDoc; id: string } {
  const parent = commonParent(doc, ids);
  const r = addObject(doc, { source: op ? { kind: "group", op } : { kind: "group" }, name, parent });
  let d = r.doc;
  // The group takes the place of its first member in the document order.
  const first = Math.min(...ids.map((id) => d.objects.findIndex((o) => o.id === id)).filter((i) => i >= 0));
  if (Number.isFinite(first)) {
    const objs = d.objects.filter((o) => o.id !== r.id);
    objs.splice(first, 0, d.objects.find((o) => o.id === r.id)!);
    d = { ...d, objects: objs };
  }
  for (const id of ids) d = reparent(d, id, r.id);
  return { doc: d, id: r.id };
}

/** Dissolve a group: its children keep their world pose and move up a level. */
export function ungroup(doc: DesignDoc, id: string): DesignDoc {
  const g = byId(doc, id);
  if (!g || g.source.kind !== "group") return doc;
  let d = doc;
  for (const c of children(doc, id)) d = reparent(d, c.id, g.parent ?? null);
  return { ...d, objects: d.objects.filter((o) => o.id !== id) };
}

/** A boolean as a scene op: a group with `op` over the objects, the first one the base. */
export function booleanOp(doc: DesignDoc, ids: string[], op: BoolOp): { doc: DesignDoc; id: string } {
  const r = group(doc, ids, op, op);
  // Order the children as given (base first).
  const kids = ids.map((id) => r.doc.objects.find((o) => o.id === id)!).filter(Boolean);
  const rest = r.doc.objects.filter((o) => !ids.includes(o.id));
  const at = rest.findIndex((o) => o.id === r.id) + 1;
  rest.splice(at, 0, ...kids);
  return { doc: { ...r.doc, objects: rest }, id: r.id };
}

/** Move along `axis` so the boxes' min / centre / max line up with the selection's extent. */
export function align(doc: DesignDoc, ids: string[], axis: Axis, mode: "min" | "center" | "max"): DesignDoc {
  const k = AX[axis];
  const boxes = ids.map((id) => worldBounds(doc, id));
  const all = unionBoxes(boxes);
  if (!all) return doc;
  const target = mode === "min" ? all.min[k] : mode === "max" ? all.max[k] : (all.min[k] + all.max[k]) / 2;
  let d = doc;
  ids.forEach((id, i) => {
    const b = boxes[i];
    const cur = mode === "min" ? b.min[k] : mode === "max" ? b.max[k] : (b.min[k] + b.max[k]) / 2;
    const delta: Vec3 = [0, 0, 0];
    delta[k] = target - cur;
    d = translateWorld(d, id, delta);
  });
  return d;
}

/** Move by a world-space delta, whatever the object's groups. */
export function translateWorld(doc: DesignDoc, id: string, delta: Vec3): DesignDoc {
  const o = byId(doc, id);
  if (!o || o.locks?.move) return doc;
  if (!o.parent) return translate(doc, [id], delta);
  const pw = worldMatrix(doc, o.parent);
  const inv = invert(pw);
  const local: Vec3 = [inv[0] * delta[0] + inv[4] * delta[1] + inv[8] * delta[2], inv[1] * delta[0] + inv[5] * delta[1] + inv[9] * delta[2], inv[2] * delta[0] + inv[6] * delta[1] + inv[10] * delta[2]];
  return translate(doc, [id], local);
}

/** Equal centre spacing along `axis` between the two outermost objects. */
export function distribute(doc: DesignDoc, ids: string[], axis: Axis): DesignDoc {
  if (ids.length < 3) return doc;
  const k = AX[axis];
  const rows = ids.map((id) => ({ id, c: boxCenter(worldBounds(doc, id))[k] })).sort((a, b) => a.c - b.c || a.id.localeCompare(b.id));
  const first = rows[0].c;
  const step = (rows[rows.length - 1].c - first) / (rows.length - 1);
  let d = doc;
  rows.forEach((r, i) => {
    if (i === 0 || i === rows.length - 1) return;
    const delta: Vec3 = [0, 0, 0];
    delta[k] = first + step * i - r.c;
    d = translateWorld(d, r.id, delta);
  });
  return d;
}

/** Mirror across the plane `axis = about` (default: the selection's centre). Exact: rotation and scale are rewritten, not approximated. */
export function mirror(doc: DesignDoc, ids: string[], axis: Axis, about?: number, copy = true): { doc: DesignDoc; ids: string[] } {
  const k = AX[axis];
  const all = unionBoxes(ids.map((id) => worldBounds(doc, id)));
  const plane = about ?? (all ? (all.min[k] + all.max[k]) / 2 : 0);
  let d = doc;
  let targets = ids;
  if (copy) {
    const r = duplicate(doc, ids);
    d = r.doc;
    targets = r.ids;
  }
  for (const id of targets) {
    const o = byId(d, id)!;
    const world = worldMatrix(d, id);
    // Reflect in world space: M * W, where M flips `axis` about `plane`.
    const m = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
    m[k * 5] = -1;
    m[12 + k] = 2 * plane;
    const pw = o.parent ? worldMatrix(d, o.parent) : composeTRS([0, 0, 0], [0, 0, 0], [1, 1, 1]);
    const local = multiply(invert(pw), multiply(m, world));
    const dec = decompose(local);
    d = mapObjects(d, [id], (x) => {
      x.transform = dec;
      return x;
    });
  }
  return { doc: d, ids: copy ? targets : ids };
}

/** `count` copies in a row (the original counts as the first). */
export function arrayLinear(doc: DesignDoc, id: string, count: number, step: Vec3): { doc: DesignDoc; ids: string[] } {
  let d = doc;
  const ids: string[] = [];
  for (let i = 1; i < Math.max(1, Math.min(500, Math.floor(count))); i++) {
    const r = duplicate(d, [id], [step[0] * i, step[1] * i, step[2] * i]);
    d = r.doc;
    ids.push(...r.ids);
  }
  return { doc: d, ids };
}

/** `count` copies around an axis through `center`, over `angle` degrees (360: evenly round). */
export function arrayPolar(doc: DesignDoc, id: string, count: number, opts: { center: Vec3; axis: Axis | Vec3; angle?: number }): { doc: DesignDoc; ids: string[] } {
  const n = Math.max(1, Math.min(500, Math.floor(count)));
  const total = opts.angle ?? 360;
  const step = Math.abs(total) >= 360 ? total / n : total / Math.max(1, n - 1);
  const axis: Vec3 = typeof opts.axis === "string" ? ([0, 0, 0].map((_, i) => (i === AX[opts.axis as Axis] ? 1 : 0)) as Vec3) : opts.axis;
  let d = doc;
  const ids: string[] = [];
  for (let i = 1; i < n; i++) {
    const r = duplicate(d, [id]);
    d = r.doc;
    const cid = r.ids[0];
    const o = byId(d, cid)!;
    const rot = multiply(translation(opts.center), multiply(axisAngle(axis, step * i), translation([-opts.center[0], -opts.center[1], -opts.center[2]])));
    const world = worldMatrix(d, cid);
    const pw = o.parent ? worldMatrix(d, o.parent) : composeTRS([0, 0, 0], [0, 0, 0], [1, 1, 1]);
    const dec = decompose(multiply(invert(pw), multiply(rot, world)));
    const clean = (v: Vec3): Vec3 => v.map((x) => (Math.abs(x) < 1e-9 ? 0 : Math.round(x * 1e9) / 1e9)) as Vec3;
    d = mapObjects(d, [cid], (x) => {
      x.transform = { position: clean(dec.position), rotation: clean(dec.rotation), scale: clean(dec.scale) };
      return x;
    });
    ids.push(cid);
  }
  return { doc: d, ids };
}

/** Split a call's top-level arguments: `f(a, b=1)` → name "f", args ["a", "b=1"]. */
function splitCall(call: string): { head: string; args: string[]; tail: string } | null {
  const open = call.indexOf("(");
  if (open < 0) return null;
  let depth = 0;
  let quote = false;
  let start = open + 1;
  const args: string[] = [];
  for (let i = open; i < call.length; i++) {
    const c = call[i];
    if (quote) {
      if (c === "\\") i++;
      else if (c === '"') quote = false;
      continue;
    }
    if (c === '"') quote = true;
    else if (c === "(" || c === "[" || c === "{") depth++;
    else if (c === ")" || c === "]" || c === "}") {
      depth--;
      if (depth === 0) {
        const last = call.slice(start, i).trim();
        if (last) args.push(last);
        return { head: call.slice(0, open), args, tail: call.slice(i + 1) };
      }
    } else if (c === "," && depth === 1) {
      args.push(call.slice(start, i).trim());
      start = i + 1;
    }
  }
  return null;
}

/** Set (or add) a named argument in a module call. */
export function setCallArg(call: string, name: string, lit: string): string {
  const s = splitCall(call);
  if (!s) return call;
  const re = new RegExp(`^${name.replace(/[$]/g, "\\$")}\\s*=`);
  const i = s.args.findIndex((a) => re.test(a));
  const args = [...s.args];
  if (i >= 0) {
    args[i] = `${args[i].slice(0, args[i].indexOf("=")).trimEnd()}=${lit}`;
  } else args.push(`${name}=${lit}`);
  return `${s.head}(${args.join(", ")})${s.tail}`;
}

/** Read a named numeric argument from a call. */
export function callArg(call: string, name: string): string | null {
  const s = splitCall(call);
  const a = s?.args.find((x) => new RegExp(`^${name}\\s*=`).test(x));
  return a ? a.slice(a.indexOf("=") + 1).trim() : null;
}

/** Change one parameter: primitive params, or a named argument of a library / module call. */
export function setParam(doc: DesignDoc, id: string, name: string, value: ParamValue): DesignDoc {
  return mapObjects(doc, [id], (o) => {
    const s = o.source;
    if (s.kind === "primitive") s.params[name] = value;
    else if ((s.kind === "library" || s.kind === "file") && s.call) s.call = setCallArg(s.call, name, literal(value));
    return canonObject(o);
  });
}

/** Undo/redo over immutable snapshots (capped). */
export class History<T> {
  private past: T[] = [];
  private future: T[] = [];
  constructor(private limit = 200) {}
  push(state: T): void {
    this.past.push(state);
    if (this.past.length > this.limit) this.past.shift();
    this.future = [];
  }
  get canUndo(): boolean {
    return this.past.length > 0;
  }
  get canRedo(): boolean {
    return this.future.length > 0;
  }
  undo(current: T): T | null {
    const s = this.past.pop();
    if (s === undefined) return null;
    this.future.push(current);
    return s;
  }
  redo(current: T): T | null {
    const s = this.future.pop();
    if (s === undefined) return null;
    this.past.push(current);
    return s;
  }
  clear(): void {
    this.past = [];
    this.future = [];
  }
}
