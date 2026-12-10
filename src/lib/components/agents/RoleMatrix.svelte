<script lang="ts">
  // Roles × agents. Each role lists its agents in fallback order (drag to
  // reorder), with a condition per fallback, a budget, a privacy class and,
  // for review, the second-opinion rule. Presets fill everything at once.
  // Saved per project (`.maker/ai/roles.json`) or as the global default.
  import { onMount } from "svelte";
  import { inTauri } from "../../api";
  import { agentsApi } from "../../agents/api";
  import { agentLabel, PRIVACY_LABEL } from "../../agents/picker";
  import { addCandidate, blockedByPrivacy, dropIndex, effectivePrivacy, getRole, moveCandidate, parseCap, removeCandidate, ROLE_ORDER, sameRoles, setBudget, setCondition, setPrivacy, setSecondOpinion } from "../../agents/roles";
  import type { Condition, PickerEntry, PresetInfo, Privacy, RoleAssignments, RoleKey, RoleSpecView, RolesView } from "../../agents/types";

  let catalog = $state<RoleSpecView[]>([]);
  let presets = $state<PresetInfo[]>([]);
  let picker = $state<PickerEntry[]>([]);
  let view = $state<RolesView | null>(null);
  let draft = $state<RoleAssignments | null>(null);
  let scope = $state<"global" | "project">("project");
  let problem = $state("");
  let saving = $state(false);
  let drag = $state<{ role: RoleKey; from: number } | null>(null);
  let budgetText = $state<Partial<Record<RoleKey, { run: string; day: string }>>>({});

  const dirty = $derived(!!draft && !!view && !sameRoles(draft, view.roles));
  const cloudModels = $derived(new Set(picker.filter((p) => p.class === "cloud" && p.agent.startsWith("model:")).map((p) => p.agent.slice(6))));
  const addable = $derived([
    ...picker.filter((p) => p.usable || p.acts).map((p) => ({ agent: p.agent, label: `${p.label} (${p.group})` })),
    ...["@local", "@local-small", "@private", "@cluster", "@cloud", "@vision", "@embed", "@autocomplete"].map((s) => ({ agent: `model:${s}`, label: agentLabel(`model:${s}`) })),
  ]);

  async function load(): Promise<void> {
    problem = "";
    try {
      const v = await agentsApi.rolesGet(scope);
      if (!v.has_project && scope === "project") {
        scope = "global";
        return load();
      }
      view = v;
      draft = JSON.parse(JSON.stringify(v.roles)) as RoleAssignments;
      budgetText = {};
      for (const k of ROLE_ORDER) {
        const b = getRole(v.roles, k).budget;
        budgetText[k] = { run: b?.max_usd_per_run?.toString() ?? "", day: b?.max_usd_per_day?.toString() ?? "" };
      }
    } catch (e) {
      problem = String(e);
    }
  }

  async function save(): Promise<void> {
    if (!draft) return;
    saving = true;
    try {
      view = await agentsApi.rolesSet(scope, draft);
      draft = JSON.parse(JSON.stringify(view.roles)) as RoleAssignments;
    } catch (e) {
      problem = String(e);
    } finally {
      saving = false;
    }
  }

  async function applyPreset(id: string): Promise<void> {
    if (!id) return;
    try {
      draft = await agentsApi.preset(id);
    } catch (e) {
      problem = String(e);
    }
  }

  async function useGlobal(): Promise<void> {
    if (!confirm("Remove this project's own roles and use the global defaults?")) return;
    view = await agentsApi.rolesClearProject();
    draft = JSON.parse(JSON.stringify(view.roles)) as RoleAssignments;
  }

  function onBudget(role: RoleKey): void {
    const t = budgetText[role];
    if (!draft || !t) return;
    const run = parseCap(t.run);
    const day = parseCap(t.day);
    if (run === null || day === null) return;
    draft = setBudget(draft, role, { ...getRole(draft, role).budget, max_usd_per_run: run, max_usd_per_day: day });
  }

  function onDrop(role: RoleKey, over: number, e: DragEvent): void {
    e.preventDefault();
    if (!draft || !drag || drag.role !== role) return;
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const after = e.clientX > rect.left + rect.width / 2;
    draft = moveCandidate(draft, role, drag.from, dropIndex(drag.from, over, after));
    drag = null;
  }

  function onChipKey(role: RoleKey, i: number, e: KeyboardEvent): void {
    if (!draft) return;
    if (e.altKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
      draft = moveCandidate(draft, role, i, i + (e.key === "ArrowLeft" ? -1 : 1));
      e.preventDefault();
    } else if (e.key === "Delete" || e.key === "Backspace") {
      draft = removeCandidate(draft, role, i);
      e.preventDefault();
    }
  }

  onMount(() => {
    if (!inTauri()) return;
    void Promise.all([agentsApi.catalog(), agentsApi.presets(), agentsApi.picker()])
      .then(([c, p, pk]) => {
        catalog = c;
        presets = p;
        picker = pk;
      })
      .then(load)
      .catch((e) => (problem = String(e)));
  });
</script>

