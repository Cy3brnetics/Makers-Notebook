// Typed wrappers for the AI commands (src-tauri/src/ai.rs).
import { Channel, invoke } from "@tauri-apps/api/core";
import type { ProjectView } from "./api";
import type { Focus } from "./aicontrols";
import { tauriArgs } from "./tauriargs";

export type ItemKind = "file" | "selection" | "diff" | "serial_log" | "note" | "text";
export interface ItemRequest {
  kind: ItemKind;
  path?: string | null;
  content?: string | null;
  cursor_line?: number | null;
  radius?: "line" | "block" | "file" | "open_files" | null;
  open_files?: string[];
}

export interface PayloadItem {
  id: string;
  kind: ItemKind;
  source: string | null;
  content: string;
  tokens_estimate: number;
  blocked: { kind: string; message: string } | null;
  findings: { kind: string; line: number; column: number; placeholder: string }[];
  local_only: boolean;
  start_line: number | null;
  end_line: number | null;
}
export interface Payload {
  items: PayloadItem[];
  destination: "local" | "cloud";
  total_tokens: number;
  cloud_eligible: boolean;
  cloud_error: { kind: string; items?: string[] } | null;
}
export interface AiPreview {
  payload: Payload;
  rendered: string | null;
  render_error: string | null;
  dest_class: "local" | "cloud";
  cloud_block: string | null;
  thread_tokens: number;
}

export interface BudgetLimits {
  daily_tokens?: number | null;
  monthly_tokens?: number | null;
  daily_usd?: number | null;
  monthly_usd?: number | null;
}
export interface Totals { tokens: number; usd: number }
export interface BudgetStatus { day: Totals; month: Totals; limits: BudgetLimits; wrap_up: boolean }
export interface FallbackStep { credential: string; model: string }
export interface ModelView { id: string; provider: string; tier: string; class: "local" | "cloud"; usable: boolean; autocomplete: boolean }
export interface AiStatus {
  configured: boolean;
  message: string | null;
  providers: { id: string; kind: string; base_url: string; class: "local" | "cloud" }[];
  credentials: {
    id: string;
    provider: string;
    secret: "vault" | "env" | null;
    priority: number;
    limits: BudgetLimits;
    cooling_down_until_ms: number | null;
    last_failure: string | null;
  }[];
  fallback: FallbackStep[];
  budget: BudgetStatus | null;
  limits: BudgetLimits;
  models: ModelView[];
  aliases: string[];
  vault: { configured: boolean; unlocked: boolean };
  privacy: {
    cloud_allowed: boolean;
    local_only: string[];
    whitelist: string[];
    blacklist: string[];
    context_radius: string;
    default_model: string | null;
    ai_metadata: boolean;
  };
}
export interface Preset { id: string; label: string; kind: string; base_url: string | null; needs_key: boolean; custom_url: boolean }

export interface Attribution {
  provider: string;
  credential: string;
  model: string;
  class: "local" | "cloud";
  ttft_ms: number | null;
  tokens_per_sec: number | null;
  input_tokens: number;
  output_tokens: number;
  total_ms: number;
}
export interface ContextLabel { id: string; kind: string; source: string | null; tokens: number; redactions: number }
export interface StoredMessage {
  id: string;
  role: "user" | "assistant";
  text: string;
  ts_ms: number;
  attribution: Attribution | null;
  context: ContextLabel[];
  notices: string[];
  local_items: string[];
  cancelled: boolean;
  error: string | null;
}
export interface Thread { id: string; title: string; model_ref: string; created_ms: number; updated_ms: number; messages: StoredMessage[] }
export interface ThreadSummary { id: string; title: string; model_ref: string; updated_ms: number; messages: number; persisted: boolean }
export interface ThreadList { threads: ThreadSummary[]; vault_configured: boolean; vault_unlocked: boolean }

export type ChatEvent =
  | { type: "accepted"; message_id: string; dest_class: "local" | "cloud"; context: ContextLabel[]; notices: string[] }
  | { type: "started"; provider: string; credential: string; model: string; class: "local" | "cloud" }
  | { type: "text"; delta: string }
  | { type: "tool"; name: string; status: string; detail: string }
  | { type: "failover"; from: string; to: string; reason: string }
  | { type: "done"; attribution: Attribution }
  | { type: "cancelled" }
  | { type: "error"; message: string }
  /** The guard cleaned the reply (`text`: what the thread stores) and/or has notices ("Guard warning (rule, source): detail"). */
  | { type: "guard"; text: string | null; notices: string[] }
  /** This turn is an agent run (its stream also arrives as `agents://event`). */
  | { type: "agent"; run_id: string; agent: string; note: string | null; warnings: string[] };

export interface Completion { text: string; attribution: Attribution }
export interface CommitSuggestion { message: string; omitted: string[]; redactions: number; attribution: Attribution }
export interface HardAnswer { rule: string; text: string }
export interface FileMeta { summary: string; tags: string[]; model: string; class: "local" | "cloud"; ts_ms: number; source_hash: string; stale: boolean }
export interface SandboxEntry { path: string; staged_ms: number; new_file: boolean; base_changed: boolean; bytes: number }

