import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: { cmd: string; args: unknown }[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    if (cmd === "ai_tools_set_mode") return { mode: "ask_once", reason: "only read-only tools …" };
    return null;
  }),
}));

import {
  aiControlsApi,
  budgetSegments,
  clampTo,
  groupTools,
  guardSourceText,
  indexRows,
  modeView,
  parseGlobs,
  parseGuardNotice,
  sortNotices,
  splitNotices,
  usedPercent,
  type Pack,
  type ToolRow,
} from "./aicontrols";

const row = (o: Partial<ToolRow>): ToolRow => ({
  name: "t",
  description: "",
  input_schema: {},
  safety: "read_only",
  source: "builtin",
  group: "project_read",
  mode: "allow",
  default_mode: "allow",
  tool_override: null,
  group_override: null,
  allowed_modes: ["off", "ask", "ask_once", "allow"],
  ...o,
});

describe("ai controls api wrapper", () => {
  beforeEach(() => (calls.length = 0));

  it("names the commands and passes the documented arguments", async () => {
    await aiControlsApi.toolsList();
    expect(await aiControlsApi.setMode("group", "flash", "allow")).toEqual({ mode: "ask_once", reason: "only read-only tools …" });
    await aiControlsApi.setMode("tool", "read_file", null);
    await aiControlsApi.controlsGet();
    await aiControlsApi.controlsSet({ read_only_session: true });
    await aiControlsApi.audit(50);
    await aiControlsApi.audit();
    const settings = { redact_secrets: true, strip_hidden: true, flag_injection: true, block_on_injection: false, max_inbound_chars: 24000, max_tool_calls_per_turn: 24, max_calls_per_tool_per_turn: 8, taint_requires_approval: true, allowed_url_hosts: [], shell_deny: [] };
    await aiControlsApi.guardGet();
    await aiControlsApi.guardSet(settings);
    await aiControlsApi.guardLog(100);
    await aiControlsApi.contextPreview("servo jitter", { focus: { path: "src/main.cpp", cursor_line: 12, selection: null }, open_files: ["a.h"], model_ref: "local:q" });
    await aiControlsApi.contextPreview("x");
    await aiControlsApi.indexStatus();
    await aiControlsApi.indexRebuild();
    expect(calls.map((c) => c.cmd)).toEqual([
      "ai_tools_list",
      "ai_tools_set_mode",
      "ai_tools_set_mode",
      "ai_tools_controls_get",
      "ai_tools_controls_set",
      "ai_tools_audit",
      "ai_tools_audit",
      "ai_guard_settings_get",
      "ai_guard_settings_set",
      "ai_guard_log",
      "ai_context_preview",
      "ai_context_preview",
      "index_status",
      "index_rebuild",
    ]);
    const a = calls.map((c) => c.args);
    expect(a[1]).toEqual({ target: "group", name: "flash", mode: "allow" });
    expect(a[2]).toEqual({ target: "tool", name: "read_file", mode: null });
    expect(a[4]).toEqual({ patch: { read_only_session: true } });
    expect(a[5]).toEqual({ limit: 50 });
    expect(a[6]).toEqual({});
    expect(a[8]).toEqual({ settings });
    expect(a[9]).toEqual({ limit: 100 });
    expect(a[10]).toEqual({
      query: "servo jitter",
      focus: { path: "src/main.cpp", cursor_line: 12, selection: null },
      open_files: ["a.h"],
      openFiles: ["a.h"],
      model_ref: "local:q",
      modelRef: "local:q",
    });
    expect(a[11]).toEqual({ query: "x" });
  });
});

