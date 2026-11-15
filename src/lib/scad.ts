// OpenSCAD editor intelligence (Phase 7): autocomplete and hover from built-ins
// plus the symbols the Rust indexer finds in the file and its libraries.
import { syntaxTree } from "@codemirror/language";
import { autocompletion, type Completion, type CompletionContext, type CompletionResult } from "@codemirror/autocomplete";
import { hoverTooltip, type Tooltip } from "@codemirror/view";
import type { Extension } from "@codemirror/state";

export type ScadKind = "module" | "function" | "variable";

export interface ScadSymbol {
  name: string;
  kind: ScadKind;
  /** Parameter list for modules and functions, e.g. `size=[1,1,1], center=false`. */
  params: string | null;
  /** Value expression for variables. */
  value: string | null;
  doc: string;
  /** Defining file; empty for the file being edited. */
  file: string;
  line: number;
  builtin?: boolean;
}

export interface ScadIndex {
  symbols: ScadSymbol[];
  files: number;
  truncated: boolean;
}

// [name, kind, params, doc]. Params follow the OpenSCAD manual.
type B = [string, ScadKind, string | null, string];
const RAW: B[] = [
  ["cube", "module", "size=1, center=false", "Box. `size` is a number or [x,y,z]."],
  ["sphere", "module", "r=1, d, $fn", "Sphere of radius `r` or diameter `d`."],
  ["cylinder", "module", "h=1, r, r1, r2, d, d1, d2, center=false", "Cylinder or cone. `r1`/`r2` (or `d1`/`d2`) give a frustum."],
  ["polyhedron", "module", "points, faces, convexity=1", "Solid from vertices and faces (wound clockwise seen from outside)."],
  ["square", "module", "size=1, center=false", "2D rectangle."],
  ["circle", "module", "r=1, d, $fn", "2D circle."],
  ["polygon", "module", "points, paths, convexity=1", "2D polygon from points and optional paths."],
  ["text", "module", "text, size=10, font, halign=\"left\", valign=\"baseline\", spacing=1, direction=\"ltr\", language=\"en\", script=\"latin\", $fn", "2D text."],
  ["translate", "module", "v", "Move children by [x,y,z]."],
  ["rotate", "module", "a, v", "Rotate children by angles [x,y,z] in degrees, or `a` degrees around axis `v`."],
  ["scale", "module", "v", "Scale children by a factor or [x,y,z]."],
  ["resize", "module", "newsize, auto=false, convexity=1", "Resize children to the given bounding size."],
  ["mirror", "module", "v", "Mirror children across the plane with normal `v`."],
  ["multmatrix", "module", "m", "Apply a 4x4 transformation matrix."],
  ["color", "module", "c, alpha=1.0", "Colour children by name, [r,g,b,a] or hex string."],
  ["offset", "module", "r, delta, chamfer=false", "Grow or shrink a 2D shape (rounded with `r`, sharp with `delta`)."],
  ["hull", "module", null, "Convex hull of children."],
  ["minkowski", "module", "convexity=1", "Minkowski sum of children."],
  ["union", "module", null, "Union of children (implicit at the top level)."],
  ["difference", "module", null, "First child minus all the others."],
  ["intersection", "module", null, "Overlap of all children."],
  ["linear_extrude", "module", "height=100, center=false, convexity=10, twist=0, slices, scale=1.0, $fn", "Extrude a 2D shape along Z."],
  ["rotate_extrude", "module", "angle=360, convexity=2, $fn", "Spin a 2D shape around the Z axis."],
  ["projection", "module", "cut=false", "Project a 3D shape onto the XY plane (`cut=true` slices at z=0)."],
  ["surface", "module", "file, center=false, invert=false, convexity=1", "Height map from a .dat or image file."],
  ["import", "module", "file, convexity, layer", "Import STL, OFF, AMF, 3MF, SVG or DXF."],
  ["render", "module", "convexity=1", "Force full geometry evaluation of children."],
  ["children", "module", "index", "Insert the children passed to the current module."],
  ["echo", "module", "...", "Print values to the console."],
  ["assert", "module", "condition, message", "Stop with `message` if `condition` is false."],
  ["for", "module", "i=[start:end]", "Repeat children for each value of a range or list."],
  ["intersection_for", "module", "i=[start:end]", "Intersect the results of each loop iteration."],
  ["let", "module", "name=value", "Bind local variables."],
  ["each", "module", "list", "Flatten a list into the surrounding list comprehension."],
  ["if", "module", "condition", "Conditional."],
  ["module", "module", "name(params)", "Define a module."],
  ["function", "module", "name(params) = expr", "Define a function."],
  ["include", "module", "<file>", "Include another file, running its top-level code and definitions."],
  ["use", "module", "<file>", "Import only modules and functions from another file."],
  ["abs", "function", "x", "Absolute value."],
  ["sign", "function", "x", "-1, 0 or 1."],
  ["sin", "function", "degrees", "Sine (degrees)."],
  ["cos", "function", "degrees", "Cosine (degrees)."],
  ["tan", "function", "degrees", "Tangent (degrees)."],
  ["asin", "function", "x", "Arc sine, in degrees."],
  ["acos", "function", "x", "Arc cosine, in degrees."],
  ["atan", "function", "x", "Arc tangent, in degrees."],
  ["atan2", "function", "y, x", "Four-quadrant arc tangent, in degrees."],
  ["floor", "function", "x", "Round down."],
  ["ceil", "function", "x", "Round up."],
  ["round", "function", "x", "Round to nearest."],
  ["sqrt", "function", "x", "Square root."],
  ["pow", "function", "base, exponent", "Power."],
  ["exp", "function", "x", "e to the power x."],
  ["ln", "function", "x", "Natural logarithm."],
  ["log", "function", "x", "Base-10 logarithm."],
  ["min", "function", "a, b, ...", "Smallest value (or of a vector)."],
  ["max", "function", "a, b, ...", "Largest value (or of a vector)."],
  ["norm", "function", "v", "Euclidean length of a vector."],
  ["cross", "function", "a, b", "Cross product."],
  ["len", "function", "x", "Length of a list or string."],
  ["concat", "function", "a, b, ...", "Join lists."],
  ["lookup", "function", "key, table", "Linear interpolation in a table of [key,value] pairs."],
  ["str", "function", "...", "Convert and concatenate values to a string."],
  ["chr", "function", "code", "Character from code point."],
  ["ord", "function", "char", "Code point of a character."],
  ["search", "function", "needle, haystack, num_returns_per_match=1, index_col_num=0", "Find values in a list or string."],
  ["rands", "function", "min, max, count, seed", "Random numbers."],
  ["is_undef", "function", "x", "True if undefined."],
  ["is_list", "function", "x", "True if a list."],
  ["is_num", "function", "x", "True if a number."],
  ["is_bool", "function", "x", "True if a boolean."],
  ["is_string", "function", "x", "True if a string."],
  ["is_function", "function", "x", "True if a function literal."],
  ["version", "function", null, "OpenSCAD version as [year, month, day]."],
  ["version_num", "function", null, "OpenSCAD version as a number."],
  ["parent_module", "function", "index", "Name of the n-th parent module."],
  ["$fn", "variable", null, "Number of fragments for circles and spheres (0 = use $fa/$fs)."],
  ["$fa", "variable", null, "Minimum angle per fragment, degrees (default 12)."],
  ["$fs", "variable", null, "Minimum fragment size, mm (default 2)."],
  ["$t", "variable", null, "Animation step, 0 to 1."],
  ["$vpr", "variable", null, "Viewport rotation [x,y,z]."],
  ["$vpt", "variable", null, "Viewport translation [x,y,z]."],
  ["$vpd", "variable", null, "Viewport camera distance."],
  ["$vpf", "variable", null, "Viewport field of view."],
  ["$children", "variable", null, "Number of children passed to the current module."],
  ["$preview", "variable", null, "True in preview, false in full render."],
  ["PI", "variable", null, "3.14159…"],
  ["true", "variable", null, "Boolean true."],
  ["false", "variable", null, "Boolean false."],
  ["undef", "variable", null, "The undefined value."],
];