<section class="matrix">
  <header>
    <h3>Roles</h3>
    <div class="seg" role="group" aria-label="Where these roles apply">
      <button class:on={scope === "project"} disabled={!view?.has_project} onclick={() => ((scope = "project"), load())}>This project</button>
      <button class:on={scope === "global"} onclick={() => ((scope = "global"), load())}>Global default</button>
    </div>
    <select aria-label="Preset" onchange={(e) => applyPreset((e.currentTarget as HTMLSelectElement).value)}>
      <option value="">Preset…</option>
      {#each presets as p (p.id)}<option value={p.id} title={p.description}>{p.label}</option>{/each}
    </select>
    <span class="spacer"></span>
    {#if scope === "project" && view?.project_overrides}<button class="ghost" onclick={useGlobal}>Use global</button>{/if}
    <button onclick={save} disabled={!dirty || saving}>{saving ? "Saving…" : "Save"}</button>
  </header>
  {#if !inTauri()}<div class="notice warn">Role settings are available in the desktop app.</div>{/if}
  {#if problem}<div class="notice err" role="alert">{problem}</div>{/if}
  {#each view?.warnings ?? [] as w (w)}<div class="notice warn small">{w}</div>{/each}

  {#if draft}
    <div class="rows">
      {#each catalog as spec (spec.key)}
        {@const a = getRole(draft, spec.key)}
        {@const priv = effectivePrivacy(a, spec)}
        <div class="row">
          <div class="role" title={`${spec.objective}\n\nOutput: ${spec.output}`}>
            <strong>{spec.label}</strong>
            <span class="badge priv-{priv}">{PRIVACY_LABEL[priv]}</span>
            {#if spec.mode === "edit"}<span class="badge">edits</span>{/if}
          </div>
          <div class="chips" role="list">
            {#each a.candidates as c, i (c.agent)}
              {@const blocked = blockedByPrivacy(c.agent, priv, cloudModels) || (!spec.agents_ok && !c.agent.startsWith("model:"))}
              <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
              <div
                class="chip"
                class:blocked
                role="listitem"
                tabindex="0"
                draggable="true"
                title={blocked ? "Routing always skips this one for this role (privacy or capability)" : "Drag to reorder; Alt+←/→ moves; Delete removes"}
                ondragstart={() => (drag = { role: spec.key, from: i })}
                ondragover={(e) => e.preventDefault()}
                ondrop={(e) => onDrop(spec.key, i, e)}
                onkeydown={(e) => onChipKey(spec.key, i, e)}
              >
                <span class="n">{i + 1}</span>
                <span>{agentLabel(c.agent)}</span>
                {#if i > 0}
                  <select class="cond" value={c.when ?? "always"} aria-label="When to use" onchange={(e) => draft && (draft = setCondition(draft, spec.key, i, (e.currentTarget as HTMLSelectElement).value as Condition))}>
                    <option value="always">fallback</option>
                    <option value="on_limit">if quota/rate limit</option>
                    <option value="offline">if offline</option>
                  </select>
                {/if}
                <button class="x" aria-label="Remove" onclick={() => draft && (draft = removeCandidate(draft, spec.key, i))}>✕</button>
              </div>
            {/each}
            <select class="add" aria-label="Add an agent" value="" onchange={(e) => {
              const v = (e.currentTarget as HTMLSelectElement).value;
              if (v && draft) draft = addCandidate(draft, spec.key, v);
              (e.currentTarget as HTMLSelectElement).value = "";
            }}>
              <option value="">+ add</option>
              {#each addable.filter((x) => spec.agents_ok || x.agent.startsWith("model:")) as x (x.agent)}<option value={x.agent}>{x.label}</option>{/each}
            </select>
          </div>
          <div class="opts">
            <select aria-label="Privacy" value={a.privacy ?? "any"} onchange={(e) => draft && (draft = setPrivacy(draft, spec.key, (e.currentTarget as HTMLSelectElement).value as Privacy))}>
              <option value="any">cloud allowed</option>
              <option value="private">private</option>
              <option value="local_only">local only</option>
            </select>
            {#if budgetText[spec.key]}
              <label class="small">$/run <input class="cap" bind:value={budgetText[spec.key]!.run} onchange={() => onBudget(spec.key)} placeholder="—" /></label>
              <label class="small">$/day <input class="cap" bind:value={budgetText[spec.key]!.day} onchange={() => onBudget(spec.key)} placeholder="—" /></label>
            {/if}
            {#if spec.key === "reviewer"}
              <label class="small" title="The reviewer must come from a different vendor than the agent that wrote the change">
                <input type="checkbox" checked={!!a.second_opinion} onchange={(e) => draft && (draft = setSecondOpinion(draft, spec.key, (e.currentTarget as HTMLInputElement).checked))} />
                second opinion
              </label>
            {/if}
          </div>
        </div>
      {/each}
    </div>
  {/if}
</section>

<style>
  .matrix > header {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  h3 {
    margin: 0;
    font-size: 14px;
  }
  .spacer {
    flex: 1;
  }
  .seg button {
    border-radius: 0;
  }
  .seg button.on {
    background: var(--accent);
    color: var(--on-accent);
  }
  .rows {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 8px;
  }
  .row {
    display: grid;
    grid-template-columns: 170px 1fr auto;
    gap: 8px;
    align-items: center;
    padding: 4px 0;
    border-bottom: 1px solid var(--border);
  }
  .role {
    display: flex;
    gap: 4px;
    align-items: center;
    flex-wrap: wrap;
  }
  .chips {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
    align-items: center;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    padding: 1px 4px;
    background: var(--panel);
    cursor: grab;
    font-size: 12px;
  }
  .chip.blocked {
    opacity: 0.5;
    text-decoration: line-through;
  }
  .n {
    font-size: 10px;
    color: var(--fg-faint);
  }
  .cond,
  .add {
    font-size: 11px;
  }
  .x {
    background: none;
    border: 0;
    color: var(--fg-faint);
    padding: 0 2px;
  }
  .opts {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .cap {
    width: 48px;
  }
  .small {
    font-size: 11px;
  }
  .badge {
    font-size: 10px;
    border: 1px solid var(--border);
    border-radius: 3px;
    padding: 0 4px;
  }
  .priv-private {
    color: var(--cyan);
  }
  .priv-local_only {
    color: var(--green);
  }
</style>
