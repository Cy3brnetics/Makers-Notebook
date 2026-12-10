// BLADE provenance (crates/mn-provenance; src-tauri/src/provenance.rs): signed
// ledger status, agent identity cards, "who changed this" spans, commit
// verification and manual / AI origins. There is no "sign as agent" command.
import { invoke } from "@tauri-apps/api/core";

export type SigState = "trusted" | "unknown" | "invalid" | "unsigned";
export type How = "ledger" | "trailer" | "author" | "unknown";
export interface Attribution {
  agent_id: string | null;
  display_name: string;
  kind: string | null;
  model: string | null;
  run: string | null;
  signature: SigState;
  commit: string | null;
  summary: string | null;
  uncommitted: boolean;
  seq: number | null;
  how: How;
}
export interface Span { start: number; end: number; by: Attribution }
export interface LedgerCheck { ok: boolean; entries: number; head: string; error: string | null }
export interface LedgerProblem { seq: number | null; line: number | null; code: string; message: string }
export interface LedgerReport { ok: boolean; entries: number; head: string; problems: LedgerProblem[]; per_agent: Record<string, number> }
export interface SignError { at_ms: number; agent: string; what: string; error: string }
export interface StatusView { startup: LedgerCheck; report: LedgerReport; keys_error: string | null; errors: SignError[]; ledger: string }
export interface IdentityCard { agent_id: string; display_name: string; kind: string; model: string; pubkey: string; fingerprint: string; created: number; weights_sha256?: string; retired?: string[] }
export interface Issue { severity: "info" | "warning" | "error"; code: string; message: string; path: string | null; lines: [number, number] | null }
export interface CommitReport { id: string; short: string; summary: string; agent: string | null; model: string | null; run: string | null; signature: { state: SigState; signer: string | null; human: boolean }; issues: Issue[]; ok: boolean }
export interface RangeReport { commits: CommitReport[]; ok: boolean; errors: number; warnings: number }
export type Origin = { kind: "manual"; who: string } | { kind: "ai"; agent_id: string; display_name: string; model: string | null } | { kind: "mixed"; agents: string[] };
export interface FileOrigin { path: string; last: Origin | null; overall: Origin | null }
export interface SignedExport { seq: number; agent_id: string; payload: string; sig: string; files: string[]; verify_command: string }
export interface OriginSummary { since_ms: number; total_lines: number; human_lines: number; ai_lines: number; ai_share: number; agents: { agent_id: string; display_name: string; lines: number; share: number }[]; headline: string }

export const provApi = {
  status: () => invoke<StatusView>("provenance_status"),
  quarantine: () => invoke<{ kept: string; status: StatusView }>("provenance_quarantine"),
  agents: () => invoke<IdentityCard[]>("provenance_agents"),
  whoChanged: (path: string, from?: number, to?: number) => invoke<Span[]>("provenance_who_changed", { path, from, to }),
  verifyCommit: (rev: string) => invoke<CommitReport>("provenance_verify_commit", { rev }),
  verifyRange: (range: string) => invoke<RangeReport>("provenance_verify_range", { range }),
  origins: (paths: string[], detail = false) => invoke<FileOrigin[]>("provenance_origins", { paths, detail }),
  summary: (sinceMs?: number) => invoke<OriginSummary>("provenance_summary", { sinceMs, since_ms: sinceMs }),
  /** Whether signed edits keep before/after blobs in the project's git objects (default on). */
  storeBlobsGet: () => invoke<boolean>("provenance_store_blobs_get"),
  storeBlobsSet: (on: boolean) => invoke<boolean>("provenance_store_blobs_set", { on }),
  /** One ledger record as signed bytes + signature; with a folder, written there too. */
  exportSigned: (seq: number, dir?: string | null) => invoke<SignedExport>("provenance_export_signed", { seq, dir: dir ?? null }),
  /** The "who changed these lines" text the AI gets for these files. */
  context: (paths: string[], budget?: number) => invoke<string>("provenance_context", { paths, budget }),
};

/** One line for a verified commit. */
export function commitVerdict(c: CommitReport): string {
  const who = c.agent ?? c.signature.signer;
  const n = c.issues.length;
  return `${c.ok ? "✓" : "✗"} ${c.short}: ${SIG_LABEL[c.signature.state]}${who ? `, by ${who}` : ""}${n ? `, ${n} issue${n === 1 ? "" : "s"}` : ""}`;
}

/** A stable hue per agent id (gutter colour). Humans are always the same calm green. */
export function agentHue(agentId: string | null): number {
  if (!agentId) return 0;
  if (agentId.startsWith("human/")) return 140;
  let h = 0;
  for (const c of agentId) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return 180 + (h % 160); // keep away from the human green
}

export const SIG_LABEL: Record<SigState, string> = { trusted: "signature valid", unknown: "unknown key", invalid: "signature INVALID", unsigned: "unsigned" };

/** The hover text for a span. */
export function spanTitle(s: Span): string {
  const b = s.by;
  const lines = s.start === s.end ? `L${s.start}` : `L${s.start}–${s.end}`;
  if (!b.agent_id && b.how === "unknown") return `${lines}: ${b.uncommitted ? "uncommitted change with no signed record" : "older than the provenance records"}`;
  const parts = [`${lines}: ${b.display_name}`];
  if (b.model) parts.push(`model ${b.model}`);
  if (b.run) parts.push(`run ${b.run}`);
  parts.push(b.uncommitted ? "uncommitted" : b.commit ? `commit ${b.commit}` : "");
  parts.push(b.how === "author" ? "commit author" : b.how === "trailer" ? "by commit trailer" : SIG_LABEL[b.signature]);
  return parts.filter(Boolean).join(" · ");
}

/** ✋ for the human, 🤖 for an AI, ✋🤖 for both. */
export function originBadge(o: Origin | null): string {
  if (!o) return "";
  return o.kind === "manual" ? "✋" : o.kind === "ai" ? "🤖" : "✋🤖";
}

export function originLabel(o: Origin | null): string {
  if (!o) return "no signed record";
  return o.kind === "manual" ? `made by ${o.who}` : o.kind === "ai" ? `made by ${o.display_name}${o.model ? ` (${o.model})` : ""}` : `mixed: you and ${o.agents.join(", ")}`;
}

/** Where a run id leads: a chat thread, an orchestrated run, an agent run, or nothing to open. */
export function runLink(run: string | null): { kind: "chat" | "run" | "agent" | "flow" | "none"; id: string } {
  if (!run) return { kind: "none", id: "" };
  if (run.startsWith("chat:")) return { kind: "chat", id: run.slice(5) };
  if (run.startsWith("flow:")) return { kind: "flow", id: run.slice(5) };
  if (/^r\d+-\d+$/.test(run)) return { kind: "run", id: run };
  if (/^(agy|codex|cc|claude|claude-code)-/.test(run) || /^[a-z]+-\d{10,}-\d+$/.test(run)) return { kind: "agent", id: run };
  return { kind: "none", id: run };
}
