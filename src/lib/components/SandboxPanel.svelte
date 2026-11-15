<script lang="ts">
  import { aiApi } from "../aiapi";
  import { assist, discardSandbox, refreshSandbox } from "../assist.svelte";
  import type { Proposal } from "../codefence";
  import { errorText } from "../state.svelte";
  import DiffReview from "./DiffReview.svelte";

  // Merge inspector for the AI sandbox: each staged file is diffed against the
  // working file and merged hunk by hunk through the normal apply path.
  let proposals = $state<Record<string, Proposal>>({});
  let problem = $state<string | null>(null);

  $effect(() => {
    const paths = assist.staged.map((e) => `${e.path}@${e.staged_ms}`).join("|");
    void paths;
    void (async () => {
      const next: Record<string, Proposal> = {};
      problem = null;
      for (const [i, e] of assist.staged.entries()) {
        try {
          next[e.path] = { path: e.path, lang: "", content: await aiApi.sandboxRead(e.path), index: i };
        } catch (err) {
          problem = errorText(err);
        }
      }
      proposals = next;
    })();
  });

  const ago = (ms: number): string => {
    const m = Math.round((Date.now() - ms) / 60000);
    return m < 1 ? "just now" : m < 60 ? `${m} min ago` : m < 1440 ? `${Math.round(m / 60)} h ago` : `${Math.round(m / 1440)} d ago`;
  };
</script>

<div class="sb">
  <div class="head">
    <strong>AI sandbox</strong>
    <span class="faint small">{assist.staged.length} staged file{assist.staged.length === 1 ? "" : "s"}, kept outside the project until merged</span>
    <span class="spacer"></span>
    <button class="ghost" onclick={refreshSandbox}>Refresh</button>
    <button class="ghost" onclick={() => confirm(`Discard all ${assist.staged.length} staged AI changes?`) && discardSandbox()} disabled={!assist.staged.length}>Discard all</button>
  </div>
  {#if problem}<div class="notice err">{problem}</div>{/if}
  {#each assist.staged as e (e.path + e.staged_ms)}
    <div class="faint small">
      staged {ago(e.staged_ms)}{e.new_file ? " · new file" : ""}
      {#if e.base_changed}<span class="warn-t"> · the working file changed since this was staged: the diff below is against the current file</span>{/if}
    </div>
    {#if proposals[e.path]}<DiffReview proposal={proposals[e.path]} staged ondone={refreshSandbox} />{/if}
  {:else}
    <div class="faint small">Nothing staged. With Sandbox on, "Stage in sandbox" on an AI proposal puts it here.</div>
  {/each}
</div>

<style>
  .sb {
    border-bottom: 1px solid var(--border);
    padding: 6px 8px;
    max-height: 50%;
    overflow: auto;
  }
  .head {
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
  .warn-t {
    color: var(--amber);
  }
</style>
