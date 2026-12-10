// The design workspace viewport (three.js, Z up). Each object draws from
// its own cached mesh; repeated parts are instanced, static small parts are
// merged into one draw call, and moving ones stay separate so dragging only
// rewrites matrices. Rendering is continuous only while something moves
// (gizmo drag, orbit, playback) and on demand otherwise, with a frame meter
// and an adaptive pixel ratio / LOD fallback when frames run over 33 ms.
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { TransformControls } from "three/examples/jsm/controls/TransformControls.js";
import { mergeGeometries } from "three/examples/jsm/utils/BufferGeometryUtils.js";
import { AdaptiveQuality, FrameMeter, planBatches } from "./perf";
import type { Mat4, Vec3 } from "./math";
import type { ParamValue } from "./doc";

export interface SceneItem {
  id: string;
  /** Geometry key (mesh cache key); missing geometry draws a placeholder box. */
  key: string;
  matrix: Mat4;
  color: string;
  visible: boolean;
  /** Selected, dragged or animated: never merged. */
  dynamic: boolean;
  selected?: boolean;
  /** Translucent (boolean cutters while their group is being edited). */
  ghost?: boolean;
}

export interface Pick {
  id: string;
  point: Vec3;
  normal: Vec3;
}

export interface FrameStats {
  fps: number;
  ms: number;
  triangles: number;
  calls: number;
  ratio: number;
  lod: boolean;
  live: boolean;
}

export type Gizmo = "translate" | "rotate" | "scale" | null;
export type StdView = "front" | "back" | "right" | "left" | "top" | "bottom" | "iso";

/** Measurement as the shared view tools show it. */
export interface Measurement {
  a: THREE.Vector3;
  b: THREE.Vector3;
  distance: number;
  delta: [number, number, number];
}

const MERGE_MAX_TRIS = 20000;
const PLACEHOLDER = "__placeholder__";

/** Triangle soup for a primitive, matching OpenSCAD's placement (Z up), shown until the real mesh renders. */
export function primitivePositions(shape: string, p: Record<string, ParamValue>): Float32Array {
  const n = (k: string, d: number) => (typeof p[k] === "number" ? (p[k] as number) : d);
  const center = p.center === true;
  const fn = Math.max(8, Math.min(96, Math.round(n("fn", 48))));
  let g: THREE.BufferGeometry;
  switch (shape) {
    case "cube": {
      const s = Array.isArray(p.size) && p.size.length === 3 ? (p.size as number[]) : typeof p.size === "number" ? [p.size, p.size, p.size] : [10, 10, 10];
      g = new THREE.BoxGeometry(s[0], s[1], s[2]);
      if (!center) g.translate(s[0] / 2, s[1] / 2, s[2] / 2);
      break;
    }
    case "sphere":
      g = new THREE.SphereGeometry(n("r", 5), fn, Math.max(6, fn / 2));
      break;
    case "cylinder":
    case "cone": {
      const h = n("h", 10);
      const r1 = shape === "cone" ? n("r1", 5) : typeof p.r1 === "number" ? n("r1", 5) : n("r", 5);
      const r2 = shape === "cone" ? n("r2", 0) : typeof p.r2 === "number" ? n("r2", 5) : n("r", 5);
      g = new THREE.CylinderGeometry(r2, r1, h, fn);
      g.rotateX(Math.PI / 2);
      if (!center) g.translate(0, 0, h / 2);
      break;
    }
    case "torus":
      g = new THREE.TorusGeometry(n("R", 10), n("r", 2), 24, fn);
      break;
    default:
      g = new THREE.BoxGeometry(10, 10, 10);
  }
  const soup = g.index ? g.toNonIndexed() : g;
  const out = new Float32Array(soup.getAttribute("position").array as ArrayLike<number>);
  g.dispose();
  if (soup !== g) soup.dispose();
  return out;
}

interface GeoEntry {
  full: THREE.BufferGeometry;
  lod: THREE.BufferGeometry | null;
  tris: number;
}

type Ref = { kind: "single"; mesh: THREE.Mesh } | { kind: "inst"; mesh: THREE.InstancedMesh; index: number } | { kind: "merged" };

