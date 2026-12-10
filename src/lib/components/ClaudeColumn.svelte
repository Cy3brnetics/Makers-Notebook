<script lang="ts">
  import { onMount, tick } from "svelte";
  import { app, closeColumn } from "../state.svelte";
  import { inTauri } from "../api";
  import { createRenderer } from "../markdown";
  import { claude, newConversation, recheckClaude, refreshAudit, refreshClaude, refreshFirewall, saveClaudeSettings, showRun, startRun, stopRun } from "../claude.svelte";
  import { auditLine, capText, capsEqual, capsSummary, dirtyTreeNote, formatCost, formatDuration, parseAllowText, parseCaps, runSummary, storedChecksLabel } from "../claude";
  import ClaudeReview from "./ClaudeReview.svelte";
  import SelfUpgrade from "./SelfUpgrade.svelte";
  import { settingsInput, type RunRecord } from "../claudeapi";

  // Self-hosting roadmap S2: Claude Code as an agent the app runs itself.
  // The run is a headless `claude -p` process in the project root; it uses
  // the Claude Code login on this machine, so no API key is involved.
  // S3: a finished run is reviewed on its own in ClaudeReview.
  let { index }: { index: number } = $props();

  // Raw HTML is disabled in this renderer, so agent output cannot inject markup.
  const md = createRenderer();
  const render = (t: string): string => md.render(t);

  let prompt = $state("");
  let allowText = $state("");
  let ask = $state(true);
  let model = $state("");
  let strictMcp = $state(true);
  let autoChecks = $state(false);
  let teachPlugins = $state(true);
  /** The four limits as typed; empty is "no limit". */
  let capsText = $state({ run_usd: "", run_turns: "", day_usd: "", day_turns: "" });
  let list: HTMLDivElement | undefined = $state();
  let now = $state(Date.now());

  const status = $derived(claude.status);
  const run = $derived(claude.run);
  const ready = $derived(!!status?.found && !!status.version);
  /** A finished run with a session can be continued. */
  const canFollowUp = $derived(!!run && !claude.running && !!run.session_id);
  /** Requests outside the allow-list reach the approval prompt only through the bridge. */
  const asking = $derived(!!claude.settings?.ask && !!status?.bridge);
  /** Uncommitted work in the tree: say that the run is tracked apart from it. */
  const dirtyNote = $derived(claude.running ? null : dirtyTreeNote(claude.uncommitted));
  /** The limits in the form; null while one of the boxes does not hold a limit. */
  const caps = $derived(parseCaps(capsText));
  const settingsDirty = $derived(
    !!claude.settings &&
      (parseAllowText(allowText).join("\n") !== claude.settings.allow.join("\n") ||
        ask !== claude.settings.ask ||
        model.trim() !== (claude.settings.model ?? "") ||
        strictMcp !== claude.settings.strict_mcp ||
        autoChecks !== claude.settings.auto_checks ||
        teachPlugins !== claude.settings.teach_plugins),
  );
  const capsDirty = $derived(!!claude.settings && (!caps || !capsEqual(caps, claude.settings.caps)));
  const firewall = $derived(claude.firewall);
  /** The privacy settings turn cloud models off: no run starts here. */
  const blocked = $derived(firewall?.blocked ?? null);

  function loadCaps(): void {
    const c = claude.settings?.caps;
    if (c) capsText = { run_usd: capText(c.run_usd), run_turns: capText(c.run_turns), day_usd: capText(c.day_usd), day_turns: capText(c.day_turns) };
  }

  function loadForm(): void {
    const s = claude.settings;
    if (!s) return;
    allowText = s.allow.join("\n");
    ask = s.ask;
    model = s.model ?? "";
    strictMcp = s.strict_mcp;
    autoChecks = s.auto_checks;
    teachPlugins = s.teach_plugins ?? true;
    loadCaps();
  }

  // Reload when the project changes; the settings and history are per project.
  $effect(() => {
    void app.project?.root;
    void refreshClaude().then(loadForm);
  });

  // Keep the newest entry in view while a run streams.
  $effect(() => {
    void claude.transcript.entries.length;
    void tick().then(() => list?.scrollTo({ top: list.scrollHeight }));
  });

  onMount(() => {
    const t = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(t);
  });

  async function send(): Promise<void> {
    const text = prompt.trim();
    if (!text || claude.running) return;
    if (await startRun(text, canFollowUp)) prompt = "";
  }

  function onPromptKey(e: KeyboardEvent): void {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void send();
    }
  }

  /** Save the form. The limits are saved from their own panel; an invalid box there never blocks this one. */
  async function saveSettings(withCaps = false): Promise<void> {
    const s = claude.settings;
    if (!s || (withCaps && !caps)) return;
    const next = withCaps
      ? settingsInput(s, { caps: caps ?? s.caps })
      : settingsInput(s, { allow: parseAllowText(allowText), ask, model: model.trim() || null, strict_mcp: strictMcp, auto_checks: autoChecks, teach_plugins: teachPlugins });
    if (!(await saveClaudeSettings(next))) return;
    if (withCaps) loadCaps();
    else {
      const typed = capsText;
      loadForm();
      capsText = typed;
    }
  }

  function resetAllow(): void {
    allowText = (claude.settings?.default_allow ?? []).join("\n");
  }

  // Links in agent output must not navigate the app window away.
  function onTranscriptClick(e: MouseEvent): void {
    if ((e.target as HTMLElement).closest("a")) e.preventDefault();
  }

  const statusWord: Record<RunRecord["status"], string> = { running: "Running", ok: "Done", error: "Failed", cancelled: "Stopped" };
  const when = (ms: number): string => new Date(ms).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
