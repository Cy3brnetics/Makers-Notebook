<script lang="ts">
  import { onMount } from "svelte";
  import { api, type Task } from "../api";
  import { app, errorText, openFile, toast , closeColumn } from "../state.svelte";
  import { matchesWho, workTag, WORK_BADGE, type WhoFilter } from "../worktags";

  let { index }: { index: number } = $props();

  let tasks = $state<Task[]>([]);
  let loading = $state(true);
  let showDone = $state(false);
  let tag = $state("");
  // `@manual` (a person must do it) / `@ai` (the AI may do it), or @who(…).
  let who = $state<WhoFilter>("any");

  const today = new Date().toISOString().slice(0, 10);

  const tags = $derived([...new Set(tasks.flatMap((t) => t.meta.tags))].sort());
  const visible = $derived(
    tasks
      .filter((t) => (showDone || !t.done) && (!tag || t.meta.tags.includes(tag)) && matchesWho(who, workTag(t.text, t.meta.tags)))
      .sort((a, b) => (a.meta.due ?? "9999").localeCompare(b.meta.due ?? "9999") || (a.meta.priority ?? 9) - (b.meta.priority ?? 9)),
  );

  async function load(): Promise<void> {
    loading = true;
    try {
      tasks = await api.projectTasks();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      loading = false;
    }
  }

  async function exportIcs(): Promise<void> {
    try {
      const path = await api.exportIcs();
      toast(`Wrote ${path} (dated tasks only)`, "ok");
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(load);
</script>

<section class="col" onfocusin={() => (app.focused = index)} style="--col-w: 560px">
  <header>
    <span class="name">All tasks</span>
    <span class="faint">{visible.length} shown</span>
    <span class="spacer"></span>
    <button class="ghost" onclick={exportIcs} title="Export tasks with dates to calendar.ics">Export .ics</button>
    <button class="ghost" onclick={load} title="Rescan Markdown files">⟳</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="bar">
    <label><input type="checkbox" bind:checked={showDone} /> show done</label>
    <select bind:value={who} aria-label="Filter by manual or AI tag" title="@manual: a person must do it · @ai: the AI may do it">
      <option value="any">Anyone</option><option value="manual">✋ manual</option><option value="ai">🤖 AI</option><option value="untagged">untagged</option>
    </select>
    <select bind:value={tag} aria-label="Filter by tag">
      <option value="">all tags</option>
      {#each tags as t (t)}<option value={t}>#{t}</option>{/each}
    </select>
  </div>

  <div class="col-body">
    {#if loading}
      <p class="faint">Scanning…</p>
    {:else if !visible.length}
      <p class="faint">No open tasks. Add <code>- [ ] thing @2026-12-01 #tag !high</code> in any Markdown note.</p>
    {/if}
    {#each visible as t (t.file + t.line)}
      <button class="task" onclick={() => openFile(t.file, { line: t.line + 1, column: 1 })}>
        <span class="box mono">{t.done ? "[x]" : "[ ]"}</span>
        <span class="text">{t.text}</span>
        {#if workTag(t.text, t.meta.tags)}{@const wt = workTag(t.text, t.meta.tags)}<span class="small" title={wt === "manual" ? "a person must do it" : wt === "ai" ? "the AI may do it" : "both"}>{wt ? WORK_BADGE[wt] : ""}</span>{/if}
        <span class="where mono faint">
          {#if t.meta.due}<span class:late={!t.done && t.meta.due < today}>{t.meta.due}</span> · {/if}{t.file}:{t.line + 1}
        </span>
      </button>
    {/each}
  </div>
</section>

<style>
  .bar {
    display: flex;
    gap: 12px;
    align-items: center;
    padding: 6px 12px;
    border-bottom: 1px solid var(--border);
    font-size: 12px;
  }
  .task {
    width: 100%;
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 2px 8px;
    text-align: left;
    padding: 6px 8px;
    margin-bottom: 4px;
    min-height: auto;
    background: var(--panel);
    white-space: normal;
  }
  .where {
    grid-column: 2;
    font-size: 11px;
  }
  .late {
    color: var(--red);
  }
  .box {
    color: var(--cyan);
  }
</style>
