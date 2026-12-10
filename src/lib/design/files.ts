// Project files a design can place: .scad models and meshes.
import type { PrimitiveShape } from "./doc";

/** What the parts browser (and a drag into the view) hands the design. */
export type PartPick =
  | { kind: "primitive"; shape: PrimitiveShape }
  | { kind: "library"; lib?: string; name: string; includes: string[]; call: string }
  | { kind: "file"; path: string };

/** `path` (project-relative) as seen from the folder `dir` (project-relative, "" for the root). */
export function relFrom(dir: string, path: string): string {
  const a = dir.split("/").filter(Boolean);
  const b = path.split("/").filter(Boolean);
  let i = 0;
  while (i < a.length && i < b.length - 1 && a[i] === b[i]) i++;
  return [...a.slice(i).map(() => ".."), ...b.slice(i)].join("/");
}

export function isPlaceableFile(path: string): boolean {
  return /\.(scad|stl|3mf|obj|off|amf)$/i.test(path) && !/\.blade-part-|\.design\.json$/i.test(path);
}

/** Generated design output is not a part to place (it would place the design in itself). */
export function isOwnOutput(path: string, designPath: string): boolean {
  return path === designPath.replace(/\.design\.json$/i, ".scad");
}

/** Inverse of `relFrom`: a design-relative path back to a project path (null when it climbs out of the project). */
export function resolveFrom(dir: string, rel: string): string | null {
  const out = dir.split("/").filter(Boolean);
  for (const part of rel.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (!out.length) return null;
      out.pop();
    } else out.push(part);
  }
  return out.join("/");
}
