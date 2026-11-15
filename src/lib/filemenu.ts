// Context-menu items for a project path (file tree rows, editor tabs). What
// is offered depends on the file type, whether it is a folder, and its
// version-control state.
import { api } from "./api";
import { askAi } from "./ai.svelte";
import { copyText, type MenuInput, type MenuItem } from "./contextmenu.svelte";
import {
  allColumns,
  app,
  dropColumnsFor,
  savers,
  errorText,
  hasKicadDiff,
  hasModelDiff,
  openCad,
  openFile,
  openFileAs,
  openInspector,
  openKanban,
  openKicad,
  openKicadDiff,
  openMindmap,
  openModelDiff,
  openSingleton,
  renamedPath,
  toast,
} from "./state.svelte";

/** The last thing moved to the project trash, for "Undo delete". */
let lastTrash: { entry: string; path: string } | null = null;

const refresh = () => window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
const dirOf = (p: string, isDir: boolean) => (isDir ? p : p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "");
const join = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);

async function guard(f: () => Promise<unknown>): Promise<void> {
  try {
    await f();
  } catch (e) {
    toast(errorText(e), "error", 6000);
  }
}

export async function newFileIn(dir: string): Promise<void> {
  const name = prompt(`New file in ${dir || "the project root"}:`, "untitled.md");
  if (!name?.trim()) return;
  const path = join(dir, name.trim());
  await guard(async () => {
    await api.createFile(path);
    refresh();
    openFile(path);
  });
}

export async function newFolderIn(dir: string): Promise<void> {
  const name = prompt(`New folder in ${dir || "the project root"}:`, "new-folder");
  if (!name?.trim()) return;
  await guard(async () => {
    await api.createDir(join(dir, name.trim()));
    refresh();
  });
}

export async function renameEntry(path: string): Promise<void> {
  const to = prompt("Rename or move to (path in the project):", path);
  if (!to?.trim() || to.trim() === path) return;
  await guard(async () => {
    await api.renamePath(path, to.trim());
    renamedPath(path, to.trim());
    refresh();
    toast(`Renamed to ${to.trim()}`, "ok");
  });
}

export async function deleteEntry(path: string, isDir: boolean): Promise<void> {
  if (!confirm(`Move ${path}${isDir ? " and everything in it" : ""} to the project trash (.maker/trash)?\n\nRight-click the file tree and choose "Undo delete" to put it back.`)) return;
  await guard(async () => {
    // Save open editors first so the trashed copy (and Undo) has the latest text.
    for (const c of allColumns()) {
      if ("path" in c && typeof c.path === "string" && (c.path === path || c.path.startsWith(path + "/")) && app.dirty[c.id]) await savers.get(c.id)?.(true);
    }
    dropColumnsFor(path);
    const entry = await api.trashPath(path);
    lastTrash = { entry, path };
    refresh();
    toast(`Moved ${path} to the trash`, "ok");
  });
}

export function undoDeleteItem(): MenuItem | null {
  const t = lastTrash;
  if (!t) return null;
  return {
    label: `Undo delete (${t.path.split("/").pop()})`,
    action: () =>
      guard(async () => {
        await api.restoreTrash(t.entry);
        lastTrash = null;
        refresh();
        toast(`Restored ${t.path}`, "ok");
      }),
  };
}

/** "Open as" choices for a file. */
function openAs(path: string): MenuItem[] {
  const p = path.toLowerCase();
  const md = /\.(md|markdown)$/.test(p);
  const out: MenuItem[] = [];
  if (md) {
    out.push({ label: "Rendered", action: () => openFileAs(path, "read") });
    out.push({ label: "Source", action: () => openFileAs(path, "edit") });
    out.push({ label: "Source and rendered side by side", action: () => openFileAs(path, "split") });
    out.push({ label: "Kanban board", action: () => openKanban(path) });
    out.push({ label: "Mindmap", action: () => openMindmap(path) });
  } else {
    out.push({ label: "Text editor", action: () => openFileAs(path, "edit") });
  }
  if (/\.(csv|tsv|json|jsonl|ndjson)$/.test(p)) out.push({ label: "Table", action: () => openInspector(path, "grid") });
  if (/\.scad$/.test(p)) out.push({ label: "3D preview", action: () => openCad(path) });
  if (/\.kicad_(pcb|sch)$/.test(p)) out.push({ label: "KiCad viewer", action: () => openKicad(path) });
  out.push({ label: "Inspector (type, entropy)", action: () => openInspector(path) });
  out.push({ label: "Hex", action: () => openInspector(path, "hex") });
  return out;
}

/** Items for a file or folder. `mark` is the VCS letter shown in the tree, if any. */
export function pathItems(path: string, isDir: boolean, mark?: string): MenuInput[] {
  const name = path.split("/").pop() ?? path;
  const dir = dirOf(path, isDir);
  const md = /\.(md|markdown)$/i.test(path);
  const changed = !!mark && mark !== "•";
  const diff: MenuItem | null = !isDir && changed
    ? hasModelDiff(path)
      ? { label: "Compare with last commit (3D)", action: () => openModelDiff(path) }
      : hasKicadDiff(path)
        ? { label: "Compare with last commit", action: () => openKicadDiff(path) }
        : { label: "Show changes in version control", action: () => openSingleton("vcs") }
    : null;
  return [
    !isDir && { label: "Open", action: () => openFile(path) },
    !isDir && { label: "Open as", children: openAs(path) },
    diff,
    "separator",
    { label: "New file here…", action: () => newFileIn(dir) },
    { label: "New folder here…", action: () => newFolderIn(dir) },
    "separator",
    { label: "Rename / move…", shortcut: "F2", action: () => renameEntry(path) },
    { label: "Duplicate", action: () => guard(async () => { const p = await api.duplicatePath(path); refresh(); toast(`Created ${p}`, "ok"); }) },
    { label: "Delete", danger: true, shortcut: "Del", action: () => deleteEntry(path, isDir) },
    undoDeleteItem(),
    "separator",
    {
      label: "Copy",
      children: [
        { label: "Relative path", action: () => copyText(path) },
        { label: "Full path", action: () => guard(async () => copyText(await api.absolutePath(path))) },
        { label: "Name", action: () => copyText(name) },
        { label: "Markdown link", action: () => copyText(`[${name}](${path.replace(/ /g, "%20")})`) },
        md && { label: "Wiki link", action: () => copyText(`[[${name.replace(/\.(md|markdown)$/i, "")}]]`) },
      ].filter(Boolean) as MenuItem[],
    },
    { label: "Show in file manager", action: () => guard(() => api.revealPath(path)) },
    !isDir && app.project && { label: "Ask AI about this file", action: () => askAi(path, "", 1, true) },
  ];
}
