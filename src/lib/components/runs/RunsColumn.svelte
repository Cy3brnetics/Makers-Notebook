<script lang="ts">
  // Runs: a goal driven through short, checked steps by any model (mn-loop).
  // Start form (goal, recipe, model), the live step list with phases, the
  // scratchpad (always visible), tool calls, checks, the budget bar,
  // Stop / Resume, the answer box when the run asks, and the summary.
  import { onMount } from "svelte";
  import { ai, refreshStatus } from "../../ai.svelte";
  import { runSeed } from "../../runs.svelte";
  import {
    RECIPE_LABEL,
    STOP_LABEL,
    budgetPercent,
    currentPhase,
    latestUsage,
    onRunEvent,
    recipeNeeds,
    runsApi,
    stepLines,
    scopeInputs,
    sweepView,
    FINDERS,
    type SweepForm,
    type RunFile,
    type RunRow,
  } from "../../runsapi";
  import { createRenderer } from "../../markdown";
  import { copyText } from "./clipboard";
  import { assistantVoice } from "../../assistant/voice.svelte";
  import { app, closeColumn, errorText, openAiControls, toast } from "../../state.svelte";

  let { index }: { index: number } = $props();

  const md = createRenderer();
  const RECIPES = Object.keys(RECIPE_LABEL);
  const PHASES = ["plan", "act", "observe", "check", "reflect", "revise"] as const;

  let rows = $state<RunRow[]>([]);
  let selected = $state<string | null>(null);
  let file = $state<RunFile | null>(null);
  let goal = $state("");
  let recipe = $state("auto");
  let model = $state("");
  let check = $state("");
  let path = $state("");
  let sweep = $state<SweepForm>({ paths: "", checks: "", finders: ["check_errors", "warnings", "failing_tests", "todos", "markdown"], model: "", maxCalls: 8, maxTokens: 40000, maxCostUsd: 0.5, inUsd: 3, outUsd: 15 });
  let answer = $state("");
  let busy = $state(false);
  let showStart = $state(true);
  let seenNonce = 0;

  async function refresh(): Promise<void> {
    try {
      rows = await runsApi.list();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function open(id: string): Promise<void> {
    selected = id;
    showStart = false;
    try {
      file = await runsApi.get(id);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(() => {
    void refresh();
    void refreshStatus().then(() => {
      if (!model) model = ai.modelRef;
    });
    let reload: ReturnType<typeof setTimeout> | undefined;
    const un = onRunEvent((id, e) => {
      if (id === selected && file) {
        if (e.type === "saved") void open(id);
        else file.run.events = [...file.run.events, e];
      }
      if (e.type === "run_started") assistantVoice.dispatch({ type: "think" });
      if (e.type === "done" || e.type === "give_up" || e.type === "ask" || e.type === "saved") {
        if (e.type !== "saved") assistantVoice.dispatch({ type: "done" });
        clearTimeout(reload);
        reload = setTimeout(refresh, 150);
      }
    });
    return () => void un.then((f) => f());
  });

  // "Do this as a run" from the chat fills the start form.
  $effect(() => {
    if (runSeed.nonce !== seenNonce) {
      seenNonce = runSeed.nonce;
      goal = runSeed.goal;
      if (runSeed.model) model = runSeed.model;
      showStart = true;
      selected = null;
      file = null;
    }
  });

  async function start(): Promise<void> {
    if (!goal.trim() || !model.trim()) return;
    busy = true;
    try {
      const needs = recipeNeeds(recipe);
      const id = await runsApi.start(goal.trim(), recipe, model.trim(), { check: needs.check ? check.trim() || null : null, path: needs.path ? path.trim() || null : null, scope: needs.scope ? scopeInputs($state.snapshot(sweep) as SweepForm, needs.paid) : null });
      await refresh();
      await open(id);
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = false;
    }
  }

  async function stop(): Promise<void> {
    if (selected) await runsApi.stop(selected);
  }

  async function resume(): Promise<void> {
    if (!selected) return;
    try {
      await runsApi.resume(selected);
      await open(selected);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function sendAnswer(): Promise<void> {
    if (!selected || !answer.trim()) return;
    try {
      const next = await runsApi.answer(selected, answer.trim());
      answer = "";
      await refresh();
      await open(next);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function copyTranscript(): Promise<void> {
    if (!selected) return;
    try {
      const t = await runsApi.transcript(selected);
      if (await copyText(t)) toast("Transcript copied as Markdown.", "ok", 2500);
      else toast("Could not copy the transcript: the clipboard is not available.", "error");
    } catch (e) {
      toast(`Could not copy the transcript: ${errorText(e)}`, "error");
    }
  }

  const run = $derived(file?.run ?? null);
  const phase = $derived(run ? currentPhase(run) : null);
  const steps = $derived(run ? stepLines(run.events) : []);
  const scratch = $derived(run ? run.events.flatMap((e) => (e.type === "scratchpad" ? [`${e.label}: ${e.text}`] : [])) : []);
  const tools = $derived(run ? run.events.flatMap((e) => (e.type === "tool_called" ? [e] : [])) : []);
  const checks = $derived(run ? run.events.flatMap((e) => (e.type === "check_result" ? [e] : [])) : []);
  const decisions = $derived(run ? run.events.flatMap((e) => (e.type === "decision" || e.type === "escalated" ? [e] : [])) : []);
  const usage = $derived(run ? latestUsage(run) : null);
  const pct = $derived(run && usage ? budgetPercent(usage, run.limits) : 0);
  const asking = $derived(run?.stop?.reason === "needs_human");
  const canResume = $derived(!!file && !file.live && !!run && run.stop?.reason !== "completed" && run.stop?.reason !== "needs_human");
  const needs = $derived(recipeNeeds(recipe));
  const sv = $derived(run ? sweepView(run.events, run.outcome.data) : null);
  const maxIssues = $derived(sv ? Math.max(1, ...sv.curve.map((c) => c.issues)) : 1);
  const models = $derived(ai.status?.models.filter((m) => m.usable) ?? []);
</script>

<section class="col" style:--col-w="620px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Runs</span>
    <span class="faint small">BLADE · checked steps</span>
    <span class="spacer"></span>
    <button class="ghost" class:on={showStart} onclick={() => (showStart = !showStart)}>New run</button>
    <button class="ghost" onclick={() => openAiControls("models")} title="Escalation model, local model settings">Settings</button>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body">
    {#if showStart}
      <form
        class="start"
        onsubmit={(e) => {
          e.preventDefault();
          void start();
        }}
      >
        <label for="run-goal">Goal</label>
        <textarea id="run-goal" rows="3" bind:value={goal} placeholder="e.g. make the build check pass, or: which pin drives the status LED?"></textarea>
        <div class="row wrap">
          <label>Recipe
            <select bind:value={recipe}>{#each RECIPES as r (r)}<option value={r}>{RECIPE_LABEL[r]}</option>{/each}</select>
          </label>
          <label>Model
            <input class="mono" list="run-models" bind:value={model} placeholder="engine/…" />
          </label>
          <datalist id="run-models">{#each models as m (m.id)}<option value={m.id}>{m.class}</option>{/each}</datalist>
          {#if needs.check}<label>Check id <input bind:value={check} placeholder="build" /></label>{/if}
          {#if needs.path}<label>File <input bind:value={path} placeholder="models/box.scad" /></label>{/if}
          <button type="submit" class="primary" disabled={busy || !goal.trim() || !model.trim()}>Start</button>
        </div>
        {#if needs.scope}
          <fieldset class="scope">
            <legend>Scope</legend>
            <label>Paths / globs <input class="mono" bind:value={sweep.paths} placeholder="src/**, notes/*.md (empty: whole project)" /></label>
            <label>Checks <input class="mono" bind:value={sweep.checks} placeholder="build test" /></label>
            <div class="row wrap small">Finders:
              {#each FINDERS as f (f)}
                <label><input type="checkbox" checked={sweep.finders.includes(f)} onchange={(e) => (sweep.finders = e.currentTarget.checked ? [...sweep.finders, f] : sweep.finders.filter((x) => x !== f))} /> {f}</label>
              {/each}
            </div>
            {#if needs.paid}
              <div class="row wrap">
                <label>Paid model <input class="mono" list="run-models" bind:value={sweep.model} placeholder="default: the escalation model" /></label>
                <label>Max calls <input type="number" min="1" bind:value={sweep.maxCalls} /></label>
                <label>Max tokens <input type="number" min="1000" step="1000" bind:value={sweep.maxTokens} /></label>
                <label>Max cost $ <input type="number" min="0" step="0.05" bind:value={sweep.maxCostUsd} /></label>
                <label>$/Mtok in <input type="number" min="0" step="0.1" bind:value={sweep.inUsd} /></label>
                <label>out <input type="number" min="0" step="0.1" bind:value={sweep.outUsd} /></label>
              </div>
              <p class="faint small">Local-only files (privacy settings) are never sent to the paid model; the cleanup skips them item by item.</p>
            {/if}
          </fieldset>
        {/if}
        <p class="faint small">The same checks apply whichever model runs it: a small model takes more, shorter steps. Every tool call goes through the guard, the constitution and your tool controls.</p>
      </form>
    {/if}

    {#if file && run}
      <div class="head">
        <b>{file.goal}</b>
        <div class="faint small" title="AI work: every tool call and the run summary are signed as this model">🤖 {file.recipe} · {run.profile.name} ({run.profile.tier}{run.profile.grammar ? ", grammar" : ""}) · {run.strategies.join(", ")}</div>
      </div>
      <div class="phases" aria-label="Phase">
        {#each PHASES as p (p)}<span class="ph" class:on={phase === p}>{p}</span>{/each}
        {#if run.stop}<span class="ph end" class:ok={run.stop.reason === "completed"}>{STOP_LABEL[run.stop.reason]}</span>{/if}
        {#if file.live}<span class="ph live">running…</span>{/if}
      </div>
      {#if usage}
        <div class="budget" title="{usage.model_calls}/{run.limits.max_steps} model calls · {usage.prompt_tokens + usage.completion_tokens}/{run.limits.max_tokens} tokens · {usage.tool_calls}/{run.limits.max_tool_calls} tool calls">
          <span class="bar"><span class="fill" class:hot={pct >= 85} style="width:{pct}%"></span></span>
          <span class="small">{usage.model_calls} calls · {(usage.prompt_tokens + usage.completion_tokens).toLocaleString()} tokens · {usage.tool_calls} tools · {Math.round(usage.wall_ms / 1000)} s</span>
        </div>
      {/if}
      <div class="row">
        {#if file.live}<button onclick={stop}>Stop</button>{/if}
        {#if canResume}<button onclick={resume} title="Continue from where it stopped (nothing already done is done again)">Resume</button>{/if}
        <span class="spacer"></span>
        <button class="ghost" onclick={copyTranscript}>Copy transcript</button>
      </div>

      {#if asking}
        <div class="ask">
          <b>The run needs you</b>
          <p class="small">{run.outcome.questions.join(" ") || run.stop?.summary}</p>
          <form
            class="row"
            onsubmit={(e) => {
              e.preventDefault();
              void sendAnswer();
            }}
          >
            <input bind:value={answer} placeholder="Your answer" aria-label="Answer" />
            <button type="submit" class="primary" disabled={!answer.trim()}>Answer</button>
          </form>
        </div>
      {/if}

      {#if file.summary}<div class="summary">{file.summary}</div>{/if}
      {#if run.outcome.answer}<div class="md answer">{@html md.render(run.outcome.answer)}</div>{/if}
      {#if run.outcome.citations.length}<p class="small">Sources: <span class="mono">{run.outcome.citations.join(", ")}</span></p>{/if}
      {#if run.outcome.files_changed.length}<p class="small">Changed: <span class="mono">{run.outcome.files_changed.join(", ")}</span></p>{/if}
      {#if run.outcome.plan_markdown}<div class="md">{@html md.render(run.outcome.plan_markdown)}</div>{/if}
      {#each file.guard_notices as n (n)}<div class="guard small">{n}</div>{/each}

      <h5>Scratchpad</h5>
      <div class="scratch mono small">
        {#each scratch as s, i (i)}<div>{s}</div>{:else}<span class="faint">Notes, restatements and critiques appear here.</span>{/each}
      </div>

      <h5>Steps ({steps.length})</h5>
      <ol class="steps small">
        {#each steps as s, i (i)}
          <li class:ok={s.accepted === true} class:bad={s.accepted === false}>
            <span class="mono">{s.role}</span> → {s.objective}{s.attempt > 1 ? ` (try ${s.attempt})` : ""}{s.grammar ? " · grammar" : ""} <span class="faint">{s.strategy}</span>
            {#if s.problems.length}<div class="faint">{s.problems.join("; ")}</div>{/if}
          </li>
        {/each}
      </ol>

      {#if tools.length}
        <h5>Tool calls ({tools.length})</h5>
        <ul class="small tools">
          {#each tools as t, i (i)}<li class:bad={!t.ok}><span class="mono">{t.name}</span> <span class="faint">{t.output.slice(0, 160)}</span></li>{/each}
        </ul>
      {/if}
      {#if sv && (sv.stages.length || sv.passes.length)}
        <h5>Sweep</h5>
        <div class="small">Stages: {sv.stages.join(" → ") || "—"} · fixes: {sv.localFixes} local, {sv.paidFixes} paid{#if sv.costUsd !== null} · paid cost ${sv.costUsd.toFixed(4)}{/if}</div>
        {#if sv.curve.length}
          <svg class="curve" viewBox="0 0 {Math.max(1, sv.curve.length - 1) * 30 + 10} 60" role="img" aria-label="Issues per pass: {sv.curve.map((c) => c.issues).join(', ')}">
            <polyline fill="none" stroke="currentColor" stroke-width="1.5" points={sv.curve.map((c, i) => `${5 + i * 30},${55 - (c.issues / maxIssues) * 50}`).join(" ")} />
            {#each sv.curve as c, i (i)}<circle cx={5 + i * 30} cy={55 - (c.issues / maxIssues) * 50} r="3" class={c.stage}><title>{c.stage}: {c.issues} issue(s)</title></circle>{/each}
          </svg>
          <div class="faint small mono">{sv.curve.map((c) => c.issues).join(" → ")}</div>
        {/if}
        <ul class="small">{#each sv.passes as p, i (i)}<li class:ok={p.verdict === "fixed"} class:bad={p.verdict === "reverted" || p.verdict === "oscillation"}>{p.stage} #{p.n} {p.verdict}: {p.issue || "review"} <span class="faint">{p.before.issues} → {p.after.issues} · {p.tokens} tok</span></li>{/each}</ul>
      {/if}
      {#if checks.length}
        <h5>Checks</h5>
        <ul class="small">
          {#each checks as c, i (i)}<li class:ok={c.passed} class:bad={!c.passed}>{c.name}: {c.passed ? "passed" : `${c.errors} error(s)`} <span class="faint">{c.summary}</span></li>{/each}
        </ul>
      {/if}
      {#if decisions.length}
        <details class="small"><summary>Decisions ({decisions.length})</summary>
          <ul>{#each decisions as d, i (i)}<li>{d.type === "decision" ? d.why : `escalated to ${d.tier}: ${d.why}`}</li>{/each}</ul>
        </details>
      {/if}
    {/if}

    <h5>Recent runs</h5>
    <ul class="list small">
      {#each rows as r (r.id)}
        <li class:sel={r.id === selected}>
          <button class="ghost grow" onclick={() => open(r.id)}>{r.goal.slice(0, 80)}</button>
          <span class="faint">{r.live ? "running" : r.stop ? STOP_LABEL[r.stop] : r.paused ? "paused" : ""}</span>
        </li>
      {:else}
        <li class="faint">No runs yet.</li>
      {/each}
    </ul>
  </div>
</section>

<style>
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .row.wrap {
    flex-wrap: wrap;
  }
  .start {
    display: flex;
    flex-direction: column;
    gap: 4px;
    border-bottom: 1px solid var(--border);
    padding-bottom: 8px;
    margin-bottom: 8px;
  }
  .phases {
    display: flex;
    gap: 3px;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .ph {
    font-size: 10px;
    text-transform: uppercase;
    padding: 1px 5px;
    border: 1px solid var(--border);
    color: var(--fg-faint);
  }
  .ph.on {
    border-color: var(--cyan);
    color: var(--cyan);
  }
  .ph.end {
    border-color: var(--accent-2);
    color: var(--warn-fg);
  }
  .ph.end.ok {
    border-color: var(--green);
    color: var(--green);
  }
  .ph.live {
    color: var(--amber);
  }
  .budget {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .bar {
    display: inline-block;
    width: 120px;
    height: 6px;
    background: var(--panel-2);
  }
  .fill {
    display: block;
    height: 100%;
    background: var(--cyan, #22d3ee);
  }
  .fill.hot {
    background: var(--amber, #f59e0b);
  }
  .ask {
    border: 1px solid var(--accent-2);
    padding: 6px;
    margin: 6px 0;
  }
  .ask input {
    flex: 1;
  }
  .summary {
    background: var(--panel-2);
    padding: 6px 8px;
    margin: 6px 0;
  }
  .scratch {
    max-height: 160px;
    overflow: auto;
    background: var(--panel);
    padding: 4px 6px;
    white-space: pre-wrap;
  }
  .steps li.ok,
  li.ok {
    color: var(--green);
  }
  .steps li.bad,
  li.bad {
    color: var(--warn-fg);
  }
  .guard {
    border-left: 3px solid var(--accent-2);
    padding-left: 6px;
  }
  .list {
    list-style: none;
    padding: 0;
  }
  .list li {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .list li.sel {
    background: var(--panel-2);
  }
  .grow {
    flex: 1;
    text-align: left;
  }
  .md :global(pre) {
    overflow: auto;
  }
  .scope { display: flex; flex-direction: column; gap: 4px; border: 1px solid var(--line, #444); padding: 6px; }
  .curve { width: 100%; max-width: 360px; height: 60px; color: var(--cyan, #39c); }
  .curve .cleanup { fill: var(--warn, #c80); }
  .curve .local { fill: var(--cyan, #39c); }
</style>
