// Engine events → which tabs to refresh; alerts → toasts; state → tone.
import type { Alert } from "./types";

export type Tab = "containers" | "stacks" | "images" | "volumes" | "networks";

const QUIET = /^(exec_|top|attach|resize|health_status)/;

export function refreshFor(ev: { type: string; action: string }): Tab[] {
  if (QUIET.test(ev.action)) return [];
  switch (ev.type) {
    case "container":
      return ["containers", "stacks"];
    case "image":
      return ["images"];
    case "volume":
      return ["volumes"];
    case "network":
      return ["networks"];
    default:
      return [];
  }
}

export function alertToast(a: Pick<Alert, "host" | "container" | "kind" | "severity" | "message">): { text: string; kind: "info" | "error" } {
  return { text: `Squirrel · ${a.host}: ${a.message}`, kind: a.severity === "info" ? "info" : "error" };
}

export type Tone = "ok" | "bad" | "warn" | "dim";

export function stateTone(state: string, health: string | null | undefined): Tone {
  if (health === "unhealthy" || state === "dead") return "bad";
  if (state === "running") return "ok";
  if (state === "paused" || state === "restarting" || state === "created" || state === "removing") return "warn";
  return "dim";
}

/** A connect error caused by the Remote Lab key vault being locked (the column then asks to unlock it). */
export function isVaultLocked(msg?: string | null): boolean {
  return !!msg && /key vault is locked/i.test(msg);
}
