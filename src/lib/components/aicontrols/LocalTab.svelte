<script lang="ts">
  // Local models and sub-agents: grammar mode (experimental), few-shot
  // examples, the default window, the run escalation model, and the
  // delegation policy (local → cloud is off until you turn it on).
  import { onMount } from "svelte";
  import { ai } from "../../ai.svelte";
  import { APPROVAL_LABEL, CTX_CHOICES, LOCAL_DEFAULTS, aiControlsApi, type DelegateApproval, type DelegatePolicy, type LocalSettings } from "../../aicontrols";
  import { errorText, toast } from "../../state.svelte";

  let local = $state<LocalSettings>({ ...LOCAL_DEFAULTS });
  let policy = $state<DelegatePolicy | null>(null);
  let error = $state("");

  onMount(async () => {
    try {
      local = await aiControlsApi.localGet();
      policy = await aiControlsApi.delegateGet();
    } catch (e) {
      error = errorText(e);
    }
  });

  async function saveLocal(patch: Partial<LocalSettings>): Promise<void> {
    try {
      local = await aiControlsApi.localSet({ ...$state.snapshot(local), ...patch });
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function savePolicy(patch: Partial<DelegatePolicy>): Promise<void> {
    if (!policy) return;
    try {
      policy = await aiControlsApi.delegateSet({ ...$state.snapshot(policy), ...patch });
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  const models = $derived(ai.status?.models.filter((m) => m.usable) ?? []);
  const approvals: DelegateApproval[] = ["always", "once_per_thread", "never", "deny"];
</script>

{#if error}<div class="notice err">{error}</div>{/if}

<section class="group">
  <h4>Local models</h4>
  <label class="opt">
    <input type="checkbox" checked={local.structured_tools} onchange={(e) => void saveLocal({ structured_tools: e.currentTarget.checked })} />
    <span><b>Structured tool calls</b> <span class="tag">experimental</span><br /><span class="dim small">Engine models get the tools described in the prompt and a grammar that keeps their calls well-formed, instead of native tool calling. Try it with your model before relying on it.</span></span>
  </label>
  <label class="opt">
    <input type="checkbox" checked={local.fewshot} onchange={(e) => void saveLocal({ fewshot: e.currentTarget.checked })} />
    <span><b>Show past tool calls</b><br /><span class="dim small">Local models see up to two earlier successful tool calls for similar questions.</span></span>
  </label>
  <label class="opt">
    <input type="checkbox" checked={local.smart_context_cloud} onchange={(e) => void saveLocal({ smart_context_cloud: e.currentTarget.checked })} />
    <span><b>Smart context for cloud models too</b><br /><span class="dim small">Off: cloud models get only what you attach. Local-only files never go to the cloud either way.</span></span>
  </label>
  <label class="row">Window for local models of unknown size
    <select value={local.default_ctx} onchange={(e) => void saveLocal({ default_ctx: +e.currentTarget.value })}>
      {#each CTX_CHOICES as c (c)}<option value={c}>{c.toLocaleString()} tokens</option>{/each}
    </select>
  </label>
</section>

<section class="group">
  <h4>Runs</h4>
  <label class="row">When a step is stuck, hand it to
    <input class="mono" list="esc-models" value={local.escalate_to ?? ""} placeholder="no escalation" onchange={(e) => void saveLocal({ escalate_to: e.currentTarget.value.trim() || null })} />
  </label>
  <datalist id="esc-models">{#each models as m (m.id)}<option value={m.id}>{m.class}</option>{/each}</datalist>
  <p class="dim small">Only that one step goes to this model, never the whole run. A cloud model is refused when the run read local-only files or the project keeps data local.</p>
</section>

{#if policy}
  <section class="group">
    <h4>Sub-agents (delegate)</h4>
    <p class="dim small">A model can hand one self-contained task to another model. The sub-agent gets only the task and the files named for it: no memory, no conversation. Its full output is not kept; you see a short folded result and an audit line.</p>
    <label class="opt">
      <input type="checkbox" checked={policy.allow_local_to_cloud} onchange={(e) => void savePolicy({ allow_local_to_cloud: e.currentTarget.checked })} />
      <span><b>Local models may ask cloud models</b><br /><span class="dim small">Off by default. Local-only files are never sent either way.</span></span>
    </label>
    <label class="opt">
      <input type="checkbox" checked={policy.allow_cloud_to_local} onchange={(e) => void savePolicy({ allow_cloud_to_local: e.currentTarget.checked })} />
      <span><b>Cloud models may ask local models</b></span>
    </label>
    <label class="row">Cloud sub-agents
      <select value={policy.cloud_needs_approval} onchange={(e) => void savePolicy({ cloud_needs_approval: e.currentTarget.value as DelegateApproval })}>
        {#each approvals as a (a)}<option value={a}>{APPROVAL_LABEL[a]}</option>{/each}
      </select>
    </label>
    <label class="row">Local results back to a cloud model
      <select value={policy.local_results_to_cloud} onchange={(e) => void savePolicy({ local_results_to_cloud: e.currentTarget.value as DelegateApproval })}>
        {#each approvals as a (a)}<option value={a}>{APPROVAL_LABEL[a]}</option>{/each}
      </select>
    </label>
    <label class="row">Tools for sub-agents
      <select value={typeof policy.child_tools === "string" ? policy.child_tools : "read_only"} onchange={(e) => void savePolicy({ child_tools: e.currentTarget.value as "read_only" | "same_as_parent" })}>
        <option value="read_only">Read-only tools only</option>
        <option value="same_as_parent">Same as the parent</option>
      </select>
    </label>
    <div class="row wrap small">
      <label>Max depth <input type="number" min="1" max="4" value={policy.max_depth} onchange={(e) => void savePolicy({ max_depth: Math.max(1, Math.min(4, +e.currentTarget.value)) })} /></label>
      <label>Per turn <input type="number" min="1" max="16" value={policy.max_children_per_turn} onchange={(e) => void savePolicy({ max_children_per_turn: Math.max(1, +e.currentTarget.value) })} /></label>
      <label>Cloud $ per thread <input type="number" min="0" step="0.1" value={policy.budget.max_cloud_usd_per_thread} onchange={(e) => policy && void savePolicy({ budget: { ...policy.budget, max_cloud_usd_per_thread: Math.max(0, +e.currentTarget.value) } })} /></label>
    </div>
  </section>
{/if}

<style>
  .opt {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 8px;
    align-items: start;
    margin: 6px 0;
  }
  .row {
    display: flex;
    gap: 8px;
    align-items: center;
    margin: 4px 0;
  }
  .row.wrap {
    flex-wrap: wrap;
  }
  .row input[type="number"] {
    width: 80px;
  }
  .tag {
    font-size: 10px;
    padding: 0 4px;
    border: 1px solid var(--accent-2);
    color: var(--warn-fg);
    text-transform: uppercase;
  }
  .small {
    font-size: 11px;
  }
</style>