export class DesignViewer {
  readonly renderer: THREE.WebGLRenderer;
  readonly meter = new FrameMeter(60);
  readonly quality = new AdaptiveQuality({ maxRatio: Math.min(globalThis.devicePixelRatio || 1, 2), slowMs: 33, fastMs: 18, window: 8 });
  private scene = new THREE.Scene();
  private persp: THREE.PerspectiveCamera;
  private ortho: THREE.OrthographicCamera;
  private camera: THREE.PerspectiveCamera | THREE.OrthographicCamera;
  private controls: OrbitControls;
  private tc: TransformControls;
  private pivot = new THREE.Object3D();
  private dragStart = new THREE.Matrix4();
  private parts = new THREE.Group();
  private marks = new THREE.Group();
  private grid: THREE.GridHelper;
  private ground: THREE.Mesh;
  private sun: THREE.DirectionalLight;
  private raycaster = new THREE.Raycaster();
  private geos = new Map<string, GeoEntry>();
  private items: SceneItem[] = [];
  private refs = new Map<string, Ref>();
  private materials = new Map<string, THREE.Material>();
  private clipPlane = new THREE.Plane(new THREE.Vector3(0, 0, -1), 0);
  private reasons = new Set<string>();
  private looping = false;
  private frame = 0;
  private lastT = 0;
  private ro: ResizeObserver;
  private tmpM = new THREE.Matrix4();
  private bounds = new THREE.Box3();
  private down: { x: number; y: number } | null = null;
  private lodOn = false;
  private measurePts: THREE.Vector3[] = [];
  measuring = false;
  onMeasure: ((m: Measurement | null) => void) | null = null;
  /** Called before each drawn frame with the rAF time (animation playback hooks in here). */
  onBeforeFrame: ((t: number) => void) | null = null;
  onRender: (() => void) | null = null;
  /** A click (not a drag) on the canvas: the picked object or null. */
  onClick: ((pick: Pick | null, e: PointerEvent) => void) | null = null;
  onDragStart: (() => void) | null = null;
  onDrag: ((delta: Mat4) => void) | null = null;
  onDragEnd: ((delta: Mat4) => void) | null = null;

  constructor(private host: HTMLElement) {
    this.renderer = new THREE.WebGLRenderer({ antialias: true, preserveDrawingBuffer: true, powerPreference: "high-performance" });
    this.renderer.setPixelRatio(this.quality.ratio);
    this.renderer.setClearColor(0x0a0a0c);
    this.renderer.localClippingEnabled = true;
    host.appendChild(this.renderer.domElement);
    this.persp = new THREE.PerspectiveCamera(40, 1, 0.1, 100000);
    this.ortho = new THREE.OrthographicCamera(-100, 100, 100, -100, -100000, 100000);
    for (const c of [this.persp, this.ortho]) {
      c.up.set(0, 0, 1);
      c.position.set(160, -220, 160);
    }
    this.camera = this.persp;
    this.controls = new OrbitControls(this.camera, this.renderer.domElement);
    this.controls.addEventListener("change", () => this.request());
    this.controls.addEventListener("start", () => this.setLive("orbit", true));
    this.controls.addEventListener("end", () => this.setLive("orbit", false));
    this.scene.add(new THREE.HemisphereLight(0xffffff, 0x303040, 1.6));
    const key = new THREE.DirectionalLight(0xffffff, 1.6);
    key.position.set(1, -1.5, 2);
    this.persp.add(key);
    this.ortho.add(key.clone());
    this.sun = new THREE.DirectionalLight(0xffffff, 0.9);
    this.sun.position.set(150, -100, 300);
    this.sun.shadow.mapSize.set(2048, 2048);
    this.scene.add(this.sun, this.sun.target);
    this.grid = new THREE.GridHelper(400, 40, 0x3a3a44, 0x24242a);
    this.grid.rotateX(Math.PI / 2);
    this.ground = new THREE.Mesh(new THREE.PlaneGeometry(2000, 2000), new THREE.ShadowMaterial({ opacity: 0.25 }));
    this.ground.receiveShadow = true;
    this.ground.visible = false;
    this.scene.add(this.persp, this.ortho, this.grid, this.ground, this.parts, this.marks, this.pivot);
    this.tc = new TransformControls(this.camera, this.renderer.domElement);
    this.tc.setSpace("world");
    this.tc.addEventListener("change", () => this.request());
    this.tc.addEventListener("dragging-changed", (e) => {
      const on = (e as unknown as { value: boolean }).value;
      this.controls.enabled = !on;
      this.setLive("drag", on);
      if (on) {
        this.pivot.updateMatrixWorld(true);
        this.dragStart.copy(this.pivot.matrixWorld);
        this.onDragStart?.();
      } else this.onDragEnd?.(this.dragDelta());
    });
    this.tc.addEventListener("objectChange", () => this.onDrag?.(this.dragDelta()));
    this.scene.add(this.tc.getHelper());
    const el = this.renderer.domElement;
    el.addEventListener("pointerdown", (e) => (this.down = { x: e.clientX, y: e.clientY }));
    el.addEventListener("pointerup", (e) => this.onPointerUp(e));
    this.ro = new ResizeObserver(() => this.resize());
    this.ro.observe(host);
    this.resize();
    (el as HTMLCanvasElement & { mnDesign?: DesignViewer }).mnDesign = this;
  }

