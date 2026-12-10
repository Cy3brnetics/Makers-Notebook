// Tool rail layout: a few pinned tools, every open tool, then one button per
// group that opens a flyout with the whole group. Pure, so it is tested.

export interface RailItem {
  action: string;
  group: string;
  /** Column or dock-tab kinds that mark the item as open. */
  kinds?: string[];
}

export const RAIL_GROUPS = ["Project", "Plan", "Make", "Build", "AI", "Bench", "Keep"] as const;

/** Pinned by default: the tools most sessions touch. */
export const DEFAULT_PINS = ["files.toggle", "plans.open", "design.open", "circuit.open", "terminal.open", "chat.open", "assistant.open"];

export interface RailLayout<T extends RailItem> {
  /** Pinned tools, in catalogue order. */
  pinned: T[];
  /** Open (or focused) tools that are not pinned, so every open column has a key. */
  open: T[];
  /** Every group with its items; `active` when one of them is open. */
  groups: { name: string; items: T[]; active: boolean }[];
}

export function railLayout<T extends RailItem>(items: T[], pins: string[], isOpen: (it: T) => boolean): RailLayout<T> {
  const pinSet = new Set(pins);
  const pinned = items.filter((it) => pinSet.has(it.action));
  const open = items.filter((it) => !pinSet.has(it.action) && isOpen(it));
  const order = [...RAIL_GROUPS, ...items.map((i) => i.group).filter((g) => !(RAIL_GROUPS as readonly string[]).includes(g))];
  const groups: RailLayout<T>["groups"] = [];
  for (const name of order) {
    if (groups.some((g) => g.name === name)) continue;
    const its = items.filter((i) => i.group === name);
    if (its.length) groups.push({ name, items: its, active: its.some(isOpen) });
  }
  return { pinned, open, groups };
}

/** Pins from storage: unknown actions dropped; a missing or broken value gives the defaults. */
export function parsePins(raw: string | null, known: string[]): string[] {
  if (raw == null) return DEFAULT_PINS.filter((a) => known.includes(a));
  try {
    const v = JSON.parse(raw);
    if (!Array.isArray(v)) throw new Error("not a list");
    return [...new Set(v.filter((a): a is string => typeof a === "string" && known.includes(a)))];
  } catch {
    return DEFAULT_PINS.filter((a) => known.includes(a));
  }
}

export function togglePin(pins: string[], action: string): string[] {
  return pins.includes(action) ? pins.filter((a) => a !== action) : [...pins, action];
}
