<script lang="ts">
  import { containersApi, runtimeLine, type RuntimeStatus } from "../../containersapi";
  import { errorText, toast } from "../../state.svelte";

  // docker/podman status for the sandbox and the templates (Settings, AI controls).
  let st = $state<RuntimeStatus | null>(null);
  let problem = $state<string | null>(null);
  async function refresh(fresh = false): Promise<void> {
    problem = null;
    try {
      st = await containersApi.runtime(fresh);
    } catch (e) {
      problem = errorText(e);
    }
  }
  async function cleanup(): Promise<void> {
    try {
      const n = await containersApi.cleanup();
      toast(n.length ? `Removed ${n.length} leftover sandbox container(s).` : "No leftover sandbox containers.", "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }
  $effect(() => {
    void refresh();
  });
</script>

<div class="rt">
  <span class="dot" class:ok={st?.status === "ready"} class:bad={st && st.status !== "ready"}></span>
  <span class="small">Container runtime: {problem ?? runtimeLine(st)}</span>
  <button class="ghost small" onclick={() => refresh(true)}>Check again</button>
  {#if st?.status === "ready"}<button class="ghost small" onclick={cleanup} title="Remove sandbox containers past their deadline">Clean up</button>{/if}
</div>
<p class="hint">AI-written checks and scripts run in a disposable Wolfi container (no network unless approved, read-only, nonroot). Changes come back for review; the project is never written directly.</p>

<style>
  .rt { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--faint, #888); }
  .dot.ok { background: var(--ok-fg, #3a3); }
  .dot.bad { background: var(--warn-fg, #c80); }
</style>
