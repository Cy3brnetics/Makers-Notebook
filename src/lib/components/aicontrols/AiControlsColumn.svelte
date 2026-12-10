<script lang="ts">
  import { app, closeColumn, openSingleton, type AiControlsTab } from "../../state.svelte";
  import ToolsTab from "./ToolsTab.svelte";
  import GuardTab from "./GuardTab.svelte";
  import ContextTab from "./ContextTab.svelte";
  import LocalTab from "./LocalTab.svelte";
  import AgentRoster from "../agents/AgentRoster.svelte";
  import RoleMatrix from "../agents/RoleMatrix.svelte";
  import ProvidersPanel from "../ProvidersPanel.svelte";
  import ProvenanceTab from "./ProvenanceTab.svelte";
  import ContainerRuntime from "../containers/ContainerRuntime.svelte";
  import EvalTab from "./EvalTab.svelte";
  import McpPanel from "./McpPanel.svelte";
  import VaultPanel from "./VaultPanel.svelte";

  // AI controls and transparency, beside the chat: which tools the AI may use
  // and how, the guard that cleans what goes in and out, and what context a
  // message would carry. Provider keys, budget and privacy stay in Settings.
  let { column, index }: { column: { id: number; kind: "aicontrols"; tab?: AiControlsTab }; index: number } = $props();

  const TABS: { id: AiControlsTab | "eval" | "mcp" | "vault"; label: string }[] = [
    { id: "tools", label: "Tools" },
    { id: "guard", label: "Guard" },
    { id: "context", label: "Context" },
    { id: "models", label: "Models & runs" },
    { id: "agents", label: "Agents" },
    { id: "providers", label: "Providers" },
    { id: "provenance", label: "Provenance" },
    { id: "eval", label: "Eval" },
    { id: "mcp", label: "MCP" },
    { id: "vault", label: "Vault" },
  ];
  // svelte-ignore state_referenced_locally
  let tab = $state<AiControlsTab | "eval" | "mcp" | "vault">(column.tab ?? "tools");

  function onTabKey(e: KeyboardEvent): void {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    const i = TABS.findIndex((t) => t.id === tab);
    tab = TABS[(i + (e.key === "ArrowRight" ? 1 : TABS.length - 1)) % TABS.length].id;
    (e.currentTarget as HTMLElement).querySelector<HTMLElement>(`[data-tab="${tab}"]`)?.focus();
  }
</script>

<section class="col" style:--col-w="760px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">BLADE · AI controls</span>
    <div class="tabs" role="tablist" aria-label="AI controls" tabindex="-1" onkeydown={onTabKey}>
      {#each TABS as t (t.id)}
        <button class="ghost" role="tab" data-tab={t.id} aria-selected={tab === t.id} tabindex={tab === t.id ? 0 : -1} class:on={tab === t.id} onclick={() => (tab = t.id)}>{t.label}</button>
      {/each}
    </div>
    <span class="spacer"></span>
    <button class="ghost" onclick={() => openSingleton("chat")} title="Open the AI chat">Chat</button>
    <button class="ghost" onclick={() => openSingleton("settings")} title="Providers, keys, budget and privacy are in Settings > AI">Setup</button>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body" role="tabpanel" aria-label={TABS.find((t) => t.id === tab)?.label}>
    {#if !app.project}
      <p class="faint">Open a project first: tool controls are kept per project.</p>
    {:else if tab === "tools"}
      <ToolsTab />
    {:else if tab === "guard"}
      <GuardTab />
    {:else if tab === "models"}
      <LocalTab />
      {#if !import.meta.env.MN_WEB}<h4>Container sandbox</h4><ContainerRuntime />{/if}
    {:else if tab === "provenance"}
      <ProvenanceTab />
    {:else if tab === "eval"}
      <EvalTab />
    {:else if tab === "mcp"}
      <McpPanel />
    {:else if tab === "vault"}
      <VaultPanel />
    {:else if tab === "agents"}
      <AgentRoster />
      <RoleMatrix />
    {:else if tab === "providers"}
      <ProvidersPanel />
    {:else}
      <ContextTab />
    {/if}
  </div>
</section>

<style>
  .tabs {
    display: inline-flex;
    gap: 2px;
  }
  .tabs .on {
    background: var(--cyan-dim);
    color: var(--accent-fg);
  }
  .spacer {
    flex: 1;
  }
</style>
