<script lang="ts">
  // An agent's turn in the chat: who ran it (agent, model, role), the live
  // stream, tool steps, files changed, usage, and Review / Reject for the
  // run's changes (same baseline review as Claude Code runs). On a quota or
  // login failure it offers the next agent for the role.
  import { createRenderer } from "../../markdown";
  import { agentLabel } from "../../agents/picker";
  import { ERROR_LABEL, findingLocation, offersFallback, sortedFindings, usageLine, verdictLabel } from "../../agents/run";
  import type { AgentRunRecord, FallbackSuggestion, RunSummary } from "../../agents/types";

  let {
    run,
    live = null,
    fallback = null,
    oncancel,
    onreview,
    onrejectall,
    onfallback,
  }: {
    run: AgentRunRecord;
    /** Live fold of the events while running (else the record's summary is shown). */
    live?: RunSummary | null;
    fallback?: FallbackSuggestion | null;
    oncancel?: (id: string) => void;
    onreview?: (id: string) => void;
    onrejectall?: (id: string) => void;
    onfallback?: (s: FallbackSuggestion) => void;
  } = $props();

  // Raw HTML is disabled in this renderer, so agent output cannot inject markup.
  const md = createRenderer();

  const s = $derived(live ?? run.summary);
  const running = $derived(run.status === "running");
  const changed = $derived(run.changed ?? s.files);
  const usage = $derived(usageLine(s));
  const err = $derived(s.error);
  // A reviewer's reply parsed as findings; otherwise its text is shown as written.
  const review = $derived(running ? null : (run.findings ?? null));

  function onClick(e: MouseEvent): void {
    if ((e.target as HTMLElement).closest("a")) e.preventDefault();
  }
</script>

<article class="card" class:failed={run.status === "error"} class:unrestricted={run.unrestricted}>
  <header>
    <span class="who">{agentLabel(run.agent)}</span>
    {#if s.model}<span class="faint mono small">{s.model}</span>{/if}
    {#if run.role}<span class="role">{run.role}</span>{/if}
    <span class="spacer"></span>
    {#if usage}<span class="faint small">{usage}</span>{/if}
    {#if running && oncancel}<button class="ghost" onclick={() => oncancel(run.id)}>Stop</button>{/if}
  </header>
  {#if run.unrestricted}<div class="notice err small">Unrestricted run: no permission checks or sandbox.</div>{/if}
  {#if run.note}<div class="faint small note">{run.note}</div>{/if}

  {#if s.tools.length}
    <details class="tools" open={running}>
      <summary class="faint small">{s.tools.length} step{s.tools.length === 1 ? "" : "s"}</summary>
      <ul>
        {#each s.tools as t, i (t.id + i)}
          <li class:bad={t.ok === false}>
            <span class="mark mono" aria-hidden="true">{t.ok === null ? "…" : t.ok ? "✓" : "✕"}</span>
            <span class="mono">{t.name}</span>
            {#if t.summary}<span class="faint mono clip">{t.summary}</span>{/if}
          </li>
        {/each}
      </ul>
    </details>
  {/if}

  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  {#if review}
    <section class="findings" aria-label="Review findings">
      <div class="verdict" class:approve={review.verdict === "approve"}>
        <strong>{verdictLabel(review)}</strong>
        {#if review.summary}<span class="small">{review.summary}</span>{/if}
      </div>
      {#if review.findings.length}
        <ul>
          {#each sortedFindings(review) as f, i (i)}
            <li>
              <span class="sev sev-{f.severity}">{f.severity}</span>
              {#if findingLocation(f)}<code class="small">{findingLocation(f)}</code>{/if}
              <span class="f-title">{f.title}</span>
              {#if f.detail}<div class="faint small f-more">{f.detail}</div>{/if}
              {#if f.suggestion}<div class="small f-more">Suggestion: {f.suggestion}</div>{/if}
            </li>
          {/each}
        </ul>
      {:else}
        <div class="faint small">No problems found.</div>
      {/if}
    </section>
  {:else}
  <div class="body md" onclick={onClick}>
    {#if s.text.trim()}
      {@html md.render(s.text)}
    {:else if running}
      <span class="faint">Working…</span>
    {/if}
  </div>
  {/if}

  {#if err}
    <div class="notice err" role="alert">
      <strong>{ERROR_LABEL[err[0]]}</strong> <span class="mono small">{err[1]}</span>
      {#if fallback && offersFallback(err[0]) && onfallback}
        <div class="fallback">
          {fallback.text}
          <button onclick={() => onfallback(fallback)}>Use {agentLabel(fallback.agent)}</button>
        </div>
      {/if}
    </div>
  {/if}

  {#if changed.length}
    <footer>
      <span class="small">Files changed:</span>
      {#each changed.slice(0, 8) as f (f)}<code class="small">{f}</code>{/each}
      {#if changed.length > 8}<span class="faint small">+{changed.length - 8} more</span>{/if}
      <span class="spacer"></span>
      {#if !running && run.changed && onreview}<button class="ghost" onclick={() => onreview(run.id)}>Review changes</button>{/if}
      {#if !running && run.changed && onrejectall}<button class="ghost danger" onclick={() => onrejectall(run.id)}>Reject all</button>{/if}
    </footer>
  {/if}
</article>

<style>
  .card {
    border: 1px solid var(--border);
    border-left: 3px solid var(--accent);
    border-radius: var(--radius);
    background: var(--panel);
    padding: 6px 8px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .card.failed {
    border-left-color: var(--red);
  }
  .card.unrestricted {
    border-color: var(--red);
  }
  header,
  footer {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }
  .who {
    font-weight: 600;
  }
  .role {
    font-size: 11px;
    border: 1px solid var(--border);
    border-radius: 3px;
    padding: 0 4px;
  }
  .small {
    font-size: 11px;
  }
  .spacer {
    flex: 1;
  }
  .tools ul {
    list-style: none;
    margin: 2px 0;
    padding: 0;
  }
  .tools li {
    display: flex;
    gap: 6px;
    font-size: 12px;
    min-width: 0;
  }
  .tools li.bad {
    color: var(--err-fg);
  }
  .clip {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .md :global(p) {
    margin: 4px 0;
  }
  .md :global(pre) {
    overflow: auto;
  }
  .fallback {
    margin-top: 4px;
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .danger {
    color: var(--err-fg);
  }
  .note {
    font-style: italic;
  }
  .findings ul {
    list-style: none;
    margin: 4px 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .findings li {
    font-size: 12px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .verdict {
    display: flex;
    gap: 6px;
    align-items: baseline;
    flex-wrap: wrap;
    color: var(--err-fg);
  }
  .verdict.approve {
    color: var(--ok-fg, var(--accent));
  }
  .verdict span {
    color: var(--fg);
  }
  .sev {
    font-size: 10px;
    text-transform: uppercase;
    border: 1px solid var(--border);
    border-radius: 3px;
    padding: 0 4px;
    margin-right: 4px;
  }
  .sev-blocker,
  .sev-major {
    color: var(--err-fg);
    border-color: var(--err-fg);
  }
  .f-title {
    margin-left: 4px;
  }
  .f-more {
    margin: 2px 0 0 4px;
  }
</style>
