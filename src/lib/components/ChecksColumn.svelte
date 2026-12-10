<script lang="ts">
  import { api, type Diagnostic, type ProjectCheck } from "../api";
  import { app, closeColumn, errorText, openFile, toast } from "../state.svelte";
  import { cancelCheck, checks, checksSummary, configuredChecks, refreshChecks, runCheck, runChecks, saveChecks } from "../checks.svelte";
  import { checksApi } from "../checksapi";
  import SelfUpgrade from "./SelfUpgrade.svelte";
  import { DEFAULT_TIMEOUT_SECS, STATUS_LABEL, checkTitle, diagnosticTarget, formatAgo, formatDuration, missingSuggestions, summaryText, uniqueId, validateChecks } from "../checks";

  // Named project checks (.maker/config.json "checks"): run them, read the
  // result, jump to a diagnostic, and edit the list. A check runs only when
  // asked for here or, after approval, by an agent through run_check.
  let { index }: { index: number } = $props();

  /** Diagnostics drawn per check; the rest are counted. */
  const SHOWN = 100;
  /** Live output lines drawn while a check runs. */
  const LIVE_LINES = 300;

  const list = $derived(configuredChecks());
  const summary = $derived(checksSummary());
  const busy = $derived(Object.keys(checks.running).length > 0);

  let runningAll = $state(false);
  let outputOpen = $state<Record<string, boolean>>({});
  let now = $state(Date.now());

  // Editing works on a copy; nothing changes until Save.
  let draft = $state<ProjectCheck[] | null>(null);
  let problems = $state<string[]>([]);
  let saving = $state(false);
  let suggested = $state<ProjectCheck[]>([]);
  const toAdd = $derived(missingSuggestions(suggested, draft ?? list));

  // Results belong to a project: reload them, and the suggestions, when it changes.
  const projectRoot = $derived(app.project?.root);
  $effect(() => {
    const root = projectRoot;
    draft = null;
    problems = [];
    suggested = [];
    void refreshChecks();
    if (root) void checksApi.suggest().then((s) => app.project?.root === root && (suggested = s), () => undefined);
  });

  // Elapsed times tick every second while something runs, otherwise now and then.
  $effect(() => {
    const t = setInterval(() => (now = Date.now()), busy ? 1000 : 20000);
    return () => clearInterval(t);
  });

  // Keep the live output scrolled to its end.
  function follow(el: HTMLElement, _lines: number): { update: (n: number) => void } {
    const go = (): void => void (el.scrollTop = el.scrollHeight);
    go();
    return { update: go };
  }

  async function runAll(): Promise<void> {
    if (runningAll) return;
    runningAll = true;
    try {
      const s = await runChecks();
      toast(`Checks: ${summaryText(s)}`, s.ok ? "ok" : "error");
    } finally {
      runningAll = false;
    }
  }

  async function runOne(id: string): Promise<void> {
    const r = await runCheck(id);
    // A run that could not start leaves no result behind, so say why here.
    if (r.status === "error" && !checks.results[id]) toast(`${id}: ${r.error}`, "error", 8000);
  }

  function jump(d: Diagnostic): void {
    if (!app.project) return;
    const t = diagnosticTarget(d, app.project.root);
    if (t) openFile(t.path, t.reveal);
  }

  const canJump = (d: Diagnostic): boolean => !!app.project && !!diagnosticTarget(d, app.project.root);
  const basename = (p: string): string => p.split(/[\\/]/).pop() ?? p;

  function startEdit(withSuggested = false): void {
    const copy = $state.snapshot(list) as ProjectCheck[];
    draft = withSuggested ? [...copy, ...missingSuggestions($state.snapshot(suggested) as ProjectCheck[], copy)] : copy;
    problems = [];
  }

  function addRow(): void {
    if (!draft) return;
    draft.push({ id: uniqueId("check", draft), command: "" });
  }

  function addSuggested(): void {
    if (!draft) return;
    draft.push(...($state.snapshot(toAdd) as ProjectCheck[]));
  }

  async function save(): Promise<void> {
    if (!draft || saving) return;
    const next = $state.snapshot(draft) as ProjectCheck[];
    const issues = validateChecks(next);
    if (issues.length) {
      problems = issues.map((i) => `${i.field.replace(/^checks\[(\d+)\]\./, (_, n) => `Check ${Number(n) + 1}, `)}: ${i.message}`);
      return;
    }
    saving = true;
    try {
      await saveChecks(next);
      draft = null;
      problems = [];
      toast("Checks saved", "ok", 1500);
    } catch (e) {
      problems = [errorText(e)];
    } finally {
      saving = false;
    }
  }

  /** Agents ask before the first run of each check; this answers for all of them at once. */
  async function preApprove(): Promise<void> {
    try {
      for (const c of list) await api.mcpGrant("run_check", c.id);
      toast("Agents may run these checks without asking, until 10 minutes idle or a project switch.", "ok", 6000);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }
</script>

<section class="col" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Checks</span>
    {#if list.length && !draft}
      <span class="sum" class:ok={summary.ok} class:bad={summary.failed.length > 0} class:amber={summary.running.length > 0} role="status">{summaryText(summary)}</span>
    {/if}
    <span class="spacer"></span>
    {#if !draft}
      {#if list.length}
        <button class="primary" onclick={runAll} disabled={runningAll || busy} title="Run every check, one after another">{runningAll ? "Running…" : "Run all"}</button>
      {/if}
      {#if app.project}<button class="ghost" onclick={() => startEdit()} title="Add, change or remove checks (.maker/config.json)">Edit</button>{/if}
    {/if}
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  {#if checks.error}<div class="notice err">{checks.error}</div>{/if}
  {#each problems as p (p)}<div class="notice err">{p}</div>{/each}

  <div class="col-body">
    <!-- Shown only when this project is the app's own source and this window runs a build of it. -->
    {#if app.project && !draft}<SelfUpgrade />{/if}
    {#if !app.project}
      <p class="faint">Open a project to run its checks.</p>
    {:else if draft}
      <p class="dim small">Each check is a command line run in the project folder. It runs only when you press Run, or when an agent asks and you approve.</p>
      {#each draft as c, i (i)}
        <fieldset class="edit">
          <div class="pair">
            <label><span>Id</span><input type="text" class="mono" bind:value={c.id} placeholder="test" spellcheck="false" /></label>
            <label><span>Label</span><input type="text" value={c.label ?? ""} oninput={(e) => (c.label = e.currentTarget.value)} placeholder={c.command || "shown in the list"} /></label>
          </div>
          <label><span>Command</span><input type="text" class="mono" bind:value={c.command} placeholder="npm test" spellcheck="false" /></label>
          <div class="pair">
            <label><span>Folder</span><input type="text" class="mono" value={c.cwd ?? ""} oninput={(e) => (c.cwd = e.currentTarget.value || null)} placeholder=". (project root)" spellcheck="false" /></label>
            <label><span>Timeout (s)</span><input type="number" min="1" max="14400" value={c.timeout_secs ?? ""} oninput={(e) => (c.timeout_secs = e.currentTarget.value ? Number(e.currentTarget.value) : null)} placeholder={String(DEFAULT_TIMEOUT_SECS)} /></label>
          </div>
          <label title="Only needed for tools the built-in parsers do not know (they read tsc, svelte-check, vitest, cargo, rustc and gcc-style output). Named groups: file, line, col, severity, message.">
            <span>Error regex</span><input type="text" class="mono" value={c.error_regex ?? ""} oninput={(e) => (c.error_regex = e.currentTarget.value || null)} placeholder={"optional: (?P<file>…):(?P<line>\\d+): (?P<message>.*)"} spellcheck="false" />
          </label>
          <div class="row end"><button class="ghost" onclick={() => draft?.splice(i, 1)}>Remove</button></div>
        </fieldset>
      {/each}
      {#if !draft.length}<p class="faint">No checks. Add one, or add the suggested ones.</p>{/if}
      <div class="row">
        <button onclick={addRow}>Add check</button>
        {#if toAdd.length}
          <button onclick={addSuggested} title={toAdd.map((s) => s.command).join("\n")}>Add suggested ({toAdd.length})</button>
        {/if}
        <span class="spacer"></span>
        <button class="ghost" onclick={() => ((draft = null), (problems = []))}>Cancel</button>
        <button class="primary" onclick={save} disabled={saving}>Save</button>
      </div>
      {#if toAdd.length}
        <p class="faint small">Suggested from this project's files: {#each toAdd as s, i (s.id)}{i ? ", " : ""}<span class="mono">{s.command}</span>{/each}. Nothing runs until you save and press Run.</p>
      {/if}
    {:else if !list.length}
      <p>This project has no checks yet.</p>
      <p class="dim">A check is a command that verifies the project: a type check, the tests, a linter. You run them here, and an agent can run them (after you approve) to verify its own work.</p>
      {#if suggested.length}
        <p class="dim">Suggested from this project's files:</p>
        <ul class="sugg mono">
          {#each suggested as s (s.id)}<li>{s.command}</li>{/each}
        </ul>
        <div class="row">
          <button class="primary" onclick={() => startEdit(true)}>Add suggested…</button>
          <button class="ghost" onclick={() => startEdit()}>Write my own</button>
        </div>
        <p class="faint small">You review and save them first. Nothing runs before that.</p>
      {:else}
        <div class="row"><button class="primary" onclick={() => startEdit()}>Add a check</button></div>
      {/if}
    {:else}
      {#each list as c (c.id)}
        {@const run = checks.running[c.id]}
        {@const r = checks.results[c.id]}
        {@const log = checks.logs[c.id] ?? []}
        <article class="check {run ? 'running' : (r?.status ?? 'idle')}">
          <div class="head">
            <span class="dot" aria-hidden="true"></span>
            <div class="what">
              <div class="title">{checkTitle(c)}</div>
              {#if checkTitle(c) !== c.command}<div class="cmd mono faint">{c.command}</div>{/if}
            </div>
            <div class="state">
              {#if run}
                <span class="amber">running {formatDuration(Math.max(0, now - run.started_ms))}</span>
                {#if run.origin === "tool"}<span class="faint small">by an agent</span>{/if}
              {:else if r}
                <span class={r.status === "passed" ? "ok" : r.status === "cancelled" ? "faint" : "bad"}>{STATUS_LABEL[r.status]}</span>
                <span class="faint small">{formatDuration(r.duration_ms)} · {formatAgo(r.finished_ms, now)}{checks.origins[c.id] === "tool" ? " · by an agent" : ""}</span>
              {:else}
                <span class="faint">not run</span>
              {/if}
            </div>
            {#if run}
              <button onclick={() => cancelCheck(c.id)} title="Stop this check">Stop</button>
            {:else}
              <button onclick={() => runOne(c.id)} disabled={runningAll} title={`Run: ${c.command}`}>Run</button>
            {/if}
          </div>

          {#if run}
            {#if log.length}<pre class="out mono live" use:follow={log.length}>{log.slice(-LIVE_LINES).join("\n")}</pre>{/if}
          {:else if r}
            {#if r.error}<p class="bad small">{r.error}</p>{/if}
            {#if r.status !== "error" && (r.errors || r.warnings || (r.exit_code !== null && r.exit_code !== 0) || r.cwd !== ".")}
              <p class="counts small">
                {#if r.errors}<span class="bad">{r.errors} error{r.errors === 1 ? "" : "s"}</span>{/if}
                {#if r.warnings}<span class="amber">{r.warnings} warning{r.warnings === 1 ? "" : "s"}</span>{/if}
                {#if r.exit_code !== null && r.exit_code !== 0}<span class="faint">exit code {r.exit_code}</span>{/if}
                {#if r.cwd !== "."}<span class="faint">in {r.cwd}</span>{/if}
              </p>
            {/if}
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
              {#if r.diagnostics.length > SHOWN}<p class="faint small">{r.diagnostics.length - SHOWN} more not shown.</p>{/if}
            {/if}
            {#if r.output_tail}
              <details bind:open={() => outputOpen[c.id] ?? (r.status !== "passed" && !r.diagnostics.length), (v) => (outputOpen[c.id] = v)}>
                <summary class="faint small">output{r.output_truncated ? " (end)" : ""}</summary>
                <pre class="out mono">{r.output_tail}</pre>
              </details>
            {/if}
          {/if}
        </article>
      {/each}
      <div class="row foot">
        <button class="ghost small" onclick={preApprove} title="An agent (for example a Claude Code run) asks before the first run of each check. This approves all of them for this session: until 10 minutes idle or a project switch.">Let agents run these without asking</button>
      </div>
    {/if}
  </div>
</section>

<style>
  .small {
    font-size: 12px;
  }
  .sum {
    font-size: 12px;
    color: var(--fg-dim);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sum.ok {
    color: var(--green);
  }
  .sum.bad {
    color: var(--red);
  }
  .sum.amber {
    color: var(--amber);
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 10px 0;
  }
  .row.end {
    justify-content: flex-end;
    margin: 0;
  }
  .row.foot {
    margin-top: 16px;
  }
  .check {
    border: 1px solid var(--border);
    border-left: 3px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--panel);
    padding: 8px 10px;
    margin-bottom: 10px;
  }
  .check.passed {
    border-left-color: var(--green);
  }
  .check.failed,
  .check.timed_out,
  .check.error {
    border-left-color: var(--red);
  }
  .check.running {
    border-left-color: var(--amber);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .dot {
    flex: none;
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: var(--fg-faint);
  }
  .passed .dot {
    background: var(--green);
  }
  .failed .dot,
  .timed_out .dot,
  .error .dot {
    background: var(--red);
  }
  .running .dot {
    background: var(--amber);
    animation: pulse 1.1s ease-in-out infinite;
  }
  @keyframes pulse {
    50% {
      opacity: 0.3;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .running .dot {
      animation: none;
    }
  }
  .what {
    flex: 1;
    min-width: 0;
  }
  .title,
  .cmd {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .cmd {
    font-size: 11px;
  }
  .state {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    white-space: nowrap;
    font-size: 12px;
  }
  .counts {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    margin: 8px 0 0;
  }
  .diags {
    list-style: none;
    padding: 0;
    margin: 8px 0 0;
  }
  .diags li {
    padding: 5px 8px;
    border-left: 2px solid var(--red);
    margin-bottom: 4px;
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
  }
  button.loc {
    min-height: auto;
    padding: 0 4px;
    color: var(--cyan);
    border: none;
  }
  details {
    margin-top: 6px;
  }
  summary {
    cursor: pointer;
  }
  .out {
    max-height: 280px;
    overflow: auto;
    margin: 6px 0 0;
    padding: 6px 8px;
    font-size: 11px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--fg-dim);
    background: var(--panel-2);
    border-radius: var(--radius);
  }
  .sugg {
    margin: 4px 0 10px;
    padding-left: 18px;
    color: var(--fg-dim);
  }
  .edit {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel);
    padding: 8px 10px;
    margin: 0 0 10px;
    display: grid;
    gap: 6px;
  }
  .edit label {
    display: grid;
    grid-template-columns: 84px 1fr;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .edit label > span {
    color: var(--fg-dim);
    font-size: 12px;
  }
  .edit input {
    width: 100%;
    min-width: 0;
  }
  .pair {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
  }
</style>
