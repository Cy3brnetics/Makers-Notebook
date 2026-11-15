// Finds file proposals in an assistant reply. Convention (also stated in the
// system prompt, src-tauri/src/ai/service.rs SYSTEM_PROMPT):
//
//   ```cpp path=src/main.cpp
//   ...complete new file...
//   ```
//
// or a first line inside the block: `// file: src/main.cpp`, `# file: ...`,
// `<!-- file: ... -->`, `/* file: ... */`. Blocks without a path are
// illustrative and never applied. Paths must be project-relative.

export interface Proposal {
  path: string;
  lang: string;
  /** Complete new file content (the `file:` marker line is removed). */
  content: string;
  /** Index of the fence in the message, for stable keys. */
  index: number;
}

/** Normalise a path claimed by the model; null when it is unsafe. */
export function safeRelPath(p: string): string | null {
  const t = p.trim().replace(/^["'`]|["'`]$/g, "").replace(/\\/g, "/").replace(/^\.\//, "");
  if (!t || t.startsWith("/") || /^[A-Za-z]:/.test(t) || t.includes("\0")) return null;
  if (t.split("/").some((s) => s === ".." || s === "")) return null;
  return t;
}

const FILE_MARKER = /^\s*(?:\/\/|#|--|;|<!--|\/\*)\s*file:\s*(.+?)\s*(?:-->|\*\/)?\s*$/i;

export function parseProposals(markdown: string): Proposal[] {
  const out: Proposal[] = [];
  const lines = markdown.split("\n");
  let i = 0;
  let index = 0;
  while (i < lines.length) {
    const open = /^(\s{0,3})(`{3,}|~{3,})\s*(.*)$/.exec(lines[i]);
    if (!open) {
      i++;
      continue;
    }
    const fence = open[2];
    const info = open[3].trim();
    const body: string[] = [];
    i++;
    let closed = false;
    while (i < lines.length) {
      const close = /^\s{0,3}(`{3,}|~{3,})\s*$/.exec(lines[i]);
      if (close && close[1][0] === fence[0] && close[1].length >= fence.length) {
        closed = true;
        i++;
        break;
      }
      body.push(lines[i]);
      i++;
    }
    index++;
    if (!closed) continue; // still streaming: not a proposal yet
    const lang = info.split(/\s+/)[0]?.replace(/^\{?\./, "") ?? "";
    let path: string | null = null;
    const attr = /(?:^|\s)path=("[^"]+"|'[^']+'|\S+)/.exec(info);
    if (attr) path = safeRelPath(attr[1]);
    else if (body.length) {
      const m = FILE_MARKER.exec(body[0]);
      if (m) {
        path = safeRelPath(m[1]);
        if (path) body.shift();
      }
    }
    if (path) out.push({ path, lang: lang.startsWith("path=") ? "" : lang, content: body.join("\n"), index: index - 1 });
  }
  return out;
}
