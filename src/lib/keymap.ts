// Remappable keymap with a leader chord.
//
// Bindings avoid every conflict listed in AUDIT.md "Open decisions" #3:
// no Super bindings (often owned by the compositor), no Ctrl+B, no
// Ctrl+Shift+T/B/C/P/F or Ctrl+T, and no Ctrl+, (overloaded in the spec).
// Less common actions sit behind the Ctrl+K leader. See docs/keymap.md and
// docs/adr/0003-keymap-leader.md.

export type Action =
  | "file.save"
  | "column.focusLeft"
  | "column.focusRight"
  | "column.moveLeft"
  | "column.moveRight"
  | "column.close"
  | "column.maximize"
  | "column.stack"
  | "column.unstack"
  | "search.open"
  | "files.toggle"
  | "file.new"
  | "project.open"
  | "project.close"
  | "project.settings"
  | "tasks.open"
  | "serial.toggle"
  | "build.verify"
  | "build.upload"
  | "calendar.open"
  | "workbench.open"
  | "templates.open"
  | "vcs.open"
  | "remote.open"
  | "dock.column"
  | "terminal.open"
  | "notes.open"
  | "backups.open"
  | "chat.open"
  | "engine.open"
  | "plugins.open"
  | "web.open"
  | "keys.open"
  | "library.open"
  | "notes.daily"
  | "plugins.kill"
  | "claude.open"
  | "checks.open"
  | "inventory.open"
  | "transfers.open"
  | "ble.open"
  | "lab.open"
  | "projvault.open"
  | "boards.open"
  | "boxstudio.open"
  | "design.open"
  | "slicer.open"
  | "ai.cocreation"
  | "ai.autocomplete"
  | "secure.panic"
  | "design.next"
  | "plans.open"
  | "aicontrols.open"
  | "runs.open"
  | "flows.open"
  | "assistant.open"
  | "agent.open"
  | "uibuilder.open"
  | "circuit.open"
  | "squirrel.open"
  | "wiki.open"
  | "wiki.search"
  | "wiki.graph"
  | "wiki.health"
  | "wiki.sources"
  | "wiki.offline"
  | "wiki.context"
  | "wiki.related"
  | "wiki.new"
  | "wiki.promote"
  | "wiki.toc"
  | "voice.conversation"
  | `desktop.${1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9}`;

/** Key strings: modifiers in the order Ctrl+Alt+Shift+Meta, then the key. */
export const DEFAULT_KEYMAP: Record<Action, string> = {
  "file.save": "Ctrl+S",
  "column.focusLeft": "Alt+ArrowLeft",
  "column.focusRight": "Alt+ArrowRight",
  "column.moveLeft": "Alt+Shift+ArrowLeft",
  "column.moveRight": "Alt+Shift+ArrowRight",
  "column.close": "Ctrl+K W",
  // Super+F is a compositor key (ADR 0003): fullscreen a column on the leader instead.
  "column.maximize": "Ctrl+K F",
  "column.stack": "Ctrl+K ArrowDown",
  "column.unstack": "Ctrl+K ArrowUp",
  "search.open": "Ctrl+K P",
  "files.toggle": "Ctrl+K E",
  "file.new": "Ctrl+K N",
  "project.open": "Ctrl+K O",
  "project.close": "Ctrl+K Shift+W",
  "project.settings": "Ctrl+K S",
  "tasks.open": "Ctrl+K T",
  "serial.toggle": "Ctrl+K M",
  "build.verify": "Ctrl+K V",
  "build.upload": "Ctrl+K U",
  "calendar.open": "Ctrl+K C",
  "workbench.open": "Ctrl+K B",
  "templates.open": "Ctrl+K R",
  "vcs.open": "Ctrl+K G",
  "remote.open": "Ctrl+K L",
  "dock.column": "Ctrl+K D",
  "terminal.open": "Ctrl+K J",
  "notes.open": "Ctrl+K Q",
  "backups.open": "Ctrl+K H",
  "chat.open": "Ctrl+K A",
  // Built-in local model engine (llama-server + GGUF catalog).
  "engine.open": "Ctrl+K ;",
  // Plugins: review, approve, dev mode (ADR 0026).
  "plugins.open": "Ctrl+K '",
  // Web search, reader and private downloads (ADR 0027). "[" sits beside "'" and ";".
  "web.open": "Ctrl+K [",
  // Keys, signing, encryption and code-protected sharing (ADR 0028). "]" pairs with "[".
  "keys.open": "Ctrl+K ]",
  // Library: CAD parts, code snippets and packages, note templates (ADR 0029).
  "library.open": "Ctrl+K =",
  // Today's daily note, created from the daily template the first time.
  "notes.daily": "Ctrl+K -",
  "plugins.kill": "Ctrl+Alt+Shift+K",
  // Every Ctrl+K letter is taken; "," sits beside "." and needs no Shift.
  "claude.open": "Ctrl+K ,",
  // Project checks (type check, tests, lints). "/" is the remaining key of the ", . /" row.
  "checks.open": "Ctrl+K /",
  "inventory.open": "Ctrl+K Y",
  "transfers.open": "Ctrl+K X",
  "ble.open": "Ctrl+Shift+E",
  // Not in the AUDIT.md conflict list.
  "lab.open": "Ctrl+Shift+L",
  // Ctrl+K letters are all taken; Ctrl+Shift+V is paste-as-plain-text in editors.
  "projvault.open": "Ctrl+Alt+V",
  "boards.open": "Ctrl+K K",
  "boxstudio.open": "Ctrl+K Z",
  // Spec binding (§3.8); not in the AUDIT.md conflict list.
  "slicer.open": "Ctrl+Shift+S",
  // Co-Creation switch (the spec's Super+Shift+A is a compositor key, ADR 0003).
  "ai.cocreation": "Ctrl+K I",
  // Cycle the ghost-text model (spec binding; not in the AUDIT.md conflict list).
  "ai.autocomplete": "Ctrl+Shift+M",
  // Panic switch (AUDIT.md #12): zero all keys, close decrypted notes.
  "secure.panic": "Ctrl+Alt+Shift+Z",
  // Every Ctrl+K letter is taken; "." is free and easy to repeat.
  "design.next": "Ctrl+K .",
  // Every Ctrl+K key is taken: newer tools use Ctrl+Alt chords (Ctrl+Alt+T,
  // Ctrl+Alt+L and Ctrl+Alt+Delete are left to the desktop).
  // Plan board shared with the AI (kanban, mind map, whiteboard).
  "plans.open": "Ctrl+Alt+B",
  // AI controls: tool modes, guard, what the AI would see.
  "aicontrols.open": "Ctrl+Alt+A",
  // Runs (checked steps), the assistant column, the Antigravity agent column.
  "runs.open": "Ctrl+Alt+E",
  "flows.open": "Ctrl+Alt+M",
  "assistant.open": "Ctrl+Alt+J",
  "agent.open": "Ctrl+Alt+Q",
  "uibuilder.open": "Ctrl+Alt+U",
  "circuit.open": "Ctrl+Alt+L",
  "squirrel.open": "Ctrl+Alt+Y",
  // BLADE design workspace (docs/cad-design.md).
  "design.open": "Ctrl+Alt+D",
  // Wiki (src/lib/wiki/commands.ts). Search is Ctrl+Alt+F, not the suggested
  // Ctrl+Shift+F (reserved by AUDIT.md). Rename (Shift+F2) stays inside the column.
  "wiki.open": "Ctrl+Alt+W",
  "wiki.search": "Ctrl+Alt+F",
  "wiki.graph": "Ctrl+Alt+G",
  "wiki.health": "Ctrl+Alt+H",
  "wiki.sources": "Ctrl+Alt+S",
  "wiki.offline": "Ctrl+Alt+O",
  "wiki.context": "Ctrl+Alt+C",
  "wiki.related": "Ctrl+Alt+R",
  "wiki.new": "Ctrl+Alt+N",
  "wiki.promote": "Ctrl+Alt+P",
  "wiki.toc": "Ctrl+Alt+I",
  // Start or stop a hands-free voice conversation with Blade. Ctrl+Alt+T is
  // left to the desktop (terminal), so "K" for "talk".
  "voice.conversation": "Ctrl+Alt+K",
  "desktop.1": "Ctrl+K 1",
  "desktop.2": "Ctrl+K 2",
  "desktop.3": "Ctrl+K 3",
  "desktop.4": "Ctrl+K 4",
  "desktop.5": "Ctrl+K 5",
  "desktop.6": "Ctrl+K 6",
  "desktop.7": "Ctrl+K 7",
  "desktop.8": "Ctrl+K 8",
  "desktop.9": "Ctrl+K 9",
};

