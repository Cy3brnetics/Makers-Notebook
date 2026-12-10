<script lang="ts">
  import { badge, preview, statusLine, type RunView } from "../../flow/debug";
  import { findNode } from "../../flow/graph";
  import { nodeTitle } from "../../flow/catalog";
  import type { Flow, HumanReply, Json } from "../../flow/types";

  // Debugger panel: run status, budget used, the approval a run waits for,
  // the selected wire's last values, per-node latency / token badges, the
  // log and the breakpoints.
  let {
    run,
    flow,
    selectedEdge,
    breakpoints,
    onanswer,
    onselect,
    onselectedge,
    ontogglebreakpoint,
  }: {
    run: RunView;
    flow: Flow;
    selectedEdge: string | null;
    breakpoints: Set<string>;
    onanswer: (reply: HumanReply) => void;
    onselect: (id: string | null) => void;
    onselectedge: (key: string | null) => void;
    ontogglebreakpoint: (id: string) => void;
  } = $props();

  let answer = $state("");
  const l = $derived(flow.limits);
  const pct = (a: number, b: number) => (b > 0 ? Math.min(100, Math.round((a / b) * 100)) : a > 0 ? 100 : 0);
  const edge = $derived(selectedEdge ? run.edges[selectedEdge] : undefined);
  const stats = $derived(Object.entries(run.nodes).filter(([, n]) => n.stats && n.stats.runs > 0));
  const time = (ms: number) => new Date(ms).toLocaleTimeString();
  const full = (v: Json) => JSON.stringify(v, null, 2);
</script>

