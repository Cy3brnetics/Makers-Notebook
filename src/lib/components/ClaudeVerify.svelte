<script lang="ts">
  import type { Diagnostic } from "../api";
  import type { RunRecord } from "../claudeapi";
  import { VERIFY_LABEL, fixPrompt, formatDuration } from "../claude";
  import { claude, refreshVerification, startRun, verifyRun } from "../claude.svelte";
  import { STATUS_LABEL, diagnosticTarget, formatAgo } from "../checks";
  import { checks, configuredChecks } from "../checks.svelte";
  import type { CheckStatus } from "../checksapi";
  import { app, openFile, openSingleton } from "../state.svelte";

  // Self-hosting roadmap S4/S6: is this run verified? A run is verified
  // only when every configured check passed after its last change and the
  // project has not changed since (decided in mn_claude::verify). The
  // checks run through the same store as the Checks column.
  let { run }: { run: RunRecord } = $props();

  /** Diagnostics shown per failing check. */
  const SHOWN = 12;

  const v = $derived(claude.verification);
  const outcome = $derived(run.checks ?? null);
  const configured = $derived(configuredChecks().map((c) => c.id));
  const checking = $derived(claude.checking === run.id);
  const runningNow = $derived(Object.keys(checks.running));
  const failing = $derived((outcome?.results ?? []).filter((r) => r.status !== "passed"));
  /** Failing diagnostics can go back to the agent when the session can be continued. */
  const canFix = $derived(v?.status === "checks_failed" && !!run.session_id && !claude.running && !claude.checking);

  // The checks list was edited (or just loaded): the status depends on it.
  $effect(() => {
    void configured.join("\n");
    void run.id;
    void refreshVerification();
  });

  const statusLabel = (s: string): string => STATUS_LABEL[s as CheckStatus] ?? s;
  const canJump = (d: Diagnostic): boolean => !!app.project && !!diagnosticTarget(d, app.project.root);
  const basename = (p: string): string => p.split(/[\\/]/).pop() ?? p;

  function jump(d: Diagnostic): void {
    if (!app.project) return;
    const t = diagnosticTarget(d, app.project.root);
    if (t) openFile(t.path, t.reveal);
  }

  async function fix(): Promise<void> {
    const text = fixPrompt(failing);
    if (text) await startRun(text, true);
  }
</script>