export const BUILTINS: ScadSymbol[] = RAW.map(([name, kind, params, doc]) => ({
  name,
  kind,
  params,
  value: null,
  doc,
  file: "",
  line: 0,
  builtin: true,
}));

const BUILTIN_BY_NAME = new Map(BUILTINS.map((s) => [s.name, s]));

/** `name(params)` for modules and functions, `name = value` for variables. */
export function signature(s: ScadSymbol): string {
  if (s.kind === "variable") return s.value ? `${s.name} = ${s.value}` : s.name;
  return s.params === null ? s.name : `${s.name}(${s.params})`;
}

/** Identifier (including a leading `$`) at `offset` in `line`, or null. */
export function wordAt(line: string, offset: number): { from: number; to: number; word: string } | null {
  const isWord = (c: string | undefined) => c !== undefined && /[A-Za-z0-9_$]/.test(c);
  let from = offset;
  let to = offset;
  while (from > 0 && isWord(line[from - 1])) from--;
  while (to < line.length && isWord(line[to])) to++;
  const word = line.slice(from, to);
  if (!word || /^[0-9]/.test(word)) return null;
  return { from, to, word };
}

/** Merge the user's symbols over built-ins (a model may redefine a built-in). */
export function lookup(name: string, symbols: ScadSymbol[]): ScadSymbol | undefined {
  return symbols.find((s) => s.name === name) ?? BUILTIN_BY_NAME.get(name);
}

