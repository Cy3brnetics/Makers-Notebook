// Switchable interface designs.
//
// A design is more than a palette: it picks which side the file tree sits on,
// how the tool rail is drawn (Launcher.svelte) and, through src/designs.css
// keyed on <html data-design>, the tokens, type and chrome. Components read
// tokens only, so every column follows the active design without knowing about it.

export type DesignId = "classic" | "bench" | "paper" | "studio" | "blueprint" | "tty";

export interface Design {
  id: DesignId;
  name: string;
  about: string;
  scheme: "dark" | "light";
  tree: "left" | "right";
  /** Preview colours for the switcher: background, panel, text, accent, second accent. */
  swatch: [string, string, string, string, string];
  /** xterm.js draws to a canvas, so it needs literal colours. */
  term: { background: string; foreground: string; cursor: string };
}

export const DESIGNS: readonly Design[] = [
  {
    id: "classic",
    name: "Classic",
    about: "OLED lab dark. Flush icon rail, a cyan bar on the focused tool.",
    scheme: "dark",
    tree: "left",
    swatch: ["#0a0a0c", "#111114", "#e4e4e7", "#06b6d4", "#f59e0b"],
    term: { background: "#0a0a0c", foreground: "#e4e4e7", cursor: "#06b6d4" },
  },
  {
    id: "bench",
    name: "Bench",
    about: "Instrument faceplate. Light aluminium, keycap rail with LEDs, orange accent.",
    scheme: "light",
    tree: "left",
    swatch: ["#cdc9bf", "#f3f1eb", "#1c1b19", "#d9420b", "#a16207"],
    term: { background: "#1c1b19", foreground: "#ebe8e0", cursor: "#ff6a33" },
  },
  {
    id: "paper",
    name: "Paper",
    about: "Field notebook. Warm paper, serif type, blue ink, index-tab rail.",
    scheme: "light",
    tree: "left",
    swatch: ["#e9e2d2", "#fbf8f1", "#2a2520", "#2f5d8a", "#9a6700"],
    term: { background: "#fbf8f1", foreground: "#2a2520", cursor: "#2f5d8a" },
  },
  {
    id: "studio",
    name: "Studio",
    about: "Floating cards on graphite. Rounded, roomy, a floating rail of soft keys.",
    scheme: "dark",
    tree: "left",
    swatch: ["#0e0f12", "#1b1e24", "#eceef2", "#b8f034", "#ffb454"],
    term: { background: "#16181d", foreground: "#eceef2", cursor: "#b8f034" },
  },
  {
    id: "blueprint",
    name: "Blueprint",
    about: "Drafting sheet. Grid, hairlines, title-block headers, ruled rail, files on the right.",
    scheme: "dark",
    tree: "right",
    swatch: ["#0a1f3a", "#0f2a4d", "#dbe9ff", "#7fd4ff", "#ffd84d"],
    term: { background: "#0c2340", foreground: "#dbe9ff", cursor: "#7fd4ff" },
  },
  {
    id: "tty",
    name: "TTY",
    about: "Phosphor terminal. All mono, no chrome, densest layout, key-letter rail.",
    scheme: "dark",
    tree: "left",
    swatch: ["#000000", "#060a06", "#b9f5c4", "#3dff8b", "#ffb000"],
    term: { background: "#000000", foreground: "#b9f5c4", cursor: "#3dff8b" },
  },
];

const KEY = "mn.design";

/** A stored value to a known design id; anything else falls back to Classic. */
export function resolveDesign(stored: unknown): DesignId {
  return DESIGNS.some((d) => d.id === stored) ? (stored as DesignId) : "classic";
}

export function designById(id: DesignId): Design {
  return DESIGNS.find((d) => d.id === id) ?? DESIGNS[0];
}

/** The id `step` places after `id`, wrapping around. */
export function nextDesign(id: DesignId, step = 1): DesignId {
  const i = DESIGNS.findIndex((d) => d.id === id);
  return DESIGNS[(i + step + DESIGNS.length * Math.abs(step)) % DESIGNS.length].id;
}

function load(): DesignId {
  try {
    return resolveDesign(globalThis.localStorage?.getItem(KEY));
  } catch {
    return "classic";
  }
}

export const design = $state<{ id: DesignId }>({ id: load() });

/** The active design's descriptor. Reactive when read inside a component or effect. */
export function current(): Design {
  return designById(design.id);
}

function apply(id: DesignId): void {
  const root = globalThis.document?.documentElement;
  if (!root) return;
  root.dataset.design = id;
  root.style.colorScheme = designById(id).scheme;
  // public/preboot.js paints a stand-in background until the stylesheet applies; the tokens take over now.
  root.style.removeProperty("background");
}

export function setDesign(id: DesignId): void {
  design.id = id;
  apply(id);
  try {
    globalThis.localStorage?.setItem(KEY, id);
  } catch {
    // Private mode: the design still applies for this session.
  }
  // Canvas-drawn views (terminals) repaint from this.
  globalThis.window?.dispatchEvent(new CustomEvent("mn:design", { detail: id }));
}

export function cycleDesign(step = 1): Design {
  setDesign(nextDesign(design.id, step));
  return current();
}

// Applied at import, before the first paint.
apply(design.id);
