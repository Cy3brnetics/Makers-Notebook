// Argument objects for `invoke`.
//
// Tauri maps a Rust command's snake_case parameter names to camelCase keys by
// default (`group_by` ↔ `groupBy`), unless the command says
// `rename_all = "snake_case"`. The wrappers for the plan, fleet and AI-control
// commands send both spellings of every multi-word top-level key, so they work
// whichever convention a command uses. Nested values are left alone: serde
// field names inside a struct argument are not renamed.

const camel = (k: string): string => k.replace(/_([a-z0-9])/g, (_, c: string) => c.toUpperCase());

/** `{ group_by: x }` → `{ group_by: x, groupBy: x }`. `undefined` values are dropped. */
export function tauriArgs(args: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(args)) {
    if (v === undefined) continue;
    out[k] = v;
    const c = camel(k);
    if (c !== k) out[c] = v;
  }
  return out;
}