export const LEADER = "Ctrl+K";
const STORAGE_KEY = "mn.keymap.v1";

export function keyString(e: Pick<KeyboardEvent, "key" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">): string {
  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Meta");
  let key = e.key;
  if (key.length === 1) key = key.toUpperCase();
  if (key === " ") key = "Space";
  if (!["Control", "Alt", "Shift", "Meta"].includes(key)) parts.push(key);
  return parts.join("+");
}

/** Merge user overrides over defaults, dropping unknown actions. */
export function resolveKeymap(overrides: Partial<Record<string, string>>): Record<Action, string> {
  const map = { ...DEFAULT_KEYMAP };
  for (const [action, key] of Object.entries(overrides)) {
    if (action in map && typeof key === "string" && key.trim()) map[action as Action] = key.trim();
  }
  return map;
}

export function loadKeymap(storage: Pick<Storage, "getItem"> | undefined = globalThis.localStorage): Record<Action, string> {
  try {
    return resolveKeymap(JSON.parse(storage?.getItem(STORAGE_KEY) ?? "{}"));
  } catch {
    return { ...DEFAULT_KEYMAP };
  }
}

/** Actions that share a binding. */
export function conflicts(map: Record<Action, string>): string[][] {
  const by = new Map<string, string[]>();
  for (const [a, k] of Object.entries(map)) by.set(k, [...(by.get(k) ?? []), a]);
  return [...by.values()].filter((v) => v.length > 1);
}

/**
 * Stateful matcher. Feed it key events; it returns the action to run,
 * "pending" while a leader chord is armed, or null.
 */
export class KeyMatcher {
  private armedAt = 0;
  constructor(
    private map: Record<Action, string>,
    private timeoutMs = 1500,
    private now: () => number = () => Date.now(),
  ) {}

  get armed(): boolean {
    return this.armedAt > 0 && this.now() - this.armedAt < this.timeoutMs;
  }

  handle(e: Pick<KeyboardEvent, "key" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">): Action | "pending" | null {
    const k = keyString(e);
    if (["Ctrl", "Alt", "Shift", "Meta"].includes(k)) return this.armed ? "pending" : null;
    if (this.armed) {
      this.armedAt = 0;
      // Accept both "Ctrl+K W" and "Ctrl+K Ctrl+W" (Ctrl still held).
      const bare = k.replace(/^Ctrl\+/, "");
      for (const [action, binding] of Object.entries(this.map)) {
        if (binding === `${LEADER} ${k}` || binding === `${LEADER} ${bare}`) return action as Action;
      }
      return null;
    }
    if (k === LEADER) {
      this.armedAt = this.now();
      return "pending";
    }
    for (const [action, binding] of Object.entries(this.map)) {
      if (binding === k) return action as Action;
    }
    return null;
  }
}
