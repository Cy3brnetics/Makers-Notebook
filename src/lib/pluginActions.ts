import { javascriptLanguage } from "@codemirror/lang-javascript";
import type { PluginDetail } from "./plugins.svelte";

interface Evidence { path: string; line: number }
interface Action { kind: string; name: string; target: string; evidence?: Evidence }

export function pluginActions(detail: PluginDetail) {
  const c = detail.contributes;
  const rows: Action[] = [];
  let clipped = false;
  function add(row: Action) {
    if (rows.length < 500) rows.push(row);
    else clipped = true;
  }
  for (const x of c?.commands ?? []) add({ kind: "Command", name: x.id, target: x.run });
  for (const x of c?.tools ?? []) add({ kind: "Tool", name: x.name, target: x.fn });
  for (const x of c?.statusbar ?? []) add({ kind: "Status bar", name: x.id, target: x.fn });
  for (const x of c?.columns ?? []) add({ kind: "Column", name: x.id, target: x.ui });
  for (const x of c?.files ?? []) add({ kind: "File association", name: x.ext.join(", ") || x.match || "", target: x.column });
  const entry = detail.runtime === "wasmtime" ? "main.wasm" : "main.js";
  const source = detail.files.find(f => f.path === entry)?.text;
  const symbols = new Map<string, Evidence>();
  function observed(kind: string, name: string, line: number) {
    add({ kind, name, target: "", evidence: { path: entry, line } });
  }
  if (source && entry.endsWith(".js")) {
    const starts = [0];
    for (let i = 0; i < source.length; i++) if (source[i] === "\n") starts.push(i + 1);
    let line = 1;
    javascriptLanguage.parser.parse(source).iterate({ enter(node) {
      while (line < starts.length && starts[line] <= node.from) line++;
      if (node.name === "FunctionDeclaration" && node.node.parent?.name === "Script") {
        const id = node.node.getChild("VariableDefinition");
        if (id) {
          const name = source.slice(id.from, id.to);
          symbols.set(name, { path: entry, line });
          if (name === "onEvent") observed("Event handler", name, line);
        }
      } else if (node.name === "CallExpression") {
        const member = node.node.firstChild;
        if (member?.name !== "MemberExpression" || member.to - member.from > 256) return;
        const name = source.slice(member.from, member.to);
        if (/^mn(?:\.\w+)+$/.test(name)) observed("API call", name, line);
      }
    }});
  } else if (source) {
    source.split("\n").forEach((text, index) => {
      const exp = /^\s*\(export "([^"]+)" \(func /.exec(text);
      if (exp) {
        observed("Export", exp[1], index + 1);
      }
      const imp = /^\s*\(import "([^"]+)" "([^"]+)"/.exec(text);
      if (imp) observed("Import", imp[1] + "." + imp[2], index + 1);
    });
  }
  for (const row of rows) {
    if (["Command", "Tool", "Status bar"].includes(row.kind)) row.evidence = symbols.get(row.kind === "Command" ? row.target.replace(/^fn:/, "") : row.target);
    const path = row.kind === "Column" ? row.target : row.kind === "File association" || (row.kind === "Command" && row.target.startsWith("column:")) ? c?.columns.find(x => x.id === row.target.replace(/^column:/, ""))?.ui : undefined;
    if (path && detail.files.some(f => f.path === path)) row.evidence = { path, line: 1 };
  }
  return { rows, clipped };
}
