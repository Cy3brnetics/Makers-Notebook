import { describe, expect, it } from "vitest";
import { DEFAULT_KEYMAP, conflicts } from "./keymap";
import { columnLabel, columnsFrom } from "./state.svelte";
import { SINGLETON_KINDS, actionProblem } from "./uiinspect";
import { classifyInput, humanBytes, isTorrentUrl, splitRefs, upsertJob, type Job } from "./web.svelte";

describe("web column helpers", () => {
  it("classifies the search box", () => {
    expect(classifyInput("magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10")).toBe("magnet");
    expect(classifyInput("https://example.com/a b")).toBe("query");
    expect(classifyInput("https://example.com/x")).toBe("url");
    expect(classifyInput("2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid.onion")).toBe("url");
    expect(classifyInput("stats.i2p/")).toBe("url");
    expect(classifyInput("esp32 i2s dac")).toBe("query");
    expect(classifyInput("esp32")).toBe("query");
    expect(classifyInput("https://releases.example.org/os-1.0.iso.torrent")).toBe("magnet");
    expect(isTorrentUrl("https://x.org/a.torrent?dl=1")).toBe(true);
    expect(isTorrentUrl("https://x.org/a.torrents")).toBe(false);
  });

  it("splits reader text into link references", () => {
    expect(splitRefs("see [1] and [12].")).toEqual([{ t: "see " }, { n: 1 }, { t: " and " }, { n: 12 }, { t: "." }]);
    expect(splitRefs("no refs")).toEqual([{ t: "no refs" }]);
    expect(splitRefs("[x] [3]")).toEqual([{ t: "[x] " }, { n: 3 }]);
  });

  it("keeps the job list in step", () => {
    const j = { id: 1, state: "running", done: 1 } as Job;
    let list = upsertJob([], j);
    list = upsertJob(list, { ...j, done: 5 });
    list = upsertJob(list, { ...j, id: 2 });
    expect(list.map((x) => [x.id, x.done])).toEqual([
      [1, 5],
      [2, 1],
    ]);
    expect(humanBytes(135266304)).toBe("129.0 MB");
    expect(humanBytes(null)).toBe("?");
  });

  it("registers the Web column and its shortcut", () => {
    expect(DEFAULT_KEYMAP["web.open"]).toBe("Ctrl+K [");
    expect(actionProblem("web.open", Object.keys(DEFAULT_KEYMAP))).toBeNull();
    expect(conflicts(DEFAULT_KEYMAP)).toEqual([]);
    expect(SINGLETON_KINDS).toContain("web");
    const cols = columnsFrom({ version: 1, focused: 0, columns: [{ kind: "web" }] });
    expect(cols.map((c) => c.kind)).toEqual(["web"]);
    expect(columnLabel(cols[0])).toBe("Web");
    expect(DEFAULT_KEYMAP["keys.open"]).toBe("Ctrl+K ]");
    expect(SINGLETON_KINDS).toContain("keys");
    expect(columnLabel(columnsFrom({ version: 1, focused: 0, columns: [{ kind: "keys" }] })[0])).toBe("Keys");
  });
});
