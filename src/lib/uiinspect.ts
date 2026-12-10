// Development tools for the app's own interface (self-hosting roadmap S4).
//
// The backend's MCP tools `ui_snapshot`, `ui_send_key` and `ui_open` send a
// `ui://request` event; this module answers through the `ui_reply` command.
// The tools exist only in debug builds or with MN_UI_TOOLS=1, and the
// listener is installed only when the backend says they are on.
//
// The privacy firewall is applied by the backend (crates/mn-mcp/src/ui.rs):
// what is built here is a plain description of the window.
import type { Action } from "./keymap";

/** Mirror of `mn_mcp::ui::BLOCKED_ACTIONS`: never triggered for a tool, even if the backend let it through. */
export const BLOCKED_ACTIONS: readonly string[] = ["build.upload", "build.verify", "secure.panic", "project.open", "project.close", "file.new"];
/** Mirror of `mn_mcp::ui::BLOCKED_PREFIXES`: self-upgrade and restart have no keymap action, and one added later is still refused. */
export const BLOCKED_PREFIXES: readonly string[] = ["upgrade.", "selfupgrade.", "restart.", "app."];
const blocked = (action: string): boolean => BLOCKED_ACTIONS.includes(action) || BLOCKED_PREFIXES.some((p) => action.toLowerCase().startsWith(p));

/** Tool columns `ui_open` can open by kind. */
export const SINGLETON_KINDS = ["build", "checks", "engine", "plugins", "web", "keys", "library", "settings", "tasks", "calendar", "templates", "vcs", "remote", "backups", "chat", "claude", "inventory", "transfers", "boards", "ble", "lab", "projvault", "wiki", "plans", "aicontrols", "runs", "assistant"] as const;
/** Dock panels `ui_open` can open by kind. */
export const DOCK_KINDS = ["serial", "terminal", "notes"] as const;

/** The part of a column a snapshot needs. */
export interface ColumnLike {
  id: number;
  kind: string;
  path?: string;
  below?: ColumnLike;
}

export interface SnapColumn {
  index: number;
  kind: string;
  title: string;
  path?: string;
  focused: boolean;
  maximized?: boolean;
  /** The column stacked under it. */
  below?: { kind: string; title: string; path?: string };
}

export interface UiSnapshot {
  design: string;
  project: string | null;
  /** Index of the focused column, or null when no column is open. */
  focused: number | null;
  top_bar: Record<string, unknown>;
  columns: SnapColumn[];
  dock: { mode: string; active: string | null };
  dock_tabs: { kind: string; title: string; path?: string; active: boolean }[];
  toasts: { kind: string; text: string }[];
  /** Dialogs and prompts on top of the columns (search, approval prompt, …). */
  overlays: string[];
  /** Present when a column was asked for. */
  column?: { index: number; kind: string; title: string; path?: string; part: "column" | "below"; visible: boolean; text: string; truncated: boolean };
}

export function describeColumns(columns: ColumnLike[], focused: number, maximized: number | null, label: (c: ColumnLike) => string): SnapColumn[] {
  return columns.map((c, index) => {
    const out: SnapColumn = { index, kind: c.kind, title: label(c), focused: index === focused };
    if (c.path) out.path = c.path;
    if (maximized === c.id) out.maximized = true;
    if (c.below) {
      out.below = { kind: c.below.kind, title: label(c.below) };
      if (c.below.path) out.below.path = c.below.path;
    }
    return out;
  });
}

/**
 * Which column a query names: "focused", a 0-based index ("2"), a kind
 * ("checks"), a file path, or a title (exact, then case-insensitive, then a
 * unique partial match). The focused column wins among several of one kind.
 */
export function findColumn(columns: ColumnLike[], query: string, focused: number, label: (c: ColumnLike) => string): { index: number; part: "column" | "below" } | null {
  const q = query.trim();
  if (!q || !columns.length) return null;
  if (q === "focused") return columns[focused] ? { index: focused, part: "column" } : null;
  if (/^\d+$/.test(q)) return Number(q) < columns.length ? { index: Number(q), part: "column" } : null;
  const order = [focused, ...columns.map((_, i) => i).filter((i) => i !== focused)].filter((i) => columns[i]);
  const tests: ((c: ColumnLike) => boolean)[] = [
    (c) => c.kind === q,
    (c) => c.path === q,
    (c) => label(c) === q,
    (c) => label(c).toLowerCase() === q.toLowerCase(),
  ];
  for (const t of tests) {
    for (const i of order) {
      if (t(columns[i])) return { index: i, part: "column" };
      const b = columns[i].below;
      if (b && t(b)) return { index: i, part: "below" };
    }
  }
  const lower = q.toLowerCase();
  const partial = order.filter((i) => label(columns[i]).toLowerCase().includes(lower) || (columns[i].path ?? "").toLowerCase().includes(lower));
  return partial.length === 1 ? { index: partial[0], part: "column" } : null;
}

/** Collapse runs of blank lines and trailing spaces, then cap. */
export function tidyText(text: string, max: number): { text: string; truncated: boolean } {
  const t = text
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  return t.length > max ? { text: t.slice(0, max), truncated: true } : { text: t, truncated: false };
}

/** Why an action cannot be sent, or null when it can. */
export function actionProblem(action: string, known: readonly string[]): string | null {
  if (blocked(action)) return `"${action}" cannot be triggered by a tool`;
  if (!known.includes(action)) return `unknown action "${action}". Known: ${known.filter((a) => !blocked(a)).join(", ")}`;
  return null;
}