describe("tool mode table", () => {
  it("offers only the allowed modes and shows where the mode comes from", () => {
    const flash = row({ name: "flash", safety: "state_changing", group: "device", mode: "ask_once", default_mode: "ask_once", allowed_modes: ["off", "ask", "ask_once"] });
    const v = modeView(flash);
    expect(v.options).toEqual(["off", "ask", "ask_once"]);
    expect(v.selected).toBe("");
    expect(v.from).toBe("default");
    expect(v.inheritLabel).toBe("Default: Ask once");
    expect(v.limited).toBeNull();
  });

  it("shows a group override and a clamped request", () => {
    const relay = row({ name: "relay", safety: "actuating", group: "bench", mode: "ask", default_mode: "ask", group_override: "allow", allowed_modes: ["off", "ask"] });
    const v = modeView(relay);
    expect(v.from).toBe("group");
    // The group asked for Allow; this tool can't go above Ask.
    expect(v.inheritLabel).toBe("Group: Ask");
    expect(v.limited).toMatch(/Allow is not available.*Ask/);
    const own = modeView(row({ tool_override: "off", mode: "off" }));
    expect(own.selected).toBe("off");
    expect(own.from).toBe("tool");
  });

  it("clamps to the most relaxed allowed mode", () => {
    expect(clampTo("allow", ["off", "ask"])).toBe("ask");
    expect(clampTo("ask_once", ["off", "ask", "ask_once", "allow"])).toBe("ask_once");
    expect(clampTo("ask", [])).toBe("off");
  });

  it("groups tools, counts exceptions and filters", () => {
    const rows = [
      row({ name: "write_file", group: "project_write", safety: "state_changing", group_override: "allow", mode: "allow" }),
      row({ name: "delete_file", group: "project_write", safety: "state_changing", group_override: "allow", mode: "ask_once", allowed_modes: ["off", "ask", "ask_once"] }),
      row({ name: "read_file", group: "project_read" }),
    ];
    const g = groupTools(rows);
    expect(g.map((x) => x.group)).toEqual(["project_read", "project_write"]);
    expect(g[1].tools.map((t) => t.name)).toEqual(["delete_file", "write_file"]);
    expect(g[1].override).toBe("allow");
    expect(g[1].exceptions).toBe(1);
    expect(g[1].options).toEqual(["off", "ask", "ask_once", "allow"]);
    expect(groupTools(rows, "delete").flatMap((x) => x.tools.map((t) => t.name))).toEqual(["delete_file"]);
  });

  it("parses deny globs", () => {
    expect(parseGlobs(" secrets/**\n\n*.env\nsecrets/**\r\n")).toEqual(["secrets/**", "*.env"]);
  });
});

describe("guard notices", () => {
  it("parses the backend's notice strings", () => {
    expect(parseGuardNotice("Guard warning (inject.ignore_previous, web page example.com): tries to override instructions")).toEqual({
      severity: "high",
      rule: "inject.ignore_previous",
      source: "web page example.com",
      detail: "tries to override instructions",
    });
    expect(parseGuardNotice("Guard (hidden.bidi, user): direction override removed")?.severity).toBe("warn");
    expect(parseGuardNotice("Failover: a to b (rate limit)")).toBeNull();
  });

  it("splits notices and sorts worst first", () => {
    const s = splitNotices(["Failover: a to b", "Guard (hidden.bidi, user): x", "Guard warning (exfil.url, reply): y"]);
    expect(s.other).toEqual(["Failover: a to b"]);
    expect(sortNotices(s.guard).map((g) => g.rule)).toEqual(["exfil.url", "hidden.bidi"]);
    expect(splitNotices(undefined)).toEqual({ guard: [], other: [] });
  });

  it("describes guard sources", () => {
    expect(guardSourceText("web page example.com")).toBe("web page example.com");
    expect(guardSourceText({ web_page: { url: "https://x.org" } })).toBe("web page https://x.org");
    expect(guardSourceText(null)).toBe("");
  });
});

describe("context preview", () => {
  const pack: Pack = {
    items: [
      { kind: "brief", source: "project", title: "", text: "", tokens: 100, raw_tokens: 100, score: 1, why: "always" },
      { kind: "file", source: "src/servo.cpp", title: "", text: "", tokens: 300, raw_tokens: 900, score: 1, why: "matches 'servo'" },
    ],
    total_tokens: 400,
    budget: 1000,
    dropped: [{ source: "big.bin", why: "binary" }],
    intent: "code",
    saved_tokens: 600,
    class: "small",
    level: "balanced",
  };
  it("sizes the budget bar", () => {
    expect(budgetSegments(pack).map((s) => s.pct)).toEqual([10, 30]);
    expect(usedPercent(pack)).toBe(40);
    expect(usedPercent({ ...pack, budget: 0 })).toBe(0);
  });

  it("labels index counters", () => {
    const rows = indexRows({ files: 12, symbols: 1200, embedded_chunks: 3, model_id: null, db_bytes: 3 * 1024 * 1024 });
    expect(rows.find((r) => r.key === "files")?.label).toBe("Files");
    expect(rows.find((r) => r.key === "db_bytes")?.value).toBe("3.0 MB");
    expect(rows.some((r) => r.key === "model_id")).toBe(false);
    expect(indexRows(null)).toEqual([]);
  });
});
