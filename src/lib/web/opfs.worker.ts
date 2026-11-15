// Worker for the browser-storage backend: the search index (SQLite WASM,
// FTS5 trigram, stored in OPFS through the SAH-pool VFS, same schema and
// query as the desktop's mn-search) and a file writer for browsers whose
// main thread can't write OPFS files (Safari: sync access handles only).
import sqlite3InitModule from "@sqlite.org/sqlite-wasm";

type Msg =
  | { id: number; op: "open"; project: string }
  | { id: number; op: "put"; path: string; text: string }
  | { id: number; op: "remove"; path: string }
  | { id: number; op: "clear" }
  | { id: number; op: "query"; q: string }
  | { id: number; op: "write"; parts: string[]; bytes: Uint8Array };

// eslint-disable-next-line @typescript-eslint/no-explicit-any
let db: any = null;
// eslint-disable-next-line @typescript-eslint/no-explicit-any
let pool: any = null;

async function open(project: string): Promise<void> {
  if (!pool) {
    const sqlite3 = await sqlite3InitModule();
    pool = await sqlite3.installOpfsSAHPoolVfs({ name: "mn-search", directory: ".mn-search" });
  }
  db?.close();
  db = new pool.OpfsSAHPoolDb(`/search-${project}.db`);
  db.exec(`CREATE TABLE IF NOT EXISTS files(path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL);
           CREATE VIRTUAL TABLE IF NOT EXISTS docs USING fts5(path UNINDEXED, body, tokenize='trigram');`);
}

function query(q: string): { path: string; snippet: string; rank: number }[] {
  q = q.trim();
  if (!q) return [];
  const rows: { path: string; snippet: string; rank: number }[] = [];
  if ([...q].length >= 3) {
    db.exec({
      sql: "SELECT path, snippet(docs, 1, char(1), char(2), '…', 12), bm25(docs) FROM docs WHERE docs MATCH ? ORDER BY bm25(docs) LIMIT 50",
      bind: [`"${q.replace(/"/g, '""')}"`],
      rowMode: "array",
      callback: (r: unknown[]) => void rows.push({ path: r[0] as string, snippet: r[1] as string, rank: r[2] as number }),
    });
  } else {
    const pat = `%${q.replace(/\\/g, "\\\\").replace(/%/g, "\\%").replace(/_/g, "\\_")}%`;
    db.exec({
      sql: "SELECT path, substr(body, 1, 120), 0.0 FROM docs WHERE body LIKE ? ESCAPE '\\' OR path LIKE ? ESCAPE '\\' LIMIT 50",
      bind: [pat, pat],
      rowMode: "array",
      callback: (r: unknown[]) => void rows.push({ path: r[0] as string, snippet: r[1] as string, rank: 0 }),
    });
  }
  return rows;
}

async function write(parts: string[], bytes: Uint8Array): Promise<void> {
  let d = await (await navigator.storage.getDirectory()).getDirectoryHandle("projects", { create: true });
  for (const p of parts.slice(0, -1)) d = await d.getDirectoryHandle(p, { create: true });
  const fh = await d.getFileHandle(parts[parts.length - 1], { create: true });
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const h = await (fh as any).createSyncAccessHandle();
  try {
    h.truncate(0);
    h.write(bytes, { at: 0 });
    h.flush();
  } finally {
    h.close();
  }
}

self.onmessage = async (e: MessageEvent<Msg>) => {
  const m = e.data;
  try {
    let result: unknown = null;
    switch (m.op) {
      case "open":
        await open(m.project);
        break;
      case "put":
        if (!m.text.includes("#encrypted")) {
          db.exec({ sql: "DELETE FROM docs WHERE path = ?", bind: [m.path] });
          db.exec({ sql: "INSERT INTO docs(path, body) VALUES (?, ?)", bind: [m.path, m.text] });
        }
        break;
      case "remove":
        db.exec({ sql: "DELETE FROM docs WHERE path = ?", bind: [m.path] });
        break;
      case "clear":
        db.exec("DELETE FROM docs");
        break;
      case "query":
        result = query(m.q);
        break;
      case "write":
        await write(m.parts, m.bytes);
        break;
    }
    (self as unknown as Worker).postMessage({ id: m.id, result });
  } catch (err) {
    (self as unknown as Worker).postMessage({ id: m.id, error: String(err) });
  }
};
