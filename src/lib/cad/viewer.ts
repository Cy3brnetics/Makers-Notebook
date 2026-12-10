// Three.js viewport for meshes and G-code toolpaths. Z is up (OpenSCAD and
// printers). Rendering is on demand: frames are drawn only when the camera,
// the scene or the size changes, so an idle viewport costs nothing.
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { caliperPoint } from "./caliper";
import { FrameMeter } from "../design/perf";

export interface Bed {
  x: number;
  y: number;
  z: number;
  origin_center: boolean;
}

export interface Measurement {
  a: THREE.Vector3;
  b: THREE.Vector3;
  distance: number;
  delta: [number, number, number];
}

export type ClipAxis = "x" | "y" | "z";

/** Triangle soups (9 floats per triangle) for a two-version comparison. */
export interface DiffMeshes {
  old: Float32Array;
  new: Float32Array;
  /** Triangles only in the old / only in the new version (the changed regions). */
  removed: Float32Array;
  added: Float32Array;
}

export type DiffMode = "overlay" | "old" | "new";

export class Viewer {
  readonly renderer: THREE.WebGLRenderer;
  private scene = new THREE.Scene();
  private camera: THREE.PerspectiveCamera;
  private controls: OrbitControls;
  private model = new THREE.Group();
  private helpers = new THREE.Group();
  private marks = new THREE.Group();
  private bedGroup = new THREE.Group();
  private raycaster = new THREE.Raycaster();
  private clipPlane = new THREE.Plane(new THREE.Vector3(0, 0, -1), 0);
  private frame = 0;
  private ro: ResizeObserver;
  private measurePoints: THREE.Vector3[] = [];
  private bounds = new THREE.Box3();
  private diffGroup = new THREE.Group();
  private diffParts: { old?: THREE.Mesh; new?: THREE.Mesh; removed?: THREE.Mesh; added?: THREE.Mesh } = {};
  private meter = new FrameMeter(60);
  private orbiting = false;
  measuring = false;
  onMeasure: ((m: Measurement | null) => void) | null = null;
  /** Called after every drawn frame (overlays follow the camera through it). */
  onRender: (() => void) | null = null;

  constructor(private host: HTMLElement) {
    this.renderer = new THREE.WebGLRenderer({ antialias: true, preserveDrawingBuffer: true });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    this.renderer.setClearColor(0x0a0a0c);
    this.renderer.localClippingEnabled = true;
    host.appendChild(this.renderer.domElement);
    this.camera = new THREE.PerspectiveCamera(40, 1, 0.1, 100000);
    this.camera.up.set(0, 0, 1);
    this.camera.position.set(120, -160, 120);
    this.controls = new OrbitControls(this.camera, this.renderer.domElement);
    this.controls.enableDamping = false;
    this.controls.addEventListener("change", () => this.request());
    this.controls.addEventListener("start", () => (this.orbiting = true));
    this.controls.addEventListener("end", () => (this.orbiting = false));
    this.scene.add(new THREE.HemisphereLight(0xffffff, 0x303040, 1.6));
    const sun = new THREE.DirectionalLight(0xffffff, 1.8);
    sun.position.set(1, -1.5, 2);
    this.camera.add(sun); // light follows the camera
    this.scene.add(this.camera, this.model, this.helpers, this.marks, this.bedGroup, this.diffGroup);
    this.renderer.domElement.addEventListener("click", (e) => this.onClick(e));
    this.ro = new ResizeObserver(() => this.resize());
    this.ro.observe(host);
    this.resize();
    // Test and diagnostics hook: the end-to-end suite measures frame times through it.
    (this.renderer.domElement as HTMLCanvasElement & { mnViewer?: Viewer }).mnViewer = this;
  }

