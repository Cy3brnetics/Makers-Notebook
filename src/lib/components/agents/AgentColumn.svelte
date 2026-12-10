<script lang="ts">
  // A column that hosts any agent CLI's runs (Antigravity, Codex, Claude
  // Code) with the same flow as the Claude Code column: prompt, live
  // stream, follow-ups in the same session, and per-run review of the
  // changes (baseline diff, reject per hunk) through ClaudeReview.
  // Registered by the lead as a column kind next to ClaudeColumn.
  import { onMount } from "svelte";
  import { app, closeColumn } from "../../state.svelte";
  import { inTauri } from "../../api";
  import { agentsApi, onAgentDone, onAgentEvent } from "../../agents/api";
  import { CARD_STATE_LABEL, cardState } from "../../agents/picker";
  import { applyAgentEvent, emptySummary, toClaudeRun } from "../../agents/run";
  import type { AgentKind, AgentRunRecord, BackendInfo, Detection, FallbackSuggestion, RunMode, RunSummary } from "../../agents/types";
  import AgentRunCard from "./AgentRunCard.svelte";
  import ClaudeReview from "../ClaudeReview.svelte";

  let { index, kind = "antigravity" }: { index: number; kind?: AgentKind } = $props();

  const KEY: Record<AgentKind, string> = { builtin: "model", claude_code: "claude-code", antigravity: "antigravity", codex: "codex", custom: "custom" };

  let info = $state<BackendInfo | null>(null);
  let detection = $state<Detection | null>(null);
  let runs = $state<AgentRunRecord[]>([]);
  let live = $state<Record<string, RunSummary>>({});
  let fallbacks = $state<Record<string, FallbackSuggestion | null>>({});
  let prompt = $state("");
  let mode = $state<RunMode>("edit");
  let model = $state("");
  let unrestricted = $state(false);
  let problem = $state("");
  let reviewing = $state<string | null>(null);
  let list: HTMLDivElement | undefined = $state();

  const mine = $derived(runs.filter((r) => r.agent === KEY[kind] || r.agent.startsWith(`${KEY[kind]}:`)).slice().reverse());
  const running = $derived(mine.some((r) => r.status === "running"));
  const last = $derived(mine.at(-1) ?? null);
  const st = $derived(cardState(detection));
  const reviewRun = $derived(mine.find((r) => r.id === reviewing) ?? null);

  async function refresh(): Promise<void> {
    try {
      runs = await agentsApi.runs();
    } catch (e) {
      problem = String(e);
    }
  }

  async function send(followUp: boolean): Promise<void> {
    const text = prompt.trim();
    if (!text || running) return;
    if (unrestricted && !confirm(`Run ${info?.label ?? "the agent"} UNRESTRICTED?\n\nIt will run commands and edit files without asking and without its sandbox. Only for this one run.`)) return;
    problem = "";
    try {
      const started = await agentsApi.start({
        agent: model.trim() ? `${KEY[kind]}:${model.trim()}` : KEY[kind],
        role: mode === "edit" ? "coder" : "chat",
        task: text,
        thread_id: null,
        focus: null,
        mode,
        model: null,
        unrestricted,
        resume: followUp && last?.summary.session_id ? last.summary.session_id : null,
      });
      live[started.record.id] = emptySummary();
      runs = [started.record, ...runs.filter((r) => r.id !== started.record.id)];
      prompt = "";
    } catch (e) {
      problem = String(e);
    } finally {
      unrestricted = false; // never sticky
    }
  }

  async function rejectAll(id: string): Promise<void> {
    if (!confirm("Put back every file this run changed (where no later edit is in the way)?")) return;
    try {
      const { claudeApi } = await import("../../claudeapi");
      await claudeApi.runRejectAll(id);
      await refresh();
    } catch (e) {
      problem = String(e);
    }
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void send(!!last && !running && !!last.summary.session_id);
    }
  }

  onMount(() => {
    if (!inTauri()) return;
    void agentsApi.roster().then((r) => (info = r.find((i) => i.kind === kind) ?? null));
    void agentsApi.detect(kind).then((r) => (detection = r[0]?.detection ?? null)).catch(() => {});
    void refresh();
    const subs = [
      onAgentEvent((run, ev) => {
        if (!runs.some((r) => r.id === run)) return;
        live[run] = applyAgentEvent(live[run] ?? emptySummary(), ev);
        queueMicrotask(() => list?.scrollTo({ top: list.scrollHeight }));
      }),
      onAgentDone(async (run) => {
        const i = runs.findIndex((r) => r.id === run.id);
        if (i < 0) return;
        runs[i] = run;
        delete live[run.id];
        if (run.status === "error") fallbacks[run.id] = await agentsApi.fallback(run.id).catch(() => null);
      }),
    ];
    return () => subs.forEach((p) => void p.then((un) => un()));
  });
