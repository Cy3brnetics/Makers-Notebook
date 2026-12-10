// The background service (mn-daemon) as the manager panel shows it: its
// status, the items waiting for the user, and the closed-window workers.
import { invoke } from "@tauri-apps/api/core";

export type PendingWhat =
  | { type: "edit"; path: string; content: string; append: boolean }
  | { type: "flow_wait"; flow_path: string; flow_id: string; run_id: string }
  | { type: "tool"; name: string; args: unknown }
  | { type: "message"; channel: string; recipient: string; text: string };
export interface PendingItem {
  n: number;
  project: string;
  what: PendingWhat;
  summary: string;
  origin: string;
  created_ms: number;
  status: "waiting" | "approved" | "denied" | "applied" | "failed";
  result: string | null;
  decided_ms: number | null;
}
export interface ClosedWorker { id: string; label: string; ok: boolean; note: string }
export interface DaemonStatus {
  running: boolean;
  embedded: boolean;
  status: {
    version: string;
    pid: number;
    started_ms: number;
    autonomy: string;
    pending: number;
    manager: { plugged_in: boolean; ticks: number };
    workers?: ClosedWorker[];
  } | null;
}
export interface DaemonSettings { closed_workers: string[]; closed_autonomy: string; choices: string[] }

export const daemonApi = {
  status: () => invoke<DaemonStatus>("daemon_status"),
  pending: () => invoke<PendingItem[]>("daemon_pending"),
  decide: (n: number, approve: boolean) => invoke<{ ok: boolean; message?: string }>("daemon_decide", { n, approve }),
  settings: () => invoke<DaemonSettings>("daemon_settings"),
  workersSet: (workers: string[]) => invoke<{ closed_workers: string[] }>("daemon_workers_set", { workers }),
};

/** Items still waiting for a decision, newest first. */
export function waitingItems(all: PendingItem[]): PendingItem[] {
  return all.filter((i) => i.status === "waiting").sort((a, b) => b.created_ms - a.created_ms);
}

/** One line on what approving the item does. */
export function pendingDetail(i: PendingItem): string {
  const w = i.what;
  switch (w.type) {
    case "edit":
      return `${w.append ? "Append to" : "Write"} ${w.path}`;
    case "message":
      return `Send ${w.channel === "email" ? "an email" : `a ${w.channel} message`} to ${w.recipient}`;
    case "flow_wait":
      return `Continue flow ${w.flow_id}`;
    case "tool":
      return `Run ${w.name} in the app`;
  }
}
