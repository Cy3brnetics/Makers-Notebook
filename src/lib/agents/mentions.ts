// @mentions in the chat input: parsing (mirrors mn_agents::mentions) and the
// autocomplete menu logic. The vocabulary comes from `agents_mentions`; the
// default below is the same list, for the browser build and tests.
import type { MentionName, MentionTarget, RoleKey } from "./types";

const agent = (value: string): MentionTarget => ({ type: "agent", value });
const role = (value: RoleKey): MentionTarget => ({ type: "role", value });

export const DEFAULT_VOCABULARY: MentionName[] = [
  { name: "claude", target: agent("claude-code"), label: "Claude Code" },
  { name: "claude-code", target: agent("claude-code"), label: "Claude Code" },
  { name: "cc", target: agent("claude-code"), label: "Claude Code" },
  { name: "gemini", target: agent("antigravity"), label: "Antigravity (Gemini)" },
  { name: "antigravity", target: agent("antigravity"), label: "Antigravity" },
  { name: "agy", target: agent("antigravity"), label: "Antigravity" },
  { name: "codex", target: agent("codex"), label: "Codex" },
  { name: "openai", target: agent("codex"), label: "Codex" },
  { name: "local", target: agent("model:@local"), label: "Best local model" },
  { name: "small", target: agent("model:@local-small"), label: "Fastest local model" },
  { name: "cluster", target: agent("model:@cluster"), label: "Your cluster" },
  { name: "cloud", target: agent("model:@cloud"), label: "Best cloud model" },
  { name: "chat", target: role("chat"), label: "Chat" },
  { name: "planner", target: role("planner"), label: "Planner" },
  { name: "coder", target: role("coder"), label: "Coder" },
  { name: "reviewer", target: role("reviewer"), label: "Reviewer" },
  { name: "researcher", target: role("researcher"), label: "Researcher" },
  { name: "tester", target: role("tester"), label: "Tester" },
  { name: "cad", target: role("cad"), label: "CAD" },
  { name: "writer", target: role("writer"), label: "Writer" },
  { name: "autocomplete", target: role("autocomplete"), label: "Autocomplete" },
  { name: "quick", target: role("quick"), label: "Quick" },
  { name: "vision", target: role("vision"), label: "Vision" },
  { name: "embeddings", target: role("embeddings"), label: "Embeddings" },
];

/** Roles that make sense to @mention in a chat turn (not autocomplete/embeddings). */
const NOT_MENTIONABLE = new Set(["autocomplete", "embeddings"]);

export interface ActiveMention {
  /** Index of the `@`. */
  start: number;
  /** Text typed after `@` up to the caret. */
  query: string;
}

const NAME_CHAR = /[A-Za-z0-9._:/\-[\]]/;
const BOUNDARY = /[\s([{"',]/;

/** Byte-free (UTF-16) ranges covered by inline code or fences. */
function codeRanges(text: string): [number, number][] {
  const out: [number, number][] = [];
  let i = 0;
  while (i < text.length) {
    if (text[i] !== "`") {
      i++;
      continue;
    }
    let n = 0;
    while (text[i + n] === "`") n++;
    const fence = "`".repeat(n);
    const j = text.indexOf(fence, i + n);
    if (j >= 0) {
      out.push([i, j + n]);
      i = j + n;
    } else if (n >= 3) {
      out.push([i, text.length]);
      break;
    } else i += n;
  }
  return out;
}

function inCode(ranges: [number, number][], p: number): boolean {
  return ranges.some(([a, b]) => p >= a && p < b);
}

/** The mention being typed at `caret`, if any (for the menu). */
export function activeMention(text: string, caret: number): ActiveMention | null {
  let i = caret - 1;
  while (i >= 0 && NAME_CHAR.test(text[i])) i--;
  if (i < 0 || text[i] !== "@") return null;
  if (i > 0 && !BOUNDARY.test(text[i - 1])) return null;
  if (inCode(codeRanges(text), i)) return null;
  return { start: i, query: text.slice(i + 1, caret) };
}

/** Menu items for a query: prefix matches, shortest first, then label matches. */
export function mentionItems(query: string, vocabulary: MentionName[] = DEFAULT_VOCABULARY, limit = 8): MentionName[] {
  const q = query.toLowerCase();
  const usable = vocabulary.filter((v) => !(v.target.type === "role" && NOT_MENTIONABLE.has(v.target.value)));
  const prefix = usable.filter((v) => v.name.startsWith(q)).sort((a, b) => a.name.length - b.name.length || a.name.localeCompare(b.name));
  const byLabel = q ? usable.filter((v) => !v.name.startsWith(q) && v.label.toLowerCase().includes(q)) : [];
  // One entry per target: aliases of the same agent collapse to the shortest name.
  const seen = new Set<string>();
  const out: MentionName[] = [];
  for (const v of [...prefix, ...byLabel]) {
    const key = `${v.target.type}:${v.target.value}`;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(v);
    if (out.length >= limit) break;
  }
  return out;
}

/** Replace the active mention with `@name ` and return the new text and caret. */
export function applyMention(text: string, active: ActiveMention, caret: number, item: MentionName): { text: string; caret: number } {
  const insert = `@${item.name} `;
  const after = text.slice(caret).replace(/^[A-Za-z0-9._:/\-[\]]*/, "");
  const next = text.slice(0, active.start) + insert + after.replace(/^ /, "");
  return { text: next, caret: active.start + insert.length };
}

export interface ParsedMention {
  target: MentionTarget;
  start: number;
  end: number;
  raw: string;
}

function lookup(name: string, vocabulary: MentionName[]): MentionTarget | null {
  const lower = name.toLowerCase();
  const colon = lower.indexOf(":");
  const head = colon > 0 ? lower.slice(0, colon) : lower;
  const model = colon > 0 ? name.slice(colon + 1) : "";
  const v = vocabulary.find((x) => x.name === head);
  if (!v) return null;
  if (!model) return v.target;
  if (v.target.type !== "agent" || v.target.value.startsWith("model:")) return null;
  if (model.startsWith("-") || !/^[A-Za-z0-9\-_.:[\]@/]{1,80}$/.test(model)) return null;
  return { type: "agent", value: `${v.target.value}:${model}` };
}

/** Mentions in a finished message (the backend parses again; this is for highlighting). */
export function parseMentions(text: string, vocabulary: MentionName[] = DEFAULT_VOCABULARY): ParsedMention[] {
  const code = codeRanges(text);
  const out: ParsedMention[] = [];
  for (let i = 0; i < text.length; i++) {
    if (text[i] !== "@" || (i > 0 && !BOUNDARY.test(text[i - 1])) || inCode(code, i)) continue;
    let j = i + 1;
    while (j < text.length && NAME_CHAR.test(text[j])) j++;
    const name = text.slice(i + 1, j).replace(/[.:/\]\-_]+$/, "");
    if (!name) continue;
    const target = lookup(name, vocabulary);
    if (!target) continue;
    const end = i + 1 + name.length;
    out.push({ target, start: i, end, raw: text.slice(i, end) });
    i = end - 1;
  }
  return out;
}
