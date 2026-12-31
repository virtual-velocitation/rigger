//! THE SQLITE OPENER: the one place a store connection is opened.
//!
//! Every SQLite store this crate keeps (the event log, the graph projection) opens its file
//! here, so the connection settings they all rely on are applied once: write-ahead logging, so
//! readers never block the one writer, and a busy timeout, so a writer that meets a lock queues
//! instead of failing at once, the opener's own switch into write-ahead logging included. Each
//! store then applies its own schema to the connection. A file that is only looked at is opened here
//! too, read-only ([`open_read_only`]), and so is the truncating checkpoint every store ends a
//! whole-file rewrite with.

use rusqlite::{Connection, OpenFlags};

/// Open (creating if needed) the SQLite file at `path` (`":memory:"` in tests) with the settings
/// every store connection shares.
///
/// The switch into write-ahead logging upgrades a read lock to a write lock, which SQLite answers
/// busy at once rather than through the busy timeout, as when two processes first open a fresh
/// file together. So a busy switch waits for the file's lock through the busy timeout, lets go of
/// it and asks again; a wait still busy past the timeout is the error.
pub fn open_connection(path: &str) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA busy_timeout=5000;")?;
    while let Err(e) = conn.execute_batch("PRAGMA journal_mode=WAL;") {
        if e.sqlite_error_code() != Some(rusqlite::ErrorCode::DatabaseBusy) {
            return Err(e);
        }
        conn.execute_batch("BEGIN EXCLUSIVE; ROLLBACK;")?;
    }
    Ok(conn)
}

/// Open the SQLite file at `path` to be read and never written: a missing file is an error and is not
/// created, the file keeps its journal mode and its schema, and so does each file attached to the
/// connection. Beside a write-ahead-logged file it may leave an empty `-wal` and a `-shm`.
pub(crate) fn open_read_only(path: &str) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

/// Fold the write-ahead log of `conn`'s file back into the file and truncate the log to zero
/// bytes, reporting whether it did: false when a reader still held a snapshot of the log after
/// every ask, so its frames stay in the log until a later truncation.
///
/// `PRAGMA wal_checkpoint(TRUNCATE)` waits on the connection's busy handler and still declines
/// while a reader holds a snapshot, its first column then 1; a blocked checkpoint is transient,
/// so it is asked a bounded number of times ([`TRUNCATE_ATTEMPTS`]), never waited out.
pub fn truncate_log(conn: &Connection) -> rusqlite::Result<bool> {
    for attempt in 0..TRUNCATE_ATTEMPTS {
        let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        if busy == 0 {
            return Ok(true);
        }
        if attempt + 1 < TRUNCATE_ATTEMPTS {
            std::thread::sleep(TRUNCATE_BACKOFF);
        }
    }
    Ok(false)
}

/// How many times [`truncate_log`] asks a blocked checkpoint again, and how long it waits between
/// asks: bounded and short, since what is at stake is only when the frames leave the log.
const TRUNCATE_ATTEMPTS: u32 = 5;
const TRUNCATE_BACKOFF: std::time::Duration = std::time::Duration::from_millis(50);

