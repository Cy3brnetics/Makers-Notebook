// Compile generated Svelte files with the repo's svelte/compiler; prints errors, exits 1 on any.
import { compile, compileModule } from "svelte/compiler";
import { readFileSync } from "node:fs";
let bad = 0;
for (const f of process.argv.slice(2)) {
  const src = readFileSync(f, "utf8");
  try {
    const r = f.endsWith(".svelte") ? compile(src, { filename: f, generate: "client" }) : compileModule(src, { filename: f });
    for (const w of r.warnings) if (!/unused|a11y_no_noninteractive_tabindex|a11y_no_static_element_interactions/.test(w.code)) console.log(`warning ${f}: ${w.code} ${w.message}`);
  } catch (e) {
    bad++;
    console.log(`error ${f}: ${e.message}`);
  }
}
process.exit(bad ? 1 : 0);
