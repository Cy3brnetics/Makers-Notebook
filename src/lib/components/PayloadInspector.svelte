<script lang="ts">
  import { ai, blockItem, unblockAll } from "../ai.svelte";

  // Live preview of exactly what will be sent (via ai_preview -> mn-privacy).
  const p = $derived(ai.preview);
  const threadTokens = $derived(p?.thread_tokens ?? 0);
</script>

<div class="insp">
  <div class="head">
    <strong>Payload Inspector</strong>
    {#if p}
      <span class="faint">{p.payload.total_tokens} tokens of context{threadTokens ? ` + ~${threadTokens} history` : ""}</span>
      <span class="pill" class:cloud={p.dest_class === "cloud"}>{p.dest_class === "cloud" ? "goes to cloud" : "stays local"}</span>
    {/if}
    {#if ai.blocked.length}<button class="ghost" onclick={unblockAll}>Unblock all</button>{/if}
  </div>
  {#if ai.previewError}<div class="notice err">{ai.previewError}</div>{/if}
  {#if p}
    {#if p.cloud_block}
      <div class="notice warn">Cloud models are blocked for this request: {p.cloud_block}. Pick a local model or block those items.</div>
    {:else}
      <div class="faint small">Eligible for cloud models.</div>
    {/if}
    {#each p.payload.items as it (it.id)}
      <div class="item" class:blocked={!!it.blocked}>
        <div class="row">
          <span class="mono">{it.source ?? it.kind}</span>
          <span class="faint small">{it.kind}{it.start_line ? ` ${it.start_line}-${it.end_line}` : ""}</span>
          {#if it.local_only}<span class="pill">local only</span>{/if}
          <span class="spacer"></span>
          {#if it.blocked}
            <span class="bad small">{it.blocked.message}</span>
          {:else}
            <span class="faint small">~{it.tokens_estimate} tok</span>
            <button class="ghost" onclick={() => blockItem(it.id)} title="Exclude this item from the request">Block</button>
          {/if}
        </div>
        {#each it.findings as f (f.placeholder + f.line)}
          <div class="small warn-t">redacted {f.kind} at {f.line}:{f.column} as <span class="mono">{f.placeholder}</span></div>
        {/each}
        {#if !it.blocked}
          <pre class="mono prev">{it.content.slice(0, 600)}{it.content.length > 600 ? "\n…" : ""}</pre>
        {/if}
      </div>
    {:else}
      <div class="faint small">No context attached. Only your message is sent.</div>
    {/each}
  {/if}
</div>

<style>
  .insp {
    border: 1px solid var(--border);
    padding: 6px;
    margin-bottom: 6px;
    max-height: 260px;
    overflow: auto;
    font-size: 12px;
  }
  .head,
  .row {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .item {
    border-top: 1px solid var(--border);
    padding: 4px 0;
  }
  .item.blocked {
    opacity: 0.7;
  }
  .bad {
    color: var(--red);
  }
  .warn-t {
    color: var(--amber, #f59e0b);
  }
  .pill {
    border: 1px solid var(--border);
    padding: 0 6px;
    font-size: 11px;
  }
  .pill.cloud {
    color: var(--amber, #f59e0b);
  }
  .prev {
    margin: 2px 0 0;
    max-height: 70px;
    overflow: hidden;
    white-space: pre-wrap;
    color: var(--fg-faint);
  }
</style>
