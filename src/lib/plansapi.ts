// Typed wrappers for the shared human/AI plans (crate mn-workflow, commands
// `plans_*` in src-tauri). One source of truth: the plan database. The kanban,
// mind-map and whiteboard views read projections of it and send edits back;
// every edit goes through the same permission checks (`Plan::apply`).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { tauriArgs } from "./tauriargs";

export type Owner = "ai" | "human" | "both";
export type Actor = "ai" | "human";
export type PlanStatus = "draft" | "active" | "paused" | "done" | "abandoned";
/** serde of `State`: unit variants are strings, `Blocked` carries its reason. */
export type StepState = "todo" | "doing" | "done" | "skipped" | { blocked: { reason: string } };
export type StateName = "todo" | "doing" | "blocked" | "done" | "skipped";
export type EdgeKind = "depends_on" | "blocks" | "relates" | "parent";
export type GroupBy = "state" | "owner" | "tag";
/** `goal`, `s3` (step 3) or `b7` (board item 7). */
export type NodeId = string;

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Step {
  n: number;
  title: string;
  who: Owner;
  state: StepState;
  after: number[];
  tools: string[];
  ctx: string[];
  check: string | null;
  risk: string | null;
  needs: string[];
  done_when: string | null;
  notes: string[];
  result: string | null;
  parent: number | null;
  pos: Rect | null;
}

export interface LogEntry {
  at: string;
  actor: Actor;
  text: string;
}

export interface Question {
  id: number;
  from: Actor;
  to: Actor;
  step: number | null;
  text: string;
  answer: string | null;
}

export interface BoardItem {
  id: number;
  kind: "sticky" | "text" | "stroke" | "image" | "link" | "frame";
  text: string;
  data: unknown;
  rect: Rect;
  z: number;
  color: string | null;
  group: number | null;
}

export interface Plan {
  id: string;
  title: string;
  goal: string;
  status: PlanStatus;
  created: string | null;
  steps: Step[];
  log: LogEntry[];
  questions: Question[];
  links: { from: NodeId; to: NodeId; label: string }[];
  board: BoardItem[];
}

/** `plans_list` row (src-tauri/src/plans.rs `PlanSummary`). The optional fields come from mn-workflow's own summary. */
export interface PlanSummary {
  id: string;
  goal: string;
  status: PlanStatus;
  /** Done or skipped, 0–100. */
  progress?: number;
  title?: string;
  steps?: number;
  finished?: number;
}

/** Progress of a summary in percent, from whichever fields are present. */
export function summaryPercent(p: PlanSummary): number {
  if (typeof p.progress === "number") return p.progress;
  return p.steps ? Math.round(((p.finished ?? 0) * 100) / p.steps) : 0;
}

export type Readiness =
  | { kind: "ready" }
  | { kind: "in_progress" }
  | { kind: "waiting_on_steps"; steps: number[]; on: Owner[] }
  | { kind: "other_side"; owner: Owner }
  | { kind: "blocked"; reason: string };

export interface StepRef {
  n: number;
  title: string;
  who: Owner;
  state: string;
  readiness: Readiness;
  line: string;
}

export interface Counts {
  todo: number;
  doing: number;
  blocked: number;
  done: number;
  skipped: number;
}

export interface Progress {
  all: Counts;
  ai: Counts;
  human: Counts;
  both: Counts;
  percent: number;
  ready_for_ai: number[];
  ready_for_human: number[];
  bottleneck: Owner | null;
  bottleneck_reason: string;
}

export interface Problem {
  level: "error" | "warning";
  code: string;
  step: number | null;
  message: string;
}

/** What the side panel shows for one plan (normalised from `plans_get`). */
export interface PlanDetail {
  plan: Plan;
  /** Steps waiting on the human. */
  next_human: StepRef[];
  /** Steps the AI can do now. */
  next_ai: StepRef[];
  progress: Progress | null;
  problems: Problem[];
}

// ---- views

export interface Card {
  id: string;
  n: number;
  title: string;
  who: Owner;
  state: string;
  tags: string[];
  ready: boolean;
  waiting: string | null;
  blocked_reason: string | null;
  risk: string | null;
}

export interface BoardColumn {
  id: string;
  title: string;
  cards: Card[];
}

export interface Board {
  group_by: GroupBy;
  columns: BoardColumn[];
}

/** A card drag: card `n` from column `from` to `to`, at `index` among the target's other cards. */
export interface CardMove {
  n: number;
  from?: string | null;
  to: string;
  index: number;
}

export interface MindNode {
  id: string;
  title: string;
  who: Owner | null;
  state: string | null;
  side: "left" | "right" | null;
  depth: number;
  order: number;
  /** Hint: the whole branch is finished. */
  collapsed: boolean;
  children: MindNode[];
}