  static supported(): boolean {
    try {
      return !!document.createElement("canvas").getContext("webgl2");
    } catch {
      return false;
    }
  }

  get canvas(): HTMLCanvasElement {
    return this.renderer.domElement;
  }

  // ---------------------------------------------------------------- loop

  /** Keep rendering every frame while any reason is set (drag, orbit, play). */
  setLive(reason: string, on: boolean): void {
    if (on) this.reasons.add(reason);
    else this.reasons.delete(reason);
    if (this.reasons.size && !this.looping) {
      this.looping = true;
      cancelAnimationFrame(this.frame);
      this.frame = 0;
      this.lastT = 0;
      requestAnimationFrame(this.loop);
    }
  }

  private loop = (t: number): void => {
    if (!this.reasons.size) {
      this.looping = false;
      this.request();
      return;
    }
    if (this.lastT) {
      if (this.quality.sample(t - this.lastT)) this.applyQuality();
    }
    this.lastT = t;
    this.draw(t);
    requestAnimationFrame(this.loop);
  };

  request(): void {
    if (this.looping || this.frame) return;
    this.frame = requestAnimationFrame((t) => {
      this.frame = 0;
      this.draw(t);
    });
  }

  private draw(t: number): void {
    this.onBeforeFrame?.(t);
    const t0 = performance.now();
    this.renderer.render(this.scene, this.camera);
    this.meter.frame(t, performance.now() - t0);
    this.meter.triangles = this.renderer.info.render.triangles;
    this.meter.calls = this.renderer.info.render.calls;
    this.onRender?.();
  }

  private applyQuality(): void {
    this.renderer.setPixelRatio(this.quality.ratio);
    this.resize();
    if (this.quality.lod !== this.lodOn) {
      this.lodOn = this.quality.lod;
      this.swapLod();
    }
  }

  private swapLod(): void {
    for (const r of this.refs.values()) {
      if (r.kind === "merged") continue;
      const key = r.mesh.userData.key as string;
      const g = this.geos.get(key);
      if (g) r.mesh.geometry = this.lodOn && g.lod ? g.lod : g.full;
    }
    this.request();
  }

  stats(): FrameStats {
    return { fps: this.meter.fps, ms: this.meter.ms, triangles: this.meter.triangles, calls: this.meter.calls, ratio: this.quality.ratio, lod: this.lodOn, live: this.looping };
  }

  // ---------------------------------------------------------------- size, camera

  private resize(): void {
    const w = this.host.clientWidth;
    const h = this.host.clientHeight;
    if (!w || !h) return;
    this.renderer.setSize(w, h, false);
    this.renderer.domElement.style.width = "100%";
    this.renderer.domElement.style.height = "100%";
    this.persp.aspect = w / h;
    this.persp.updateProjectionMatrix();
    this.updateOrtho();
    this.request();
  }

  private updateOrtho(): void {
    const w = this.host.clientWidth || 1;
    const h = this.host.clientHeight || 1;
    const dist = this.camera.position.distanceTo(this.controls.target);
    const halfH = dist * Math.tan((this.persp.fov * Math.PI) / 360);
    this.ortho.left = (-halfH * w) / h;
    this.ortho.right = (halfH * w) / h;
    this.ortho.top = halfH;
    this.ortho.bottom = -halfH;
    this.ortho.zoom = 1;
    this.ortho.updateProjectionMatrix();
  }

