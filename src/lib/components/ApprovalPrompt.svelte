<script lang="ts">
  import { onMount } from "svelte";
  import { api, inTauri, onMcpApproval, onMcpApprovalClosed, type McpApprovalRequest } from "../api";
  import { approvalReason } from "../approval";
  import { errorText } from "../state.svelte";

  // Answers `mcp://approval` events from the tool gateway. Requests queue;
  // the first one is shown. Approving covers this tool+device until idle
  // timeout (10 min) or project switch. Reusable by the chat panel.
  let queue = $state<{ id: number; request: McpApprovalRequest }[]>([]);
  const current = $derived(queue[0]);

  // The prompt stays until the gateway confirms the answer; a failed answer
  // is shown with a retry, since the waiting agent blocks until it arrives.
  let sending = $state(false);
  let failed = $state<string | null>(null);

  async function answer(approve: boolean): Promise<void> {
    const c = queue[0];
    if (!c || sending) return;
    sending = true;
    failed = null;
    try {
      await api.mcpAnswerApproval(c.id, approve);
      queue = queue.filter((q) => q.id !== c.id);
    } catch (e) {
      failed = errorText(e);
    } finally {
      sending = false;
    }
  }

  /** Give up on a request the gateway no longer accepts answers for. */
  function dismiss(): void {
    const c = queue[0];
    if (!c) return;
    queue = queue.filter((q) => q.id !== c.id);
    failed = null;
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Escape") void answer(false);
  }

  onMount(() => {
    if (!inTauri()) return;
    const offs: Promise<() => void>[] = [
      onMcpApproval((e) => (queue = [...queue, e])),
      onMcpApprovalClosed((id) => {
        if (queue[0]?.id === id) failed = null;
        queue = queue.filter((q) => q.id !== id);
      }),
    ];
    return () => offs.forEach((p) => void p.then((off) => off()));
  });
</script>

{#if current}
  {@const r = current.request}
  <!-- Claude Code runs ask per action (mn-claude permission tool), not per tool. -->
  {@const fromAgent = r.origin === "claude-code"}
  {@const why = approvalReason(r)}
  <div class="scrim" role="presentation">
    <div class="box" role="alertdialog" aria-label="Tool approval" tabindex="-1" onkeydown={onKey}>
      <h3>{fromAgent ? "Allow Claude Code to do this?" : r.safety === "actuating" ? "Allow hardware action?" : "Allow tool to change state?"}</h3>
      {#if why}<p class="why" role="note">{why}</p>{/if}
      <p class="small">
        <strong class="mono">{r.tool}</strong>{#if r.device} on <strong class="mono">{r.device}</strong>{/if}
        requested by <span class="mono">{r.origin}</span>.
      </p>
      <pre class="args mono">{r.summary}</pre>
      <p class="small">
        {#if fromAgent}
          Approval covers this one action only; the next one asks again.
        {:else}
          Approval covers this tool{r.device ? " and device" : ""} until 10 minutes idle or until you switch project.
        {/if}
        {#if queue.length > 1}{queue.length - 1} more waiting.{/if}
      </p>
      {#if failed}<p class="small err" role="alert">The answer did not reach the tool gateway: {failed}. Try again, or dismiss if the request has expired.</p>{/if}
      <div class="row end">
        {#if failed}<button class="ghost" onclick={dismiss} disabled={sending}>Dismiss</button>{/if}
        <!-- svelte-ignore a11y_autofocus -->
        <button class="ghost" autofocus onclick={() => void answer(false)} disabled={sending}>Deny</button>
        <button class="primary" onclick={() => void answer(true)} disabled={sending}>{sending ? "Sending…" : failed ? "Retry approve" : "Approve"}</button>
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
  .err {
    color: var(--err-fg);
  }
  .why {
    margin: 0;
    padding: 6px 8px;
    font-size: 13px;
    font-weight: 600;
    color: var(--warn-fg);
    background: var(--amber-dim);
    border: 1px solid color-mix(in srgb, var(--accent-2) 45%, transparent);
    border-radius: 6px;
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
