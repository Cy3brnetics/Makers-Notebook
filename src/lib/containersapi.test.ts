import { describe, expect, it } from "vitest";
import { buildTarget, checkTag, groupTemplates, lintCounts, parseParams, pinnedWrite, pinsFromText, projectTotals, runtimeLine, sortRules, type TemplateInfo } from "./containersapi";

const t = (id: string, kind: "app" | "sandbox") => ({ id, kind, name: id, summary: "", builder_image: "", runtime_image: "", declarative: null, files: [], notes: [], defaults: {} }) as TemplateInfo;

describe("containers api helpers", () => {
  it("groups app templates before sandbox images", () => {
    const g = groupTemplates([t("sandbox-node", "sandbox"), t("node", "app"), t("python", "app")]);
    expect(g.app.map((x) => x.id)).toEqual(["node", "python"]);
    expect(g.sandbox.map((x) => x.id)).toEqual(["sandbox-node"]);
  });
  it("parses the params form strictly", () => {
    expect(parseParams('{"template":"node","port":3001}')).toEqual({ template: "node", port: 3001 });
    expect(parseParams("[1]")).toBe("params must be a JSON object");
    expect(String(parseParams("{"))).toMatch(/^not JSON/);
  });
  it("describes the runtime", () => {
    expect(runtimeLine(null)).toBe("checking…");
    expect(runtimeLine({ status: "not_installed", explanation: "install docker" })).toBe("install docker");
    expect(runtimeLine({ status: "ready", kind: "docker", program: "/usr/bin/docker" })).toBe("docker ready");
  });
});

describe("containers project tools helpers", () => {
  const report = (sev: ("error" | "warning" | "info")[]) => ({ findings: sev.map((severity, i) => ({ rule: `r${i}`, severity, line: i + 1, message: "", help: "" })), ignored: 0 });
  it("counts findings by severity", () => {
    expect(lintCounts(report(["error", "warning", "warning", "info"]))).toEqual({ error: 1, warning: 2, info: 1 });
    expect(lintCounts(null)).toEqual({ error: 0, warning: 0, info: 0 });
  });
  it("totals a project lint", () => {
    const p = { files: [{ path: "Dockerfile", report: report(["error"]) }, { path: "web/Dockerfile", report: report(["warning", "info"]) }] };
    expect(projectTotals(p)).toEqual({ files: 2, error: 1, warning: 1, info: 1 });
  });
  it("orders rules errors first, then by id", () => {
    const r = sortRules([
      { id: "b", severity: "warning", title: "", help: "" },
      { id: "z", severity: "error", title: "", help: "" },
      { id: "a", severity: "info", title: "", help: "" },
      { id: "a", severity: "error", title: "", help: "" },
    ]);
    expect(r.map((x) => `${x.severity}:${x.id}`)).toEqual(["error:a", "error:z", "warning:b", "info:a"]);
  });
  it("extracts image pins from pinned text", () => {
    const d = "sha256:" + "a".repeat(64);
    expect(pinsFromText(`FROM cgr.dev/chainguard/wolfi-base:latest@${d}\nFROM node:22\n`)).toEqual({ "cgr.dev/chainguard/wolfi-base:latest": d });
    expect(pinsFromText("FROM x@sha256:short")).toEqual({});
  });
  it("checks a build tag like the backend", () => {
    expect(checkTag("My-App:1.0")).toBeNull();
    expect(checkTag("ghcr.io/me/app:dev")).toBeNull();
    expect(checkTag("  ")).toMatch(/tag/);
    expect(checkTag("bad tag")).toMatch(/tag/);
    expect(checkTag("a;rm")).toMatch(/tag/);
  });
  it("splits a project Dockerfile path into build context and file", () => {
    expect(buildTarget("Dockerfile")).toEqual({ dir: "", dockerfile: "Dockerfile" });
    expect(buildTarget("services/api/Containerfile.dev")).toEqual({ dir: "services/api", dockerfile: "Containerfile.dev" });
  });
  it("prepares pinned text for the normal write path", () => {
    expect(pinnedWrite("FROM a\r\nRUN b\r\n", "crlf")).toEqual({ text: "FROM a\nRUN b\n", lineEnding: "crlf" });
    expect(pinnedWrite("FROM a\n", "mixed")).toEqual({ text: "FROM a\n", lineEnding: "lf" });
    expect(pinnedWrite("FROM a\n", "none")).toEqual({ text: "FROM a\n", lineEnding: "lf" });
  });
});
