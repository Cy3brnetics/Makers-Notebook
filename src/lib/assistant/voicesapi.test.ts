import { describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));

import { filterCatalog, voicesApi, type CatalogVoice } from "./voicesapi";

const v = (id: string, language_name: string, country: string, quality: CatalogVoice["quality"], installed = false): CatalogVoice => ({
  id, name: id.split("-")[1], language: id.split("-")[0], language_name, country, quality, speakers: 1, size: 1, size_human: "1 B", folder: "f", sample_url: "", installed,
});

describe("voices api", () => {
  it("sends the documented command names", async () => {
    invoke.mockResolvedValue([]);
    await voicesApi.catalog(true);
    expect(invoke).toHaveBeenLastCalledWith("voice_catalog", { refresh: true });
    await voicesApi.catalogPlan("en_GB-alan-low");
    expect(invoke).toHaveBeenLastCalledWith("voice_catalog_plan", { id: "en_GB-alan-low" });
    await voicesApi.catalogInstall("en_GB-alan-low");
    expect(invoke).toHaveBeenLastCalledWith("voice_catalog_install", { id: "en_GB-alan-low" });
    await voicesApi.cloudQuote("hi");
    expect(invoke).toHaveBeenLastCalledWith("voice_cloud_quote", { text: "hi" });
  });

  it("filters by language, country, name, quality and installed", () => {
    const all = [v("en_GB-alan-low", "English", "Great Britain", "low", true), v("de_DE-eva_k-x_low", "German", "Germany", "x_low"), v("en_US-ryan-high", "English", "United States", "high")];
    expect(filterCatalog(all, "english").map((x) => x.id)).toEqual(["en_GB-alan-low", "en_US-ryan-high"]);
    expect(filterCatalog(all, "germany").map((x) => x.id)).toEqual(["de_DE-eva_k-x_low"]);
    expect(filterCatalog(all, "ryan").length).toBe(1);
    expect(filterCatalog(all, "", "high").map((x) => x.id)).toEqual(["en_US-ryan-high"]);
    expect(filterCatalog(all, "", "", true).map((x) => x.id)).toEqual(["en_GB-alan-low"]);
  });
});