  /**
   * Frame-time benchmark for the §2.3 60 fps budget: orbit the camera in
   * `frames` steps and time each render until the GPU has finished
   * (a 1-pixel readback forces completion). Restores the camera afterwards.
   */
  benchmark(frames = 60): { p50: number; p95: number; max: number; triangles: number; width: number; height: number } {
    const gl = this.renderer.getContext();
    const px = new Uint8Array(4);
    const target = this.controls.target.clone();
    const start = this.camera.position.clone();
    const offset = start.clone().sub(target);
    const times: number[] = [];
    this.renderer.render(this.scene, this.camera);
    gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
    for (let i = 0; i < frames; i++) {
      const a = (i / frames) * Math.PI * 2;
      const o = offset.clone().applyAxisAngle(new THREE.Vector3(0, 0, 1), a);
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
    times.sort((x, y) => x - y);
    const q = (f: number) => times[Math.min(times.length - 1, Math.floor(f * times.length))];
    return { p50: q(0.5), p95: q(0.95), max: times[times.length - 1], triangles: this.renderer.info.render.triangles, width: gl.drawingBufferWidth, height: gl.drawingBufferHeight };
  }

  /** WebGL2 is the baseline (roadmap §2.5 R1). */
  static supported(): boolean {
    try {
      return !!document.createElement("canvas").getContext("webgl2");
    } catch {
      return false;
    }
  }

  private resize(): void {
    const w = this.host.clientWidth;
    const h = this.host.clientHeight;
    if (!w || !h) return;
    this.renderer.setSize(w, h, false);
    this.renderer.domElement.style.width = "100%";
    this.renderer.domElement.style.height = "100%";
    this.camera.aspect = w / h;
    this.camera.updateProjectionMatrix();
    this.request();
  }

  request(): void {
    if (this.frame) return;
    this.frame = requestAnimationFrame((t) => {
      this.frame = 0;
      const t0 = performance.now();
      this.renderer.render(this.scene, this.camera);
      this.meter.frame(t, performance.now() - t0);
      this.meter.triangles = this.renderer.info.render.triangles;
      this.meter.calls = this.renderer.info.render.calls;
      this.onRender?.();
    });
  }

  /** Frame meter for the view tools (fps is meaningful while orbiting). */
  stats(): { fps: number; ms: number; triangles: number; calls: number; ratio: number; lod: boolean; live: boolean } {
    return { fps: this.meter.fps, ms: this.meter.ms, triangles: this.meter.triangles, calls: this.meter.calls, ratio: this.renderer.getPixelRatio(), lod: false, live: this.orbiting };
  }

  /** Model point → CSS pixels relative to the viewport; `visible` is false behind the camera. */
  project(x: number, y: number, z: number): { x: number; y: number; visible: boolean } {
    const v = new THREE.Vector3(x, y, z).project(this.camera);
    return { x: ((v.x + 1) / 2) * this.host.clientWidth, y: ((1 - v.y) / 2) * this.host.clientHeight, visible: v.z > -1 && v.z < 1 };
  }

  private clear(g: THREE.Group): void {
    for (const c of [...g.children]) {
      g.remove(c);
      c.traverse((o) => {
        const m = o as THREE.Mesh;
        m.geometry?.dispose();
        const mat = m.material as THREE.Material | THREE.Material[] | undefined;
        if (Array.isArray(mat)) mat.forEach((x) => x.dispose());
        else mat?.dispose();
      });
    }
  }

  setBed(bed: Bed): void {
    this.clear(this.bedGroup);
    const ox = bed.origin_center ? -bed.x / 2 : 0;
    const oy = bed.origin_center ? -bed.y / 2 : 0;
    const plate = new THREE.Mesh(
      new THREE.PlaneGeometry(bed.x, bed.y),
      new THREE.MeshBasicMaterial({ color: 0x15151a, side: THREE.DoubleSide }),
    );
    plate.position.set(ox + bed.x / 2, oy + bed.y / 2, -0.01);
    const step = 10;
    const pts: number[] = [];
    for (let x = 0; x <= bed.x + 1e-6; x += step) pts.push(ox + x, oy, 0, ox + x, oy + bed.y, 0);
    for (let y = 0; y <= bed.y + 1e-6; y += step) pts.push(ox, oy + y, 0, ox + bed.x, oy + y, 0);
    const grid = new THREE.LineSegments(
      new THREE.BufferGeometry().setAttribute("position", new THREE.Float32BufferAttribute(pts, 3)),
      new THREE.LineBasicMaterial({ color: 0x26262c }),
    );
    const vol = new THREE.LineSegments(
      new THREE.EdgesGeometry(new THREE.BoxGeometry(bed.x, bed.y, bed.z)),
      new THREE.LineBasicMaterial({ color: 0x3f3f46, transparent: true, opacity: 0.5 }),
    );
    vol.position.set(ox + bed.x / 2, oy + bed.y / 2, bed.z / 2);
    this.bedGroup.add(plate, grid, vol);
    this.request();
  }

  /** Triangle soup, 9 floats per triangle. */
  setMesh(positions: Float32Array, keepView = false): void {
    this.clear(this.model);
    this.clear(this.diffGroup);
    this.clearMeasure();
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.BufferAttribute(positions, 3));
    g.computeVertexNormals();
    const front = new THREE.MeshStandardMaterial({ color: 0x8fb8c9, metalness: 0.05, roughness: 0.6, flatShading: true, clippingPlanes: [] });
    // Back faces only show through a cut: draw them in a contrasting colour.
    const back = new THREE.MeshBasicMaterial({ color: 0xf59e0b, side: THREE.BackSide, clippingPlanes: [] });
    this.model.add(new THREE.Mesh(g, front), new THREE.Mesh(g, back));
    g.computeBoundingBox();
    this.bounds = g.boundingBox ?? new THREE.Box3();
    if (!keepView) this.fit();
    this.request();
  }

