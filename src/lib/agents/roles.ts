// Pure edits for the role matrix (roles × agents). Every function returns a
// new RoleAssignments; the component saves it with agentsApi.rolesSet.
import type { AgentRef, Condition, Privacy, RoleAssignment, RoleAssignments, RoleBudget, RoleKey, RoleSpecView } from "./types";

export const ROLE_ORDER: RoleKey[] = ["chat", "planner", "coder", "reviewer", "researcher", "tester", "cad", "writer", "autocomplete", "quick", "vision", "embeddings"];

const PRIVACY_RANK: Record<Privacy, number> = { any: 0, private: 1, local_only: 2 };

function clone(r: RoleAssignments): RoleAssignments {
  return JSON.parse(JSON.stringify(r)) as RoleAssignments;
}

export function getRole(r: RoleAssignments, role: RoleKey): RoleAssignment {
  return r.roles[role] ?? { candidates: [] };
}

function edit(r: RoleAssignments, role: RoleKey, f: (a: RoleAssignment) => void): RoleAssignments {
  const next = clone(r);
  const a = next.roles[role] ?? { candidates: [] };
  f(a);
  next.roles[role] = a;
  return next;
}

/** Move the candidate at `from` to `to` (drag to reorder fallbacks). Out-of-range moves change nothing. */
export function moveCandidate(r: RoleAssignments, role: RoleKey, from: number, to: number): RoleAssignments {
  const list = getRole(r, role).candidates;
  if (from < 0 || from >= list.length || to < 0 || to >= list.length || from === to) return r;
  return edit(r, role, (a) => {
    const [c] = a.candidates.splice(from, 1);
    a.candidates.splice(to, 0, c);
  });
}

/** Add an agent at the end (or `at`); an agent already listed is not added twice. */
export function addCandidate(r: RoleAssignments, role: RoleKey, agent: AgentRef, at?: number): RoleAssignments {
  if (getRole(r, role).candidates.some((c) => c.agent === agent)) return r;
  return edit(r, role, (a) => a.candidates.splice(at ?? a.candidates.length, 0, { agent }));
}

export function removeCandidate(r: RoleAssignments, role: RoleKey, index: number): RoleAssignments {
  if (index < 0 || index >= getRole(r, role).candidates.length) return r;
  return edit(r, role, (a) => a.candidates.splice(index, 1));
}

export function setCondition(r: RoleAssignments, role: RoleKey, index: number, when: Condition): RoleAssignments {
  if (index < 0 || index >= getRole(r, role).candidates.length) return r;
  return edit(r, role, (a) => {
    if (when === "always") delete a.candidates[index].when;
    else a.candidates[index].when = when;
  });
}

/** Parse a budget box: empty = no cap; anything not a positive number is rejected (null). */
export function parseCap(text: string): number | undefined | null {
  const t = text.trim().replace(/^\$/, "");
  if (!t) return undefined;
  const n = Number(t);
  return Number.isFinite(n) && n > 0 ? n : null;
}

export function setBudget(r: RoleAssignments, role: RoleKey, budget: RoleBudget): RoleAssignments {
  return edit(r, role, (a) => {
    const b: RoleBudget = {};
    if (budget.max_usd_per_run && budget.max_usd_per_run > 0) b.max_usd_per_run = budget.max_usd_per_run;
    if (budget.max_usd_per_day && budget.max_usd_per_day > 0) b.max_usd_per_day = budget.max_usd_per_day;
    if (budget.max_tokens_per_run && budget.max_tokens_per_run > 0) b.max_tokens_per_run = Math.round(budget.max_tokens_per_run);
    if (Object.keys(b).length) a.budget = b;
    else delete a.budget;
  });
}

/** The privacy a role runs under: never looser than the role's default. */
export function effectivePrivacy(a: RoleAssignment, spec: Pick<RoleSpecView, "default_privacy">): Privacy {
  const p = a.privacy ?? "any";
  return PRIVACY_RANK[p] >= PRIVACY_RANK[spec.default_privacy] ? p : spec.default_privacy;
}

export function setPrivacy(r: RoleAssignments, role: RoleKey, privacy: Privacy): RoleAssignments {
  return edit(r, role, (a) => {
    if (privacy === "any") delete a.privacy;
    else a.privacy = privacy;
  });
}

export function setSecondOpinion(r: RoleAssignments, role: RoleKey, on: boolean): RoleAssignments {
  return edit(r, role, (a) => {
    if (on) a.second_opinion = true;
    else delete a.second_opinion;
  });
}

/** A candidate the role's privacy will always skip (cloud agent in a private role). */
export function blockedByPrivacy(agent: AgentRef, privacy: Privacy, cloudModels: Set<string>): boolean {
  if (privacy === "any") return false;
  if (!agent.startsWith("model:")) return true;
  const model = agent.slice(6);
  if (model === "@cloud") return true;
  if (privacy === "local_only" && model === "@cluster") return true;
  return cloudModels.has(model);
}

/** Drag-and-drop bookkeeping for one list: where would a drop at `overIndex` land. */
export function dropIndex(from: number, overIndex: number, after: boolean): number {
  let to = after ? overIndex + 1 : overIndex;
  if (from < to) to -= 1;
  return to;
}

/** True when two assignment sets are the same (for the Save button). */
export function sameRoles(a: RoleAssignments, b: RoleAssignments): boolean {
  const norm = (r: RoleAssignments) => JSON.stringify(ROLE_ORDER.map((k) => r.roles[k] ?? { candidates: [] }));
  return norm(a) === norm(b);
}
