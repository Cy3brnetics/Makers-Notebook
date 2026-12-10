// Handing a plan step to an AI agent from the Plans column. The agent gets the
// step's AI briefing (which tells it to report back with the plan tools) plus
// a marker line, so the column can find the run again and show its status.

export interface DelegatedRun {
  id: string;
  task: string;
  status: "running" | "ok" | "error" | "cancelled";
  started_ms: number;
}

const MARK = /^\[\[plan:([^#\]\s]+)#(\d+)\]\]$/m;

export function markerFor(plan: string, n: number): string {
  return `[[plan:${plan}#${n}]]`;
}

/** The task sent to the agent: marker, briefing, and how to report. */
export function delegateTask(plan: string, n: number, briefing: string): string {
  return [
    markerFor(plan, n),
    `You are doing step ${n} of plan "${plan}" in this project.`,
    "",
    briefing.trim(),
    "",
    `When you finish, record it on the plan: set step ${n} to done with a one-line result, or blocked with the reason. Ask the human (ask_question) if you need them. Do not start other steps.`,
  ].join("\n");
}

export function delegationOf(task: string): { plan: string; n: number } | null {
  const m = MARK.exec(task);
  return m ? { plan: m[1], n: Number(m[2]) } : null;
}

/** The latest run per step of `plan`. */
export function runsByStep<R extends DelegatedRun>(runs: R[], plan: string): Map<number, R> {
  const out = new Map<number, R>();
  for (const r of runs) {
    const d = delegationOf(r.task);
    if (!d || d.plan !== plan) continue;
    const cur = out.get(d.n);
    if (!cur || r.started_ms > cur.started_ms) out.set(d.n, r);
  }
  return out;
}

/** Agent CLIs edit files with role coder; built-in models answer as chat with the app's tools. */
export function roleFor(agent: string, mode: "edit" | "read_only"): "coder" | "chat" {
  const external = /^(claude-code|antigravity|codex)(:|$)/.test(agent);
  return external && mode === "edit" ? "coder" : "chat";
}