export interface MindTree {
  root: MindNode;
}

export type MindEdit =
  | { edit: "add_child"; parent: string; title: string }
  | { edit: "rename"; id: string; title: string }
  | { edit: "move"; id: string; parent: string; index: number }
  | { edit: "remove"; id: string };

export interface CanvasNode {
  id: NodeId;
  kind: "step" | "sticky" | "text" | "stroke" | "image" | "link" | "frame";
  text: string;
  rect: Rect;
  z: number;
  color: string | null;
  group: NodeId | null;
  auto: boolean;
  who: Owner | null;
  state: string | null;
  data: unknown;
}

export interface CanvasEdge {
  from: NodeId;
  to: NodeId;
  kind: EdgeKind;
  label: string;
}

export interface Canvas {
  nodes: CanvasNode[];
  edges: CanvasEdge[];
}

export type CanvasEdit =
  | { edit: "move"; id: NodeId; x: number; y: number }
  | { edit: "resize"; id: NodeId; w: number; h: number }
  | { edit: "connect"; from: NodeId; to: NodeId; kind?: EdgeKind | null; label?: string }
  | { edit: "disconnect"; from: NodeId; to: NodeId }
  | { edit: "add_sticky"; x: number; y: number; text: string; color?: string | null }
  | { edit: "draw"; points: [number, number][]; color?: string | null; width?: number | null }
  | { edit: "add_link"; x: number; y: number; url: string }
  | { edit: "add_image"; x: number; y: number; w: number; h: number; src: string }
  | { edit: "group"; ids: NodeId[]; title: string }
  | { edit: "edit_text"; id: NodeId; text: string }
  | { edit: "delete"; id: NodeId };

/** One plan op (`mn_workflow::Op`, tagged by `op`). Only the shapes the UI sends are spelled out. */
export type Op =
  | { op: "add_step"; title: string; who?: Owner; after?: number[]; parent?: number; risk?: string }
  | { op: "edit_step"; n: number; title?: string; note?: string; done_when?: string }
  | { op: "set_state"; n: number; state: StateName; reason?: string; result?: string }
  | { op: "assign"; n: number; to: Owner; reason?: string }
  | { op: "add_log"; text: string; step?: number }
  | { op: "answer"; id: number; text: string }
  | { op: "remove_step"; n: number }
  | { op: "set_plan"; title?: string; goal?: string; status?: PlanStatus }
  | { op: string; [k: string]: unknown };

export interface Change {
  seq: number;
  plan: string;
  at: string;
  actor: Actor;
  /** The op as JSON; also `{op:"create"}`, `{op:"undo", of}`, `{op:"batch", ops}`. */
  op: { op?: string; [k: string]: unknown };
  undone: boolean;
}

/** Writes return the updated plan view (`PlanView` in src-tauri/src/plans.rs); kept loose. */
export type Applied = unknown;

// ---- normalisers (the backend may wrap results differently; keep the UI stable)

function idOf(v: unknown): string {
  if (typeof v === "string") return v;
  if (v && typeof v === "object") {
    const o = v as Record<string, unknown>;
    if (typeof o.id === "string") return o.id;
    if (o.plan && typeof o.plan === "object") return idOf(o.plan);
  }
  throw new Error("the backend did not return a plan id");
}

/** Name of a step state. */
export function stateName(s: StepState | string): StateName {
  if (typeof s === "string") return (["todo", "doing", "blocked", "done", "skipped"].includes(s) ? s : "todo") as StateName;
  return "blocked";
}

export function blockedReason(s: StepState): string | null {
  return typeof s === "object" && s && "blocked" in s ? s.blocked.reason : null;
}

const finished = (s: Step) => ["done", "skipped"].includes(stateName(s.state));

/**
 * Client-side fallback for "next up" when `plans_get` returns a bare plan:
 * open steps whose prerequisites are finished, split by owner.
 */
export function nextUp(plan: Plan): { human: StepRef[]; ai: StepRef[] } {
  const byN = new Map(plan.steps.map((s) => [s.n, s]));
  const human: StepRef[] = [];
  const ai: StepRef[] = [];
  for (const s of plan.steps) {
    const st = stateName(s.state);
    if (st === "done" || st === "skipped" || st === "blocked") continue;
    const waiting = s.after.filter((a) => byN.has(a) && !finished(byN.get(a)!));
    if (waiting.length) continue;
    const ref: StepRef = { n: s.n, title: s.title, who: s.who, state: st, readiness: st === "doing" ? { kind: "in_progress" } : { kind: "ready" }, line: `step ${s.n}` };
    if (s.who === "ai") ai.push(ref);
    else human.push(ref);
    if (s.who === "both") ai.push(ref);
  }
  return { human, ai };
}

