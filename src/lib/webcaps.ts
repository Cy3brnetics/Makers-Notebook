// What the running build can do. The desktop app can do everything; the
// browser version (docs/browser-support.md) can't run tools that need the
// Rust backend locally, and stand-alone (browser storage) it also lacks the
// Markdown views the server computes.
export type Feature = "markdownViews" | "desktopTools";

let mode: "desktop" | "server" | "local" = import.meta.env.MN_WEB ? "local" : "desktop";
if (import.meta.env.MN_WEB) void import("./web/backend").then(({ backend }) => (mode = backend.mode));

export function can(f: Feature): boolean {
  if (mode === "desktop") return true;
  if (f === "markdownViews") return mode === "server";
  return false;
}
