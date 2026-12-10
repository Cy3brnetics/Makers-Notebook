// Self-upgrade (self-hosting roadmap S5): the store behind the Self-upgrade
// panel. Offered only when the open project is the app's own source and the
// running binary was built from it; everywhere else `upgradeAvailable()` is
// false and nothing here does anything.
//
//   import { upgrade, upgradeAvailable, refreshUpgrade } from "./upgrade.svelte";
//   import SelfUpgrade from "./components/SelfUpgrade.svelte";
//   {#if upgradeAvailable()}<SelfUpgrade />{/if}     // the component also hides itself
//
// `startUpgrade`, `rollbackUpgrade` and `startLive` are for the panel's
// confirmed buttons only. Do not call them from a keymap action, a tool
// handler or a finished agent run: self-upgrade always needs the user's click.
import { inTauri } from "./api";
import { app, errorText, flushAll, saveWorkspace, toast } from "./state.svelte";
import { isBusy, outcomeText } from "./upgrade";
import { onUpgradeLine, onUpgradeLive, onUpgradeState, upgradeApi, type UpgradeRunState, type UpgradeStatus } from "./upgradeapi";

/** Log lines kept in the window. */
const MAX_LOG = 3000;

export const upgrade = $state({
  /** Project root the status belongs to. */
  root: null as string | null,
  /** Last status from the backend; null before the first answer. */
  status: null as UpgradeStatus | null,
  /** The run as the events report it (newer than `status.state` while one is going). */
  run: null as UpgradeRunState | null,
  /** Log of the current or last run. */
  log: [] as string[],
  /** What the panel itself is waiting for. */
  action: null as null | "start" | "switch" | "rollback" | "cancel",
  live: { running: false, log: [] as string[], exit: null as string | null },
  error: null as string | null,
});

/** True when self-upgrade is offered for the open project. Reactive. */
export function upgradeAvailable(): boolean {
  return !!app.project && upgrade.root === app.project.root && upgrade.status?.available === true;
}

/** True while an upgrade or a rollback is under way. Reactive. */
export function upgradeBusy(): boolean {
  return upgrade.action !== null || isBusy(upgrade.run);
}

function push(log: string[], line: string): void {
  log.push(line);
  if (log.length > MAX_LOG) log.splice(0, log.length - MAX_LOG + 200);
}

let listening: Promise<void> | null = null;

/** Subscribe to the backend's events once. */
export function initUpgrade(): Promise<void> {
  if (!inTauri()) return Promise.resolve();
  listening ??= Promise.all([
    onUpgradeState((s) => {
      // A new run starts with an empty log.
      if ((s.phase === "saving" || s.phase === "swapping") && !isBusy(upgrade.run)) upgrade.log = [];
      upgrade.run = s;
    }),
    onUpgradeLine((e) => push(upgrade.log, e.source === "upgrade" ? `== ${e.line}` : `[${e.source}] ${e.line}`)),
    onUpgradeLive((e) => {
      if (e.line !== undefined) push(upgrade.live.log, e.line);
      else if (e.running) upgrade.live.log = [];
      upgrade.live.running = e.running;
      if (e.exit !== undefined) upgrade.live.exit = e.exit;
      if (!e.running) void refreshUpgrade();
    }),
  ]).then(() => undefined);
  return listening;
}

/** Ask the backend whether self-upgrade is offered and where things stand. */
export async function refreshUpgrade(): Promise<void> {
  const root = app.project?.root ?? null;
  if (!inTauri() || !root) {
    Object.assign(upgrade, { root, status: null, run: null, error: null });
    return;
  }
  await initUpgrade();
  try {
    const status = await upgradeApi.status();
    if ((app.project?.root ?? null) !== root) return;
    upgrade.root = root;
    upgrade.status = status;
    upgrade.error = null;
    // Events are newer than a status while a run is going on in this window.
    if (!isBusy(upgrade.run) || !upgrade.action) upgrade.run = status.state;
    if (!upgrade.action && (!upgrade.log.length || !isBusy(status.state))) upgrade.log = status.log;
    if (status.live) {
      upgrade.live.running = status.live.running;
      upgrade.live.exit = status.live.exit;
      if (status.live.log.length >= upgrade.live.log.length) upgrade.live.log = status.live.log;
    }
  } catch (e) {
    upgrade.root = root;
    upgrade.status = null;
    upgrade.error = errorText(e);
  }
}