  get projection(): "perspective" | "ortho" {
    return this.camera === this.ortho ? "ortho" : "perspective";
  }

  setProjection(p: "perspective" | "ortho"): void {
    const next = p === "ortho" ? this.ortho : this.persp;
    if (next === this.camera) return;
    next.position.copy(this.camera.position);
    next.quaternion.copy(this.camera.quaternion);
    this.camera = next;
    this.controls.object = next;
    (this.tc as unknown as { camera: THREE.Camera }).camera = next;
    this.updateOrtho();
    this.controls.update();
    this.request();
  }

  cameraState(): { position: Vec3; target: Vec3 } {
    const p = this.camera.position;
    const t = this.controls.target;
    return { position: [p.x, p.y, p.z], target: [t.x, t.y, t.z] };
  }

  setCamera(position: Vec3, target: Vec3): void {
    this.camera.position.set(...position);
    this.controls.target.set(...target);
    this.camera.lookAt(this.controls.target);
    if (this.camera === this.ortho) this.updateOrtho();
    this.controls.update();
    this.request();
  }

  setView(v: StdView): void {
    const box = this.box;
    const c = box.isEmpty() ? new THREE.Vector3() : box.getCenter(new THREE.Vector3());
    const r = box.isEmpty() ? 100 : Math.max(box.getSize(new THREE.Vector3()).length() / 2, 5);
    const d = (r / Math.sin((this.persp.fov * Math.PI) / 360)) * 1.1;
    const dirs: Record<StdView, [number, number, number]> = { front: [0, -1, 0], back: [0, 1, 0], right: [1, 0, 0], left: [-1, 0, 0], top: [0, -0.0001, 1], bottom: [0, -0.0001, -1], iso: [0.6, -0.9, 0.7] };
    const dir = new THREE.Vector3(...dirs[v]).normalize();
    this.setCamera([c.x + dir.x * d, c.y + dir.y * d, c.z + dir.z * d], [c.x, c.y, c.z]);
  }

  fit(): void {
    this.setView("iso");
  }

  /** Model point → CSS pixels in the viewport. */
  project(v: Vec3): { x: number; y: number; visible: boolean } {
    const p = new THREE.Vector3(...v).project(this.camera);
    return { x: ((p.x + 1) / 2) * this.host.clientWidth, y: ((1 - p.y) / 2) * this.host.clientHeight, visible: p.z > -1 && p.z < 1 };
  }

  // ---------------------------------------------------------------- geometry and items

  hasGeometry(key: string): boolean {
    return this.geos.has(key);
  }

  setGeometry(key: string, positions: Float32Array, lod: Float32Array | null): void {
    const make = (p: Float32Array) => {
      const g = new THREE.BufferGeometry();
      g.setAttribute("position", new THREE.BufferAttribute(p, 3));
      g.computeVertexNormals();
      g.computeBoundingBox();
      g.computeBoundingSphere();
      return g;
    };
    const old = this.geos.get(key);
    this.geos.set(key, { full: make(positions), lod: lod && lod.length ? make(lod) : null, tris: positions.length / 9 });
    if (old) {
      old.full.dispose();
      old.lod?.dispose();
    }
    if (this.items.some((i) => i.key === key)) this.rebuild();
  }

  private geo(key: string): GeoEntry {
    let g = this.geos.get(key);
    if (!g) {
      g = this.geos.get(PLACEHOLDER);
      if (!g) {
        const b = new THREE.BoxGeometry(10, 10, 10).toNonIndexed();
        b.translate(0, 0, 5);
        b.computeBoundingBox();
        b.computeBoundingSphere();
        g = { full: b, lod: null, tris: 12 };
        this.geos.set(PLACEHOLDER, g);
      }
    }
    return g;
  }

  /** Local bounds of a key's mesh (null until it has rendered). */
  geometryBounds(key: string): { min: Vec3; max: Vec3 } | null {
    const b = this.geos.get(key)?.full.boundingBox;
    return b ? { min: [b.min.x, b.min.y, b.min.z], max: [b.max.x, b.max.y, b.max.z] } : null;
  }

