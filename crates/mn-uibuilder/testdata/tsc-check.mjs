// tsc --strict over a generated React or Vue project, with shims.d.ts standing
// in for the packages. Vue: the <script setup lang="ts"> blocks are checked.
// Usage: node tsc-check.mjs react|vue <project dir>
import ts from "typescript";
import { readdirSync, readFileSync, writeFileSync, statSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const [mode, dir] = process.argv.slice(2);
const files = [];
const walk = (d) => {
  for (const n of readdirSync(d)) {
    const p = join(d, n);
    if (statSync(p).isDirectory()) walk(p);
    else files.push(p);
  }
};
walk(join(dir, "src"));
const roots = [join(dirname(fileURLToPath(import.meta.url)), "shims.d.ts")];
for (const f of files) {
  if (f.endsWith("env.d.ts") || f.endsWith("mn-elements.d.ts")) continue;
  if (/\.(tsx?)$/.test(f)) roots.push(f);
  if (mode === "vue" && f.endsWith(".vue")) {
    const m = /<script setup lang="ts">([\s\S]*?)<\/script>/.exec(readFileSync(f, "utf8"));
    if (m) {
      writeFileSync(f + ".setup.ts", m[1]);
      roots.push(f + ".setup.ts");
    }
  }
}
const program = ts.createProgram(roots, {
  target: ts.ScriptTarget.ES2022,
  module: ts.ModuleKind.ESNext,
  moduleResolution: ts.ModuleResolutionKind.Bundler,
  jsx: ts.JsxEmit.ReactJSX,
  strict: true,
  noEmit: true,
  skipLibCheck: true,
  allowJs: false,
  types: [],
  lib: ["lib.es2022.d.ts", "lib.dom.d.ts", "lib.dom.iterable.d.ts"],
});
const diags = ts.getPreEmitDiagnostics(program).filter((d) => !(d.file && d.file.fileName.endsWith("mn-elements.js")));
for (const d of diags) {
  const where = d.file ? d.file.fileName.replace(dir, "") + ":" + (d.file.getLineAndCharacterOfPosition(d.start).line + 1) : "";
  console.log(where + " " + ts.flattenDiagnosticMessageText(d.messageText, "\n"));
}
process.exit(diags.length ? 1 : 0);
