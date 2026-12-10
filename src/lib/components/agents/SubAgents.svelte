<script lang="ts">
  // "Sub-agents" for a chat thread: what the `delegate` tool started in it
  // (counts, tokens by class, cloud spend), from the per-thread ledger.
  // Hidden until the thread has delegated something.
  import { agentsApi } from "../../agents/api";
  import { ledgerParts } from "../../agents/ledger";
  import type { LedgerView } from "../../agents/types";
  import { inTauri } from "../../api";

  let { threadId, busy = false }: { threadId: string | null; busy?: boolean } = $props();

  let view = $state<LedgerView | null>(null);
  const parts = $derived(view ? ledgerParts(view) : []);

  async function load(id: string): Promise<void> {
    try {
      view = await agentsApi.delegateLedger(id);
    } catch {
      // No ledger yet (or not in the desktop app): nothing to show.
      view = null;
    }
  }

  // Reload when the thread changes and after each turn ends.
  $effect(() => {
    const id = threadId;
    if (busy || !id || !inTauri()) {
      if (!id) view = null;
      return;
    }
    void load(id);
  });
</script>

{#if parts.length}
  <details class="subagents">
    <summary class="faint small">Sub-agents: {parts[0]}{view?.running ? ` · ${view.running} running` : ""}</summary>
    <div class="small parts">
      {#each parts.slice(1) as p (p)}<span>{p}</span>{/each}
    </div>
    {#if view?.line}<div class="faint small mono line">{view.line}</div>{/if}
  </details>
{/if}

<style>
  .subagents {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 2px 8px;
    margin: 4px 0;
    min-width: 0;
  }
  .subagents summary {
    cursor: pointer;
  }
  .parts {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 10px;
    padding: 2px 0;
  }
  .line {
    overflow-wrap: anywhere;
  }
  .small {
    font-size: 11px;
  }
</style>
