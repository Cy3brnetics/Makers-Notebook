// Sorting and filtering for Squirrel's tables.

export type Dir = "asc" | "desc";

export function sortRows<T>(rows: T[], key: keyof T & string, dir: Dir): T[] {
  const m = dir === "asc" ? 1 : -1;
  return rows
    .map((r, i) => ({ r, i }))
    .sort((a, b) => {
      const x = a.r[key] as unknown;
      const y = b.r[key] as unknown;
      let c = 0;
      if (typeof x === "number" && typeof y === "number") c = x - y;
      else if (x == null && y != null) c = -1;
      else if (y == null && x != null) c = 1;
      else c = String(x ?? "").localeCompare(String(y ?? ""), undefined, { numeric: true });
      return c * m || a.i - b.i;
    })
    .map((x) => x.r);
}

/** Free text matches any of `fields`; `key:value` tokens match that field (substring, case-insensitive). */
export function filterRows<T>(rows: T[], query: string, fields: (keyof T & string)[]): T[] {
  const tokens = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (!tokens.length) return rows;
  return rows.filter((r) =>
    tokens.every((t) => {
      const kv = t.match(/^([a-z_]+):(.*)$/);
      const rec = r as Record<string, unknown>;
      if (kv && kv[1] in rec) return String(rec[kv[1]] ?? "").toLowerCase().includes(kv[2]);
      return fields.some((f) => String(rec[f] ?? "").toLowerCase().includes(t));
    }),
  );
}

/** Move a keyboard cursor, clamped; -1 when the list is empty. */
export function moveIndex(i: number, delta: number, len: number): number {
  if (len <= 0) return -1;
  return Math.max(0, Math.min(len - 1, i + delta));
}
