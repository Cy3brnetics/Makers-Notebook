<script lang="ts">
  import { walk, move, type Divider, type Layout } from "../boxlayout";
  import { openBoxStudio } from "../state.svelte";
  import { invoke } from "@tauri-apps/api/core";
  let isBox = $state(false);
  /** Written by a design (`<name>.design.json` beside it): Assembly goes back to it. */
  let generated = $state(false);
  import { onDestroy, onMount } from "svelte";
  import { api, type CadInfo, type CadParam, type MeshReply } from "../api";
  import { diagnostics, projectPath, render, type Diagnostic } from "../cad/engine";
  import { decodeF32, encodeBytes, Viewer } from "../cad/viewer";
  import { app, cadSwitch, errorText, openFile, toast, type Column, closeColumn } from "../state.svelte";
  import CadViewSwitch from "./CadViewSwitch.svelte";
  import ScadCustomizer from "./ScadCustomizer.svelte";
  import { isGeneratedScad } from "../design/compile";
  import { cadRecompilePayload } from "../flow/topics";
  import { addObject } from "../design/ops";
  import { newDesign, serializeDesign } from "../design/doc";
  import { relFrom } from "../design/files";
  import ViewTools from "./ViewTools.svelte";
  import DiffBar from "./DiffBar.svelte";

  // Live OpenSCAD preview: renders on open, whenever a .scad file in the
  // project is saved (autosave makes this live), and when a customizer
  // value changes.
  let { column, index }: { column: Extract<Column, { kind: "cad" }>; index: number } = $props();

  let host: HTMLDivElement | undefined = $state();
  let viewer = $state<Viewer | null>(null);
  let info = $state<CadInfo | null>(null);
  let params = $state<CadParam[]>([]);
  let values = $state<Record<string, unknown>>({});
  let engine = $state<"wasm" | "native">("wasm");
  let rendering = $state(false);
  let reply = $state<MeshReply | null>(null);
  let positions: Float32Array | null = null;
  let diags = $state<Diagnostic[]>([]);
  let unresolved = $state<string[]>([]);
  let lastMs = $state(0);
  let lastEngine = $state("");
  let failed = $state<string | null>(null);
  let showLog = $state(false);
  let log = $state<string[]>([]);
  let rendered = false;
  let diffOpen = $state(false);
  let bar = $state<DiffBar | undefined>();
  $effect(() => {
    if (column.diff) diffOpen = true;
  });
  let timer: ReturnType<typeof setTimeout> | undefined;

  // ---- on-mesh handles for Box studio files: drag a badge to change a dimension.
  type BoxP = { w: number; d: number; h: number; wall: number; layout: Layout; divider_t: number; view: string } & Record<string, unknown>;
  let box = $state<BoxP | null>(null);
  let frameTick = $state(0);
  type Dimension = "w" | "d" | "h" | "wall";
  type Target = { dimension: Dimension; min: number; step: number } | { divider: Divider; layout: Layout };
  interface Badge {
    key: string; label: string; point: readonly number[]; axis: readonly number[];
    target: Target; value: number; decimals: number;
  }
  let dragging = $state<{ pointer: number; badge: Badge; x0: number; y0: number; dir: [number, number]; changed: boolean } | null>(null);
  const HANDLES = [
    // One badge per face, so they rarely overlap: right face, back face, front top edge, left wall top.
    { key: "w", label: "Width", at: (b: BoxP) => [b.w, b.d / 2, b.h / 2], axis: [1, 0, 0], min: 10, step: 0.5 },
    { key: "d", label: "Depth", at: (b: BoxP) => [b.w / 2, b.d, b.h / 2], axis: [0, 1, 0], min: 10, step: 0.5 },
    { key: "h", label: "Height", at: (b: BoxP) => [b.w / 2, 0, b.h], axis: [0, 0, 1], min: 5, step: 0.5 },
    { key: "wall", label: "Wall", at: (b: BoxP) => [b.wall / 2, b.d / 2, b.h], axis: [1, 0, 0], min: 0.4, step: 0.1 },
  ] as const;
  const badges = $derived.by(() => {
    void frameTick;
    if (!box || !viewer || diffOpen) return [];
    const b = box;
    const handles: Badge[] = HANDLES.map(h => ({
      key: h.key, label: h.label, point: h.at(b), axis: h.axis,
      target: { dimension: h.key, min: h.min, step: h.step }, value: b[h.key], decimals: h.key === "wall" ? 1 : 0,
    }));
    if (b.view !== "closed" || b.lid === "none") {
      const { divs } = walk(b.layout, b.wall, b.wall, b.w - 2 * b.wall, b.d - 2 * b.wall, b.divider_t);
      for (const d of divs) {
        if (d.span <= 0) continue;
        handles.push({
          key: "divider-" + d.path.join("-"), label: d.axis === "x" ? "Column" : "Cross-divider",
          point: [d.x + d.w / 2, d.y + d.h / 2, b.h - 0.5], axis: d.axis === "x" ? [1, 0, 0] : [0, 1, 0],
          target: { divider: d, layout: b.layout }, value: d.fraction * d.span, decimals: 1,
        });
      }
    }
    const out = handles.map(h => {
      const [x, y, z] = h.point;
      return { ...h, ...viewer!.project(x, y, z) };
    });
    // Keep badges inside the viewport, then nudge any that overlap (about 120 x 22 px each) downwards.
    const [vw, vh] = [host?.clientWidth ?? 0, host?.clientHeight ?? 0];
    for (const o of out) {
      o.x = Math.min(Math.max(o.x, 64), vw - 64);
      o.y = Math.min(Math.max(o.y, 14), vh - 14);
    }
    for (let i = 1; i < out.length; i++) {
      for (let j = 0; j < i; j++) {
        if (Math.abs(out[i].x - out[j].x) < 120 && Math.abs(out[i].y - out[j].y) < 22) out[i].y = out[j].y + 24;
      }
    }
    return out;
  });

  function startHandle(e: PointerEvent, h: Badge): void {
    if (!box || !viewer || dragging || e.button !== 0) return;
    const [x, y, z] = h.point;
    const a = viewer.project(x, y, z);
    const b = viewer.project(x + h.axis[0] * 10, y + h.axis[1] * 10, z + h.axis[2] * 10);
    // Screen pixels per millimetre along the handle's axis.
    dragging = { pointer: e.pointerId, badge: h, changed: false, x0: e.clientX, y0: e.clientY, dir: [(b.x - a.x) / 10, (b.y - a.y) / 10] };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    e.preventDefault();
    e.stopPropagation();
  }

  function moveHandle(e: PointerEvent): void {
    if (!dragging || !box || dragging.pointer !== e.pointerId) return;
    const [dx, dy] = [e.clientX - dragging.x0, e.clientY - dragging.y0];
    const [ux, uy] = dragging.dir;
    const len2 = ux * ux + uy * uy;
    if (len2 < 0.0001) return;
    const mm = (dx * ux + dy * uy) / len2;
    const { target, value } = dragging.badge;
    if ("divider" in target) {
      const d = target.divider;
      const next = move(target.layout, d.path, d.fraction + mm / d.span);
      box.layout = next;
      dragging.changed = next !== target.layout;
    } else {
      box[target.dimension] = Math.max(target.min, Math.round((value + mm) / target.step) * target.step);
      dragging.changed = box[target.dimension] !== value;
    }
  }

  async function endHandle(e: PointerEvent): Promise<void> {
    if (!dragging || !box || dragging.pointer !== e.pointerId) return;
    const changed = dragging.changed;
    dragging = null;
    if (!changed) return;
    if (e.type === "pointercancel") {
      await loadBox();
      return;
    }
    try {
      await invoke("box_save", { path: column.path, params: $state.snapshot(box), title: null });
      window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: column.path, from: "cad-handles" } }));
    } catch (e) {
      toast(errorText(e), "error", 8000);
      await loadBox();
    }
  }

  async function loadBox(): Promise<void> {
    box = isBox ? ((await invoke<BoxP | null>("box_load", { path: column.path }).catch(() => null)) ?? null) : null;
  }

  const name = $derived(column.path.split("/").pop() ?? column.path);
  const base = $derived(column.path.replace(/\.scad$/i, ""));
  const storeKey = $derived(`mn.cad.params:${app.project?.root ?? ""}:${column.path}`);
  const groups = $derived([...new Set(params.map((p) => p.group))]);

  function loadValues(): void {
    try {
      values = JSON.parse(localStorage.getItem(storeKey) ?? "{}") ?? {};
    } catch {
      values = {};
    }
  }

  function setValue(n: string, v: unknown): void {
    values[n] = v;
    localStorage.setItem(storeKey, JSON.stringify($state.snapshot(values)));
    clearTimeout(timer);
    timer = setTimeout(run, 250);
  }

  function resetValues(): void {
    values = {};
    localStorage.removeItem(storeKey);
    void run();
  }

  const current = (p: CadParam): unknown => (p.name in values ? values[p.name] : p.default);

  async function run(): Promise<void> {
    if (!viewer) return;
    rendering = true;
    failed = null;
    let finished = false;
    let triangles = 0;
    try {
      const file = await api.readFile(column.path);
      const text = file.text ?? "";
      isBox = text.includes("mn_box studio parameters");
      generated = isGeneratedScad(text);
      if (!dragging) void loadBox();
      params = await api.cadParams(text);
      const defines = await api.cadDefines(text, $state.snapshot(values) as Record<string, unknown>);
      let stl: string | null = null;
      if (engine === "wasm") {
        const b = await api.cadBundle(column.path, null);
        unresolved = b.unresolved;
        const r = await render({ main: b.main, files: b.files, args: defines, backend: "manifold" }, `cad:${column.id}`);
        if (r.exit === "cancelled") return;
        log = r.log;
        lastMs = r.ms;
        lastEngine = "OpenSCAD 2025 WASM · Manifold";
        diags = diagnostics(r.log);
        if (r.ok && r.stl) stl = encodeBytes(r.stl);
        else failed = diags.find((d) => d.severity === "error")?.message ?? "render failed (see log)";
      } else {
        const r = await api.cadRenderNative(column.path, defines);
        log = r.log.split("\n");
        lastMs = r.ms;
        lastEngine = info?.native?.version ?? "native openscad";
        diags = diagnostics(log);
        unresolved = [];
        if (r.ok && r.stl) stl = r.stl;
        else failed = diags.find((d) => d.severity === "error")?.message ?? "render failed (see log)";
      }
      finished = true;
      if (stl) {
        reply = await api.cadMesh(stl);
        triangles = reply.stats.triangles;
        positions = decodeF32(reply.positions);
        if (!reply.stats.triangles) failed = "the model is empty (nothing to render at the top level)";
        viewer.setMesh(positions, rendered);
        rendered = true;
        if (diffOpen) void bar?.run(true);
      }
    } catch (e) {
      failed = errorText(e);
    } finally {
      rendering = false;
      // Flows (`on_cad_recompile`): a render ran to the end, ok or not.
      if (finished) void api.emitUiEvent("on_cad_recompile", cadRecompilePayload(column.path, !failed, lastMs, engine, triangles, failed));
    }
  }

  async function renderWasm(revision?: string | null): Promise<Float32Array> {
    const b = await api.cadBundle(column.path, null, revision !== undefined, revision);
    const main = b.files.find((file) => file.path === b.main);
    if (!main) throw `${name} is missing from the render bundle`;
    const text = new TextDecoder().decode(Uint8Array.from(atob(main.data), (c) => c.charCodeAt(0)));
    const defines = await api.cadDefines(text, $state.snapshot(values) as Record<string, unknown>);
    const r = await render({ main: b.main, files: b.files, args: defines, backend: "manifold" }, `cad-diff:${column.id}`);
    if (r.exit === "cancelled") throw "superseded by a newer render";
    if (!r.ok || !r.stl) throw diagnostics(r.log).find((d) => d.severity === "error")?.message ?? "render failed";
    return decodeF32((await api.cadMesh(encodeBytes(r.stl))).positions);
  }

  /** Old revision's source and the current model, both rendered with the built-in engine. */
  async function scadPair(rev: string | null): Promise<{ old: Float32Array; new: Float32Array }> {
    const old = await renderWasm(rev);
    const cur = engine === "wasm" && positions ? positions : await renderWasm();
    return { old, new: cur };
  }

  async function exportAs(ext: "stl" | "3mf"): Promise<void> {
    if (!positions) return;
    const out = `${base}.${ext}`;
    try {
      const meta: [string, string][] = [
        ["Title", name.replace(/\.scad$/i, "")],
        ["Application", "Maker's Notebook"],
        ["Source", column.path],
        ...params.map((p): [string, string] => [`param:${p.name}`, JSON.stringify(current(p))]),
      ];
      const bytes = await api.cadExport(out, encodeBytes(positions), meta);
      toast(`Wrote ${out} (${(bytes / 1024).toFixed(0)} KiB)`, "ok");
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  let bundlePath = $state("openscad-libraries.tar.zst");
  async function libAction(f: () => Promise<string>): Promise<void> {
    try {
      toast(await f(), "ok", 5000);
      info = await api.cadInfo();
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }

  async function installLib(id: string): Promise<void> {
    try {
      toast("Cloning library…", "info", 2000);
      await api.cadLibraryInstall(id);
      info = await api.cadInfo();
      toast("Library installed", "ok");
      void run();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }

  function onSaved(e: Event): void {
    const p = (e as CustomEvent<{ path: string }>).detail?.path ?? "";
    if (p.toLowerCase().endsWith(".scad")) {
      clearTimeout(timer);
      timer = setTimeout(run, 50);
    }
  }

  function jump(d: Diagnostic): void {
    const p = projectPath(d.file);
    if (p) openFile(p, { line: d.line ?? 1, column: 1 });
  }

  onMount(async () => {
    loadValues();
    if (!host) return;
    if (!Viewer.supported()) {
      failed = "WebGL2 is not available, so the 3D view cannot start.";
      return;
    }
    viewer = new Viewer(host);
    viewer.onRender = () => frameTick++;
    window.addEventListener("mn:file-changed", onSaved);
    info = await api.cadInfo().catch(() => null);
    if (info) viewer.setBed(info.bed);
    await run();
  });

  onDestroy(() => {
    clearTimeout(timer);
    window.removeEventListener("mn:file-changed", onSaved);
    viewer?.dispose();
  });

  /** Assembly view: the design this .scad came from, or a new assembly holding this model as its first part. */
  async function toAssembly(): Promise<void> {
    if (generated) return cadSwitch(index, "design", column.path.replace(/\.scad$/i, ".design.json"));
    const target = `${base}-assembly.design.json`;
    try {
      const exists = await api.readFile(target).then(() => true, () => false);
      if (!exists) {
        const dir = target.includes("/") ? target.slice(0, target.lastIndexOf("/")) : "";
        const doc = addObject(newDesign(name.replace(/\.scad$/i, "")), { source: { kind: "file", path: relFrom(dir, column.path) }, name: name.replace(/\.scad$/i, "") }).doc;
        await api.createFile(target).catch(() => undefined);
        await api.writeFile(target, serializeDesign(doc), "utf-8", "lf");
        window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
        toast(`New assembly ${target} with ${name} as its first part`, "ok", 6000);
      }
      cadSwitch(index, "design", target);
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }

  const fmt = (n: number) => (Math.abs(n) >= 100 ? n.toFixed(1) : n.toFixed(2));
</script>

<section class="col" class:focused={app.columns[app.focused]?.id === column.id} onfocusin={() => (app.focused = index)} style="--col-w: 860px">
  <header>
    <span class="name" title={column.path}>{name.replace(/\.scad$/i, "")} · CAD</span>
    {#if rendering}<span class="amber small">rendering…</span>{:else if lastMs}<span class="faint small">{lastMs} ms · {lastEngine}</span>{/if}
    <span class="spacer"></span>
    <CadViewSwitch current="part" onassembly={() => void toAssembly()} assemblyTitle={generated ? "Back to the assembly this was generated from" : "Place this model in an assembly (makes <name>-assembly.design.json) and add parts around it"} />
    {#if isBox}<button class="ghost" onclick={() => openBoxStudio(column.path)} title="Edit this box visually">Box studio</button>{/if}
    <select bind:value={engine} onchange={() => run()} aria-label="Engine" title="OpenSCAD engine">
      <option value="wasm" title="OpenSCAD 2025, Manifold backend, runs inside the app">built-in 2025</option>
      <option value="native" disabled={!info?.native} title={info?.native?.version ?? "openscad not found on PATH"}>native {info?.native ? info.native.version.replace("OpenSCAD version ", "") : "(none)"}</option>
    </select>
    <button class="ghost" onclick={() => run()} disabled={rendering} title="Render now (also renders on every save)">Render</button>
    <button class="ghost" onclick={() => exportAs("stl")} disabled={!reply?.stats.triangles}>STL</button>
    <button class="ghost" onclick={() => exportAs("3mf")} disabled={!reply?.stats.triangles} title="3MF with title and customizer values as metadata, for slicers">3MF</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <ViewTools {viewer} />
  <DiffBar bind:this={bar} {viewer} path={column.path} bind:open={diffOpen} {scadPair} onexit={() => { column.diff = false; if (positions) viewer?.setMesh(positions, true); }} />
  <div class="body">
    <div class="view" bind:this={host}>
      {#each badges as b (b.key)}
        {#if b.visible}
          <button
            class="handle"
            class:active={dragging?.badge.key === b.key}
            style:left="{b.x}px"
            style:top="{b.y}px"
            title="Drag along the {b.label.toLowerCase()} to change it (saved to the parameter block)"
            onpointerdown={(e) => startHandle(e, b)}
            onpointermove={moveHandle}
            onpointerup={endHandle}
            onpointercancel={endHandle}>↔ {b.label} {b.value.toFixed(b.decimals)} mm</button>
        {/if}
      {/each}
    </div>
    <aside class="side">
      {#if failed}<div class="notice err">{failed}</div>{/if}
      {#if reply?.issues.length}
        {#each reply.issues as i (i)}<div class="notice warn">⚠ {i}</div>{/each}
      {/if}
      {#if reply}
        <table class="stats mono">
          <tbody>
            <tr><th>size</th><td>{fmt(reply.stats.size[0])} × {fmt(reply.stats.size[1])} × {fmt(reply.stats.size[2])} mm</td></tr>
            <tr><th>volume</th><td>{(reply.stats.volume / 1000).toFixed(2)} cm³</td></tr>
            <tr><th>triangles</th><td>{reply.stats.triangles.toLocaleString()}</td></tr>
          </tbody>
        </table>
      {/if}

      {#if params.length}
        <h4>Customizer <span class="spacer"></span><button class="ghost tiny" onclick={resetValues} title="Back to the defaults in the file">Reset</button></h4>
        <ScadCustomizer {params} {values} onset={setValue} />
      {:else if reply}
        <p class="faint small">No customizer parameters. Top-level assignments like <code>width = 40; // [10:100]</code> appear here.</p>
      {/if}

      {#if diags.length}
        <h4>Messages</h4>
        {#each diags as d, i (i)}
          <button class="diag {d.severity}" onclick={() => jump(d)} disabled={!projectPath(d.file)}>
            <span class="mono">{projectPath(d.file) ?? d.file ?? ""}{d.line ? `:${d.line}` : ""}</span> {d.message}
          </button>
        {/each}
      {/if}
      {#if unresolved.length}
        <h4>Missing includes</h4>
        {#each unresolved as u (u)}<div class="mono small">{u}</div>{/each}
        {#if info}
          {@const wanted = info.libraries.filter((l) => !l.installed && unresolved.some((u) => u.startsWith(l.dir + "/")))}
          {#each wanted as l (l.id)}
            <button onclick={() => installLib(l.id)}>Install {l.name}</button>
          {/each}
        {/if}
      {/if}

      {#if info}
        <details>
          <summary>Libraries</summary>
          {#each info.libraries as l (l.id)}
            <div class="lib">
              <span>{l.name}</span>
              <span class="faint small">{l.about}</span>
              {#if l.installed}<span class="ok small" title={l.location ?? ""}>installed</span>
                {#if !l.location?.includes("/.maker/libraries/")}<button class="ghost tiny" title="Copy into this project's .maker/libraries so it renders offline and on other machines" onclick={() => libAction(() => api.cadLibraryVendor(l.id))}>Add to project</button>{/if}
              {:else}<button class="ghost tiny" onclick={() => installLib(l.id)}>Install</button>{/if}
            </div>
          {/each}
          <div class="lib">
            <input class="mono small" bind:value={bundlePath} aria-label="Library bundle" placeholder="openscad-libraries.tar.zst" />
            <button class="ghost tiny" title="Pack the installed libraries into this project file, for a machine without internet" onclick={() => libAction(() => api.cadLibraryExport(bundlePath))}>Export bundle</button>
            <button class="ghost tiny" title="Install libraries from a bundle file in this project" onclick={() => libAction(() => api.cadLibraryImport(bundlePath))}>Import bundle</button>
          </div>
          <p class="faint small">Searched: {info.library_dirs.join(", ") || "(none yet)"}. Installs go to {info.managed_dir}.</p>
        </details>
      {/if}

      <button class="ghost tiny" onclick={() => (showLog = !showLog)}>{showLog ? "Hide" : "Show"} engine log</button>
      {#if showLog}<pre class="log mono">{log.join("\n")}</pre>{/if}
    </aside>
  </div>
</section>

<style>
  .body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: 1fr minmax(200px, 260px);
  }
  .view {
    position: relative;
    min-height: 0;
    overflow: hidden;
  }
  .handle {
    position: absolute;
    transform: translate(-50%, -50%);
    min-height: 0;
    padding: 1px 6px;
    font-size: 11px;
    font-family: var(--mono);
    background: rgba(10, 10, 12, 0.8);
    border: 1px solid var(--amber);
    color: var(--amber);
    border-radius: 10px;
    cursor: grab;
    touch-action: none;
    white-space: nowrap;
    z-index: 2;
  }
  .handle.active {
    background: var(--amber);
    color: #000;
    cursor: grabbing;
  }
  .side {
    overflow: auto;
    border-left: 1px solid var(--border);
    padding: 8px;
    font-size: 12px;
  }
  .small {
    font-size: 11px;
  }
  .amber {
    color: var(--amber);
  }
  .ok {
    color: var(--green);
  }
  .tiny {
    min-height: 0;
    padding: 1px 6px;
    font-size: 11px;
  }
  h4 {
    display: flex;
    align-items: center;
    margin: 10px 0 4px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .spacer {
    flex: 1;
  }
  .stats th {
    text-align: left;
    font-weight: normal;
    color: var(--fg-dim);
    padding-right: 8px;
  }
  .row {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .diag {
    display: block;
    width: 100%;
    text-align: left;
    font-size: 11px;
    min-height: 0;
    padding: 3px 6px;
    margin: 2px 0;
    white-space: normal;
  }
  .diag.error {
    color: var(--red);
  }
  .diag.warning {
    color: var(--amber);
  }
  .lib {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 0 6px;
    margin: 4px 0;
  }
  .lib .faint {
    grid-column: 1;
  }
  .log {
    font-size: 10px;
    white-space: pre-wrap;
    max-height: 200px;
    overflow: auto;
  }
</style>
