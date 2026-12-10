import { describe, expect, it } from "vitest";
import { ledgerParts } from "./ledger";
import type { LedgerView } from "./types";

const v = (o: Partial<LedgerView>): LedgerView => ({ children: 0, running: 0, this_turn: 0, tokens_this_turn: 0, local_tokens: 0, cluster_tokens: 0, cloud_tokens: 0, cloud_usd: 0, line: "", ...o });

describe("sub-agent ledger", () => {
  it("is empty when nothing was delegated", () => {
    expect(ledgerParts(v({}))).toEqual([]);
  });

  it("lists counts, tokens by class and cloud spend", () => {
    expect(ledgerParts(v({ children: 3, running: 1, this_turn: 2, local_tokens: 1200, cloud_tokens: 800, cloud_usd: 0.0123 }))).toEqual(["3 sub-agents", "1 running", "2 this turn", "1.2k tokens local", "800 tokens cloud", "$0.01 cloud"]);
    expect(ledgerParts(v({ children: 1, cluster_tokens: 50 }))).toEqual(["1 sub-agent", "50 tokens cluster"]);
  });
});