  /**
   * Two versions of a mesh in one scene: old translucent red, new translucent
   * green, with the changed triangles drawn opaque on top. Replaces the
   * normal model; use `setDiffView` to switch between old / new / overlay.
   */
  setDiff(d: DiffMeshes, keepView = false): void {
    this.clear(this.model);
    this.clear(this.diffGroup);
    this.clearMeasure();
    this.diffParts = {};
    const box = new THREE.Box3();
    const make = (pos: Float32Array, color: number, opacity: number, offset: number, order: number): THREE.Mesh | undefined => {
      if (!pos.length) return undefined;
      const g = new THREE.BufferGeometry();
      g.setAttribute("position", new THREE.BufferAttribute(pos, 3));
      g.computeVertexNormals();
      const mat = new THREE.MeshStandardMaterial({
        color,
        transparent: opacity < 1,
        opacity,
        depthWrite: opacity >= 1,
        flatShading: true,
        side: THREE.DoubleSide,
        polygonOffset: offset !== 0,
        polygonOffsetFactor: -offset,
        polygonOffsetUnits: -offset,
      });
      const m = new THREE.Mesh(g, mat);
      m.renderOrder = order;
      this.diffGroup.add(m);
      return m;
    };
    this.diffParts = {
      old: make(d.old, 0xef4444, 0.4, 0, 1),
      new: make(d.new, 0x22c55e, 0.4, 0, 2),
      removed: make(d.removed, 0xff2d2d, 1, 2, 3),
      added: make(d.added, 0x2dff6a, 1, 2, 3),
    };
    for (const m of Object.values(this.diffParts)) {
      if (!m) continue;
      m.geometry.computeBoundingBox();
      if (m.geometry.boundingBox) box.union(m.geometry.boundingBox);
    }
    this.bounds = box;
    if (!keepView) this.fit();
    this.setDiffView("overlay", true);
  }

  /** Which version(s) to show, and whether to highlight the changed triangles. */
  setDiffView(mode: DiffMode, highlight: boolean): void {
    const p = this.diffParts;
    if (p.old) p.old.visible = mode !== "new";
    if (p.new) p.new.visible = mode !== "old";
    if (p.removed) p.removed.visible = highlight && mode !== "new";
    if (p.added) p.added.visible = highlight && mode !== "old";
    // Alone, a version reads better more opaque.
    const solo = mode !== "overlay";
    for (const k of ["old", "new"] as const) {
      const m = p[k]?.material as THREE.MeshStandardMaterial | undefined;
      if (m) {
        m.opacity = solo ? 0.9 : 0.4;
        m.depthWrite = solo;
        m.needsUpdate = true;
      }
    }
    this.request();
  }

  /** G-code: extrusion and travel segments (6 floats each). */
  setToolpath(extrude: Float32Array, travel: Float32Array | null, current: Float32Array | null, samples: Float32Array | null = null, maximum = 0, retractions: Float32Array | null = null): void {
    this.clear(this.model);
    this.clearMeasure();
    const lines = (data: Float32Array, color: number, opacity = 1) => {
      const g = new THREE.BufferGeometry().setAttribute("position", new THREE.BufferAttribute(data, 3));
      return new THREE.LineSegments(g, new THREE.LineBasicMaterial({ color, transparent: opacity < 1, opacity, clippingPlanes: [] }));
    };
    const all = lines(extrude, 0x5b8fa3);
    this.model.add(all);
    if (travel && travel.length) this.model.add(lines(travel, 0x7c3aed, 0.35));
    if (current?.length) {
      const active = lines(current, samples ? 0xffffff : 0xf59e0b);
      if (samples) {
        const colors = new Float32Array(current.length);
        const color = new THREE.Color();
        samples.forEach((value, i) => {
          if (Number.isFinite(value)) color.setHSL((1 - value / (maximum || 1)) * 2 / 3, 0.9, 0.5);
          else color.setHex(0x999999);
          color.toArray(colors, i * 6);
          color.toArray(colors, i * 6 + 3);
        });
        active.geometry.setAttribute("color", new THREE.BufferAttribute(colors, 3));
        active.material.vertexColors = true;
      }
      this.model.add(active);
    }
    if (retractions?.length) {
      const geometry = new THREE.BufferGeometry().setAttribute("position", new THREE.BufferAttribute(retractions, 3));
      const points = new THREE.Points(geometry, new THREE.PointsMaterial({
        color: 0xff55aa, size: 6, sizeAttenuation: false, depthTest: false,
      }));
      points.renderOrder = 1;
      this.model.add(points);
    }
    if (!this.bounds.isEmpty() && this.model.children.length) {
      // keep the camera; bounds are set by fitToBox once per file
    }
    this.request();
  }

  fitToBox(min: [number, number, number], max: [number, number, number]): void {
    this.bounds = new THREE.Box3(new THREE.Vector3(...min), new THREE.Vector3(...max));
    this.fit();
  }

