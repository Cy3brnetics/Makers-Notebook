<script lang="ts">
  import { onDestroy, onMount, untrack } from "svelte";
  import { api } from "../../api";
  import { diagnostics, render } from "../../cad/engine";
  import { decodeF32, encodeBytes } from "../../cad/viewer";
  import { app, cadSwitch, closeColumn, errorText, openFile, openSingleton, toast } from "../../state.svelte";
  import CadViewSwitch from "../CadViewSwitch.svelte";
  import ViewTools from "../ViewTools.svelte";
  import DesignOutliner from "./DesignOutliner.svelte";
  import DesignInspector from "./DesignInspector.svelte";
  import DesignTimeline from "./DesignTimeline.svelte";
  import DesignParts from "./DesignParts.svelte";
  import { relFrom, type PartPick } from "../../design/files";
  import { designDir, newDesign, parseDesign, PART_MIME, PRIMITIVES, scadPathFor, serializeDesign, type DesignDoc, type PrimitiveShape, type Source, type Vec3 } from "../../design/doc";
  import { compileScad, isGeneratedScad, partKey } from "../../design/compile";
  import { addObject, ancestors, byId, duplicate, group, History, patchObject, removeObjects, reparent, setTransform, ungroup, worldBounds, worldMatrix } from "../../design/ops";
  import { evaluate, playhead, type Frame } from "../../design/anim";
  import { posedWorld } from "../../design/kin";
  import { MeshCache, soupBounds } from "../../design/meshcache";
  import { DesignViewer, primitivePositions, type Gizmo } from "../../design/scene3d";
  import { animatedIds, buildItems, inRect, needed, pivotOf, toRender } from "../../design/scene";
  import { dropOnFace, snapGrid } from "../../design/snap";
  import { angleAt } from "../../design/measure";
  import { boxCenter, decompose, invert, multiply, type Mat4 } from "../../design/math";
  import { exportPlan, frameName, frameTimes, pickRecorder, recorderEnv } from "../../design/export";

  // The BLADE design workspace (docs/cad-design.md): drag parts in, move them
  // with gizmos, group and arrange them; the .design.json is the source of
  // truth and compiles to the .scad beside it on every save.
  let { column, index }: { column: { id: number; kind: "design"; path: string }; index: number } = $props();

  let host: HTMLDivElement | undefined = $state();
  let viewer = $state<DesignViewer | null>(null);
  let doc = $state.raw<DesignDoc>(newDesign());
  let selection = $state<string[]>([]);
  let hidden = $state.raw(new Set<string>());
  let isolate = $state.raw<Set<string> | null>(null);
  let tool = $state<"select" | "translate" | "rotate" | "scale" | "box">("translate");
  let measureMode = $state<"off" | "angle">("off");
  let anglePts = $state<Vec3[]>([]);
  let angle = $state<number | null>(null);
  let gridSize = $state(1);
  let angleStep = $state(15);
  let snapOn = $state(true);
  let facesOn = $state(true);
  let shadows = $state(false);
  let ortho = $state(false);
  let t = $state(0);
  let playing = $state(false);
  let followCamera = $state(true);
  let exporting = $state(false);
  let jointValues = $state.raw(new Map<string, number>());
  let loadError = $state<string | null>(null);
  let scadConflict = $state(false);
  let rendering = $state(0);
  let failures = $state.raw(new Map<string, string>());
  let ready = $state.raw(new Set<string>());
  let dragging = false;
  let box = $state<{ x0: number; y0: number; x1: number; y1: number } | null>(null);
  let lastSaved = "";
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let lastFrameT = 0;
  let startWorld = new Map<string, Mat4>();
  const history = new History<DesignDoc>();
  let histTick = $state(0);
  const name = $derived(column.path.split("/").pop() ?? column.path);
  const scadPath = $derived(scadPathFor(column.path));
  const animating = $derived(playing || exporting || t > 0 || jointValues.size > 0);
  const exportKind = $derived(viewer ? pickRecorder(recorderEnv(viewer.canvas)).kind.toUpperCase() : "PNG");

  // ------------------------------------------------------------ meshes

  async function renderSource(source: string, key: string): Promise<Float32Array> {
    const dir = designDir(column.path);
    const main = `${dir ? `${dir}/` : ""}.blade-part-${key}.scad`;
    const b = await api.cadBundle(main, source);
    const r = await render({ main: b.main, files: b.files, args: [], backend: "manifold" }, `design:${key}`);
    if (r.exit === "cancelled") throw new Error("cancelled");
    if (!r.ok || !r.stl) {
      const why = diagnostics(r.log).find((d) => d.severity === "error")?.message;
      throw new Error(why ?? (b.unresolved.length ? `missing ${b.unresolved.join(", ")} (install the library from the CAD column)` : "render failed"));
    }
    return decodeF32((await api.cadMesh(encodeBytes(r.stl))).positions);
  }

  const cache = new MeshCache(renderSource);
  /** Mesh keys being rendered now: each is asked for once, however often the scene changes. */
  const inflight = new Set<string>();

  /** Ask for every mesh the scene needs; each renders once per source. */
  function ensureMeshes(): void {
    const v = viewer;
    if (!v) return;
    for (const n of toRender(needed(doc), ready, failures, inflight)) {
      const hit = cache.peek(n.key);
      if (hit) {
        v.setGeometry(n.key, hit.positions, hit.lod);
        ready = new Set([...ready, n.key]);
        continue;
      }
      const o = byId(doc, n.id);
      if (o?.source.kind === "primitive" && !v.hasGeometry(n.key)) v.setGeometry(n.key, primitivePositions(o.source.shape, o.source.params), null);
      inflight.add(n.key);
      rendering++;
      cache
        .get(n.key, n.source)
        .then((e) => {
          if (viewer !== v) return;
          v.setGeometry(n.key, e.positions, e.lod);
          ready = new Set([...ready, n.key]);
          noteBounds(n.key, e.bounds);
          refreshSoon();
        })
        .catch((err: unknown) => {
          const msg = errorText(err);
          if (msg !== "cancelled") failures = new Map([...failures, [n.key, msg]]);
        })
        .finally(() => {
          inflight.delete(n.key);
          rendering--;
        });
    }
  }

  /** Cache each part's mesh bounds in the document (align, explode and the AI ops use them). */
  function noteBounds(key: string, b: { min: Vec3; max: Vec3 }): void {
    let next = doc;
    for (const o of doc.objects) {
      if (o.source.kind === "group" || partKey(o) !== key) continue;
      const same = o.bounds && o.bounds.min.every((x, i) => Math.abs(x - b.min[i]) < 1e-4) && o.bounds.max.every((x, i) => Math.abs(x - b.max[i]) < 1e-4);
      if (!same) next = patchObject(next, o.id, { bounds: { min: [...b.min], max: [...b.max] } });
    }
    if (next !== doc) {
      doc = next;
      scheduleSave();
    }
  }

  // ------------------------------------------------------------ scene

  function frameAt(time: number): Frame | null {
    if (!doc.animation && !jointValues.size && !doc.joints?.length) return null;
    const f = evaluate(doc, time);
    for (const [k, v] of jointValues) f.joints.set(k, v);
    return f;
  }

  /** Many meshes land close together: rebuild the scene at most once per frame. */
  let refreshQueued = false;
  function refreshSoon(): void {
    if (refreshQueued) return;
    refreshQueued = true;
    requestAnimationFrame(() => {
      refreshQueued = false;
      refresh();
    });
  }

  function refresh(): void {
    const v = viewer;
    if (!v) return;
    const frame = animating ? frameAt(t) : null;
    v.setItems(buildItems(doc, { selection, hidden, isolate, ready, dragging, playing: playing || exporting, frame }));
    const giz: Gizmo = tool === "select" || tool === "box" || playing ? null : tool;
    v.setGizmo(giz, giz ? pivotOf(doc, selection) : null);
    ensureMeshes();
  }

  /** Fast path for playback and scrubbing: only matrices (and the camera) change. */
  function applyFrame(time: number): void {
    const v = viewer;
    if (!v) return;
    const frame = frameAt(time);
    const world = posedWorld(doc, frame);
    const moving = animatedIds(doc);
    const m = new Map<string, Mat4>();
    for (const id of moving) {
      const w = world.get(id);
      if (w) m.set(id, w);
    }
    v.updateMatrices(m);
    for (const [id, pose] of frame?.objects ?? []) if (pose.visible !== undefined) v.setVisible(id, pose.visible);
    if (followCamera && frame?.camera) v.setCamera(frame.camera.position, frame.camera.target);
  }

  function commit(next: DesignDoc): void {
    if (next === doc) return;
    history.push(doc);
    histTick++;
    doc = next;
    selection = selection.filter((id) => byId(doc, id));
    scheduleSave();
    refresh();
  }

  function select(ids: string[]): void {
    selection = ids;
    anglePts = [];
    refresh();
  }

  function selectOne(id: string, add: boolean): void {
    if (add) select(selection.includes(id) ? selection.filter((x) => x !== id) : [...selection, id]);
    else select([id]);
  }

  // ------------------------------------------------------------ load / save

  async function load(): Promise<void> {
    try {
      const f = await api.readFile(column.path);
      const text = f.text ?? "";
      doc = text.trim() ? parseDesign(text) : newDesign(name.replace(/\.design\.json$/i, ""));
      lastSaved = text;
      loadError = null;
    } catch (e) {
      const msg = errorText(e);
      if (/not found|no such file|does not exist|os error 2|cannot find/i.test(msg)) {
        doc = newDesign(name.replace(/\.design\.json$/i, ""));
        loadError = null;
      } else loadError = msg;
    }
    gridSize = doc.grid.size || 1;
    angleStep = doc.grid.angle;
    snapOn = doc.grid.snap;
    facesOn = doc.grid.faces;
    selection = selection.filter((id) => byId(doc, id));
    refresh();
  }

  function scheduleSave(): void {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => void save(), 400);
  }

  async function save(): Promise<void> {
    if (loadError) return;
    const text = serializeDesign(doc);
    if (text === lastSaved) return;
    const first = !lastSaved;
    try {
      await api.writeFile(column.path, text, "utf-8", "lf");
      lastSaved = text;
      let existing: string | null = null;
      try {
        existing = (await api.readFile(scadPath)).text ?? "";
      } catch {
        existing = null;
      }
      if (existing !== null && existing.trim() && !isGeneratedScad(existing)) scadConflict = true;
      else {
        scadConflict = false;
        const scad = compileScad(doc);
        if (scad !== existing) await api.writeFile(scadPath, scad, "utf-8", "lf");
        window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: scadPath, from: "design" } }));
      }
      if (first) window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }

  function onFileChanged(e: Event): void {
    const d = (e as CustomEvent<{ path: string; from: string }>).detail;
    if (d?.path !== column.path || d.from === "design") return;
    void api
      .readFile(column.path)
      .then((f) => {
        if ((f.text ?? "") !== lastSaved) {
          history.push(doc);
          void load();
        }
      })
      .catch(() => {});
  }

  // ------------------------------------------------------------ editing

  function setGrid(): void {
    commit({ ...doc, grid: { size: Math.max(0, gridSize), angle: Math.max(0, angleStep), snap: snapOn, faces: facesOn } });
    viewer?.setSnap(snapOn ? gridSize : null, snapOn ? angleStep : null);
    viewer?.setGridSize(gridSize || 1);
  }

  function deleteSel(): void {
    commit(removeObjects(doc, selection));
    select([]);
  }

  function duplicateSel(): void {
    const off = (doc.grid.size || 1) * 10;
    const r = duplicate(doc, selection, [off, off, 0]);
    commit(r.doc);
    select(r.ids);
  }

  function addAt(source: Source, at: Vec3, normal: Vec3, name?: string): void {
    let bounds: { min: Vec3; max: Vec3 } | null = null;
    if (source.kind === "primitive") bounds = soupBounds(primitivePositions(source.shape, source.params));
    const p = snapOn && Math.abs(normal[2] - 1) < 1e-6 ? snapGrid(at, doc.grid.size) : at;
    const tr = dropOnFace(p, facesOn ? normal : [0, 0, 1], bounds);
    const r = addObject(doc, { source, name, transform: { position: tr.position, rotation: tr.rotation, scale: [1, 1, 1] } });
    commit(r.doc);
    select([r.id]);
  }

  const PRIM_DEFAULTS: Record<PrimitiveShape, Record<string, number | boolean | number[]>> = {
    cube: { size: [20, 20, 20], center: false },
    sphere: { r: 10 },
    cylinder: { h: 20, r: 8, center: false },
    cone: { h: 20, r1: 10, r2: 0, center: false },
    torus: { R: 12, r: 3 },
  };

  function primSource(shape: PrimitiveShape): Source {
    return { kind: "primitive", shape, params: { ...PRIM_DEFAULTS[shape] } };
  }

  /** A parts-browser pick (or a drop) as a design source; file paths become relative to the design's folder. */
  function sourceOf(p: PartPick): Source | null {
    if (p.kind === "primitive") return PRIMITIVES.includes(p.shape) ? primSource(p.shape) : null;
    if (p.kind === "library") return p.call ? { kind: "library", lib: p.lib, name: p.name ?? p.call.split("(")[0], includes: p.includes ?? [], call: p.call } : null;
    if (p.kind === "file") return { kind: "file", path: relFrom(designDir(column.path), p.path) };
    return null;
  }

  function addPick(p: PartPick): void {
    const src = sourceOf(p);
    if (src) addAt(src, [0, 0, 0], [0, 0, 1], p.kind === "file" ? p.path.split("/").pop()?.replace(/\.[^.]+$/, "") : undefined);
  }

  function onDrop(e: DragEvent): void {
    e.preventDefault();
    const raw = e.dataTransfer?.getData(PART_MIME);
    if (!raw || !viewer) return;
    let src: Source | null;
    let label: string | undefined;
    try {
      const p = JSON.parse(raw) as PartPick;
      src = sourceOf(p);
      if (p.kind === "file") label = p.path.split("/").pop()?.replace(/\.[^.]+$/, "");
    } catch {
      return;
    }
    if (!src) return;
    const pick = facesOn ? viewer.pickAt(e.clientX, e.clientY) : null;
    if (pick) addAt(src, pick.point, pick.normal, label);
    else addAt(src, viewer.groundAt(e.clientX, e.clientY) ?? [0, 0, 0], [0, 0, 1], label);
  }

  // Gizmo drags: matrices only while dragging; one document change on release.
  function onDragStart(): void {
    dragging = true;
    const world = posedWorld(doc, null);
    startWorld = new Map();
    for (const id of selection) for (const x of [id, ...doc.objects.filter((o) => ancestors(doc, o.id).includes(id)).map((o) => o.id)]) startWorld.set(x, world.get(x)!);
    refresh();
    viewer?.setGizmo(tool === "select" || tool === "box" ? null : tool, pivotOf(doc, selection));
  }

  function onDrag(delta: Mat4): void {
    const m = new Map<string, Mat4>();
    for (const [id, w] of startWorld) m.set(id, multiply(delta, w));
    viewer?.updateMatrices(m);
  }

  function onDragEnd(delta: Mat4): void {
    dragging = false;
    const r = (x: number) => Math.round(x * 1e4) / 1e4;
    let next = doc;
    for (const id of selection) {
      if (selection.some((s) => s !== id && ancestors(doc, id).includes(s))) continue;
      const o = byId(doc, id);
      const w = startWorld.get(id);
      if (!o || !w) continue;
      const pw = o.parent ? worldMatrix(doc, o.parent) : [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
      const d = decompose(multiply(invert(pw), multiply(delta, w)));
      next = setTransform(next, id, { position: d.position.map(r) as Vec3, rotation: d.rotation.map(r) as Vec3, scale: d.scale.map(r) as Vec3 });
    }
    if (next !== doc) commit(next);
    else refresh();
  }

  function onClick(pick: { id: string; point: Vec3; normal: Vec3 } | null, e: PointerEvent): void {
    if (measureMode === "angle") {
      if (!pick) return;
      anglePts = anglePts.length >= 3 ? [pick.point] : [...anglePts, pick.point];
      angle = anglePts.length === 3 ? angleAt(anglePts[0], anglePts[1], anglePts[2]) : null;
      viewer?.setMarks(anglePts);
      return;
    }
    if (tool === "box") return;
    if (!pick) {
      if (!e.shiftKey) select([]);
      return;
    }
    selectOne(pick.id, e.shiftKey || e.ctrlKey);
  }

  // Box select: drag a rectangle; objects whose centre lands inside are selected (whole groups).
  function boxDown(e: PointerEvent): void {
    const r = host!.getBoundingClientRect();
    box = { x0: e.clientX - r.left, y0: e.clientY - r.top, x1: e.clientX - r.left, y1: e.clientY - r.top };
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
  }
  function boxMove(e: PointerEvent): void {
    if (!box) return;
    const r = host!.getBoundingClientRect();
    box = { ...box, x1: e.clientX - r.left, y1: e.clientY - r.top };
  }
  function boxUp(e: PointerEvent): void {
    if (!box || !viewer) return;
    const rect = box;
    box = null;
    const roots = new Set<string>();
    for (const o of doc.objects) {
      if (o.source.kind === "group") continue;
      const p = viewer.project(boxCenter(worldBounds(doc, o.id)));
      if (p.visible && inRect(p, rect)) roots.add([o.id, ...ancestors(doc, o.id)].pop()!);
    }
    select(e.shiftKey ? [...new Set([...selection, ...roots])] : [...roots]);
  }

  function toggleHide(id: string): void {
    const h = new Set(hidden);
    if (h.has(id)) h.delete(id);
    else h.add(id);
    hidden = h;
    refresh();
  }

  function undo(): void {
    const prev = history.undo(doc);
    if (!prev) return;
    histTick++;
    doc = prev;
    selection = selection.filter((id) => byId(doc, id));
    scheduleSave();
    refresh();
  }

  function redo(): void {
    const next = history.redo(doc);
    if (!next) return;
    histTick++;
    doc = next;
    scheduleSave();
    refresh();
  }

  function onKey(e: KeyboardEvent): void {
    const tag = (e.target as HTMLElement).tagName;
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
    const ctrl = e.ctrlKey || e.metaKey;
    const k = e.key.toLowerCase();
    let handled = true;
    if (ctrl && k === "z" && !e.shiftKey) undo();
    else if (ctrl && (k === "y" || (k === "z" && e.shiftKey))) redo();
    else if (ctrl && k === "d") duplicateSel();
    else if (ctrl && k === "g" && !e.shiftKey && selection.length) {
      const r = group(doc, selection);
      commit(r.doc);
      select([r.id]);
    } else if (ctrl && k === "g" && e.shiftKey && selection.length === 1) commit(ungroup(doc, selection[0]));
    else if (!ctrl && (e.key === "Delete" || e.key === "Backspace") && selection.length) deleteSel();
    else if (!ctrl && k === "h" && !e.shiftKey && selection.length) {
      hidden = new Set([...hidden, ...selection]);
      refresh();
    } else if (!ctrl && k === "h" && e.shiftKey) {
      hidden = new Set();
      isolate = null;
      refresh();
    } else if (!ctrl && k === "i") {
      isolate = isolate || !selection.length ? null : new Set(selection);
      refresh();
    } else if (!ctrl && k === "q") tool = "select";
    else if (!ctrl && k === "w") tool = "translate";
    else if (!ctrl && k === "e") tool = "rotate";
    else if (!ctrl && k === "r") tool = "scale";
    else if (!ctrl && k === "b") tool = "box";
    else if (!ctrl && k === "f") viewer?.fit();
    else if (!ctrl && e.key === " ") playing = !playing;
    else if (e.key === "Escape") select([]);
    else handled = false;
    if (handled) {
      e.preventDefault();
      e.stopPropagation();
    }
  }

  // ------------------------------------------------------------ export

  async function exportAnimation(): Promise<void> {
    const v = viewer;
    const a = doc.animation;
    if (!v || !a) return;
    playing = false;
    exporting = true;
    refresh();
    const plan = exportPlan(column.path, new Date().toISOString());
    const pick = pickRecorder(recorderEnv(v.canvas));
    try {
      if (pick.kind === "png") {
        const times = frameTimes(a.duration, a.fps);
        for (let i = 0; i < times.length; i++) {
          applyFrame(times[i]);
          v.renderNow();
          const url = v.canvas.toDataURL("image/png");
          await api.writeBytes(`${plan.dir}/${frameName(i)}`, url.slice(url.indexOf(",") + 1));
        }
        toast(`Wrote ${times.length} frames to ${plan.dir}/ (this engine has no video recorder)`, "ok", 6000);
      } else {
        const canvas = v.canvas as HTMLCanvasElement & { captureStream(fps?: number): MediaStream };
        const rec = new MediaRecorder(canvas.captureStream(a.fps), { mimeType: pick.mime });
        const chunks: Blob[] = [];
        rec.ondataavailable = (ev) => chunks.push(ev.data);
        const stopped = new Promise<void>((res) => (rec.onstop = () => res()));
        rec.start();
        v.setLive("export", true);
        const t0 = performance.now();
        await new Promise<void>((res) => {
          const step = () => {
            const s = (performance.now() - t0) / 1000;
            if (s >= a.duration) return res();
            applyFrame(s);
            requestAnimationFrame(step);
          };
          requestAnimationFrame(step);
        });
        v.setLive("export", false);
        rec.stop();
        await stopped;
        const buf = await new Blob(chunks, { type: pick.mime }).arrayBuffer();
        const out = `${plan.dir}/${plan.base}.${pick.kind}`;
        await api.writeBytes(out, encodeBytes(buf));
        toast(`Wrote ${out}`, "ok", 6000);
      }
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(`Export failed: ${errorText(e)}`, "error", 8000);
    } finally {
      exporting = false;
      refresh();
    }
  }

  /** Save, then show this design's compiled .scad in the Render view of the same column. */
  async function toPart(): Promise<void> {
    clearTimeout(saveTimer);
    if (lastSaved !== serializeDesign(doc) && !loadError) await save();
    if (scadConflict) {
      toast(`${scadPath} was not written by the design, so there is nothing of this design to render`, "error", 8000);
      return;
    }
    cadSwitch(index, "cad", scadPath);
  }

  function bench(): void {
    if (!viewer) return;
    const b = viewer.benchmark(120);
    toast(`Benchmark: ${b.fps.toFixed(0)} fps median (p50 ${b.p50.toFixed(1)} ms, p95 ${b.p95.toFixed(1)} ms) · ${b.triangles.toLocaleString()} triangles · ${b.calls} draw calls`, b.p95 <= 33 ? "ok" : "info", 10000);
  }

  // ------------------------------------------------------------ lifecycle

  // Effects name their own dependencies; refresh() reads (and ensureMeshes writes)
  // much more state, so it runs untracked or every finished mesh would re-run them.
  $effect(() => {
    void tool;
    if (viewer) untrack(refresh);
  });

  $effect(() => {
    const v = viewer;
    if (!v) return;
    const p = playing;
    untrack(() => {
      v.setLive("play", p);
      lastFrameT = 0;
      if (p && t >= (doc.animation?.duration ?? 0) - 1e-6) t = 0;
      refresh();
    });
  });

  // Scrubbing and joint sliders: matrices only.
  $effect(() => {
    const time = t;
    void jointValues;
    if (viewer && !playing && animating) untrack(() => applyFrame(time));
  });

  let wasAnimating = false;
  $effect(() => {
    const a = animating;
    if (a !== wasAnimating) {
      wasAnimating = a;
      if (viewer) untrack(refresh);
    }
  });

  onMount(() => {
    if (!host) return;
    if (!DesignViewer.supported()) {
      loadError = "WebGL2 is not available, so the 3D view cannot start.";
      return;
    }
    const v = new DesignViewer(host);
    v.onClick = onClick;
    v.onDragStart = onDragStart;
    v.onDrag = onDrag;
    v.onDragEnd = onDragEnd;
    v.onBeforeFrame = (time) => {
      if (!playing || !doc.animation) return;
      const dt = lastFrameT ? (time - lastFrameT) / 1000 : 0;
      lastFrameT = time;
      const a = doc.animation;
      const next = playhead(t + dt, a.duration, a.loop);
      if (!a.loop && next >= a.duration) playing = false;
      t = next;
      applyFrame(t);
    };
    viewer = v;
    window.addEventListener("mn:file-changed", onFileChanged);
    void load().then(() => {
      v.setSnap(snapOn ? gridSize : null, snapOn ? angleStep : null);
      v.setGridSize(gridSize || 1);
      v.fit();
    });
  });

  onDestroy(() => {
    clearTimeout(saveTimer);
    if (lastSaved !== serializeDesign(doc) && !loadError) void save();
    window.removeEventListener("mn:file-changed", onFileChanged);
    viewer?.dispose();
  });

  const failed = $derived([...failures.values()]);
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<section class="col design" class:focused={app.columns[app.focused]?.id === column.id} onfocusin={() => (app.focused = index)} onkeydown={onKey} style="--col-w: 1100px">
  <header>
    <span class="name" title={column.path}>{name.replace(/\.design\.json$/i, "")} · CAD</span>
    {#if rendering}<span class="amber small">rendering {rendering} part{rendering === 1 ? "" : "s"}…</span>{/if}
    {#if failed.length}<span class="err small" title={failed.join("\n")}>⚠ {failed.length} part{failed.length === 1 ? "" : "s"} failed</span>{/if}
    <span class="spacer"></span>
    <button class="ghost" disabled={histTick >= 0 && !history.canUndo} onclick={undo} title="Undo (Ctrl+Z)">↶</button>
    <button class="ghost" disabled={histTick >= 0 && !history.canRedo} onclick={redo} title="Redo (Ctrl+Y)">↷</button>
    <button class="ghost" onclick={() => openFile(scadPath)} title="The generated OpenSCAD (read it; edits belong in the design)">.scad</button>
    <button class="ghost" onclick={() => openSingleton("library")} title="The full Library column (previews, install libraries); the parts list on the left has the same parts">Library</button>
    <CadViewSwitch current="assembly" onpart={() => void toPart()} partTitle="Render: the whole assembly through OpenSCAD, with STL/3MF export (same column)" />
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="toolbar">
    {#each [["select", "Select (Q)", "⬚"], ["translate", "Move (W)", "✥"], ["rotate", "Rotate (E)", "⟳"], ["scale", "Scale (R)", "⤡"], ["box", "Box select (B)", "▭"]] as const as [k, title, ic] (k)}
      <button class="ghost tiny" class:on={tool === k} {title} onclick={() => (tool = k)}>{ic} {title.split(" ")[0]}</button>
    {/each}
    <span class="sep"></span>
    <label class="small" title="Snap moves to the grid and turns to the angle step"><input type="checkbox" bind:checked={snapOn} onchange={setGrid} /> snap</label>
    <label class="small">grid <input class="n" type="number" min="0" step="0.5" bind:value={gridSize} onchange={setGrid} /> mm</label>
    <label class="small">angle <input class="n" type="number" min="0" step="5" bind:value={angleStep} onchange={setGrid} />°</label>
    <label class="small" title="Dropped parts stand on the face under the cursor"><input type="checkbox" bind:checked={facesOn} onchange={setGrid} /> faces</label>
    <span class="sep"></span>
    <button class="ghost tiny" class:on={measureMode === "angle"} onclick={() => { measureMode = measureMode === "angle" ? "off" : "angle"; anglePts = []; angle = null; viewer?.setMarks([]); }} title="Click three points: the angle at the middle one">∠ Angle</button>
    {#if angle !== null}<span class="mono small meas">{angle.toFixed(2)}°</span>{:else if measureMode === "angle"}<span class="faint small">{3 - anglePts.length} more point(s)</span>{/if}
    <span class="sep"></span>
    <button class="ghost tiny" class:on={ortho} onclick={() => { ortho = !ortho; viewer?.setProjection(ortho ? "ortho" : "perspective"); }} title="Orthographic / perspective">{ortho ? "Ortho" : "Persp"}</button>
    {#each [["front", "F"], ["top", "T"], ["right", "R"], ["iso", "Iso"]] as const as [v, l] (v)}
      <button class="ghost tiny" onclick={() => viewer?.setView(v)} title="{v} view">{l}</button>
    {/each}
    <label class="small" title="Shadows (costs frame time)"><input type="checkbox" bind:checked={shadows} onchange={() => viewer?.setShadows(shadows)} /> shadows</label>
    <button class="ghost tiny" onclick={bench} title="Render 120 orbit frames to the GPU and report the frame times (the 30 fps check)">⏱ Bench</button>
  </div>
  <ViewTools {viewer} />
  {#if loadError}<div class="notice err">{loadError}</div>{/if}
  {#if scadConflict}<div class="notice warn">{scadPath} exists and was not generated by BLADE design, so it is not overwritten. Rename it to let the design write its .scad.</div>{/if}
  <div class="body">
    <aside class="left">
      <h4>Parts</h4>
      <DesignParts designPath={column.path} onadd={addPick} />
      <h4>Scene <span class="faint small">{doc.objects.length}</span></h4>
      <DesignOutliner
        {doc}
        {selection}
        {hidden}
        onselect={selectOne}
        onrename={(id, n) => commit(patchObject(doc, id, { name: n || undefined }))}
        onreparent={(id, p) => commit(reparent(doc, id, p))}
        ontogglehide={toggleHide}
      />
      <p class="faint small keys">Ctrl+D duplicate · Del delete · Ctrl+G group · H hide · Shift+H show all · I isolate · F fit · Space play</p>
    </aside>
    <div class="view" bind:this={host} ondragover={(e) => e.preventDefault()} ondrop={onDrop} role="application" aria-label="Design viewport">
      {#if tool === "box"}
        <div class="boxlayer" role="presentation" onpointerdown={boxDown} onpointermove={boxMove} onpointerup={boxUp}>
          {#if box}<div class="rect" style:left="{Math.min(box.x0, box.x1)}px" style:top="{Math.min(box.y0, box.y1)}px" style:width="{Math.abs(box.x1 - box.x0)}px" style:height="{Math.abs(box.y1 - box.y0)}px"></div>{/if}
        </div>
      {/if}
    </div>
    <aside class="right">
      <DesignInspector {doc} {selection} onchange={commit} onselect={select} designPath={column.path} />
    </aside>
  </div>
  <DesignTimeline
    {doc}
    {selection}
    bind:t
    bind:playing
    bind:followCamera
    {jointValues}
    camera={() => viewer?.cameraState() ?? { position: [100, -100, 100], target: [0, 0, 0] }}
    onchange={commit}
    onjoint={(id, value) => {
      const m = new Map(jointValues);
      if (value === null) m.delete(id);
      else m.set(id, value);
      jointValues = m;
    }}
    onexport={exportAnimation}
    {exportKind}
    {exporting}
  />
</section>

<style>
  .design {
    outline: none;
  }
  .toolbar {
    display: flex;
    gap: 5px;
    align-items: center;
    flex-wrap: wrap;
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
    font-size: 12px;
  }
  .sep {
    width: 1px;
    height: 16px;
    background: var(--border);
  }
  .n {
    width: 50px;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(170px, 210px) 1fr minmax(210px, 260px);
  }
  .left,
  .right {
    overflow: auto;
    padding: 6px 8px;
    font-size: 12px;
  }
  .left {
    border-right: 1px solid var(--border);
  }
  .right {
    border-left: 1px solid var(--border);
  }
  .view {
    position: relative;
    min-height: 0;
    overflow: hidden;
  }
  .boxlayer {
    position: absolute;
    inset: 0;
    cursor: crosshair;
  }
  .rect {
    position: absolute;
    border: 1px dashed var(--cyan, #22d3ee);
    background: rgba(34, 211, 238, 0.08);
  }
  h4 {
    margin: 8px 0 4px;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--fg-dim, #9ca3af);
  }
  .keys {
    margin-top: 10px;
    line-height: 1.5;
  }
  .tiny {
    min-height: 0;
    padding: 1px 6px;
  }
  .on {
    color: var(--cyan);
  }
  .meas {
    color: #f43f5e;
  }
  .small {
    font-size: 11px;
  }
  .notice {
    padding: 4px 8px;
    font-size: 12px;
  }
  .notice.err,
  .err {
    color: #f87171;
  }
  .notice.warn {
    color: var(--amber, #f59e0b);
  }
  .amber {
    color: var(--amber, #f59e0b);
  }
</style>
