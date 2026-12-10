<script lang="ts">
  import { onMount } from "svelte";
  import {
    aiControlsApi,
    groupTools,
    MAX_RESULT_BYTES,
    MIN_RESULT_BYTES,
    MODE_HELP,
    MODE_LABEL,
    modeView,
    parseGlobs,
    SAFETY_LABEL,
    sourceLabel,
    type AuditRecord,
    type ToolControls,
    type ToolMode,
    type ToolRow,
  } from "../../aicontrols";
  import { errorText, toast } from "../../state.svelte";

  // Which tools the AI may use, and how: a mode per tool or per group, a
  // read-only master switch, limits, write-deny globs and the audit log.
  // Modes are clamped by the backend (hardware tools always ask); the reason
  // comes back and is shown next to the row.
  let rows = $state.raw<ToolRow[]>([]);
  let controls = $state<ToolControls | null>(null);
  let audit = $state.raw<AuditRecord[]>([]);
  let filter = $state("");
  let error = $state("");
  let reasons = $state<Record<string, string>>({});
  let globText = $state("");
  let showAudit = $state(false);
  let open = $state<Record<string, boolean>>({});

  const groups = $derived(groupTools(rows, filter));

  async function load(): Promise<void> {
    try {
      [rows, controls] = await Promise.all([aiControlsApi.toolsList(), aiControlsApi.controlsGet()]);
      globText = controls.write_globs_deny.join("\n");
      error = "";
    } catch (e) {
      error = errorText(e);
    }
  }

  async function loadAudit(): Promise<void> {
    try {
      audit = [...(await aiControlsApi.audit(200))].reverse();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(() => void load());

  async function setMode(target: "tool" | "group", name: string, value: string): Promise<void> {
    const mode = value === "" ? null : (value as ToolMode);
    try {
      const r = await aiControlsApi.setMode(target, name, mode);
      reasons = { ...reasons, [`${target}:${name}`]: r.reason ?? "" };
      rows = await aiControlsApi.toolsList();
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
  }

  async function patch(p: Parameters<typeof aiControlsApi.controlsSet>[0]): Promise<void> {
    try {
      controls = await aiControlsApi.controlsSet(p);
      globText = controls.write_globs_deny.join("\n");
      rows = await aiControlsApi.toolsList();
    } catch (e) {
      toast(errorText(e), "error", 6000);
      await load();
    }
  }

  const fmtTime = (ms: number) => new Date(ms).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit" });
</script>

{#if error}<div class="notice err">{error}</div>{/if}

{#if controls}
  <section class="group">
    <h4>Session limits</h4>
    <label class="switch">
      <input type="checkbox" checked={controls.read_only_session} onchange={(e) => void patch({ read_only_session: e.currentTarget.checked })} />
      <span>
        <strong>Read-only session</strong>
        <span class="dim small">The AI can look but not change anything: every tool that writes files, flashes or drives hardware is hidden and refused.</span>
      </span>
    </label>
    <div class="field">
      <span>Tool calls per minute</span>
      <input type="number" min="0" max="10000" value={controls.max_calls_per_minute} onchange={(e) => void patch({ max_calls_per_minute: Math.max(0, Math.round(+e.currentTarget.value || 0)) })} aria-describedby="rate-h" />
    </div>
    <p class="hint" id="rate-h">0 = no limit.</p>
    <div class="field">
      <span>Max tool result size (bytes)</span>
      <input
        type="number"
        min={MIN_RESULT_BYTES}
        max={MAX_RESULT_BYTES}
        step="1024"
        value={controls.max_result_bytes}
        onchange={(e) => void patch({ max_result_bytes: Math.min(MAX_RESULT_BYTES, Math.max(MIN_RESULT_BYTES, Math.round(+e.currentTarget.value || MIN_RESULT_BYTES))) })}
        aria-describedby="size-h"
      />
    </div>
    <p class="hint" id="size-h">Larger results are cut, keeping the start and the end. {MIN_RESULT_BYTES.toLocaleString()}–{MAX_RESULT_BYTES.toLocaleString()}.</p>
    <label class="globs">
      <span>Files the AI may never write <span class="faint">(globs, one per line, e.g. <code>secrets/**</code>, <code>*.env</code>)</span></span>
      <textarea rows="3" class="mono" bind:value={globText}></textarea>
    </label>
    <div class="row end">
      <button onclick={() => void patch({ write_globs_deny: parseGlobs(globText) })} disabled={parseGlobs(globText).join("\n") === controls.write_globs_deny.join("\n")}>Save globs</button>
    </div>
  </section>
{/if}

<section class="group">
  <div class="head">
    <h4>Tools</h4>
    <input type="search" placeholder="Filter tools…" bind:value={filter} aria-label="Filter tools" />
    <span class="spacer"></span>
    <span class="faint small">{rows.length} tools</span>
  </div>
  <p class="dim small">
    {#each Object.entries(MODE_LABEL) as [m, l] (m)}<span class="legend"><strong>{l}</strong>: {MODE_HELP[m as ToolMode]}</span>{/each}
  </p>
  {#each groups as g (g.group)}
    {@const gr = reasons[`group:${g.group}`]}
    <div class="tgroup">
      <div class="ghead">
        <button class="ghost tw" onclick={() => (open = { ...open, [g.group]: !(open[g.group] ?? !!filter) })} aria-expanded={open[g.group] ?? !!filter}>
          {(open[g.group] ?? !!filter) ? "▾" : "▸"} <strong>{g.group}</strong> <span class="faint">({g.tools.length})</span>
        </button>
        {#if g.exceptions}<span class="faint small">{g.exceptions} tool{g.exceptions > 1 ? "s" : ""} differ</span>{/if}
        <span class="spacer"></span>
        <label class="small dim" for="grp-{g.group}">Group</label>
        <select id="grp-{g.group}" value={g.override ?? ""} onchange={(e) => void setMode("group", g.group, e.currentTarget.value)}>
          <option value="">Each tool's default</option>
          {#each g.options as m (m)}<option value={m}>{MODE_LABEL[m]}</option>{/each}
        </select>
      </div>
      {#if gr}<p class="reason small">{gr}</p>{/if}
      {#if open[g.group] ?? !!filter}
        <table>
          <thead><tr><th>Tool</th><th>Safety</th><th>Mode</th></tr></thead>
          <tbody>
            {#each g.tools as t (t.name)}
              {@const v = modeView(t)}
              {@const r = reasons[`tool:${t.name}`]}
              <tr>
                <td>
                  <div class="mono tname">{t.name}</div>
                  <div class="faint small desc" title={t.description}>{t.description}</div>
                  {#if sourceLabel(t.source) !== "built-in"}<div class="faint small">{sourceLabel(t.source)}</div>{/if}
                </td>
                <td><span class="safety s-{t.safety}">{SAFETY_LABEL[t.safety] ?? t.safety}</span></td>
                <td>
                  <select value={v.selected} onchange={(e) => void setMode("tool", t.name, e.currentTarget.value)} aria-label="Mode for {t.name}">
                    <option value="">{v.inheritLabel}</option>
                    {#each v.options as m (m)}<option value={m}>{MODE_LABEL[m]}</option>{/each}
                  </select>
                  <div class="small eff" class:off={v.effective === "off"}>now: {MODE_LABEL[v.effective]}{v.from === "group" ? " (group)" : ""}</div>
                  {#if r}<div class="reason small">{r}</div>{:else if v.limited}<div class="reason small">{v.limited}</div>{/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </div>
  {:else}
    <p class="faint small">{rows.length ? "No tool matches." : "No tools."}</p>
  {/each}
</section>

<section class="group">
  <div class="head">
    <h4>Audit log</h4>
    <span class="spacer"></span>
    <button class="ghost" onclick={() => ((showAudit = !showAudit), showAudit && void loadAudit())} aria-expanded={showAudit}>{showAudit ? "Hide" : "Show"}</button>
    {#if showAudit}<button class="ghost" onclick={() => void loadAudit()}>Refresh</button>{/if}
  </div>
  {#if showAudit}
    <table class="audit">
      <thead><tr><th>Time</th><th>Tool</th><th>From</th><th>Decision</th><th>Status</th></tr></thead>
      <tbody>
        {#each audit as a, i (a.ts_ms + a.tool + i)}
          <tr>
            <td class="small mono">{fmtTime(a.ts_ms)}</td>
            <td class="mono" title={a.args}>{a.tool}{#if a.device} <span class="faint">on {a.device}</span>{/if}</td>
            <td class="small">{a.origin}</td>
            <td class="small" class:bad={/denied|refused|invalid|unknown/.test(a.decision)}>{a.decision.replace(/_/g, " ")}</td>
            <td class="small" title={a.detail ?? ""} class:bad={a.status === "error"}>{a.status.replace(/_/g, " ")}</td>
          </tr>
        {:else}
          <tr><td colspan="5" class="faint small">No tool calls recorded.</td></tr>
        {/each}
      </tbody>
    </table>
  {/if}
</section>

<style>
  .group {
    margin-bottom: 14px;
  }
  h4 {
    margin: 0 0 6px;
    font-size: 13px;
  }
  .head,
  .ghead {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .head h4 {
    margin: 0;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .switch {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    margin-bottom: 10px;
  }
  .switch > span {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .globs {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  textarea {
    font-size: 12px;
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px 6px;
  }
  .row {
    display: flex;
    gap: 6px;
    margin-top: 4px;
  }
  .row.end {
    justify-content: flex-end;
  }
  .legend {
    margin-right: 10px;
    display: inline-block;
  }
  .tgroup {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 6px 8px;
    margin-bottom: 6px;
    background: var(--panel);
  }
  .tw {
    padding: 0 4px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    margin-top: 6px;
    font-size: 12px;
  }
  th {
    text-align: left;
    font-weight: 600;
    color: var(--fg-dim);
    font-size: 11px;
    border-bottom: 1px solid var(--border);
    padding: 3px 4px;
  }
  td {
    vertical-align: top;
    padding: 4px;
    border-bottom: 1px solid var(--border);
  }
  .tname {
    color: var(--fg);
  }
  .desc {
    max-width: 380px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .safety {
    font-size: 10px;
    font-weight: 600;
    padding: 1px 6px;
    border-radius: 8px;
    white-space: nowrap;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
  }
  .s-read_only {
    color: var(--ok-fg, var(--green));
    border-color: color-mix(in srgb, var(--green) 50%, transparent);
  }
  .s-state_changing {
    color: var(--warn-fg);
    background: var(--amber-dim);
    border-color: color-mix(in srgb, var(--accent-2) 45%, transparent);
  }
  .s-actuating {
    color: var(--err-fg, var(--red));
    background: color-mix(in srgb, var(--red) 12%, transparent);
    border-color: color-mix(in srgb, var(--red) 45%, transparent);
  }
  .eff {
    color: var(--fg-dim);
    margin-top: 2px;
  }
  .eff.off {
    color: var(--fg-faint);
  }
  .reason {
    color: var(--warn-fg);
    margin: 2px 0 0;
  }
  .audit td {
    white-space: nowrap;
  }
  code {
    font-family: var(--mono);
    font-size: 11px;
  }
</style>
