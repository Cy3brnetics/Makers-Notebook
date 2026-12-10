<script lang="ts">
  import { aiApi } from "../aiapi";
  import { api, type FileDiff } from "../api";
  import type { Proposal } from "../codefence";
  import { applyHunks, makeHunks, type Hunk } from "../hunks";
  import { assist, refreshSandbox } from "../assist.svelte";
  import { editorIsDirty, errorText, toast } from "../state.svelte";
  import DiffView from "./DiffView.svelte";

  // Inline reviewer for one proposed file: diff vs the current file, per-hunk Accept / Reject.
  // Writes go through ai_apply_write (atomic save path; refuses encrypted notes and privacy-denied paths).
  // `staged`: the proposal comes from the AI sandbox (merge inspector); applying or rejecting removes it there.
  // `threadId`: the chat the proposal came from (provenance: signed as that model when its lines are applied).
  let { proposal, staged = false, threadId = null, ondone }: { proposal: Proposal; staged?: boolean; threadId?: string | null; ondone?: () => void } = $props();

  let open = $state(false);
  let oldText = $state("");
  let hunks = $state<Hunk[]>([]);
  let decided = $state<Record<number, "accept" | "reject" | undefined>>({});
  let problem = $state<string | null>(null);
  let applied = $state(false);
  let isNew = $state(false);

  async function load(): Promise<void> {
    problem = null;
    try {
      const f = await api.readFile(proposal.path).catch((e) => {
        if (/No such file|not found|os error 2/i.test(errorText(e))) return null;
        throw e;
      });
      if (f && f.kind === "EncryptedNote") throw new Error("This note is encrypted: AI changes are never applied to encrypted notes.");
      if (f && f.text === null) throw new Error("This is not a text file.");
      isNew = !f;
      oldText = f?.text ?? "";
      hunks = makeHunks(oldText, proposal.content);
      decided = {};
      open = true;
    } catch (e) {
      problem = errorText(e);
    }
  }

  const diff = $derived<FileDiff[]>([
    {
      path: proposal.path + (isNew ? " (new file)" : ""),
      old_path: null,
      binary: false,
      added: hunks.reduce((n, h) => n + h.newLines.length, 0),
      removed: hunks.reduce((n, h) => n + h.oldLines.length, 0),
      hunks: hunks.map((h) => {
        let o = h.oldStart + 1;
        const lines = [
          ...h.before.map((t, i) => ({ kind: "context" as const, old: o - h.before.length + i, new: null, text: t })),
          ...h.oldLines.map((t, i) => ({ kind: "remove" as const, old: o + i, new: null, text: t })),
          ...h.newLines.map((t) => ({ kind: "add" as const, old: null, new: null, text: t })),
          ...h.after.map((t, i) => ({ kind: "context" as const, old: o + h.oldLines.length + i, new: null, text: t })),
        ];
        o = 0;
        return { header: `@@ line ${h.oldStart + 1}, -${h.oldLines.length} +${h.newLines.length}`, lines };
      }),
    },
  ]);

  async function apply(ids: Set<number>): Promise<void> {
    if (editorIsDirty(proposal.path)) {
      problem = "This file has unsaved edits in an editor. Save or discard them first so nothing is overwritten.";
      return;
    }
    try {
      const current = await api.readFile(proposal.path).catch(() => null);
      if (current && current.text !== null && current.text !== oldText) {
        problem = "The file changed on disk since this diff was computed. Reload the review.";
        return;
      }
      await aiApi.applyWrite(proposal.path, applyHunks(oldText, proposal.content, hunks, ids), staged ? { kind: "staged" } : threadId ? { kind: "chat", thread_id: threadId } : null);
      applied = true;
      if (staged) await leaveSandbox();
      window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: proposal.path, from: "ai" } }));
      toast(`Applied ${ids.size} change${ids.size === 1 ? "" : "s"} to ${proposal.path}`, "ok");
    } catch (e) {
      problem = errorText(e);
    }
  }

  /** Sandbox mode: keep the whole proposal outside the project until it is merged. */
  async function stage(): Promise<void> {
    problem = null;
    try {
      await aiApi.sandboxStage(proposal.path, proposal.content, threadId);
      stagedNow = true;
      await refreshSandbox();
      toast(`Staged ${proposal.path} in the sandbox. Nothing in the project changed.`, "ok");
    } catch (e) {
      problem = errorText(e);
    }
  }

  async function leaveSandbox(): Promise<void> {
    await aiApi.sandboxDrop(proposal.path).catch(() => undefined);
    await refreshSandbox();
    ondone?.();
  }

  let stagedNow = $state(false);

  const accepted = $derived(new Set(hunks.filter((h) => decided[h.id] === "accept").map((h) => h.id)));
  const pending = $derived(hunks.filter((h) => !decided[h.id]).length);
</script>

<div class="rev">
  <div class="bar">
    <span class="mono">{proposal.path}</span>
    {#if applied}
      <span class="ok">applied</span>
    {:else if stagedNow}
      <span class="ok">staged in sandbox</span>
    {:else if !open}
      {#if assist.sandbox && !staged}<button class="ghost" onclick={stage} title="Keep this proposal outside the project until you merge it">Stage in sandbox</button>{/if}
      {#if staged}<button class="ghost" onclick={leaveSandbox} title="Remove this file from the sandbox without applying it">Discard</button>{/if}
      <button class="ghost" onclick={load}>{staged ? "Merge…" : "Review changes"}</button>
    {:else}
      <button class="ghost" onclick={() => (open = false)}>Hide</button>
    {/if}
  </div>
  {#if problem}<div class="notice err">{problem}</div>{/if}
  {#if open && !applied}
    {#if !hunks.length}
      <p class="faint small">Identical to the current file.</p>
    {:else}
      <DiffView {diff}>
        {#snippet hunkAction(_f, hi)}
          {@const h = hunks[hi]}
          <button class="ghost" class:on={decided[h.id] === "accept"} onclick={() => (decided[h.id] = "accept")}>Accept</button>
          <button class="ghost" class:on={decided[h.id] === "reject"} onclick={() => (decided[h.id] = "reject")}>Reject</button>
        {/snippet}
      </DiffView>
      <div class="actions">
        <button class="ghost" onclick={() => (decided = Object.fromEntries(hunks.map((h) => [h.id, "accept"])))}>Accept all</button>
        <button class="ghost" onclick={() => (decided = Object.fromEntries(hunks.map((h) => [h.id, "reject"])))}>Reject all</button>
        <span class="spacer"></span>
        <span class="faint small">{accepted.size} accepted, {pending} undecided</span>
        <button disabled={!accepted.size} onclick={() => apply(accepted)}>Apply {accepted.size} accepted</button>
      </div>
    {/if}
  {/if}
</div>

<style>
  .rev {
    margin: 6px 0;
    border: 1px solid var(--border);
    padding: 6px;
  }
  .bar,
  .actions {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .bar {
    justify-content: space-between;
  }
  .actions {
    margin-top: 6px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .ok {
    color: var(--green);
  }
  button.on {
    color: var(--amber, #f59e0b);
  }
</style>