function report(s: UpgradeRunState): void {
  const o = outcomeText(s);
  if (o) toast(o.text, o.kind === "info" ? "info" : o.kind, o.kind === "error" ? 15000 : 6000);
}

/** Save every editor with unsaved changes; throws when one could not be saved. */
async function saveEverything(): Promise<void> {
  await flushAll();
  const left = Object.keys(app.dirty).filter((id) => app.dirty[+id]).length;
  if (left) throw `${left} file${left === 1 ? "" : "s"} could not be saved`;
}

/**
 * "Rebuild and restart", after the user confirmed in the panel. Saves the
 * editors, builds and self-tests; when the new build passed, saves again (the
 * same flush as on window close, plus the layout) and switches. Resolves when
 * the run ended without a switch: after a successful one this window is gone.
 */
export async function startUpgrade(): Promise<void> {
  if (upgradeBusy() || !upgradeAvailable()) return;
  upgrade.action = "start";
  upgrade.log = [];
  try {
    // The build reads the files on disk.
    await saveEverything();
    let s = await upgradeApi.start();
    upgrade.run = s;
    if (s.phase === "staged") {
      upgrade.action = "switch";
      try {
        await saveEverything();
        await saveWorkspace();
      } catch (e) {
        // Do not leave with unsaved work: give the build up instead.
        await upgradeApi.cancel().catch(() => false);
        throw `${errorText(e)}; the upgrade was cancelled and the previous build restored`;
      }
      s = await upgradeApi.switch();
      upgrade.run = s;
    }
    report(s);
  } catch (e) {
    // Never leave a tested build waiting on disk: give it up.
    if (upgrade.run?.phase === "staged") await upgradeApi.cancel().catch(() => false);
    toast(`Self-upgrade: ${errorText(e)}`, "error", 12000);
  } finally {
    upgrade.action = null;
    await refreshUpgrade();
  }
}

/** Stop the running upgrade. The previous build is put back. */
export async function cancelUpgrade(): Promise<void> {
  const before = upgrade.action;
  try {
    await upgradeApi.cancel();
  } catch (e) {
    toast(errorText(e), "error");
  } finally {
    // The run's own promise (startUpgrade) finishes the bookkeeping.
    if (!before) await refreshUpgrade();
  }
}

/** "Roll back to previous build", after the user confirmed in the panel. */
export async function rollbackUpgrade(): Promise<void> {
  if (upgradeBusy() || !upgradeAvailable()) return;
  upgrade.action = "rollback";
  upgrade.log = [];
  try {
    await saveEverything();
    await saveWorkspace();
    const s = await upgradeApi.rollback();
    upgrade.run = s;
    report(s);
  } catch (e) {
    toast(`Roll back: ${errorText(e)}`, "error", 12000);
  } finally {
    upgrade.action = null;
    await refreshUpgrade();
  }
}

/** Start a live-reload session (`npx tauri dev` unless configured otherwise). */
export async function startLive(): Promise<void> {
  if (!upgradeAvailable() || upgrade.live.running) return;
  try {
    await initUpgrade();
    upgrade.live.log = [];
    upgrade.live.exit = null;
    await upgradeApi.liveStart();
    upgrade.live.running = true;
  } catch (e) {
    toast(`Live reload: ${errorText(e)}`, "error", 10000);
  }
}

export async function stopLive(): Promise<void> {
  await upgradeApi.liveStop().catch(() => false);
}

/** Put back the binaries of a live session that did not end cleanly. */
export async function restoreLive(): Promise<void> {
  try {
    const done = await upgradeApi.liveRestore();
    toast(done ? "The binaries on disk are back as they were before the live session." : "Nothing to put back.", "ok");
  } catch (e) {
    toast(errorText(e), "error", 10000);
  }
  await refreshUpgrade();
}