  private material(color: string, selected: boolean, ghost: boolean, vertexColors = false): THREE.Material {
    const k = `${color}|${selected}|${ghost}|${vertexColors}`;
    let m = this.materials.get(k);
    if (!m) {
      const sm = new THREE.MeshStandardMaterial({
        color: vertexColors ? 0xffffff : new THREE.Color(color),
        vertexColors,
        metalness: 0.05,
        roughness: 0.6,
        flatShading: true,
        transparent: ghost,
        opacity: ghost ? 0.3 : 1,
        depthWrite: !ghost,
        emissive: selected ? new THREE.Color(0x1d4ed8) : new THREE.Color(0x000000),
        emissiveIntensity: selected ? 0.55 : 0,
        side: ghost ? THREE.DoubleSide : THREE.FrontSide,
      });
      m = sm;
      this.materials.set(k, m);
    }
    return m;
  }

  private clearParts(): void {
    for (const c of [...this.parts.children]) {
      this.parts.remove(c);
      const m = c as THREE.Mesh;
      // Geometries are shared from the cache except merged ones.
      if (m.userData.ownsGeometry) m.geometry.dispose();
      if (m instanceof THREE.InstancedMesh) m.dispose();
    }
    this.refs.clear();
  }

  /** Replace the scene contents (call when objects, colours, selection or geometry change). */
  setItems(items: SceneItem[]): void {
    this.items = items;
    this.rebuild();
  }

  private rebuild(): void {
    this.clearParts();
    const shadows = this.renderer.shadowMap.enabled;
    const visible = this.items.filter((i) => i.visible);
    const ghosts = visible.filter((i) => i.ghost);
    const solid = visible.filter((i) => !i.ghost);
    const keyOf = (i: SceneItem) => (this.geos.has(i.key) ? i.key : PLACEHOLDER);
    const plan = planBatches(
      solid.map((i) => ({ id: i.id, key: keyOf(i), static: !i.dynamic && !i.selected && this.geo(keyOf(i)).tris <= MERGE_MAX_TRIS })),
      2,
    );
    const byId = new Map(solid.map((i) => [i.id, i] as const));
    // Instanced: one draw call per repeated mesh.
    for (const grp of plan.instanced) {
      const g = this.geo(grp.key);
      const inst = new THREE.InstancedMesh(this.lodOn && g.lod ? g.lod : g.full, this.material("#ffffff", false, false), grp.ids.length);
      inst.userData = { key: grp.key, ids: grp.ids };
      grp.ids.forEach((id, k) => {
        const it = byId.get(id)!;
        this.tmpM.fromArray(it.matrix);
        inst.setMatrixAt(k, this.tmpM);
        const c = new THREE.Color(it.color);
        if (it.selected) c.lerp(new THREE.Color(0x3b82f6), 0.55);
        inst.setColorAt(k, c);
        this.refs.set(id, { kind: "inst", mesh: inst, index: k });
      });
      inst.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
      inst.computeBoundingSphere();
      inst.castShadow = inst.receiveShadow = shadows;
      this.parts.add(inst);
    }
    // Merged: small static parts baked into one geometry with vertex colours.
    const mergeIds = plan.merged.length >= 4 ? plan.merged : [];
    const singles = [...plan.single, ...(mergeIds.length ? [] : plan.merged)];
    if (mergeIds.length) {
      const pieces: THREE.BufferGeometry[] = [];
      const ranges: { start: number; id: string }[] = [];
      let tri = 0;
      for (const id of mergeIds) {
        const it = byId.get(id)!;
        const src = this.geo(keyOf(it)).full;
        const g = new THREE.BufferGeometry();
        g.setAttribute("position", (src.getAttribute("position") as THREE.BufferAttribute).clone());
        g.applyMatrix4(this.tmpM.fromArray(it.matrix));
        g.computeVertexNormals();
        const n = g.getAttribute("position").count;
        const col = new Float32Array(n * 3);
        const c = new THREE.Color(it.color);
        for (let v = 0; v < n; v++) col.set([c.r, c.g, c.b], v * 3);
        g.setAttribute("color", new THREE.BufferAttribute(col, 3));
        pieces.push(g);
        ranges.push({ start: tri, id });
        tri += n / 3;
        this.refs.set(id, { kind: "merged" });
      }
      const merged = mergeGeometries(pieces, false);
      pieces.forEach((p) => p.dispose());
      if (merged) {
        merged.computeBoundingSphere();
        const mesh = new THREE.Mesh(merged, this.material("#ffffff", false, false, true));
        mesh.userData = { ranges, ownsGeometry: true, merged: true };
        mesh.castShadow = mesh.receiveShadow = shadows;
        this.parts.add(mesh);
      }
    }
    // Singles: moving, selected or large parts.
    for (const id of singles) this.addSingle(byId.get(id)!, false, keyOf(byId.get(id)!), shadows);
    for (const it of ghosts) this.addSingle(it, true, keyOf(it), false);
    this.updateBounds();
    this.request();
  }

