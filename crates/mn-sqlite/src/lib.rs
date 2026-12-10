//! One place for how the app's SQLite files are opened
//! (`speed-optimizations-roadmap.md`, Phase 1).
//!
//! [`tune`] applies, to a file-backed connection:
//!
//! * `journal_mode=WAL`: readers never block the writer.
//! * `synchronous=NORMAL`: in WAL mode a crash can lose the last commits
//!   but never corrupts the file; fsync happens at checkpoints only.
//! * `mmap_size=256 MiB`: reads come from the page cache without a copy.
//! * `temp_store=MEMORY`: sorts and temporary indexes stay off disk.
//! * a busy timeout, so a second connection waits instead of failing.
//!
//! In-memory databases ignore the journal and mmap settings, so calling it
//! on one is harmless. Callers keep their own semantic pragmas
//! (`foreign_keys`, `user_version`).

use rusqlite::Connection;
use std::time::Duration;

/// Memory-mapped I/O limit per connection.
pub const MMAP_BYTES: i64 = 256 * 1024 * 1024;
/// How long a connection waits for a lock held by another one.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Apply the shared performance settings to `conn`.
pub fn tune(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // execute_batch steps past the rows `journal_mode` and `mmap_size`
    // return (and past their absence on an in-memory database).
    conn.execute_batch(&format!("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY; PRAGMA mmap_size={MMAP_BYTES};"))?;
    Ok(())
}

/// Open `path` and [`tune`] it.
pub fn open(path: &std::path::Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    tune(&conn)?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pragma<T: rusqlite::types::FromSql>(c: &Connection, name: &str) -> T {
        c.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn file_connections_get_every_setting() {
        let d = tempfile::tempdir().unwrap();
        let c = open(&d.path().join("a.db")).unwrap();
        assert_eq!(pragma::<String>(&c, "journal_mode"), "wal");
        assert_eq!(pragma::<i64>(&c, "synchronous"), 1, "NORMAL");
        assert_eq!(pragma::<i64>(&c, "temp_store"), 2, "MEMORY");
        assert_eq!(pragma::<i64>(&c, "mmap_size"), MMAP_BYTES);
        assert_eq!(pragma::<i64>(&c, "busy_timeout"), 5000);
        c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1);").unwrap();
        // A second connection reads while the first holds a write transaction.
        c.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (2);").unwrap();
        let r = open(&d.path().join("a.db")).unwrap();
        assert_eq!(r.query_row("SELECT count(*) FROM t", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
        c.execute_batch("COMMIT").unwrap();
    }

    #[test]
    fn in_memory_is_harmless() {
        let c = Connection::open_in_memory().unwrap();
        tune(&c).unwrap();
        assert_eq!(pragma::<String>(&c, "journal_mode"), "memory");
    }
}
