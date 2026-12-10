<script lang="ts">
  import { app } from "../state.svelte";
  import { checks, configuredChecks, refreshChecks, runChecks } from "../checks.svelte";
  import { formatDuration } from "../checks";
  import { cancelUpgrade, refreshUpgrade, restoreLive, rollbackUpgrade, startLive, startUpgrade, stopLive, upgrade, upgradeAvailable, upgradeBusy } from "../upgrade.svelte";
  import { PHASE_LABEL, ROLLBACK_STEPS, UPGRADE_STEPS, canCancel, confirmSteps, formatWhen, isBusy, outcomeText, rollbackSteps, stepState, verification } from "../upgrade";

  // Self-upgrade (self-hosting roadmap S5). Renders nothing unless the open
  // project is the app's own source and the running binary was built from
  // it, so it can be mounted anywhere:
  //
  //   <SelfUpgrade />            a titled section
  //   <SelfUpgrade open />       expanded from the start
  //
  // Everything that restarts or rebuilds is behind a button here and a
  // confirmation that lists what will happen. Nothing else starts it.
  let { open = false }: { open?: boolean } = $props();

  /** Log lines drawn; the file `.maker/cache/upgrade/upgrade.log` has all of them. */
  const SHOWN = 400;

  // svelte-ignore state_referenced_locally (the prop is only the starting value)
  let expanded = $state(open);
  let confirming = $state<null | "upgrade" | "rollback">(null);
  let logOpen = $state<boolean | null>(null);
  let liveOpen = $state(false);
  let runningChecks = $state(false);
  let now = $state(Date.now());

  const available = $derived(upgradeAvailable());
  const st = $derived(upgrade.status);
  const run = $derived(upgrade.run);
  const busy = $derived(upgradeBusy());
  const list = $derived(configuredChecks());
  const verdict = $derived(verification(list, checks.results, Object.keys(checks.running), st?.source_changed_ms ?? null));
  const outcome = $derived(run ? outcomeText(run) : null);
  const steps = $derived(run?.mode === "rollback" ? ROLLBACK_STEPS : UPGRADE_STEPS);
  const failed = $derived(outcome?.kind === "error");
  const showLog = $derived(logOpen ?? (busy || failed));

  // The answer belongs to a project: ask again when it changes.
  const projectRoot = $derived(app.project?.root);
  $effect(() => {
    void projectRoot;
    confirming = null;
    void refreshUpgrade();
  });

  // While the panel is open: the newest source change and the binary on disk
  // move without any event (an agent edits, a terminal builds).
  $effect(() => {
    if (!available || !expanded) return;
    void refreshChecks();
    const t = setInterval(() => {
      now = Date.now();
      if (!busy) void refreshUpgrade();
    }, 15000);
    const onFocus = (): void => void (!busy && refreshUpgrade());
    window.addEventListener("focus", onFocus);
    return () => {
      clearInterval(t);
      window.removeEventListener("focus", onFocus);
    };
  });

  // Checks that just finished change the verdict's "since the last change" side.
  const resultStamp = $derived(Object.values(checks.results).reduce((n, r) => Math.max(n, r.finished_ms), 0));
  $effect(() => {
    void resultStamp;
    if (available && expanded && !busy) void refreshUpgrade();
  });

  // Keep a log scrolled to its end.
  function follow(el: HTMLElement, _lines: number): { update: (n: number) => void } {
    const go = (): void => void (el.scrollTop = el.scrollHeight);
    go();
    return { update: go };
  }

  async function verify(): Promise<void> {
    if (runningChecks) return;
    runningChecks = true;
    try {
      await runChecks();
    } finally {
      runningChecks = false;
      void refreshUpgrade();
    }
  }

  function go(): void {
    confirming = null;
    logOpen = null;
    void startUpgrade();
  }

  function goBack(): void {
    confirming = null;
    logOpen = null;
    void rollbackUpgrade();
  }
</script>

