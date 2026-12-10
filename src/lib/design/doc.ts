// The BLADE design document (`*.design.json`): the source of truth for the
// drag-and-drop CAD workspace. It compiles deterministically to a .scad file
// beside it (compile.ts). The same schema is read and written by the Rust
// crate `mn-design`, which the AI design tools use, so the shape is fixed:
// change it in both places and in docs/cad-design.md.
import type { Box3, Vec3 } from "./math";

export type { Box3, Vec3 } from "./math";

export const DESIGN_FORMAT = "blade-design";
/** Drag-and-drop payload type for parts dragged into the design viewport (Library, palette). */
export const PART_MIME = "application/x-blade-part";
export const DESIGN_VERSION = 1;

export type ParamValue = number | boolean | string | number[];
export type PrimitiveShape = "cube" | "sphere" | "cylinder" | "cone" | "torus";
export const PRIMITIVES: PrimitiveShape[] = ["cube", "sphere", "cylinder", "cone", "torus"];
export type BoolOp = "union" | "difference" | "intersection";

export type Source =
  /** A library part: its include lines and the call that makes it. */
  | { kind: "library"; lib?: string; name: string; includes: string[]; call: string }
  | { kind: "primitive"; shape: PrimitiveShape; params: Record<string, ParamValue> }
  /** Another .scad file, relative to the design's folder. With `call`, `use <path>` + the call; without, the file's own top-level geometry, with `params` overriding its customizer variables. */
  | { kind: "file"; path: string; call?: string; params?: Record<string, ParamValue> }
  /** A group of the objects whose `parent` is this one; with `op`, a boolean of them (the first child is the base). */
  | { kind: "group"; op?: BoolOp };

export interface Transform {
  position: Vec3;
  /** Degrees, OpenSCAD order (X, then Y, then Z). */
  rotation: Vec3;
  scale: Vec3;
}

export interface Locks {
  move?: boolean;
  rotate?: boolean;
  scale?: boolean;
  delete?: boolean;
}

export type Origin = "manual" | "ai";

export interface DesignObject {
  id: string;
  name?: string;
  source: Source;
  transform: Transform;
  /** `#rrggbb` */
  color?: string;
  parent?: string;
  origin: Origin;
  /** Who added it, for AI objects (agent id or model). */
  by?: string;
  locks?: Locks;
  /** Hidden in the viewport; compiled as background (%) so it never prints. */
  hidden?: boolean;
  /** The part's mesh bounds in its own frame, cached from the last render (align, explode and AI ops use it). */
  bounds?: Box3;
}

export type JointKind = "revolute" | "prismatic";
export interface Joint {
  id: string;
  kind: JointKind;
  /** The object that moves (with everything grouped under it). */
  child: string;
  /** The body it rides on; none: the world. */
  parent?: string;
  /** A point on the axis, in world coordinates at rest. */
  origin: Vec3;
  axis: Vec3;
  /** Degrees (revolute) or millimetres (prismatic). */
  min?: number;
  max?: number;
  value?: number;
}

export type Easing = "linear" | "ease-in" | "ease-out" | "ease-in-out" | "smooth" | "step";
export type TrackValue = number | boolean | string | number[];
export interface Key<V = TrackValue> {
  t: number;
  value: V;
  /** Easing from the previous key into this one. */
  ease?: Easing;
}
export type TrackProperty = "position" | "rotation" | "scale" | "visible" | "color" | "value";
export interface Track {
  /** An object id, or `joint:<id>` with property `value`. */
  target: string;
  property: TrackProperty;
  keys: Key[];
}
export interface CameraKey {
  t: number;
  position: Vec3;
  target: Vec3;
  ease?: Easing;
}
export type Coupling =
  /** driven = driver * ratio (gears: -teeth_driver / teeth_driven). */
  | { kind: "gear"; driver: string; driven: string; ratio: number }
  /** Linear travel from rotation: driven(mm) = driver(deg) / 360 * pitch. */
  | { kind: "screw"; driver: string; driven: string; pitch: number };

