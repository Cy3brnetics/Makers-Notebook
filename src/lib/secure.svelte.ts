// Vault and encrypted-note UI state (Svelte 5 runes).
import { api } from "./api";
import { app, errorText, savers, toast } from "./state.svelte";
import { IDLE_MINUTES_DEFAULT, loadIdleMinutes, removeColumns } from "./secure";

export type Scope = "notes" | "vault";

export const secure = $state({
  notes: { configured: false, unlocked: false },
  vault: { configured: false, unlocked: false },
  idleMinutes: IDLE_MINUTES_DEFAULT,
  /** Open passphrase prompt, if any. */
  prompt: null as null | { scope: Scope; resolve: (ok: boolean) => void },
  /** Column ids holding decrypted note text. Closed on lock. */
  editors: [] as number[],
});

export async function refreshSecure(): Promise<void> {
  try {
    const s = await api.secureStatus();
    secure.notes = s.notes;
    secure.vault = s.vault;
    secure.idleMinutes = s.idle_minutes;
  } catch {
    /* no project or no backend */
  }
}

/** Push the saved idle setting to the backend (call once at startup). */
export async function applyIdleSetting(): Promise<void> {
  const m = loadIdleMinutes();
  await api.secureSetIdle(m).catch(() => undefined);
  await refreshSecure();
}

export async function setIdleMinutes(m: number): Promise<void> {
  await api.secureSetIdle(m);
  localStorage.setItem("mn.secure.idle.v1", String(m));
  await refreshSecure();
}

/** Ask for the passphrase (or run first-time setup). Resolves true once unlocked. */
export function promptSecure(scope: Scope): Promise<boolean> {
  return new Promise((resolve) => {
    secure.prompt?.resolve(false);
    secure.prompt = { scope, resolve };
  });
}

export function registerDecrypted(id: number): void {
  if (!secure.editors.includes(id)) secure.editors.push(id);
}

export function unregisterDecrypted(id: number): void {
  secure.editors = secure.editors.filter((x) => x !== id);
}

/** Close every editor that holds decrypted text. Keys must already be gone. */
export function closeDecryptedEditors(): void {
  const ids = new Set(secure.editors);
  if (!ids.size) return;
  for (const id of ids) {
    savers.delete(id);
    delete app.dirty[id];
  }
  app.columns = removeColumns(app.columns, ids);
  app.dock.tabs = app.dock.tabs.filter((t) => !(t.kind === "column" && ids.has(t.column.id)));
  if (!app.dock.tabs.some((t) => t.id === app.dock.active)) app.dock.active = app.dock.tabs[app.dock.tabs.length - 1]?.id ?? 0;
  if (!app.dock.tabs.length) app.dock.mode = "hidden";
  secure.editors = [];
  app.focused = Math.max(0, Math.min(app.focused, app.columns.length - 1));
}

/** Called when the backend has locked (idle timer or panic). */
export function onLocked(reason: string): void {
  secure.notes.unlocked = false;
  secure.vault.unlocked = false;
  const had = secure.editors.length > 0;
  closeDecryptedEditors();
  if (reason === "idle") toast(had ? "Locked after inactivity: decrypted notes were closed." : "Locked after inactivity.", "info");
}

/** Panic switch: zero the keys first, then drop every decrypted editor. */
export async function panicLock(): Promise<void> {
  try {
    await api.securePanic();
  } catch (e) {
    toast(`Panic lock failed: ${errorText(e)}`, "error");
  }
  onLocked("panic");
  if (app.project) toast("Locked. All keys were cleared and decrypted notes closed.", "ok");
}

export async function lockNotes(): Promise<void> {
  await api.secureLock("notes");
  onLocked("manual");
  toast("Notes locked.", "ok", 1500);
}
