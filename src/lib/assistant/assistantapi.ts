// Typed wrappers for the assistant commands (crates/mn-assistant, wired in
// src-tauri/src/assistant.rs). Serde shapes of the crate types.
import { invoke } from "@tauri-apps/api/core";
import { tauriArgs } from "../tauriargs";

export type Autonomy = "advise" | "assist" | "delegate";
export type Urgency = "low" | "normal" | "high" | "critical";
export interface QuietHours { start_minute: number; end_minute: number }
export interface ConstitutionSettings {
  autonomy: Autonomy;
  quiet_hours: QuietHours | null;
  interruptions_per_hour: number;
  delegate_scopes: string[];
  cloud_send_allowed: boolean;
}
export type ConsentPolicy = "always_ask" | "batch_end_of_day";
export interface Prefs {
  named: boolean;
  morning_briefing: string | null;
  evening_briefing: string | null;
  last_morning_day: number;
  last_evening_day: number;
  /** Ask about inferred memories each time, or once at the end of the day. */
  memory_consent?: ConsentPolicy;
  /** `HH:MM`: the end-of-day memory review. */
  memory_review_at?: string;
  last_memory_review_day?: number;
}
export interface MicPolicy { push_to_talk: boolean; wake_word_enabled: boolean; speak_replies: boolean; silent_in_quiet_hours: boolean }
export interface AuditCheck { ok: boolean; entries: number; error: string | null }
export interface SettingsView { settings: ConstitutionSettings; prefs: Prefs; mic: MicPolicy; audit: AuditCheck }
export interface Principle { id: string; title: string; text: string; hard: boolean }
export interface ConstitutionView { version: string; text: string; principles: Principle[] }
export interface SourceView { id: string; label: string; enabled: boolean; retention_secs: number }
export type Verdict = { verdict: "allow" } | { verdict: "ask_user"; why: string } | { verdict: "refuse"; principle: string; why: string };
export type Proposal = { type: string; name?: string; args_summary?: string; targets?: string[]; [k: string]: unknown };
export interface ActionProposal { label: string; proposal: Proposal; verdict: Verdict | null }
export interface Suggestion {
  id: string;
  kind: string;
  dedupe_key: string;
  title: string;
  body: string;
  why: string;
  urgency: Urgency;
  actions: ActionProposal[];
  refused_actions: [string, string][];
  created: number;
  expires: number;
  observation_id: number | null;
  score: number;
  /** The persona's spoken line for build / flash / print news. */
  spoken?: string;
}
export type Delivery = { delivery: "interrupt" } | { delivery: "inbox" } | { delivery: "digest" } | { delivery: "suppressed"; reason: string };
export type ActionResult =
  | { status: "done"; output: string }
  | { status: "ui"; tool: string; args: string; targets: string[] }
  | { status: "needs_confirmation"; describe: string; why: string }
  | { status: "refused"; why: string };
export type MemoryKind = "preference" | "fact" | "project" | "person";
export interface MemoryItem {
  id: number;
  text: string;
  kind: MemoryKind;
  source: "user" | "inferred";
  scope: { scope: "global" } | { scope: "project"; project: string };
  created: number;
  last_used: number;
  confidence: number;
  pinned: boolean;
  status: "active" | "pending";
  session: string | null;
}
export type WriteOutcome = { outcome: "stored"; id: number } | { outcome: "pending"; id: number; ask_now: boolean } | { outcome: "duplicate"; id: number };
export interface BriefingLink { label: string; command: string; arg: string }
export interface Briefing { title: string; sections: { heading: string; items: { text: string; link: BriefingLink | null }[] }[] }
export interface BriefingView { briefing: Briefing; markdown: string; text: string }
export interface AuditEntry {
  seq: number;
  at: number;
  constitution: string;
  stage: string;
  actor: string;
  kind: string;
  summary: string;
  why: string;
  verdict: Verdict | null;
  autonomous: boolean;
  user_response: string | null;
  ref_id: string | null;
  prev: string;
  hash: string;
}
export type Wit = "off" | "light" | "on";
export interface Persona { name: string; detail: number; formality: number; wit: Wit }
export interface StatusView { name: string; named: boolean; autonomy: Autonomy; inbox: number; pending_memories: number; audit_ok: boolean }
export type CommandResult =
  | { kind: "unmatched"; text: string }
  | { kind: "handled"; intent: Record<string, unknown>; reply: string; briefing: BriefingView | null }
  | { kind: "ui"; intent: { intent: string; [k: string]: unknown }; verdict: Verdict }
  | { kind: "refused"; intent: Record<string, unknown>; why: string };
export type Feedback = "accepted" | "dismissed" | "snooze" | "never" | "reset";

export const AUTONOMY_HELP: Record<Autonomy, { label: string; text: string }> = {
  advise: { label: "Advise", text: "Suggests and explains only. Every action is a proposal you click. \"Stand down\" lands here." },
  assist: { label: "Assist", text: "Default. Reads and drafts freely; asks before any change unless you gave that exact command." },
  delegate: { label: "Delegate", text: "May run project tools inside the scopes you approve. Never hardware, money, permissions or messages to others; those always need your live confirmation." },
};

