import { describe, expect, it } from "vitest";
import { isLazyLanguage, languageFor, loadLanguage, type LanguageId, type LazyLanguageId } from "./editor";

describe("languageFor", () => {
  const cases: [string, LanguageId][] = [
    ["notes/todo.md", "markdown"],
    ["README.MARKDOWN", "markdown"],
    ["page.mdx", "markdown"],
    ["case.scad", "scad"],
    ["sketch.ino", "cpp"],
    ["src/main.c", "cpp"],
    ["include/board.hpp", "cpp"],
    ["src-tauri/src/ai.rs", "rust"],
    ["vite.config.js", "javascript"],
    ["tool.mjs", "javascript"],
    ["tool.cjs", "javascript"],
    ["View.jsx", "jsx"],
    ["src/lib/editor.ts", "typescript"],
    ["src/lib/editor.test.ts", "typescript"],
    ["types.d.mts", "typescript"],
    ["View.tsx", "tsx"],
    ["src/App.svelte", "svelte"],
    ["src/app.css", "css"],
    ["index.html", "html"],
    ["old.HTM", "html"],
    ["package.json", "json"],
    ["tsconfig.jsonc", "json"],
    ["Cargo.toml", "toml"],
    ["Cargo.lock", "toml"],
    [".github/workflows/ci.yml", "yaml"],
    ["compose.yaml", "yaml"],
    ["scripts/gen.py", "python"],
    ["stubs/x.pyi", "python"],
    ["scripts/build.sh", "shell"],
    ["run.bash", "shell"],
    ["env.zsh", "shell"],
    ["pkg/PKGBUILD", "shell"],
    ["home/.zshrc", "shell"],
    ["C:\\proj\\src\\main.rs", "rust"],
    ["notes.txt", "plain"],
    ["Makefile", "plain"],
    ["LICENSE", "plain"],
    ["a.dir/noext", "plain"],
    ["weird.constructor", "plain"],
    ["toString", "plain"],
    ["", "plain"],
  ];
  it.each(cases)("%s -> %s", (path, id) => {
    expect(languageFor(path)).toBe(id);
  });
});

describe("lazy grammars", () => {
  const lazy: LazyLanguageId[] = [
    "rust", "javascript", "jsx", "typescript", "tsx", "svelte", "css", "html", "json", "toml", "yaml", "python", "shell",
  ];

  it("keeps Markdown, C/C++, OpenSCAD and plain text eager", () => {
    for (const id of ["markdown", "cpp", "scad", "plain"] as const) expect(isLazyLanguage(id)).toBe(false);
    for (const id of lazy) expect(isLazyLanguage(id)).toBe(true);
  });

  it.each(lazy)("loads %s", async (id) => {
    const ext = await loadLanguage(id);
    expect(Array.isArray(ext) && ext.length).toBe(2);
  });

  it("fetches each grammar once", () => {
    expect(loadLanguage("rust")).toBe(loadLanguage("rust"));
  });
});
