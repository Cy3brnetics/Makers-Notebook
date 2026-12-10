// JSON pretty-print and minify by tokens: key order, number spelling and string
// escapes stay exactly as written (JSON.parse/stringify would normalise them).

function tokens(src: string): string[] {
  const out: string[] = [];
  let i = 0;
  while (i < src.length) {
    const c = src[i];
    if (c === " " || c === "\t" || c === "\n" || c === "\r") {
      i++;
      continue;
    }
    if (c === '"') {
      let j = i + 1;
      while (j < src.length && src[j] !== '"') j += src[j] === "\\" ? 2 : 1;
      if (j >= src.length) throw new Error("unterminated string");
      out.push(src.slice(i, j + 1));
      i = j + 1;
      continue;
    }
    if ("{}[]:,".includes(c)) {
      out.push(c);
      i++;
      continue;
    }
    // Comments (JSONC) are dropped.
    if (src.startsWith("//", i)) {
      const j = src.indexOf("\n", i);
      i = j < 0 ? src.length : j;
      continue;
    }
    if (src.startsWith("/*", i)) {
      const j = src.indexOf("*/", i + 2);
      i = j < 0 ? src.length : j + 2;
      continue;
    }
    let j = i;
    while (j < src.length && !" \t\r\n{}[]:,\"".includes(src[j])) j++;
    const lit = src.slice(i, j);
    if (!/^(true|false|null|-?\d+(\.\d+)?([eE][+-]?\d+)?)$/.test(lit)) throw new Error(`unexpected '${lit.slice(0, 20)}'`);
    out.push(lit);
    i = j;
  }
  return out;
}

export function minifyJson(src: string): string {
  return tokens(src).join("");
}

export function beautifyJson(src: string, indent = "  "): string {
  const t = tokens(src);
  let out = "";
  let depth = 0;
  for (let i = 0; i < t.length; i++) {
    const v = t[i];
    if (v === "{" || v === "[") {
      const close = v === "{" ? "}" : "]";
      if (t[i + 1] === close) {
        out += v + close;
        i++;
        continue;
      }
      depth++;
      out += v + "\n" + indent.repeat(depth);
    } else if (v === "}" || v === "]") {
      depth--;
      out += "\n" + indent.repeat(depth) + v;
    } else if (v === ",") {
      out += ",\n" + indent.repeat(depth);
    } else if (v === ":") {
      out += ": ";
    } else out += v;
  }
  return out + "\n";
}