export interface Animation {
  duration: number;
  fps: number;
  loop: boolean;
  tracks: Track[];
  camera?: CameraKey[];
  couplings?: Coupling[];
}

export interface Grid {
  size: number;
  angle: number;
  snap: boolean;
  faces: boolean;
}

export interface DesignDoc {
  format: typeof DESIGN_FORMAT;
  version: number;
  name: string;
  units: "mm";
  grid: Grid;
  objects: DesignObject[];
  joints?: Joint[];
  animation?: Animation;
}

export const DEFAULT_GRID: Grid = { size: 1, angle: 15, snap: true, faces: true };
export const IDENTITY: Transform = { position: [0, 0, 0], rotation: [0, 0, 0], scale: [1, 1, 1] };

export function newDesign(name = "Design"): DesignDoc {
  return { format: DESIGN_FORMAT, version: DESIGN_VERSION, name, units: "mm", grid: { ...DEFAULT_GRID }, objects: [] };
}

export const isDesignPath = (p: string): boolean => /\.design\.json$/i.test(p);
/** `cad/robot.design.json` → `cad/robot.scad` */
export const scadPathFor = (p: string): string => p.replace(/\.design\.json$/i, ".scad");
export const designDir = (p: string): string => (p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "");

// ------------------------------------------------------------ parse

class DesignError extends Error {}
const fail = (where: string, msg: string): never => {
  throw new DesignError(`${where}: ${msg}`);
};

function vec(v: unknown, where: string, dflt?: Vec3): Vec3 {
  if (v === undefined && dflt) return [...dflt];
  if (!Array.isArray(v) || v.length !== 3 || !v.every((x) => typeof x === "number" && Number.isFinite(x))) return fail(where, "expected [x, y, z] numbers");
  return [v[0], v[1], v[2]];
}

function str(v: unknown, where: string): string {
  if (typeof v !== "string") return fail(where, "expected a string");
  return v;
}

function optStr(v: unknown, where: string): string | undefined {
  return v === undefined || v === null ? undefined : str(v, where);
}

function paramValue(v: unknown, where: string): ParamValue {
  if (typeof v === "number" || typeof v === "boolean" || typeof v === "string") return v;
  if (Array.isArray(v) && v.every((x) => typeof x === "number")) return [...v];
  return fail(where, "a parameter is a number, boolean, string or list of numbers");
}

function parseSource(v: unknown, where: string): Source {
  if (!v || typeof v !== "object") return fail(where, "missing source");
  const s = v as Record<string, unknown>;
  switch (s.kind) {
    case "library":
      if (!Array.isArray(s.includes) || !s.includes.every((x) => typeof x === "string")) fail(`${where}.includes`, "expected a list of include lines");
      return { kind: "library", ...(s.lib !== undefined ? { lib: str(s.lib, `${where}.lib`) } : {}), name: str(s.name, `${where}.name`), includes: [...(s.includes as string[])], call: str(s.call, `${where}.call`) };
    case "primitive": {
      const shape = str(s.shape, `${where}.shape`) as PrimitiveShape;
      if (!PRIMITIVES.includes(shape)) fail(`${where}.shape`, `one of ${PRIMITIVES.join(", ")}`);
      const params: Record<string, ParamValue> = {};
      const raw = (s.params ?? {}) as Record<string, unknown>;
      for (const k of Object.keys(raw).sort()) params[k] = paramValue(raw[k], `${where}.params.${k}`);
      return { kind: "primitive", shape, params };
    }
    case "file": {
      const path = str(s.path, `${where}.path`);
      if (path.startsWith("/") || /^[A-Za-z]:/.test(path) || path.includes("\0")) fail(`${where}.path`, "a path relative to the design's folder");
      const call = optStr(s.call, `${where}.call`);
      const params: Record<string, ParamValue> = {};
      if (s.params !== undefined) {
        if (typeof s.params !== "object" || s.params === null || Array.isArray(s.params)) fail(`${where}.params`, "an object of customizer values");
        const raw = s.params as Record<string, unknown>;
        for (const k of Object.keys(raw).sort()) {
          if (!/^[A-Za-z_$][A-Za-z0-9_]*$/.test(k)) fail(`${where}.params.${k}`, "an OpenSCAD variable name");
          params[k] = paramValue(raw[k], `${where}.params.${k}`);
        }
      }
      const base: Source = call ? { kind: "file", path, call } : { kind: "file", path };
      return Object.keys(params).length && !call ? { ...base, params } : base;
    }
    case "group": {
      const op = s.op === undefined ? undefined : (str(s.op, `${where}.op`) as BoolOp);
      if (op && !["union", "difference", "intersection"].includes(op)) fail(`${where}.op`, "union, difference or intersection");
      return op ? { kind: "group", op } : { kind: "group" };
    }
    default:
      return fail(`${where}.kind`, "library, primitive, file or group");
  }
}