</script>

<section class="col" onfocusin={() => (app.focused = index)} style="--col-w: 620px">
  <header>
    <span class="name">Claude Code</span>
    {#if status?.version}
      <span class="faint mono small" title={status.path ?? ""}>{status.version}</span>
    {/if}
    <span class="spacer"></span>
    {#if run && !claude.running}
      <button class="ghost" onclick={newConversation} title="Start a new conversation (earlier runs stay in the list)">New</button>
    {/if}
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  {#if !inTauri()}
    <div class="notice warn">Claude Code runs on this computer and is only available in the desktop app.</div>
  {:else if status && !status.found}
    <div class="notice warn">
      The Claude Code command (<code>claude</code>) was not found. Install it with <code>npm install -g @anthropic-ai/claude-code</code>, run <code>claude</code> once in a terminal to log in, then
      <button class="ghost link" onclick={recheckClaude}>check again</button>.
    </div>
  {:else if status && !status.version}
    <div class="notice err">
      Found <span class="mono">{status.path}</span> but it did not report a version{status.error ? `: ${status.error}` : "."}
      <button class="ghost link" onclick={recheckClaude}>Check again</button>
    </div>
  {/if}
  {#if blocked}<div class="notice warn" role="alert">{blocked}</div>{/if}
  {#if claude.problem}<div class="notice err" role="alert">{claude.problem}</div>{/if}

  <div class="col-body" bind:this={list}>
    {#if claude.transcript.entries.length === 0}
      <p class="faint intro">
        Describe a change to this project. Claude Code works in the project folder with your existing Claude Code login. It may read and edit files here;
        {asking ? "anything else, such as a shell command that is not on the list below, asks you first." : "shell commands run only if they are on the list below."}
      </p>
    {:else}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div class="log" onclick={onTranscriptClick}>
        {#each claude.transcript.entries as e, n (n)}
          {#if e.type === "prompt"}
            <div class="entry you">{e.text}</div>
          {:else if e.type === "text"}
            <div class="entry md" class:sub={e.sub}>{@html render(e.text)}</div>
          {:else if e.type === "thinking"}
            <details class="entry think">
              <summary class="faint">Thinking</summary>
              <pre class="mono">{e.text}</pre>
            </details>
          {:else if e.type === "tool"}
            <details class="entry tool" class:bad={e.error} class:sub={e.sub}>
              <summary>
                <span class="mark mono" aria-hidden="true">{!e.done ? "…" : e.error ? "✕" : "✓"}</span>
                <span class="title mono">{e.title}</span>
                {#if e.error}<span class="flag">failed</span>{/if}
              </summary>
              <pre class="mono">{e.detail}</pre>
              {#if e.result}<pre class="mono out">{e.result}</pre>{/if}
            </details>
          {:else if e.type === "notice"}
            <div class="entry note faint">{e.text}</div>
          {:else}
            <div class="entry error" role="alert"><strong>Error</strong> <span class="mono">{e.text}</span></div>
          {/if}
        {/each}
      </div>

      {#if claude.running && run}
        <div class="working">
          <span class="pulse" aria-hidden="true"></span>
          <span class="faint">Working… {formatDuration(Math.max(0, now - run.started_ms))}</span>
          <span class="spacer"></span>
          <button class="warn" onclick={stopRun} title="Stop this run and the commands it started">Stop</button>
        </div>
      {:else if run}
        <div class="foot" class:bad={run.status === "error"}>
          <span class="state">{statusWord[run.status]}</span>
          <span class="faint">{runSummary(run)}</span>
        </div>
        {#if run.over_budget}<div class="dirty small" role="note">{run.over_budget}</div>{/if}
        {#if run.denials.length}
          <div class="denials">
            <span class="faint">{run.asked ? "Declined, or blocked by the privacy rules:" : "Refused (not on the allow-list, or blocked by the privacy rules):"}</span>
            {#each run.denials as d}<div class="mono small">{d}</div>{/each}
          </div>
        {/if}
        <ClaudeReview {run} />
        <!-- S5: after review and checks, the same panel as in the Checks column. Shown only in a source checkout. -->
        <SelfUpgrade />
      {/if}
    {/if}
  </div>

  <div class="compose">
    <textarea
      bind:value={prompt}
      onkeydown={onPromptKey}
      rows="3"
      disabled={!ready}
      aria-label={canFollowUp ? "Follow-up for this session" : "Task for Claude Code"}
      placeholder={canFollowUp ? "Follow up in this session… (Ctrl+Enter)" : "What should Claude Code do? (Ctrl+Enter)"}
    ></textarea>
    {#if dirtyNote}<div class="dirty small" role="note">{dirtyNote}</div>{/if}
    <div class="row">
      <span class="faint small">
        {#if claude.running}A run is in progress.{:else if canFollowUp}Continues this session.{:else}New session.{/if}
        {asking ? "Asks before unlisted actions." : "Unlisted shell commands are refused."}
      </span>
      <span class="spacer"></span>
      <button class="primary" onclick={send} disabled={!ready || !!blocked || claude.running || !prompt.trim()}>{canFollowUp ? "Send follow-up" : "Run"}</button>
    </div>

    {#if firewall}
      <details class="panel">
        <summary>{firewall.summary} <span class="faint small">{firewall.rules} rules</span></summary>
        <p class="faint small">
          These rules bind Claude Code's own file tools: Read, Grep, Glob, Edit and Write. They are made from this project's AI privacy settings, the same ones the app's own tools obey. They are not a sandbox: a
          shell command that is on the allow-list, or that you approve, can still read any file on this computer. Text inside files the agent may read is not scanned for secrets.
        </p>
        {#each firewall.notes as n}<div class="dirty small" role="note">{n}</div>{/each}
        {#each firewall.groups as g (g.id)}
          <details class="group">
            <summary>{g.title} <span class="faint small">{g.patterns.length} · {g.read ? "no reading or writing" : "no writing"}</span></summary>
            <div class="patterns mono small">
              {#each g.patterns as p}<div>{p}</div>{/each}
            </div>
          </details>
        {/each}
        <div class="row">
          <span class="faint small">Change the project&apos;s rules in Settings (AI, Privacy), then refresh.</span>
          <span class="spacer"></span>
          <button class="ghost" onclick={refreshFirewall} title="Read the project's privacy settings and files again">Refresh</button>
        </div>
      </details>
    {/if}

    <details class="panel">
      <summary>Limits <span class="faint small">{claude.settings ? capsSummary(claude.settings.caps) : ""}</span></summary>
      <p class="faint small">
        {claude.settings?.usage_text ?? ""}. A run stops when it reaches a limit; a new run does not start once today's total is at the daily limit. Leave a box empty for no limit. Claude Code enforces the
        limits of a run itself and reports cost and turns when the run ends, so a run can pass a cost limit by the price of its last step, and a step that uses several tools at once can be reported as several
        turns.
      </p>
      <div class="caps">
        <label><span>Per run, $</span><input type="text" inputmode="decimal" bind:value={capsText.run_usd} placeholder="none" aria-label="Cost limit per run in dollars" /></label>
        <label><span>Per run, turns</span><input type="text" inputmode="numeric" bind:value={capsText.run_turns} placeholder="none" aria-label="Turn limit per run" /></label>
        <label><span>Per day, $</span><input type="text" inputmode="decimal" bind:value={capsText.day_usd} placeholder="none" aria-label="Cost limit per day in dollars" /></label>
        <label><span>Per day, turns</span><input type="text" inputmode="numeric" bind:value={capsText.day_turns} placeholder="none" aria-label="Turn limit per day" /></label>
      </div>
      {#if !caps}<div class="small rejected" role="alert">A limit is a positive number: dollars up to 10000, turns a whole number up to 500.</div>{/if}
      <div class="row">
        <span class="spacer"></span>
        <button onclick={loadCaps} disabled={!capsDirty}>Revert</button>
        <button class="primary" onclick={() => saveSettings(true)} disabled={!capsDirty || !caps}>Save</button>
      </div>
    </details>

    <details class="panel">
      <summary>Permissions <span class="faint small">{claude.settings ? `${claude.settings.allow.length} allowed ${claude.settings.allow.length === 1 ? "command" : "commands"}` : ""}</span></summary>
      <p class="faint small">
        File edits inside the project are accepted without asking, and so are the simple file commands Claude Code counts as edits, such as touch, mkdir or mv. Reading and searching are allowed. The rules below
        run without asking, one per line, for example <code>Bash(cargo test:*)</code>.
      </p>
      <textarea class="mono" bind:value={allowText} rows="6" spellcheck="false" aria-label="Allowed commands, one per line"></textarea>
      {#if claude.settings?.rejected.length}
        <div class="small rejected" role="alert">Not saved (not a permission rule): <span class="mono">{claude.settings.rejected.join(", ")}</span></div>
      {/if}
      <label class="check">
        <input type="checkbox" bind:checked={ask} />
        <span>Ask me in the app before anything else runs</span>
      </label>
      <p class="faint small">
        {#if status?.bridge}
          {ask ? "Each request shows an approval prompt. No answer within two minutes counts as no." : "Off: anything that is not listed is refused without asking."}
          The app's own tools (MCP) are connected to every run.
        {:else}
          The app's MCP bridge (<span class="mono">mn-mcp-server</span>) was not found next to the app or on PATH, so requests cannot reach the approval prompt: anything not listed is refused.
        {/if}
      </p>
      <label class="check">
        <input type="checkbox" bind:checked={strictMcp} />
        <span>Connect only this app's tools (MCP), not the connectors of my Claude account</span>
      </label>
      <label class="check">
        <input type="checkbox" bind:checked={autoChecks} />
        <span>Run the project's checks automatically when a run finishes</span>
      </label>
      <label class="check">
        <input type="checkbox" bind:checked={teachPlugins} />
        <span>Teach runs how to write app plugins (adds the <span class="mono">maker-plugin</span> skill to the project's <span class="mono">.claude/skills/</span>)</span>
      </label>
      <label class="check">
        <span>Model</span>
        <input type="text" bind:value={model} placeholder="default" spellcheck="false" aria-label="Model (empty for Claude Code's default)" />
      </label>
      <div class="row">
        <button class="ghost" onclick={resetAllow}>Default list</button>
        <span class="spacer"></span>
        <button onclick={loadForm} disabled={!settingsDirty}>Revert</button>
        <button class="primary" onclick={() => saveSettings()} disabled={!settingsDirty}>Save</button>
      </div>
    </details>

    <details class="panel">
      <summary>Earlier runs <span class="faint small">{claude.runs.length || ""}</span></summary>
      {#if claude.runs.length === 0}
        <p class="faint small">No runs in this project yet.</p>
      {/if}
      <div class="runs">
        {#each claude.runs as r (r.id)}
          <button class="ghost past" class:current={r.id === run?.id} onclick={() => showRun(r)} disabled={claude.running} title={r.session_id ? "Show this run; a follow-up continues its session" : "Show this run"}>
            <span class="what">{r.prompt.split("\n")[0]}</span>
            <span class="meta faint small">
              <span class:bad={r.status === "error"}>{statusWord[r.status]}</span>
              · {when(r.started_ms)}{r.turns ? ` · ${r.turns} ${r.turns === 1 ? "turn" : "turns"}` : ""}{r.cost_usd !== null ? ` · ${formatCost(r.cost_usd)}` : ""}{(r.changed ?? r.files.length)
                ? ` · ${r.changed ?? r.files.length} ${(r.changed ?? r.files.length) === 1 ? "file" : "files"}`
                : ""}{storedChecksLabel(r) ? ` · ${storedChecksLabel(r)}` : ""}
            </span>
          </button>
        {/each}
      </div>
    </details>

    <details class="panel" ontoggle={(e) => (e.currentTarget as HTMLDetailsElement).open && void refreshAudit()}>
      <summary>Audit log <span class="faint small">{claude.audit.length || ""}</span></summary>
      <p class="faint small">
        Every run in this project is recorded in <span class="mono">.maker/ai/agent_runs.jsonl</span>, next to the log of the app's own tool calls. A run cannot edit either file.
      </p>
      {#if claude.audit.length === 0}
        <p class="faint small">No runs recorded yet.</p>
      {/if}
      <div class="runs audit">
        {#each claude.audit as a (a.run)}
          <details class="group">
            <summary>
              <span class="what">{a.prompt.split("\n")[0]}</span>
              <span class="meta faint small"><span class:bad={a.outcome === "error"}>{when(a.ts_ms)}</span> · {auditLine(a)}</span>
            </summary>
            <dl class="small">
              <dt>Prompt</dt>
              <dd class="pre">{a.prompt}</dd>
              <dt>Session</dt>
              <dd class="mono">{a.session_id ?? "none"}{a.resumed ? ` (continued ${a.resumed})` : ""}</dd>
              <dt>Model</dt>
              <dd class="mono">{a.model ?? "unknown"}</dd>
              <dt>Outcome</dt>
              <dd>{a.outcome}{a.error ? `: ${a.error}` : ""} · {formatDuration(a.duration_ms)}{a.cost_usd !== null ? ` · ${formatCost(a.cost_usd)}` : ""}{a.turns ? ` · ${a.turns} turns` : ""}</dd>
              <dt>Guardrails</dt>
              <dd>
                {a.deny_rules} privacy rules · {a.strict_mcp ? "only this app's tools" : "account connectors allowed"}{a.max_turns !== null ? ` · at most ${a.max_turns} turns` : ""}{a.max_usd !== null
                  ? ` · at most ${formatCost(a.max_usd)}`
                  : ""}
              </dd>
              <dt>Files changed</dt>
              <dd class="mono">{a.files.length ? a.files.join(", ") : "none"}{a.files_total > a.files.length ? ` and ${a.files_total - a.files.length} more` : ""}</dd>
              <dt>Requests</dt>
              <dd>
                {#if a.permissions.length === 0 && a.denials.length === 0}none{/if}
                {#each a.permissions as p}<div><span class:bad={!p.allowed}>{p.allowed ? "allowed" : "declined"}</span> <span class="mono">{p.tool}: {p.summary}</span></div>{/each}
                {#each a.denials as d}<div><span class="bad">refused</span> <span class="mono">{d}</span></div>{/each}
              </dd>
              <dt>Checks</dt>
              <dd>
                {#if a.checks.length === 0}not run{:else}
                  {a.checks.map((c) => `${c.id} ${c.status.replace(/_/g, " ")}`).join(", ")}{a.checks_ms ? ` (${when(a.checks_ms)})` : ""}{a.verified ? ` · ${a.verified.replace(/_/g, " ")} at the time` : ""}
                {/if}
              </dd>
            </dl>
          </details>
        {/each}
      </div>
    </details>
  </div>
</section>

<style>
  .small {
    font-size: 11px;
  }
  .spacer {
    flex: 1;
  }
  .intro {
    margin: 0;
    max-width: 60ch;
    line-height: 1.5;
  }
  .link {
    min-height: 0;
    padding: 0 2px;
    text-decoration: underline;
    color: inherit;
  }
  .log {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .entry {
    min-width: 0;
  }
  .entry.you {
    white-space: pre-wrap;
    padding: 6px 8px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-left: 2px solid var(--accent);
    border-radius: var(--radius);
  }
  .entry.sub {
    margin-left: 14px;
    opacity: 0.85;
  }
  .md :global(p) {
    margin: 4px 0;
  }
  .md :global(pre) {
    overflow: auto;
    padding: 6px;
    background: var(--panel);
    border-radius: var(--radius);
  }
  .md :global(code) {
    font-family: var(--mono);
  }
  .tool,
  .think {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel);
  }
  .tool > summary,
  .think > summary {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 3px 8px;
    cursor: pointer;
    font-size: 12px;
    list-style: none;
  }
  .tool > summary::-webkit-details-marker {
    display: none;
  }
  .mark {
    flex: none;
    width: 1em;
    text-align: center;
    color: var(--green);
  }
  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--fg-dim);
  }
  .tool.bad {
    border-color: color-mix(in srgb, var(--red) 55%, var(--border));
  }
  .tool.bad .mark,
  .bad {
    color: var(--red);
  }
  .flag {
    flex: none;
    font-size: 11px;
    color: var(--err-fg);
  }
  .tool pre,
  .think pre {
    margin: 0;
    padding: 6px 8px;
    max-height: 260px;
    overflow: auto;
    white-space: pre-wrap;
    word-break: break-word;
    font-size: 11px;
    border-top: 1px solid var(--border);
  }
  .tool pre.out {
    color: var(--fg-dim);
  }
  .note {
    font-size: 12px;
  }
  .entry.error {
    padding: 6px 8px;
    font-size: 12px;
    white-space: pre-wrap;
    word-break: break-word;
    color: var(--err-fg);
    background: color-mix(in srgb, var(--red) 12%, transparent);
    border: 1px solid color-mix(in srgb, var(--red) 55%, var(--border));
    border-radius: var(--radius);
  }
  .working,
  .foot,
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .working,
  .foot {
    margin-top: 10px;
    padding-top: 8px;
    border-top: 1px solid var(--border);
    font-size: 12px;
  }
  .pulse {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--accent);
    animation: pulse 1.2s ease-in-out infinite;
  }
  @keyframes pulse {
    50% {
      opacity: 0.25;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .pulse {
      animation: none;
    }
  }
  .state {
    color: var(--green);
  }
  .foot.bad .state {
    color: var(--red);
  }
  .denials {
    margin-top: 6px;
    font-size: 12px;
    word-break: break-word;
  }
  .dirty {
    padding: 4px 8px;
    line-height: 1.45;
    color: var(--warn-fg);
    background: var(--amber-dim);
    border-radius: var(--radius);
  }
  .compose {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 12px 10px;
    border-top: 1px solid var(--border);
    background: var(--panel);
    max-height: 60%;
    overflow: auto;
  }
  textarea {
    width: 100%;
    resize: vertical;
    padding: 6px 8px;
    font: inherit;
    color: var(--fg);
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    outline: none;
  }
  textarea.mono {
    font-family: var(--mono);
    font-size: 12px;
  }
  textarea:focus {
    border-color: var(--accent);
  }
  .panel {
    border-top: 1px solid var(--border);
    padding-top: 6px;
    font-size: 12px;
  }
  .panel > summary {
    cursor: pointer;
    color: var(--fg-dim);
  }
  .panel p {
    margin: 6px 0;
    line-height: 1.45;
  }
  .panel[open] {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .check input[type="text"] {
    flex: 1;
    min-width: 0;
  }
  .rejected {
    color: var(--err-fg);
  }
  .group {
    border-top: 1px solid var(--border);
    padding: 3px 0;
  }
  .group > summary {
    cursor: pointer;
  }
  .patterns {
    max-height: 180px;
    overflow: auto;
    padding: 4px 0 2px 14px;
    color: var(--fg-dim);
    word-break: break-all;
  }
  .caps {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
    gap: 6px 10px;
  }
  .caps label {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .caps label span {
    flex: none;
    color: var(--fg-dim);
  }
  .caps input {
    flex: 1;
    min-width: 0;
  }
  .audit {
    max-height: 320px;
  }
  .audit summary {
    display: flex;
    flex-direction: column;
    gap: 1px;
    list-style: none;
  }
  .audit summary::-webkit-details-marker {
    display: none;
  }
  .audit dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 2px 10px;
    margin: 4px 0 6px;
  }
  .audit dt {
    color: var(--fg-dim);
  }
  .audit dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .pre {
    white-space: pre-wrap;
  }
  .runs {
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: 220px;
    overflow: auto;
  }
  .past {
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 1px;
    min-height: 0;
    padding: 4px 6px;
    text-align: left;
    white-space: normal;
  }
  .past.current {
    background: var(--panel-2);
  }
  .what {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