  private addSingle(it: SceneItem, ghost: boolean, key: string, shadows: boolean): void {
    const g = this.geo(key);
    const mesh = new THREE.Mesh(this.lodOn && g.lod ? g.lod : g.full, this.material(ghost ? "#ef4444" : it.color, !!it.selected, ghost));
    mesh.matrixAutoUpdate = false;
    mesh.matrix.fromArray(it.matrix);
    mesh.userData = { id: it.id, key };
    mesh.castShadow = mesh.receiveShadow = shadows;
    if (ghost) mesh.renderOrder = 2;
    this.parts.add(mesh);
    this.refs.set(it.id, { kind: "single", mesh });
  }

  /** Fast path: new world matrices for moving objects (no rebuild). Merged objects are static by construction. */
  updateMatrices(m: Map<string, Mat4>): void {
    const touched = new Set<THREE.InstancedMesh>();
    for (const [id, mat] of m) {
      const r = this.refs.get(id);
      if (!r || r.kind === "merged") continue;
      if (r.kind === "single") {
        r.mesh.matrix.fromArray(mat);
        r.mesh.matrixWorldNeedsUpdate = true;
      } else {
        this.tmpM.fromArray(mat);
        r.mesh.setMatrixAt(r.index, this.tmpM);
        touched.add(r.mesh);
      }
      const it = this.items.find((x) => x.id === id);
      if (it) it.matrix = mat;
    }
    for (const t of touched) {
      t.instanceMatrix.needsUpdate = true;
      t.computeBoundingSphere();
    }
    this.request();
  }

  /** Show or hide objects without a rebuild where possible (timeline visibility). */
  setVisible(id: string, on: boolean): void {
    const r = this.refs.get(id);
    if (r?.kind === "single") {
      r.mesh.visible = on;
      this.request();
    }
  }

  private updateBounds(): void {
    const b = new THREE.Box3();
    const tmp = new THREE.Box3();
    for (const it of this.items) {
      if (!it.visible) continue;
      const g = this.geo(this.geos.has(it.key) ? it.key : PLACEHOLDER).full;
      if (!g.boundingBox) continue;
      tmp.copy(g.boundingBox).applyMatrix4(this.tmpM.fromArray(it.matrix));
      b.union(tmp);
    }
    this.bounds = b;
  }

  get box(): THREE.Box3 {
    return this.bounds;
  }

  // ---------------------------------------------------------------- picking

  private ndc(clientX: number, clientY: number): THREE.Vector2 {
    const r = this.renderer.domElement.getBoundingClientRect();
    return new THREE.Vector2(((clientX - r.left) / r.width) * 2 - 1, -((clientY - r.top) / r.height) * 2 + 1);
  }

