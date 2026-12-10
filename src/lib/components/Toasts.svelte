<script lang="ts">
  import { app } from "../state.svelte";
</script>

<div class="toasts" role="status" aria-live="polite">
  {#each app.toasts as t (t.id)}
    <div class="toast {t.kind}">{t.text}</div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    right: 14px;
    bottom: 34px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    z-index: 60;
    max-width: 420px;
  }
  .toast {
    padding: 8px 12px;
    border-radius: 8px;
    background: var(--panel-2);
    border: 1px solid var(--border-strong);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5);
    font-size: 12px;
    overflow-wrap: anywhere;
  }
  .toast.ok {
    border-color: rgba(16, 185, 129, 0.5);
    color: var(--ok-fg);
  }
  .toast.error {
    border-color: rgba(239, 68, 68, 0.6);
    color: var(--err-fg);
  }
</style>
