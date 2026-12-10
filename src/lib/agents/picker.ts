// Pure helpers for the unified agent/model picker and roster cards.
import type { AgentClass, AgentRef, CostModel, Detection, PickerEntry, PickerGroup, Privacy } from "./types";

export const GROUP_ORDER: PickerGroup[] = ["local", "cluster", "api", "agents"];
export const GROUP_LABEL: Record<PickerGroup, string> = { local: "Local", cluster: "Cluster", api: "API", agents: "Agents" };

export const COST_LABEL: Record<CostModel, string> = { local: "free (local)", free_tier: "free tier", subscription: "subscription", api: "pay per token" };
/** Short badge text. */
export const COST_BADGE: Record<CostModel, string> = { local: "local", free_tier: "free", subscription: "plan", api: "$" };

export const CLASS_LABEL: Record<AgentClass, string> = { local: "this computer", cluster: "your cluster", cloud: "cloud" };
export const PRIVACY_LABEL: Record<Privacy, string> = { any: "cloud allowed", private: "private", local_only: "local only" };

export interface PickerSection {
  group: PickerGroup;
  label: string;
  entries: PickerEntry[];
}

/** Entries grouped Local / Cluster / API / Agents, usable first, then by label; empty groups dropped. */
export function groupPicker(entries: PickerEntry[], filter = ""): PickerSection[] {
  const f = filter.trim().toLowerCase();
  const match = (e: PickerEntry) => !f || e.label.toLowerCase().includes(f) || e.agent.toLowerCase().includes(f);
  return GROUP_ORDER.map((group) => ({
    group,
    label: GROUP_LABEL[group],
    entries: entries
      .filter((e) => e.group === group && match(e))
      .sort((a, b) => Number(b.usable) - Number(a.usable) || a.label.localeCompare(b.label)),
  })).filter((s) => s.entries.length > 0);
}

/** Entries in display order, for keyboard navigation across groups. */
export function flatPicker(sections: PickerSection[]): PickerEntry[] {
  return sections.flatMap((s) => s.entries);
}

/** Next usable index in `list` from `from` going `dir` (wraps); -1 when none is usable. */
export function stepUsable(list: PickerEntry[], from: number, dir: 1 | -1): number {
  const n = list.length;
  for (let k = 1; k <= n; k++) {
    const i = (((from + dir * k) % n) + n) % n;
    if (list[i].usable) return i;
  }
  return -1;
}

/** Display name for an agent ref. */
export function agentLabel(ref: AgentRef): string {
  const [head, ...rest] = ref.split(":");
  const model = rest.join(":");
  const kinds: Record<string, string> = { "claude-code": "Claude Code", antigravity: "Antigravity", codex: "Codex", custom: "Custom CLI" };
  // A provider instance: `claude-code@claude-work[:model]`.
  const at = head.indexOf("@");
  if (at > 0) {
    const kind = kinds[head.slice(0, at)] ?? head.slice(0, at);
    return `${head.slice(at + 1)} (${kind}${model ? `, ${model}` : ""})`;
  }
  if (head === "model") {
    const slots: Record<string, string> = {
      "@local": "Best local model",
      "@local-small": "Fastest local model",
      "@cluster": "Cluster model",
      "@private": "Best private model",
      "@cloud": "Best cloud model",
      "@embed": "Embedding model",
      "@vision": "Vision model",
      "@autocomplete": "Autocomplete model",
    };
    return slots[model] ?? model.split("/").pop() ?? model;
  }
  const k = kinds[head] ?? head;
  return model ? `${k} (${model})` : k;
}

/** True when the ref is a cloud agent (external CLI or a known cloud model). */
export function isAgentCli(ref: AgentRef): boolean {
  return !ref.startsWith("model:");
}

export type CardState = "unknown" | "missing" | "broken" | "logged_out" | "quota" | "ready";

/** One word for a roster card. */
export function cardState(d: Detection | null): CardState {
  if (!d) return "unknown";
  if (!d.installed) return "missing";
  if (!d.version) return "broken";
  if (d.logged_in === false) return "logged_out";
  if (d.quota.state === "exhausted") return "quota";
  return "ready";
}

export const CARD_STATE_LABEL: Record<CardState, string> = {
  unknown: "Not checked",
  missing: "Not installed",
  broken: "Not working",
  logged_out: "Logged out",
  quota: "Out of quota",
  ready: "Ready",
};

/** "resets in 3 h" from a quota state, or null. */
export function quotaReset(d: Detection | null, now = Date.now()): string | null {
  if (!d || d.quota.state !== "exhausted" || d.quota.until_ms == null) return null;
  const mins = Math.max(1, Math.ceil((d.quota.until_ms - now) / 60000));
  if (mins < 60) return `resets in ${mins} min`;
  if (mins < 48 * 60) return `resets in ${Math.round(mins / 60)} h`;
  return `resets in ${Math.round(mins / 1440)} days`;
}
