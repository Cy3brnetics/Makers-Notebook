import { describe, expect, it } from "vitest";
import { auditMatches, clientConfig, expiresText, groupTools, SAFETY_LABEL } from "./mcpui";
import type { McpAuditRecord, McpToolInfo } from "./api";

const tool = (name: string, safety: McpToolInfo["safety"], server?: string): McpToolInfo => ({
  name,
  description: "",
  input_schema: {},
  safety,
  source: server ? { kind: "external", server } : { kind: "builtin" },
});

describe("mcp panel helpers", () => {
  it("groups tools by source, built-in first, names sorted", () => {
    const g = groupTools([tool("b", "read_only"), tool("x", "actuating", "srv"), tool("a", "state_changing")]);
    expect(g.map((x) => x.source)).toEqual(["Built-in", "srv"]);
    expect(g[0].tools.map((t) => t.name)).toEqual(["a", "b"]);
  });

  it("labels every safety level", () => {
    for (const s of ["read_only", "state_changing", "actuating"] as const) expect(SAFETY_LABEL[s]).toBeTruthy();
  });

  it("formats grant expiry", () => {
    expect(expiresText(0)).toBe("expiring");
    expect(expiresText(45)).toBe("45 s left");
    expect(expiresText(600)).toBe("10 min left");
  });

  it("filters the audit log on tool, origin, decision and device", () => {
    const r: McpAuditRecord = { ts_ms: 0, tool: "run_check", origin: "agent", device: "lint", args: "{}", decision: "granted", status: "ok", detail: null };
    expect(auditMatches(r, "")).toBe(true);
    expect(auditMatches(r, "RUN")).toBe(true);
    expect(auditMatches(r, "lint")).toBe(true);
    expect(auditMatches(r, "denied")).toBe(false);
  });

  it("builds a client config snippet that runs the bridge", () => {
    const s = clientConfig({ endpoint_file: "/d/ep", command: "mn-mcp-server", args: ["--endpoint", "/d/ep"] });
    expect(JSON.parse(s)).toEqual({ mcpServers: { "makers-notebook": { command: "mn-mcp-server", args: ["--endpoint", "/d/ep"] } } });
  });
});