export const assistantApi = {
  constitution: () => invoke<ConstitutionView>("assistant_constitution"),
  settingsGet: () => invoke<SettingsView>("assistant_settings_get"),
  settingsSet: (settings: ConstitutionSettings) => invoke<SettingsView>("assistant_settings_set", { settings }),
  prefsSet: (prefs: Prefs | null, mic: MicPolicy | null = null) => invoke<SettingsView>("assistant_prefs_set", { prefs, mic }),
  sourcesGet: () => invoke<SourceView[]>("assistant_sources_get"),
  sourcesSet: (id: string, enabled: boolean, retentionSecs?: number) => invoke<SourceView[]>("assistant_sources_set", tauriArgs({ id, enabled, retention_secs: retentionSecs })),
  activity: (editorFocused: boolean, typing: boolean, focusMode?: boolean) => invoke<void>("assistant_activity", tauriArgs({ editor_focused: editorFocused, typing, focus_mode: focusMode })),
  feedback: (suggestionId: string, kind: string, feedback: Feedback, snoozeSecs?: number) => invoke<void>("assistant_feedback", tauriArgs({ suggestion_id: suggestionId, kind, feedback, snooze_secs: snoozeSecs })),
  inbox: () => invoke<Suggestion[]>("assistant_inbox"),
  action: (suggestionId: string, index: number, confirmed = false) => invoke<ActionResult>("assistant_action", tauriArgs({ suggestion_id: suggestionId, index, confirmed })),
  command: (text: string) => invoke<CommandResult>("assistant_command", { text }),
  standDown: () => invoke<SettingsView>("assistant_stand_down"),
  memoryList: () => invoke<MemoryItem[]>("assistant_memory_list"),
  memoryPending: () => invoke<MemoryItem[]>("assistant_memory_pending"),
  memoryAdd: (text: string, kind: MemoryKind, projectOnly: boolean) => invoke<WriteOutcome>("assistant_memory_add", tauriArgs({ text, kind, project_only: projectOnly })),
  memoryEdit: (id: number, text: string) => invoke<void>("assistant_memory_edit", { id, text }),
  memoryPin: (id: number, pinned: boolean) => invoke<void>("assistant_memory_pin", { id, pinned }),
  memoryDelete: (id: number) => invoke<void>("assistant_memory_delete", { id }),
  memoryForgetAbout: (topic: string) => invoke<number>("assistant_memory_forget_about", { topic }),
  memoryForgetSession: (session: string | null = null) => invoke<number>("assistant_memory_forget_session", { session }),
  memoryExport: () => invoke<string>("assistant_memory_export"),
  memoryConfirm: (id: number) => invoke<void>("assistant_memory_confirm", { id }),
  memoryReject: (id: number) => invoke<void>("assistant_memory_reject", { id }),
  briefing: (kind: "morning" | "evening" | "what_i_did", sinceUnix?: number) => invoke<BriefingView>("assistant_briefing", tauriArgs({ kind, since_unix: sinceUnix })),
  audit: (limit = 300) => invoke<AuditEntry[]>("assistant_audit", { limit }),
  auditVerify: () => invoke<AuditCheck>("assistant_audit_verify"),
  personaGet: () => invoke<Persona>("assistant_persona_get"),
  personaSet: (persona: Persona) => invoke<Persona>("assistant_persona_set", { persona }),
  status: () => invoke<StatusView>("assistant_status"),
};

/** Mirrors `Persona::set_name`: letters, digits, spaces, hyphens, apostrophes; 1–24 chars. */
export function validName(name: string): boolean {
  const n = name.trim().split(/\s+/).join(" ");
  return n.length > 0 && [...n].length <= 24 && /^[\p{L}\p{N} '-]+$/u.test(n);
}

/** `HH:MM` → minutes since midnight, or null. */
export function minutesOf(hhmm: string): number | null {
  const m = /^(\d{1,2}):(\d{2})$/.exec(hhmm.trim());
  if (!m) return null;
  const h = +m[1];
  const mi = +m[2];
  return h < 24 && mi < 60 ? h * 60 + mi : null;
}

export function hhmm(minutes: number): string {
  const m = ((minutes % 1440) + 1440) % 1440;
  return `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
}

/** Map a suggestion action / UI intent tool name to an app action, or null. */
export function uiTarget(tool: string): { singleton?: string; agent?: string } | null {
  const t = tool.toLowerCase();
  if (t.startsWith("checks.") || t === "diagnostics.open") return { singleton: "checks" };
  if (t.startsWith("build.")) return { singleton: "build" };
  if (t === "plan.open") return { singleton: "plans" };
  if (t === "planner.open" || t === "planner.remind") return { singleton: "calendar" };
  if (t === "fleet.open") return { singleton: "engine" };
  if (t === "vcs.diff") return { singleton: "vcs" };
  if (t === "serial.monitor") return { singleton: "serial" };
  if (t === "printer.snapshot" || t === "instrument.open" || t === "instrument.measure") return { singleton: "lab" };
  return null;
}

/** The inbox after feedback was saved: the card goes, and "never" drops every card of that kind. */
export function afterFeedback(inbox: Suggestion[], s: Suggestion, f: "dismissed" | "snooze" | "never"): Suggestion[] {
  return inbox.filter((x) => x.id !== s.id && (f !== "never" || x.kind !== s.kind));
}
