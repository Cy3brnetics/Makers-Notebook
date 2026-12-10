<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { agentsApi } from "../agents/api";
  import { instanceId, instanceRef } from "../agents/providers";
  import type { EnvVar, ProviderInstanceConfig, ProvidersFile, RosterEntry, RolesScope } from "../agents/types";
  import { inTauri } from "../api";
  import { parseAllowText } from "../claude";
  import { claude, refreshClaude, refreshFirewall, saveClaudeSettings } from "../claude.svelte";
  import { app, errorText, toast } from "../state.svelte";
  import AiSettings from "./AiSettings.svelte";

  let { showUsageHubs = true }: { showUsageHubs?: boolean } = $props();

  type EditScope = Exclude<RolesScope, "effective">;

  let scope = $state<EditScope>("global");
  let file = $state<ProvidersFile>({ instances: [] });
  let roster = $state<RosterEntry[]>([]);
  let selectedId = $state("codex");
  let checkedAt = $state<number | null>(null);
  let nowTick = $state(Date.now());
  let detecting = $state(false);
  let saving = $state(false);
  let dirty = $state(false);
  let adding = $state(false);
  let newKind = $state("custom");
  let newName = $state("");
  let error = $state<string | null>(null);
  let revealed = $state<Record<string, boolean>>({});
  let showClaudeHarness = $state(false);

  // Claude harness sub-form (mirrors ClaudeColumn settings so nothing is hidden)
  let claudeAllow = $state("");
  let claudeAsk = $state(true);
  let claudeStrictMcp = $state(true);
  let claudeAutoChecks = $state(false);

  const selected = $derived(file.instances.find((i) => i.id === selectedId) ?? file.instances[0] ?? null);

  function kindOf(k: string): "codex" | "claude_code" | "antigravity" | "custom" {
    if (k === "codex") return "codex";
    if (k === "claude-code" || k === "claude_code") return "claude_code";
    if (k === "antigravity") return "antigravity";
    return "custom";
  }

  function rosterFor(kind: string): RosterEntry | undefined {
    const k = kindOf(kind);
    return k === "custom" ? undefined : roster.find((r) => r.info.kind === k);
  }

  function checkedLabel(ts: number | null, now: number): string {
    if (!ts) return "Not checked";
    const mins = Math.max(0, Math.floor((now - ts) / 60000));
    if (mins < 1) return "Checked just now";
    return `Checked ${mins}m ago`;
  }

  function homeLabel(kind: string): string {
    switch (kindOf(kind)) {
      case "codex":
        return "CODEX_HOME path";
      case "claude_code":
        return "CLAUDE_CONFIG_DIR path";
      case "antigravity":
        return "AGY_HOME path";
      default:
        return "HOME path";
    }
  }

  function defaultHomePlaceholder(kind: string): string {
    switch (kindOf(kind)) {
      case "codex":
        return "~/.codex";
      case "claude_code":
        return "~/.claude";
      case "antigravity":
        return "~/.antigravity";
      default:
        return "~/.config/provider";
    }
  }

  function defaultShadowPlaceholder(kind: string): string {
    switch (kindOf(kind)) {
      case "codex":
        return "~/.codex-mn/personal";
      case "claude_code":
        return "~/.claude-mn/personal";
      case "antigravity":
        return "~/.agy-mn/personal";
      default:
        return "~/.config/provider-shadow";
    }
  }

  function statusSummary(inst: ProviderInstanceConfig): { text: string; tone: "ok" | "warn" | "off" } {
    if (!inst.enabled) return { text: "Disabled", tone: "off" };
    const r = rosterFor(inst.kind);
    const d = r?.detection;
    if (!d) return { text: inst.kind === "custom" ? "Custom binary" : "Enabled", tone: "off" };
    if (!d.installed) return { text: "Not installed", tone: "warn" };
    if (d.logged_in === true) {
      return { text: d.auth_method ? `Authenticated · ${d.auth_method}` : "Authenticated", tone: "ok" };
    }
    if (d.logged_in === false) return { text: "Not logged in", tone: "warn" };
    if (d.problem) return { text: d.problem, tone: "warn" };
    return { text: d.version ? `Installed` : "Available", tone: "ok" };
  }

  async function loadConfig(): Promise<void> {
    if (!inTauri()) {
      file = {
        instances: [
          { id: "codex", kind: "codex", display_name: "Codex", enabled: true, binary_path: "codex", home_path: "~/.codex", shadow_home_path: null, launch_args: "", default_model: null, env_vars: [] },
          { id: "claude-code", kind: "claude-code", display_name: "Claude Code", enabled: true, binary_path: "claude", home_path: "~/.claude", shadow_home_path: null, launch_args: "", default_model: null, env_vars: [] },
          { id: "antigravity", kind: "antigravity", display_name: "Antigravity", enabled: true, binary_path: "agy", home_path: "~/.antigravity", shadow_home_path: null, launch_args: "", default_model: null, env_vars: [] },
        ],
      };
      return;
    }
    error = null;
    try {
      const f = await agentsApi.providersConfigGet(scope);
      file = f;
      if (!f.instances.some((i) => i.id === selectedId) && f.instances[0]) {
        selectedId = f.instances[0].id;
      }
      dirty = false;
    } catch (e) {
      error = errorText(e);
    }
  }

  async function detectAll(): Promise<void> {
    if (!inTauri()) return;
    detecting = true;
    try {
      roster = await agentsApi.detect(null);
      checkedAt = Date.now();
    } catch (e) {
      error = errorText(e);
    } finally {
      detecting = false;
    }
  }

  function syncClaudeForm(): void {
    const s = claude.settings;
    if (!s) return;
    claudeAllow = s.allow.join("\n");
    claudeAsk = s.ask;
    claudeStrictMcp = s.strict_mcp;
    claudeAutoChecks = s.auto_checks;
  }

  async function persist(msg?: string): Promise<void> {
    if (!inTauri()) {
      dirty = false;
      return;
    }
    saving = true;
    error = null;
    try {
      file = await agentsApi.providersConfigSet($state.snapshot(file), scope);
      dirty = false;
      window.dispatchEvent(new CustomEvent("mn:providers-updated"));
      if (msg) toast(msg, "ok", 1600);
    } catch (e) {
      error = errorText(e);
    } finally {
      saving = false;
    }
  }

  async function toggleEnabled(inst: ProviderInstanceConfig): Promise<void> {
    inst.enabled = !inst.enabled;
    await persist(`${inst.display_name} ${inst.enabled ? "enabled" : "disabled"}`);
  }

  async function resetScope(): Promise<void> {
    if (!inTauri()) return;
    if (!confirm(`Reset ${scope === "project" ? "project" : "global"} provider settings to defaults?`)) return;
    saving = true;
    error = null;
    try {
      file = await agentsApi.providersConfigReset(scope);
      dirty = false;
      window.dispatchEvent(new CustomEvent("mn:providers-updated"));
      toast("Provider settings reset", "ok", 1600);
    } catch (e) {
      error = errorText(e);
    } finally {
      saving = false;
    }
  }

  function addInstance(): void {
    const label = newName.trim() || (newKind === "codex" ? "Codex profile" : newKind === "claude-code" ? "Claude profile" : newKind === "antigravity" ? "Antigravity profile" : "Custom CLI");
    const id = instanceId(label, newKind, file.instances.map((i) => i.id));
    const inst: ProviderInstanceConfig = {
      id,
      kind: newKind,
      display_name: label,
      enabled: true,
      binary_path: newKind === "custom" ? "" : newKind === "claude-code" ? "claude" : newKind === "antigravity" ? "agy" : "codex",
      home_path: newKind === "custom" ? null : defaultHomePlaceholder(newKind),
      shadow_home_path: null,
      launch_args: "",
      default_model: null,
      env_vars: [],
      prompt_mode: newKind === "custom" ? "stdin" : undefined,
    };
    file.instances = [...file.instances, inst];
    selectedId = id;
    adding = false;
    newName = "";
    void persist(`Added ${label}`);
  }

  function removeInstance(id: string): void {
    if (["codex", "claude-code", "antigravity"].includes(id)) return;
    file.instances = file.instances.filter((i) => i.id !== id);
    if (selectedId === id) selectedId = file.instances[0]?.id ?? "";
    void persist("Removed provider instance");
  }

  function addEnvVar(inst: ProviderInstanceConfig): void {
    const row: EnvVar = { key: "", value: "" };
    inst.env_vars = [...inst.env_vars, row];
    dirty = true;
  }

  function removeEnvVar(inst: ProviderInstanceConfig, idx: number): void {
    inst.env_vars = inst.env_vars.filter((_, i) => i !== idx);
    dirty = true;
  }

  async function addAgyBridge(): Promise<void> {
    try {
      const msg = await agentsApi.antigravityAddBridge();
      toast(msg || "BLADE MCP bridge added to Antigravity", "ok", 2200);
      await detectAll();
    } catch (e) {
      error = errorText(e);
    }
  }

  async function saveClaudeHarness(): Promise<void> {
    if (!claude.settings) return;
    try {
      await saveClaudeSettings({
        ...claude.settings,
        allow: parseAllowText(claudeAllow),
        ask: claudeAsk,
        strict_mcp: claudeStrictMcp,
        auto_checks: claudeAutoChecks,
      });
      toast("Claude harness settings saved", "ok", 1600);
    } catch (e) {
      error = errorText(e);
    }
  }

  onMount(() => {
    void loadConfig();
    void detectAll();
    if (inTauri() && app.project) {
      void Promise.all([refreshClaude(), refreshFirewall()]).then(syncClaudeForm);
    }
    const timer = setInterval(() => {
      nowTick = Date.now();
    }, 30000);
    return () => clearInterval(timer);
  });

  onDestroy(() => {
    /* interval cleaned up in onMount return */
  });

  $effect(() => {
    void scope;
    void loadConfig();
  });
