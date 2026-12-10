// Small pure helpers that tie backend events and project settings to the UI:
// which column to refresh after a bus event, which toast an event deserves,
// which desktop a project opens on, and the serial monitor's defaults.

/** Window events columns listen for to reload their data. */
export const CALENDAR_REFRESH = "mn:calendar-refresh";
export const INVENTORY_CHANGED = "mn:inventory-changed";

/** Ask an open Calendar column to reload (tasks, CalDAV events, trigger runs). */
export function notifyCalendar(): void {
  window.dispatchEvent(new CustomEvent(CALENDAR_REFRESH));
}

/** Ask an open Inventory column to reload (stock, builds, spools, imports). */
export function notifyInventory(): void {
  window.dispatchEvent(new CustomEvent(INVENTORY_CHANGED));
}

/** Which views a bus event makes stale. */
export function busRefresh(ev: { topic: string; source?: string; payload?: Record<string, unknown> }): { calendar: boolean; inventory: boolean } {
  const file = typeof ev.payload?.file === "string" ? ev.payload.file : "";
  const calendar = (ev.topic === "on_file_save" || ev.topic === "on_file_create") && (ev.source === "caldav" || /\.(md|markdown)$/i.test(file));
  const inventory = ev.topic.startsWith("on_inventory_");
  return { calendar, inventory };
}

export type ToastKind = "info" | "ok" | "error";
export interface Note {
  text: string;
  kind: ToastKind;
  ms: number;
}

/** A `trigger://ran` log line. Manual runs are reported by the button that ran them. */
export function triggerNote(line: { name?: string; cause?: string; ok?: boolean; result?: string; action?: string | null }): Note | null {
  if (line.cause === "manual") return null;
  const name = line.name || "Trigger";
  if (!line.ok) return { text: `${name} failed: ${line.result ?? "unknown error"}`, kind: "error", ms: 10000 };
  // A notify action already shows its own text.
  if (line.action === "notify") return null;
  return { text: `${name}: ${line.result ?? "done"}`, kind: "info", ms: 4000 };
}

/** A `printer://event`: only the end of a print is worth a toast. */
export function printerNote(printer: string, ev: { event?: string; file?: string | null; message?: string; duration_s?: number | null }): Note | null {
  const file = ev.file ? ` ${ev.file.split("/").pop()}` : "";
  if (ev.event === "finish") {
    const mins = ev.duration_s ? ` in ${Math.round(ev.duration_s / 60)} min` : "";
    return { text: `${printer}: print${file} finished${mins}`, kind: "ok", ms: 8000 };
  }
  if (ev.event === "error") return { text: `${printer}: print failed: ${ev.message ?? "unknown error"}`, kind: "error", ms: 15000 };
  return null;
}

/** An `inventory://webhook-failed` event, after all retries. */
export function webhookNote(e: { url: string; error: string; attempts: number }): Note {
  return { text: `Inventory webhook ${e.url} failed after ${e.attempts} attempts: ${e.error}`, kind: "error", ms: 12000 };
}

/** "45%" or "1.2 MB" for a transfer that may not know its size. */
export function progressText(done: number, total: number | null | undefined): string {
  if (total && total > 0) return `${Math.min(100, Math.floor((done / total) * 100))}%`;
  const mb = done / (1024 * 1024);
  return mb >= 1 ? `${mb.toFixed(1)} MB` : `${Math.round(done / 1024)} KB`;
}

/**
 * The desktop (0-based) a project opens on. A project already bound to a
 * desktop stays there; otherwise its `virtual_desktop` setting (1-9) wins
 * when that desktop is free, else it opens on the current one.
 */
export function pickDesktop(desktops: (string | null)[], current: number, root: string, preferred: number | undefined): number {
  const bound = desktops.findIndex((d) => d === root);
  if (bound >= 0) return bound;
  const want = (preferred ?? 0) - 1;
  if (Number.isInteger(want) && want >= 0 && want < desktops.length && desktops[want] == null) return want;
  return current;
}

/** The serial monitor's default baud: the project's `serial.baud`, else 115200. */
export function configBaud(cfg: { serial?: { baud?: number } } | null | undefined): number {
  const b = cfg?.serial?.baud;
  return typeof b === "number" && Number.isFinite(b) && b > 0 ? b : 115200;
}

/** Status-bar text for a line-ending style from the file engine. */
export function eolLabel(style: string | null | undefined): string {
  switch ((style ?? "").toLowerCase()) {
    case "lf":
      return "LF";
    case "crlf":
      return "CRLF";
    case "cr":
      return "CR";
    case "mixed":
      return "Mixed EOL";
    default:
      return "";
  }
}

/** Status-bar text for an encoding id ("utf-8", "utf-8-bom", "utf-16le", ...). */
export function encodingLabel(enc: string | null | undefined): string {
  if (!enc) return "";
  const e = enc.toLowerCase();
  const known: Record<string, string> = { "utf-8": "UTF-8", "utf-8-bom": "UTF-8 BOM", "utf-16le": "UTF-16 LE", "utf-16be": "UTF-16 BE", "utf-32le": "UTF-32 LE", "utf-32be": "UTF-32 BE", "latin-1": "Latin-1" };
  return known[e] ?? enc;
}

/** Run `f`; if it throws, try once more. Returns the last error, or null on success. */
export async function tryTwice(f: () => Promise<unknown>): Promise<string | null> {
  for (let i = 0; i < 2; i++) {
    try {
      await f();
      return null;
    } catch (e) {
      if (i === 1) return typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e);
    }
  }
  return null;
}