function parseObject(v: unknown, i: number): DesignObject {
  const where = `objects[${i}]`;
  if (!v || typeof v !== "object") return fail(where, "expected an object");
  const o = v as Record<string, unknown>;
  const id = str(o.id, `${where}.id`);
  if (!/^[A-Za-z0-9_-]{1,40}$/.test(id)) fail(`${where}.id`, "letters, digits, - and _ only");
  const t = (o.transform ?? {}) as Record<string, unknown>;
  const out: DesignObject = {
    id,
    source: parseSource(o.source, `${where}.source`),
    transform: { position: vec(t.position, `${where}.transform.position`, [0, 0, 0]), rotation: vec(t.rotation, `${where}.transform.rotation`, [0, 0, 0]), scale: vec(t.scale, `${where}.transform.scale`, [1, 1, 1]) },
    origin: o.origin === "ai" ? "ai" : "manual",
  };
  const name = optStr(o.name, `${where}.name`);
  if (name) out.name = name;
  if (o.color !== undefined) {
    const c = str(o.color, `${where}.color`).toLowerCase();
    if (!/^#[0-9a-f]{6}$/.test(c)) fail(`${where}.color`, "a #rrggbb colour");
    out.color = c;
  }
  const parent = optStr(o.parent, `${where}.parent`);
  if (parent) out.parent = parent;
  const by = optStr(o.by, `${where}.by`);
  if (by) out.by = by;
  if (o.locks && typeof o.locks === "object") {
    const l = o.locks as Record<string, unknown>;
    const locks: Locks = {};
    for (const k of ["move", "rotate", "scale", "delete"] as const) if (l[k] === true) locks[k] = true;
    if (Object.keys(locks).length) out.locks = locks;
  }
  if (o.hidden === true) out.hidden = true;
  if (o.bounds && typeof o.bounds === "object") {
    const b = o.bounds as Record<string, unknown>;
    out.bounds = { min: vec(b.min, `${where}.bounds.min`), max: vec(b.max, `${where}.bounds.max`) };
  }
  return out;
}

const EASE_SET = new Set<Easing>(["linear", "ease-in", "ease-out", "ease-in-out", "smooth", "step"]);
const easeOf = (v: unknown): Easing | undefined => (typeof v === "string" && EASE_SET.has(v as Easing) ? (v as Easing) : undefined);

function parseAnimation(v: unknown): Animation | undefined {
  if (!v || typeof v !== "object") return undefined;
  const a = v as Record<string, unknown>;
  const num = (x: unknown, d: number) => (typeof x === "number" && Number.isFinite(x) ? x : d);
  const tracks: Track[] = [];
  for (const [i, t] of (Array.isArray(a.tracks) ? a.tracks : []).entries()) {
    const r = t as Record<string, unknown>;
    const keys: Key[] = (Array.isArray(r.keys) ? r.keys : []).map((k: Record<string, unknown>, j: number) => {
      const key: Key = { t: num(k.t, 0), value: paramValue(k.value, `animation.tracks[${i}].keys[${j}].value`) };
      const e = easeOf(k.ease);
      if (e) key.ease = e;
      return key;
    });
    keys.sort((x, y) => x.t - y.t);
    tracks.push({ target: str(r.target, `animation.tracks[${i}].target`), property: str(r.property, `animation.tracks[${i}].property`) as TrackProperty, keys });
  }
  const out: Animation = { duration: Math.max(0.1, num(a.duration, 4)), fps: Math.min(120, Math.max(1, Math.round(num(a.fps, 30)))), loop: a.loop !== false, tracks };
  if (Array.isArray(a.camera)) {
    out.camera = a.camera.map((k: Record<string, unknown>, j: number) => {
      const key: CameraKey = { t: num(k.t, 0), position: vec(k.position, `animation.camera[${j}].position`), target: vec(k.target, `animation.camera[${j}].target`) };
      const e = easeOf(k.ease);
      if (e) key.ease = e;
      return key;
    });
    out.camera.sort((x, y) => x.t - y.t);
  }
  if (Array.isArray(a.couplings)) {
    out.couplings = a.couplings.flatMap((c: Record<string, unknown>): Coupling[] => {
      if (c.kind === "gear") return [{ kind: "gear", driver: String(c.driver), driven: String(c.driven), ratio: num(c.ratio, -1) }];
      if (c.kind === "screw") return [{ kind: "screw", driver: String(c.driver), driven: String(c.driven), pitch: num(c.pitch, 1) }];
      return [];
    });
  }
  return out;
}

function parseJoint(v: unknown, i: number): Joint {
  const where = `joints[${i}]`;
  const j = (v ?? {}) as Record<string, unknown>;
  const kind = j.kind === "prismatic" ? "prismatic" : j.kind === "revolute" ? "revolute" : fail(`${where}.kind`, "revolute or prismatic");
  const out: Joint = { id: str(j.id, `${where}.id`), kind, child: str(j.child, `${where}.child`), origin: vec(j.origin, `${where}.origin`, [0, 0, 0]), axis: vec(j.axis, `${where}.axis`, [0, 0, 1]) };
  const parent = optStr(j.parent, `${where}.parent`);
  if (parent) out.parent = parent;
  for (const k of ["min", "max", "value"] as const) if (typeof j[k] === "number" && Number.isFinite(j[k])) out[k] = j[k] as number;
  return out;
}

/** Parse and normalise a design file (fixed key order, sorted parameter names). Throws a message with the JSON path. */
export function parseDesign(text: string): DesignDoc {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch (e) {
    throw new DesignError(`not JSON: ${(e as Error).message}`);
  }
  const r = (raw ?? {}) as Record<string, unknown>;
  if (r.format !== DESIGN_FORMAT) fail("format", `expected "${DESIGN_FORMAT}"`);
  if (typeof r.version !== "number" || r.version > DESIGN_VERSION) fail("version", `this app reads version ${DESIGN_VERSION}`);
  const g = (r.grid ?? {}) as Record<string, unknown>;
  const doc: DesignDoc = {
    format: DESIGN_FORMAT,
    version: DESIGN_VERSION,
    name: typeof r.name === "string" ? r.name : "Design",
    units: "mm",
    grid: {
      size: typeof g.size === "number" && g.size >= 0 ? g.size : DEFAULT_GRID.size,
      angle: typeof g.angle === "number" && g.angle >= 0 ? g.angle : DEFAULT_GRID.angle,
      snap: g.snap !== false,
      faces: g.faces !== false,
    },
    objects: (Array.isArray(r.objects) ? r.objects : []).map(parseObject),
  };
  const ids = new Set<string>();
  for (const o of doc.objects) {
    if (ids.has(o.id)) fail("objects", `duplicate id ${o.id}`);
    ids.add(o.id);
  }
  for (const o of doc.objects) if (o.parent && !ids.has(o.parent)) delete o.parent;
  if (Array.isArray(r.joints) && r.joints.length) doc.joints = r.joints.map(parseJoint);
  const anim = parseAnimation(r.animation);
  if (anim) doc.animation = anim;
  return doc;
}

function canonSource(s: Source): Source {
  switch (s.kind) {
    case "library":
      return { kind: "library", ...(s.lib !== undefined ? { lib: s.lib } : {}), name: s.name, includes: [...s.includes], call: s.call };
    case "primitive": {
      const params: Record<string, ParamValue> = {};
      for (const k of Object.keys(s.params).sort()) params[k] = s.params[k];
      return { kind: "primitive", shape: s.shape, params };
    }
    case "file": {
      if (s.call) return { kind: "file", path: s.path, call: s.call };
      const keys = Object.keys(s.params ?? {}).sort();
      if (!keys.length) return { kind: "file", path: s.path };
      const params: Record<string, ParamValue> = {};
      for (const k of keys) params[k] = s.params![k];
      return { kind: "file", path: s.path, params };
    }
    case "group":
      return s.op ? { kind: "group", op: s.op } : { kind: "group" };
  }
}

/** The object with its keys in the one fixed order (and empty optionals dropped). */
export function canonObject(o: DesignObject): DesignObject {
  const out: DesignObject = {
    id: o.id,
    source: canonSource(o.source),
    transform: { position: [...o.transform.position], rotation: [...o.transform.rotation], scale: [...o.transform.scale] },
    origin: o.origin === "ai" ? "ai" : "manual",
  };
  if (o.name) out.name = o.name;
  if (o.color) out.color = o.color;
  if (o.parent) out.parent = o.parent;
  if (o.by) out.by = o.by;
  if (o.locks) {
    const l: Locks = {};
    for (const k of ["move", "rotate", "scale", "delete"] as const) if (o.locks[k]) l[k] = true;
    if (Object.keys(l).length) out.locks = l;
  }
  if (o.hidden) out.hidden = true;
  if (o.bounds) out.bounds = { min: [...o.bounds.min], max: [...o.bounds.max] };
  return out;
}

function canonJoint(j: Joint): Joint {
  const out: Joint = { id: j.id, kind: j.kind, child: j.child, origin: [...j.origin], axis: [...j.axis] };
  if (j.parent) out.parent = j.parent;
  for (const k of ["min", "max", "value"] as const) if (typeof j[k] === "number") out[k] = j[k];
  return out;
}

function canonKey<K extends { t: number; ease?: Easing }>(k: K, rest: Omit<K, "t" | "ease">): K {
  return { t: k.t, ...rest, ...(k.ease ? { ease: k.ease } : {}) } as K;
}

/** The whole document in canonical key order. */
export function canonDesign(doc: DesignDoc): DesignDoc {
  const out: DesignDoc = {
    format: DESIGN_FORMAT,
    version: DESIGN_VERSION,
    name: doc.name,
    units: "mm",
    grid: { size: doc.grid.size, angle: doc.grid.angle, snap: doc.grid.snap, faces: doc.grid.faces },
    objects: doc.objects.map(canonObject),
  };
  if (doc.joints?.length) out.joints = doc.joints.map(canonJoint);
  const a = doc.animation;
  if (a) {
    out.animation = {
      duration: a.duration,
      fps: a.fps,
      loop: a.loop,
      tracks: a.tracks.map((t) => ({ target: t.target, property: t.property, keys: t.keys.map((k) => canonKey(k, { value: k.value })) })),
    };
    if (a.camera?.length) out.animation.camera = a.camera.map((k) => canonKey(k, { position: [...k.position], target: [...k.target] }));
    if (a.couplings?.length) out.animation.couplings = a.couplings.map((c) => (c.kind === "gear" ? { kind: "gear", driver: c.driver, driven: c.driven, ratio: c.ratio } : { kind: "screw", driver: c.driver, driven: c.driven, pitch: c.pitch }));
  }
  return out;
}

/** Stable text: canonical key order, two-space JSON, final newline. */
export function serializeDesign(doc: DesignDoc): string {
  return JSON.stringify(canonDesign(doc), null, 2) + "\n";
}
