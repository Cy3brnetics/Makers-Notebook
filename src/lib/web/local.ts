// Browser-storage backend (OPFS): projects are folders under
// `projects/` in the origin's private file system. Implements the file
// commands the editor, file tree and search need; everything else says it
// needs the desktop app or a server.
import { encodeText, fileView } from "./fileview";

let current: string | null = null;
let worker: Worker | null = null;
let seq = 1;
const pending = new Map<number, { ok: (v: unknown) => void; err: (e: unknown) => void }>();
let indexing: Promise<void> | null = null;
let searchBroken = false;

function w(): Worker {
  if (!worker) {
    worker = new Worker(new URL("./opfs.worker.ts", import.meta.url), { type: "module" });
    worker.onmessage = (e: MessageEvent<{ id: number; result?: unknown; error?: string }>) => {
      const p = pending.get(e.data.id);
      pending.delete(e.data.id);
      if (e.data.error) p?.err(e.data.error);
      else p?.ok(e.data.result);
    };
  }
  return worker;
}

function call<T>(msg: Record<string, unknown>, transfer: Transferable[] = []): Promise<T> {
  const id = seq++;
  return new Promise<T>((ok, err) => {
    pending.set(id, { ok: ok as (v: unknown) => void, err });
    w().postMessage({ id, ...msg }, transfer);
  });
}

const DESKTOP = "is not available in the browser version without a server: use the desktop app, or open this page from your Maker's Notebook server";

export function checkRel(rel: string): string[] {
  const parts = rel.split("/").filter((p) => p !== "");
  if (rel.startsWith("/") || rel.includes("\\") || parts.some((p) => p === "." || p === ".."))
    throw `path ${rel} is outside the project`;
  return parts;
}

async function projectsDir(): Promise<FileSystemDirectoryHandle> {
  if (!navigator.storage?.getDirectory) throw "This browser has no private file storage (OPFS). Use a current Chrome, Edge, Firefox or Safari, or connect to a server.";
  return (await navigator.storage.getDirectory()).getDirectoryHandle("projects", { create: true });
}

export async function listLocalProjects(): Promise<string[]> {
  const d = await projectsDir();
  const out: string[] = [];
  for await (const [name, h] of d as unknown as AsyncIterable<[string, FileSystemHandle]>) if (h.kind === "directory") out.push(name);
  return out.sort();
}

function need(): string {
  if (!current) throw "no project is open";
  return current;
}

async function dir(parts: string[], create = false): Promise<FileSystemDirectoryHandle> {
  let d = await (await projectsDir()).getDirectoryHandle(need(), { create });
  for (const p of parts) d = await d.getDirectoryHandle(p, { create });
  return d;
}

async function exists(parts: string[]): Promise<"file" | "dir" | null> {
  try {
    const d = await dir(parts.slice(0, -1));
    const name = parts[parts.length - 1];
    try {
      await d.getFileHandle(name);
      return "file";
    } catch {
      await d.getDirectoryHandle(name);
      return "dir";
    }
  } catch {
    return null;
  }
}

async function readBytes(rel: string): Promise<Uint8Array> {
  const parts = checkRel(rel);
  const d = await dir(parts.slice(0, -1));
  const f = await (await d.getFileHandle(parts[parts.length - 1])).getFile();
  return new Uint8Array(await f.arrayBuffer());
}

async function writeBytes(rel: string, bytes: Uint8Array): Promise<void> {
  const parts = checkRel(rel);
  const d = await dir(parts.slice(0, -1), true);
  const fh = await d.getFileHandle(parts[parts.length - 1], { create: true });
  if ("createWritable" in fh) {
    const s = await (fh as FileSystemFileHandle & { createWritable(): Promise<FileSystemWritableFileStream> }).createWritable();
    await s.write(bytes as unknown as ArrayBuffer);
    await s.close();
  } else {
    // Safari: main-thread OPFS is read-only; the worker writes.
    await call({ op: "write", parts: [need(), ...parts], bytes });
  }
}

async function walk(parts: string[], cb: (rel: string, f: FileSystemFileHandle) => Promise<void>): Promise<void> {
  const d = await dir(parts);
  for await (const [name, h] of d as unknown as AsyncIterable<[string, FileSystemHandle]>) {
    const p = [...parts, name];
    if (h.kind === "directory") {
      if (p.join("/") !== ".maker/trash") await walk(p, cb);
    } else await cb(p.join("/"), h as FileSystemFileHandle);
  }
}

