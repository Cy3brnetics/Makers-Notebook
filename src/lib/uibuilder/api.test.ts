import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: { cmd: string; args: unknown }[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    if (cmd === "uib_preview") return "<!doctype html><p>hi</p>";
    if (cmd === "uib_write") return ["ui-out/t_html/index.html"];
    return null;
  }),
}));

import { uibApi } from "./api";
import { design } from "./fixtures";

describe("ui builder commands", () => {
  beforeEach(() => (calls.length = 0));
  it("names the commands and their arguments as documented", async () => {
    const d = design();
    expect(await uibApi.preview(d)).toContain("<p>hi</p>");
    await uibApi.generate("ui/t.ui.json", d, "esp32-arduino");
    expect(await uibApi.write("ui/t.ui.json", d, "html")).toEqual(["ui-out/t_html/index.html"]);
    await uibApi.apply(d, [{ op: "add_state", name: "x", type: "bool" }]);
    await uibApi.newDesign("LED", "esp32-led");
    await uibApi.generate("ui/t.ui.json", d, "react", "node-express");
    await uibApi.opsSchema("webapp");
    expect(calls.map((c) => c.cmd)).toEqual(["uib_preview", "uib_generate", "uib_write", "uib_apply", "uib_new_design", "uib_generate", "uib_ops_schema"]);
    expect(calls[0].args).toEqual({ design: d, page: null });
    expect(calls[5].args).toMatchObject({ target: "react", backend: "node-express" });
    expect(calls[6].args).toEqual({ domain: "webapp" });
    expect(calls[1].args).toEqual({ path: "ui/t.ui.json", design: d, target: "esp32-arduino", backend: null, containers: false });
    expect(calls[4].args).toEqual({ name: "LED", starter: "esp32-led" });
  });
});
