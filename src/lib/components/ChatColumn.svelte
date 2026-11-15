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
  import { app, openSingleton , closeColumn } from "../state.svelte";
  import { assist, setAssist } from "../assist.svelte";
  import DiffReview from "./DiffReview.svelte";
  import SandboxPanel from "./SandboxPanel.svelte";
  import PayloadInspector from "./PayloadInspector.svelte";

  let { index }: { index: number } = $props();

  // Raw HTML is disabled in this renderer, so model output cannot inject markup.
  const md = createRenderer();
  const render = (t: string): string => md.render(t);

  let showThreads = $state(false);
  let showInspector = $state(true);
  let showSandbox = $state(false);
  let picker = $state("");
  let pickerHits = $state<string[]>([]);
  let pickerOpen = $state(false);
  let list: HTMLDivElement | undefined = $state();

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
    const parts = [`${a.class === "local" ? "Local" : "Cloud"}: ${a.provider}/${a.model}`];
    if (a.tokens_per_sec) parts.push(`${a.tokens_per_sec.toFixed(1)} tok/s`);
    if (a.ttft_ms != null) parts.push(`TTFT ${a.ttft_ms} ms`);
    parts.push(`${(a.input_tokens + a.output_tokens).toLocaleString()} tok (${a.input_tokens} in / ${a.output_tokens} out)`);
    return parts.join(" • ");
  }

  async function submit(): Promise<void> {
    const t = ai.draft;
    ai.draft = "";
    await send(t);
  }

  function onKey(e: KeyboardEvent): void {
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

<section class="col" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">AI chat</span>
    <button class="ghost" class:on={showThreads} onclick={() => (showThreads = !showThreads)}>Threads ({ai.threads?.threads.length ?? 0})</button>
    <button class="ghost" onclick={newThread}>New</button>
    <button
      class="ghost"
      class:on={assist.sandbox}
      onclick={() => setAssist({ sandbox: !assist.sandbox })}
      title="Sandbox mode: AI file proposals can be staged outside the project and merged later, so no working file changes until you merge.">Sandbox {assist.sandbox ? "on" : "off"}</button>
    {#if assist.sandbox || assist.staged.length}
      <button class="ghost" class:on={showSandbox} onclick={() => (showSandbox = !showSandbox)} title="Review and merge staged AI changes">Staged ({assist.staged.length})</button>
    {/if}
    <span class="spacer"></span>
    <Sparkline values={lat.map((x) => x.ttft)} label="TTFT" unit="ms" />
    <Sparkline values={lat.map((x) => x.tps)} label="tok/s" unit="tok/s" digits={1} />
    <Sparkline values={ghostLat.map((x) => x.ttft)} label="ghost" unit="ms" />
    {#if ai.status?.configured}
      <input class="model mono" list="mn-models" bind:value={ai.modelRef} placeholder="model or registry:fast" aria-label="Model" title="Change the model at any point; the conversation is kept" />
      <datalist id="mn-models">
        {#each ai.status.aliases as a (a)}<option value={a}></option>{/each}
        {#each ai.status.models.filter((m) => m.usable) as m (m.id)}<option value={m.id}>{m.class}</option>{/each}
      </datalist>
    {/if}
    <button class="ghost" onclick={() => openSingleton("settings")} title="Providers, keys, budget and privacy live in Settings > AI">Setup</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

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
    {#if ai.status && !ai.status.configured}
      <div class="notice">No provider configured. AI is off and nothing else depends on it. Add Ollama, LM Studio, or an API key under <button class="ghost" onclick={() => openSingleton("settings")}>Settings &gt; AI</button>.</div>
    {/if}
    {#each ai.messages as m (m.id)}
      <div class="msg {m.role}">
        {#if m.role === "user"}
          <div class="utext">{m.text}</div>
          {#if m.context?.length}
            <div class="ctx">{#each m.context as c (c.id)}<span class="chip">{c.source ?? c.kind}{c.redactions ? ` (${c.redactions} redacted)` : ""}</span>{/each}</div>
          {/if}
        {:else}
          {#each m.notices ?? [] as n (n)}<div class="failover">{n}</div>{/each}
          {#each m.tool ?? [] as t (t)}<div class="faint small mono">tool {t}</div>{/each}
          <div class="md">{@html render(m.text)}</div>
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
            {#each parseProposals(m.text) as p (p.index)}<DiffReview proposal={p} />{/each}
          {/if}
        {/if}
      </div>
    {/each}
  </div>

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
    <textarea rows="3" placeholder="Message (Ctrl+Enter to send)" bind:value={ai.draft} onkeydown={onKey} disabled={!ai.status?.configured || ai.busy}></textarea>
    <div class="send">
      {#if ai.busy}
        <button onclick={cancel}>Cancel</button>
      {:else}
        <button onclick={submit} disabled={!ai.status?.configured || !ai.draft.trim() || !ai.modelRef}>Send</button>
      {/if}
      {#if ai.preview?.cloud_block && ai.status?.models.find((m) => m.id === ai.modelRef)?.class === "cloud"}
        <span class="warn-t small">This cloud model will be refused: {ai.preview.cloud_block}</span>
      {/if}
    </div>
  </div>
</section>

<style>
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
</style>
