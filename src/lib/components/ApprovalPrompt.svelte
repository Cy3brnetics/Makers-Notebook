<script lang="ts">
  import { onMount } from "svelte";
  import { api, inTauri, onMcpApproval, onMcpApprovalClosed, type McpApprovalRequest } from "../api";

  // Answers `mcp://approval` events from the tool gateway. Requests queue;
  // the first one is shown. Approving covers this tool+device until idle
  // timeout (10 min) or project switch. Reusable by the chat panel.
  let queue = $state<{ id: number; request: McpApprovalRequest }[]>([]);
  const current = $derived(queue[0]);

  function answer(approve: boolean): void {
    const c = queue[0];
    if (!c) return;
    queue = queue.slice(1);
    void api.mcpAnswerApproval(c.id, approve);
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Escape") answer(false);
  }

  onMount(() => {
    if (!inTauri()) return;
    const offs: Promise<() => void>[] = [
      onMcpApproval((e) => (queue = [...queue, e])),
      onMcpApprovalClosed((id) => (queue = queue.filter((q) => q.id !== id))),
    ];
    return () => offs.forEach((p) => void p.then((off) => off()));
  });
</script>

{#if current}
  {@const r = current.request}
  <div class="scrim" role="presentation">
    <div class="box" role="alertdialog" aria-label="Tool approval" tabindex="-1" onkeydown={onKey}>
      <h3>{r.safety === "actuating" ? "Allow hardware action?" : "Allow tool to change state?"}</h3>
      <p class="small">
        <strong class="mono">{r.tool}</strong>{#if r.device} on <strong class="mono">{r.device}</strong>{/if}
        requested by <span class="mono">{r.origin}</span>.
      </p>
      <pre class="args mono">{r.summary}</pre>
      <p class="small">
        Approval covers this tool{r.device ? " and device" : ""} until 10 minutes idle or until you switch project.
        {#if queue.length > 1}{queue.length - 1} more waiting.{/if}
      </p>
      <div class="row end">
        <!-- svelte-ignore a11y_autofocus -->
        <button class="ghost" autofocus onclick={() => answer(false)}>Deny</button>
        <button class="primary" onclick={() => answer(true)}>Approve</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.6);
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 14vh;
    z-index: 70;
  }
  .box {
    width: min(460px, 92vw);
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 14px 16px;
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: 10px;
    box-shadow: 0 20px 60px rgba(0, 0, 0, 0.6);
  }
  h3 {
    margin: 0;
    color: var(--amber);
    font-size: 14px;
  }
  .small {
    font-size: 12px;
    margin: 0;
    color: var(--fg-dim);
  }
  .args {
    margin: 0;
    padding: 8px;
    font-size: 11px;
    max-height: 120px;
    overflow: auto;
    white-space: pre-wrap;
    word-break: break-all;
    border: 1px solid var(--border-strong);
    border-radius: 6px;
  }
  .row {
    display: flex;
    gap: 8px;
  }
  .end {
    justify-content: flex-end;
  }
</style>
