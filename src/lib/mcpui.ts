// Pure helpers for the MCP management panel (unit-tested).
import type { McpAuditRecord, McpSafety, McpToolInfo } from "./api";

export const SAFETY_LABEL: Record<McpSafety, string> = {
  read_only: "read-only",
  state_changing: "changes files",
  actuating: "acts on hardware",
};

/** Tools grouped by where they come from: built-in first, then each external server. */
export function groupTools(tools: McpToolInfo[]): { source: string; tools: McpToolInfo[] }[] {
  const map = new Map<string, McpToolInfo[]>();
  for (const t of tools) {
    const key = t.source.kind === "builtin" ? "Built-in" : t.source.server;
    (map.get(key) ?? map.set(key, []).get(key)!).push(t);
  }
  const keys = [...map.keys()].sort((a, b) => (a === "Built-in" ? -1 : b === "Built-in" ? 1 : a.localeCompare(b)));
  return keys.map((source) => ({ source, tools: map.get(source)!.sort((a, b) => a.name.localeCompare(b.name)) }));
}

export function expiresText(secs: number): string {
  if (secs <= 0) return "expiring";
  if (secs < 60) return `${secs} s left`;
  return `${Math.round(secs / 60)} min left`;
}

export function auditMatches(r: McpAuditRecord, q: string): boolean {
  const s = q.trim().toLowerCase();
  if (!s) return true;
  return [r.tool, r.origin, r.decision, r.status, r.device ?? "", r.detail ?? ""].some((f) => f.toLowerCase().includes(s));
}

/** A config snippet for MCP clients (Claude Desktop style `mcpServers`). */
export function clientConfig(info: { command: string; args: string[]; endpoint_file?: string }): string {
  return JSON.stringify({ mcpServers: { "makers-notebook": { command: info.command, args: info.args } } }, null, 2);
}