<div class="dbg">
  <section>
    <h4>Run</h4>
    {#if run.status}
      <p class="status {run.status.status}" role="status">{statusLine(run.status)}</p>
      {#if run.runId}<p class="small faint mono">{run.runId}{run.unattended ? " · started by a trigger (unattended)" : " · started by you"}</p>{/if}
    {:else}
      <p class="small dim">No run yet. Press Run, or pick a run in Runs to inspect it.</p>
    {/if}
    <div class="meters">
      <div class="meter" title="Model calls">
        <span>model calls</span><b>{run.usage.model_calls} / {l.max_model_calls}</b>
        <i style="width: {pct(run.usage.model_calls, l.max_model_calls)}%"></i>
      </div>
      <div class="meter" title="Tokens">
        <span>tokens</span><b>{run.usage.tokens} / {l.max_tokens}</b>
        <i style="width: {pct(run.usage.tokens, l.max_tokens)}%"></i>
      </div>
      <div class="meter" title="Spend on paid models">
        <span>cost</span><b>${run.usage.cost_usd.toFixed(2)} / ${l.max_cost_usd.toFixed(2)}</b>
        <i style="width: {pct(run.usage.cost_usd, l.max_cost_usd)}%"></i>
      </div>
    </div>
  </section>

  {#if run.waiting}
    {@const w = run.waiting}
    <section class="waiting" aria-live="polite">
      <h4>{w.kind === "approval" ? "Needs your approval" : "Needs your answer"}</h4>
      <p class="q">{w.title}</p>
      {#if w.detail}<p class="small pre">{w.detail}</p>{/if}
      {#if w.deadline_ms}<p class="small faint">Default after {time(w.deadline_ms)}{w.kind === "approval" ? " (denied)" : ""}</p>{/if}
      {#if w.kind === "approval"}
        <div class="row">
          <button class="primary" onclick={() => onanswer({ reply: "approved" })}>Approve</button>
          <button class="warn" onclick={() => onanswer({ reply: "denied" })}>Deny</button>
        </div>
      {:else if w.choices.length}
        <div class="row">
          {#each w.choices as c (c)}<button onclick={() => onanswer({ reply: "answer", value: c })}>{c}</button>{/each}
        </div>
      {:else}
        <form
          class="row"
          onsubmit={(e) => {
            e.preventDefault();
            onanswer({ reply: "answer", value: answer });
            answer = "";
          }}
        >
          <input type="text" bind:value={answer} aria-label="Your answer" />
          <button class="primary" type="submit">Answer</button>
        </form>
      {/if}
    </section>
  {/if}

  <section>
    <h4>Wire</h4>
    {#if selectedEdge}
      <p class="small mono">{selectedEdge.replace("->", " → ")} <button class="ghost tiny" onclick={() => onselectedge(null)} aria-label="Close wire">✕</button></p>
      {#if edge?.samples.length}
        <ol class="samples">
          {#each [...edge.samples].reverse() as s, i (i)}
            <li>
              <details>
                <summary><span class="faint">{time(s.at_ms)}</span> <code>{preview(s.value, 80)}</code>{#if s.truncated}<span class="faint"> (cut)</span>{/if}</summary>
                <pre>{full(s.value)}</pre>
              </details>
            </li>
          {/each}
        </ol>
      {:else}
        <p class="small dim">Nothing has gone along this wire in this run.</p>
      {/if}
    {:else}
      <p class="small dim">Click a wire (or hover it on the canvas) to see the last values that went along it.</p>
    {/if}
  </section>

  {#if stats.length}
    <section>
      <h4>Nodes</h4>
      <table class="stats">
        <tbody>
          {#each stats as [id, n] (id)}
            {@const fnode = findNode(flow, id)}
            <tr class={n.state}>
              <td><button class="link" onclick={() => onselect(fnode ? id : null)}>{fnode ? nodeTitle(fnode) : id}</button></td>
              <td class="mono small">{n.stats ? badge(n.stats) : ""}</td>
              <td class="small">{n.stats && n.stats.runs > 1 ? `×${n.stats.runs}` : ""}{n.stats?.errors ? ` · ${n.stats.errors} err` : ""}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </section>
  {/if}

  <section>
    <h4>Breakpoints</h4>
    {#if breakpoints.size}
      <ul class="bps">
        {#each [...breakpoints] as id (id)}
          <li><button class="link" onclick={() => onselect(id)}>{id}</button> <button class="ghost tiny" onclick={() => ontogglebreakpoint(id)} aria-label="Remove breakpoint at {id}">✕</button></li>
        {/each}
      </ul>
    {:else}
      <p class="small dim">None. Click the dot on a node (or press B) to pause before it; then Step or Continue.</p>
    {/if}
  </section>

  {#if run.log.length}
    <section>
      <h4>Log</h4>
      <ol class="log">
        {#each run.log.slice(-60) as line, i (i)}
          <li class={line.level}>{#if line.node}<span class="mono">{line.node}</span> {/if}{line.text}</li>
        {/each}
      </ol>
    </section>
  {/if}
</div>

<style>
  .dbg {
    display: flex;
    flex-direction: column;
    gap: 10px;
    font-size: 12px;
  }
  h4 {
    margin: 0 0 4px;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--fg-dim);
  }
  p {
    margin: 2px 0;
  }
  .status {
    font-weight: 600;
  }
  .status.done {
    color: var(--green);
  }
  .status.failed,
  .status.stopped {
    color: var(--red);
  }
  .status.paused,
  .status.waiting {
    color: var(--accent-2);
  }
  .meters {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 6px;
  }
  .meter {
    position: relative;
    display: flex;
    justify-content: space-between;
    padding: 2px 6px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    overflow: hidden;
    font-size: 11px;
  }
  .meter span,
  .meter b {
    position: relative;
    z-index: 1;
    font-weight: normal;
  }
  .meter i {
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    background: var(--cyan-dim);
  }
  .waiting {
    padding: 8px;
    border: 1px solid var(--accent-2);
    border-radius: var(--radius);
    background: var(--amber-dim);
  }
  .q {
    font-weight: 600;
  }
  .pre {
    white-space: pre-wrap;
  }
  .row {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .row input {
    flex: 1;
  }
  .samples,
  .log,
  .bps {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .samples code {
    font-family: var(--mono);
    font-size: 11px;
    word-break: break-all;
  }
  pre {
    margin: 4px 0;
    padding: 6px;
    max-height: 220px;
    overflow: auto;
    background: var(--panel-2);
    border-radius: var(--radius);
    font-family: var(--mono);
    font-size: 11px;
  }
  .stats {
    width: 100%;
    border-collapse: collapse;
  }
  .stats td {
    padding: 2px 4px;
    border-bottom: 1px solid var(--border);
  }
  .stats tr.error td:first-child {
    border-left: 3px solid var(--red);
  }
  .log li {
    font-size: 11px;
    color: var(--fg-dim);
  }
  .log li.warning {
    color: var(--warn-fg);
  }
  .log li.error {
    color: var(--err-fg);
  }
  .link {
    min-height: 0;
    padding: 0;
    border: none;
    background: none;
    color: var(--accent);
  }
  .tiny {
    min-height: 18px;
    padding: 0 4px;
  }
  .mono {
    font-family: var(--mono);
  }
  .small {
    font-size: 11px;
  }
  .faint {
    color: var(--fg-faint);
  }
  .dim {
    color: var(--fg-dim);
  }
</style>
