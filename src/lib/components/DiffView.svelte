<script lang="ts">
  import type { Snippet } from "svelte";
  import type { FileDiff } from "../api";
  // `hunkAction` renders per-hunk controls (the AI diff reviewer's Accept / Reject).
  let { diff, empty = "No changes.", hunkAction }: { diff: FileDiff[]; empty?: string; hunkAction?: Snippet<[number, number]> } = $props();
</script>

{#if !diff.length}<p class="faint small">{empty}</p>{/if}
{#each diff as f (f.path)}
  <div class="dfile">
    <div class="dhead mono">{f.old_path ? `${f.old_path} → ` : ""}{f.path} <span class="add">+{f.added}</span> <span class="rem">−{f.removed}</span></div>
    {#if f.binary}<p class="faint small">Binary file.</p>{/if}
    {#each f.hunks as h, hi (hi)}
      <div class="hunk mono faint">{h.header}{#if hunkAction}<span class="hact">{@render hunkAction(0, hi)}</span>{/if}</div>
      {#each h.lines as l, li (li)}
        <div class="dl mono {l.kind}"><span class="no">{l.old ?? ""}</span><span class="no">{l.new ?? ""}</span><span class="tx">{l.kind === "add" ? "+" : l.kind === "remove" ? "−" : " "}{l.text}</span></div>
      {/each}
    {/each}
  </div>
{/each}

<style>
  .small {
    font-size: 11px;
  }
  .dfile {
    margin-bottom: 10px;
    border: 1px solid var(--border);
  }
  .dhead {
    padding: 4px 8px;
    background: var(--panel-2);
    font-size: 12px;
  }
  .add {
    color: var(--green);
  }
  .rem {
    color: var(--red);
  }
  .hunk {
    padding: 2px 8px;
    font-size: 11px;
    background: var(--panel);
  }
  .hact {
    float: right;
  }
  .dl {
    display: flex;
    font-size: 12px;
    white-space: pre;
  }
  .dl.add {
    background: rgba(16, 185, 129, 0.12);
  }
  .dl.remove {
    background: rgba(239, 68, 68, 0.12);
  }
  .no {
    width: 36px;
    flex: none;
    text-align: right;
    padding-right: 6px;
    color: var(--fg-faint);
  }
  .tx {
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
