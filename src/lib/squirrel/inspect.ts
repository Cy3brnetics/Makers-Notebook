// Pure helpers for Squirrel's inspect views: the structured summary of an
// image inspect, env masking (same rule as the backend's container masking),
// and the stat of a path inside a container (Engine API archive HEAD).
import { bytes, shortId } from "./format";
import { isSecretKey } from "./mask";

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => (v && typeof v === "object" && !Array.isArray(v) ? (v as Obj) : {});
const strs = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
const str = (v: unknown): string => (typeof v === "string" ? v : "");
const argv = (a: string[]): string => a.map((x) => (/[\s"']/.test(x) ? JSON.stringify(x) : x)).join(" ");

/** Label/value rows for an image inspect result (empty fields left out). */
export function imageSummary(raw: unknown): [string, string][] {
  const i = obj(raw);
  const c = obj(i.Config);
  const rows: [string, string][] = [];
  const add = (k: string, v: string): void => {
    if (v) rows.push([k, v]);
  };
  add("Tags", strs(i.RepoTags).join(", "));
  add("ID", str(i.Id) && shortId(str(i.Id)));
  add("Platform", [str(i.Os), str(i.Architecture), str(i.Variant)].filter(Boolean).join("/"));
  const created = str(i.Created);
  add("Created", created && !Number.isNaN(Date.parse(created)) ? new Date(created).toISOString().slice(0, 19).replace("T", " ") + " UTC" : created);
  add("Size", typeof i.Size === "number" ? bytes(i.Size) : "");
  add("Entrypoint", argv(strs(c.Entrypoint)));
  add("Command", argv(strs(c.Cmd)));
  add("Working dir", str(c.WorkingDir));
  rows.push(["User", str(c.User) || "root (not set)"]);
  add("Ports", Object.keys(obj(c.ExposedPorts)).join(", "));
  add("Volumes", Object.keys(obj(c.Volumes)).join(", "));
  const env = strs(c.Env);
  add("Env", env.length ? `${env.length} variable${env.length === 1 ? "" : "s"}` : "");
  const labels = Object.keys(obj(c.Labels)).length;
  add("Labels", labels ? String(labels) : "");
  const layers = strs(obj(i.RootFS).Layers).length;
  add("Layers", layers ? String(layers) : "");
  add("Healthcheck", argv(strs(obj(c.Healthcheck).Test)));
  return rows;
}

export const MASK = "••••••";

/** A copy with secret-looking `Config.Env` values replaced by a mask. */
export function maskInspectEnv(raw: unknown): unknown {
  const env = obj(obj(raw).Config).Env;
  if (!Array.isArray(env)) return raw;
  const copy = structuredClone(raw) as { Config: { Env: unknown[] } };
  copy.Config.Env = env.map((e) => {
    if (typeof e !== "string") return e;
    const eq = e.indexOf("=");
    return eq > 0 && isSecretKey(e.slice(0, eq)) ? `${e.slice(0, eq)}=${MASK}` : e;
  });
  return copy;
}

export interface PathStat {
  name: string;
  kind: "file" | "folder" | "symlink" | "other";
  size: number;
  perms: string;
  mtime: string;
  link: string;
}

// Go os.FileMode type bits as sent in X-Docker-Container-Path-Stat.
const DIR = 2 ** 31;
const SYMLINK = 2 ** 27;
const TYPE_MASK = DIR | 2 ** 30 | 2 ** 29 | 2 ** 28 | SYMLINK | 2 ** 26 | 2 ** 25 | 2 ** 24 | 2 ** 21 | 2 ** 19;

/** The `path_stat` result as a view; `null` when the path does not exist. */
export function pathStatView(raw: unknown): PathStat | null {
  if (raw == null) return null;
  const s = obj(raw);
  const mode = (typeof s.mode === "number" ? s.mode : 0) >>> 0;
  const type = (mode & TYPE_MASK) >>> 0;
  const kind = type === 0 ? "file" : type === DIR ? "folder" : type === SYMLINK ? "symlink" : "other";
  const perms = [...Array(9)].map((_, i) => ((mode >> (8 - i)) & 1 ? "rwx"[i % 3] : "-")).join("");
  return { name: str(s.name), kind, size: typeof s.size === "number" ? s.size : 0, perms, mtime: str(s.mtime), link: str(s.linkTarget) };
}