  fit(): void {
    if (this.bounds.isEmpty()) return;
    const c = this.bounds.getCenter(new THREE.Vector3());
    const r = Math.max(this.bounds.getSize(new THREE.Vector3()).length() / 2, 1);
    const d = r / Math.sin((this.camera.fov * Math.PI) / 360);
    const dir = new THREE.Vector3(0.6, -0.9, 0.7).normalize();
    this.camera.position.copy(c).addScaledVector(dir, d * 1.1);
    this.camera.near = Math.max(d / 1000, 0.01);
    this.camera.far = d * 100;
    this.camera.updateProjectionMatrix();
    this.controls.target.copy(c);
    this.controls.update();
    this.request();
  }

  /** Cut away everything above `value` along `axis` (null removes the cut). */
  setClip(axis: ClipAxis | null, value = 0): void {
    const planes: THREE.Plane[] = [];
    if (axis) {
      const n = { x: new THREE.Vector3(-1, 0, 0), y: new THREE.Vector3(0, -1, 0), z: new THREE.Vector3(0, 0, -1) }[axis];
      this.clipPlane.set(n, value);
      planes.push(this.clipPlane);
    }
    this.model.traverse((o) => {
      const m = (o as THREE.Mesh).material as THREE.Material | undefined;
      if (m) {
        m.clippingPlanes = planes;
        m.needsUpdate = true;
      }
    });
    this.request();
  }

  get box(): THREE.Box3 {
    return this.bounds;
  }

  clearMeasure(): void {
    this.measurePoints = [];
    this.clear(this.marks);
    this.onMeasure?.(null);
    this.request();
  }

  private onClick(e: MouseEvent): void {
    if (!this.measuring) return;
    const r = this.renderer.domElement.getBoundingClientRect();
    const ndc = new THREE.Vector2(((e.clientX - r.left) / r.width) * 2 - 1, -((e.clientY - r.top) / r.height) * 2 + 1);
    this.camera.updateWorldMatrix(true, false);
    this.model.updateWorldMatrix(true, true);
    this.raycaster.setFromCamera(ndc, this.camera);
    const meshes = this.model.children.filter((c) => (c as THREE.Mesh).isMesh);
    const planes = (mesh: THREE.Object3D) => ((mesh as THREE.Mesh).material as THREE.Material).clippingPlanes ?? [];
    const hit = this.raycaster.intersectObjects(meshes, false).find(h => planes(h.object).every(p => p.distanceToPoint(h.point) >= 0));
    if (!hit) return;
    this.addMeasurePoint(e.shiftKey ? hit.point.clone() : caliperPoint(hit, this.camera, r.width, r.height, planes(hit.object)));
  }

  /** Also used by tests to measure between known points. */
  addMeasurePoint(p: THREE.Vector3): Measurement | null {
    if (this.measurePoints.length >= 2) this.clearMeasure();
    this.measurePoints.push(p);
    const size = Math.max(this.bounds.getSize(new THREE.Vector3()).length() / 150, 0.2);
    const dot = new THREE.Mesh(new THREE.SphereGeometry(size, 12, 8), new THREE.MeshBasicMaterial({ color: 0xf43f5e, depthTest: false }));
    dot.position.copy(p);
    dot.renderOrder = 10;
    this.marks.add(dot);
    let m: Measurement | null = null;
    if (this.measurePoints.length === 2) {
      const [a, b] = this.measurePoints;
      const line = new THREE.Line(
        new THREE.BufferGeometry().setFromPoints([a, b]),
        new THREE.LineBasicMaterial({ color: 0xf43f5e, depthTest: false }),
      );
      line.renderOrder = 10;
      this.marks.add(line);
      m = { a, b, distance: a.distanceTo(b), delta: [b.x - a.x, b.y - a.y, b.z - a.z] };
      this.onMeasure?.(m);
    }
    this.request();
    return m;
  }

  dispose(): void {
    cancelAnimationFrame(this.frame);
    this.ro.disconnect();
    this.controls.dispose();
    for (const g of [this.model, this.marks, this.bedGroup, this.helpers, this.diffGroup]) this.clear(g);
    this.renderer.dispose();
    this.renderer.domElement.remove();
  }
}

export function decodeF32(b64: string): Float32Array {
  const s = atob(b64);
  const bytes = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) bytes[i] = s.charCodeAt(i);
  return new Float32Array(bytes.buffer);
}

export function encodeBytes(buf: ArrayBuffer | Float32Array): string {
  const bytes = buf instanceof Float32Array ? new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength) : new Uint8Array(buf);
  let s = "";
  const CH = 0x8000;
  for (let i = 0; i < bytes.length; i += CH) s += String.fromCharCode(...bytes.subarray(i, i + CH));
  return btoa(s);
}
