// Typed wrappers for the agent roster commands (see docs/agents.md,
// "Tauri commands"). The commands are implemented in src-tauri over
// crates/mn-agents; reviews reuse the claude_run_* commands with the run id.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AgentEvent,
  AgentKind,
  AgentRunRecord,
  AttributedMessage,
  BackendInfo,
  FallbackSuggestion,
  LedgerView,
  MentionName,
  PickerEntry,
  PresetInfo,
  ProvidersFile,
  ResolveResult,
  RoleAssignments,
  RoleKey,
  RoleSpecView,
  RolesScope,
  RolesView,
  RosterEntry,
  StartRequest,
  StartedRun,
} from "./types";

export const AGENT_EVENT = "agents://event";
export const AGENT_DONE = "agents://done";

export const agentsApi = {
  /** Static info for every agent CLI (no process started). */
  roster: () => invoke<BackendInfo[]>("agents_roster"),
  /** Zero-cost availability check (`--version`, login status, model list). One kind or all. */
  detect: (kind: AgentKind | null = null) => invoke<RosterEntry[]>("agents_detect", { kind }),
  /** Built-in models + agent CLIs for the chat header picker. */
  picker: () => invoke<PickerEntry[]>("agents_picker"),
  catalog: () => invoke<RoleSpecView[]>("agents_catalog"),
  presets: () => invoke<PresetInfo[]>("agents_presets"),
  preset: (id: string) => invoke<RoleAssignments>("agents_preset", { id }),
  rolesGet: (scope: RolesScope) => invoke<RolesView>("agents_roles_get", { scope }),
  rolesSet: (scope: Exclude<RolesScope, "effective">, roles: RoleAssignments) => invoke<RolesView>("agents_roles_set", { scope, roles }),
  /** Remove the project's roles.json (fall back to the global roles). */
  rolesClearProject: () => invoke<RolesView>("agents_roles_clear_project"),
  /** Which agent would take `role` right now, and why the others would not. */
  resolve: (role: RoleKey, coder: string | null = null) => invoke<ResolveResult>("agents_resolve", { role, coder }),
  mentions: () => invoke<MentionName[]>("agents_mentions"),
  start: (req: StartRequest) => invoke<StartedRun>("agents_start", { req }),
  cancel: (id: string) => invoke<void>("agents_cancel", { id }),
  runs: () => invoke<AgentRunRecord[]>("agents_runs"),
  /** After a failure: the next agent for the role ("Use Claude Code instead?"). */
  fallback: (runId: string) => invoke<FallbackSuggestion | null>("agents_fallback", { runId }),
  /** One-time, user-confirmed: give agy the app's tools (`agy mcp add makers-notebook …`). */
  antigravityAddBridge: () => invoke<string>("agents_antigravity_add_bridge"),
  providersConfigGet: (scope: RolesScope | null = null) => invoke<ProvidersFile>("providers_config_get", { scope }),
  providersConfigSet: (file: ProvidersFile, scope: Exclude<RolesScope, "effective"> | null = null) => invoke<ProvidersFile>("providers_config_set", { file, scope }),
  providersConfigReset: (scope: Exclude<RolesScope, "effective"> | null = null) => invoke<ProvidersFile>("providers_config_reset", { scope }),
  /** What sub-agents (the `delegate` tool) did in a chat thread. */
  delegateLedger: (threadId: string) => invoke<LedgerView>("ai_delegate_ledger", { threadId }),
};

export type AgentsApi = typeof agentsApi;

export function onAgentEvent(cb: (run: string, event: AgentEvent) => void): Promise<UnlistenFn> {
  return listen<{ run: string; event: AgentEvent }>(AGENT_EVENT, (e) => cb(e.payload.run, e.payload.event));
}

export function onAgentDone(cb: (run: AgentRunRecord, message: AttributedMessage) => void): Promise<UnlistenFn> {
  return listen<{ run: AgentRunRecord; message: AttributedMessage }>(AGENT_DONE, (e) => cb(e.payload.run, e.payload.message));
}
