<script lang="ts">
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { api, type SnapshotInfo } from "../api";
  import { app, errorText, toast , closeColumn } from "../state.svelte";

  // Project snapshots (.tar.zst in the app data dir). Restores never touch
  // the project except for single files you pick.
  let { index }: { index: number } = $props();
  let snaps = $state<SnapshotInfo[]>([]);
  let dir = $state("");
  let label = $state("");
  let busy = $state(false);
  let opened = $state<string | null>(null);
  let files = $state<[string, number][]>([]);
  let filter = $state("");

  async function load(): Promise<void> {
    const r = await api.snapshotList();
    snaps = r.snapshots;
    dir = r.dir;
  }

  async function guard(f: () => Promise<void>): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 6000);
    } finally {
      busy = false;
    }
  }

  const create = () =>
    guard(async () => {
      const c = await api.snapshotCreate(label.trim() || "manual");
      label = "";
      toast(`Snapshot: ${c.files} files, ${(c.snapshot.bytes / 1024).toFixed(0)} KiB`, "ok");
      await load();
    });

  const browse = (s: SnapshotInfo) =>
    guard(async () => {
      if (opened === s.file) {
        opened = null;
        return;
      }
      files = await api.snapshotFiles(s.file);
      opened = s.file;
    });

  const restoreFile = (s: SnapshotInfo, path: string) =>
    guard(async () => {
      if (!confirm(`Replace ${path} in the project with the copy from ${when(s.created_ms)}?\nThe current text is kept in local history.`)) return;
      await api.snapshotRestoreFile(s.file, path);
      window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path, from: "backups" } }));
      toast(`Restored ${path}`, "ok");
    });

  const restoreAll = (s: SnapshotInfo) =>
    guard(async () => {
      const parent = await open({ directory: true, title: "Restore into a new folder inside…" });
      if (typeof parent !== "string") return;
      const name = `${app.project?.root.split("/").pop() ?? "project"}-snapshot-${new Date(s.created_ms).toISOString().slice(0, 19).replace(/[:T]/g, "-")}`;
      const n = await api.snapshotRestoreAll(s.file, `${parent}/${name}`);
      toast(`Restored ${n} files to ${parent}/${name}`, "ok", 6000);
    });

  const when = (ms: number) => new Date(ms).toLocaleString();
  const kb = (b: number) => (b < 1 << 20 ? `${(b / 1024).toFixed(0)} KiB` : `${(b / (1 << 20)).toFixed(1)} MiB`);

  onMount(() => void load().catch((e) => toast(errorText(e), "error")));
</script>

<section class="col" onfocusin={() => (app.focused = index)} style="--col-w: 560px">
  <header>
    <span class="name">Snapshots</span>
    <span class="faint small">{snaps.length}</span>
    <span class="spacer"></span>
    <button class="ghost" onclick={load}>⟳</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body">
    <div class="bar">
      <input bind:value={label} placeholder="label (optional)" aria-label="Snapshot label" class="grow" />
      <button class="primary" onclick={create} disabled={busy}>{busy ? "Working…" : "Snapshot now"}</button>
    </div>
    <p class="faint small">Whole project as .tar.zst (build folders like target/ and node_modules/ are skipped). Automatic snapshots are taken before branch switches, undo, stash pop and route changes; the newest 20 are kept. Stored in <span class="mono">{dir}</span>.</p>
    {#each snaps as s (s.file)}
      <div class="snap">
        <div class="row">
          <span class:auto={s.label.startsWith("auto")}>{s.label}</span>
          <span class="faint small">{when(s.created_ms)} · {kb(s.bytes)}</span>
          <span class="spacer"></span>
          <button class="ghost tiny" onclick={() => browse(s)}>{opened === s.file ? "Hide files" : "Files"}</button>
          <button class="ghost tiny" onclick={() => restoreAll(s)} title="Extract everything into a new folder">Restore to folder…</button>
        </div>
        {#if opened === s.file}
          <input bind:value={filter} placeholder="filter files" class="filter" aria-label="Filter files" />
          <div class="files">
            {#each files.filter(([p]) => !filter || p.toLowerCase().includes(filter.toLowerCase())).slice(0, 500) as [p, size] (p)}
              <div class="frow">
                <span class="mono small">{p}</span>
                <span class="faint small">{kb(size)}</span>
                <button class="ghost tiny" onclick={() => restoreFile(s, p)} title="Put this file back into the project">Restore</button>
              </div>
            {/each}
          </div>
        {/if}
      </div>
    {:else}
      <p class="faint">No snapshots yet.</p>
    {/each}
  </div>
</section>

<style>
  .bar {
    display: flex;
    gap: 6px;
    margin-bottom: 6px;
  }
  .grow {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .tiny {
    min-height: 0;
    padding: 1px 6px;
    font-size: 11px;
  }
  .snap {
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 6px 8px;
    margin-bottom: 6px;
  }
  .row,
  .frow {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .frow .mono {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .spacer {
    flex: 1;
  }
  .auto {
    color: var(--fg-dim);
  }
  .filter {
    width: 100%;
    margin: 6px 0 4px;
  }
  .files {
    max-height: 300px;
    overflow: auto;
  }
</style>
