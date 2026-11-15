<script lang="ts">
  import { api, type MeshDiffReply, type VcsCommit } from "../api";
  import { decodeF32, encodeBytes, type Viewer, type DiffMode } from "../cad/viewer";
  import { errorText } from "../state.svelte";

  // Visual 3D diff of a model against an earlier revision of itself: old
  // version translucent red, new translucent green, changed triangles solid.
  // Meshes (STL/OBJ/3MF) are compared as files; for OpenSCAD the caller
  // renders the old source (`scadPair`).
  let {
    viewer,
    path,
    open = $bindable(false),
    scadPair = null,
    onexit,
  }: {
    viewer: Viewer | null;
    path: string;
    open: boolean;
    /** OpenSCAD only: triangle soups of the old revision and the current model. */
    scadPair?: ((rev: string | null) => Promise<{ old: Float32Array; new: Float32Array }>) | null;
    onexit: () => void;
  } = $props();

  let commits = $state<VcsCommit[]>([]);
  let engine = $state("");
  let rev = $state("");
  let mode = $state<DiffMode>("overlay");
  let highlight = $state(true);
  let busy = $state(false);
  let err = $state<string | null>(null);
  let result = $state<MeshDiffReply | null>(null);
  let shown = false;
  let started = false;

  const revLabel = $derived(engine === "jj" ? "previous change (@-)" : engine === "fossil" ? "current checkout" : "HEAD (last commit)");

  async function loadRevs(): Promise<void> {
    try {
      const h = await api.vcsFileHistory(path, 30);
      commits = h.commits;
      engine = h.engine;
    } catch (e) {
      err = errorText(e);
    }
  }

  /** Compute and show the diff for the selected revision. */
  export async function run(keepView = false): Promise<void> {
    if (!viewer) return;
    busy = true;
    err = null;
    try {
      const r = rev || null;
      let reply: MeshDiffReply;
      let oldP: Float32Array;
      let newP: Float32Array;
      if (scadPair) {
        const pair = await scadPair(r);
        oldP = pair.old;
        newP = pair.new;
        reply = await api.meshDiffPositions(encodeBytes(oldP), encodeBytes(newP));
      } else {
        reply = await api.meshDiffRev(path, r);
        oldP = decodeF32(reply.old);
        newP = decodeF32(reply.new);
      }
      result = reply;
      viewer.setDiff({ old: oldP, new: newP, removed: decodeF32(reply.removed), added: decodeF32(reply.added) }, keepView && shown);
      viewer.setDiffView(mode, highlight);
      shown = true;
    } catch (e) {
      err = errorText(e);
      result = null;
    } finally {
      busy = false;
    }
  }

  async function start(): Promise<void> {
    open = true;
    started = true;
    shown = false;
    await loadRevs();
    await run();
  }

  function stop(): void {
    open = false;
    result = null;
    err = null;
    shown = false;
    started = false;
    onexit();
  }

  $effect(() => {
    viewer?.setDiffView(mode, highlight);
  });

  // Started from elsewhere (e.g. the version control column).
  $effect(() => {
    if (open && !started && viewer) void start();
  });

  const f = (n: number, d = 2) => (n > 0 ? "+" : "") + n.toFixed(d);
  const when = (t: number) => new Date(t * 1000).toLocaleDateString();
</script>

<div class="bar">
  {#if !open}
    <button class="ghost" onclick={start} title="Compare with an earlier version in version control">Diff vs…</button>
  {:else}
    <label class="faint">Diff vs
      <select bind:value={rev} onchange={() => run(true)} disabled={busy} aria-label="Revision">
        <option value="">{revLabel}</option>
        {#each commits as c (c.id)}<option value={c.id}>{c.short} · {when(c.time)} · {c.summary.slice(0, 40)}</option>{/each}
      </select>
    </label>
    <span class="seg" role="group" aria-label="Version shown">
      <button class="ghost" class:on={mode === "old"} onclick={() => (mode = "old")}>Old</button>
      <button class="ghost" class:on={mode === "overlay"} onclick={() => (mode = "overlay")}>Overlay</button>
      <button class="ghost" class:on={mode === "new"} onclick={() => (mode = "new")}>New</button>
    </span>
    <label class="faint"><input type="checkbox" bind:checked={highlight} /> changed triangles</label>
    {#if busy}<span class="amber">comparing…</span>{/if}
    <span class="spacer"></span>
    <button class="ghost" onclick={stop} title="Back to the normal view">✕ Close diff</button>
  {/if}
</div>
{#if open}
  {#if err}<div class="notice err">{err}</div>{/if}
  {#if result}
    {@const s = result.summary}
    <div class="sum mono">
      <span class="red">■ old</span> <span class="green">■ new</span>
      {#if s.identical}<span>identical geometry</span>{:else}
        <span>tri {s.old.triangles.toLocaleString()} → {s.new.triangles.toLocaleString()} ({f(s.d_triangles, 0)})</span>
        <span>vol {(s.old.volume / 1000).toFixed(2)} → {(s.new.volume / 1000).toFixed(2)} cm³ ({f(s.d_volume / 1000)})</span>
        <span>size Δ {f(s.d_size[0])}, {f(s.d_size[1])}, {f(s.d_size[2])} mm</span>
        <span>changed: −{s.removed_triangles.toLocaleString()} / +{s.added_triangles.toLocaleString()} tri</span>
      {/if}
      {#if scadPair}<span class="faint">old source rendered with the built-in engine; its includes resolve against the current files, not the old revision.</span>{/if}
    </div>
  {/if}
{/if}

<style>
  .bar {
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 2px 8px;
    border-bottom: 1px solid var(--border);
    font-size: 12px;
    flex-wrap: wrap;
  }
  .spacer {
    flex: 1;
  }
  .seg {
    display: inline-flex;
  }
  .on {
    color: var(--amber);
  }
  .amber {
    color: var(--amber);
  }
  .sum {
    display: flex;
    gap: 12px;
    flex-wrap: wrap;
    padding: 3px 8px;
    font-size: 11px;
    border-bottom: 1px solid var(--border);
  }
  .red {
    color: #ef4444;
  }
  .green {
    color: #22c55e;
  }
</style>
