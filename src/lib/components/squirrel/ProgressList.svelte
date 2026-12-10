<script lang="ts">
  // Running and finished jobs (compose, pull, build, backup, restore).
  import { squirrel } from "../../squirrel/store.svelte";
  import { bytes } from "../../squirrel/format";
  let open = $state<number | null>(null);
</script>

{#if squirrel.progress.length}
  <div class="jobs" aria-label="Jobs">
    {#each squirrel.progress as p (p.stream)}
      <div class="job">
        <button class="ghost head" onclick={() => (open = open === p.stream ? null : p.stream)} aria-expanded={open === p.stream}>
          <span class:ok={p.done && p.ok} class:bad={p.done && !p.ok} class:amber={!p.done}>{p.done ? (p.ok ? "done" : "failed") : "running"}</span>
          <span class="mono">{p.label}</span>
          {#if p.bytes}<span class="faint">{bytes(p.bytes)}</span>{/if}
          {#if p.message}<span class="err">{p.message}</span>{/if}
        </button>
        {#if open === p.stream}<pre class="mono out">{p.lines.join("\n") || "(no output yet)"}</pre>{/if}
      </div>
    {/each}
    <button class="ghost clear" onclick={() => (squirrel.progress = squirrel.progress.filter((p) => !p.done))}>Clear finished</button>
  </div>
{/if}

<style>
  .jobs {
    border-top: 1px solid var(--border);
    padding: 4px 8px;
    max-height: 30%;
    overflow: auto;
    font-size: 11px;
    background: var(--panel);
  }
  .head {
    display: flex;
    gap: 8px;
    min-height: 22px;
    width: 100%;
    justify-content: flex-start;
  }
  .out {
    margin: 2px 0 6px;
    max-height: 200px;
    overflow: auto;
    white-space: pre-wrap;
    background: var(--term-bg, var(--bg));
    padding: 4px 6px;
    border-radius: var(--radius);
  }
  .err {
    color: var(--err-fg);
  }
  .clear {
    min-height: 20px;
    font-size: 11px;
  }
</style>
