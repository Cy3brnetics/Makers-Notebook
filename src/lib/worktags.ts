// Manual and AI tags on tasks, plan steps and notes. Explicit: `@manual`
// (a person must do it) and `@ai` (the AI may do it), compatible with the
// planner's owner chips `@who(human|ai|both)`. Derived: who last edited or
// completed a plan step (mn-workflow's change log actors).
import type { Change } from "./plansapi";

export type WorkTag = "manual" | "ai" | "both";
export type WhoFilter = "any" | "manual" | "ai" | "untagged";

const EXPLICIT = /(^|\s)@(manual|ai)(?=$|[\s.,;:!?)])/i;
const WHO = /@who\((human|ai|both)\)/i;

export function workTag(text: string, tags: string[] = []): WorkTag | null {
  const w = WHO.exec(text);
  if (w) return w[1].toLowerCase() === "human" ? "manual" : (w[1].toLowerCase() as WorkTag);
  const e = EXPLICIT.exec(text);
  if (e) return e[2].toLowerCase() as WorkTag;
  const t = tags.map((x) => x.toLowerCase());
  if (t.includes("manual")) return "manual";
  if (t.includes("ai")) return "ai";
  return null;
}

export function matchesWho(f: WhoFilter, tag: WorkTag | null): boolean {
  if (f === "any") return true;
  if (f === "untagged") return tag === null;
  return tag === f || tag === "both";
}

/** `@manual` → `@who(human)`, `@ai` → `@who(ai)` (what the planner reads). */
export function normalizeWorkTags(line: string): string {
  return line.replace(/(^|\s)@manual(?=$|[\s.,;:!?)])/gi, "$1@who(human)").replace(/(^|\s)@ai(?=$|[\s.,;:!?)])/gi, "$1@who(ai)");
}

export const WORK_BADGE: Record<WorkTag, string> = { manual: "✋", ai: "🤖", both: "✋🤖" };

function stepOf(op: Record<string, unknown>): number | null {
  const v = op.n ?? op.step;
  return typeof v === "number" ? v : null;
}

/** Per step: who changed it last, and who marked it done (undone changes ignored). */
export function stepOrigins(history: Change[]): Map<number, { last: "human" | "ai"; done: "human" | "ai" | null }> {
  const out = new Map<number, { last: "human" | "ai"; done: "human" | "ai" | null }>();
  for (const c of [...history].sort((a, b) => a.seq - b.seq)) {
    if (c.undone) continue;
    const ops = c.op.op === "batch" && Array.isArray(c.op.ops) ? (c.op.ops as Record<string, unknown>[]) : [c.op];
    for (const op of ops) {
      const n = stepOf(op);
      if (n === null) continue;
      const prev = out.get(n);
      const done = op.op === "set_state" && op.state === "done" ? c.actor : (prev?.done ?? null);
      out.set(n, { last: c.actor, done });
    }
  }
  return out;
}
