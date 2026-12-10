// Why this instance of the app was started (src-tauri/src/upgrade.rs,
// `upgrade_boot`). Set once at mount by upgradeboot.ts. It has no imports so
// state.svelte.ts can read it.
//
// A self-test instance (started by "Rebuild and restart" to try the new
// build) and a live-reload instance open the same project as the main
// window. They load its saved layout but must never write it back.
export type BootModeName = "normal" | "self_test" | "handoff" | "live";

export const bootMode: { mode: BootModeName; persistLayout: boolean } = { mode: "normal", persistLayout: true };
