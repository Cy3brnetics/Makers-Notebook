// Document → what the viewport draws. Pure, so the column stays thin and
// the rules are tested: leaves draw from their mesh key, plain groups draw
// nothing themselves, a boolean group draws its rendered result (or, while
// it is pending or being dragged, its parts with the cutters ghosted).
import type { DesignDoc, DesignObject, Vec3 } from "./doc";
import type { Frame } from "./anim";
import { hashText, partKey, partScad, subtreeScad } from "./compile";
import { posedWorld } from "./kin";
import { applyPoint, type Mat4 } from "./math";
import { ancestors, byId, descendants, worldMatrix } from "./ops";
import type { SceneItem } from "./scene3d";

export const DEFAULT_COLOR = "#8fb8c9";

export interface ViewState {
  selection: string[];
  /** Hidden in the viewport only (the eye in the outliner); the document's `hidden` also hides. */
  hidden?: Set<string>;
  /** Show only these objects (and their parts). */
  isolate?: Set<string> | null;
  /** Mesh keys that have rendered (boolean results show only when ready). */
  ready?: Set<string>;
  dragging?: boolean;
  playing?: boolean;
  frame?: Frame | null;
}

const isBool = (o: DesignObject | undefined) => o?.source.kind === "group" && !!o.source.op;

/** Mesh key of a boolean group's result. */
export const groupKey = (doc: DesignDoc, id: string): string => hashText(subtreeScad(doc, id));

/** Objects the timeline moves: track targets, joint children and everything under them. */
export function animatedIds(doc: DesignDoc): Set<string> {
  const out = new Set<string>();
  const add = (id: string) => {
    if (!byId(doc, id)) return;
    out.add(id);
    for (const d of descendants(doc, id)) out.add(d.id);
  };
  for (const t of doc.animation?.tracks ?? []) if (!t.target.startsWith("joint:")) add(t.target);
  for (const j of doc.joints ?? []) add(j.child);
  return out;
}

/** The outermost boolean group an object belongs to (it draws as one piece). */
function boolOwner(doc: DesignDoc, id: string): string | null {
  const chain = [id, ...ancestors(doc, id)];
  let owner: string | null = null;
  for (const a of chain) if (isBool(byId(doc, a))) owner = a;
  return owner;
}

export function buildItems(doc: DesignDoc, v: ViewState): SceneItem[] {
  const world: Map<string, Mat4> = posedWorld(doc, v.frame ?? null);
  const sel = new Set<string>();
  for (const id of v.selection) {
    sel.add(id);
    for (const d of descendants(doc, id)) sel.add(d.id);
  }
  const moving = v.playing || (v.frame && doc.animation) ? animatedIds(doc) : new Set<string>();
  const iso = v.isolate && v.isolate.size ? new Set([...v.isolate].flatMap((id) => [id, ...descendants(doc, id).map((d) => d.id), ...ancestors(doc, id)])) : null;
  const hiddenBy = (id: string) => [id, ...ancestors(doc, id)].some((a) => v.hidden?.has(a) || byId(doc, a)?.hidden);
  const out: SceneItem[] = [];
  const shownAsResult = new Set<string>();
  for (const o of doc.objects) {
    const owner = boolOwner(doc, o.id);
    if (owner && owner !== o.id) {
      // A part of a boolean: drawn only when the result is not shown.
      const key = groupKey(doc, owner);
      const editing = v.dragging && [owner, ...descendants(doc, owner).map((d) => d.id)].some((x) => sel.has(x));
      if (v.ready?.has(key) && !editing) continue;
    }
    if (o.source.kind === "group") {
      if (!isBool(o) || (owner && owner !== o.id)) continue;
      const key = groupKey(doc, o.id);
      const editing = v.dragging && [o.id, ...descendants(doc, o.id).map((d) => d.id)].some((x) => sel.has(x));
      if (!v.ready?.has(key) || editing) continue;
      shownAsResult.add(o.id);
      out.push(item(o, key, world, sel, moving, iso, hiddenBy, v.frame ?? null, false));
      continue;
    }
    // Cutters (not the base) of a difference draw as ghosts.
    const parent = o.parent ? byId(doc, o.parent) : undefined;
    const ghost = !!parent && parent.source.kind === "group" && parent.source.op === "difference" && doc.objects.filter((x) => x.parent === parent.id)[0]?.id !== o.id;
    out.push(item(o, partKey(o), world, sel, moving, iso, hiddenBy, v.frame ?? null, ghost));
  }
  return out;
}

function item(o: DesignObject, key: string, world: Map<string, Mat4>, sel: Set<string>, moving: Set<string>, iso: Set<string> | null, hiddenBy: (id: string) => boolean, frame: Frame | null, ghost: boolean): SceneItem {
  const pose = frame?.objects.get(o.id);
  return {
    id: o.id,
    key,
    matrix: world.get(o.id) ?? [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1],
    color: pose?.color ?? o.color ?? DEFAULT_COLOR,
    visible: !hiddenBy(o.id) && (!iso || iso.has(o.id)) && pose?.visible !== false,
    dynamic: sel.has(o.id) || moving.has(o.id),
    selected: sel.has(o.id),
    ghost,
  };
}

/** Every mesh the scene needs: leaves by part source, boolean groups by subtree. */
export function needed(doc: DesignDoc): { key: string; source: string; id: string }[] {
  const seen = new Set<string>();
  const out: { key: string; source: string; id: string }[] = [];
  for (const o of doc.objects) {
    let key: string;
    let source: string;
    if (o.source.kind === "group") {
      if (!isBool(o)) continue;
      source = subtreeScad(doc, o.id);
      key = hashText(source);
    } else {
      source = partScad(o);
      key = hashText(source);
    }
    if (seen.has(key) || !source.trim()) continue;
    seen.add(key);
    out.push({ key, source, id: o.id });
  }
  return out;
}

/** The meshes still to ask for: not ready, not failed, not already rendering. */
export function toRender<T extends { key: string }>(want: T[], ready: Set<string>, failures: Map<string, string>, inflight: Set<string>): T[] {
  return want.filter((n) => !ready.has(n.key) && !failures.has(n.key) && !inflight.has(n.key));
}

/** Where the gizmo sits: the first selected object's world origin. */
export function pivotOf(doc: DesignDoc, selection: string[]): Vec3 | null {
  const id = selection.find((s) => byId(doc, s));
  return id ? applyPoint(worldMatrix(doc, id), [0, 0, 0]) : null;
}

export function inRect(p: { x: number; y: number }, r: { x0: number; y0: number; x1: number; y1: number }): boolean {
  return p.x >= Math.min(r.x0, r.x1) && p.x <= Math.max(r.x0, r.x1) && p.y >= Math.min(r.y0, r.y1) && p.y <= Math.max(r.y0, r.y1);
}
