// What the interface does at start for self-upgrade (self-hosting roadmap S5).
//
// Normally: open the last project, nothing else. But this instance may have
// been started by another one:
// - as a self-test of a new build ("Rebuild and restart"): open the project
//   it names, report, and the backend exits;
// - as the new build taking over: report healthy, so the old window closes;
// - as the window of a live-reload session: open the project it names.
// A self-test or live instance never writes the project's saved layout.
import { api, inTauri } from "./api";
import { bootMode } from "./bootmode";
import { app, openProject, toast } from "./state.svelte";
import { upgradeApi, type BootReport, type BootView } from "./upgradeapi";

/** Uncaught errors since the module loaded; reported with the self-test as warnings. */
const errors: string[] = [];
function note(text: string): void {
  if (errors.length < 20) errors.push(text.slice(0, 500));
}
if (typeof window !== "undefined") {
  window.addEventListener("error", (e) => note(`error: ${e.message}${e.filename ? ` (${e.filename.split("/").pop()}:${e.lineno})` : ""}`));
  window.addEventListener("unhandledrejection", (e) => note(`unhandled rejection: ${e.reason instanceof Error ? e.reason.message : String(e.reason)}`));
}

const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));

/** What the interface can say about itself right now. */
export async function collectReport(): Promise<BootReport> {
  const report: BootReport = { mounted: !!document.querySelector(".shell"), project: app.project?.root ?? null, round_trip: false, entries: 0, errors: [] };
  try {
    if (app.project) report.entries = (await api.listDir("")).length;
    else await api.appInfo();
    report.round_trip = true;
  } catch (e) {
    note(`backend: ${String(e)}`);
  }
  report.errors = [...errors];
  return report;
}

/**
 * Open the project this instance should show (`last`: the one remembered
 * from the previous session) and, when another instance waits for it, report.
 * Called once from App.svelte's mount.
 */
export async function bootOpen(last: string | null): Promise<void> {
  let boot: BootView | null = null;
  // Hold the start screen back while asking whether there is a project to reopen.
  if (last) app.booting = true;
  if (inTauri()) boot = await upgradeApi.boot().catch(() => null);
  app.booting = false;
  if (boot) {
    bootMode.mode = boot.mode;
    bootMode.persistLayout = boot.persist_layout;
  }
  const target = boot?.project ?? last;
  if (target) {
    app.booting = true;
    try {
      await openProject(target);
    } finally {
      app.booting = false;
    }
  }
  if (!boot || boot.mode === "normal" || boot.mode === "live") return;
  // Let the restored columns mount, so a component that throws is seen.
  await sleep(boot.mode === "self_test" ? 1200 : 400);
  const result = await upgradeApi.bootReport(await collectReport()).catch(() => null);
  if (boot.mode === "handoff") {
    if (result?.ok) toast("Now running the new build. The previous one is kept: Checks → Self-upgrade → Roll back.", "ok", 9000);
    else toast(`This build reported itself unhealthy${result?.error ? `: ${result.error}` : ""}. The previous window will restore the old build.`, "error", 15000);
  }
}