export function completionOptions(symbols: ScadSymbol[]): Completion[] {
  const seen = new Set<string>();
  const out: Completion[] = [];
  for (const s of [...symbols, ...BUILTINS]) {
    const key = `${s.kind === "variable" ? "v" : "f"}:${s.name}`;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push({
      label: s.name,
      type: s.kind === "variable" ? (s.builtin && /^[A-Z]/.test(s.name) ? "constant" : "variable") : s.kind === "module" ? (s.builtin ? "keyword" : "class") : "function",
      detail: s.kind === "variable" ? (s.value ? ` = ${s.value}` : "") : s.params === null ? "" : `(${s.params})`,
      info: () => infoNode(s),
      // Project symbols first, then library, then built-ins.
      boost: s.builtin ? 0 : s.file === "" ? 2 : 1,
    });
  }
  return out;
}

function infoNode(s: ScadSymbol): HTMLElement {
  const root = document.createElement("div");
  root.className = "cm-mn-scad-info";
  const sig = document.createElement("code");
  sig.textContent = signature(s);
  root.append(sig);
  if (s.doc) {
    const d = document.createElement("pre");
    d.textContent = s.doc;
    root.append(d);
  }
  if (!s.builtin) {
    const f = document.createElement("div");
    f.className = "cm-mn-scad-src";
    f.textContent = s.file ? `${s.file}:${s.line}` : `this file:${s.line}`;
    root.append(f);
  }
  return root;
}

function inCommentOrString(ctx: { state: import("@codemirror/state").EditorState }, pos: number): boolean {
  const n = syntaxTree(ctx.state).resolveInner(pos, -1).name;
  return /Comment|String|Char/.test(n);
}

/** Holds the latest index for one file and refreshes it after edits. */
export class ScadSymbols {
  symbols: ScadSymbol[] = [];
  private timer: ReturnType<typeof setTimeout> | undefined;
  private seq = 0;
  private completions: Completion[] | null = null;

  constructor(
    private fetchIndex: (source: string) => Promise<ScadIndex>,
    private delay = 600,
  ) {}

  options(): Completion[] {
    return (this.completions ??= completionOptions(this.symbols));
  }

  /** Re-index `source` now; a newer call supersedes older in-flight ones. */
  async refresh(source: string): Promise<void> {
    const id = ++this.seq;
    try {
      const ix = await this.fetchIndex(source);
      if (id !== this.seq) return;
      this.symbols = ix.symbols;
      this.completions = null;
    } catch {
      // Keep the previous symbols; built-ins still work.
    }
  }

  schedule(source: string): void {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => void this.refresh(source), this.delay);
  }

  dispose(): void {
    clearTimeout(this.timer);
    this.seq++;
  }
}

export function scadExtension(store: ScadSymbols): Extension {
  return [
    autocompletion({
      override: [
        (ctx: CompletionContext): CompletionResult | null => {
          const w = ctx.matchBefore(/[$\w]*/);
          if (!w || (w.from === w.to && !ctx.explicit)) return null;
          if (/^[0-9]/.test(w.text) || inCommentOrString(ctx, ctx.pos)) return null;
          return { from: w.from, options: store.options(), validFor: /^[$\w]*$/ };
        },
      ],
    }),
    hoverTooltip((view, pos): Tooltip | null => {
      if (inCommentOrString(view, pos)) return null;
      const line = view.state.doc.lineAt(pos);
      const w = wordAt(line.text, pos - line.from);
      if (!w) return null;
      const s = lookup(w.word, store.symbols);
      if (!s) return null;
      return {
        pos: line.from + w.from,
        end: line.from + w.to,
        above: true,
        create: () => {
          const dom = infoNode(s);
          dom.classList.add("cm-mn-scad-hover");
          return { dom };
        },
      };
    }),
  ];
}