export const aiApi = {
  cocreationGet: () => invoke<boolean>("ai_cocreation_get"),
  cocreationSet: (enabled: boolean) => invoke<boolean>("ai_cocreation_set", { enabled }),
  complete: (path: string, prefix: string, suffix: string, modelRef: string, deep: boolean) =>
    invoke<Completion | null>("ai_complete", { path, prefix, suffix, modelRef, deep }),
  completeCancel: () => invoke<boolean>("ai_complete_cancel"),
  commitMessage: (diffs: ItemRequest[], modelRef: string) => invoke<CommitSuggestion>("ai_commit_message", { diffs, modelRef }),
  hardLogic: (text: string) => invoke<HardAnswer | null>("ai_hard_logic", { text }),
  metaGet: (path: string) => invoke<FileMeta | null>("ai_meta_get", { path }),
  summarize: (path: string, modelRef: string) => invoke<FileMeta>("ai_summarize", { path, modelRef }),
  sandboxList: () => invoke<SandboxEntry[]>("ai_sandbox_list"),
  /** `threadId`: the chat the proposal came from (checked against it when applied). */
  sandboxStage: (path: string, text: string, threadId?: string | null) => invoke<SandboxEntry>("ai_sandbox_stage", { path, text, threadId, thread_id: threadId }),
  sandboxRead: (path: string) => invoke<string>("ai_sandbox_read", { path }),
  sandboxDrop: (path: string) => invoke<boolean>("ai_sandbox_drop", { path }),
  sandboxDiscard: () => invoke<number>("ai_sandbox_discard"),
  status: () => invoke<AiStatus>("ai_status"),
  presets: () => invoke<Preset[]>("ai_presets"),
  providerAdd: (preset: string, id: string | null, baseUrl: string | null) => invoke<void>("ai_provider_add", { preset, id, baseUrl }),
  providerRemove: (id: string) => invoke<void>("ai_provider_remove", { id }),
  credentialAdd: (provider: string, id: string, apiKey: string | null, priority?: number) =>
    invoke<void>("ai_credential_add", { provider, id, apiKey, priority }),
  credentialSetKey: (id: string, apiKey: string) => invoke<void>("ai_credential_set_key", { id, apiKey }),
  credentialRemove: (id: string) => invoke<boolean>("ai_credential_remove", { id }),
  credentialUpdate: (id: string, priority: number | null, limits: BudgetLimits | null) =>
    invoke<void>("ai_credential_update", { id, priority, limits }),
  credentialTest: (id: string) => invoke<string[]>("ai_credential_test", { id }),
  modelsRefresh: (includeCloud: boolean) => invoke<[string, { Ok: number } | { Err: string }][]>("ai_models_refresh", { includeCloud }),
  fallbackSet: (steps: FallbackStep[]) => invoke<void>("ai_fallback_set", { steps }),
  budgetSet: (limits: BudgetLimits) => invoke<void>("ai_budget_set", { limits }),
  privacySet: (p: AiStatus["privacy"]) =>
    invoke<ProjectView>("ai_privacy_set", {
      cloudAllowed: p.cloud_allowed,
      localOnly: p.local_only,
      whitelist: p.whitelist,
      blacklist: p.blacklist,
      contextRadius: p.context_radius,
      defaultModel: p.default_model,
      aiMetadata: p.ai_metadata,
    }),
  preview: (items: ItemRequest[], blocked: string[], modelRef: string | null, threadId: string | null) =>
    invoke<AiPreview>("ai_preview", { items, blocked, modelRef, threadId }),
  send: (
    threadId: string,
    modelRef: string,
    messages: { role: "user"; text: string }[],
    contextItems: ItemRequest[],
    blocked: string[],
    onEvent: (e: ChatEvent) => void,
    /** The editor the user is in and the other open files (optional; for smart context). */
    extra: { focus?: Focus | null; open_files?: string[]; mode?: "edit" | "read_only"; unrestricted?: boolean } = {},
  ) => {
    const ch = new Channel<ChatEvent>();
    ch.onmessage = onEvent;
    return invoke<void>("ai_chat_send", {
      threadId,
      modelRef,
      messages,
      contextItems,
      blocked,
      onEvent: ch,
      ...tauriArgs({
        focus: extra.focus ?? undefined,
        open_files: extra.open_files?.length ? extra.open_files : undefined,
        mode: extra.mode,
        unrestricted: extra.unrestricted || undefined,
      }),
    });
  },
  cancel: (threadId: string) => invoke<boolean>("ai_chat_cancel", { threadId }),
  threads: () => invoke<ThreadList>("ai_threads_list"),
  thread: (id: string) => invoke<Thread | null>("ai_thread_get", { id }),
  threadDelete: (id: string) => invoke<void>("ai_thread_delete", { id }),
  /** `source`: where the text came from, for provenance (signed as that model only if its lines were added). */
  applyWrite: (path: string, text: string, source?: { kind: "staged" } | { kind: "chat"; thread_id: string } | null) => invoke<void>("ai_apply_write", { path, text, source }),
  serialTail: (lines: number) => invoke<string>("ai_serial_tail", { lines }),
};
