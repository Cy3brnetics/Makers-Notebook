// Pin map: parses `constexpr uint8_t NAME = VALUE; // comment` lines from board.h.

function findHeader() {
  const hits = [];
  const walk = (dir, depth) => {
    for (const e of mn.fs.list(dir)) {
      if (e.dir && depth < 3) walk(e.path, depth + 1);
      else if (!e.dir && e.name === "board.h") hits.push(e.path);
    }
  };
  walk("", 0);
  return hits[0] || null;
}

function parse(text) {
  const rows = [];
  const re = /constexpr\s+\w+\s+(\w+)\s*=\s*([\w]+)\s*;\s*(?:\/\/\s*(.*))?/g;
  let m;
  while ((m = re.exec(text)) !== null) {
    rows.push({ name: m[1], value: m[2], note: (m[3] || "").trim() });
  }
  return rows;
}

function rows() {
  const path = findHeader();
  if (!path) return { path: null, rows: [] };
  return { path, rows: parse(mn.fs.read(path)) };
}

function pinLookup(args) {
  const want = String(args.signal || "").toUpperCase().replace(/^PIN_/, "");
  const { path, rows: all } = rows();
  if (!path) return { error: "no board.h in this project" };
  const hits = all.filter((r) => r.name.toUpperCase().replace(/^PIN_/, "").includes(want));
  return { path, matches: hits };
}