  /** The object (and face) under a screen point. */
  pickAt(clientX: number, clientY: number): Pick | null {
    this.raycaster.setFromCamera(this.ndc(clientX, clientY), this.camera);
    const planes = this.renderer.clippingPlanes;
    const hits = this.raycaster.intersectObjects(this.parts.children, false);
    for (const h of hits) {
      if (planes.length && planes.some((p) => p.distanceToPoint(h.point) < 0)) continue;
      const o = h.object as THREE.Mesh;
      let id: string | undefined;
      const wm = o.matrixWorld.clone();
      if (o instanceof THREE.InstancedMesh && h.instanceId !== undefined) {
        id = (o.userData.ids as string[])[h.instanceId];
        o.getMatrixAt(h.instanceId, this.tmpM);
        wm.multiply(this.tmpM);
      } else if (o.userData.merged && h.faceIndex !== undefined && h.faceIndex !== null) {
        const ranges = o.userData.ranges as { start: number; id: string }[];
        let lo = 0;
        let hi = ranges.length - 1;
        while (lo < hi) {
          const mid = (lo + hi + 1) >> 1;
          if (ranges[mid].start <= h.faceIndex) lo = mid;
          else hi = mid - 1;
        }
        id = ranges[lo]?.id;
      } else id = o.userData.id;
      if (!id || o.material instanceof THREE.Material && (o.material as THREE.MeshStandardMaterial).transparent) continue;
      const n = h.face ? h.face.normal.clone().transformDirection(wm) : new THREE.Vector3(0, 0, 1);
      return { id, point: [h.point.x, h.point.y, h.point.z], normal: [n.x, n.y, n.z] };
    }
    return null;
  }

  /** Where a screen ray meets the ground plane (z = 0). */
  groundAt(clientX: number, clientY: number): Vec3 | null {
    this.raycaster.setFromCamera(this.ndc(clientX, clientY), this.camera);
    const p = new THREE.Vector3();
    return this.raycaster.ray.intersectPlane(new THREE.Plane(new THREE.Vector3(0, 0, 1), 0), p) ? [p.x, p.y, p.z] : null;
  }

  private onPointerUp(e: PointerEvent): void {
    const d = this.down;
    this.down = null;
    if (!d || Math.hypot(e.clientX - d.x, e.clientY - d.y) > 4 || this.tc.dragging) return;
    const pick = this.pickAt(e.clientX, e.clientY);
    if (this.measuring) {
      if (pick) this.addMeasurePoint(new THREE.Vector3(...pick.point));
      return;
    }
    this.onClick?.(pick, e);
  }

  // ---------------------------------------------------------------- gizmo

  /** Attach the gizmo at `at` (null hides it). */
  setGizmo(mode: Gizmo, at: Vec3 | null): void {
    if (!mode || !at) {
      this.tc.detach();
    } else {
      this.pivot.position.set(...at);
      this.pivot.rotation.set(0, 0, 0);
      this.pivot.scale.set(1, 1, 1);
      this.tc.setMode(mode);
      this.tc.attach(this.pivot);
    }
    this.request();
  }

  setSnap(grid: number | null, angleDeg: number | null): void {
    this.tc.setTranslationSnap(grid && grid > 0 ? grid : null);
    this.tc.setRotationSnap(angleDeg && angleDeg > 0 ? (angleDeg * Math.PI) / 180 : null);
    this.tc.setScaleSnap(grid && grid > 0 ? 0.05 : null);
  }

  get dragging(): boolean {
    return this.tc.dragging;
  }

  private dragDelta(): Mat4 {
    this.pivot.updateMatrixWorld(true);
    const inv = this.dragStart.clone().invert();
    return this.pivot.matrixWorld.clone().multiply(inv).toArray();
  }

  // ---------------------------------------------------------------- tools

  setGridSize(step: number): void {
    const div = Math.max(4, Math.min(400, Math.round(400 / Math.max(step * 10, 1))));
    this.scene.remove(this.grid);
    this.grid.dispose();
    this.grid = new THREE.GridHelper(400, div, 0x3a3a44, 0x24242a);
    this.grid.rotateX(Math.PI / 2);
    this.scene.add(this.grid);
    this.request();
  }

  setShadows(on: boolean): void {
    this.renderer.shadowMap.enabled = on;
    this.sun.castShadow = on;
    this.ground.visible = on;
    if (on && !this.bounds.isEmpty()) {
      const s = this.bounds.getSize(new THREE.Vector3()).length();
      const c = this.bounds.getCenter(new THREE.Vector3());
      const cam = this.sun.shadow.camera as THREE.OrthographicCamera;
      cam.left = cam.bottom = -s;
      cam.right = cam.top = s;
      cam.far = s * 6;
      cam.updateProjectionMatrix();
      this.sun.position.set(c.x + s, c.y - s * 0.7, c.z + s * 2);
      this.sun.target.position.copy(c);
    }
    this.rebuild();
  }

