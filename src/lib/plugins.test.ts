import { describe, expect, it } from "vitest";
import { columnPath, isActive, pluginUrl, splitColumnPath, stateBadge, statusText } from "./plugins.svelte";

describe("plugins helpers", () => {
  it("builds iframe URLs per platform and escapes segments", () => {
    expect(pluginUrl("pin-map", "ui/index.html", false)).toBe("mnplugin://localhost/pin-map/ui/index.html");
    expect(pluginUrl("pin-map", "ui/my page.html", true)).toBe("http://mnplugin.localhost/pin-map/ui/my%20page.html");
  });

  it("round-trips plugin column paths", () => {
    expect(splitColumnPath(columnPath("pin-map", "main"))).toEqual({ plugin: "pin-map", column: "main" });
    expect(splitColumnPath("solo")).toEqual({ plugin: "solo", column: "main" });
  });

  it("maps states to badges and activity", () => {
    expect(stateBadge({ state: { state: "approved", granted: [] } })).toEqual({ text: "approved", tone: "ok" });
    expect(stateBadge({ state: { state: "quarantined", reason: "new" } }).tone).toBe("warn");
    expect(isActive({ state: { state: "dev_mode", granted: [] } })).toBe(true);
    expect(isActive({ state: { state: "invalid", reason: "x" } })).toBe(false);
  });

  it("clamps status text", () => {
    expect(statusText("ok")).toBe("ok");
    expect(statusText(42)).toBe("42");
    expect(statusText("x".repeat(60)).length).toBe(40);
  });
});

import { pluginActions } from "./pluginActions";
import type { PluginDetail } from "./plugins.svelte";

it("links declared commands and direct calls to reviewed lines, ignoring comments", () => {
  const detail = {
    runtime: "quickjs",
    contributes: { commands: [{ id: "show", run: "fn:show" }] },
    files: [{ path: "main.js", text: "// mn.log()\nfunction show() {\n  mn.project.root();\n}\nfunction onEvent(){}" }],
  } as PluginDetail;
  expect(pluginActions(detail).rows.map(row => [row.kind, row.evidence?.line])).toEqual([
    ["Command", 2], ["API call", 3], ["Event handler", 5],
  ]);
});
