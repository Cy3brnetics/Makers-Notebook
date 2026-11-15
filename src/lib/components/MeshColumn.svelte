<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { api, type MeshReply } from "../api";
  import { encodeBytes, decodeF32, Viewer } from "../cad/viewer";
  import { parseStep } from "../cad/step";
  import { app, errorText, openInspector, type Column , closeColumn } from "../state.svelte";
  import ViewTools from "./ViewTools.svelte";
  import DiffBar from "./DiffBar.svelte";

  // STL / OBJ / 3MF viewer.
  let { column, index }: { column: Extract<Column, { kind: "mesh" }>; index: number } = $props();
  let host: HTMLDivElement | undefined = $state();
  let viewer = $state<Viewer | null>(null);
  let reply = $state<MeshReply | null>(null);
  let error = $state<string | null>(null);
  let loadingStep = $state(false);
  let diffOpen = $state(false);
  let bar = $state<DiffBar | undefined>();
  $effect(() => {
    if (column.diff) diffOpen = true;
  });
  const isStep = $derived(/\.(step|stp)$/i.test(column.path));
  const name = $derived(column.path.split("/").pop() ?? column.path);

  async function load(): Promise<void> {
    if (!viewer) return;
    try {
      if (isStep) {
        // Engine is fetched lazily (OpenCASCADE WASM, ~7.5 MB) only for STEP files.
        loadingStep = true;
        const bytes = await api.stepRead(column.path);
        const positions = await parseStep(bytes);
        reply = await api.meshFromPositions(encodeBytes(positions));
      } else {
        reply = await api.meshFile(column.path);
      }
      viewer.setBed(reply.bed);
      viewer.setMesh(decodeF32(reply.positions));
      error = null;
      if (diffOpen) void bar?.run(true);
    } catch (e) {
      error = errorText(e);
    } finally {
      loadingStep = false;
    }
  }

  function onChanged(e: Event): void {
    if ((e as CustomEvent<{ path: string }>).detail?.path === column.path) void load();
  }

  onMount(() => {
    if (!host) return;
    if (!Viewer.supported()) {
      error = "WebGL2 is not available, so the 3D view cannot start.";
      return;
    }
    viewer = new Viewer(host);
    window.addEventListener("mn:file-changed", onChanged);
    void load();
  });
  onDestroy(() => {
    window.removeEventListener("mn:file-changed", onChanged);
    viewer?.dispose();
  });
  const fmt = (n: number) => (Math.abs(n) >= 100 ? n.toFixed(1) : n.toFixed(2));
</script>

<section class="col" class:focused={app.columns[app.focused]?.id === column.id} onfocusin={() => (app.focused = index)} style="--col-w: 720px">
  <header>
    <span class="name" title={column.path}>{name}</span>
    {#if reply}<span class="faint mono small">{fmt(reply.stats.size[0])} × {fmt(reply.stats.size[1])} × {fmt(reply.stats.size[2])} mm · {reply.stats.triangles.toLocaleString()} tri · {(reply.stats.volume / 1000).toFixed(2)} cm³</span>{/if}
    <span class="spacer"></span>
    <button class="ghost" onclick={() => openInspector(column.path, "hex")} title="Hex view">Hex</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <ViewTools {viewer} />
  {#if !isStep}<DiffBar bind:this={bar} {viewer} path={column.path} bind:open={diffOpen} onexit={() => { column.diff = false; void load(); }} />{/if}
  {#if loadingStep}<div class="notice">Loading STEP engine and tessellating…</div>{/if}
  {#if error}<div class="notice err">{error}</div>{/if}
  {#each reply?.issues ?? [] as i (i)}<div class="notice warn">⚠ {i}</div>{/each}
  <div class="view" bind:this={host}></div>
</section>

<style>
  .view {
    flex: 1;
    min-height: 0;
    position: relative;
    overflow: hidden;
  }
  .small {
    font-size: 11px;
  }
</style>
