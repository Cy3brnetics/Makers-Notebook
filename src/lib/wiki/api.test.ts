import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: { cmd: string; args: unknown }[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    if (cmd === "wiki_search") return [{ kind: "page", source: "a", path: "X.md" }];
    if (cmd === "zim_article") return { source: "k", path: "C/Bowline", title: "Bowline", html: "<p>x</p>" };
    return null;
  }),
}));

import { pageId, wikiApi } from "./api";

describe("wiki api wrapper", () => {
  beforeEach(() => (calls.length = 0));

  it("names the commands and passes arguments as documented", async () => {
    expect(await wikiApi.search("motor", "all", "/p")).toEqual([{ kind: "page", source: "a", path: "X.md" }]);
    await wikiApi.page("a", "Home.md", null);
    await wikiApi.resolveLink("a", "Home.md", "beta:Sensors#I2C", true, "/p");
    await wikiApi.createPage("a", "New", "wiki/page", null, true);
    await wikiApi.renamePreview({ from: { source: "a", path: "A.md" }, to: { source: "a", path: "B.md" }, retitle: true });
    await wikiApi.renameApply({ from: { source: "a", path: "A.md" }, to: { source: "a", path: "B.md" } }, "fp");
    await wikiApi.contextPreview("q", "/p", 2000, [], true);
    await wikiApi.exportSite("a", "/out", "/p");
    const art = await wikiApi.zimArticle("k", "");
    expect(art.title).toBe("Bowline");
    expect(calls.map((c) => c.cmd)).toEqual([
      "wiki_search",
      "wiki_page",
      "wiki_resolve_link",
      "wiki_create_page",
      "wiki_rename_preview",
      "wiki_rename_apply",
      "wiki_context_preview",
      "wiki_export_site",
      "zim_article",
    ]);
    expect(calls[0].args).toEqual({ query: "motor", scope: "all", project: "/p", limit: 50 });
    expect(calls[2].args).toEqual({ source: "a", path: "Home.md", target: "beta:Sensors#I2C", wiki: true, project: "/p" });
    expect(calls[3].args).toEqual({ source: "a", title: "New", template: "wiki/page", folder: null, dryRun: true });
    expect(calls[5].args).toEqual({ req: { from: { source: "a", path: "A.md" }, to: { source: "a", path: "B.md" } }, fingerprint: "fp" });
    expect(calls[6].args).toEqual({ query: "q", project: "/p", budget: 2000, allow: [], cloud: true });
    expect(calls[7].args).toEqual({ source: "a", outDir: "/out", project: "/p" });
  });

  it("covers every documented command once", async () => {
    const names = Object.keys(wikiApi);
    expect(names.length).toBe(34);
    expect(pageId({ source: "s", path: "a/b.md" })).toBe("s:a/b.md");
  });
});
