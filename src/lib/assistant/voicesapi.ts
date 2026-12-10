// Typed wrappers for the voice-bus commands (src-tauri/src/voice_bus.rs,
// docs/integration.md §31). Synthesis itself is voiceApi.speak.
import { invoke } from "@tauri-apps/api/core";
import type { DownloadPlan } from "./voiceapi";

export interface CatalogVoice {
  id: string;
  name: string;
  language: string;
  language_name: string;
  country: string;
  quality: "x_low" | "low" | "medium" | "high";
  speakers: number;
  size: number;
  size_human: string;
  folder: string;
  sample_url: string;
  installed: boolean;
}

export interface EngineInfo { id: "kitten" | "kokoro"; label: string; available: boolean; detail: string; download: string | null; license: string }
export interface CloudConfig { enabled: boolean; provider: string; base_url: string; model: string; voice: string; usd_per_million_chars: number; max_chars: number }
export interface CloudView { config: CloudConfig; quote: { provider: string; chars: number; usd: number; text: string } | null; refused: string | null }
/** `has_key` is null while the key vault is locked. */
export interface CloudSettings { config: CloudConfig; has_key: boolean | null; voices: string[] }

export const voicesApi = {
  catalog: (refresh = false) => invoke<CatalogVoice[]>("voice_catalog", { refresh }),
  catalogPlan: (id: string) => invoke<DownloadPlan>("voice_catalog_plan", { id }),
  catalogInstall: (id: string) => invoke<void>("voice_catalog_install", { id }),
  catalogRemove: (id: string) => invoke<void>("voice_catalog_remove", { id }),
  engines: () => invoke<EngineInfo[]>("voice_engines"),
  kittenPlan: () => invoke<DownloadPlan>("voice_kitten_plan"),
  kittenInstall: () => invoke<void>("voice_kitten_install"),
  cloudQuote: (text: string) => invoke<CloudView>("voice_cloud_quote", { text }),
  cloudGet: () => invoke<CloudSettings>("voice_cloud_get"),
  /** The key goes to the key vault; leave it empty to keep the saved one. */
  cloudSet: (config: CloudConfig, key: string | null = null) => invoke<CloudSettings>("voice_cloud_set", { config, key }),
  cloudForgetKey: () => invoke<CloudSettings>("voice_cloud_forget_key"),
};

export const QUALITY_LABEL: Record<CatalogVoice["quality"], string> = { x_low: "Very low", low: "Low", medium: "Medium", high: "High" };

/** Filter the catalogue by a free-text query (language, country, name, id) and quality. */
export function filterCatalog(voices: CatalogVoice[], query: string, quality: CatalogVoice["quality"] | "" = "", installedOnly = false): CatalogVoice[] {
  const q = query.trim().toLowerCase();
  return voices.filter(
    (v) =>
      (!installedOnly || v.installed) &&
      (!quality || v.quality === quality) &&
      (!q || [v.id, v.name, v.language, v.language_name, v.country].some((s) => s.toLowerCase().includes(q))),
  );
}