/// The bound [`truncate_log`] holds a blocked checkpoint to, and the constants that hold it, as
/// the line an operator reads names it once a reader outlasted it.
pub fn truncate_bound() -> String {
    format!(
        "the checkpoint's {TRUNCATE_ATTEMPTS} asks {} ms apart, its bound (TRUNCATE_ATTEMPTS, \
         TRUNCATE_BACKOFF)",
        TRUNCATE_BACKOFF.as_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store connection is in write-ahead logging with the busy timeout, and commits with
    /// `synchronous` FULL (2) on its own file and on a write-ahead-logged file attached to it as
    /// `archive`, so a commit is durable before the next one starts (spec 143's two commits).
    #[test]
    fn a_store_connection_uses_write_ahead_logging_and_waits_on_a_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let conn = open_connection(path.to_str().unwrap()).unwrap();
        let archive = dir.path().join("archive.db");
        open_connection(archive.to_str().unwrap())
            .unwrap()
            .execute_batch("CREATE TABLE t (x);")
            .unwrap();
        conn.execute("ATTACH DATABASE ?1 AS archive", [archive.to_str().unwrap()])
            .unwrap();
        let text = |pragma: &str| -> String {
            conn.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get(0))
                .unwrap()
        };
        let number = |pragma: &str| -> i64 {
            conn.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(
            (
                text("journal_mode"),
                number("busy_timeout"),
                number("synchronous"),
                text("archive.journal_mode"),
                number("archive.synchronous"),
            ),
            ("wal".to_string(), 5000, 2, "wal".to_string(), 2)
        );
    }

    /// A switch into write-ahead logging that another connection's lock holds up waits for that
    /// lock through the busy timeout instead of failing at once, as a second first-opener of a
    /// fresh file meets the first: let go within the timeout, the open answers in write-ahead
    /// logging; held past it, the open is refused busy, and no sooner than the timeout.
    #[test]
    fn a_held_up_switch_into_write_ahead_logging_waits_through_the_busy_timeout() {
        use rusqlite::ErrorCode::DatabaseBusy;
        use std::time::{Duration, Instant};

        // (case, when the holder lets go - `None`: once the open has answered - what the open
        // answers, and whether it answered no sooner than the busy timeout)
        let cases: [(&str, Option<Duration>, Result<&str, _>, bool); 2] = [
            (
                "let go within the timeout",
                Some(Duration::from_millis(100)),
                Ok("wal"),
                false,
            ),
            ("held past the timeout", None, Err(Some(DatabaseBusy)), true),
        ];
        for (case, let_go, answer, waited_out) in cases {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("store.db");
            let path = path.to_str().unwrap();
            // A file still in rollback journaling whose write lock another connection holds.
            let holder = Connection::open(path).unwrap();
            holder
                .execute_batch("CREATE TABLE t (x); BEGIN IMMEDIATE;")
                .unwrap();
            let (answered, waited) = std::thread::scope(|s| {
                let (opened, answered) = std::sync::mpsc::channel::<()>();
                s.spawn(move || {
                    match let_go {
                        Some(after) => std::thread::sleep(after),
                        None => answered.recv().unwrap(),
                    }
                    holder.execute_batch("ROLLBACK;").unwrap();
                });
                let start = Instant::now();
                let journal = open_connection(path)
                    .and_then(|c| c.query_row("PRAGMA journal_mode", [], |r| r.get(0)));
                let waited = start.elapsed();
                let _ = opened.send(());
                (journal, waited)
            });
            let answered: Result<String, _> = answered;
            assert_eq!(
                (
                    answered.as_deref().map_err(|e| e.sqlite_error_code()),
                    waited >= Duration::from_millis(5000)
                ),
                (answer, waited_out),
                "{case}: waited {waited:?}"
            );
        }
    }

    /// The truncation empties the write-ahead log beside an idle connection, and declines,
    /// saying so, while a reader holds a snapshot of the log.
    #[test]
    fn the_log_is_truncated_unless_a_reader_holds_a_snapshot_of_it() {
        for reading in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("store.db");
            let path = path.to_str().unwrap();
            let conn = open_connection(path).unwrap();
            conn.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);")
                .unwrap();
            let reader = open_connection(path).unwrap();
            if reading {
                reader
                    .execute_batch("BEGIN; SELECT count(*) FROM t;")
                    .unwrap();
            }
            conn.execute_batch("INSERT INTO t VALUES (2); PRAGMA busy_timeout = 0;")
                .unwrap();
            let truncated = truncate_log(&conn).unwrap();
            let wal = std::fs::metadata(format!("{path}-wal")).map_or(0, |m| m.len());
            assert_eq!(
                (truncated, wal == 0),
                (!reading, !reading),
                "reading {reading}: truncated, and the log empty, exactly when no reader holds it"
            );
        }
    }
}
