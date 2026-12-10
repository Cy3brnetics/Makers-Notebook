// The plans/<id>.md Markdown mirror: switch it on or off, see whether a
// plan's file was edited by hand, and take those edits in.
import { invoke } from "@tauri-apps/api/core";

export type MirrorStatus =
  | { kind: "off" }
  | { kind: "unchanged" }
  | { kind: "written"; path: string }
  | { kind: "conflict"; path: string }
  | { kind: "missing"; path: string };

export const mirrorApi = {
  status: (id?: string) => invoke<{ enabled: boolean; status: MirrorStatus | null }>("plans_mirror_status", id ? { id } : {}),
  set: (on: boolean) => invoke<{ enabled: boolean; written: { id: string; status: MirrorStatus }[] }>("plans_mirror_set", { on }),
  importChanges: (id: string) => invoke<{ imported: boolean; status: MirrorStatus }>("plans_mirror_import", { id }),
};

/** One line for the plans panel. */
export function mirrorText(s: MirrorStatus | null | undefined): string {
  switch (s?.kind) {
    case "unchanged":
    case "written":
      return "The file matches the plan.";
    case "conflict":
      return `${s.path} was edited outside the app, so the app leaves it alone. Import the edits, or delete the file to have the app write it again.`;
    case "missing":
      return `${s.path} is missing; the next change writes it again.`;
    default:
      return "Off: the plan lives only in the project database.";
  }
}

/** Whether "Import changes" has something to take in. */
export const canImport = (s: MirrorStatus | null | undefined): boolean => s?.kind === "conflict";
