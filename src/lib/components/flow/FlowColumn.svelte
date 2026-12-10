<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { app, closeColumn, errorText, toast } from "../../state.svelte";
  import FlowCanvas from "./FlowCanvas.svelte";
  import FlowBlocks from "./FlowBlocks.svelte";
  import FlowPalette from "./FlowPalette.svelte";
  import FlowInspector from "./FlowInspector.svelte";
  import FlowDebugger from "./FlowDebugger.svelte";
  import FlowHistory from "./FlowHistory.svelte";
  import FlowCaps from "./FlowCaps.svelte";
  import FlowList from "./FlowList.svelte";
  import { exportLocal, flowApi, localFlows, missingCommand, onFlowEvent, sanitizeImported, slug } from "../../flow/api";
  import { STARTERS, spec } from "../../flow/catalog";
  import { addNode, findNode, fromStarter, layoutNew, newFlow, newId } from "../../flow/graph";
  import { applyEvent, emptyRun, fromRecord, isLive, statusLine, type RunView } from "../../flow/debug";
  import type { Flow, FlowEntry, FlowView, HumanReply, Json, Limits, Problem, RunSummary, ToolRow } from "../../flow/types";

  // Flows: n8n / Node-RED style automation for AI loops, tools and events,
  // with a Scratch-style block view of the same flow (crate mn-flow).
  // Flows live in flows/<name>.flow.json. Nothing a flow does needs more
  // than what you granted it in Access; imported flows start with nothing.
  let { column, index }: { column: { id: number; kind: string; path?: string }; index: number } = $props();

  const LAST = "mn.flow.last";
  let path = $state(untrack(() => column.path ?? ""));
  let flow = $state.raw<Flow | null>(null);
  // Nodes an AI builder added (manual / AI tags), refreshed when the flow changes.
  let aiNodes = $state.raw(new Set<string>());
  $effect(() => {
    const id = flow?.id;
    void flow?.nodes.length;
    if (id) void flowApi.aiNodes(id).then((l) => (aiNodes = new Set(l)), () => (aiNodes = new Set()));
  });
  let view = $state.raw<FlowView | null>(null);
  let offline = $state(false);
  let entries = $state.raw<FlowEntry[]>([]);
  let tools = $state.raw<ToolRow[]>([]);
  let problems = $state.raw<Problem[]>([]);
  let mode = $state<"nodes" | "blocks">("nodes");
  let left = $state<"palette" | "flows">("palette");
  let right = $state<"inspect" | "debug" | "runs" | "access">("inspect");
  let showLeft = $state(true);
  let showRight = $state(true);
  let selected = $state<string | null>(null);
  let selectedEdge = $state<string | null>(null);
  let breakpoints = $state<Set<string>>(new Set());
  let run = $state.raw<RunView>(emptyRun());
  let runs = $state.raw<RunSummary[]>([]);
  let viewing = $state<string | null>(null);
  let trigger = $state("");
  let token = $state<{ token: string; url: string; listener: string } | null>(null);
  let canvas: FlowCanvas | undefined = $state();
  let blocksView: FlowBlocks | undefined = $state();
  let past: Flow[] = [];
  let future: Flow[] = [];
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let checkTimer: ReturnType<typeof setTimeout> | undefined;

  const live = $derived(isLive(run.status));
  const errorCount = $derived(problems.filter((p) => p.severity === "error").length);
  const canRun = $derived(!offline && !!flow && flow.triggers.length > 0);

  onMount(() => {
    let unlisten: (() => void) | undefined;
    void (async () => {
      try {
        const rows = await flowApi.tools();
        tools = rows.map((t) => ({ name: t.name, group: t.group, safety: t.safety, description: t.description }));
      } catch {
        tools = [];
      }
      await refreshList();
      const start = path || readLast();
      if (start) await open(start);
      else left = "flows";
      try {
        unlisten = await onFlowEvent((m) => {
          if (!flow || m.flow_id !== flow.id) return;
          if (m.event.kind === "started") {
            run = applyEvent(emptyRun(), m.event);
            viewing = null;
          } else if (m.run_id === run.runId) {
            run = applyEvent(run, m.event);
          }
          if (m.event.kind === "waiting") {
            right = "debug";
            showRight = true;
          }
          if (m.event.kind === "finished") void loadRuns();
        });
      } catch {
        /* no event channel (browser build) */
      }
    })();
    return () => {
      unlisten?.();
      clearTimeout(saveTimer);
      clearTimeout(checkTimer);
    };
  });

  function readLast(): string {
    try {
      return localStorage.getItem(LAST) ?? "";
    } catch {
      return "";
    }
  }

  function remember(p: string): void {
    try {
      localStorage.setItem(LAST, p);
    } catch {
      /* ignore */
    }
  }

  async function refreshList(): Promise<void> {
    try {
      entries = await flowApi.list();
      offline = false;
    } catch (e) {
      if (!missingCommand(e)) toast(errorText(e), "error");
      offline = true;
      entries = localFlows.list();
    }
  }

  function loaded(f: Flow, v: FlowView | null, p: string): void {
    flow = layoutNew(f);
    view = v;
    path = p;
    remember(p);
    problems = v?.problems ?? [];
    selected = null;
    selectedEdge = null;
    past = [];
    future = [];
    breakpoints = new Set();
    run = emptyRun();
    viewing = null;
    trigger = (f.triggers.find((t) => t.type === "trigger.manual") ?? f.triggers[0])?.id ?? "";
    left = "palette";
    void loadRuns();
  }

  async function open(p: string): Promise<void> {
    await saveNow();
    if (!offline) {
      try {
        const v = await flowApi.load(p);
        loaded(v.flow, v, v.path);
        return;
      } catch (e) {
        if (!missingCommand(e)) {
          toast(errorText(e), "error", 8000);
          return;
        }
        offline = true;
      }
    }
    const f = localFlows.load(p);
    if (f) loaded(f, null, p);
  }

  async function create(name: string, starter: string | null): Promise<void> {
    await saveNow();
    if (!offline) {
      try {
        const v = await flowApi.create(name, starter);
        loaded(v.flow, v, v.path);
        await refreshList();
        return;
      } catch (e) {
        if (!missingCommand(e)) {
          toast(errorText(e), "error", 8000);
          return;
        }
        offline = true;
      }
    }
    const s = starter ? STARTERS.find((x) => x.id === starter) : undefined;
    const f = s ? fromStarter(s, name) : newFlow(name);
    let p = `flows/${slug(f.name)}.flow.json`;
    if (localFlows.load(p)) p = `flows/${slug(f.name)}-${newId("").slice(0, 4)}.flow.json`;
    localFlows.save(p, f);
    loaded(f, null, p);
    entries = localFlows.list();
  }

  async function importText(text: string): Promise<void> {
    if (!offline) {
      try {
        const v = await flowApi.importText(text);
        loaded(v.flow, v, v.path);
        await refreshList();
        toast("Imported. It has no capabilities until you grant them in Access.", "ok", 6000);
        return;
      } catch (e) {
        if (!missingCommand(e)) {
          toast(errorText(e), "error", 8000);
          return;
        }
        offline = true;
      }
    }
    try {
      const imported = sanitizeImported(JSON.parse(text));
      const p = `flows/${slug(imported.name)}-${newId("").slice(0, 4)}.flow.json`;
      localFlows.save(p, imported);
      loaded(imported, null, p);
      entries = localFlows.list();
    } catch (e) {
      toast(`Import failed: ${errorText(e)}`, "error");
    }
  }

  async function exportCopy(): Promise<void> {
    if (!flow) return;
    let text = exportLocal(flow);
    if (!offline && path) {
      await saveNow();
      try {
        text = await flowApi.exportText(path);
      } catch {
        /* the local export is equivalent */
      }
    }
    try {
      await navigator.clipboard.writeText(text);
      toast("Copied (without grants or webhook token).", "ok");
    } catch {
      toast("Could not reach the clipboard.", "error");
    }
  }

  async function remove(p: string): Promise<void> {
    try {
      if (offline) localFlows.remove(p);
      else await flowApi.remove(p);
    } catch (e) {
      toast(errorText(e), "error");
    }
    if (p === path) {
      flow = null;
      view = null;
      path = "";
    }
    await refreshList();
  }

  // ---- edits: undo history, autosave, validation
  /** Live changes during a drag (commit = false) share one undo step: the
   *  flow as it was when the drag began. */
  let dragBase: Flow | null = null;
  function change(f: Flow, commit = true): void {
    if (!flow) return;
    if (!commit) {
      dragBase ??= flow;
      flow = f;
      return;
    }
    const base = dragBase ?? flow;
    dragBase = null;
    if (base !== f) {
      past = [...past.slice(-99), base];
      future = [];
    }
    flow = f;
    schedule();
  }

  function undo(): void {
    const prev = past.pop();
    if (!prev || !flow) return;
    future = [flow, ...future];
    flow = prev;
    schedule();
  }

  function redo(): void {
    const next = future.shift();
    if (!next || !flow) return;
    past = [...past, flow];
    flow = next;
    schedule();
  }

  function schedule(): void {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => void saveNow(), 500);
    clearTimeout(checkTimer);
    checkTimer = setTimeout(() => void check(), 700);
  }

  async function saveNow(): Promise<void> {
    clearTimeout(saveTimer);
    saveTimer = undefined;
    const f = flow;
    if (!f) return;
    if (offline) {
      localFlows.save(path || `flows/${slug(f.name)}.flow.json`, f);
      return;
    }
    try {
      const v = await flowApi.save(path || null, f);
      view = v;
      if (v.path !== path) {
        path = v.path;
        remember(path);
        void refreshList();
      }
      problems = v.problems;
    } catch (e) {
      if (missingCommand(e)) {
        offline = true;
        localFlows.save(path || `flows/${slug(f.name)}.flow.json`, f);
      } else toast(`Save failed: ${errorText(e)}`, "error", 8000);
    }
  }

  async function check(): Promise<void> {
    if (!flow || offline) return;
    try {
      problems = await flowApi.validate(flow);
    } catch {
      /* the next save reports problems too */
    }
  }

  // ---- adding nodes
  function addType(type: string): void {
    if (!flow) return;
    if (mode === "blocks") {
      blocksView?.addType(type);
      return;
    }
    const at = canvas?.center() ?? [80, 80];
    dropType(type, at);
  }

  function dropType(type: string, at: [number, number]): void {
    if (!flow) return;
    try {
      const r = addNode(flow, type, { at: spec(type)?.category === "trigger" ? undefined : at });
      change(r.flow);
      selected = r.id;
      right = "inspect";
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  // ---- runs
  function toggleBreakpoint(id: string): void {
    const next = new Set(breakpoints);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    breakpoints = next;
    if (live && run.runId) void flowApi.breakpoints(run.runId, [...next]).catch(() => undefined);
  }

  async function start(fromTrigger: string | null = null, payload: Json | null = null): Promise<void> {
    if (!flow || offline) return;
    await saveNow();
    try {
      const r = await flowApi.run(path, fromTrigger ?? (trigger || null), payload, [...breakpoints]);
      run = { ...emptyRun(), runId: r.run_id, flowId: flow.id, status: { status: "running" } };
      viewing = null;
      right = "debug";
      showRight = true;
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }

  async function control(what: "stop" | "pause" | "step" | "resume"): Promise<void> {
    const id = run.runId;
    if (!id) return;
    try {
      await flowApi[what](id);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function answer(reply: HumanReply): Promise<void> {
    if (!run.runId) return;
    try {
      await flowApi.answer(run.runId, reply);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function loadRuns(): Promise<void> {
    if (!flow || offline) return;
    try {
      runs = await flowApi.runs(flow.id);
    } catch {
      runs = [];
    }
  }

  async function viewRun(id: string): Promise<void> {
    if (!flow) return;
    try {
      run = fromRecord(await flowApi.record(flow.id, id));
      viewing = id;
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function replay(id: string, real: boolean): Promise<void> {
    if (!flow) return;
    await saveNow();
    try {
      const r = real ? await flowApi.rerun(path, id) : await flowApi.replay(path, id, [...breakpoints]);
      run = { ...emptyRun(), runId: r.run_id, flowId: flow.id, status: { status: "running" } };
      viewing = null;
      right = "debug";
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }

  // ---- access (user-only paths)
  async function grant(cap: string, on: boolean): Promise<void> {
    if (!flow || offline) return;
    await saveNow();
    try {
      const v = on ? await flowApi.grant(path, cap) : await flowApi.revoke(path, cap);
      view = v;
      flow = { ...flow, capabilities: v.flow.capabilities };
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  function setLimits(patch: Partial<Limits>): void {
    if (!flow) return;
    change({ ...flow, limits: { ...flow.limits, ...patch } });
    void saveNow();
  }

  async function webhookToken(triggerId: string): Promise<void> {
    if (!flow || offline) return;
    await saveNow();
    try {
      token = await flowApi.webhookToken(path, triggerId);
      const v = await flowApi.load(path);
      flow = v.flow;
      view = v;
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  function key(e: KeyboardEvent): void {
    const t = e.target as HTMLElement;
    if (t.closest("input, textarea, select")) return;
    const mod = e.ctrlKey || e.metaKey;
    if (mod && e.key.toLowerCase() === "z") {
      e.preventDefault();
      if (e.shiftKey) redo();
      else undo();
    } else if (mod && e.key.toLowerCase() === "y") {
      e.preventDefault();
      redo();
    }
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (undo / redo shortcuts for the flow) -->
<section class="col flow-col" style:--col-w="1180px" onfocusin={() => (app.focused = index)} onkeydown={key} aria-label="Flows" tabindex="-1">
  <header>
    <span class="name">Flow</span>
    {#if flow}
      <span class="fname" title={path}>{flow.name}</span>
    {/if}
    {#if run.status}
      <span class="state {run.status.status}" role="status" title={statusLine(run.status)}>● {statusLine(run.status)}</span>
    {:else if errorCount}
      <span class="state failed">{errorCount} problem{errorCount === 1 ? "" : "s"}</span>
    {/if}
    <span class="spacer"></span>
    {#if flow}
      <div class="seg" role="radiogroup" aria-label="View">
        <button role="radio" aria-checked={mode === "nodes"} class:on={mode === "nodes"} onclick={() => (mode = "nodes")} title="Node graph">Nodes</button>
        <button role="radio" aria-checked={mode === "blocks"} class:on={mode === "blocks"} onclick={() => (mode = "blocks")} title="Scratch-style blocks">Blocks</button>
      </div>
      {#if flow.triggers.length > 1 && !live}
        <select bind:value={trigger} aria-label="Run from trigger" title="Run from this trigger">
          {#each flow.triggers as t (t.id)}<option value={t.id}>{t.id}</option>{/each}
        </select>
      {/if}
      {#if live && run.status?.status === "paused"}
        <button class="primary" onclick={() => control("resume")} title="Continue to the next breakpoint">▶ Continue</button>
        <button onclick={() => control("step")} title="Run one node">⏭ Step</button>
      {:else if live}
        <button onclick={() => control("pause")} disabled={run.status?.status === "waiting"} title="Pause before the next node">⏸ Pause</button>
      {:else}
        <button class="primary" onclick={() => start()} disabled={!canRun} title={canRun ? "Run now, with you watching (tools still ask before changing things)" : offline ? "Running needs the desktop app" : "Add a trigger first"}>▶ Run</button>
      {/if}
      {#if live}<button class="warn" onclick={() => control("stop")} title="Stop the run">■ Stop</button>{/if}
    {/if}
    <button class="ghost" onclick={() => (showLeft = !showLeft)} aria-pressed={showLeft} title="Show or hide the palette">☰</button>
    <button class="ghost" onclick={() => (showRight = !showRight)} aria-pressed={showRight} title="Show or hide the side panel">◧</button>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  {#if offline}
    <div class="notice warn">The flow engine is not available here: flows are kept in this window's storage and cannot run. Open the desktop app to run them.</div>
  {/if}
  {#if view?.requested.length}
    <div class="notice warn">This flow file lists capabilities never granted on this machine ({view.requested.join(", ")}). Review them in Access.</div>
  {/if}
  {#if token}
    <div class="notice token" role="alert">
      Webhook token (shown once): <code>{token.token}</code> · POST to <code>{token.url}</code> with <code>Authorization: Bearer &lt;token&gt;</code> · listener {token.listener}
      <button class="ghost" onclick={() => navigator.clipboard?.writeText(token?.token ?? "")}>Copy</button>
      <button class="ghost" onclick={() => (token = null)} aria-label="Dismiss">✕</button>
    </div>
  {/if}

  <div class="body" class:noleft={!showLeft} class:noright={!showRight}>
    {#if showLeft}
      <aside class="left">
        <div class="tabs" role="tablist">
          <button role="tab" aria-selected={left === "palette"} class:on={left === "palette"} onclick={() => (left = "palette")}>Palette</button>
          <button role="tab" aria-selected={left === "flows"} class:on={left === "flows"} onclick={() => (left = "flows")}>Flows</button>
        </div>
        <div class="pane">
          {#if left === "palette" && flow}
            <FlowPalette variant={mode} onadd={addType} />
          {:else}
            <FlowList {entries} current={path} {offline} oncreate={create} onopen={open} onimport={importText} onexport={exportCopy} ondelete={remove} />
          {/if}
        </div>
      </aside>
    {/if}

    <main class="main">
      {#if !flow}
        <div class="welcome">
          <h3>Flows</h3>
          <p>Wire triggers, AI loops, tools and checkpoints together, like n8n or Node-RED, or stack them as blocks like Scratch. Start from a starter in the Flows tab, or make a new flow.</p>
          <p class="dim">A flow can only use what you grant it. Flows started by a trigger never drive hardware.</p>
        </div>
      {:else if mode === "nodes"}
        <FlowCanvas
          bind:this={canvas}
          {aiNodes}
          {flow}
          {run}
          {selected}
          {selectedEdge}
          {breakpoints}
          {problems}
          onchange={change}
          onselect={(id) => {
            selected = id;
            if (id) right = right === "debug" && live ? "debug" : "inspect";
          }}
          onselectedge={(k) => {
            selectedEdge = k;
            if (k) right = "debug";
          }}
          ondroptype={dropType}
          ontogglebreakpoint={toggleBreakpoint}
        />
      {:else}
        <FlowBlocks
          bind:this={blocksView}
          {flow}
          {run}
          {selected}
          onchange={(f) => change(f)}
          onselect={(id) => {
            selected = id;
            if (id) right = "inspect";
          }}
          onopennodes={() => (mode = "nodes")}
        />
      {/if}
    </main>

    {#if showRight && flow}
      <aside class="right">
        <div class="tabs" role="tablist">
          <button role="tab" aria-selected={right === "inspect"} class:on={right === "inspect"} onclick={() => (right = "inspect")}>Inspect</button>
          <button role="tab" aria-selected={right === "debug"} class:on={right === "debug"} onclick={() => (right = "debug")}>Debug{run.waiting ? " •" : ""}</button>
          <button
            role="tab"
            aria-selected={right === "runs"}
            class:on={right === "runs"}
            onclick={() => {
              right = "runs";
              void loadRuns();
            }}>Runs</button
          >
          <button role="tab" aria-selected={right === "access"} class:on={right === "access"} onclick={() => (right = "access")}>Access</button>
        </div>
        <div class="pane">
          {#if right === "inspect"}
            <FlowInspector
              {flow}
              nodeId={selected && findNode(flow, selected) ? selected : null}
              {tools}
              {problems}
              {breakpoints}
              {canRun}
              onchange={(f) => change(f)}
              onselect={(id) => (selected = id)}
              ontogglebreakpoint={toggleBreakpoint}
              onrunfrom={(t, p) => start(t, p)}
              onwebhooktoken={webhookToken}
            />
          {:else if right === "debug"}
            <FlowDebugger {run} {flow} {selectedEdge} {breakpoints} onanswer={answer} onselect={(id) => (selected = id)} onselectedge={(k) => (selectedEdge = k)} ontogglebreakpoint={toggleBreakpoint} />
          {:else if right === "runs"}
            <FlowHistory {runs} {offline} {viewing} onview={viewRun} onreplay={(id) => replay(id, false)} onrerun={(id) => replay(id, true)} onrefresh={loadRuns} />
          {:else}
            <FlowCaps {view} {flow} {offline} ongrant={(c) => grant(c, true)} onrevoke={(c) => grant(c, false)} onlimits={setLimits} />
          {/if}
        </div>
      </aside>
    {/if}
  </div>
</section>

<style>
  .flow-col {
    /* Category and canvas colours come from each design's own tokens. */
    --flow-trigger: var(--syn-keyword);
    --flow-ai: var(--syn-meta);
    --flow-tool: var(--syn-type);
    --flow-logic: var(--accent-2);
    --flow-data: var(--syn-string);
    --flow-human: var(--syn-func);
    --flow-code: var(--syn-number);
    --flow-wire: var(--border-strong);
    --flow-grid: color-mix(in srgb, var(--border) 70%, transparent);
    --flow-node-bg: var(--panel);
    --flow-pulse: var(--accent);
    outline: none;
  }
  :global(:root[data-design="bench"]) .flow-col {
    --flow-node-border: 2px;
    --flow-node-shadow: 0 2px 0 var(--border-strong);
  }
  :global(:root[data-design="paper"]) .flow-col {
    --flow-node-shadow: 0 1px 3px rgb(0 0 0 / 0.14);
    --flow-grid: color-mix(in srgb, var(--border) 45%, transparent);
  }
  :global(:root[data-design="studio"]) .flow-col {
    --flow-radius: 12px;
    --flow-node-shadow: 0 6px 18px rgb(0 0 0 / 0.18);
  }
  :global(:root[data-design="blueprint"]) .flow-col {
    --flow-grid: color-mix(in srgb, var(--accent) 30%, transparent);
    --flow-wire: var(--accent);
    --flow-radius: 0px;
  }
  :global(:root[data-design="tty"]) .flow-col {
    --flow-radius: 0px;
    --flow-font: var(--mono);
    --flow-node-shadow: none;
  }
  header .fname {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 260px;
  }
  .state {
    font-size: 11px;
    color: var(--fg-dim);
    max-width: 320px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .state.running {
    color: var(--accent);
  }
  .state.done {
    color: var(--green);
  }
  .state.failed,
  .state.stopped {
    color: var(--red);
  }
  .state.paused,
  .state.waiting {
    color: var(--accent-2);
  }
  .seg {
    display: inline-flex;
  }
  .seg button {
    border-radius: 0;
    min-height: 24px;
    padding: 0 8px;
  }
  .seg button:first-child {
    border-radius: var(--radius) 0 0 var(--radius);
  }
  .seg button:last-child {
    border-radius: 0 var(--radius) var(--radius) 0;
    margin-left: -1px;
  }
  .seg button.on {
    background: var(--cyan-dim);
    color: var(--accent-fg);
  }
  header select {
    min-height: 24px;
    max-width: 140px;
  }
  .notice.token {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    background: var(--cyan-dim);
  }
  .notice code {
    font-family: var(--mono);
    font-size: 11px;
    word-break: break-all;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: 210px minmax(0, 1fr) 300px;
  }
  .body.noleft {
    grid-template-columns: minmax(0, 1fr) 300px;
  }
  .body.noright {
    grid-template-columns: 210px minmax(0, 1fr);
  }
  .body.noleft.noright {
    grid-template-columns: minmax(0, 1fr);
  }
  aside {
    display: flex;
    flex-direction: column;
    min-height: 0;
    background: var(--panel);
  }
  .left {
    border-right: 1px solid var(--border);
  }
  .right {
    border-left: 1px solid var(--border);
  }
  .tabs {
    display: flex;
    gap: 1px;
    padding: 4px 4px 0;
    border-bottom: 1px solid var(--border);
  }
  .tabs button {
    min-height: 24px;
    padding: 0 8px;
    font-size: 12px;
    border-radius: var(--radius) var(--radius) 0 0;
    border-bottom: none;
    background: transparent;
  }
  .tabs button.on {
    background: var(--bg);
    border-color: var(--border);
    color: var(--fg);
  }
  .pane {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 8px;
  }
  .main {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .welcome {
    margin: auto;
    max-width: 460px;
    padding: 24px;
    color: var(--fg-dim);
  }
  .welcome h3 {
    margin-top: 0;
    color: var(--fg);
  }
  .dim {
    color: var(--fg-faint);
  }
</style>
