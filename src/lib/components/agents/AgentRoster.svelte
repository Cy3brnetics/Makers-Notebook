<script lang="ts">
  // One card per agent CLI: installed / version / login / quota, what it can
  // do, and a Test button that only runs the zero-cost detect() (version,
  // login status, model list), never a prompt.
  import { onMount } from "svelte";
  import { inTauri } from "../../api";
  import { agentsApi } from "../../agents/api";
  import { CARD_STATE_LABEL, cardState, COST_LABEL, quotaReset } from "../../agents/picker";
  import type { AgentKind, BackendInfo, Detection } from "../../agents/types";

  let infos = $state<BackendInfo[]>([]);
  let detections = $state<Partial<Record<AgentKind, Detection>>>({});
  let busy = $state<Partial<Record<AgentKind, boolean>>>({});
  let problem = $state("");
  let bridgeNote = $state("");

  const MCP_LABEL = { native: "app tools", per_run: "app tools per run", global_config: "app tools after one-time setup", none: "no app tools" } as const;

  async function test(kind: AgentKind | null): Promise<void> {
    const kinds = kind ? [kind] : infos.map((i) => i.kind);
    for (const k of kinds) busy[k] = true;
    problem = "";
    try {
      for (const e of await agentsApi.detect(kind)) {
        if (e.detection) detections[e.info.kind] = e.detection;
        const i = infos.findIndex((x) => x.kind === e.info.kind);
        if (i >= 0) infos[i] = e.info;
      }
    } catch (e) {
      problem = String(e);
    } finally {
      for (const k of kinds) busy[k] = false;
    }
  }

  async function addBridge(): Promise<void> {
    const ok = confirm("Add the app's tool bridge to Antigravity's own MCP settings (`agy mcp add makers-notebook …`)? Antigravity will then reach the app's tools through the same gateway and approvals as other agents. You can remove it later with `agy mcp remove makers-notebook`.");
    if (!ok) return;
    try {
      bridgeNote = await agentsApi.antigravityAddBridge();
    } catch (e) {
      bridgeNote = String(e);
    }
  }

  onMount(() => {
    if (!inTauri()) return;
    void agentsApi
      .roster()
      .then((r) => (infos = r))
      .then(() => test(null))
      .catch((e) => (problem = String(e)));
  });
</script>

<section class="roster">
  <header>
    <h3>Agents</h3>
    <span class="spacer"></span>
    <button class="ghost" onclick={() => test(null)} disabled={!infos.length}>Check all</button>
  </header>
  {#if !inTauri()}<div class="notice warn">Agent CLIs run on this computer and are only available in the desktop app.</div>{/if}
  {#if problem}<div class="notice err" role="alert">{problem}</div>{/if}
  <div class="cards">
    {#each infos as info (info.kind)}
      {@const d = detections[info.kind] ?? null}
      {@const st = cardState(d)}
      <article class="card st-{st}">
        <header>
          <strong>{info.label}</strong>
          <span class="mono faint small">{info.program}{d?.version ? ` ${d.version}` : ""}</span>
          <span class="spacer"></span>
          <span class="state">{CARD_STATE_LABEL[st]}</span>
        </header>
        {#if d?.problem}<div class="small problem">{d.problem}</div>{/if}
        {#if quotaReset(d)}<div class="small">{quotaReset(d)}</div>{/if}
        <dl class="small">
          <dt>Login</dt>
          <dd>{d?.logged_in === true ? (d.auth_method ?? "yes") : d?.logged_in === false ? "no" : "unknown"}</dd>
          <dt>Cost</dt>
          <dd>{COST_LABEL[info.caps.cost]}</dd>
          <dt>Can</dt>
          <dd>{[info.caps.can_edit_files && "edit files", info.caps.can_run_shell && "run commands", info.caps.vision && "see images"].filter(Boolean).join(", ")}</dd>
          <dt>Tools</dt>
          <dd>{MCP_LABEL[info.caps.mcp]}</dd>
          <dt>Approvals</dt>
          <dd>{info.caps.routes_approvals ? "asks you in the app" : info.caps.approval_modes.join(", ")}</dd>
          <dt>Sandbox</dt>
          <dd>{info.caps.sandboxes.join(", ") || "none"}</dd>
          {#if info.caps.context_tokens}<dt>Context</dt><dd>{Math.round(info.caps.context_tokens / 1000)}k tokens</dd>{/if}
          {#if info.models.length}<dt>Models</dt><dd class="mono">{info.models.slice(0, 6).join(", ")}{info.models.length > 6 ? ` +${info.models.length - 6}` : ""}</dd>{/if}
        </dl>
        {#each info.notes as n (n)}<p class="faint small">{n}</p>{/each}
        <footer>
          <button class="ghost" onclick={() => test(info.kind)} disabled={busy[info.kind]} title="Checks version, login and models. Sends no prompt.">{busy[info.kind] ? "Checking…" : "Test"}</button>
          {#if info.caps.mcp === "global_config" && st === "ready"}
            <button class="ghost" onclick={addBridge}>Give it the app's tools…</button>
          {/if}
        </footer>
        {#if info.caps.mcp === "global_config" && bridgeNote}<div class="small faint">{bridgeNote}</div>{/if}
      </article>
    {/each}
  </div>
</section>

<style>
  .roster header,
  .card header,
  .card footer {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  h3 {
    margin: 0;
    font-size: 14px;
  }
  .spacer {
    flex: 1;
  }
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
    gap: 8px;
    margin-top: 8px;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 8px;
    background: var(--panel);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .state {
    font-size: 11px;
    padding: 0 6px;
    border-radius: 3px;
    border: 1px solid var(--border);
  }
  .st-ready .state {
    color: var(--ok-fg);
  }
  .st-missing .state,
  .st-broken .state,
  .st-logged_out .state,
  .st-quota .state {
    color: var(--err-fg);
  }
  .small {
    font-size: 11px;
  }
  .problem {
    color: var(--err-fg);
  }
  dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 2px 8px;
    margin: 0;
  }
  dt {
    color: var(--fg-faint);
  }
  dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  p {
    margin: 0;
  }
</style>