{#if run.status !== "running"}
  <div class="verify" data-status={v?.status ?? "unknown"}>
    <div class="vhead">
      <span class="badge" role="status">{v ? VERIFY_LABEL[v.status] : "Checking status…"}</span>
      <span class="spacer"></span>
      {#if checking}
        <span class="faint">Running {runningNow.length ? runningNow.join(", ") : "checks"}…</span>
      {:else if configured.length}
        {#if canFix}
          <button class="ghost" onclick={fix} title="Continue this session with the failing diagnostics as the prompt">Fix these</button>
        {/if}
        <button onclick={verifyRun} disabled={claude.running || !!claude.checking} title="Save open editors, then run every configured check ({configured.join(', ')})">
          {outcome ? "Run checks again" : "Run checks"}
        </button>
      {:else}
        <button class="ghost" onclick={() => openSingleton("checks")} title="Open the Checks column to add checks for this project">Add checks</button>
      {/if}
    </div>
    {#if v}<p class="why">{v.reason}</p>{/if}
    {#if outcome}
      <ul class="results">
        {#each outcome.results as r (r.id)}
          <li>
            <div class="rrow" class:bad={r.status !== "passed"}>
              <span class="mark mono" aria-hidden="true">{r.status === "passed" ? "✓" : "✕"}</span>
              <span class="rname">{r.label || r.id}</span>
              <span class="faint">
                {statusLabel(r.status)}{r.errors ? ` · ${r.errors} ${r.errors === 1 ? "error" : "errors"}` : ""}{r.warnings ? ` · ${r.warnings} ${r.warnings === 1 ? "warning" : "warnings"}` : ""} · {formatDuration(r.duration_ms)}
              </span>
              {#if !configured.includes(r.id)}<span class="faint">(no longer configured)</span>{/if}
            </div>
            {#if r.status !== "passed"}
              {#if r.error}<p class="faint small detail">{r.error}</p>{/if}
              {#if r.diagnostics.length}
                <ul class="diags">
                  {#each r.diagnostics.slice(0, SHOWN) as d, i (i)}
                    <li class={d.severity}>
                      {#if d.file}
                        {#if canJump(d)}
                          <button class="ghost loc mono" onclick={() => jump(d)} title={`Open ${d.file}`}>{basename(d.file)}{d.line ? `:${d.line}` : ""}{d.line && d.column ? `:${d.column}` : ""}</button>
                        {:else}
                          <span class="loc mono faint" title="Outside the project">{d.file}{d.line ? `:${d.line}` : ""}</span>
                        {/if}
                      {/if}
                      <span>{d.message}</span>
                    </li>
                  {/each}
                </ul>
                {#if Math.max(r.errors + r.warnings, r.diagnostics.length) > SHOWN}
                  <p class="faint small detail">More in the <button class="ghost link" onclick={() => openSingleton("checks")}>Checks column</button>.</p>
                {/if}
              {:else if !r.error}
                <p class="faint small detail">No file positions in its output. The <button class="ghost link" onclick={() => openSingleton("checks")}>Checks column</button> has the output.</p>
              {/if}
            {/if}
          </li>
        {/each}
      </ul>
      <p class="faint small">Checks ran {formatAgo(outcome.finished_ms, Date.now())}.</p>
    {/if}
  </div>
{/if}

<style>
  .verify {
    margin-top: 8px;
    padding: 6px 8px;
    font-size: 12px;
    border: 1px solid var(--border);
    border-left: 2px solid var(--fg-faint);
    border-radius: var(--radius);
    background: var(--panel);
  }
  .verify[data-status="verified"] {
    border-left-color: var(--green);
  }
  .verify[data-status="checks_failed"] {
    border-left-color: var(--red);
  }
  .verify[data-status="not_verified"] {
    border-left-color: var(--amber);
  }
  .vhead,
  .rrow {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .vhead button {
    min-height: 0;
    padding: 2px 8px;
    font-size: 12px;
    flex: none;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .badge {
    font-weight: 600;
    white-space: nowrap;
  }
  .verify[data-status="verified"] .badge {
    color: var(--green);
  }
  .verify[data-status="checks_failed"] .badge {
    color: var(--red);
  }
  .verify[data-status="not_verified"] .badge {
    color: var(--warn-fg);
  }
  .why {
    margin: 4px 0 0;
    line-height: 1.45;
    color: var(--fg-dim);
  }
  .results {
    list-style: none;
    margin: 6px 0 0;
    padding: 0;
  }
  .results > li {
    padding: 2px 0;
  }
  .mark {
    flex: none;
    width: 1em;
    text-align: center;
    color: var(--green);
  }
  .rrow.bad .mark {
    color: var(--red);
  }
  .rname {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .detail {
    margin: 2px 0 2px 1.6em;
    line-height: 1.45;
  }
  .diags {
    list-style: none;
    padding: 0;
    margin: 4px 0 4px 1.6em;
  }
  .diags li {
    padding: 3px 8px;
    border-left: 2px solid var(--red);
    margin-bottom: 3px;
    background: color-mix(in srgb, var(--red) 7%, transparent);
    overflow-wrap: anywhere;
  }
  .diags li.warning {
    border-color: var(--amber);
    background: var(--amber-dim);
  }
  .diags li.note {
    border-color: var(--fg-faint);
    background: transparent;
  }
  .loc {
    margin-right: 6px;
    min-height: 0;
    padding: 0 2px;
    font-size: 12px;
    color: var(--accent);
  }
  .link {
    min-height: 0;
    padding: 0 2px;
    text-decoration: underline;
    color: inherit;
    font-size: inherit;
  }
  .verify > p.small {
    margin: 4px 0 0;
  }
</style>