</script>

<section class="col" onfocusin={() => (app.focused = index)} style="--col-w: 620px">
  <header>
    <span class="name">{info?.label ?? "Agent"}</span>
    {#if detection?.version}<span class="faint mono small">{detection.version}</span>{/if}
    <span class="faint small">{CARD_STATE_LABEL[st]}</span>
    <span class="spacer"></span>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  {#if !inTauri()}
    <div class="notice warn">Agent CLIs run on this computer and are only available in the desktop app.</div>
  {:else if detection?.problem}
    <div class="notice warn">{detection.problem}</div>
  {/if}
  {#if problem}<div class="notice err" role="alert">{problem}</div>{/if}

  <div class="col-body" bind:this={list}>
    {#if reviewRun}
      <div class="reviewbar">
        <button class="ghost" onclick={() => (reviewing = null)}>← Back</button>
        <span class="faint small">Review of {reviewRun.id}</span>
      </div>
      <ClaudeReview run={toClaudeRun(reviewRun)} />
    {:else if mine.length === 0}
      <p class="faint intro">
        Describe a change. {info?.label ?? "The agent"} works in the project folder with its own login on this computer. Every run's changes are recorded so you can review them and reject single hunks.
        {#if info && !info.caps.routes_approvals}It cannot ask you before acting: it runs in {mode === "edit" ? "its edit mode with its sandbox" : "read-only/plan mode"}.{/if}
      </p>
    {:else}
      <div class="runs">
        {#each mine as r (r.id)}
          <div class="you">{r.task}</div>
          <AgentRunCard run={r} live={live[r.id] ?? null} fallback={fallbacks[r.id] ?? null} oncancel={(id) => agentsApi.cancel(id)} onreview={(id) => (reviewing = id)} onrejectall={rejectAll} />
        {/each}
      </div>
    {/if}
  </div>

  <footer class="composer">
    <textarea bind:value={prompt} onkeydown={onKey} rows="3" placeholder={last?.summary.session_id ? "Follow up (Ctrl+Enter), or start new below" : "What should it do? (Ctrl+Enter)"} disabled={running || !inTauri()}></textarea>
    <div class="controls">
      <select bind:value={mode} aria-label="Mode">
        <option value="edit">May edit files</option>
        <option value="read_only">Read only / plan</option>
      </select>
      <input list="agent-models-{kind}" bind:value={model} placeholder="default model" aria-label="Model" class="model" />
      <datalist id="agent-models-{kind}">
        {#each info?.models ?? [] as m (m)}<option value={m}></option>{/each}
      </datalist>
      <label class="danger-toggle" class:on={unrestricted} title="Bypass the agent's permission checks and sandbox for the next run only">
        <input type="checkbox" bind:checked={unrestricted} /> unrestricted
      </label>
      <span class="spacer"></span>
      {#if last?.summary.session_id && !running}<button class="ghost" onclick={() => send(false)} disabled={!prompt.trim()}>New session</button>{/if}
      <button onclick={() => send(!!last?.summary.session_id)} disabled={!prompt.trim() || running || st === "missing"}>{running ? "Running…" : last?.summary.session_id ? "Follow up" : "Run"}</button>
    </div>
    {#if unrestricted}
      <div class="notice err small" role="alert">Unrestricted: the agent will run commands and change files without asking and without its sandbox. Applies to the next run only.</div>
    {/if}
  </footer>
</section>

<style>
  .small {
    font-size: 11px;
  }
  .intro {
    margin: 0;
    max-width: 60ch;
    line-height: 1.5;
  }
  .runs {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .you {
    white-space: pre-wrap;
    padding: 6px 8px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-left: 2px solid var(--fg-dim);
    border-radius: var(--radius);
  }
  .reviewbar {
    display: flex;
    gap: 8px;
    align-items: center;
    margin-bottom: 6px;
  }
  .composer {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 6px;
    border-top: 1px solid var(--border);
  }
  .composer textarea {
    width: 100%;
    box-sizing: border-box;
    resize: vertical;
  }
  .controls {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .model {
    width: 170px;
  }
  .spacer {
    flex: 1;
  }
  .danger-toggle {
    font-size: 11px;
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .danger-toggle.on {
    color: var(--red);
    font-weight: 600;
  }
</style>
