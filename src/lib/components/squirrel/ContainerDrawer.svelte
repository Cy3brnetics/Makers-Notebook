<script lang="ts">
  // Container detail: logs, stats, inspect, env (secrets hidden), ports,
  // mounts, processes, copy a file out, and the exec terminal.
  import { save } from "@tauri-apps/plugin-dialog";
  import { sq } from "../../squirrel/api";
  import { squirrel } from "../../squirrel/store.svelte";
  import { bytes, duration, pct } from "../../squirrel/format";
  import type { ContainerRow, EnvVar, StatsSample } from "../../squirrel/types";
  import { pathStatView, type PathStat } from "../../squirrel/inspect";
  import { errorText, toast } from "../../state.svelte";
  import LogViewer from "./LogViewer.svelte";
  import ExecTerminal from "./ExecTerminal.svelte";
  import MiniSpark from "./MiniSpark.svelte";

  let { row, onclose, onchanged }: { row: ContainerRow; onclose: () => void; onchanged: () => void } = $props();

  const TABS = ["Logs", "Stats", "Inspect", "Env", "Ports", "Mounts", "Top", "Files"] as const;
  let tab = $state<(typeof TABS)[number]>("Logs");
  let inspectText = $state("");
  let reveal = $state(false);
  let env = $state<EnvVar[]>([]);
  let top = $state<{ titles: string[]; processes: string[][] } | null>(null);
  let history = $state<StatsSample[]>([]);
  let exec = $state<{ shell: string; token: string } | null>(null);
  let shells = $state<string[] | null>(null);
  let copyPath = $state("/etc/hostname");
  // Stat of copyPath: undefined = not checked, null = does not exist.
  let stat = $state<{ path: string; v: PathStat | null } | undefined>(undefined);
  const host = $derived(squirrel.host);

  async function loadTab(): Promise<void> {
    try {
      if (tab === "Inspect") inspectText = JSON.stringify(await sq.inspect(host, row.id, reveal), null, 2);
      else if (tab === "Env") env = await sq.env(host, row.id, reveal);
      else if (tab === "Top" && row.state === "running") top = await sq.top(host, row.id);
      else if (tab === "Stats") {
        await sq.statsSnapshot(host);
        history = await sq.statsHistory(host, row.id);
      }
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  $effect(() => {
    void tab;
    void reveal;
    void row.id;
    void loadTab();
  });

  $effect(() => {
    if (tab !== "Stats" || row.state !== "running") return;
    const t = setInterval(loadTab, 3000);
    return () => clearInterval(t);
  });

  async function openShell(): Promise<void> {
    try {
      shells = await sq.shells(host, row.id);
    } catch (e) {
      toast(errorText(e), "error");
      return;
    }
    if (!shells.length) {
      toast("This image has no shell (distroless or static). Use logs, inspect and copy-out instead.", "info", 7000);
      return;
    }
    const c = await squirrel.confirm({ host, action: "container.exec", target: row.id, title: `Open a shell in ${row.name}?`, detail: `Runs ${shells[0]} inside the container with a terminal. Anything you type runs there.` });
    if (c) exec = { shell: shells[0], token: c.token };
  }

  async function statPath(): Promise<PathStat | null | undefined> {
    const path = copyPath.trim();
    try {
      const v = pathStatView(await sq.pathStat(host, row.id, path));
      stat = { path, v };
      return v;
    } catch (e) {
      toast(errorText(e), "error");
      return undefined;
    }
  }

  async function copyOut(): Promise<void> {
    const st = await statPath();
    if (st === undefined) return;
    if (st === null) {
      toast(`${copyPath.trim()} does not exist in ${row.name}`, "error");
      return;
    }
    const base = copyPath.split("/").filter(Boolean).pop() || "root";
    const dest = await save({ defaultPath: st.kind === "folder" ? `${base}.tar` : base });
    if (!dest) return;
    try {
      const r = await sq.copyOut(host, row.id, copyPath, dest, true);
      toast(`Saved ${r.kind === "tar" ? "a tar archive" : "the file"} (${bytes(r.bytes)}) to ${r.path}`, "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  const last = $derived(history.at(-1));
</script>

<aside class="drawer" aria-label="Container {row.name}">
  <header>
    <span class="dot sq-tone-{row.health === 'unhealthy' ? 'bad' : row.state === 'running' ? 'ok' : 'dim'}"></span>
    <strong class="mono">{row.name}</strong>
    <span class="faint small mono">{row.short_id} · {row.image}</span>
    <span class="spacer"></span>
    <button class="ghost" onclick={openShell} disabled={row.state !== "running" || squirrel.readOnly} title={squirrel.readOnly ? "Host is read-only" : "Open a shell (exec)"}>Shell</button>
    <button class="ghost" onclick={onclose} aria-label="Close details" title="Close (Esc)">✕</button>
  </header>
  {#if exec}
    <ExecTerminal {host} id={row.id} shell={exec.shell} token={exec.token} onclose={() => ((exec = null), onchanged())} />
  {:else}
    <div class="sq-subtabs" role="tablist">
      {#each TABS as t (t)}<button role="tab" aria-selected={tab === t} class:on={tab === t} onclick={() => (tab = t)}>{t}</button>{/each}
    </div>
    <div class="body">
      {#if tab === "Logs"}
        <LogViewer {host} id={row.id} name={row.name} />
      {:else if tab === "Stats"}
        {#if row.state !== "running"}<p class="faint">Not running.</p>{:else if last}
          <div class="stats">
            <div><span class="faint">CPU</span> <strong>{pct(last.cpu_percent)}</strong> <MiniSpark values={history.map((h) => h.cpu_percent)} label="CPU history" w={160} h={28} /></div>
            <div><span class="faint">Memory</span> <strong>{bytes(last.mem_used)}</strong> / {bytes(last.mem_limit)} ({pct(last.mem_percent)}) <MiniSpark values={history.map((h) => h.mem_used)} label="Memory history" w={160} h={28} /></div>
            <div><span class="faint">Network</span> ↓ {bytes(last.net_rx)} ↑ {bytes(last.net_tx)}</div>
            <div><span class="faint">Block I/O</span> read {bytes(last.blk_read)} write {bytes(last.blk_write)}</div>
            <div><span class="faint">Processes</span> {last.pids}</div>
          </div>
        {:else}<p class="faint">Reading stats…</p>{/if}
      {:else if tab === "Inspect"}
        <div class="sq-toolbar"><label><input type="checkbox" bind:checked={reveal} /> Show secret values</label></div>
        <pre class="mono json">{inspectText}</pre>
      {:else if tab === "Env"}
        <div class="sq-toolbar"><label><input type="checkbox" bind:checked={reveal} /> Show secret values</label><span class="faint small">Keys with KEY, TOKEN, SECRET, PASS… are hidden by default.</span></div>
        <table class="sq-t"><tbody>{#each env as e (e.key)}<tr><td class="mono">{e.key}</td><td class="mono" class:faint={e.masked}>{e.value}</td><td>{#if e.secret}<span class="sq-badge warn">secret</span>{/if}</td></tr>{/each}</tbody></table>
      {:else if tab === "Ports"}
        {#if row.ports.length}
          <table class="sq-t"><thead><tr><th>Host</th><th>Container</th><th></th></tr></thead><tbody>{#each row.ports as p, i (i)}<tr><td class="mono">{p.public_port ? `${p.ip || "0.0.0.0"}:${p.public_port}` : "—"}</td><td class="mono">{p.private_port}/{p.proto}</td><td>{#if p.public_port && (p.ip === "0.0.0.0" || p.ip === "::" || !p.ip)}<span class="sq-badge warn">all interfaces</span>{/if}</td></tr>{/each}</tbody></table>
        {:else}<p class="faint">No published ports.</p>{/if}
      {:else if tab === "Mounts"}
        {#if row.mounts.length}
          <table class="sq-t"><thead><tr><th>Type</th><th>Source</th><th>Destination</th><th></th></tr></thead><tbody>{#each row.mounts as m, i (i)}<tr><td>{m.kind}</td><td class="mono">{m.name ?? m.source}</td><td class="mono">{m.destination}</td><td>{m.rw ? "rw" : "ro"}</td></tr>{/each}</tbody></table>
        {:else}<p class="faint">No mounts.</p>{/if}
      {:else if tab === "Top"}
        {#if top}<table class="sq-t"><thead><tr>{#each top.titles as t (t)}<th>{t}</th>{/each}</tr></thead><tbody>{#each top.processes as p, i (i)}<tr>{#each p as c, j (j)}<td class="mono">{c}</td>{/each}</tr>{/each}</tbody></table>{:else}<p class="faint">Not running.</p>{/if}
      {:else if tab === "Files"}
        <p class="small">Copy a file or folder out of the container (folders are saved as a tar archive).</p>
        <form class="sq-toolbar" onsubmit={(e) => (e.preventDefault(), statPath())}><input type="text" class="mono" bind:value={copyPath} style="flex:1" aria-label="Path in the container" /><button class="ghost" title="Show type and size">Check</button><button type="button" onclick={copyOut}>Save as…</button></form>
        {#if stat && stat.path === copyPath.trim()}
          {#if stat.v}
            <div class="small mono"><span class="sq-badge">{stat.v.kind}</span> {stat.v.name} · {stat.v.kind === "folder" ? "saved as a tar archive" : bytes(stat.v.size)} · {stat.v.perms}{stat.v.link ? ` → ${stat.v.link}` : ""}{stat.v.mtime ? ` · modified ${stat.v.mtime.slice(0, 19).replace("T", " ")}` : ""}</div>
          {:else}<p class="small bad">No such path in the container.</p>{/if}
        {/if}
      {/if}
      <p class="faint small meta">Status {row.status}{row.uptime_s != null ? ` · up ${duration(row.uptime_s)}` : ""} · restart {row.restart_policy || "none"}{row.restart_count ? ` (${row.restart_count} restarts)` : ""}{row.compose_project ? ` · stack ${row.compose_project}/${row.compose_service}` : ""}</p>
    </div>
  {/if}
</aside>

<style>
  .drawer {
    border-top: 1px solid var(--border-strong);
    background: var(--panel);
    display: flex;
    flex-direction: column;
    min-height: 0;
    max-height: 62%;
    flex: 0 0 auto;
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
  }
  .body {
    padding: 8px;
    overflow: auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
    height: 46vh;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: currentColor;
  }
  .json {
    font-size: 11px;
    white-space: pre-wrap;
    word-break: break-all;
    margin: 0;
  }
  .stats {
    display: grid;
    gap: 6px;
  }
  .small {
    font-size: 11px;
  }
  .meta {
    margin-top: auto;
  }
</style>
