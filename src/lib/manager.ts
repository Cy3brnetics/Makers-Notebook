// Blade as manager (M3): typed wrappers for the manager_* commands
// (src-tauri/src/manager.rs over crates/mn-manager) and the pure helpers
// the Manager panel uses. Blade is the project manager; you give ideas and
// tune the results.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type ManagerAutonomy = "advise" | "ask" | "act";
export type Tier = "2b" | "4b" | "6b" | "9b" | "cloud-fast" | "cloud-small";
export type Family = "manager" | "code" | "maker" | "safety" | "voice";

export interface QueueItem { plan: string; step: number; title: string; worker: string | null; why: string; state: "ready" | "waiting" | "approved" | "running" | string }
export interface Decision { at_ms: number; plan: string | null; step: number | null; text: string }
export interface Batch { plan: string; thread: string | null; prefer: string | null; started_ms: number }
export interface Rules { max_usd_per_step: number; max_usd_per_day: number; min_tier: Partial<Record<Family, Tier>>; min_pass_rate: number; attempts_per_tier: number; max_attempts: number }
export interface ManagerWorker {
  id: string;
  label: string;
  kind: "local_model" | "cluster_node" | "cloud_model" | "agent_cli";
  tier: Tier;
  privacy: "private" | "cloud";
  cost: "local" | "subscription" | "free_tier" | "metered";
  est_usd_per_step: number;
  quota: { state: "ok" } | { state: "cooling_until"; until_ms: number; why: string };
  usable: boolean;
  card: { families: Partial<Record<Family, { pass: number; total: number }>> } | null;
}
export interface ManagerView { enabled: boolean; autonomy: ManagerAutonomy; rules: Rules; queue: QueueItem[]; decisions: Decision[]; in_flight: number; batches: Batch[]; workers: ManagerWorker[]; skills_file: boolean }

export type ManagerAction =
  | { action: "started"; plan: string; step: number; worker: string; run: string; why: string }
  | { action: "proposed" | "needs_approval"; plan: string; step: number; worker: string; why: string }
  | { action: "closed"; plan: string; step: number; evidence: string[] }
  | { action: "reopened"; plan: string; step: number; reason: string }
  | { action: "escalated"; plan: string; step: number; from: Tier; reason: string }
  | { action: "handed_to_human"; plan: string; step: number; reason: string }
  | { action: "asked_human"; plan: string; step: number; question: string }
  | { action: "waiting"; reason: string }
  | { action: "summary"; plan: string; thread: string | null; text: string }
  | { action: "error"; plan: string | null; step: number | null; message: string };

export interface StandupView { standup: { done: string[]; blocked: string[]; waiting_on_you: string[]; next: string[] }; text: string; markdown: string }

export const MANAGER_CHANGED = "manager://changed";
export const MANAGER_SUMMARY = "manager://summary";

export const managerApi = {
  get: () => invoke<ManagerView>("manager_get"),
  setEnabled: (enabled: boolean) => invoke<ManagerView>("manager_set_enabled", { enabled }),
  setRules: (rules: Rules) => invoke<ManagerView>("manager_set_rules", { rules }),
  tick: () => invoke<ManagerAction[]>("manager_tick"),
  approve: (plan: string, step: number) => invoke<void>("manager_approve", { plan, step }),
  release: (plan: string, step: number) => invoke<void>("manager_release", { plan, step }),
  standup: () => invoke<StandupView>("manager_standup"),
};

export function onManagerChanged(cb: (actions: ManagerAction[]) => void): Promise<UnlistenFn> {
  return listen<{ actions: ManagerAction[] }>(MANAGER_CHANGED, (e) => cb(e.payload.actions));
}

export const AUTONOMY_TEXT: Record<ManagerAutonomy, { label: string; text: string }> = {
  advise: { label: "Advise", text: "Blade proposes who should do each step. Nothing starts." },
  ask: { label: "Ask", text: "Blade starts a step only after you approve it." },
  act: { label: "Act", text: "Blade starts steps on its own, inside the rules. Hardware, money and deletion still ask." },
};

/** One plain sentence per action (mirrors `Action::line` in mn-manager). */
export function actionLine(a: ManagerAction): string {
  switch (a.action) {
    case "started": return `Started step ${a.step} on ${a.worker}. ${a.why}`;
    case "proposed": return `Proposed step ${a.step} for ${a.worker}. ${a.why}`;
    case "needs_approval": return `Step ${a.step} is ready for ${a.worker}; waiting for your approval. ${a.why}`;
    case "closed": return `Closed step ${a.step}: ${a.evidence.length ? a.evidence.join(", ") : "checked"}.`;
    case "reopened": return `Reopened step ${a.step}: ${a.reason}.`;
    case "escalated": return `Step ${a.step} failed on tier ${a.from} too often; moving it up a tier.`;
    case "handed_to_human": return `Step ${a.step} is yours: ${a.reason}`;
    case "asked_human": return `Asked you about step ${a.step}: ${a.question}`;
    case "waiting": return `Waiting: ${a.reason}.`;
    case "summary": return `All steps of ${a.plan} are settled; summary sent.`;
    case "error": return `Problem: ${a.message}`;
  }
}

/** The queue as rows: running first, then waiting for approval, then the rest (stable). */
export function queueRows(q: QueueItem[]): QueueItem[] {
  const rank = (s: string) => (s === "running" ? 0 : s === "waiting" ? 1 : s === "approved" ? 2 : 3);
  return q.map((x, i) => ({ x, i })).sort((a, b) => rank(a.x.state) - rank(b.x.state) || a.i - b.i).map(({ x }) => x);
}

/** A short badge for a worker: tier, where it runs, and what it costs. */
export function workerBadge(w: ManagerWorker, nowMs: number): string {
  const where = w.kind === "cluster_node" ? "node" : w.privacy === "private" ? "local" : "cloud";
  const cost = w.cost === "metered" ? `~$${w.est_usd_per_step.toFixed(2)}` : w.cost === "free_tier" ? "free tier" : w.cost === "subscription" ? "subscription" : "free";
  const quota = w.quota.state === "cooling_until" && w.quota.until_ms > nowMs ? " · out of quota" : "";
  const off = w.usable ? "" : " · unavailable";
  return `${w.tier} · ${where} · ${cost}${quota}${off}`;
}

export function when(ms: number): string {
  const d = new Date(ms);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}