async function copyTree(from: string[], to: string[]): Promise<string[]> {
  const kind = await exists(from);
  const out: string[] = [];
  if (kind === "file") {
    await writeBytes(to.join("/"), await readBytes(from.join("/")));
    out.push(to.join("/"));
  } else if (kind === "dir") {
    await dir(to, true);
    const d = await dir(from);
    for await (const [name] of d as unknown as AsyncIterable<[string, FileSystemHandle]>) out.push(...(await copyTree([...from, name], [...to, name])));
  }
  return out;
}

async function remove(parts: string[]): Promise<void> {
  const d = await dir(parts.slice(0, -1));
  await d.removeEntry(parts[parts.length - 1], { recursive: true });
}

function defaultConfig(name: string): Record<string, unknown> {
  return {
    schema_version: 1,
    project_name: name,
    version: "0.1.0",
    virtual_desktop: 1,
    build: { enabled: false, toolchain: "none", fqbn: null, sketch: "." },
    serial: { baud: 115200, line_ending: "lf", auto_handoff: true },
  };
}

async function view(name: string): Promise<unknown> {
  let config = defaultConfig(name);
  let primary: string | null = null;
  try {
    config = { ...config, ...JSON.parse(new TextDecoder().decode(await readBytes(".maker/config.json"))) };
    primary = ".maker/config.json";
  } catch {
    /* defaults */
  }
  const local = JSON.parse(localStorage.getItem(`mn.local.${name}`) ?? "{}");
  return { root: name, name: (config.project_name as string) || name, build_actions: false, loaded: { config: { ...config, ...local }, sources: { primary, local: null }, migrated_from: null } };
}

/** Same files as mn-project's `template_files` (keep in step). */
function templateFiles(clean: string, template: string): [string, string][] {
  const sketch = clean.replace(/ /g, "_");
  const arduino = template === "arduino" || template === "arduino_cad";
  const cad = template === "cad" || template === "arduino_cad";
  const files: [string, string][] = [
    ["README.md", `# ${clean}\n\nCreated with Maker's Notebook.\n`],
    ["notes/plan.md", `# ${clean}\n\n## Todo\n\n- [ ] First step\n\n## Doing\n\n## Done\n`],
  ];
  const build = arduino ? { enabled: true, toolchain: "arduino-cli", fqbn: "arduino:avr:uno", sketch } : { enabled: false, toolchain: "none", sketch: "." };
  files.push([".maker/config.json", JSON.stringify({ schema_version: 1, project_name: clean, build, serial: { baud: 115200 } }, null, 2) + "\n"]);
  if (arduino)
    files.push([`${sketch}/${sketch}.ino`, 'void setup() {\n  Serial.begin(115200);\n  pinMode(LED_BUILTIN, OUTPUT);\n}\n\nvoid loop() {\n  digitalWrite(LED_BUILTIN, !digitalRead(LED_BUILTIN));\n  Serial.print("uptime:");\n  Serial.println(millis() / 1000);\n  delay(500);\n}\n']);
  if (cad)
    files.push(["cad/enclosure.scad", "// Box width\nwidth = 70; // [30:150]\n// Box depth\ndepth = 50; // [30:150]\n// Box height\nheight = 30; // [10:80]\nwall = 2; // [1:0.2:4]\n\ndifference() {\n  cube([width, depth, height]);\n  translate([wall, wall, wall]) cube([width - 2 * wall, depth - 2 * wall, height]);\n}\n"]);
  return files;
}

const TEXTY = /\.(md|markdown|txt|ino|c|cc|cpp|h|hpp|py|js|ts|json|toml|yaml|yml|ini|cfg|csv|scad|gcode|kicad_sch|kicad_pcb|svg|html|css|rs|lua|sh)$/i;