</script>

<div class="prov-wrap">
  <div class="prov-top">
    <div class="prov-crumb">
      <span class="faint">Settings</span>
      <span class="faint">/</span>
      <span class="bold">Providers</span>
    </div>
    <div class="prov-scope">
      <span class="faint small">Applying settings for</span>
      <select
        class="scope-sel"
        value={scope}
        onchange={(e) => {
          scope = e.currentTarget.value as EditScope;
        }}
        aria-label="Provider settings scope"
      >
        <option value="global">All projects</option>
        <option value="project" disabled={!app.project}>Current project{app.project ? ` (${app.project.loaded.config.name})` : ""}</option>
      </select>
      <span class="faint small">on</span>
      <span class="host-pill mono small">this machine</span>
    </div>
  </div>

  <div class="prov-bar">
    <div class="row">
      <h4 class="bar-title">Providers</h4>
      <button class="ghost icon-btn" onclick={() => (adding = !adding)} title="Add provider instance">+</button>
    </div>
    <div class="row">
      {#if dirty}
        <button class="primary small" onclick={() => void persist("Provider settings saved")} disabled={saving}>
          {saving ? "Saving…" : "Save changes"}
        </button>
      {/if}
      <button class="ghost small" onclick={() => void detectAll()} disabled={detecting}>
        {detecting ? "Checking…" : "Update all"}
      </button>
      <span class="faint small">{checkedLabel(checkedAt, nowTick)}</span>
    </div>
  </div>

  {#if adding}
    <form
      class="add-box"
      onsubmit={(e) => {
        e.preventDefault();
        addInstance();
      }}
    >
      <select bind:value={newKind} aria-label="Provider kind">
        <option value="codex">Codex</option>
        <option value="claude-code">Claude Code</option>
        <option value="antigravity">Antigravity</option>
        <option value="custom">Custom CLI</option>
      </select>
      <input bind:value={newName} placeholder="Display name (e.g. Claude Work, OpenCode)" aria-label="Display name" />
      <button type="submit" class="primary small">Create</button>
      <button type="button" class="ghost small" onclick={() => (adding = false)}>Cancel</button>
    </form>
  {/if}

  {#if error}<div class="notice err">{error}</div>{/if}

  <div class="prov-card">
    <aside class="prov-list" aria-label="Provider instances">
      {#each file.instances as inst (inst.id)}
        {@const st = statusSummary(inst)}
        {@const r = rosterFor(inst.kind)}
        <div
          class="prov-item"
          class:active={selected?.id === inst.id}
          role="button"
          tabindex="0"
          onclick={() => (selectedId = inst.id)}
          onkeydown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              selectedId = inst.id;
            }
          }}
        >
          <span class="p-ico" aria-hidden="true">
            {#if kindOf(inst.kind) === "codex"}
              <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.6">
                <path d="M12 3.5a4.5 4.5 0 0 1 4.1 2.6 4.5 4.5 0 0 1 2.2 6.8 4.5 4.5 0 0 1-2.6 5.6 4.5 4.5 0 0 1-7.4 0 4.5 4.5 0 0 1-2.6-5.6 4.5 4.5 0 0 1 2.2-6.8A4.5 4.5 0 0 1 12 3.5Z" />
                <circle cx="12" cy="12" r="2.2" />
              </svg>
            {:else if kindOf(inst.kind) === "claude_code"}
              <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round">
                <path d="M12 3v18M4.2 7.5l15.6 9M19.8 7.5l-15.6 9" />
              </svg>
            {:else if kindOf(inst.kind) === "antigravity"}
              <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round">
                <path d="M12 3.5 4 20h3.6l1.7-3.8h5.4L16.4 20H20L12 3.5Zm-1.4 9.7L12 9.8l1.4 3.4h-2.8Z" />
              </svg>
            {:else}
              <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.7">
                <rect x="4" y="4" width="16" height="16" rx="3" />
                <path d="m8 9 3 3-3 3M13 15h3" stroke-linecap="round" stroke-linejoin="round" />
              </svg>
            {/if}
          </span>
          <div class="p-meta">
            <div class="p-name-row">
              <span class="p-name">{inst.display_name}</span>
              {#if r?.detection?.version}<span class="faint mono tiny">{r.detection.version}</span>{/if}
            </div>
            <div class="p-sub tone-{st.tone}">{st.text}</div>
          </div>
          <button
            type="button"
            class="switch"
            class:on={inst.enabled}
            role="switch"
            aria-checked={inst.enabled}
            aria-label="Toggle {inst.display_name}"
            onclick={(e) => {
              e.stopPropagation();
              void toggleEnabled(inst);
            }}
          >
            <span class="knob"></span>
          </button>
        </div>
      {/each}
      <button class="ghost add-side" onclick={() => (adding = true)}>+ Add provider</button>
    </aside>

    {#if selected}
      {@const sr = rosterFor(selected.kind)}
      {@const st = statusSummary(selected)}
      <div class="prov-detail">
        <div class="det-head">
          <div class="row">
            <span class="det-title">{selected.display_name}</span>
            {#if sr?.detection?.version}<span class="faint mono small">{sr.detection.version}</span>{/if}
          </div>
          <div class="row">
            {#if !["codex", "claude-code", "antigravity"].includes(selected.id)}
              <button class="ghost small err-t" onclick={() => removeInstance(selected.id)}>Delete</button>
            {/if}
            <button class="ghost icon-btn" onclick={() => void resetScope()} title="Reset provider settings to defaults">↺</button>
          </div>
        </div>

        <div class="det-sec">
          <div class="det-row-col">
            <span class="det-label">Status</span>
            <div class="row wrap small">
              <span class="tone-{st.tone}">{st.text}</span>
              {#if sr?.detection?.problem && sr.detection.problem !== st.text}
                <span class="faint">· {sr.detection.problem}</span>
              {/if}
              <button class="ghost small" onclick={() => void detectAll()} disabled={detecting}>Re-check</button>
              {#if kindOf(selected.kind) === "antigravity"}
                <button class="ghost small" onclick={() => void addAgyBridge()}>Add BLADE MCP bridge</button>
              {/if}
            </div>
          </div>

          <label class="det-row">
            <div class="det-copy">
              <span class="det-label">Display name</span>
              <span class="det-help">Pick it in chat, roles and plans as <code class="mono">{instanceRef(selected)}</code>.</span>
            </div>
            <input
              class="det-input"
              value={selected.display_name}
              oninput={(e) => {
                selected.display_name = e.currentTarget.value;
                dirty = true;
              }}
            />
          </label>
        </div>

        <div class="det-sec">
          <div class="sec-kicker">Runtime</div>

          <label class="det-row">
            <div class="det-copy">
              <span class="det-label">Binary path</span>
              <span class="det-help">Path to the {selected.display_name} binary used by this instance.</span>
            </div>
            <input
              class="det-input mono"
              value={selected.binary_path ?? ""}
              placeholder={kindOf(selected.kind) === "claude_code" ? "claude" : kindOf(selected.kind) === "antigravity" ? "agy" : kindOf(selected.kind) === "custom" ? "/usr/bin/opencode" : "codex"}
              oninput={(e) => {
                selected.binary_path = e.currentTarget.value || null;
                dirty = true;
              }}
            />
          </label>

          {#if kindOf(selected.kind) !== "custom"}
          <label class="det-row">
            <div class="det-copy">
              <span class="det-label">{homeLabel(selected.kind)}</span>
              <span class="det-help">Custom home and config directory.</span>
            </div>
            <input
              class="det-input mono"
              value={selected.home_path ?? ""}
              placeholder={defaultHomePlaceholder(selected.kind)}
              oninput={(e) => {
                selected.home_path = e.currentTarget.value || null;
                dirty = true;
              }}
            />
          </label>

          <label class="det-row">
            <div class="det-copy">
              <span class="det-label">Shadow home path</span>
              <span class="det-help">Account-specific home. Keeps auth separate while sharing state.</span>
            </div>
            <input
              class="det-input mono"
              value={selected.shadow_home_path ?? ""}
              placeholder={defaultShadowPlaceholder(selected.kind)}
              oninput={(e) => {
                selected.shadow_home_path = e.currentTarget.value || null;
                dirty = true;
              }}
            />
          </label>
          {/if}

          <label class="det-row">
            <div class="det-copy">
              <span class="det-label">Default model</span>
              <span class="det-help">Default model passed via --model when none is picked in chat.</span>
            </div>
            <input
              class="det-input mono"
              list="mn-prov-models"
              value={selected.default_model ?? ""}
              placeholder="(CLI default)"
              oninput={(e) => {
                selected.default_model = e.currentTarget.value.trim() || null;
                dirty = true;
              }}
            />
            <datalist id="mn-prov-models">
              {#each sr?.detection?.models?.length ? sr.detection.models : sr?.info.models ?? [] as m (m)}
                <option value={m}></option>
              {/each}
            </datalist>
          </label>

          <label class="det-row">
            <div class="det-copy">
              <span class="det-label">Launch arguments</span>
              {#if kindOf(selected.kind) === "custom"}
                <span class="det-help">Arguments for every run. <code class="mono">{"{prompt}"}</code> is replaced by the task and <code class="mono">{"{model}"}</code> by the model.</span>
              {:else}
                <span class="det-help">Additional CLI arguments passed on session start.</span>
              {/if}
            </div>
            <input
              class="det-input mono"
              value={selected.launch_args}
              placeholder={kindOf(selected.kind) === "custom" ? "run --model {model}" : ""}
              oninput={(e) => {
                selected.launch_args = e.currentTarget.value;
                dirty = true;
              }}
            />
          </label>

          {#if kindOf(selected.kind) === "custom"}
            <label class="det-row">
              <div class="det-copy">
                <span class="det-label">Prompt</span>
                <span class="det-help">How the task reaches the command when the arguments have no <code class="mono">{"{prompt}"}</code>. Its output is read as plain text.</span>
              </div>
              <select
                class="det-input"
                value={selected.prompt_mode || "stdin"}
                onchange={(e) => {
                  selected.prompt_mode = e.currentTarget.value;
                  dirty = true;
                }}
              >
                <option value="stdin">On standard input</option>
                <option value="arg">As the last argument</option>
              </select>
            </label>
          {/if}
        </div>

        <div class="det-sec">
          <div class="sec-kicker">Environment</div>
          <div class="det-row">
            <div class="det-copy">
              <span class="det-label">Variables</span>
              <span class="det-help">API keys, base URLs, and other per-instance CLI settings.</span>
            </div>
            <button class="ghost small" onclick={() => addEnvVar(selected)}>+ Add variable</button>
          </div>
          {#if selected.env_vars.length}
            <div class="env-list">
              {#each selected.env_vars as ev, i (i)}
                <div class="env-row">
                  <input
                    class="mono env-k"
                    placeholder="ENV_KEY"
                    value={ev.key}
                    oninput={(e) => {
                      ev.key = e.currentTarget.value;
                      dirty = true;
                    }}
                  />
                  <input
                    class="mono env-v"
                    type={revealed[`${selected.id}:${i}`] ? "text" : "password"}
                    placeholder="value"
                    value={ev.value}
                    oninput={(e) => {
                      ev.value = e.currentTarget.value;
                      dirty = true;
                    }}
                  />
                  <button
                    type="button"
                    class="ghost small"
                    onclick={() => (revealed[`${selected.id}:${i}`] = !revealed[`${selected.id}:${i}`])}
                    title={revealed[`${selected.id}:${i}`] ? "Hide value" : "Reveal value"}
                  >
                    {revealed[`${selected.id}:${i}`] ? "Hide" : "Show"}
                  </button>
                  <button type="button" class="ghost small" onclick={() => removeEnvVar(selected, i)} aria-label="Remove variable">×</button>
                </div>
              {/each}
            </div>
          {/if}
        </div>

        {#if kindOf(selected.kind) === "claude_code" && app.project && claude.settings}
          <div class="det-sec">
            <div class="row between">
              <div class="sec-kicker">Claude Code harness &amp; permissions</div>
              <button class="ghost small" onclick={() => (showClaudeHarness = !showClaudeHarness)}>
                {showClaudeHarness ? "Hide" : "Configure"}
              </button>
            </div>
            {#if showClaudeHarness}
              <div class="claude-box">
                <label class="row small">
                  <input type="checkbox" bind:checked={claudeAsk} />
                  <span>Ask me in the app before unlisted actions</span>
                </label>
                <label class="row small">
                  <input type="checkbox" bind:checked={claudeStrictMcp} />
                  <span>Connect only this app's MCP tools</span>
                </label>
                <label class="row small">
                  <input type="checkbox" bind:checked={claudeAutoChecks} />
                  <span>Run the project's checks automatically when a run finishes</span>
                </label>
                <label class="stack small">
                  <span class="faint">Allowed commands (one per line)</span>
                  <textarea rows="3" class="mono" bind:value={claudeAllow}></textarea>
                </label>
                <div class="row end">
                  <button class="primary small" onclick={() => void saveClaudeHarness()}>Save Claude harness</button>
                </div>
              </div>
            {/if}
          </div>
        {/if}
      </div>
    {/if}
  </div>

  {#if showUsageHubs}
    <div class="hubs-wrap">
      <h4>Usage providers &amp; Model Hubs</h4>
      <AiSettings />
    </div>
  {/if}
</div>

<style>
  .prov-wrap {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .prov-top {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .prov-crumb {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
  }
  .bold {
    font-weight: 600;
  }
  .prov-scope {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .scope-sel {
    font-size: 12px;
    padding: 2px 6px;
  }
  .host-pill {
    padding: 2px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel-2);
  }
  .prov-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .bar-title {
    margin: 0;
    font-size: 13px;
    font-weight: 600;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .row.wrap {
    flex-wrap: wrap;
  }
  .row.between {
    justify-content: space-between;
  }
  .row.end {
    justify-content: flex-end;
  }
  .icon-btn {
    padding: 2px 7px;
    font-size: 14px;
    line-height: 1.1;
  }
  .add-box {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel-2);
  }
  .add-box input {
    flex: 1;
    min-width: 160px;
  }
  .prov-card {
    display: grid;
    grid-template-columns: minmax(190px, 240px) minmax(0, 1fr);
    border: 1px solid var(--border);
    border-radius: calc(var(--radius) + 4px);
    background: var(--panel);
    overflow: hidden;
  }
  @media (max-width: 640px) {
    .prov-card {
      grid-template-columns: 1fr;
    }
    .prov-list {
      border-right: 0 !important;
      border-bottom: 1px solid var(--border);
    }
  }
  .prov-list {
    display: flex;
    flex-direction: column;
    border-right: 1px solid var(--border);
    background: var(--panel-2);
  }
  .prov-item {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 9px 10px;
    border-bottom: 1px solid var(--border);
    cursor: pointer;
    user-select: none;
  }
  .prov-item:hover {
    background: var(--hover);
  }
  .prov-item.active {
    background: var(--panel);
    box-shadow: inset 2px 0 0 var(--cyan);
  }
  .p-ico {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--fg);
    flex-shrink: 0;
  }
  .p-meta {
    flex: 1;
    min-width: 0;
  }
  .p-name-row {
    display: flex;
    align-items: baseline;
    gap: 6px;
  }
  .p-name {
    font-size: 12px;
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tiny {
    font-size: 10px;
  }
  .p-sub {
    font-size: 11px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tone-ok {
    color: var(--green);
  }
  .tone-warn {
    color: var(--amber);
  }
  .tone-off {
    color: var(--fg-dim);
  }
  .switch {
    position: relative;
    width: 32px;
    height: 18px;
    padding: 0;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    background: var(--bg);
    flex-shrink: 0;
  }
  .switch.on {
    background: var(--accent);
    border-color: var(--accent);
  }
  .switch .knob {
    position: absolute;
    top: 2px;
    left: 2px;
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: var(--fg);
    transition: transform 120ms ease;
  }
  .switch.on .knob {
    transform: translateX(14px);
    background: var(--accent-fg, #fff);
  }
  .add-side {
    margin: 6px 8px;
    text-align: left;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .prov-detail {
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    min-width: 0;
  }
  .det-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding-bottom: 8px;
    border-bottom: 1px solid var(--border);
  }
  .det-title {
    font-size: 14px;
    font-weight: 600;
  }
  .det-sec {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-bottom: 10px;
    border-bottom: 1px solid var(--border);
  }
  .det-sec:last-child {
    border-bottom: 0;
    padding-bottom: 0;
  }
  .sec-kicker {
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--fg-dim);
  }
  .det-row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(150px, 210px);
    gap: 10px;
    align-items: center;
  }
  .det-row-col {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .det-copy {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .det-label {
    font-size: 12px;
    font-weight: 500;
  }
  .det-help {
    font-size: 11px;
    color: var(--fg-dim);
  }
  .det-input {
    width: 100%;
    min-width: 0;
    padding: 4px 8px;
    font-size: 12px;
    border-radius: var(--radius);
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--fg);
  }
  .env-list {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .env-row {
    display: grid;
    grid-template-columns: minmax(100px, 1fr) minmax(120px, 1.4fr) auto auto;
    gap: 6px;
    align-items: center;
  }
  .env-k,
  .env-v {
    min-width: 0;
    font-size: 12px;
    padding: 4px 7px;
  }
  .claude-box {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel-2);
  }
  .stack {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .hubs-wrap {
    margin-top: 4px;
    padding-top: 8px;
    border-top: 1px solid var(--border);
  }
  .hubs-wrap h4 {
    margin: 0 0 8px;
    font-size: 11px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--fg-dim);
  }
</style>
