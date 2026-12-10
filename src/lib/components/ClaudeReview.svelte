<script lang="ts">
  import { claudeApi, type ReviewFile, type ReviewFileDetail, type RunDiff, type RunRecord } from "../claudeapi";
  import { kindMark, rejectAllSummary, rejectBlocked, reviewStateLabel, reviewTotals, toFileDiff } from "../claude";
  import { announceRestored } from "../claude.svelte";
  import { editorIsDirty, errorText, openFile, openSingleton, toast } from "../state.svelte";
  import DiffView from "./DiffView.svelte";
  import ClaudeVerify from "./ClaudeVerify.svelte";

  // Self-hosting roadmap S3: review of one finished run. The list is what
  // differs from the baseline recorded before the run (however it was
  // changed), not the project's uncommitted work. Rejecting puts the
  // pre-run content back through `claude_run_reject`, which refuses when a
  // later edit is in the way; accepting only marks a change as reviewed.
  let { run }: { run: RunRecord } = $props();

  let diff = $state<RunDiff | null>(null);
  let problem = $state("");
  /** Why the review is unavailable (baseline dropped, or never recorded). */
  let unavailable = $state("");
  let details = $state<Record<string, ReviewFileDetail>>({});
  let refused = $state<Record<string, string>>({});
  let busy = $state(false);
  let loaded = "";

  const tracked = $derived(run.changed !== null && run.changed !== undefined);
  const totals = $derived(reviewTotals(diff?.files ?? []));

  async function load(id: string): Promise<void> {
    problem = "";
    unavailable = "";
    try {
      const next = await claudeApi.runDiff(id);
      if (id !== run.id) return;
      diff = next;
    } catch (e) {
      if (id !== run.id) return;
      diff = null;
      unavailable = errorText(e);
    }
  }

  // A different run, or this run just finished: start over.
  $effect(() => {
    const key = `${run.id}:${run.status}:${run.changed ?? ""}`;
    if (key === loaded) return;
    loaded = key;
    diff = null;
    details = {};
    refused = {};
    problem = "";
    unavailable = "";
    if (run.status !== "running" && tracked) void load(run.id);
  });

  function place(f: ReviewFileDetail): void {
    if (details[f.path]) details[f.path] = f;
    if (diff) diff.files = diff.files.map((x) => (x.path === f.path ? f : x));
  }

  async function toggle(f: ReviewFile): Promise<void> {
    if (details[f.path]) {
      const { [f.path]: _closed, ...rest } = details;
      details = rest;
      return;
    }
    try {
      details[f.path] = await claudeApi.runFile(run.id, f.path);
    } catch (e) {
      problem = errorText(e);
    }
  }

  async function reject(f: ReviewFile, hunks: number[] | null): Promise<void> {
    const blocked = rejectBlocked(f, editorIsDirty(f.path));
    if (blocked) {
      refused[f.path] = blocked;
      return;
    }
    busy = true;
    try {
      const next = await claudeApi.runReject(run.id, f.path, hunks);
      const { [f.path]: _cleared, ...rest } = refused;
      refused = rest;
      place(next);
      announceRestored([f.path]);
    } catch (e) {
      // Refused: nothing was written. Show why next to the file.
      refused[f.path] = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function accept(f: ReviewFile, hunks: number[] | null, on: boolean): Promise<void> {
    try {
      await claudeApi.runAccept(run.id, f.path, hunks, on);
      const next = await claudeApi.runFile(run.id, f.path);
      place(next);
    } catch (e) {
      problem = errorText(e);
    }
  }

  async function acceptAll(): Promise<void> {
    try {
      await claudeApi.runAccept(run.id, null, null, true);
      details = {};
      await load(run.id);
    } catch (e) {
      problem = errorText(e);
    }
  }

  async function rejectAll(): Promise<void> {
    if (!diff) return;
    const unsaved = diff.files.filter((f) => f.state !== "rejected" && editorIsDirty(f.path)).map((f) => f.path);
    if (unsaved.length) {
      problem = `Unsaved edits in an editor: ${unsaved.join(", ")}. Save or discard them first so nothing is overwritten.`;
      return;
    }
    if (!confirm(`Put back ${totals.rejectable} ${totals.rejectable === 1 ? "file" : "files"} to the state before this run? Files edited since in the same places are left alone.`)) return;
    busy = true;
    problem = "";
    try {
      const out = await claudeApi.runRejectAll(run.id);
      refused = Object.fromEntries(out.refused.map((r) => [r.path, r.reason]));
      details = {};
      announceRestored(out.rejected);
      toast(rejectAllSummary(out.rejected.length, out.refused.length), out.refused.length ? "info" : "ok");
      await load(run.id);
    } catch (e) {
      problem = errorText(e);
    } finally {
      busy = false;
    }
  }
</script>

{#if run.status !== "running"}
  <!-- S4: the evidence next to the changes: did the project's checks pass after this run? -->
  <ClaudeVerify {run} />
  <div class="review">
    {#if !tracked || unavailable}
      <!-- No baseline (an older run, or its baseline was dropped): what the edit tools reported, as before. -->
      <div class="head">
        <span class="faint">
          {#if unavailable}{unavailable}{:else}No baseline was recorded for this run, so its changes cannot be separated from other uncommitted work.{/if}
        </span>
        <span class="spacer"></span>
        <button class="ghost" onclick={() => openSingleton("vcs")} title="All uncommitted changes, in the version-control column">Version control</button>
      </div>
      {#each run.files as f (f)}
        <button class="ghost path mono" onclick={() => openFile(f)} title="Open {f} in an editor column">{f}</button>
      {/each}
    {:else if !diff}
      <div class="faint">Working out what this run changed…</div>
    {:else if diff.files.length === 0}
      <div class="faint">This run changed no files.</div>
    {:else}
      <div class="head">
        <strong>Review changes</strong>
        <span>{totals.files} {totals.files === 1 ? "file" : "files"}</span>
        <span class="add mono">+{totals.added}</span>
        <span class="rem mono">−{totals.removed}</span>
        <span class="spacer"></span>
        <button class="ghost" onclick={acceptAll} title="Mark every change of this run as reviewed and kept">Accept all</button>
        <button class="warn" onclick={rejectAll} disabled={busy || totals.rejectable === 0} title="Put every file back to its state before this run">Reject all</button>
      </div>
      <p class="faint small lead">
        Only what this run changed, whatever else is uncommitted. Rejecting puts back the content from before the run; accepting only marks a change as reviewed.
        {#if diff.truncated}More files changed than are listed here.{/if}
      </p>
      {#if problem}<div class="refusal" role="alert">{problem}</div>{/if}
      {#each diff.files as f (f.path)}
        {@const label = reviewStateLabel(f)}
        {@const open = details[f.path]}
        <div class="file" class:done={f.state === "rejected"}>
          <div class="frow">
            <button class="ghost twist" onclick={() => toggle(f)} aria-expanded={!!open} aria-label="{open ? 'Hide' : 'Show'} the diff of {f.path}">{open ? "▾" : "▸"}</button>
            <span class="kind mono {f.kind}" title={f.kind}>{kindMark(f.kind)}</span>
            <button class="ghost path mono" onclick={() => toggle(f)} title="Show what this run changed in {f.path}">{f.path}</button>
            <span class="add mono">+{f.added}</span>
            <span class="rem mono">−{f.removed}</span>
            {#if label}<span class="chip" class:warned={f.edited || !f.restorable}>{label}</span>{/if}
            <span class="spacer"></span>
            {#if f.kind !== "deleted" || f.state === "rejected"}
              <button class="ghost" onclick={() => openFile(f.path)} title="Open {f.path} in an editor column">Open</button>
            {/if}
            <button class="ghost" class:on={f.accepted} onclick={() => accept(f, null, !f.accepted)} disabled={f.state === "rejected"} title="Mark this file as reviewed and kept (changes nothing on disk)">
              {f.accepted ? "Accepted" : "Accept"}
            </button>
            <button
              class="ghost"
              onclick={() => reject(f, null)}
              disabled={busy || f.state === "rejected" || !f.restorable}
              title={f.kind === "added" ? "Remove this file: the run created it" : f.kind === "deleted" ? "Restore this file: the run deleted it" : "Put this file back as it was before the run"}
            >
              Reject
            </button>
          </div>
          {#if refused[f.path]}<div class="refusal" role="alert">{refused[f.path]}</div>{/if}
          {#if f.problem && (open || !f.restorable)}<div class="faint small why">{f.problem}</div>{/if}
          {#if open && open.diff.length}
            <DiffView diff={toFileDiff(open)}>
              {#snippet hunkAction(_f, hi)}
                {@const h = open.diff[hi]}
                {#if h.state === "rejected"}
                  <span class="chip">rejected</span>
                {:else}
                  {#if h.state === "edited"}<span class="chip warned" title="These lines were edited after the run ended; rejecting would overwrite that edit, so it is refused">edited since</span>{/if}
                  <button class="ghost" class:on={h.accepted} onclick={() => accept(f, [h.index], !h.accepted)}>{h.accepted ? "Accepted" : "Accept"}</button>
                  <button class="ghost" onclick={() => reject(f, [h.index])} disabled={busy} title="Put back the lines from before the run">Reject</button>
                {/if}
              {/snippet}
            </DiffView>
          {:else if open && !f.problem}
            <div class="faint small why">{f.kind === "added" ? "An empty file." : f.kind === "deleted" ? "The deleted file was empty." : "No line changes."}</div>
          {/if}
        </div>
      {/each}
    {/if}
  </div>
{/if}

<style>
  .review {
    margin-top: 8px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 12px;
  }
  .head,
  .frow {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .frow {
    gap: 6px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .lead {
    margin: 2px 0 4px;
    line-height: 1.45;
  }
  .file {
    border-top: 1px solid var(--border);
    padding: 2px 0;
  }
  .file.done .path {
    color: var(--fg-dim);
    text-decoration: line-through;
  }
  .frow button {
    min-height: 0;
    padding: 2px 6px;
    font-size: 12px;
    flex: none;
  }
  .twist {
    width: 1.6em;
    color: var(--fg-dim);
  }
  button.path {
    flex: 0 1 auto;
    min-width: 0;
    justify-content: flex-start;
    text-align: left;
    min-height: 0;
    padding: 2px 4px;
    font-size: 12px;
    color: var(--accent);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .kind {
    flex: none;
    width: 1.2em;
    text-align: center;
    color: var(--fg-dim);
  }
  .kind.added,
  .add {
    color: var(--green);
  }
  .kind.deleted,
  .rem {
    color: var(--red);
  }
  .add,
  .rem {
    flex: none;
  }
  .chip {
    flex: none;
    padding: 0 6px;
    font-size: 11px;
    color: var(--fg-dim);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    white-space: nowrap;
  }
  .chip.warned {
    color: var(--warn-fg);
    background: var(--amber-dim);
    border-color: transparent;
  }
  button.on {
    color: var(--green);
  }
  .refusal {
    margin: 2px 0 4px;
    padding: 4px 8px;
    line-height: 1.45;
    color: var(--err-fg);
    background: color-mix(in srgb, var(--red) 12%, transparent);
    border: 1px solid color-mix(in srgb, var(--red) 55%, var(--border));
    border-radius: var(--radius);
    word-break: break-word;
  }
  .why {
    margin: 2px 0 4px 2.2em;
    line-height: 1.45;
  }
  .review :global(.dfile) {
    margin: 4px 0 8px;
  }
  .review :global(.hact) {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .review :global(.hact button) {
    min-height: 0;
    padding: 0 6px;
    font-size: 11px;
  }
</style>
