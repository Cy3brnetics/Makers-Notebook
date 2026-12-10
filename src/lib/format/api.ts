// Backend side of the Format menu: which allow-listed tools are installed, and running one.

import { invoke } from "@tauri-apps/api/core";
import type { LanguageId } from "../editor";
import type { FormatAction } from "./index";

let installed: Promise<Set<string>> | null = null;

export const formatApi = {
  /** Installed external formatters (asked once per session; empty in the browser version). */
  tools(): Promise<Set<string>> {
    if (import.meta.env.MN_WEB) return Promise.resolve(new Set());
    installed ??= invoke<string[]>("format_tools").then(
      (l) => new Set(l),
      () => new Set<string>(),
    );
    return installed;
  },
  external: (tool: string, action: FormatAction, language: LanguageId, path: string, text: string) =>
    invoke<string>("format_external", { tool, action, language, path, text }),
};
