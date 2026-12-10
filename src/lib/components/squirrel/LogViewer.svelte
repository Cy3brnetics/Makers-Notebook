<script lang="ts">
  // Logs: tail N, since, timestamps, follow (live), search with highlight,
  // download to a file chosen in a save dialog.
  import { onDestroy } from "svelte";
  import { save } from "@tauri-apps/plugin-dialog";
  import { sq, onSq, SQ_EVENTS } from "../../squirrel/api";
  import { LogBuffer, highlight } from "../../squirrel/logs";
  import type { LogLine } from "../../squirrel/types";
  import { errorText, toast } from "../../state.svelte";

  let { host, id, name }: { host: string; id: string; name: string } = $props();

  const buf = new LogBuffer(10000);
  let lines = $state<LogLine[]>([]);
  let tail = $state(500);
  let since = $state("");
  let timestamps = $state(true);
  let follow = $state(false);
  let search = $state("");
  let onlyMatches = $state(false);
  let stream: number | null = null;
  let box: HTMLDivElement | undefined = $state();
  let stick = true;
  let un: (() => void) | null = null;

  const shown = $derived(onlyMatches && search ? lines.filter((l) => l.text.toLowerCase().includes(search.toLowerCase())) : lines);
  const hits = $derived(search ? lines.filter((l) => l.text.toLowerCase().includes(search.toLowerCase())).length : 0);

  async function stopFollow(): Promise<void> {
    if (stream != null) await sq.stopStream(stream).catch(() => {});
    stream = null;
  }

  async function load(): Promise<void> {
    await stopFollow();
    buf.clear();
    try {
      if (follow) {
        if (!un) un = await onSq<{ stream: number; lines?: LogLine[]; done?: boolean; error?: string }>(SQ_EVENTS.logs, (p) => {
          if (p.stream !== stream) return;
          if (p.lines) {
            buf.push(p.lines);
            lines = [...buf.lines];
            scroll();
          }
          if (p.done) {
            follow = false;
            if (p.error) toast(p.error, "error");
          }
        });
        stream = (await sq.logsFollow(host, id, { tail, since: since || undefined, timestamps })).stream;
      } else {
        buf.push(await sq.logs(host, id, { tail, since: since || undefined, timestamps }));
        lines = [...buf.lines];
        scroll();
      }
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  function scroll(): void {
    if (!stick) return;
    requestAnimationFrame(() => box && (box.scrollTop = box.scrollHeight));
  }

  function onScroll(): void {
    if (box) stick = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  }

  async function download(): Promise<void> {
    const path = await save({ defaultPath: `${name}.log`, filters: [{ name: "Log", extensions: ["log", "txt"] }] });
    if (!path) return;
    try {
      const r = await sq.logsDownload(host, id, path, { since: since || undefined, timestamps, overwrite: true });
      toast(`Saved ${r.lines} lines to ${r.path}`, "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  $effect(() => {
    void id;
    void host;
    void load();
  });

  onDestroy(() => {
    void stopFollow();
    un?.();
  });
</script>

<div class="logs">
  <div class="sq-toolbar">
    <label title="Lines from the end">Tail <input type="number" min="0" max="100000" bind:value={tail} style="width:76px" /></label>
    <label title="Unix seconds, 10m, 2h or an RFC 3339 time">Since <input type="text" placeholder="10m" bind:value={since} style="width:72px" /></label>
    <label><input type="checkbox" bind:checked={timestamps} /> Times</label>
    <label><input type="checkbox" bind:checked={follow} onchange={load} /> Follow</label>
    <button onclick={load}>Reload</button>
    <span class="spacer"></span>
    <input type="search" placeholder="Search" bind:value={search} style="width:140px" aria-label="Search logs" />
    {#if search}<span class="faint small">{hits} hits</span>{/if}
    <label title="Show only matching lines"><input type="checkbox" bind:checked={onlyMatches} /> Only</label>
    <button class="ghost" onclick={download} title="Save logs to a file">Download</button>
  </div>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex (scrollable log must be keyboard-focusable) -->
  <div class="out mono" bind:this={box} onscroll={onScroll} tabindex="0" role="log" aria-label="Logs of {name}">
    {#each shown as l, i (i)}
      <div class="line" class:err={l.stream === "stderr"}>{#if timestamps && l.ts}<span class="ts">{l.ts.slice(0, 23).replace("T", " ")}</span> {/if}{#each highlight(l.text, search) as seg, j (j)}{#if seg.hit}<mark>{seg.text}</mark>{:else}{seg.text}{/if}{/each}</div>
    {:else}
      <div class="faint">No log lines.</div>
    {/each}
  </div>
</div>

<style>
  .logs {
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
  }
  .out {
    flex: 1;
    min-height: 180px;
    overflow: auto;
    background: var(--term-bg, var(--bg));
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px 6px;
    font-size: 11.5px;
    white-space: pre-wrap;
    word-break: break-all;
  }
  .line.err {
    color: var(--warn-fg);
  }
  .ts {
    color: var(--fg-faint);
  }
  mark {
    background: var(--amber-dim);
    color: var(--fg);
    outline: 1px solid var(--accent-2);
  }
  .small {
    font-size: 11px;
  }
</style>