async function reindex(): Promise<{ indexed: number; skipped: number }> {
  let indexed = 0, skipped = 0;
  try {
    await call({ op: "open", project: need() });
    await call({ op: "clear" });
    await walk([], async (rel, fh) => {
      const f = await fh.getFile();
      if (!TEXTY.test(rel) || f.size > 2 * 1024 * 1024 || rel.startsWith(".maker/")) return void skipped++;
      await call({ op: "put", path: rel, text: await f.text() });
      indexed++;
    });
  } catch (e) {
    searchBroken = true;
    console.warn("search index unavailable:", e);
  }
  return { indexed, skipped };
}

async function fallbackSearch(q: string): Promise<{ path: string; snippet: string; rank: number }[]> {
  const hits: { path: string; snippet: string; rank: number }[] = [];
  const ql = q.toLowerCase();
  await walk([], async (rel, fh) => {
    if (hits.length >= 50 || !TEXTY.test(rel)) return;
    const t = await (await fh.getFile()).text();
    const i = t.toLowerCase().indexOf(ql);
    if (i >= 0 || rel.toLowerCase().includes(ql)) hits.push({ path: rel, snippet: t.slice(Math.max(0, i - 40), i + 80), rank: 0 });
  });
  return hits;
}

function indexFile(rel: string, text: string | null): void {
  if (searchBroken || !current) return;
  void (indexing ?? Promise.resolve()).then(() => (text === null ? call({ op: "remove", path: rel }) : TEXTY.test(rel) ? call({ op: "put", path: rel, text }) : undefined)).catch(() => undefined);
}

function b64(s: string): Uint8Array {
  const bin = atob(s.trim());
  const u = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i);
  return u;
}

const str = (a: Record<string, unknown>, k: string): string => {
  const v = a[k];
  if (typeof v !== "string") throw `${k} is required`;
  return v;
};

function notRoot(rel: string): void {
  const r = rel.trim().replace(/^\/+|\/+$/g, "");
  if (!r || r === ".") throw "not on the project folder itself";
  if (r === ".maker" || r.startsWith(".maker/trash")) throw "that folder is managed by the app";
}

