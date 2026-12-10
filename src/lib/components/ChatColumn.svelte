<script lang="ts">
  import Sparkline from "./Sparkline.svelte";
  import { samples } from "../latency";
  import { onMount, tick } from "svelte";
  import { aiApi } from "../aiapi";
  import { api } from "../api";
  import {
    addFileChip, addGitDiffChip, addSerialLogChip, ai, cancel, deleteThread, newThread, refreshPreview, refreshStatus,
    refreshThreads, removeChip, selectThread, send, type LiveMessage,
  } from "../ai.svelte";
  import { parseProposals } from "../codefence";
  import { createRenderer } from "../markdown";
  import { promptSecure, refreshSecure, secure } from "../secure.svelte";
  import { app, openSingleton, openAiControls, closeColumn } from "../state.svelte";
  import { sortNotices, splitNotices, SEVERITY_LABEL } from "../aicontrols";
  import { assist, setAssist } from "../assist.svelte";
  import DiffReview from "./DiffReview.svelte";
  import SandboxPanel from "./SandboxPanel.svelte";
  import PayloadInspector from "./PayloadInspector.svelte";
  import AssistantAvatar from "./assistant/AssistantAvatar.svelte";
  import AgentPicker from "./agents/AgentPicker.svelte";
  import MentionMenu from "./agents/MentionMenu.svelte";
  import AgentRunCard from "./agents/AgentRunCard.svelte";
  import SubAgents from "./agents/SubAgents.svelte";
  import { agentRunOf } from "../ai.svelte";
  import { agentsApi, onAgentDone, onAgentEvent } from "../agents/api";
  import { applyAgentEvent, emptySummary, toClaudeRun } from "../agents/run";
  import type { AgentRunRecord, FallbackSuggestion, MentionName, PickerEntry, RunSummary } from "../agents/types";
  import ClaudeReview from "./ClaudeReview.svelte";
  import ProvidersPanel from "./ProvidersPanel.svelte";
  import EngineColumn from "./EngineColumn.svelte";
  import AssistantColumn from "./assistant/AssistantColumn.svelte";
  import ToolsTab from "./aicontrols/ToolsTab.svelte";
  import GuardTab from "./aicontrols/GuardTab.svelte";
  import ContextTab from "./aicontrols/ContextTab.svelte";
  import ProvenanceTab from "./aicontrols/ProvenanceTab.svelte";
  import EvalTab from "./aicontrols/EvalTab.svelte";
  import AgentRoster from "./agents/AgentRoster.svelte";
  import RoleMatrix from "./agents/RoleMatrix.svelte";
  import ContainerRuntime from "./containers/ContainerRuntime.svelte";
  import { assistant } from "../assistant/assistant.svelte";
  import { doAsRun } from "../runs.svelte";
  import { openAgentColumn } from "../state.svelte";
  import { inTauri } from "../api";

  let { index }: { index: number } = $props();

  // Raw HTML is disabled in this renderer, so model output cannot inject markup.
  const md = createRenderer();
  const render = (t: string): string => md.render(t);

  type HubTab = "chat" | "providers" | "models" | "assistant" | "controls";
  type CtrlTab = "tools" | "guard" | "context" | "agents" | "provenance" | "eval";
  let hubTab = $state<HubTab>("chat");
  let ctrlTab = $state<CtrlTab>("tools");

  let showThreads = $state(false);
  let showInspector = $state(true);
  let showSandbox = $state(false);
  let picker = $state("");
  let pickerHits = $state<string[]>([]);
  let pickerOpen = $state(false);
  let reviewingRunId = $state<string | null>(null);
  let list: HTMLDivElement | undefined = $state();

  // Agents: the picker, @mentions, and agent turns as run cards.
  let pickerEntries = $state<PickerEntry[]>([]);
  let vocabulary = $state<MentionName[] | undefined>(undefined);
  let agentRuns = $state<Record<string, AgentRunRecord>>({});
  let agentLive = $state<Record<string, RunSummary>>({});
  let agentFallback = $state<Record<string, FallbackSuggestion | null>>({});
  let menu: { handleKey: (e: KeyboardEvent) => boolean } | undefined = $state();
  let caret = $state(0);
  let ta: HTMLTextAreaElement | undefined = $state();

  async function loadAgents(): Promise<void> {
    if (!inTauri()) return;
    try {
      pickerEntries = await agentsApi.picker();
      vocabulary = await agentsApi.mentions();
      const runs = await agentsApi.runs();
      agentRuns = Object.fromEntries(runs.map((r) => [r.id, r]));
      if (!ai.modelRef) {
        const firstUsable = pickerEntries.find((e) => e.usable);
        if (firstUsable) pickAgent(firstUsable.agent);
      }
    } catch {
      /* agents are optional */
    }
  }

  onMount(() => {
    void loadAgents();
    const onProvUpdate = () => {
      void loadAgents();
      void refreshStatus();
    };
    window.addEventListener("mn:providers-updated", onProvUpdate);
    if (!inTauri()) return () => window.removeEventListener("mn:providers-updated", onProvUpdate);
    const subs = [
      onAgentEvent((run, ev) => {
        agentLive[run] = applyAgentEvent(agentLive[run] ?? emptySummary(), ev);
      }),
      onAgentDone(async (run) => {
        agentRuns[run.id] = run;
        delete agentLive[run.id];
        if (run.status === "error") agentFallback[run.id] = await agentsApi.fallback(run.id).catch(() => null);
      }),
    ];
    return () => {
      window.removeEventListener("mn:providers-updated", onProvUpdate);
      subs.forEach((p) => void p.then((un) => un()));
    };
  });

  /** The run record for a message: stored attribution or the live turn. */
  function runFor(m: LiveMessage): AgentRunRecord | null {
    const id = m.agentRun ?? agentRunOf(m);
    if (!id) return null;
    return (
      agentRuns[id] ?? {
        id,
        agent: m.provider ?? "agent",
        role: null,
        task: "",
        status: m.streaming ? "running" : "ok",
        started_ms: m.ts_ms ?? Date.now(),
        finished_ms: null,
        summary: emptySummary(),
        changed: null,
        unrestricted: false,
        note: null,
        thread_id: ai.threadId || null,
      }
    );
  }

  function kindOf(agent: string): "antigravity" | "codex" | "claude_code" {
    return agent.startsWith("codex") ? "codex" : agent.startsWith("claude") ? "claude_code" : "antigravity";
  }

  async function rejectAll(id: string): Promise<void> {
    if (!confirm("Put back every file this run changed (where no later edit is in the way)?")) return;
    try {
      const { claudeApi } = await import("../claudeapi");
      await claudeApi.runRejectAll(id);
    } catch (e) {
      ai.error = String(e);
    }
  }

  function useFallback(f: FallbackSuggestion): void {
    const lastUser = [...ai.messages].reverse().find((m) => m.role === "user");
    ai.modelRef = f.agent;
    if (lastUser) void send(lastUser.text, true);
  }

  const pickerValue = $derived(ai.modelRef ? (/^(claude-code|antigravity|codex)(:|$)/.test(ai.modelRef) || ai.modelRef.startsWith("model:") ? ai.modelRef : `model:${ai.modelRef}`) : null);
  const hasAnyTarget = $derived(!!ai.status?.configured || pickerEntries.some((e) => e.usable));
  const isExternalSelected = $derived(/^(claude-code|antigravity|codex)(:|$)/.test(ai.modelRef));
  const reviewingRun = $derived(reviewingRunId ? agentRuns[reviewingRunId] ?? null : null);

  function pickAgent(a: string): void {
    ai.modelRef = a.startsWith("model:") ? a.slice("model:".length) : a;
  }

  /** The user's message that led to reply `i` (for "Do this as a run"). */
  function promptBefore(i: number): string {
    for (let j = i; j >= 0; j--) if (ai.messages[j]?.role === "user") return ai.messages[j].text;
    return "";
  }

  onMount(() => {
    void (async () => {
      await refreshStatus();
      await refreshThreads();
      if (ai.status?.configured) void aiApi.modelsRefresh(false).then(refreshStatus, () => undefined);
      await refreshPreview();
    })();
  });

  // Vault lock/unlock changes which threads are visible.
  $effect(() => {
    void secure.vault.unlocked;
    void refreshThreads();
  });

  // Keep the newest text in view while streaming.
  $effect(() => {
    void ai.messages.length;
    void ai.messages.at(-1)?.text;
    void tick().then(() => list && (list.scrollTop = list.scrollHeight));
  });

  // Model changes re-evaluate cloud eligibility.
  $effect(() => {
    void ai.modelRef;
    void refreshPreview();
  });

  async function searchFiles(q: string): Promise<void> {
    picker = q;
    if (q.trim().length < 2) {
      pickerHits = [];
      return;
    }
    try {
      const r = await api.search(q);
      pickerHits = r.status === "ready" ? [...new Set(r.hits.map((h) => h.path))].slice(0, 8) : [];
    } catch {
      pickerHits = [];
    }
  }

  function pick(path: string): void {
    addFileChip(path);
    picker = "";
    pickerHits = [];
    pickerOpen = false;
  }

  const gauge = (used: number, cap?: number | null): number | null => (cap ? Math.min(100, (used / cap) * 100) : null);
  const b = $derived(ai.status?.budget ?? null);
  const gauges = $derived(
    b
      ? [
          { name: "day tokens", used: b.day.tokens, cap: b.limits.daily_tokens, pct: gauge(b.day.tokens, b.limits.daily_tokens) },
          { name: "month tokens", used: b.month.tokens, cap: b.limits.monthly_tokens, pct: gauge(b.month.tokens, b.limits.monthly_tokens) },
          { name: "day $", used: b.day.usd, cap: b.limits.daily_usd, pct: gauge(b.day.usd, b.limits.daily_usd) },
          { name: "month $", used: b.month.usd, cap: b.limits.monthly_usd, pct: gauge(b.month.usd, b.limits.monthly_usd) },
        ].filter((g) => g.cap)
      : [],
  );

  let lat = $state(samples("chat"));
  let ghostLat = $state(samples("ghost"));
  onMount(() => {
    const f = () => {
      lat = samples("chat");
      ghostLat = samples("ghost");
    };
    window.addEventListener("mn:ai-latency", f);
    return () => window.removeEventListener("mn:ai-latency", f);
  });

  function pill(m: LiveMessage): string {
    const a = m.attribution;
    if (!a) return m.provider ?? "";
    // 🤖: written by an AI (signed as this model in the provenance ledger).
    const parts = [`🤖 ${a.class === "local" ? "Local" : "Cloud"}: ${a.provider}/${a.model}`];
    if (a.tokens_per_sec) parts.push(`${a.tokens_per_sec.toFixed(1)} tok/s`);
    if (a.ttft_ms != null) parts.push(`TTFT ${a.ttft_ms} ms`);
    parts.push(`${(a.input_tokens + a.output_tokens).toLocaleString()} tok (${a.input_tokens} in / ${a.output_tokens} out)`);
    return parts.join(" • ");
  }

  async function submit(): Promise<void> {
    const t = ai.draft;
    if (!t.trim()) return;
    if (isExternalSelected && ai.unrestricted && !confirm("Run this agent UNRESTRICTED?\n\nIt will run commands and edit files without asking and without its sandbox. Only for this one run.")) {
      return;
    }
    ai.draft = "";
    await send(t);
  }

  function onKey(e: KeyboardEvent): void {
    // The @ menu gets the keys first while it is open.
    if (menu?.handleKey(e)) {
      e.preventDefault();
      return;
    }
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void submit();
    }
  }

  async function unlockVault(): Promise<void> {
    if (await promptSecure("vault")) {
      await refreshSecure();
      await refreshThreads();
      await refreshStatus();
    }
  }

  // Anchors in model output never navigate the app.
  function swallowLinks(e: MouseEvent): void {
    if ((e.target as HTMLElement).closest("a")) e.preventDefault();
  }

  const vaultNote = $derived(
    !ai.threads ? null : ai.threads.vault_unlocked ? null : ai.threads.vault_configured ? "The Response Vault is locked: threads are memory-only for this session." : "No Response Vault yet: threads are memory-only for this session.",
  );