export function normalizeDetail(raw: unknown): PlanDetail {
  const o = (raw ?? {}) as Record<string, unknown>;
  const plan = (o.plan && typeof o.plan === "object" ? o.plan : o) as Plan;
  const fill = nextUp(plan);
  const next = (o.next ?? {}) as Record<string, unknown>;
  const arr = <T>(...vs: unknown[]): T[] | null => (vs.find((v) => Array.isArray(v)) as T[] | undefined) ?? null;
  return {
    plan,
    next_human: arr<StepRef>(o.next_human, next.human) ?? fill.human,
    next_ai: arr<StepRef>(o.next_ai, next.ai) ?? fill.ai,
    progress: (o.progress as Progress) ?? null,
    problems: arr<Problem>(o.problems) ?? [],
  };
}

/** The human-readable briefing from `plans_handoff` (a string, or an object with a human rendering). */
export function handoffText(raw: unknown): string {
  if (typeof raw === "string") return raw;
  const o = (raw ?? {}) as Record<string, unknown>;
  for (const k of ["human", "text", "for_human", "briefing"]) if (typeof o[k] === "string") return o[k] as string;
  return JSON.stringify(raw, null, 2);
}

/** One line describing a change for the history list. */
export function changeText(c: Change): string {
  const op = c.op ?? {};
  const name = typeof op.op === "string" ? op.op : "change";
  const step = typeof op.n === "number" ? ` step ${op.n}` : "";
  switch (name) {
    case "create":
      return "created the plan";
    case "undo":
      return `undid change #${String(op.of ?? "?")}`;
    case "batch":
      return `${Array.isArray(op.ops) ? op.ops.length : "several"} changes`;
    case "set_state":
      return `set${step} to ${String(op.state ?? "?")}`;
    case "assign":
      return `gave${step} to ${String(op.to ?? "?")}`;
    case "add_step":
      return `added "${String(op.title ?? "")}"`;
    case "edit_step":
      return `edited${step}`;
    case "remove_step":
      return `removed${step}`;
    default:
      return name.replace(/_/g, " ") + step;
  }
}

// ---- commands

export const plansApi = {
  list: () => invoke<PlanSummary[]>("plans_list"),
  /** `outline`: one step per line (blank lines dropped). */
  create: async (goal: string, outline?: string[] | null): Promise<string> => {
    const lines = (outline ?? []).map((l) => l.trim()).filter(Boolean);
    return idOf(await invoke<unknown>("plans_create", tauriArgs({ goal, outline: lines.length ? lines : undefined })));
  },
  get: async (id: string): Promise<PlanDetail> => normalizeDetail(await invoke<unknown>("plans_get", { id })),
  apply: (id: string, ops: Op[]) => invoke<Applied>("plans_apply", { id, ops }),
  undo: async (id: string): Promise<PlanDetail> => normalizeDetail(await invoke<unknown>("plans_undo", { id })),
  history: (id: string, since?: number) => invoke<Change[]>("plans_history", tauriArgs({ id, since })),
  kanban: (id: string, groupBy: GroupBy) => invoke<Board>("plans_kanban", tauriArgs({ id, group_by: groupBy })),
  kanbanMove: (id: string, groupBy: GroupBy, mv: CardMove) => invoke<Applied>("plans_kanban_move", tauriArgs({ id, group_by: groupBy, mv })),
  mindmap: (id: string) => invoke<MindTree>("plans_mindmap", { id }),
  mindmapEdit: (id: string, edit: MindEdit) => invoke<Applied>("plans_mindmap_edit", { id, edit }),
  whiteboard: (id: string) => invoke<Canvas>("plans_whiteboard", { id }),
  canvasEdit: (id: string, edit: CanvasEdit) => invoke<Applied>("plans_canvas_edit", { id, edit }),
  /** `to`: "human" or "ai". Returns the briefing as the human reads it. */
  handoff: async (id: string, step: number, to: "human" | "ai"): Promise<string> => handoffText(await invoke<unknown>("plans_handoff", { id, step, to })),
  exportMd: (id: string) => invoke<string>("plans_export_md", { id }),
  importMd: async (text: string): Promise<string> => idOf(await invoke<unknown>("plans_import_md", { text })),
  delete: (id: string) => invoke<void>("plans_delete", { id }),
};

/** `plans://changed {id}`: any write to a plan (by the human, the AI or another window). */
export const onPlansChanged = (cb: (id: string) => void): Promise<UnlistenFn> => listen<{ id: string }>("plans://changed", (e) => cb(e.payload?.id ?? ""));
