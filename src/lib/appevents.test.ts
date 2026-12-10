import { describe, expect, it, vi } from "vitest";
import {
  CALENDAR_REFRESH,
  INVENTORY_CHANGED,
  busRefresh,
  configBaud,
  encodingLabel,
  eolLabel,
  notifyCalendar,
  notifyInventory,
  pickDesktop,
  printerNote,
  progressText,
  triggerNote,
  tryTwice,
  webhookNote,
} from "./appevents";

describe("refresh signals", () => {
  it("dispatches the window events the columns listen for", () => {
    vi.stubGlobal("window", new EventTarget());
    const cal = vi.fn();
    const inv = vi.fn();
    window.addEventListener(CALENDAR_REFRESH, cal);
    window.addEventListener(INVENTORY_CHANGED, inv);
    notifyCalendar();
    notifyInventory();
    notifyInventory();
    expect(cal).toHaveBeenCalledTimes(1);
    expect(inv).toHaveBeenCalledTimes(2);
    expect(CALENDAR_REFRESH).toBe("mn:calendar-refresh");
    expect(INVENTORY_CHANGED).toBe("mn:inventory-changed");
    vi.unstubAllGlobals();
  });

  it("maps bus events to the views they make stale", () => {
    expect(busRefresh({ topic: "on_file_save", source: "editor", payload: { file: "notes/todo.md" } })).toEqual({ calendar: true, inventory: false });
    expect(busRefresh({ topic: "on_file_save", source: "caldav", payload: { file: "calendar" } })).toEqual({ calendar: true, inventory: false });
    expect(busRefresh({ topic: "on_file_save", source: "editor", payload: { file: "src/main.cpp" } })).toEqual({ calendar: false, inventory: false });
    expect(busRefresh({ topic: "on_inventory_stock_change", source: "inventory", payload: {} })).toEqual({ calendar: false, inventory: true });
    expect(busRefresh({ topic: "on_inventory_spool_deduct", source: "inventory" }).inventory).toBe(true);
    expect(busRefresh({ topic: "on_compile_start", source: "arduino" })).toEqual({ calendar: false, inventory: false });
  });
});

describe("event toasts", () => {
  it("reports scheduled trigger runs, not manual ones or notify text twice", () => {
    expect(triggerNote({ name: "Nightly", cause: "manual", ok: true, result: "compiled" })).toBeNull();
    expect(triggerNote({ name: "Nightly", cause: "schedule", ok: true, result: "compiled", action: "compile" })).toEqual({ text: "Nightly: compiled", kind: "info", ms: 4000 });
    expect(triggerNote({ name: "Ping", cause: "schedule", ok: true, result: "hi", action: "notify" })).toBeNull();
    expect(triggerNote({ name: "Nightly", cause: "on_file_save", ok: false, result: "no sketch" })?.kind).toBe("error");
  });

  it("toasts only the end of a print", () => {
    expect(printerNote("Voron", { event: "layer" })).toBeNull();
    expect(printerNote("Voron", { event: "finish", file: "/gcodes/box.gcode", duration_s: 3600 })).toEqual({ text: "Voron: print box.gcode finished in 60 min", kind: "ok", ms: 8000 });
    const err = printerNote("Voron", { event: "error", message: "thermal runaway" });
    expect(err?.kind).toBe("error");
    expect(err?.text).toContain("thermal runaway");
  });

  it("names the failed webhook", () => {
    const n = webhookNote({ url: "https://erp.example/hook", error: "HTTP 500", attempts: 6 });
    expect(n.kind).toBe("error");
    expect(n.text).toContain("https://erp.example/hook");
    expect(n.text).toContain("6 attempts");
  });

  it("formats progress with and without a total", () => {
    expect(progressText(50, 200)).toBe("25%");
    expect(progressText(300, 200)).toBe("100%");
    expect(progressText(3 * 1024 * 1024, null)).toBe("3.0 MB");
    expect(progressText(2048, null)).toBe("2 KB");
  });
});

describe("project settings", () => {
  it("opens a project on its configured desktop when that desktop is free", () => {
    const d = ["/a", null, null, null, null, null, null, null, null];
    expect(pickDesktop(d, 0, "/b", 3)).toBe(2);
    // Already bound somewhere: stays there.
    expect(pickDesktop(["/a", "/b", ...Array(7).fill(null)], 0, "/b", 3)).toBe(1);
    // Configured desktop taken by another project: the current one.
    expect(pickDesktop(["/a", null, "/c", ...Array(6).fill(null)], 1, "/b", 3)).toBe(1);
    // Out of range or missing: the current one.
    expect(pickDesktop(d, 4, "/b", 12)).toBe(4);
    expect(pickDesktop(d, 4, "/b", undefined)).toBe(4);
  });

  it("uses the configured baud for the serial monitor", () => {
    expect(configBaud({ serial: { baud: 9600 } })).toBe(9600);
    expect(configBaud({ serial: {} })).toBe(115200);
    expect(configBaud(null)).toBe(115200);
    expect(configBaud({ serial: { baud: 0 } })).toBe(115200);
  });

  it("labels encodings and line endings for the status bar", () => {
    expect(eolLabel("crlf")).toBe("CRLF");
    expect(eolLabel("lf")).toBe("LF");
    expect(eolLabel("mixed")).toBe("Mixed EOL");
    expect(eolLabel(null)).toBe("");
    expect(encodingLabel("utf-8")).toBe("UTF-8");
    expect(encodingLabel("utf-8-bom")).toBe("UTF-8 BOM");
    expect(encodingLabel("utf-16le")).toBe("UTF-16 LE");
    expect(encodingLabel("latin-1")).toBe("Latin-1");
    expect(encodingLabel(undefined)).toBe("");
  });
});

describe("tryTwice", () => {
  it("retries once and reports the last error", async () => {
    let n = 0;
    expect(await tryTwice(async () => void (n++ === 0 ? (() => { throw "busy"; })() : 0))).toBeNull();
    expect(n).toBe(2);
    const f = vi.fn().mockRejectedValue(new Error("rig gone"));
    expect(await tryTwice(f)).toBe("rig gone");
    expect(f).toHaveBeenCalledTimes(2);
  });
});
