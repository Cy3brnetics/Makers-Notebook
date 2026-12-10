<script lang="ts">
  import { onMount } from "svelte";
  import { api, inTauri } from "../../api";
  import { copyText } from "../../contextmenu.svelte";
  import { app, closeColumn, errorText, openFile, toast, type PlanView } from "../../state.svelte";
  import { blockedReason, changeText, onPlansChanged, plansApi, stateName, summaryPercent, type Change, type PlanDetail, type PlanSummary, type StepRef } from "../../plansapi";
  import { canImport, mirrorApi, mirrorText, type MirrorStatus } from "../../plansmirror";
  import { ownerBadge } from "../../plans/kanban";
  import KanbanView from "./KanbanView.svelte";
  import MindmapView from "./MindmapView.svelte";
  import WhiteboardView from "./WhiteboardView.svelte";
  import AgentPicker from "../agents/AgentPicker.svelte";
  import { agentsApi, onAgentDone } from "../../agents/api";
  import type { AgentRunRecord, PickerEntry } from "../../agents/types";
  import { delegateTask, delegationOf, roleFor, runsByStep } from "../../plansdelegate";
  import { doAsRun } from "../../runs.svelte";

  // Plan board: plans the human and the AI share (crate mn-workflow). The plan
  // database is the one source of truth; Kanban, Mind map and Whiteboard are
  // three views of it. The side panel lists plans, what is next for each side,
  // progress, problems, history (with the AI's changes marked) and handoffs.
  let { column, index }: { column: { id: number; kind: "plans"; plan?: string; view?: PlanView }; index: number } = $props();

  const VIEWS: { id: PlanView; label: string }[] = [
    { id: "kanban", label: "Kanban" },
    { id: "mindmap", label: "Mind map" },
    { id: "whiteboard", label: "Whiteboard" },
  ];

  const lastKey = $derived(`mn.plans.last.${app.project?.root ?? ""}`);
  const read = (k: string): string | null => {
    try {
      return localStorage.getItem(k);
    } catch {
      return null;
    }
  };
  const write = (k: string, v: string): void => {
    try {
      localStorage.setItem(k, v);
    } catch {
      /* preference only */
    }
  };

  // svelte-ignore state_referenced_locally
  let view = $state<PlanView>(column.view ?? ((read("mn.plans.view") as PlanView) || "kanban"));
  // svelte-ignore state_referenced_locally
  let planId = $state<string>(column.plan ?? "");
  let plans = $state.raw<PlanSummary[]>([]);
  let detail = $state.raw<PlanDetail | null>(null);
  let history = $state.raw<Change[]>([]);
  let version = $state(0);
  let error = $state("");
  let sideOpen = $state(true);
  let creating = $state(false);
  let goal = $state("");
  let outline = $state("");
  let importing = $state(false);
  let importText = $state("");
  let exported = $state<string | null>(null);
  let briefing = $state<{ n: number; to: "human" | "ai"; text: string; title: string } | null>(null);
  let answers = $state<Record<number, string>>({});
  let lastSeenSeq = 0;

  // ---- handing steps to the AI
  let pickerEntries = $state.raw<PickerEntry[]>([]);
  let agentRuns = $state.raw<AgentRunRecord[]>([]);
  let delegateTo = $state<string>(read("mn.plans.delegate.to") ?? "");
  let delegateMode = $state<"edit" | "read_only">((read("mn.plans.delegate.mode") as "edit" | "read_only") || "edit");
  let handing = $state<number | null>(null);
  /** "Do all ready AI steps": the steps still to hand over, one at a time. */
  let queue = $state<number[]>([]);
  const stepRuns = $derived(runsByStep(agentRuns, planId));
  const delegateLabel = $derived(pickerEntries.find((e) => e.agent === delegateTo)?.label ?? delegateTo);

  async function loadAgents(): Promise<void> {
    try {
      pickerEntries = await agentsApi.picker();
      if (!pickerEntries.some((e) => e.agent === delegateTo && e.usable)) {
        delegateTo = (pickerEntries.find((e) => e.usable && e.group === "local") ?? pickerEntries.find((e) => e.usable))?.agent ?? "";
      }
    } catch {
      pickerEntries = [];
    }
    await loadRuns();
  }

  async function loadRuns(): Promise<void> {
    try {
      agentRuns = (await agentsApi.runs()).filter((r) => delegationOf(r.task));
    } catch {
      agentRuns = [];
    }
  }

  function pickDelegate(a: string): void {
    delegateTo = a;
    write("mn.plans.delegate.to", a);
  }

  /** Start an agent on step `n` with its AI briefing; the agent reports back through the plan tools. */
  async function handToAi(n: number): Promise<boolean> {
    if (!planId || !delegateTo) {
      toast("Pick which AI should do it first", "error");
      return false;
    }
    if (stepRuns.get(n)?.status === "running") {
      toast(`Step ${n} is already being worked on`, "info");
      return false;
    }
    handing = n;
    try {
      const brief = await plansApi.handoff(planId, n, "ai");
      const started = await agentsApi.start({
        agent: delegateTo,
        role: roleFor(delegateTo, delegateMode),
        task: delegateTask(planId, n, brief),
        thread_id: null,
        focus: null,
        mode: delegateMode,
        model: null,
        unrestricted: false,
        resume: null,
      });
      for (const w of started.warnings) toast(w, "info", 8000);
      if (started.note) toast(started.note, "info", 6000);
      const label = pickerEntries.find((e) => e.agent === started.record.agent)?.label ?? started.record.agent;
      await plansApi.apply(planId, [
        { op: "set_state", n, state: "doing" },
        { op: "add_log", step: n, text: `Handed to ${label} (run ${started.record.id})` },
      ]);
      toast(`Step ${n} handed to ${label}`, "ok");
      await loadRuns();
      await refresh();
      return true;
    } catch (e) {
      toast(`Could not hand step ${n} to the AI: ${errorText(e)}`, "error", 9000);
      return false;
    } finally {
      handing = null;
    }
  }

  let askText = $state("");
  /** A free-form request about the whole plan ("split step 4", "add the enclosure steps"). */
  async function askAi(): Promise<void> {
    const text = askText.trim();
    if (!text || !planId || !delegateTo) return;
    handing = 0;
    try {
      const task = [
        `[[plan:${planId}#0]]`,
        `You are helping with plan "${planId}"${plan?.goal ? ` (goal: ${plan.goal})` : ""} in this project.`,
        "Read the plan with the plan tools first. Change it only through the plan tools (add, split, assign, reorder steps, ask questions); say what you changed.",
        "",
        `Request: ${text}`,
      ].join("\n");
      const started = await agentsApi.start({ agent: delegateTo, role: roleFor(delegateTo, delegateMode), task, thread_id: null, focus: null, mode: delegateMode, model: null, unrestricted: false, resume: null });
      for (const w of started.warnings) toast(w, "info", 8000);
      askText = "";
      toast("Sent to the AI; its changes show in History as AI", "ok");
      await loadRuns();
    } catch (e) {
      toast(errorText(e), "error", 9000);
    } finally {
      handing = null;
    }
  }

  async function doAllReady(): Promise<void> {
    const ready = (detail?.next_ai ?? []).map((r) => r.n).filter((n) => stepRuns.get(n)?.status !== "running");
    if (!ready.length) return;
    queue = ready.slice(1);
    if (!(await handToAi(ready[0]))) queue = [];
  }

  function asCheckedRun(n: number): void {
    void plansApi.handoff(planId, n, "ai").then(
      (brief) => doAsRun(delegateTask(planId, n, brief), delegateTo.startsWith("model:") ? delegateTo.slice(6) : ""),
      (e) => toast(errorText(e), "error"),
    );
  }

  async function cancelRun(id: string): Promise<void> {
    try {
      await agentsApi.cancel(id);
    } catch (e) {
      toast(errorText(e), "error");
    }
    queue = [];
    await loadRuns();
  }

  function setView(v: PlanView): void {
    view = v;
    write("mn.plans.view", v);
  }

  async function loadList(): Promise<void> {
    try {
      plans = await plansApi.list();
      if (!planId || !plans.some((p) => p.id === planId)) {
        const remembered = read(lastKey);
        planId = plans.find((p) => p.id === remembered)?.id ?? plans.find((p) => p.status === "active")?.id ?? plans[0]?.id ?? "";
      }
      error = "";
    } catch (e) {
      error = errorText(e);
    }
  }

  async function loadPlan(): Promise<void> {
    if (!planId) {
      detail = null;
      history = [];
      return;
    }
    try {
      const [d, h] = await Promise.all([plansApi.get(planId), plansApi.history(planId)]);
      detail = d;
      history = [...h].sort((a, b) => b.seq - a.seq);
      // Make AI changes visible when they arrive.
      const fresh = history.filter((c) => c.seq > lastSeenSeq && c.actor === "ai" && !c.undone);
      if (lastSeenSeq && fresh.length) toast(`AI changed "${d.plan.title || d.plan.goal}": ${changeText(fresh[0])}${fresh.length > 1 ? ` (+${fresh.length - 1} more)` : ""}`, "info", 6000);
      lastSeenSeq = Math.max(lastSeenSeq, ...history.map((c) => c.seq), 0);
      error = "";
    } catch (e) {
      error = errorText(e);
    }
  }

  async function refresh(): Promise<void> {
    await loadPlan();
    version++;
    void loadMirror();
  }

  // plans/<id>.md mirror (off by default).
  let mirror = $state<{ enabled: boolean; status: MirrorStatus | null } | null>(null);
  let mirrorBusy = $state(false);
  async function loadMirror(): Promise<void> {
    if (!inTauri()) return;
    mirror = await mirrorApi.status(planId || undefined).catch(() => null);
  }
  async function toggleMirror(on: boolean): Promise<void> {
    mirrorBusy = true;
    try {
      const r = await mirrorApi.set(on);
      const kept = r.written.filter((w) => w.status.kind === "conflict").length;
      toast(on ? `Mirror on: ${r.written.length - kept} file${r.written.length - kept === 1 ? "" : "s"} written to plans/${kept ? `, ${kept} left alone (edited by hand)` : ""}.` : "Mirror off. Existing files in plans/ stay.", "ok", 6000);
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      mirrorBusy = false;
      await loadMirror();
    }
  }
  async function importMirror(): Promise<void> {
    if (!planId) return;
    mirrorBusy = true;
    try {
      const r = await mirrorApi.importChanges(planId);
      toast(r.imported ? "Took in the edits from the Markdown file." : "The file has no new edits.", "ok");
      await refresh();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      mirrorBusy = false;
      await loadMirror();
    }
  }

  $effect(() => {
    if (!planId) return;
    write(lastKey, planId);
    lastSeenSeq = 0;
    void refresh();
  });

  onMount(() => {
    void loadList();
    if (!inTauri()) return;
    void loadAgents();
    const offDone = onAgentDone((run) => {
      const d = delegationOf(run.task);
      if (!d) return;
      void loadRuns();
      if (d.plan !== planId) return;
      if (run.status === "error") toast(`Step ${d.n}: the AI run failed${run.summary.error ? ` (${run.summary.error[1]})` : ""}`, "error", 9000);
      else if (run.status === "ok") toast(`Step ${d.n}: the AI finished; check the plan history for its report`, "ok", 6000);
      void refresh();
      // Next queued step, only after a clean finish.
      if (queue.length && run.status === "ok") {
        const [next, ...rest] = queue;
        queue = rest;
        void handToAi(next);
      } else if (run.status !== "ok") queue = [];
    });
    let timer: ReturnType<typeof setTimeout> | undefined;
    const off = onPlansChanged((id) => {
      // Coalesce bursts (a batch of ops, an AI turn).
      clearTimeout(timer);
      timer = setTimeout(() => {
        void loadList();
        if (!id || id === planId) void refresh();
      }, 120);
    });
    return () => {
      clearTimeout(timer);
      void off.then((f) => f());
      void offDone.then((f) => f());
    };
  });

  async function create(): Promise<void> {
    const g = goal.trim();
    if (!g) return;
    try {
      const id = await plansApi.create(g, outline.split(/\r?\n/));
      goal = "";
      outline = "";
      creating = false;
      await loadList();
      planId = id;
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }

  async function doImport(): Promise<void> {
    if (!importText.trim()) return;
    try {
      const id = await plansApi.importMd(importText);
      importText = "";
      importing = false;
      await loadList();
      planId = id;
      toast("Plan imported.", "ok");
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }

  async function doExport(): Promise<void> {
    try {
      exported = await plansApi.exportMd(planId);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function saveExport(): Promise<void> {
    if (exported === null) return;
    const path = `plans/${planId}.md`;
    try {
      await api.createFile(path).catch(() => undefined);
      await api.writeFile(path, exported, "utf-8", "lf");
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      openFile(path);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function remove(): Promise<void> {
    const p = plans.find((x) => x.id === planId);
    if (!p || !confirm(`Delete the plan "${p.title || p.goal}"? Its history goes with it.`)) return;
    try {
      await plansApi.delete(planId);
      planId = "";
      detail = null;
      await loadList();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function undo(): Promise<void> {
    if (!planId) return;
    try {
      await plansApi.undo(planId);
      toast("Undone your last change.", "ok", 2500);
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
    await refresh();
  }

  async function showBriefing(n: number, to?: "human" | "ai"): Promise<void> {
    const step = detail?.plan.steps.find((s) => s.n === n);
    const target = to ?? (step?.who === "ai" ? "ai" : "human");
    try {
      const text = await plansApi.handoff(planId, n, target);
      briefing = { n, to: target, text, title: step?.title ?? `Step ${n}` };
      sideOpen = true;
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function markDone(r: StepRef): Promise<void> {
    try {
      await plansApi.apply(planId, [{ op: "set_state", n: r.n, state: "done" }]);
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
    await refresh();
  }

  async function start(r: StepRef): Promise<void> {
    try {
      await plansApi.apply(planId, [{ op: "set_state", n: r.n, state: "doing" }]);
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
    await refresh();
  }

  async function answer(id: number): Promise<void> {
    const text = (answers[id] ?? "").trim();
    if (!text) return;
    try {
      await plansApi.apply(planId, [{ op: "answer", id, text }]);
      answers = { ...answers, [id]: "" };
    } catch (e) {
      toast(errorText(e), "error");
    }
    await refresh();
  }

  const plan = $derived(detail?.plan ?? null);
  const counts = $derived.by(() => {
    if (detail?.progress) return detail.progress;
    if (!plan) return null;
    const all = { todo: 0, doing: 0, blocked: 0, done: 0, skipped: 0 };
    for (const s of plan.steps) all[stateName(s.state)]++;
    const total = plan.steps.length;
    return { all, percent: total ? Math.round(((all.done + all.skipped) * 100) / total) : 0, bottleneck: null, bottleneck_reason: "" };
  });
  const openQuestions = $derived(plan?.questions.filter((q) => q.to === "human" && !q.answer) ?? []);
  const blocked = $derived(plan?.steps.filter((s) => blockedReason(s.state)) ?? []);
  const myLastUndoable = $derived(history.find((c) => c.actor === "human" && !c.undone && c.op?.op !== "undo" && c.op?.op !== "create"));
  const when = (at: string): string => {
    const d = new Date(at.includes("T") ? at : at.replace(" ", "T"));
    return isNaN(d.getTime()) ? at : d.toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
  };
</script>

<section class="col plans" style:--col-w="1180px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Plans</span>
    {#if plans.length}
      <select bind:value={planId} aria-label="Plan">
        {#each plans as p (p.id)}<option value={p.id}>{p.title || p.goal} ({summaryPercent(p)}%)</option>{/each}
      </select>
    {/if}
    <div class="views" role="tablist" aria-label="View">
      {#each VIEWS as v (v.id)}
        <button class="ghost" role="tab" aria-selected={view === v.id} class:on={view === v.id} onclick={() => setView(v.id)}>{v.label}</button>
      {/each}
    </div>
    <span class="spacer"></span>
    <button class="ghost" onclick={() => (sideOpen = !sideOpen)} aria-pressed={sideOpen} title="Show or hide the side panel">Panel</button>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  {#if error}<div class="notice err">{error}</div>{/if}
  <div class="body">
    <div class="main">
      {#if !planId}
        <div class="welcome">
          <h3>No plan yet</h3>
          <p class="dim">A plan lists what the AI can do and what you do by hand (solder, measure, buy, flash, approve), in order. Kanban, mind map and whiteboard all edit the same plan.</p>
          <button class="primary" onclick={() => ((creating = true), (sideOpen = true))}>New plan</button>
          <button onclick={() => ((importing = true), (sideOpen = true))}>Import Markdown</button>
        </div>
      {:else if view === "kanban"}
        <KanbanView {planId} {version} onPick={(n) => void showBriefing(n)} />
      {:else if view === "mindmap"}
        <MindmapView {planId} {version} onPick={(n) => void showBriefing(n)} />
      {:else}
        <WhiteboardView {planId} {version} onPick={(n) => void showBriefing(n)} onUndo={undo} />
      {/if}
    </div>
    {#if sideOpen}
      <aside class="side" aria-label="Plan details">
        {#if briefing}
          <section class="box brief">
            <div class="head">
              <h4>Briefing: step {briefing.n}</h4>
              <span class="spacer"></span>
              <button class="ghost" onclick={() => briefing && void showBriefing(briefing.n, briefing.to === "ai" ? "human" : "ai")} title="Switch who the briefing is for">For {briefing.to === "ai" ? "you" : "AI"}</button>
              {#if briefing.to === "ai"}<button class="ghost" disabled={handing !== null || !delegateTo} onclick={() => briefing && void handToAi(briefing.n)} title="Start {delegateLabel || 'the AI'} on this step now">Hand to AI ▸</button>{/if}
              <button class="ghost" onclick={() => briefing && void copyText(briefing.text)}>Copy</button>
              <button class="ghost" onclick={() => (briefing = null)} aria-label="Close briefing">✕</button>
            </div>
            <p class="faint small">{briefing.title} · handed to {briefing.to === "ai" ? "the AI" : "you"}</p>
            <pre class="brief-text">{briefing.text}</pre>
          </section>
        {/if}

        <section class="box">
          <div class="head">
            <h4>Plans</h4>
            <span class="spacer"></span>
            <button class="ghost" onclick={() => ((creating = !creating), (importing = false))} aria-expanded={creating}>New</button>
            <button class="ghost" onclick={() => ((importing = !importing), (creating = false))} aria-expanded={importing}>Import</button>
          </div>
          {#if creating}
            <form
              class="form"
              onsubmit={(e) => {
                e.preventDefault();
                void create();
              }}
            >
              <label><span>Goal</span><input type="text" bind:value={goal} placeholder="Gripper opens and closes from a button" /></label>
              <label><span>Outline (optional, one step per line)</span><textarea rows="4" bind:value={outline} placeholder={"Pick a servo\nWrite the PWM driver\nFlash it"}></textarea></label>
              <div class="row end">
                <button type="button" class="ghost" onclick={() => (creating = false)}>Cancel</button>
                <button type="submit" class="primary" disabled={!goal.trim()}>Create</button>
              </div>
            </form>
          {/if}
          {#if importing}
            <div class="form">
              <label><span>Plan Markdown</span><textarea rows="6" bind:value={importText} placeholder={"---\nplan: servo-gripper\ngoal: …\n---\n## Steps\n- [ ] 1. Pick a servo @who(human)"}></textarea></label>
              <div class="row end">
                <button class="ghost" onclick={() => (importing = false)}>Cancel</button>
                <button class="primary" onclick={() => void doImport()} disabled={!importText.trim()}>Import</button>
              </div>
            </div>
          {/if}
          <ul class="plist">
            {#each plans as p (p.id)}
              <li>
                <button class="ghost pl" class:on={p.id === planId} aria-current={p.id === planId} onclick={() => (planId = p.id)}>
                  <span class="pt">{p.title || p.goal}</span>
                  <span class="faint small">{summaryPercent(p)}% · {p.status}</span>
                </button>
              </li>
            {:else}
              <li class="faint small">No plans in this project.</li>
            {/each}
          </ul>
        </section>

        {#if plan}
          <section class="box">
            <h4>{plan.title || "Goal"}</h4>
            <p class="small goal">{plan.goal}</p>
            {#if counts}
              <div class="progress" role="progressbar" aria-valuenow={counts.percent} aria-valuemin={0} aria-valuemax={100} aria-label="Progress">
                <span style="width:{counts.percent}%"></span>
              </div>
              <p class="small dim">
                {counts.percent}% · {counts.all.done} done, {counts.all.doing} doing, {counts.all.todo} to do{#if counts.all.blocked}, <span class="bad">{counts.all.blocked} blocked</span>{/if}
              </p>
              {#if counts.bottleneck}<p class="small amber">Waiting on {counts.bottleneck === "human" ? "you" : counts.bottleneck === "ai" ? "the AI" : "both"}{counts.bottleneck_reason ? `: ${counts.bottleneck_reason}` : ""}</p>{/if}
            {/if}
          </section>

          <section class="box">
            <h4>Next up</h4>
            <h5>Waiting on you</h5>
            <ul class="next">
              {#each detail?.next_human ?? [] as r (r.n)}
                <li>
                  <button class="ghost link" onclick={() => void showBriefing(r.n, "human")}>#{r.n} {r.title}</button>
                  <span class="acts">
                    {#if r.state !== "doing"}<button class="ghost" onclick={() => void start(r)}>Start</button>{/if}
                    <button class="ghost" onclick={() => void markDone(r)}>Done</button>
                  </span>
                </li>
              {:else}
                <li class="faint small">Nothing for you right now.</li>
              {/each}
            </ul>
            <h5>AI can do now</h5>
            <div class="delegate">
              <span class="small faint">Who:</span>
              {#if pickerEntries.length}
                <AgentPicker entries={pickerEntries} value={delegateTo || null} onchange={pickDelegate} disabled={handing !== null} />
              {:else}
                <span class="small faint">no AI set up (Settings → AI)</span>
              {/if}
              <select bind:value={delegateMode} onchange={() => write("mn.plans.delegate.mode", delegateMode)} aria-label="What the AI may do" title="Edit: it may change files (agent CLIs ask per your AI controls). Read-only: it only reads and reports.">
                <option value="edit">may edit</option>
                <option value="read_only">read-only</option>
              </select>
            </div>
            <form class="ask" onsubmit={(e) => { e.preventDefault(); void askAi(); }}>
              <input type="text" bind:value={askText} placeholder="Tell the AI… (split step 4, add test steps, plan the enclosure)" aria-label="Request for the AI about this plan" disabled={handing !== null} />
              <button type="submit" disabled={!askText.trim() || handing !== null || !delegateTo}>Send</button>
            </form>
            <ul class="next">
              {#each detail?.next_ai ?? [] as r (r.n)}
                {@const run = stepRuns.get(r.n)}
                <li>
                  <button class="ghost link" onclick={() => void showBriefing(r.n, "ai")}>#{r.n} {r.title}</button>
                  <span class="acts">
                    {#if run?.status === "running"}
                      <span class="small amber">working…</span>
                    {:else}
                      <button class="ghost" disabled={handing !== null || !delegateTo} onclick={() => void handToAi(r.n)} title="Start {delegateLabel || 'the AI'} on this step with its briefing; it reports back on the plan">{handing === r.n ? "Starting…" : "Hand to AI"}</button>
                      <button class="ghost" onclick={() => asCheckedRun(r.n)} title="Open the Runs column with this step as the goal: short checked steps with a budget (best for small local models)">Run…</button>
                    {/if}
                  </span>
                </li>
              {:else}
                <li class="faint small">Nothing the AI can start.</li>
              {/each}
            </ul>
            {#if (detail?.next_ai ?? []).length > 1}
              <button class="ghost small" disabled={handing !== null || !delegateTo || queue.length > 0} onclick={() => void doAllReady()} title="Hand the ready AI steps over one after another; stops at the first failure">{queue.length ? `${queue.length} more queued…` : `Do all ${(detail?.next_ai ?? []).length} in order`}</button>
            {/if}
            {#if stepRuns.size}
              <h5>Handed to the AI</h5>
              <ul class="next runs">
                {#each [...stepRuns.entries()].sort((a, b) => b[1].started_ms - a[1].started_ms).slice(0, 8) as [n, run] (run.id)}
                  <li>
                    <span class="small">{n === 0 ? "Plan request" : `#${n} ${plan?.steps.find((s) => s.n === n)?.title ?? ""}`}</span>
                    <span class="acts">
                      <span class="pill st-{run.status}" title={run.summary.text.slice(0, 400) || run.status}>{run.status === "running" ? "working" : run.status}</span>
                      <span class="faint small">{pickerEntries.find((e) => e.agent === run.agent)?.label ?? run.agent}</span>
                      {#if run.status === "running"}<button class="ghost" onclick={() => void cancelRun(run.id)}>Stop</button>{/if}
                    </span>
                    {#if run.status !== "running" && run.summary.text}<p class="small faint result">{run.summary.text.slice(0, 220)}{run.summary.text.length > 220 ? "…" : ""}</p>{/if}
                  </li>
                {/each}
              </ul>
            {/if}
          </section>

          {#if openQuestions.length}
            <section class="box">
              <h4>Questions for you</h4>
              {#each openQuestions as q (q.id)}
                <div class="q">
                  <p class="small">{q.text}{#if q.step} <span class="faint">(step {q.step})</span>{/if}</p>
                  <form
                    class="row"
                    onsubmit={(e) => {
                      e.preventDefault();
                      void answer(q.id);
                    }}
                  >
                    <input type="text" placeholder="Answer…" value={answers[q.id] ?? ""} oninput={(e) => (answers = { ...answers, [q.id]: e.currentTarget.value })} aria-label="Answer" />
                    <button type="submit">Answer</button>
                  </form>
                </div>
              {/each}
            </section>
          {/if}

          {#if detail?.problems.length || blocked.length}
            <section class="box">
              <h4>Problems</h4>
              <ul class="probs">
                {#each blocked as s (s.n)}<li class="small"><span class="bad">blocked</span> #{s.n} {s.title}: {blockedReason(s.state)}</li>{/each}
                {#each detail?.problems ?? [] as p (p.code + (p.step ?? ""))}<li class="small"><span class={p.level === "error" ? "bad" : "amber"}>{p.level}</span> {p.message}</li>{/each}
              </ul>
            </section>
          {/if}

          <section class="box">
            <div class="head">
              <h4>History</h4>
              <span class="spacer"></span>
              <button class="ghost" onclick={() => void undo()} disabled={!myLastUndoable} title="Undo your latest change (the AI's changes are undone by the AI)">Undo</button>
            </div>
            <ul class="hist">
              {#each history.slice(0, 40) as c (c.seq)}
                <li class:undone={c.undone} class:ai={c.actor === "ai"}>
                  <span class="actor actor-{c.actor}">{c.actor === "ai" ? "AI" : "you"}</span>
                  <span class="ht">{changeText(c)}</span>
                  <span class="faint small">{when(c.at)}</span>
                </li>
              {:else}
                <li class="faint small">No changes yet.</li>
              {/each}
            </ul>
          </section>

          <section class="box">
            <div class="head">
              <h4>Markdown</h4>
              <span class="spacer"></span>
              <button class="ghost" onclick={() => void doExport()}>Export</button>
              <button class="ghost warn-t" onclick={() => void remove()}>Delete plan</button>
            </div>
            {#if exported !== null}
              <textarea class="export mono" rows="8" readonly value={exported} aria-label="Exported Markdown"></textarea>
              <div class="row end">
                <button class="ghost" onclick={() => (exported = null)}>Close</button>
                <button class="ghost" onclick={() => exported !== null && void copyText(exported)}>Copy</button>
                <button onclick={() => void saveExport()}>Save as plans/{planId}.md</button>
              </div>
            {/if}
            {#if mirror}
              <label class="row mirror" title="Keep plans/<plan>.md up to date after every change; edits you make to that file can be imported back">
                <input type="checkbox" checked={mirror.enabled} disabled={mirrorBusy} onchange={(e) => void toggleMirror(e.currentTarget.checked)} />
                Mirror to <span class="mono">plans/</span> as Markdown
              </label>
              <p class="faint small" class:warn-t={mirror.status?.kind === "conflict"}>{mirrorText(mirror.enabled ? mirror.status : null)}</p>
              {#if mirror.enabled && canImport(mirror.status)}
                <div class="row end"><button disabled={mirrorBusy} onclick={() => void importMirror()}>Import changes from file</button></div>
              {/if}
            {/if}
          </section>
        {/if}
      </aside>
    {/if}
  </div>
</section>

<style>
  .delegate {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    margin: 2px 0 6px;
  }
  .ask {
    display: flex;
    gap: 6px;
    margin-bottom: 6px;
  }
  .ask input {
    flex: 1;
    min-width: 0;
  }
  .runs li {
    flex-wrap: wrap;
  }
  .runs .result {
    flex-basis: 100%;
    margin: 2px 0 0;
  }
  .pill {
    padding: 1px 6px;
    border-radius: 9px;
    font-size: 10px;
    border: 1px solid var(--border-strong);
  }
  .st-running {
    color: var(--amber, orange);
  }
  .st-ok {
    color: var(--green, #3c3);
  }
  .st-error {
    color: var(--red, #e55);
  }

  .body {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .main {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .main > :global(*) {
    flex: 1;
    min-height: 0;
  }
  .side {
    flex: 0 0 300px;
    min-height: 0;
    overflow: auto;
    border-left: 1px solid var(--border);
    background: var(--panel);
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .views {
    display: inline-flex;
    gap: 2px;
  }
  .views .on,
  .pl.on {
    background: var(--cyan-dim);
    color: var(--accent-fg);
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .welcome {
    padding: 40px;
    max-width: 520px;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 8px;
    flex: 0 0 auto !important;
  }
  .welcome h3 {
    margin: 0;
  }
  .box {
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 8px;
    font-size: 12px;
  }
  .box h4 {
    margin: 0 0 4px;
    font-size: 12px;
    font-weight: 600;
  }
  .box h5 {
    margin: 6px 0 2px;
    font-size: 11px;
    font-weight: 600;
    color: var(--fg-dim);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .head h4 {
    margin: 0;
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin: 6px 0;
  }
  .form label {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 11px;
    color: var(--fg-dim);
  }
  textarea {
    font: inherit;
    font-size: 12px;
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px 6px;
    resize: vertical;
  }
  .row {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .row input {
    flex: 1;
    min-width: 0;
  }
  .row.end {
    justify-content: flex-end;
  }
  .row.mirror {
    margin-top: 6px;
    font-size: 12px;
  }
  .row.mirror input {
    flex: none;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .plist .pl {
    width: 100%;
    justify-content: space-between;
    gap: 6px;
  }
  .pt {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .goal {
    margin: 0 0 6px;
    color: var(--fg);
  }
  .progress {
    height: 6px;
    border-radius: 3px;
    background: var(--panel-2);
    overflow: hidden;
  }
  .progress span {
    display: block;
    height: 100%;
    background: var(--green);
  }
  .next li {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .next .link {
    flex: 1;
    min-width: 0;
    justify-content: flex-start;
    overflow: hidden;
    text-overflow: ellipsis;
    padding: 0 4px;
  }
  .acts {
    display: inline-flex;
  }
  .acts button {
    padding: 0 6px;
  }
  .who,
  .actor {
    font-size: 10px;
    font-weight: 600;
    padding: 0 5px;
    border-radius: 8px;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
    flex: none;
  }
  .who-ai,
  .actor-ai {
    color: var(--accent-fg);
    background: var(--cyan-dim);
    border-color: color-mix(in srgb, var(--accent) 45%, transparent);
  }
  .who-both {
    color: var(--warn-fg);
    background: var(--amber-dim);
  }
  .hist li {
    display: grid;
    grid-template-columns: auto 1fr auto;
    gap: 6px;
    align-items: baseline;
    padding: 2px 0;
    border-bottom: 1px solid var(--border);
  }
  .hist li.ai {
    background: color-mix(in srgb, var(--accent) 6%, transparent);
  }
  .hist li.undone .ht {
    text-decoration: line-through;
    color: var(--fg-faint);
  }
  .probs li {
    padding: 2px 0;
  }
  .q p {
    margin: 4px 0;
  }
  .brief {
    border-color: var(--accent);
  }
  .brief-text {
    margin: 0;
    max-height: 340px;
    overflow: auto;
    white-space: pre-wrap;
    font-size: 11px;
    font-family: var(--mono);
    background: var(--panel-2);
    padding: 6px;
    border-radius: var(--radius);
  }
  .export {
    width: 100%;
    box-sizing: border-box;
    font-size: 11px;
    margin: 6px 0 4px;
  }
  .warn-t {
    color: var(--warn-fg);
  }
</style>
