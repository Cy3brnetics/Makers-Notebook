// The per-thread sub-agent ledger (`ai_delegate_ledger`) as short parts for
// the chat's "Sub-agents" line.
import type { LedgerView } from "./types";

function tokens(n: number): string {
  return n >= 1000 ? `${(n / 1000).toFixed(1)}k` : `${n}`;
}

/** Empty when the thread delegated nothing. */
export function ledgerParts(v: LedgerView): string[] {
  if (!v.children && !v.running) return [];
  const out = [`${v.children} sub-agent${v.children === 1 ? "" : "s"}`];
  if (v.running) out.push(`${v.running} running`);
  if (v.this_turn) out.push(`${v.this_turn} this turn`);
  for (const [n, cls] of [
    [v.local_tokens, "local"],
    [v.cluster_tokens, "cluster"],
    [v.cloud_tokens, "cloud"],
  ] as const) {
    if (n) out.push(`${tokens(n)} tokens ${cls}`);
  }
  if (v.cloud_usd > 0) out.push(`$${v.cloud_usd.toFixed(2)} cloud`);
  return out;
}