export async function localInvoke(cmd: string, a: Record<string, unknown>): Promise<unknown> {
  switch (cmd) {
    case "app_info":
      return { version: __APP_VERSION__, milestone: "browser", arduino_cli: null, ai: "not available in the browser version" };
    case "open_project": {
      const name = str(a, "path");
      if (!/^[a-z0-9_-]{1,64}$/.test(name)) throw `no project ${name} in this browser`;
      await (await projectsDir()).getDirectoryHandle(name, { create: true });
      current = name;
      searchBroken = false;
      indexing = reindex().then(() => undefined);
      return view(name);
    }
    case "project_create": {
      const clean = String(a.name ?? "").trim().replace(/[^\p{L}\p{N} _-]/gu, "").trim();
      if (!clean) throw "give the project a name (letters, digits, space, - or _)";
      const id = clean.toLowerCase().replace(/ /g, "-").replace(/[^a-z0-9_-]/g, "").slice(0, 64);
      if ((await listLocalProjects()).includes(id)) throw `${id} already exists in this browser`;
      await (await projectsDir()).getDirectoryHandle(id, { create: true });
      const prev = current;
      current = id;
      try {
        for (const [rel, text] of templateFiles(clean, String(a.template ?? "blank"))) await writeBytes(rel, new TextEncoder().encode(text));
      } finally {
        current = prev;
      }
      return id;
    }
    case "save_config": {
      need();
      await writeBytes(".maker/config.json", new TextEncoder().encode(JSON.stringify(a.config, null, 2) + "\n"));
      return view(need());
    }
    case "save_local_config": {
      const k = `mn.local.${need()}`;
      localStorage.setItem(k, JSON.stringify({ ...JSON.parse(localStorage.getItem(k) ?? "{}"), ...(a.patch as object) }));
      return view(need());
    }
    case "list_dir": {
      const rel = str(a, "path");
      const d = await dir(checkRel(rel));
      const out: { name: string; path: string; is_dir: boolean }[] = [];
      for await (const [name, h] of d as unknown as AsyncIterable<[string, FileSystemHandle]>) {
        if (name.endsWith(".mn-tmp") || name === ".DS_Store") continue;
        out.push({ name, path: rel ? `${rel}/${name}` : name, is_dir: h.kind === "directory" });
      }
      return out.sort((x, y) => Number(y.is_dir) - Number(x.is_dir) || x.name.toLowerCase().localeCompare(y.name.toLowerCase()));
    }
    case "read_file": {
      const rel = str(a, "path");
      if (a.encoding && a.encoding !== "auto") throw "Reopening with another encoding needs the desktop app.";
      const b = await readBytes(rel);
      if (b.length > 16 * 1024 * 1024) throw `${rel} is over 16 MiB`;
      return fileView(rel, b);
    }
    case "read_bytes":
      return (await readBytes(str(a, "path"))).buffer;
    case "write_file": {
      const rel = str(a, "path");
      const text = str(a, "text");
      const bytes = encodeText(text, str(a, "encoding"), str(a, "lineEnding"));
      await writeBytes(rel, bytes);
      indexFile(rel, text);
      return null;
    }
    case "write_bytes":
      await writeBytes(str(a, "path"), b64(str(a, "data")));
      return null;
    case "create_file": {
      const rel = str(a, "path");
      if (await exists(checkRel(rel))) throw `${rel} already exists`;
      await writeBytes(rel, new Uint8Array());
      return null;
    }
    case "create_dir": {
      const rel = str(a, "path");
      notRoot(rel);
      if (await exists(checkRel(rel))) throw `${rel} already exists`;
      await dir(checkRel(rel), true);
      return null;
    }
    case "rename_path": {
      const from = str(a, "from"), to = str(a, "to");
      notRoot(from);
      notRoot(to);
      const fp = checkRel(from), tp = checkRel(to);
      if (!(await exists(fp))) throw `${from} does not exist`;
      if (await exists(tp)) throw `${to} already exists`;
      if (to.startsWith(`${from}/`)) throw "cannot move a folder into itself";
      await copyTree(fp, tp);
      await remove(fp);
      indexFile(from, null);
      return null;
    }
    case "duplicate_path": {
      const rel = str(a, "path");
      notRoot(rel);
      const parts = checkRel(rel);
      const kind = await exists(parts);
      const dirPart = parts.slice(0, -1).join("/");
      const file = parts[parts.length - 1];
      const dot = kind === "file" ? file.lastIndexOf(".") : -1;
      const [stem, ext] = dot > 0 ? [file.slice(0, dot), file.slice(dot)] : [file, ""];
      for (let n = 1; n < 1000; n++) {
        const name = n === 1 ? `${stem} copy${ext}` : `${stem} copy ${n}${ext}`;
        const nrel = dirPart ? `${dirPart}/${name}` : name;
        if (!(await exists(checkRel(nrel)))) {
          await copyTree(parts, checkRel(nrel));
          return nrel;
        }
      }
      throw "too many copies";
    }
    case "trash_path": {
      const rel = str(a, "path");
      notRoot(rel);
      const parts = checkRel(rel);
      if (!(await exists(parts))) throw `${rel} does not exist`;
      const stamp = new Date().toISOString().replace(/[-:]/g, "").replace("T", "-").slice(0, 19);
      await copyTree(parts, [".maker", "trash", stamp, ...parts]);
      await remove(parts);
      indexFile(rel, null);
      return `${stamp}/${rel}`;
    }
    case "restore_trash": {
      const entry = str(a, "entry");
      const [stamp, ...rest] = entry.split("/");
      const to = checkRel(rest.join("/"));
      if (await exists(to)) throw `${rest.join("/")} already exists`;
      await copyTree([".maker", "trash", stamp, ...to], to);
      await remove([".maker", "trash", stamp, ...to]);
      return rest.join("/");
    }
    case "absolute_path":
      return str(a, "path");
    case "search": {
      const q = str(a, "query");
      if (indexing) await indexing;
      if (searchBroken) return { status: "ready", hits: await fallbackSearch(q) };
      return { status: "ready", hits: await call({ op: "query", q }) };
    }
    case "reindex": {
      const job = reindex();
      indexing = job.then(() => undefined);
      const r = await job;
      if (searchBroken) throw "The search index could not be built in this browser; search falls back to a slower full scan.";
      return r;
    }
    case "emit_ui_event":
    case "secure_touch":
    case "secure_lock":
      return null;
    case "git_status":
      return null;
    case "secure_status":
      return { notes: { configured: false, unlocked: false }, vault: { configured: false, unlocked: false }, idle_minutes: 0 };
  }
  throw `${cmd} ${DESKTOP}`;
}
