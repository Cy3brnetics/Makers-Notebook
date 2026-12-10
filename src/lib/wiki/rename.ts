// Rename / promote dry-run preview logic: the new path from a typed name,
// grouping a plan's edits by project and source, and in-line diff segments.
import type { FileEdit, LineChange, Plan } from "./types";

/** Error text for a page name, or null when it is fine. */
export function validateName(name: string): string | null {
  const n = name.trim();
  if (!n) return "Enter a name";
  if (/[\\:*?"<>|#^[\]]/.test(n.replace(/\//g, ""))) return "Names cannot contain \\ : * ? \" < > | # ^ [ ]";
  if (n.split("/").some((s) => s === ".." || s === ".")) return "Use a path inside the wiki";
  if (n.startsWith("/")) return "Use a path inside the wiki";
  return null;
}

/**
 * New page path from what the user typed: a bare name keeps the page's
 * folder; a name with `/` is a path from the wiki root. GitHub-style wikis
 * use hyphens for spaces.
 */
export function targetPath(fromPath: string, typed: string, githubStyle: boolean): string {
  let t = typed.trim().replace(/\\/g, "/").replace(/^\.\//, "");
  if (!t.toLowerCase().endsWith(".md")) t = `${t}.md`;
  const fix = (seg: string) => (githubStyle ? seg.replace(/ /g, "-") : seg);
  if (t.includes("/")) return t.split("/").map((s, i, a) => (i === a.length - 1 ? fix(s) : s)).join("/");
  const dir = fromPath.includes("/") ? fromPath.slice(0, fromPath.lastIndexOf("/") + 1) : "";
  return `${dir}${fix(t)}`;
}

export interface DiffGroup {
  key: string;
  project: string | null;
  source: string;
  sourceName: string;
  blocked: boolean;
  files: FileEdit[];
  links: number;
}

export interface PlanSummary {
  groups: DiffGroup[];
  files: number;
  links: number;
  blockedFiles: number;
  blockedLinks: number;
  projects: number;
  /** The plan writes anything at all. */
  canApply: boolean;
  /** Sources outside the one being renamed that will be edited. */
  crossSource: boolean;
}

/** Group edits by project → source; applied groups first, blocked last. */
export function summarize(plan: Plan): PlanSummary {
  const map = new Map<string, DiffGroup>();
  const add = (e: FileEdit, blocked: boolean) => {
    const key = `${blocked ? "1" : "0"}|${e.project ?? ""}|${e.source}`;
    let g = map.get(key);
    if (!g) map.set(key, (g = { key, project: e.project, source: e.source, sourceName: e.source_name, blocked, files: [], links: 0 }));
    g.files.push(e);
    g.links += e.links;
  };
  plan.edits.forEach((e) => add(e, false));
  plan.blocked.forEach((e) => add(e, true));
  const groups = [...map.values()].sort((a, b) => Number(a.blocked) - Number(b.blocked) || (a.project ?? "").localeCompare(b.project ?? "") || a.sourceName.localeCompare(b.sourceName));
  for (const g of groups) g.files.sort((a, b) => a.path.localeCompare(b.path));
  const fromSources = new Set([...plan.moves.map((m) => m.from.source), ...plan.moves.map((m) => m.to.source)]);
  return {
    groups,
    files: plan.edits.length,
    links: plan.edits.reduce((n, e) => n + e.links, 0),
    blockedFiles: plan.blocked.length,
    blockedLinks: plan.blocked.reduce((n, e) => n + e.links, 0),
    projects: new Set([...plan.edits, ...plan.blocked].map((e) => e.project ?? e.source)).size,
    canApply: plan.moves.length + plan.creates.length + plan.edits.length > 0,
    crossSource: plan.edits.some((e) => !fromSources.has(e.source)),
  };
}

export interface Segment {
  text: string;
  kind: "same" | "del" | "add";
}

/** Split a changed line into common prefix, removed middle, added middle, common suffix. */
export function diffSegments(c: LineChange): { before: Segment[]; after: Segment[] } {
  const a = c.before;
  const b = c.after;
  let p = 0;
  while (p < a.length && p < b.length && a[p] === b[p]) p++;
  let s = 0;
  while (s < a.length - p && s < b.length - p && a[a.length - 1 - s] === b[b.length - 1 - s]) s++;
  const pre = a.slice(0, p);
  const suf = a.slice(a.length - s);
  const seg = (mid: string, kind: "del" | "add"): Segment[] => [
    ...(pre ? [{ text: pre, kind: "same" as const }] : []),
    ...(mid ? [{ text: mid, kind }] : []),
    ...(suf ? [{ text: suf, kind: "same" as const }] : []),
  ];
  return { before: seg(a.slice(p, a.length - s), "del"), after: seg(b.slice(p, b.length - s), "add") };
}
