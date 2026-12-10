<script lang="ts">
  // Volumes: sizes and users, create/remove (refused while in use),
  // backup to .tar.zst and restore into a new volume.
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { sq } from "../../squirrel/api";
  import { squirrel } from "../../squirrel/store.svelte";
  import { filterRows } from "../../squirrel/table";
  import { ago, bytes } from "../../squirrel/format";
  import type { VolumeRow } from "../../squirrel/types";
  import { errorText, toast } from "../../state.svelte";

  let { rows, reload, sizes = $bindable(false) }: { rows: VolumeRow[]; reload: () => void; sizes?: boolean } = $props();
  let filter = $state("");
  let newName = $state("");
  const host = $derived(squirrel.host);
  const view = $derived(filterRows(rows, filter, ["name", "driver", "compose_project"]));

  async function create(): Promise<void> {
    try {
      await sq.volumeCreate(host, newName.trim());
      newName = "";
      reload();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function remove(v: VolumeRow): Promise<void> {
    if (v.users.length) {
      toast(`${v.name} is in use by ${v.users.join(", ")}`, "error", 6000);
      return;
    }
    const c = await squirrel.confirm({ host, action: "volume.remove", target: v.name, title: `Delete volume ${v.name}?`, detail: `All data in it is deleted${v.size != null ? ` (${bytes(v.size)})` : ""}. Back it up first if unsure.` });
    if (!c) return;
    try {
      await sq.volumeRemove(host, v.name, c.token);
      toast(`Deleted ${v.name}`, "ok", 2500);
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
    reload();
  }

  async function backup(v: VolumeRow): Promise<void> {
    const dir = await openDialog({ directory: true, title: `Folder for the backup of ${v.name}` });
    if (typeof dir !== "string") return;
    try {
      const r = await sq.volumeBackup(host, v.name, dir);
      const done = await squirrel.track(r.stream, `backup ${v.name}`);
      const res = done.result as { path?: string; bytes?: number } | undefined;
      toast(done.ok ? `Backed up ${v.name} to ${res?.path} (${bytes(res?.bytes ?? 0)})` : `Backup failed: ${done.message}`, done.ok ? "ok" : "error", 8000);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function restore(): Promise<void> {
    const archive = await openDialog({ multiple: false, title: "Backup to restore", filters: [{ name: "Squirrel backup", extensions: ["zst"] }] });
    if (typeof archive !== "string") return;
    const suggested = (archive.split("/").pop() ?? "restored").replace(/-\d{8}-\d{6}\.tar\.zst$/, "") + "-restored";
    const name = prompt("Restore into the new volume named", suggested)?.trim();
    if (!name) return;
    let overwrite: string | undefined;
    if (rows.some((v) => v.name === name)) {
      const c = await squirrel.confirm({ host, action: "volume.restore_overwrite", target: name, title: `Volume ${name} exists. Restore into it?`, detail: "Files from the backup overwrite files with the same names in this volume." });
      if (!c) return;
      overwrite = c.token;
    }
    try {
      const r = await sq.volumeRestore(host, archive, name, overwrite);
      const done = await squirrel.track(r.stream, `restore ${name}`);
      toast(done.ok ? `Restored into ${name}` : `Restore failed: ${done.message}`, done.ok ? "ok" : "error", 8000);
      reload();
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }
</script>

<div class="wrap">
  <div class="sq-toolbar">
    <input type="search" placeholder="Filter" bind:value={filter} aria-label="Filter volumes" style="flex:1" />
    <label title="Asks the engine for disk usage (can be slow)"><input type="checkbox" bind:checked={sizes} onchange={reload} /> Sizes</label>
    <form class="row" onsubmit={(e) => (e.preventDefault(), create())}><input type="text" class="mono" placeholder="new-volume" bind:value={newName} aria-label="New volume name" /><button disabled={squirrel.readOnly || !newName.trim()}>Create</button></form>
    <button class="ghost" disabled={squirrel.readOnly} onclick={restore}>Restore…</button>
  </div>
  <div class="scroll">
    <table class="sq-t">
      <thead><tr><th>Name</th><th>Driver</th><th>Size</th><th>Used by</th><th>Stack</th><th>Created</th><th></th></tr></thead>
      <tbody>
        {#each view as v (v.name)}
          <tr>
            <td class="mono small ell" title={v.name}>{v.anonymous ? `${v.name.slice(0, 12)}… (anonymous)` : v.name}</td>
            <td class="small">{v.driver}</td>
            <td class="small">{v.size != null ? bytes(v.size) : "—"}</td>
            <td class="small">{v.users.join(", ") || "—"}</td>
            <td class="small">{v.compose_project ?? ""}</td>
            <td class="small">{ago(v.created)}</td>
            <td class="acts"><button class="ghost" onclick={() => backup(v)} title="Back up to .tar.zst">⇩</button><button class="ghost" disabled={squirrel.readOnly} onclick={() => remove(v)} title="Delete (confirm)">🗑</button></td>
          </tr>
        {:else}<tr><td colspan="7" class="faint">No volumes.</td></tr>{/each}
      </tbody>
    </table>
  </div>
</div>

<style>
  .wrap {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .scroll {
    flex: 1;
    overflow: auto;
  }
  .row {
    display: flex;
    gap: 4px;
  }
  .small {
    font-size: 11px;
  }
  .ell {
    max-width: 240px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .acts {
    white-space: nowrap;
  }
  .acts button {
    min-height: 22px;
    padding: 0 5px;
  }
</style>
