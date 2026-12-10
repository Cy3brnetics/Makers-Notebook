// XML and HTML beautify/minify by tokens. `pre`, `textarea`, `script` and
// `style` contents are never reflowed; minify also squeezes inline CSS and JS.

import { minify as minifyCode } from "./clike";

type Kind = "text" | "open" | "close" | "self" | "comment" | "cdata" | "pi" | "doctype";
interface Node {
  k: Kind;
  v: string;
  name?: string;
}

const VOID = new Set(["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]);
const RAW = new Set(["pre", "textarea", "script", "style"]);

function lex(src: string, html: boolean): Node[] {
  const out: Node[] = [];
  let i = 0;
  while (i < src.length) {
    if (src[i] !== "<") {
      const j = src.indexOf("<", i);
      const end = j < 0 ? src.length : j;
      out.push({ k: "text", v: src.slice(i, end) });
      i = end;
      continue;
    }
    const take = (endMark: string, k: Kind) => {
      const j = src.indexOf(endMark, i);
      const end = j < 0 ? src.length : j + endMark.length;
      out.push({ k, v: src.slice(i, end) });
      i = end;
    };
    if (src.startsWith("<!--", i)) take("-->", "comment");
    else if (src.startsWith("<![CDATA[", i)) take("]]>", "cdata");
    else if (src.startsWith("<?", i)) take("?>", "pi");
    else if (src.startsWith("<!", i)) take(">", "doctype");
    else {
      // A tag: find its end outside quoted attribute values.
      let j = i + 1;
      let q = "";
      while (j < src.length) {
        const c = src[j];
        if (q) {
          if (c === q) q = "";
        } else if (c === '"' || c === "'") q = c;
        else if (c === ">") break;
        j++;
      }
      const tag = src.slice(i, j + 1);
      const name = (/^<\/?\s*([A-Za-z0-9_:.-]+)/.exec(tag)?.[1] ?? "").toLowerCase();
      i = j + 1;
      if (tag.startsWith("</")) out.push({ k: "close", v: tag, name });
      else if (tag.endsWith("/>") || (html && VOID.has(name))) out.push({ k: "self", v: tag, name });
      else {
        out.push({ k: "open", v: tag, name });
        if (html && RAW.has(name)) {
          // Everything up to the matching close tag is content, verbatim.
          const re = new RegExp(`</\\s*${name}\\s*>`, "i");
          const m = re.exec(src.slice(i));
          const end = m ? i + m.index : src.length;
          out.push({ k: "text", v: src.slice(i, end), name: `raw:${name}` });
          i = end;
        }
      }
    }
  }
  return out;
}

export function minifyMarkup(src: string, html: boolean): string {
  const nodes = lex(src, html);
  let out = "";
  for (let idx = 0; idx < nodes.length; idx++) {
    const n = nodes[idx];
    if (n.k === "comment" && !/^<!--\[if|^<!--!/.test(n.v)) continue;
    if (n.k === "text") {
      if (n.name?.startsWith("raw:")) {
        const tag = n.name.slice(4);
        const open = nodes[idx - 1]?.v ?? "";
        const jsType = !/type\s*=\s*["']?(?!(text|application)\/(javascript|ecmascript)|module)[^"'\s>]+/i.test(open);
        if (tag === "style") out += minifyCode(n.v, "css");
        else if (tag === "script" && jsType && n.v.trim()) out += minifyCode(n.v, "js");
        else out += n.v;
        continue;
      }
      const collapsed = n.v.replace(/\s+/g, " ");
      // Whitespace-only text between tags goes; real text keeps single spaces.
      if (collapsed.trim()) out += collapsed;
      else if (html && nodes[idx - 1]?.k !== "open" && nodes[idx + 1]?.k !== "close" && isInline(nodes[idx - 1]) && isInline(nodes[idx + 1])) out += " ";
      continue;
    }
    out += n.v.replace(/\s+/g, " ").replace(/\s+(\/?>)$/, "$1");
  }
  return out;
}

const INLINE = new Set(["a", "abbr", "b", "bdi", "bdo", "cite", "code", "data", "dfn", "em", "i", "kbd", "mark", "q", "s", "samp", "small", "span", "strong", "sub", "sup", "time", "u", "var", "img", "button", "label", "select", "input"]);
function isInline(n: Node | undefined): boolean {
  return !!n && !!n.name && INLINE.has(n.name);
}

export function beautifyMarkup(src: string, html: boolean, indent = "  "): string {
  const nodes = lex(src, html);
  const lines: string[] = [];
  let depth = 0;
  const push = (s: string) => lines.push(indent.repeat(Math.max(0, depth)) + s);
  for (let idx = 0; idx < nodes.length; idx++) {
    const n = nodes[idx];
    if (n.k === "text") {
      if (n.name?.startsWith("raw:")) {
        // Keep the raw block's own lines; drop the blank first/last line.
        const body = n.v.replace(/^\s*\n/, "").replace(/\n\s*$/, "");
        if (body.trim()) lines.push(body);
        continue;
      }
      const t = n.v.replace(/\s+/g, " ").trim();
      if (t) push(t);
      continue;
    }
    if (n.k === "close") {
      depth--;
      // <tag>text</tag> on one line when short.
      const a = lines.length - 2;
      const opener = nodes[idx - 2];
      const text = nodes[idx - 1];
      if (opener?.k === "open" && text?.k === "text" && !text.name && lines[a] !== undefined && lines[a].trim() === opener.v.trim() && (lines[a] + lines[a + 1].trim() + n.v).length < 120) {
        lines.splice(a, 2, lines[a] + lines[a + 1].trim() + n.v);
        continue;
      }
      if (opener === undefined || nodes[idx - 1]?.k !== "open") push(n.v);
      else lines[lines.length - 1] += n.v;
      continue;
    }
    push(n.v.replace(/\s*\n\s*/g, " "));
    if (n.k === "open") depth++;
  }
  return lines.join("\n") + "\n";
}