</script>

<section class="col" style:--col-w="640px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">BLADE</span>
    <div class="hubtabs" role="tablist" aria-label="BLADE AI hub">
      <button class="ghost" role="tab" aria-selected={hubTab === "chat"} class:on={hubTab === "chat"} onclick={() => (hubTab = "chat")}>Chat</button>
      <button class="ghost" role="tab" aria-selected={hubTab === "providers"} class:on={hubTab === "providers"} onclick={() => (hubTab = "providers")}>Providers</button>
      <button class="ghost" role="tab" aria-selected={hubTab === "models"} class:on={hubTab === "models"} onclick={() => (hubTab = "models")}>Models</button>
      <button class="ghost" role="tab" aria-selected={hubTab === "assistant"} class:on={hubTab === "assistant"} onclick={() => (hubTab = "assistant")}
        >Assistant{#if assistant.inbox.length} ({assistant.inbox.length}){/if}</button
      >
      <button class="ghost" role="tab" aria-selected={hubTab === "controls"} class:on={hubTab === "controls"} onclick={() => (hubTab = "controls")}>Controls</button>
    </div>
    <span class="spacer"></span>
    {#if pickerEntries.length}
      <AgentPicker entries={pickerEntries} value={pickerValue} onchange={pickAgent} disabled={ai.busy} />
    {/if}
    {#if hasAnyTarget}
      <input class="model mono" list="mn-models" bind:value={ai.modelRef} placeholder="model, agent, or registry:fast" aria-label="Model" title="Change the model or CLI agent at any point; the conversation stays unified on the BLADE harness" />
      <datalist id="mn-models">
        {#each pickerEntries as e (e.agent)}<option value={e.agent}>{e.label}</option>{/each}
        {#each ai.status?.aliases ?? [] as a (a)}<option value={a}></option>{/each}
        {#each (ai.status?.models ?? []).filter((m) => m.usable) as m (m.id)}<option value={m.id}>{m.class}</option>{/each}
      </datalist>
    {/if}
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  <div class="avstrip">
    <AssistantAvatar size="medium" />
    <div class="avtext">
      <b>{assistant.status?.name ?? "Blade"}</b>
      <span class="faint small">BLADE harness{assistant.status?.autonomy === "advise" ? " · standing down (advise only)" : ""}</span>
    </div>
    <span class="spacer"></span>
    {#if hubTab === "chat"}
      <button class="ghost small" class:on={showThreads} onclick={() => (showThreads = !showThreads)}>Threads ({ai.threads?.threads.length ?? 0})</button>
      <button class="ghost small" onclick={newThread}>New</button>
      <button
        class="ghost small"
        class:on={assist.sandbox}
        onclick={() => setAssist({ sandbox: !assist.sandbox })}
        title="Sandbox mode: AI file proposals can be staged outside the project and merged later, so no working file changes until you merge.">Sandbox {assist.sandbox ? "on" : "off"}</button
      >
      {#if assist.sandbox || assist.staged.length}
        <button class="ghost small" class:on={showSandbox} onclick={() => (showSandbox = !showSandbox)} title="Review and merge staged AI changes">Staged ({assist.staged.length})</button>
      {/if}
      <Sparkline values={lat.map((x) => x.ttft)} label="TTFT" unit="ms" />
      <Sparkline values={lat.map((x) => x.tps)} label="tok/s" unit="tok/s" digits={1} />
      <Sparkline values={ghostLat.map((x) => x.ttft)} label="ghost" unit="ms" />
    {/if}
    <button class="ghost small" onclick={() => openSingleton("runs")} title="Checked, step-by-step runs of a goal">Runs</button>
  </div>

  {#if hubTab === "providers"}
    <div class="col-body">
      <div class="subbar">
        <span class="faint small">Manage agent CLIs, local hubs, credentials, fallback &amp; budgets in one place.</span>
        <span class="spacer"></span>
        <button class="ghost small" onclick={() => openSingleton("settings")}>Open in Settings</button>
      </div>
      <ProvidersPanel />
    </div>
  {:else if hubTab === "models"}
    <div class="emb-wrap">
      <EngineColumn embedded={true} />
    </div>
  {:else if hubTab === "assistant"}
    <div class="emb-wrap">
      <AssistantColumn embedded={true} onopenchat={() => (hubTab = "chat")} />
    </div>
  {:else if hubTab === "controls"}
    <div class="subbar ctrl-bar">
      <div class="ctrl-tabs" role="tablist" aria-label="BLADE AI controls">
        <button class="ghost small" role="tab" aria-selected={ctrlTab === "tools"} class:on={ctrlTab === "tools"} onclick={() => (ctrlTab = "tools")}>Tools</button>
        <button class="ghost small" role="tab" aria-selected={ctrlTab === "guard"} class:on={ctrlTab === "guard"} onclick={() => (ctrlTab = "guard")}>Guard</button>
        <button class="ghost small" role="tab" aria-selected={ctrlTab === "context"} class:on={ctrlTab === "context"} onclick={() => (ctrlTab = "context")}>Context</button>
        <button class="ghost small" role="tab" aria-selected={ctrlTab === "agents"} class:on={ctrlTab === "agents"} onclick={() => (ctrlTab = "agents")}>Agents &amp; Roles</button>
        <button class="ghost small" role="tab" aria-selected={ctrlTab === "provenance"} class:on={ctrlTab === "provenance"} onclick={() => (ctrlTab = "provenance")}>Provenance</button>
        <button class="ghost small" role="tab" aria-selected={ctrlTab === "eval"} class:on={ctrlTab === "eval"} onclick={() => (ctrlTab = "eval")}>Eval</button>
      </div>
      <span class="spacer"></span>
      <button class="ghost small" onclick={() => openAiControls()} title="Pop out into a separate AI controls column">Pop out</button>
    </div>
    <div class="col-body">
      {#if !app.project}
        <p class="faint">Open a project first: tool controls are kept per project.</p>
      {:else if ctrlTab === "tools"}
        <ToolsTab />
      {:else if ctrlTab === "guard"}
        <GuardTab />
      {:else if ctrlTab === "context"}
        <ContextTab />
      {:else if ctrlTab === "agents"}
        <AgentRoster />
        <RoleMatrix />
        {#if !import.meta.env.MN_WEB}<h4>Container sandbox</h4><ContainerRuntime />{/if}
      {:else if ctrlTab === "provenance"}
        <ProvenanceTab />
      {:else if ctrlTab === "eval"}
        <EvalTab />
      {/if}
    </div>
  {:else}
    {#if vaultNote}
      <div class="notice warn">
        {vaultNote}
        <button class="ghost" onclick={unlockVault}>{ai.threads?.vault_configured ? "Unlock" : "Set up"}</button>
      </div>
    {/if}

    {#if gauges.length}
      <div class="gauges" class:wrap={b?.wrap_up}>
        {#each gauges as g (g.name)}
          <span class="g" title="{g.used.toLocaleString()} / {g.cap?.toLocaleString()}">
            {g.name}
            <span class="bar"><span class="fill" class:hot={(g.pct ?? 0) >= 90} style="width:{g.pct}%"></span></span>
          </span>
        {/each}
        {#if b?.wrap_up}<span class="warn-t">Over 90% of a budget cap: wrap up soon.</span>{/if}
      </div>
    {/if}

    {#if showSandbox}<SandboxPanel />{/if}

    {#if showThreads}
      <div class="threads">
        {#each ai.threads?.threads ?? [] as t (t.id)}
          <div class="trow" class:active={t.id === ai.threadId}>
            <button class="ghost grow" onclick={() => selectThread(t.id)}>{t.title}</button>
            <span class="faint small">{t.persisted ? "encrypted" : "memory"}</span>
            <button class="ghost" onclick={() => deleteThread(t.id)} aria-label="Delete thread">×</button>
          </div>
        {:else}<div class="faint small">No threads yet.</div>{/each}
      </div>
    {/if}

    <div class="col-body msgs" bind:this={list} onclick={swallowLinks} role="presentation">
      {#if reviewingRun}
        <div class="reviewbar">
          <button class="ghost small" onclick={() => (reviewingRunId = null)}>← Back to chat</button>
          <span class="faint small mono">{reviewingRun.id}</span>
          <span class="spacer"></span>
          <button class="ghost small" onclick={() => openAgentColumn(kindOf(reviewingRun.agent))}>Pop out</button>
        </div>
        <ClaudeReview run={toClaudeRun(reviewingRun)} />
      {:else}
        {#if !hasAnyTarget}
          <div class="notice">
            No local model, API provider, or CLI agent is ready yet. Configure one in
            <button class="ghost" onclick={() => (hubTab = "providers")}>Providers</button> or download a local model in
            <button class="ghost" onclick={() => (hubTab = "models")}>Models</button>.
          </div>
        {/if}
        {#each ai.messages as m (m.id)}
          {@const split = splitNotices(m.notices)}
          <div class="msg {m.role}">
            {#if split.guard.length}
              {@const gs = sortNotices(split.guard, 6)}
              <div class="guard" class:high={gs[0]?.severity === "high"} role="note" aria-label="Guard notices">
                {#each gs as g, gi (gi)}
                  <div class="gline sev-{g.severity}">
                    <span class="gsev">{SEVERITY_LABEL[g.severity] ?? g.severity}</span>
                    <span>{g.detail || g.rule}</span><span class="faint"> · {g.source} · <span class="mono">{g.rule}</span></span>
                  </div>
                {/each}
                {#if split.guard.length > gs.length}<button class="ghost small" onclick={() => { ctrlTab = "guard"; hubTab = "controls"; }}>{split.guard.length - gs.length} more in the guard log</button>{/if}
              </div>
            {/if}
            {#if m.role === "user"}
              <div class="utext">{m.text}</div>
              {#if m.context?.length}
                <div class="ctx">{#each m.context as c (c.id)}<span class="chip">{c.source ?? c.kind}{c.redactions ? ` (${c.redactions} redacted)` : ""}</span>{/each}</div>
              {/if}
            {:else if runFor(m as LiveMessage)}
              {@const r = runFor(m as LiveMessage)}
              {#if r}
                {#each split.other as n (n)}<div class="failover">{n}</div>{/each}
                <AgentRunCard
                  run={r}
                  live={agentLive[r.id] ?? (m.streaming ? emptySummary() : null)}
                  fallback={agentFallback[r.id] ?? null}
                  oncancel={(id) => void agentsApi.cancel(id)}
                  onreview={() => (reviewingRunId = r.id)}
                  onrejectall={(id) => void rejectAll(id)}
                  onfallback={useFallback}
                />
                {#if !agentRuns[r.id] && !m.streaming}<div class="md">{@html render(m.text)}</div>{/if}
                {#if m.error}<div class="notice err">{m.error}</div>{/if}
              {/if}
            {:else}
              {#each split.other as n (n)}<div class="failover">{n}</div>{/each}
              {#each m.tool ?? [] as t (t)}<div class="faint small mono">tool {t}</div>{/each}
              <div class="md">{@html render(m.text)}</div>
              {#if (m as LiveMessage).cleaned}<span class="faint small" title="The guard removed hidden text, masked secrets or defused links in this reply; this is the cleaned version.">cleaned by the guard</span>{/if}
              {#if m.streaming && !m.text}<span class="faint">…</span>{/if}
              {#if m.cancelled}<div class="faint small">Cancelled.</div>{/if}
              {#if m.error}<div class="notice err">{m.error}</div>{/if}
              {#if (m as LiveMessage).hard}
                {@const h = (m as LiveMessage).hard}
                <span class="attr" title="Answered by a built-in calculator ({h?.rule}). No model was contacted.">Hard logic • 0 tokens</span>
                <button class="ghost small" onclick={() => h && send(h.question, true)} disabled={ai.busy} title="Send the same question to the selected model">Ask the model anyway</button>
              {/if}
              {#if pill(m as LiveMessage)}<span class="attr" class:cloud={m.attribution?.class === "cloud"}>{pill(m as LiveMessage)}</span>{/if}
              {#if !m.streaming}
                {#each parseProposals(m.text) as p (p.index)}<DiffReview proposal={p} threadId={ai.threadId || null} />{/each}
                {@const goal = promptBefore(ai.messages.indexOf(m))}
                {#if goal}<button class="ghost small asrun" onclick={() => doAsRun(goal, ai.modelRef)} title="Open the Runs column with this request as the goal: short, checked steps with a scratchpad and a budget">Do this as a run</button>{/if}
              {/if}
            {/if}
          </div>
        {/each}
      {/if}
    </div>

    <SubAgents threadId={ai.threadId || null} busy={ai.busy} />
    {#if ai.error}<div class="notice err">{ai.error}</div>{/if}

    <div class="composer">
      <div class="chips">
        {#each ai.chips as c (c.id)}
          <span class="chip">{c.label}<button class="x" onclick={() => removeChip(c.id)} aria-label="Remove">×</button></span>
        {/each}
        <span class="pick">
          <button class="ghost" onclick={() => (pickerOpen = !pickerOpen)}>@file</button>
          <button class="ghost" onclick={addGitDiffChip}>@git-diff</button>
          <button class="ghost" onclick={() => addSerialLogChip()}>@serial-log</button>
          <span class="faint small">@selection: use "Ask AI" in an editor</span>
        </span>
        <button class="ghost" class:on={showInspector} onclick={() => (showInspector = !showInspector)}>Inspector</button>
      </div>
      {#if pickerOpen}
        <div class="picker">
          <input type="text" placeholder="Search a file by name or text…" value={picker} oninput={(e) => searchFiles(e.currentTarget.value)} />
          {#each pickerHits as h (h)}<button class="ghost" onclick={() => pick(h)}>{h}</button>{/each}
        </div>
      {/if}
      {#if showInspector && (ai.chips.length || ai.preview)}<PayloadInspector />{/if}
      <div class="inputwrap">
        <MentionMenu
          bind:this={menu}
          text={ai.draft}
          {caret}
          {vocabulary}
          onpick={(n) => {
            ai.draft = n.text;
            caret = n.caret;
            void tick().then(() => ta?.setSelectionRange(n.caret, n.caret));
          }}
        />
        <textarea
          bind:this={ta}
          rows="3"
          placeholder="Message BLADE (Ctrl+Enter to send) · @claude, @gemini, @codex, @local, @reviewer …"
          bind:value={ai.draft}
          onkeydown={onKey}
          oninput={(e) => (caret = e.currentTarget.selectionStart ?? 0)}
          onkeyup={(e) => (caret = e.currentTarget.selectionStart ?? 0)}
          onclick={(e) => (caret = e.currentTarget.selectionStart ?? 0)}
          disabled={!hasAnyTarget || ai.busy}
        ></textarea>
      </div>
      <div class="send">
        {#if ai.busy}
          <button onclick={cancel}>Cancel</button>
        {:else}
          <button class="primary" onclick={submit} disabled={!hasAnyTarget || !ai.draft.trim() || !ai.modelRef}>Send</button>
        {/if}
        {#if isExternalSelected}
          <div class="mode-group" role="group" aria-label="Agent execution mode">
            <button type="button" class="ghost small" class:on={ai.mode === "edit"} onclick={() => (ai.mode = "edit")} title="Agent may edit project files inside its sandbox">Edit</button>
            <button type="button" class="ghost small" class:on={ai.mode === "read_only"} onclick={() => (ai.mode = "read_only")} title="Read and answer only; no edits or shell side effects">Read-only</button>
          </div>
          <label class="unrestricted-chk small" title="Bypass permission checks and sandbox for this single run">
            <input type="checkbox" bind:checked={ai.unrestricted} />
            <span>Unrestricted</span>
          </label>
        {/if}
        {#if ai.preview?.cloud_block && ai.status?.models.find((m) => m.id === ai.modelRef)?.class === "cloud"}
          <span class="warn-t small">This cloud model will be refused: {ai.preview.cloud_block}</span>
        {/if}
      </div>
    </div>
  {/if}
</section>

<style>
  .avstrip {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 2px 8px;
    border-bottom: 1px solid var(--border);
  }
  .avtext {
    display: flex;
    flex-direction: column;
    line-height: 1.2;
  }
  .inputwrap {
    position: relative;
    display: flex;
    flex-direction: column;
  }
  .asrun {
    margin-left: 6px;
  }
  .guard {
    font-size: 11px;
    padding: 4px 8px;
    margin-bottom: 4px;
    border-left: 3px solid var(--border-strong);
    background: var(--panel-2);
    color: var(--fg-dim);
  }
  .guard.high {
    border-left-color: var(--accent-2);
    background: var(--amber-dim);
    color: var(--warn-fg);
  }
  .gline.sev-high {
    color: var(--warn-fg);
    font-weight: 600;
  }
  .gsev {
    font-weight: 600;
    margin-right: 6px;
    text-transform: uppercase;
    font-size: 10px;
  }
  .msgs {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .model {
    width: 190px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .msg.user .utext {
    white-space: pre-wrap;
    background: var(--panel-2);
    padding: 6px 8px;
  }
  .md :global(pre) {
    overflow: auto;
    background: var(--panel);
    padding: 6px;
  }
  .attr {
    display: inline-block;
    margin-top: 4px;
    font-size: 11px;
    border: 1px solid var(--border);
    padding: 0 6px;
    color: var(--fg-faint);
  }
  .attr.cloud {
    color: var(--amber, #f59e0b);
  }
  .failover,
  .warn-t {
    color: var(--amber, #f59e0b);
    font-size: 12px;
  }
  .chip {
    display: inline-flex;
    gap: 4px;
    border: 1px solid var(--border);
    padding: 0 6px;
    font-size: 11px;
    margin-right: 4px;
  }
  .x {
    background: none;
    border: 0;
    color: inherit;
    cursor: pointer;
  }
  .composer {
    border-top: 1px solid var(--border);
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
  }
  .picker {
    display: flex;
    flex-direction: column;
  }
  textarea {
    resize: vertical;
  }
  .send {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .gauges {
    display: flex;
    gap: 10px;
    padding: 2px 8px;
    font-size: 11px;
    align-items: center;
    flex-wrap: wrap;
  }
  .bar {
    display: inline-block;
    width: 60px;
    height: 6px;
    background: var(--panel-2);
    vertical-align: middle;
  }
  .fill {
    display: block;
    height: 100%;
    background: var(--cyan, #22d3ee);
  }
  .fill.hot {
    background: var(--amber, #f59e0b);
  }
  .threads {
    max-height: 140px;
    overflow: auto;
    border-bottom: 1px solid var(--border);
    padding: 4px 8px;
  }
  .trow {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .trow.active {
    background: var(--panel-2);
  }
  .grow {
    flex: 1;
    text-align: left;
  }
  .hubtabs,
  .ctrl-tabs,
  .mode-group {
    display: inline-flex;
    align-items: center;
    gap: 2px;
  }
  .hubtabs .on,
  .ctrl-tabs .on,
  .mode-group .on {
    background: var(--cyan-dim);
    color: var(--accent-fg);
  }
  .emb-wrap {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .subbar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
  }
  .ctrl-bar {
    background: var(--panel-2);
  }
  .reviewbar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding-bottom: 6px;
    border-bottom: 1px solid var(--border);
    margin-bottom: 6px;
  }
  .unrestricted-chk {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--red, #ef4444);
    cursor: pointer;
  }
</style>
