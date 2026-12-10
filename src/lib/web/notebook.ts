import markdownit from "markdown-it";
import { blake3 } from "@noble/hashes/blake3";
import { bytesToHex } from "@noble/hashes/utils";
import type { NbCell } from "../notebook.svelte";
import { compileNotebookTypeScript } from "../notebookTypeScript";
import workerSource from "./notebook-worker.js?raw";

const md = markdownit();
function parse(text: string) {
  const lines = text.split("\n");
  const fences = md.parse(text, {}).filter((t) => t.type === "fence" && t.level === 0);
  const cells: (NbCell & { format: string })[] = [];
  for (const [i, token] of fences.entries()) {
    const [line, end] = token.map!;
    const lang = token.info.trim().split(/[\s{]/)[0].toLowerCase();
    const attrs = /\{([^}]*)\}/.exec(token.info)?.[1].split(/\s+/) ?? [];
    if (!lang || lang === "output" || !attrs.some((a) => a === "run" || a === ".run")) continue;
    const attr = (name: string) =>
      attrs
        .find((a) => a.startsWith(name + "="))
        ?.slice(name.length + 1)
        .replace(/^"|"$/g, "") ?? "";
    const index = cells.length,
      id = attr("id"),
      next = fences[i + 1];
    const output =
      next?.info.trim().split(/[\s{]/)[0] === "output" && !lines.slice(end, next.map![0]).join("").trim()
        ? next.map
        : null;
    cells.push({
      index,
      lang,
      line,
      end,
      output,
      code: token.content,
      deps: attr("deps").split(",").filter(Boolean),
      id: /^[\w-]{1,64}$/.test(id)
        ? id
        : bytesToHex(blake3(new TextEncoder().encode(lang + ":" + index))).slice(0, 6),
      format: /^(plot|image)$/.test(attr("format")) ? attr("format") : "",
      timeout: /^\d+$/.test(attr("timeout")) ? Math.max(1, Math.min(600, Number(attr("timeout")))) : null,
    });
  }
  return cells;
}

function capabilities(lines: string[]) {
  const caps = new Set<string>();
  if (lines[0]?.trimEnd() === "---") {
    let list = false;
    for (const line of lines.slice(1)) {
      if (/^(---|\.\.\.)\s*$/.test(line)) break;
      if (line.startsWith("caps:")) {
        const value = line.slice(5).trim();
        list = !value;
        for (const cap of value.replace(/^\[|\]$/g, "").split(","))
          if (cap.trim()) caps.add(cap.trim().replace(/^['"]|['"]$/g, ""));
      } else if (list && /^\s*- /.test(line))
        caps.add(
          line
            .trim()
            .slice(2)
            .trim()
            .replace(/^['"]|['"]$/g, ""),
        );
      else list = false;
    }
  }
  return [...caps].sort();
}

const active = new Map<string, AbortController>();
export function stopBrowserCells(path?: string) {
  for (const [note, controller] of active) if (path === undefined || note === path) controller.abort();
}

const runtimeFiles = import.meta.glob(
  "/node_modules/pyodide/{pyodide.js,pyodide.asm.js,pyodide.asm.wasm,pyodide-lock.json,python_stdlib.zip}",
  { query: "?url", import: "default", eager: true },
) as Record<string, string>;

// Only this trusted broker has a Window. Cells receive a private reply port
// in a disposable worker and never execute as frame scripts.
const frameHTML = `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob:; worker-src blob:; connect-src 'none'">
<script>onmessage = ({source, data, ports}) => {
  if (source !== parent) return;
  onmessage = null;
  const worker = new Worker(URL.createObjectURL(new Blob(data.scripts, {type:'text/javascript'})));
  const channel = new MessageChannel();
  function finish(result) {
    worker.terminate();
    channel.port1.close();
    ports[0].postMessage(result);
  }
  worker.onerror = e => finish({ok:false,text:e.message || "Worker failed to start"});
  channel.port1.onmessage = e => finish(e.data);
  worker.postMessage(data.job, [channel.port2]);
}</script>`;

async function execute(path: string, cell: NbCell, inputs: Record<string, unknown>) {
  if (active.has(path)) throw Error("A cell is already running in this note");
  const controller = new AbortController();
  active.set(path, controller);
  const frame = document.createElement("iframe");
  frame.hidden = true;
  frame.sandbox.add("allow-scripts");
  const channel = new MessageChannel();
  const timeout = setTimeout(() => controller.abort(Error("Cell timed out")), (cell.timeout ?? 30) * 1000);
  const signal = controller.signal;
  try {
    const scripts: BlobPart[] = [];
    const files: Record<string, Blob> = {};
    if (["py", "python", "python3"].includes(cell.lang)) {
      await Promise.all(
        Object.entries(runtimeFiles).map(async ([path, url]) => {
          const response = await fetch(url, { signal });
          if (!response.ok) throw Error("Python runtime unavailable");
          files[path.split("/").pop()!] = new Blob([await response.arrayBuffer()], {
            type: path.endsWith(".wasm") ? "application/wasm" : "application/octet-stream",
          });
        }),
      );
      scripts.push(files["pyodide.asm.js"], "\n", files["pyodide.js"], "\n");
    }
    let code = cell.code;
    if (cell.lang === "ts" || cell.lang === "typescript") {
      const compiled = await compileNotebookTypeScript(code);
      signal.throwIfAborted();
      if (compiled.diagnostic !== undefined) return { ok: false, text: compiled.diagnostic };
      code = compiled.javascript;
    }
    scripts.push(workerSource);
    signal.throwIfAborted();
    return await new Promise<{ ok: boolean; text: string }>((resolve, reject) => {
      signal.addEventListener("abort", () => reject(signal.reason), { once: true });
      channel.port1.onmessage = ({ data }) =>
        resolve({
          ok: data?.ok === true,
          text: typeof data?.text === "string" ? data.text.slice(0, 1048576) : "Invalid worker output",
        });
      frame.onload = () =>
        frame.contentWindow?.postMessage(
          { scripts, job: { code, lang: cell.lang, files, inputs } },
          "*",
          [channel.port2],
        );
      frame.srcdoc = frameHTML;
      document.body.append(frame);
    });
  } finally {
    frame.remove();
    channel.port1.close();
    channel.port2.close();
    clearTimeout(timeout);
    active.delete(path);
  }
}

export async function notebookInvoke(cmd: string, args: Record<string, unknown>) {
  const path = String(args.path),
    text = String(args.text ?? ""),
    lines = text.split("\n");
  const cells = parse(text),
    declared = capabilities(lines);
  if (cmd === "nb_info")
    return { cells, declared, approved: null, known: [], sandbox: true, running: active.has(path) ? [path] : [] };
  if (cmd === "nb_restart" || cmd === "nb_revoke") return stopBrowserCells(path);
  if (cmd === "nb_clear") {
    for (const cell of cells.reverse()) if (cell.output) lines.splice(cell.end, cell.output[1] - cell.end);
    return lines.join("\n");
  }
  if (cmd !== "nb_run") throw Error("Browser cells cannot be granted capabilities");
  if (declared.length) throw Error("Browser cells cannot use the declared capability " + declared[0]);
  const cell = cells[Number(args.index)];
  if (!cell) throw Error("Unknown cell");
  const start = performance.now();
  let result: { ok: boolean; text: string };
  if (["@slider", "@toggle", "@knob", "@dropdown"].includes(cell.lang)) {
    const config = JSON.parse(cell.code);
    const value = config?.value;
    const valid =
      cell.lang === "@toggle"
        ? typeof value === "boolean"
        : cell.lang === "@dropdown"
          ? typeof value === "string" && Array.isArray(config.options) && config.options.includes(value)
          : Number.isFinite(value) && value >= (config.min ?? 0) && value <= (config.max ?? 100);
    if (!valid) throw Error("Invalid value for " + cell.lang);
    result = { ok: true, text: JSON.stringify(value) };
  } else {
    if (!["js", "javascript", "ts", "typescript", "py", "python", "python3"].includes(cell.lang))
      throw Error("Browser cells support Python, JavaScript and TypeScript");
    const inputs: Record<string, unknown> = Object.create(null);
    for (const id of cell.deps) {
      const matches = cells.filter((c) => c.id === id);
      const source = matches[0];
      if (matches.length !== 1 || source === cell || !source.output)
        throw Error("Run dependency " + id + " first");
      const [from, to] = source.output;
      const attrs = /\{([^}]*)\}/.exec(lines[from])?.[1].split(/\s+/) ?? [];
      if (!attrs.includes("of=" + id) || !attrs.includes("ok=true"))
        throw Error("Run " + id + " successfully first");
      const raw = lines.slice(from + 1, to - 1).join("\n");
      const payload = source.lang === "http" ? raw.split("\n\n").slice(1).join("\n\n") : raw;
      try {
        inputs[id] = JSON.parse(payload);
      } catch {
        inputs[id] = payload;
      }
    }
    result = await execute(path, cell, inputs);
  }
  const ms = Math.round(performance.now() - start);
  let length = 3;
  for (const match of result.text.matchAll(/^\s*(`+)/gm)) length = Math.max(length, match[1].length + 1);
  const marker = "`".repeat(length);
  const format = result.ok && cell.format ? " format=" + cell.format : "";
  const block = [
    marker + "output {of=" + cell.id + " ok=" + result.ok + " ms=" + ms + format + "}",
    result.text.trimEnd(),
    marker,
  ];
  const tail = lines.slice(cell.output?.[1] ?? cell.end);
  while (tail.length && !tail[0].trim()) tail.shift();
  const updated = [
    ...lines.slice(0, cell.end),
    "",
    ...block,
    ...(tail.length ? ["", ...tail] : text.endsWith("\n") ? [""] : []),
  ];
  return { check: { kind: "ok" }, output: { ...result, ms }, text: updated.join("\n"), cell_id: cell.id };
}
