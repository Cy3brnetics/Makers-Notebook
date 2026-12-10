// Text for the tool approval prompt (ApprovalPrompt.svelte).
import type { McpApprovalRequest } from "./api";

/**
 * Why approval is needed, as one sentence, or null. The gateway and the guard
 * send a short reason ("this turn read web page example.com"); a reason that
 * is already a sentence about approval is kept as it is.
 */
export function approvalReason(r: Pick<McpApprovalRequest, "reason">): string | null {
  const raw = (r.reason ?? "").replace(/\s+/g, " ").trim();
  if (!raw) return null;
  if (/^(approval|asking|this (tool|call|action) (needs|requires))/i.test(raw)) return /[.!?]$/.test(raw) ? raw : `${raw}.`;
  const body = raw.replace(/^because\s+/i, "").replace(/[.!?]+$/, "");
  const lower = /^[A-Z][a-z]/.test(body) ? body[0].toLowerCase() + body.slice(1) : body;
  return `Approval required because ${lower}.`;
}