interface Request {
  id: number;
  kind: string;
  args: { column?: string; max_chars?: number; action?: string; file?: string; line?: number };
}

/** Listen for `ui://request` when the backend has the tools on. `actions` is the app's keymap action table. */
export async function startUiInspect(actions: Record<Action, () => unknown>): Promise<void> {
  const { invoke } = await import("@tauri-apps/api/core");
  if (!(await invoke<boolean>("ui_tools_status").catch(() => false))) return;
  const { listen } = await import("@tauri-apps/api/event");
  const { tick } = await import("svelte");
  const st = await import("./state.svelte");
  const { design } = await import("./design.svelte");
  const { app, columnLabel } = st;
  const label = (c: ColumnLike): string => columnLabel(c as Parameters<typeof columnLabel>[0]);

  function lane(index: number, part: "column" | "below"): HTMLElement | null {
    const el = document.querySelectorAll<HTMLElement>(".strip > .lane, .strip > .stack")[index];
    if (!el) return null;
    if (!el.classList.contains("stack")) return el;
    return el.querySelectorAll<HTMLElement>(":scope > .cell")[part === "below" ? 1 : 0] ?? el;
  }

  function snapshot(column?: string, maxChars = 4000): UiSnapshot {
    const cfg = app.project?.loaded.config;
    const snap: UiSnapshot = {
      design: design.id,
      project: app.project?.name ?? null,
      focused: app.columns.length ? app.focused : null,
      top_bar: {
        project: app.project?.name ?? null,
        desktop: app.desktop + 1,
        toolchain: cfg?.build.enabled ? cfg.build.toolchain : null,
        build_running: app.build.running,
        serial_port: app.port || null,
        serial_connected: app.serialConnected,
        search_open: app.searchOpen,
        leader_armed: app.leaderArmed,
        file_tree_open: app.filesOpen,
        git_branch: app.git?.branch ?? null,
      },
      columns: describeColumns(app.columns, app.focused, app.maximized, label),
      dock: { mode: app.dock.mode, active: null },
      dock_tabs: app.dock.tabs.map((t) => {
        const active = t.id === app.dock.active;
        if (t.kind !== "column") return { kind: t.kind, title: t.kind, active };
        const c = t.column as ColumnLike;
        return { kind: c.kind, title: label(c), ...(c.path ? { path: c.path } : {}), active };
      }),
      toasts: app.toasts.map((t) => ({ kind: t.kind, text: t.text })),
      overlays: [...document.querySelectorAll<HTMLElement>('[role="alertdialog"], [role="dialog"], [role="menu"]')].map((el) => el.getAttribute("aria-label") ?? el.getAttribute("role") ?? "dialog"),
    };
    snap.dock.active = snap.dock_tabs.find((t) => t.active)?.title ?? null;
    if (column !== undefined) {
      const hit = findColumn(app.columns, column, app.focused, label);
      if (!hit) throw `no column matches "${column}". Open: ${snap.columns.map((c) => `[${c.index}] ${c.kind} "${c.title}"`).join(", ") || "none"}`;
      const c: ColumnLike = hit.part === "below" ? app.columns[hit.index].below! : app.columns[hit.index];
      const el = lane(hit.index, hit.part);
      const { text, truncated } = tidyText(el?.innerText ?? "", maxChars);
      snap.column = { index: hit.index, kind: c.kind, title: label(c), ...(c.path ? { path: c.path } : {}), part: hit.part, visible: !!el && el.offsetParent !== null, text, truncated };
    }
    return snap;
  }

  async function settle(): Promise<void> {
    await tick();
    await new Promise((r) => setTimeout(r, 60));
    await tick();
  }

  async function handle(r: Request): Promise<UiSnapshot> {
    if (r.kind === "snapshot") return snapshot(r.args.column, r.args.max_chars);
    if (r.kind === "send_key") {
      const action = r.args.action ?? "";
      const problem = actionProblem(action, Object.keys(actions));
      if (problem) throw problem;
      await actions[action as Action]();
      await settle();
      return snapshot();
    }
    if (r.kind === "open") {
      if (r.args.file) {
        if (!app.project) throw "no project is open";
        st.openFile(r.args.file, r.args.line ? { line: r.args.line, column: 1 } : undefined);
      } else {
        const kind = r.args.column ?? "";
        if (!app.project && kind !== "projvault") throw "no project is open";
        if ((SINGLETON_KINDS as readonly string[]).includes(kind)) st.openSingleton(kind as (typeof SINGLETON_KINDS)[number]);
        else if ((DOCK_KINDS as readonly string[]).includes(kind)) st.dockAdd(kind as (typeof DOCK_KINDS)[number]);
        else if (kind === "workbench") st.openWorkbench();
        else throw `"${kind}" is not a column that opens by kind. Use one of: ${[...SINGLETON_KINDS, ...DOCK_KINDS, "workbench"].join(", ")}`;
      }
      await settle();
      return snapshot();
    }
    throw `unknown request "${r.kind}"`;
  }

  await listen<Request>("ui://request", (e) => {
    const r = e.payload;
    handle(r).then(
      (value) => invoke("ui_reply", { id: r.id, ok: true, value }),
      (err) => invoke("ui_reply", { id: r.id, ok: false, value: st.errorText(err) }),
    );
  });
}
