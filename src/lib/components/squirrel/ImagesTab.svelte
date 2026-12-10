<script lang="ts">
  // Images: list (size, created, tags, dangling, used-by), pull with
  // progress, remove (refused while in use), inspect, history, Dockerfile lint,
  // local build, and an opt-in registry update check.
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { sq } from "../../squirrel/api";
  import { squirrel } from "../../squirrel/store.svelte";
  import { sortRows, filterRows, type Dir } from "../../squirrel/table";
  import { ago, bytes } from "../../squirrel/format";
  import type { ImageRow, UpdateStatus } from "../../squirrel/types";
  import { imageSummary, maskInspectEnv } from "../../squirrel/inspect";
  import { errorText, toast } from "../../state.svelte";

  let { rows, reload }: { rows: ImageRow[]; reload: () => void } = $props();

  let filter = $state("");
  let sortKey = $state<keyof ImageRow & string>("created");
  let dir = $state<Dir>("desc");
  let pullRef = $state("");
  let updates = $state<Record<string, UpdateStatus>>({});
  let checking = $state(false);
  let history = $state<{ id: string; rows: { created_by: string; size: number }[] } | null>(null);
  let inspected = $state<{ id: string; raw: Record<string, unknown> } | null>(null);
  let reveal = $state(false);
  const inspectJson = $derived(inspected ? JSON.stringify(reveal ? inspected.raw : maskInspectEnv(inspected.raw), null, 2) : "");
  let lint = $state<{ path: string; findings: { rule: string; severity: string; line: number; message: string }[] } | null>(null);
  let build = $state({ context: "", tag: "" });
  const host = $derived(squirrel.host);
  const view = $derived(sortRows(filterRows(rows.map((r) => ({ ...r, tag: r.tags[0] ?? "<none>" })), filter, ["tag", "short_id"]), sortKey as never, dir));

  function sortBy(k: keyof ImageRow & string): void {
    if (sortKey === k) dir = dir === "asc" ? "desc" : "asc";
    else {
      sortKey = k;
      dir = k === "created" || k === "size" ? "desc" : "asc";
    }
  }

  async function pull(): Promise<void> {
    const ref = pullRef.trim();
    if (!ref) return;
    try {
      const r = await sq.imagePull(host, ref);
      pullRef = "";
      const done = await squirrel.track(r.stream, `pull ${ref}`);
      toast(done.ok ? `Pulled ${ref}` : `Pull failed: ${done.message}`, done.ok ? "ok" : "error", 6000);
      reload();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function remove(r: ImageRow): Promise<void> {
    const target = r.tags[0] ?? r.id;
    if (r.used_by.length) {
      toast(`${target} is in use by ${r.used_by.join(", ")}; remove those containers first`, "error", 6000);
      return;
    }
    const c = await squirrel.confirm({ host, action: "image.remove", target, title: `Remove image ${target}?`, detail: `${bytes(r.size)}. Containers would have to pull or build it again.` });
    if (!c) return;
    try {
      await sq.imageRemove(host, target, c.token);
      toast(`Removed ${target}`, "ok", 2500);
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
    reload();
  }

  async function checkUpdates(): Promise<void> {
    if (!confirm("Check for updates contacts each image's registry (Docker Hub, ghcr.io, …) over the network. Nothing is pulled or updated. Continue?")) return;
    checking = true;
    try {
      const r = await sq.imageUpdates(host);
      updates = Object.fromEntries(r.map((u) => [u.image_id, u]));
      const n = r.filter((u) => u.status === "update_available").length;
      toast(n ? `${n} image(s) have updates available` : "All checked images are up to date", "info", 5000);
    } catch (e) {
      toast(errorText(e), "error");
    }
    checking = false;
  }

  async function showHistory(r: ImageRow): Promise<void> {
    try {
      history = { id: r.tags[0] ?? r.short_id, rows: await sq.imageHistory(host, r.id) };
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function showInspect(r: ImageRow): Promise<void> {
    try {
      inspected = { id: r.tags[0] ?? r.short_id, raw: await sq.imageInspect(host, r.id) };
      reveal = false;
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function lintPick(): Promise<void> {
    const p = await openDialog({ multiple: false, title: "Dockerfile to lint" });
    if (typeof p !== "string") return;
    try {
      const r = await sq.imageLint(p);
      lint = { path: p, findings: r.findings ?? [] };
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function pickContext(): Promise<void> {
    const d = await openDialog({ directory: true, title: "Build context folder" });
    if (typeof d === "string") build.context = d;
  }

  async function runBuild(): Promise<void> {
    try {
      const r = await sq.imageBuild(host, build.context, build.tag);
      const done = await squirrel.track(r.stream, `build ${build.tag}`);
      toast(done.ok ? `Built ${build.tag}` : `Build failed: ${done.message}`, done.ok ? "ok" : "error", 6000);
      reload();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }
</script>

<div class="wrap">
  <div class="sq-toolbar">
    <input type="search" placeholder="Filter" bind:value={filter} aria-label="Filter images" style="flex:1" />
    <form class="row" onsubmit={(e) => (e.preventDefault(), pull())}><input type="text" class="mono" placeholder="nginx:1.27" bind:value={pullRef} aria-label="Image to pull" /><button disabled={squirrel.readOnly || !pullRef.trim()}>Pull</button></form>
    <button class="ghost" onclick={checkUpdates} disabled={checking} title="Opt-in: contacts registries">{checking ? "Checking…" : "Check for updates"}</button>
    <button class="ghost" onclick={lintPick} title="Lint a Dockerfile (built-in rules)">Lint…</button>
  </div>
  {#if host === "local"}
    <form class="sq-toolbar" onsubmit={(e) => (e.preventDefault(), runBuild())}>
      <span class="faint small">Build</span>
      <input type="text" class="mono" placeholder="context folder" bind:value={build.context} style="flex:1" aria-label="Build context" /><button type="button" class="ghost" onclick={pickContext}>…</button>
      <input type="text" class="mono" placeholder="tag (app:dev)" bind:value={build.tag} aria-label="Image tag" />
      <button disabled={squirrel.readOnly || !build.context || !build.tag}>Build</button>
    </form>
  {/if}
  {#if lint}
    <div class="panel">
      <div class="sq-toolbar"><strong class="small mono">{lint.path}</strong><span class="spacer"></span><button class="ghost" onclick={() => (lint = null)}>✕</button></div>
      {#each lint.findings as f, i (i)}<div class="small"><span class="sq-badge {f.severity === 'error' ? 'bad' : f.severity === 'warning' ? 'warn' : ''}">{f.severity}</span> line {f.line} <span class="mono">{f.rule}</span>: {f.message}</div>{:else}<p class="ok small">No findings.</p>{/each}
    </div>
  {/if}
  {#if inspected}
    <div class="panel">
      <div class="sq-toolbar"><strong class="small mono">Inspect {inspected.id}</strong><span class="spacer"></span><button class="ghost" onclick={() => (inspected = null)} aria-label="Close inspect">✕</button></div>
      <table class="sq-t"><tbody>{#each imageSummary(inspected.raw) as [k, v] (k)}<tr><td class="small faint">{k}</td><td class="mono small ell" title={v}>{v}</td></tr>{/each}</tbody></table>
      <details>
        <summary class="small">Raw JSON</summary>
        <div class="sq-toolbar"><label class="small"><input type="checkbox" bind:checked={reveal} /> Show secret values</label></div>
        <pre class="mono json">{inspectJson}</pre>
      </details>
    </div>
  {/if}
  {#if history}
    <div class="panel">
      <div class="sq-toolbar"><strong class="small mono">History of {history.id}</strong><span class="spacer"></span><button class="ghost" onclick={() => (history = null)}>✕</button></div>
      <table class="sq-t"><tbody>{#each history.rows as h, i (i)}<tr><td class="small">{bytes(h.size)}</td><td class="mono small ell" title={h.created_by}>{h.created_by}</td></tr>{/each}</tbody></table>
    </div>
  {/if}
  <div class="scroll">
    <table class="sq-t">
      <thead><tr>
        <th><button class="th" onclick={() => sortBy("tags")}>Tag</button></th>
        <th>ID</th>
        <th><button class="th" onclick={() => sortBy("size")}>Size{sortKey === "size" ? (dir === "asc" ? " ▲" : " ▼") : ""}</button></th>
        <th><button class="th" onclick={() => sortBy("created")}>Created{sortKey === "created" ? (dir === "asc" ? " ▲" : " ▼") : ""}</button></th>
        <th>Used by</th><th></th>
      </tr></thead>
      <tbody>
        {#each view as r (r.id)}
          {@const u = updates[r.id]}
          <tr>
            <td class="mono small">{#if r.dangling}<span class="sq-badge">dangling</span>{:else}{r.tags.join(", ")}{/if}{#if u?.status === "update_available"} <span class="sq-badge warn" title={u.message}>update available</span>{:else if u?.status === "up_to_date"} <span class="sq-badge ok">current</span>{:else if u?.status === "error"} <span class="sq-badge" title={u.message}>?</span>{/if}</td>
            <td class="mono small">{r.short_id}</td>
            <td class="small">{bytes(r.size)}</td>
            <td class="small">{ago(r.created)}</td>
            <td class="small">{r.used_by.join(", ")}</td>
            <td class="acts"><button class="ghost" onclick={() => showInspect(r)} title="Inspect">{"{}"}</button><button class="ghost" onclick={() => showHistory(r)} title="Layers">≡</button><button class="ghost" disabled={squirrel.readOnly} onclick={() => remove(r)} title="Remove (confirm)">🗑</button></td>
          </tr>
        {:else}<tr><td colspan="6" class="faint">No images.</td></tr>{/each}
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
    gap: 4px;
  }
  .scroll {
    flex: 1;
    overflow: auto;
    min-height: 100px;
  }
  .row {
    display: flex;
    gap: 4px;
  }
  .panel {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px 6px;
    max-height: 30%;
    overflow: auto;
  }
  .small {
    font-size: 11px;
  }
  .json {
    font-size: 11px;
    white-space: pre-wrap;
    word-break: break-all;
    margin: 0;
  }
  .ell {
    max-width: 420px;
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
