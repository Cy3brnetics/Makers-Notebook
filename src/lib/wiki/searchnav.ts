// Cross-project search results: grouped by project/source (in rank order of
// each group's best hit) with keyboard navigation over the flat list.
import type { Hit } from "./types";

export interface HitGroup {
  key: string;
  label: string;
  kind: "page" | "zim";
  hits: Hit[];
}

export function groupHits(hits: Hit[]): HitGroup[] {
  const order: HitGroup[] = [];
  const byKey = new Map<string, HitGroup>();
  for (const h of hits) {
    const key = h.kind === "zim" ? `zim:${h.source}` : `${h.project ?? ""}|${h.source}`;
    let g = byKey.get(key);
    if (!g) {
      const label = h.kind === "zim" ? `${h.source_name} (offline)` : h.project && h.project !== h.source_name ? `${h.project} · ${h.source_name}` : h.source_name;
      g = { key, label, kind: h.kind, hits: [] };
      byKey.set(key, g);
      order.push(g);
    }
    g.hits.push(h);
  }
  return order;
}

/** Hits in display order (group by group). */
export function flatten(groups: HitGroup[]): Hit[] {
  return groups.flatMap((g) => g.hits);
}

/** Next selection index for an arrow/page key, clamped (no wrap past the ends). */
export function move(index: number, key: string, length: number, page = 8): number {
  if (length === 0) return -1;
  const i = index < 0 ? -1 : index;
  switch (key) {
    case "ArrowDown":
      return Math.min(length - 1, i + 1);
    case "ArrowUp":
      return Math.max(0, i - 1);
    case "PageDown":
      return Math.min(length - 1, i + page);
    case "PageUp":
      return Math.max(0, i - page);
    case "Home":
      return 0;
    case "End":
      return length - 1;
    default:
      return Math.max(0, Math.min(i, length - 1));
  }
}

/** Highlight query terms in plain text: returns segments with `hit` flags. */
export function highlight(text: string, query: string): { text: string; hit: boolean }[] {
  const terms = query
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .filter((t) => t.length >= 2);
  if (!terms.length || !text) return [{ text, hit: false }];
  const re = new RegExp(`(${terms.map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|")})`, "gi");
  const out: { text: string; hit: boolean }[] = [];
  let last = 0;
  for (const m of text.matchAll(re)) {
    const at = m.index ?? 0;
    if (at > last) out.push({ text: text.slice(last, at), hit: false });
    out.push({ text: m[0], hit: true });
    last = at + m[0].length;
  }
  if (last < text.length) out.push({ text: text.slice(last), hit: false });
  return out;
}
