<script lang="ts">
  // Containers: sortable, filterable table with state colours and live
  // CPU/memory sparklines; ↑/↓ to move, Enter for details, Esc to close.
  import { onDestroy, onMount } from "svelte";
  import { sq, onSq, SQ_EVENTS } from "../../squirrel/api";
  import { squirrel } from "../../squirrel/store.svelte";
  import { sortRows, filterRows, moveIndex, type Dir } from "../../squirrel/table";
  import { SeriesStore } from "../../squirrel/series";
  import { stateTone } from "../../squirrel/events";
  import { bytes, duration, pct } from "../../squirrel/format";
  import type { ContainerRow, StatsSample } from "../../squirrel/types";
  import { errorText, toast } from "../../state.svelte";
  import ContainerDrawer from "./ContainerDrawer.svelte";
  import MiniSpark from "./MiniSpark.svelte";

  let { rows, reload }: { rows: ContainerRow[]; reload: () => void } = $props();

  let filter = $state("");
  let showAll = $state(true);
  let sortKey = $state<keyof ContainerRow & string>("name");
  let dir = $state<Dir>("asc");
  let cursor = $state(-1);
  let open = $state<string | null>(null);
  const series = new SeriesStore(40);
  let latest = $state<Record<string, StatsSample>>({});
  let tick = $state(0);
  let stream: number | null = null;
  let un: (() => void) | null = null;
  let filterEl: HTMLInputElement | undefined = $state();

  const view = $derived(sortRows(filterRows(rows.filter((r) => showAll || r.state === "running"), filter, ["name", "image", "status", "compose_project", "short_id"]), sortKey, dir));
  const openRow = $derived(rows.find((r) => r.id === open) ?? null);
  const host = $derived(squirrel.host);

  function sortBy(k: keyof ContainerRow & string): void {
    if (sortKey === k) dir = dir === "asc" ? "desc" : "asc";
    else {
      sortKey = k;
      dir = "asc";
    }
  }

  async function startStats(h: string): Promise<void> {
    if (stream != null) await sq.stopStream(stream).catch(() => {});
    stream = null;
    try {
      stream = (await sq.statsWatch(h, 3000)).stream;
    } catch {
      // not connected yet; the column reconnects and re-runs this
    }
  }

  onMount(async () => {
    un = await onSq<{ stream: number; samples?: StatsSample[] }>(SQ_EVENTS.stats, (p) => {
      if (p.stream !== stream || !p.samples) return;
      series.push(p.samples);
      latest = Object.fromEntries(p.samples.map((s) => [s.id, s]));
      tick++;
    });
  });

  $effect(() => {
    void startStats(host);
  });

  onDestroy(() => {
    if (stream != null) void sq.stopStream(stream);
    un?.();
  });

  async function act(r: ContainerRow, action: string): Promise<void> {
    let confirm: string | undefined;
    if (action === "kill") {
      const c = await squirrel.confirm({ host, action: "container.kill", target: r.name, title: `Kill ${r.name}?`, detail: "Sends SIGKILL: no graceful shutdown." });
      if (!c) return;
      confirm = c.token;
    }
    try {
      await sq.action(host, r.name, action, { confirm });
      toast(`${action} ${r.name}`, "ok", 2500);
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
    reload();
  }

  async function remove(r: ContainerRow): Promise<void> {
    const anon = r.mounts.filter((m) => m.kind === "volume" && m.name && /^[0-9a-f]{64}$/.test(m.name)).length;
    const c = await squirrel.confirm({ host, action: "container.remove", target: r.name, title: `Remove container ${r.name}?`, detail: r.state === "running" ? "It is running and will be stopped first (forced)." : "Its writable layer is deleted. Named volumes are kept.", option: anon ? `Also remove its ${anon} anonymous volume(s)` : undefined });
    if (!c) return;
    try {
      await sq.remove(host, r.name, { volumes: c.option, force: r.state === "running", confirm: c.token });
      if (open === r.id) open = null;
      toast(`Removed ${r.name}`, "ok", 2500);
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
    reload();
  }

  async function rename(r: ContainerRow): Promise<void> {
    const name = prompt(`New name for ${r.name}`, r.name);
    if (!name || name === r.name) return;
    try {
      await sq.rename(host, r.name, name);
    } catch (e) {
      toast(errorText(e), "error");
    }
    reload();
  }

  function onKey(e: KeyboardEvent): void {
    if ((e.target as HTMLElement)?.tagName === "INPUT" && e.key !== "Escape" && e.key !== "ArrowDown") return;
    if (e.key === "ArrowDown" || e.key === "j") {
      cursor = moveIndex(cursor, 1, view.length);
      e.preventDefault();
    } else if (e.key === "ArrowUp" || e.key === "k") {
      cursor = moveIndex(cursor, -1, view.length);
      e.preventDefault();
    } else if (e.key === "Enter" && view[cursor]) {
      open = view[cursor].id;
    } else if (e.key === "Escape") {
      open = null;
    } else if (e.key === "/") {
      filterEl?.focus();
      e.preventDefault();
    }
  }

  const COLS: { key: keyof ContainerRow & string; label: string }[] = [
    { key: "name", label: "Name" },
    { key: "state", label: "State" },
    { key: "image", label: "Image" },
    { key: "uptime_s", label: "Up" },
  ];
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (table keyboard navigation) -->
<div class="wrap" role="region" aria-label="Containers" onkeydown={onKey} tabindex="-1">
  <div class="sq-toolbar">
    <input bind:this={filterEl} type="search" placeholder="Filter (/) — text or state:running, compose_project:shop" bind:value={filter} style="flex:1" aria-label="Filter containers" />
    <label><input type="checkbox" bind:checked={showAll} /> Stopped too</label>
  </div>
  <div class="scroll">
    <table class="sq-t">
      <thead>
        <tr>
          {#each COLS as c (c.key)}<th aria-sort={sortKey === c.key ? (dir === "asc" ? "ascending" : "descending") : "none"}><button class="th" onclick={() => sortBy(c.key)}>{c.label}{sortKey === c.key ? (dir === "asc" ? " ▲" : " ▼") : ""}</button></th>{/each}
          <th>CPU</th>
          <th>Mem</th>
          <th>Ports</th>
          <th>Restart</th>
          <th>Stack</th>
          <th></th>
        </tr>
      </thead>
      <tbody>
        {#each view as r, i (r.id)}
          {@const s = latest[r.id]}
          {@const tone = stateTone(r.state, r.health)}
          <tr class:cursor={i === cursor} class:sel={open === r.id} onclick={() => ((cursor = i), (open = r.id))}>
            <td class="mono"><span class="dot sq-tone-{tone}" aria-hidden="true"></span>{r.name}</td>
            <td><span class="sq-tone-{tone}">{r.state}</span>{#if r.health}<span class="sq-badge {r.health === 'healthy' ? 'ok' : r.health === 'unhealthy' ? 'bad' : 'warn'}">{r.health}</span>{/if}{#if r.exit_code != null && r.state !== "running"} <span class="faint small">({r.exit_code})</span>{/if}</td>
            <td class="mono small ell" title={r.image}>{r.image}</td>
            <td class="small">{r.uptime_s != null ? duration(r.uptime_s) : "—"}</td>
            <td class="small">{#key tick}{#if s}<MiniSpark values={series.cpu(r.id)} label="CPU {pct(s.cpu_percent)}" /> {pct(s.cpu_percent)}{/if}{/key}</td>
            <td class="small">{#key tick}{#if s}<MiniSpark values={series.mem(r.id)} label="Memory {bytes(s.mem_used)}" /> {bytes(s.mem_used)}{/if}{/key}</td>
            <td class="mono small">{r.ports.filter((p) => p.public_port).map((p) => `${p.public_port}→${p.private_port}`).join(", ")}</td>
            <td class="small">{r.restart_policy || "—"}</td>
            <td class="small">{r.compose_project ?? ""}</td>
            <td class="acts" onclick={(e) => e.stopPropagation()}>
              {#if r.state === "running"}
                <button class="ghost" disabled={squirrel.readOnly} onclick={() => act(r, "stop")} title="Stop">■</button>
                <button class="ghost" disabled={squirrel.readOnly} onclick={() => act(r, "restart")} title="Restart">↻</button>
                <button class="ghost" disabled={squirrel.readOnly} onclick={() => act(r, "pause")} title="Pause">❚❚</button>
                <button class="ghost" disabled={squirrel.readOnly} onclick={() => act(r, "kill")} title="Kill (confirm)">✖</button>
              {:else if r.state === "paused"}
                <button class="ghost" disabled={squirrel.readOnly} onclick={() => act(r, "unpause")} title="Unpause">▶</button>
              {:else}
                <button class="ghost" disabled={squirrel.readOnly} onclick={() => act(r, "start")} title="Start">▶</button>
              {/if}
              <button class="ghost" disabled={squirrel.readOnly} onclick={() => rename(r)} title="Rename">✎</button>
              <button class="ghost" disabled={squirrel.readOnly} onclick={() => remove(r)} title="Remove (confirm)">🗑</button>
            </td>
          </tr>
        {:else}
          <tr><td colspan="10" class="faint">No containers{filter ? " match the filter" : ""}.</td></tr>
        {/each}
      </tbody>
    </table>
  </div>
  {#if openRow}<ContainerDrawer row={openRow} onclose={() => (open = null)} onchanged={reload} />{/if}
</div>

<style>
  .wrap {
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
    outline: none;
  }
  .scroll {
    flex: 1;
    min-height: 120px;
    overflow: auto;
  }
  .dot {
    display: inline-block;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: currentColor;
    margin-right: 6px;
  }
  .ell {
    max-width: 180px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .small {
    font-size: 11px;
  }
  .acts {
    white-space: nowrap;
  }
  .acts button {
    min-height: 22px;
    padding: 0 5px;
  }
</style>
