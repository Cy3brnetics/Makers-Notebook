import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: { cmd: string; args: unknown }[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    if (cmd === "agents_resolve") return { ok: true, resolution: { role: "coder", agent: "claude-code", skipped: [] } };
    if (cmd === "agents_detect") return [{ info: { kind: "antigravity", label: "Antigravity" }, detection: { installed: true } }];
    return null;
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

import { agentsApi } from "./api";
import type { ProvidersFile, RoleAssignments, StartRequest } from "./types";

describe("agents api wrapper", () => {
  beforeEach(() => (calls.length = 0));

  it("names the commands and passes arguments as documented", async () => {
    const roles: RoleAssignments = { version: 2, roles: { coder: { candidates: [{ agent: "claude-code" }, { agent: "antigravity", when: "on_limit" }] } } };
    const req: StartRequest = { agent: "antigravity", role: "reviewer", task: "review", thread_id: "t1", focus: null, mode: "read_only", model: null, unrestricted: false, resume: null };
    const prov: ProvidersFile = { instances: [] };
    await agentsApi.roster();
    const det = await agentsApi.detect("antigravity");
    expect(det[0].info.label).toBe("Antigravity");
    await agentsApi.detect();
    await agentsApi.picker();
    await agentsApi.catalog();
    await agentsApi.presets();
    await agentsApi.preset("cheapest");
    await agentsApi.rolesGet("effective");
    await agentsApi.rolesSet("project", roles);
    await agentsApi.rolesClearProject();
    const r = await agentsApi.resolve("coder");
    expect(r.ok).toBe(true);
    await agentsApi.resolve("reviewer", "claude-code");
    await agentsApi.mentions();
    await agentsApi.start(req);
    await agentsApi.cancel("agy-1-1");
    await agentsApi.runs();
    await agentsApi.fallback("agy-1-1");
    await agentsApi.antigravityAddBridge();
    await agentsApi.providersConfigGet("global");
    await agentsApi.providersConfigSet(prov, "project");
    await agentsApi.providersConfigReset("global");
    await agentsApi.delegateLedger("t1");
    expect(calls.map((c) => c.cmd)).toEqual([
      "agents_roster",
      "agents_detect",
      "agents_detect",
      "agents_picker",
      "agents_catalog",
      "agents_presets",
      "agents_preset",
      "agents_roles_get",
      "agents_roles_set",
      "agents_roles_clear_project",
      "agents_resolve",
      "agents_resolve",
      "agents_mentions",
      "agents_start",
      "agents_cancel",
      "agents_runs",
      "agents_fallback",
      "agents_antigravity_add_bridge",
      "providers_config_get",
      "providers_config_set",
      "providers_config_reset",
      "ai_delegate_ledger",
    ]);
    expect(calls[1].args).toEqual({ kind: "antigravity" });
    expect(calls[2].args).toEqual({ kind: null });
    expect(calls[6].args).toEqual({ id: "cheapest" });
    expect(calls[7].args).toEqual({ scope: "effective" });
    expect(calls[8].args).toEqual({ scope: "project", roles });
    expect(calls[10].args).toEqual({ role: "coder", coder: null });
    expect(calls[11].args).toEqual({ role: "reviewer", coder: "claude-code" });
    expect(calls[13].args).toEqual({ req });
    expect(calls[14].args).toEqual({ id: "agy-1-1" });
    expect(calls[16].args).toEqual({ runId: "agy-1-1" });
    expect(calls[18].args).toEqual({ scope: "global" });
    expect(calls[19].args).toEqual({ file: prov, scope: "project" });
    expect(calls[20].args).toEqual({ scope: "global" });
    expect(calls[21].args).toEqual({ threadId: "t1" });
  });

  it("covers every documented command once", () => {
    expect(Object.keys(agentsApi).length).toBe(20);
  });
});
