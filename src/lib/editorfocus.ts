// Which editor the user is working in, for the AI: the focused (or last
// focused) editor's path, cursor line and selection, plus the other open
// editors. Sent with chat turns and context previews (mn-context `Focus`).
// Editor columns register a provider; nothing here is reactive.
import type { Focus } from "./aicontrols";

type Provider = () => Focus | null;

const providers = new Map<number, Provider>();
/** Column ids, most recently focused first. */
let order: number[] = [];

export function registerEditor(columnId: number, provider: Provider): void {
  providers.set(columnId, provider);
  if (!order.includes(columnId)) order.push(columnId);
}

export function unregisterEditor(columnId: number): void {
  providers.delete(columnId);
  order = order.filter((id) => id !== columnId);
}

export function noteEditorFocus(columnId: number): void {
  order = [columnId, ...order.filter((id) => id !== columnId)];
}

/** Selections longer than this are cut (the backend reads the file anyway). */
export const MAX_SELECTION = 8000;

/** The most recently focused editor's focus, or null. */
export function currentFocus(): Focus | null {
  for (const id of order) {
    const f = providers.get(id)?.();
    if (f) return { ...f, selection: f.selection ? f.selection.slice(0, MAX_SELECTION) : f.selection ?? null };
  }
  return null;
}

/** Paths of the other open editors, most recent first (at most `max`). */
export function openFiles(max = 12): string[] {
  const out: string[] = [];
  const focus = currentFocus()?.path;
  for (const id of order) {
    const p = providers.get(id)?.()?.path;
    if (p && p !== focus && !out.includes(p)) out.push(p);
    if (out.length >= max) break;
  }
  return out;
}

/** Test hook. */
export function _resetEditorFocus(): void {
  providers.clear();
  order = [];
}
