// Pure helpers for Settings -> Providers instances.
import type { AgentRef, ProviderInstanceConfig } from "./types";

/** The built-in instances: their ids are the kind keys. */
export const DEFAULT_INSTANCE_IDS = ["codex", "claude-code", "antigravity"];

/** A unique instance id from the display name (`Claude Work` -> `claude-work`), else the kind. */
export function instanceId(label: string, kind: string, taken: string[]): string {
  const slug = label.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 60);
  const base = slug || kind;
  let id = base;
  let n = 2;
  while (taken.includes(id)) id = `${base}-${n++}`;
  return id;
}

/** How chat, roles and plans name this instance. */
export function instanceRef(inst: ProviderInstanceConfig): AgentRef {
  if (inst.kind !== "custom" && DEFAULT_INSTANCE_IDS.includes(inst.id) && inst.id === inst.kind) return inst.kind;
  return `${inst.kind}@${inst.id}`;
}
