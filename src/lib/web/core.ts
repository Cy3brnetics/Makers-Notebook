// Browser stand-in for @tauri-apps/api/core. `invoke` goes to the server's
// command subset, or to the browser-storage backend; serial commands go to
// the WebSerial / WebUSB / WebHID drivers or the server's serial proxy.
import { backend } from "./backend";
import { localInvoke } from "./local";
import { notebookInvoke, stopBrowserCells } from "./notebook";
import { isSerialCmd, serialInvoke } from "./serial";

export class Channel<T> {
  onmessage: (m: T) => void = () => undefined;
}

export function convertFileSrc(p: string): string {
  return p;
}

async function serverInvoke<T>(cmd: string, args: Record<string, unknown>): Promise<T> {
  const r = await fetch(`/api/invoke/${encodeURIComponent(cmd)}`, {
    method: "POST",
    headers: { "content-type": "application/json", "x-mn-csrf": "1" },
    body: JSON.stringify(args),
    credentials: "same-origin",
  });
  if (!r.ok) {
    let msg = `HTTP ${r.status}`;
    try {
      msg = (await r.json()).error ?? msg;
    } catch {
      /* not JSON */
    }
    if (r.status === 401) {
      backend.me = null;
      window.dispatchEvent(new CustomEvent("mn:signed-out"));
    }
    throw msg;
  }
  if ((r.headers.get("content-type") ?? "").startsWith("application/octet-stream")) return (await r.arrayBuffer()) as T;
  return (await r.json()) as T;
}

// The column layout is per device (never synced, ADR 0017): keep it in this browser.
let openRoot: string | null = null;
function workspace(cmd: string, args: Record<string, unknown>): unknown {
  const key = `mn.workspace.${backend.mode}.${openRoot ?? ""}`;
  if (cmd === "workspace_save") localStorage.setItem(key, JSON.stringify(args.layout));
  else return JSON.parse(localStorage.getItem(key) ?? "null");
  return null;
}

export async function invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (cmd.startsWith("nb_")) return notebookInvoke(cmd, args) as Promise<T>;
  if (cmd === "open_project" || cmd === "secure_panic" || cmd === "close_project") stopBrowserCells();
  if (isSerialCmd(cmd)) return serialInvoke(cmd, args) as Promise<T>;
  if (cmd === "workspace_load" || cmd === "workspace_save") return workspace(cmd, args) as T;
  if (cmd === "open_project") openRoot = String(args.path);
  if (backend.mode === "server") return serverInvoke<T>(cmd, args);
  return localInvoke(cmd, args) as Promise<T>;
}