{#if available && st}
  <section class="upgrade" aria-label="Self-upgrade">
    <button class="ghost head" onclick={() => (expanded = !expanded)} aria-expanded={expanded}>
      <span class="tw" aria-hidden="true">{expanded ? "▾" : "▸"}</span>
      <span class="title">Self-upgrade</span>
      {#if busy && run}
        <span class="amber small">{PHASE_LABEL[run.phase]}…</span>
      {:else if upgrade.live.running}
        <span class="amber small">live-reload session running</span>
      {:else if st.disk_changed}
        <span class="amber small">a different build is on disk</span>
      {:else}
        <span class="faint small">this window runs a build of this project</span>
      {/if}
    </button>

    {#if expanded}
      <div class="body">
        <dl class="info">
          <dt>Running</dt>
          <dd class="mono" title={st.exe ?? ""}>{st.exe}</dd>
          <dt>Built</dt>
          <dd>{formatWhen(st.built_ms)} <span class="faint">({st.profile}), started {formatWhen(st.started_ms)}</span></dd>
          {#if st.last && !busy}
            <dt>Last run</dt>
            <dd>
              <span class={st.last.state.outcome === "switched" ? "ok" : st.last.state.outcome === "unchanged" || st.last.state.outcome === "cancelled" ? "faint" : "bad"}>{(st.last.state.outcome ?? "").replace(/_/g, " ")}</span>
              <span class="faint">{st.last.state.mode === "rollback" ? "(roll back) " : ""}{formatWhen(st.last.finished_ms)}</span>
            </dd>
          {/if}
        </dl>
        {#if st.disk_changed && !busy}
          <p class="note warn">The binary on disk is not the one this window started from (it was rebuilt, or rolled back). "Rebuild and restart" builds, tests and switches to the current source.</p>
        {/if}
        {#if !st.bridge_exists}
          <p class="note warn">The MCP bridge <span class="mono">mn-mcp-server</span> is not built yet; agent runs need it. The default build makes it.</p>
        {/if}

        <div class="verify" class:ok={verdict.ok} class:warn={!verdict.ok}>
          <div class="row">
            <span class="grow">{verdict.ok ? "Verified." : "Not verified."} {verdict.text}</span>
            {#if list.length}
              <button onclick={verify} disabled={runningChecks || busy || verdict.running.length > 0} title="Run every configured check, one after another">{runningChecks ? "Running…" : "Run checks"}</button>
            {/if}
          </div>
          {#if list.length}
            <ul class="results">
              {#each list as c (c.id)}
                {@const r = checks.results[c.id]}
                <li>
                  <span class="mono">{c.id}</span>
                  {#if checks.running[c.id]}
                    <span class="amber">running</span>
                  {:else if !r}
                    <span class="faint">not run</span>
                  {:else}
                    <span class={r.status === "passed" ? "ok" : "bad"}>{r.status.replace(/_/g, " ")}</span>
                    <span class="faint">{formatDuration(r.duration_ms)}, {formatWhen(r.finished_ms)}{verdict.stale.includes(c.id) ? ", before the last source change" : ""}</span>
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}
          {#if !verdict.ok && st.source_changed_file && verdict.stale.length}
            <p class="faint small">Last change: <span class="mono">{st.source_changed_file}</span>, {formatWhen(st.source_changed_ms)}.</p>
          {/if}
          {#if !verdict.ok}
            <p class="small">You can still upgrade: the new build is self-tested before the switch, and rolled back if it does not come up. That test does not replace the checks.</p>
          {/if}
        </div>

        {#if busy && run}
          <ol class="steps" aria-label="Progress">
            {#each steps as s (s.phase)}
              {@const where = run.phase === "restoring" ? "todo" : stepState(steps, s.phase, run.phase)}
              <li class={where}>
                <span class="mark" aria-hidden="true">{where === "done" ? "✓" : where === "now" ? "●" : "○"}</span>
                {s.label}
              </li>
            {/each}
            {#if run.phase === "restoring"}
              <li class="now"><span class="mark" aria-hidden="true">●</span> Restore the previous build</li>
            {/if}
          </ol>
          <div class="row">
            <span class="amber grow" role="status">{PHASE_LABEL[run.phase]}…</span>
            <button onclick={cancelUpgrade} disabled={!canCancel(run)} title="Stop and put the previous build back">Cancel</button>
          </div>
        {:else if confirming === "upgrade"}
          <div class="confirm" role="alertdialog" aria-label="Rebuild and restart">
            <p><strong>Rebuild and restart Maker's Notebook?</strong></p>
            <ol>
              {#each confirmSteps(st) as line (line)}<li>{line}</li>{/each}
            </ol>
            {#if !st.commands_configured}
              <p class="faint small">Default build for this repository. Change it in <span class="mono">.maker/config.json</span> under <span class="mono">"upgrade": {"{"} "commands": […] {"}"}</span>.</p>
            {:else}
              <p class="small amber">These commands come from <span class="mono">.maker/config.json</span>. Read them before you continue.</p>
            {/if}
            {#if !verdict.ok}<p class="small amber">{verdict.text}</p>{/if}
            <div class="row end">
              <button class="ghost" onclick={() => (confirming = null)}>Cancel</button>
              <button class="primary" onclick={go}>Rebuild and restart</button>
            </div>
          </div>
        {:else if confirming === "rollback"}
          <div class="confirm" role="alertdialog" aria-label="Roll back to previous build">
            <p><strong>Roll back to the build saved {formatWhen(st.previous?.saved_ms)}?</strong></p>
            <ol>
              {#each rollbackSteps(st) as line (line)}<li>{line}</li>{/each}
            </ol>
            <p class="faint small">The source is not touched. The next "Rebuild and restart" builds it again.</p>
            <div class="row end">
              <button class="ghost" onclick={() => (confirming = null)}>Cancel</button>
              <button class="warn" onclick={goBack}>Roll back and restart</button>
            </div>
          </div>
        {:else}
          <div class="row">
            <button class="primary" onclick={() => (confirming = "upgrade")} disabled={upgrade.live.running} title={upgrade.live.running ? "Stop the live-reload session first" : "Build the current source, test the new binary and switch to it. Asks first."}>Rebuild and restart…</button>
            {#if st.previous?.differs}
              <button onclick={() => (confirming = "rollback")} disabled={upgrade.live.running} title={`Switch back to the build saved ${formatWhen(st.previous.saved_ms)}. Asks first.`}>Roll back to previous build…</button>
            {/if}
          </div>
        {/if}

        {#if outcome && !busy}
          <p class="note {outcome.kind === 'error' ? 'err' : outcome.kind === 'ok' ? 'good' : ''}" role="status">{outcome.text}</p>
        {/if}
        {#if upgrade.error}<p class="note err">{upgrade.error}</p>{/if}

        {#if upgrade.log.length}
          <details bind:open={() => showLog, (v) => (logOpen = v)}>
            <summary class="faint small">Build and self-test log ({upgrade.log.length} line{upgrade.log.length === 1 ? "" : "s"})</summary>
            <pre class="out mono" use:follow={upgrade.log.length}>{upgrade.log.slice(-SHOWN).join("\n")}</pre>
            {#if upgrade.log.length > SHOWN}<p class="faint small">The whole log is in <span class="mono">.maker/cache/upgrade/upgrade.log</span>.</p>{/if}
          </details>
        {/if}

        <div class="live">
          <div class="row">
            <span class="grow">
              <strong>Live frontend</strong>
              <span class="faint small">
                {#if upgrade.live.running}running{st.live?.started_ms ? ` for ${formatDuration(Math.max(0, now - st.live.started_ms))}` : ""}{:else}hot reload in a second window{/if}
              </span>
            </span>
            {#if upgrade.live.running}
              <button onclick={stopLive} title="Stop the session and put the binaries on disk back">Stop</button>
            {:else}
              <button onclick={() => ((liveOpen = true), void startLive())} disabled={busy} title={`Runs: ${st.live?.command ?? ""}`}>Start live-reload session</button>
            {/if}
          </div>
          <p class="faint small">
            Runs <span class="mono">{st.live?.command}</span>: a development window that reloads when files under <span class="mono">src/</span> change, with its own settings folder. Rust changes rebuild and restart that window, not this one. While it runs, the binary on disk is a
            development build; it is put back when the session stops.
          </p>
          {#if st.live?.unrestored && !upgrade.live.running}
            <p class="note warn">
              A live session ended without putting the binaries back: the app binary on disk may be a development build that needs the dev server.
              <button onclick={restoreLive}>Put them back</button>
            </p>
          {/if}
          {#if upgrade.live.exit && !upgrade.live.running}<p class="faint small">Last session: {upgrade.live.exit}.</p>{/if}
          {#if upgrade.live.log.length}
            <details bind:open={liveOpen}>
              <summary class="faint small">Session output ({upgrade.live.log.length} line{upgrade.live.log.length === 1 ? "" : "s"})</summary>
              <pre class="out mono" use:follow={upgrade.live.log.length}>{upgrade.live.log.slice(-SHOWN).join("\n")}</pre>
            </details>
          {/if}
        </div>
      </div>
    {/if}
  </section>
{/if}

<style>
  .upgrade {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel);
    margin: 0 0 12px;
  }
  .head {
    width: 100%;
    justify-content: flex-start;
    gap: 8px;
    padding: 6px 10px;
    min-width: 0;
  }
  .tw {
    width: 12px;
    color: var(--fg-faint);
  }
  .title {
    font-weight: 600;
  }
  .head .small {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .small {
    font-size: 12px;
  }
  .body {
    padding: 4px 10px 10px;
    border-top: 1px solid var(--border);
  }
  .info {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 2px 12px;
    margin: 8px 0;
    font-size: 12px;
  }
  .info dt {
    color: var(--fg-dim);
  }
  .info dd {
    margin: 0;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 8px 0;
    flex-wrap: wrap;
  }
  .row.end {
    justify-content: flex-end;
    margin-bottom: 0;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .note {
    margin: 8px 0;
    padding: 6px 10px;
    font-size: 12px;
    border-left: 2px solid var(--border-strong);
    background: var(--panel-2);
    border-radius: var(--radius);
    overflow-wrap: anywhere;
  }
  .note.warn {
    border-left-color: var(--amber);
    background: var(--amber-dim);
    color: var(--warn-fg);
  }
  .note.err {
    border-left-color: var(--red);
    background: color-mix(in srgb, var(--red) 12%, transparent);
    color: var(--err-fg);
  }
  .note.good {
    border-left-color: var(--green);
    color: var(--ok-fg);
  }
  .note button {
    margin-left: 8px;
  }
  .verify {
    margin: 8px 0;
    padding: 2px 10px 6px;
    border-left: 2px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--panel-2);
    font-size: 12px;
  }
  .verify.ok {
    border-left-color: var(--green);
  }
  .verify.warn {
    border-left-color: var(--amber);
  }
  .verify p {
    margin: 4px 0;
  }
  .results {
    list-style: none;
    margin: 0 0 4px;
    padding: 0;
  }
  .results li {
    display: flex;
    gap: 10px;
    padding: 1px 0;
    min-width: 0;
    flex-wrap: wrap;
  }
  .steps {
    list-style: none;
    margin: 10px 0 4px;
    padding: 0;
    font-size: 12px;
  }
  .steps li {
    display: flex;
    gap: 8px;
    padding: 2px 0;
    color: var(--fg-faint);
  }
  .steps li.done {
    color: var(--fg-dim);
  }
  .steps li.done .mark {
    color: var(--green);
  }
  .steps li.now {
    color: var(--fg);
  }
  .steps li.now .mark {
    color: var(--amber);
    animation: pulse 1.1s ease-in-out infinite;
  }
  .mark {
    width: 12px;
    text-align: center;
  }
  @keyframes pulse {
    50% {
      opacity: 0.3;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .steps li.now .mark {
      animation: none;
    }
  }
  .confirm {
    margin: 8px 0;
    padding: 8px 10px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--panel-2);
  }
  .confirm p {
    margin: 0 0 6px;
  }
  .confirm ol {
    margin: 0 0 8px;
    padding-left: 20px;
    font-size: 12px;
    color: var(--fg-dim);
    overflow-wrap: anywhere;
  }
  .confirm li {
    margin: 2px 0;
  }
  details {
    margin-top: 6px;
  }
  summary {
    cursor: pointer;
  }
  .out {
    max-height: 320px;
    overflow: auto;
    margin: 6px 0 0;
    padding: 6px 8px;
    font-size: 11px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--fg-dim);
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .live {
    margin-top: 12px;
    padding-top: 4px;
    border-top: 1px solid var(--border);
  }
  .live p {
    margin: 4px 0;
  }
</style>
