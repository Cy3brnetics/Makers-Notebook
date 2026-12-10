// Typed wrappers for the flow commands (crate mn-flow, registered by the app)
// and a browser-storage fallback so flows can be drawn and edited where the
// commands are not available (browser build, tests). Running, grants and run
// history need the app.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { tauriArgs } from "../tauriargs";
import type { Flow, FlowEntry, FlowEventMsg, FlowView, HumanReply, HumanRequest, Json, Problem, RunRecord, RunSummary, ToolRow } from "./types";

export const flowApi = {
  list: () => invoke<FlowEntry[]>("flow_list"),
  load: (path: string) => invoke<FlowView>("flow_load", { path }),
  /** Save (null path: a new file from the name). Grants in `flow` are ignored. */
  save: (path: string | null, flow: Flow) => invoke<FlowView>("flow_save", { path, flow }),
  /** New flow file, empty or from a starter id. */
  create: (name: string, starter: string | null) => invoke<FlowView>("flow_create", { name, starter }),
  remove: (path: string) => invoke<void>("flow_delete", { path }),
  /** A shared flow: saved as a new flow with no capabilities. */
  importText: (text: string) => invoke<FlowView>("flow_import", { text }),
  /** Shareable JSON: no capabilities, no webhook token hashes. */
  exportText: (path: string) => invoke<string>("flow_export", { path }),
  validate: (flow: Flow) => invoke<Problem[]>("flow_validate", { flow }),
  /** User only: the grant panel. */
  grant: (path: string, capability: string) => invoke<FlowView>("flow_grant", { path, capability }),
  revoke: (path: string, capability: string) => invoke<FlowView>("flow_revoke", { path, capability }),
  /** User only: new webhook token (shown once; only its hash is stored). Starts the loopback listener; `url` has its port. */
  webhookToken: (path: string, trigger: string) => invoke<{ token: string; url: string; listener: string }>("flow_webhook_token", { path, trigger }),
  run: (path: string, trigger: string | null, payload: Json | null, breakpoints: string[]) => invoke<{ run_id: string }>("flow_run", { path, trigger, payload, breakpoints }),
  stop: (runId: string) => invoke<void>("flow_stop", tauriArgs({ run_id: runId })),
  pause: (runId: string) => invoke<void>("flow_pause", tauriArgs({ run_id: runId })),
  step: (runId: string) => invoke<void>("flow_step", tauriArgs({ run_id: runId })),
  resume: (runId: string) => invoke<void>("flow_continue", tauriArgs({ run_id: runId })),
  breakpoints: (runId: string, nodes: string[]) => invoke<void>("flow_breakpoints", tauriArgs({ run_id: runId, nodes })),
  answer: (runId: string, reply: HumanReply) => invoke<void>("flow_answer", tauriArgs({ run_id: runId, reply })),
  waiting: () => invoke<HumanRequest[]>("flow_waiting"),
  runs: (flowId: string) => invoke<RunSummary[]>("flow_runs", tauriArgs({ flow_id: flowId })),
  record: (flowId: string, runId: string) => invoke<RunRecord>("flow_run_record", tauriArgs({ flow_id: flowId, run_id: runId })),
  /** Replay a run from its journal: no side effects. */
  replay: (path: string, runId: string, breakpoints: string[]) => invoke<{ run_id: string }>("flow_replay", tauriArgs({ path, run_id: runId, breakpoints })),
  /** Run again for real with the recorded trigger payload. */
  rerun: (path: string, runId: string) => invoke<{ run_id: string }>("flow_rerun", tauriArgs({ path, run_id: runId })),
  opsSchema: () => invoke<Json>("flow_ops_schema"),
  /** Ids of the nodes an AI builder added (manual / AI tags). */
  aiNodes: (flowId: string) => invoke<string[]>("flow_ai_nodes", tauriArgs({ flow_id: flowId })),
  summary: (flow: Flow) => invoke<string>("flow_summary", { flow }),
  /** The gateway's tools (existing AI-controls command). */
  tools: () => invoke<ToolRow[]>("ai_tools_list"),
};

export const onFlowEvent = (cb: (m: FlowEventMsg) => void): Promise<UnlistenFn> => listen<FlowEventMsg>("flow://event", (e) => cb(e.payload));

/** True when the error says the command does not exist in this build. */
export function missingCommand(e: unknown): boolean {
  const t = typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e ?? "");
  return /not found|unknown command|not allowed|404|no backend|invoke/i.test(t);
}

// ---------------------------------------------------------------- local fallback

const KEY = "mn.flows.local";

function readAll(): Record<string, Flow> {
  try {
    return JSON.parse(localStorage.getItem(KEY) ?? "{}") ?? {};
  } catch {
    return {};
  }
}

function writeAll(all: Record<string, Flow>): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(all));
  } catch {
    /* storage full or blocked: edits stay in memory */
  }
}

export const localFlows = {
  list(): FlowEntry[] {
    return Object.entries(readAll())
      .map(([path, f]) => ({ path, id: f.id, name: f.name, description: f.description ?? "", triggers: f.triggers.map((t) => t.type), nodes: f.nodes.length, error: null }))
      .sort((a, b) => a.name.localeCompare(b.name));
  },
  load(path: string): Flow | null {
    return readAll()[path] ?? null;
  },
  /** Grants never live in the local copy. */
  save(path: string, flow: Flow): void {
    const all = readAll();
    all[path] = { ...flow, capabilities: [] };
    writeAll(all);
  },
  remove(path: string): void {
    const all = readAll();
    delete all[path];
    writeAll(all);
  },
};

/** A pasted flow, as `import_flow` treats it: new id, no grants, no webhook token. */
export function sanitizeImported(v: unknown): Flow {
  const f = v as Flow;
  if (!f || typeof f !== "object" || f.schema_version !== 1 || !Array.isArray(f.nodes)) throw new Error("not a flow (schema_version 1)");
  const out: Flow = structuredClone({ ...f, triggers: f.triggers ?? [], edges: f.edges ?? [] });
  out.id = `f_${[...crypto.getRandomValues(new Uint8Array(8))].map((x) => x.toString(16).padStart(2, "0")).join("")}`;
  out.capabilities = [];
  for (const t of out.triggers) if (t.params && "token_sha256" in t.params) delete t.params.token_sha256;
  return out;
}

/** What sharing a flow writes: no grants, no webhook token hashes. */
export function exportLocal(flow: Flow): string {
  const f: Flow = structuredClone(flow);
  f.capabilities = [];
  for (const t of f.triggers) if (t.params && "token_sha256" in t.params) delete t.params.token_sha256;
  return JSON.stringify(f, null, 2);
}

export function slug(name: string): string {
  const s = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 60);
  return s || "flow";
}