  /** Cut away everything above `value` along `axis` (null removes the cut). */
  setClip(axis: "x" | "y" | "z" | null, value = 0): void {
    if (axis) {
      const n = { x: new THREE.Vector3(-1, 0, 0), y: new THREE.Vector3(0, -1, 0), z: new THREE.Vector3(0, 0, -1) }[axis];
      this.clipPlane.set(n, value);
      this.renderer.clippingPlanes = [this.clipPlane];
    } else this.renderer.clippingPlanes = [];
    this.request();
  }

  clearMeasure(): void {
    this.measurePts = [];
    this.setMarks([]);
    this.onMeasure?.(null);
  }

  addMeasurePoint(p: THREE.Vector3): void {
    if (this.measurePts.length >= 2) this.measurePts = [];
    this.measurePts.push(p);
    this.setMarks(this.measurePts.map((x) => [x.x, x.y, x.z] as Vec3));
    if (this.measurePts.length === 2) {
      const [a, b] = this.measurePts;
      this.onMeasure?.({ a, b, distance: a.distanceTo(b), delta: [b.x - a.x, b.y - a.y, b.z - a.z] });
    }
  }

  /** Measure markers: dots joined by a line. */
  setMarks(pts: Vec3[]): void {
    for (const c of [...this.marks.children]) {
      this.marks.remove(c);
      (c as THREE.Mesh).geometry?.dispose();
    }
    const size = this.bounds.isEmpty() ? 0.6 : Math.max(this.bounds.getSize(new THREE.Vector3()).length() / 150, 0.2);
    const mat = new THREE.MeshBasicMaterial({ color: 0xf43f5e, depthTest: false });
    for (const p of pts) {
      const dot = new THREE.Mesh(new THREE.SphereGeometry(size, 12, 8), mat);
      dot.position.set(...p);
      dot.renderOrder = 10;
      this.marks.add(dot);
    }
    if (pts.length >= 2) {
      const line = new THREE.Line(new THREE.BufferGeometry().setFromPoints(pts.map((p) => new THREE.Vector3(...p))), new THREE.LineBasicMaterial({ color: 0xf43f5e, depthTest: false }));
      line.renderOrder = 10;
      this.marks.add(line);
    }
    this.request();
  }

  /** The current frame as a PNG data URL (exports). */
  snapshot(): string {
    this.renderer.render(this.scene, this.camera);
    return this.renderer.domElement.toDataURL("image/png");
  }

  /** Render one frame now (exports step the timeline themselves). */
  renderNow(): void {
    this.draw(performance.now());
  }

  /**
   * Benchmark for the manual 30 fps check: orbit `frames` steps, timing each
   * render to GPU completion (1-pixel readback). Restores the camera.
   */
  benchmark(frames = 120): { p50: number; p95: number; max: number; fps: number; triangles: number; calls: number } {
    const gl = this.renderer.getContext();
    const px = new Uint8Array(4);
    const target = this.controls.target.clone();
    const start = this.camera.position.clone();
    const offset = start.clone().sub(target);
    const times: number[] = [];
    for (let i = 0; i < frames; i++) {
      const o = offset.clone().applyAxisAngle(new THREE.Vector3(0, 0, 1), (i / frames) * Math.PI * 2);
      this.camera.position.copy(target).add(o);
      this.camera.lookAt(target);
      const t0 = performance.now();
      this.renderer.render(this.scene, this.camera);
      gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
      times.push(performance.now() - t0);
    }
    this.camera.position.copy(start);
    this.controls.update();
    this.request();
    times.sort((a, b) => a - b);
    const q = (f: number) => times[Math.min(times.length - 1, Math.floor(f * times.length))];
    return { p50: q(0.5), p95: q(0.95), max: times[times.length - 1], fps: 1000 / q(0.5), triangles: this.renderer.info.render.triangles, calls: this.renderer.info.render.calls };
  }

  dispose(): void {
    cancelAnimationFrame(this.frame);
    this.reasons.clear();
    this.ro.disconnect();
    this.tc.detach();
    this.tc.dispose();
    this.controls.dispose();
    this.clearParts();
    for (const g of this.geos.values()) {
      g.full.dispose();
      g.lod?.dispose();
    }
    for (const m of this.materials.values()) m.dispose();
    this.renderer.dispose();
    this.renderer.domElement.remove();
  }
}
