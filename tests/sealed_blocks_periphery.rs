//! PERIPHERY (API / integration) test for spec 237's blocks, driven from OUTSIDE the persistence crate
//! through `rigger::eventstore::blocks`, over files.
//!
//! The tests beside the blocks' code seal records built by hand into a database in memory. This file
//! covers the seams they do not cross: the rows are a real log's, as its store stamped and read them,
//! the blocks are a file that is closed and opened again between two resets, and what they answer for
//! a selection of types is held to what the log's own store answers for the same one.

use crate::common;

use common::fixtures::{at, ev, positions_of, prose, run_started};
use rigger::contextgraph::TYPE_GATE_VERDICT;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{blocks, Direction, Event, EventStore, ExpectedRevision, TypeSelection};
use rigger::run::{META_RUN_ID, TYPE_RUN_STARTED};
use rigger::spawn::TYPE_SPAWN_REQUESTED;
use rusqlite::Connection;
use std::path::Path;
use std::time::Duration;

const STREAM: &str = "run";
/// A limit no block of these tests reaches.
const ROOMY: usize = 128 << 20;
/// Every type there is.
const ALL: TypeSelection = TypeSelection::Except(&[]);

/// A log at `dir` holding two runs, `a` and `b`, whose records alternate: each one's start, two agents'
/// starts and a gate's verdict. Some say when they became true, to the nanosecond.
fn log_of_two_runs(dir: &Path) -> Store {
    let log = Store::open(dir.join("events.db").to_str().unwrap()).unwrap();
    let of = |event: Event, run: &str| event.with_meta(META_RUN_ID, run);
    let start = |n: u64, run: &str| of(ev(TYPE_SPAWN_REQUESTED, &prose(n)), run);
    let dated = at(1_000_000) + Duration::from_nanos(123_456_789);
    let verdict = |run| of(ev(TYPE_GATE_VERDICT, r#"{"gate":"test"}"#), run);
    for event in [
        run_started("a", &[]),
        start(1, "a"),
        run_started("b", &[]),
        start(2, "b").with_valid_from(dated),
        verdict("a"),
        start(3, "a"),
        verdict("b").with_valid_from(dated),
        start(4, "b"),
    ] {
        (log.append(STREAM, ExpectedRevision::Any, &[event])).unwrap();
    }
    log
}

fn rows_of(log: &Store) -> Vec<Event> {
    log.read_stream(STREAM, 0, Direction::Forward).unwrap()
}

/// The archive's file at `dir`, opened anew.
fn archive_of(dir: &Path) -> Connection {
    Connection::open(dir.join("episodes.db")).unwrap()
}

/// What a read of the archive answers, over a connection that is then closed.
fn read_anew(dir: &Path, run: Option<&str>, types: TypeSelection) -> Vec<Event> {
    let mut archive = archive_of(dir);
    let tx = archive.transaction().unwrap();
    blocks::read(&tx, run, types).unwrap()
}

/// One reset's sealing of `rows` over a connection that is then closed, `committed` or stopped before.
fn reset(dir: &Path, rows: &[Event], committed: bool) {
    let mut archive = archive_of(dir);
    let tx = archive.transaction().unwrap();
    blocks::seal(&tx, rows.iter().cloned().map(Ok), ROOMY).unwrap();
    if committed {
        tx.commit().unwrap();
    }
}

/// Given a log's rows sealed by two resets, the second stopped once before it committed, when the
/// archive is opened again, then the stop left the first reset's records and the whole of them reads
/// as the log's own store reads them, by run and by type, in one block of starts and one of the rest.
#[test]
fn sealed_rows_read_back_from_the_file_as_the_logs_own_store_reads_them() {
    let dir = tempfile::tempdir().unwrap();
    let log = log_of_two_runs(dir.path());
    let rows = rows_of(&log);
    let first = &rows[..5];

    reset(dir.path(), first, true);
    reset(dir.path(), &rows, false);
    assert_eq!(read_anew(dir.path(), None, ALL), first, "after the stop");
    reset(dir.path(), &rows, true);

    let starts = &[TYPE_SPAWN_REQUESTED][..];
    let several = &[TYPE_GATE_VERDICT, TYPE_RUN_STARTED][..];
    let selections = [
        ALL,
        TypeSelection::Only(starts),
        TypeSelection::Except(starts),
        TypeSelection::Only(several),
        TypeSelection::Except(several),
        TypeSelection::Only(&[]),
    ];
    for types in selections {
        let logged = log.read_stream_typed(STREAM, 0, types).unwrap();
        assert_eq!(read_anew(dir.path(), None, types), logged, "{types:?}");
        for run in ["a", "b"] {
            let mut its = logged.clone();
            its.retain(|event| event.meta[META_RUN_ID] == run);
            let read = read_anew(dir.path(), Some(run), types);
            assert_eq!(read, its, "run {run}, {types:?}");
        }
    }
    let entries = blocks::blocks(&archive_of(dir.path())).unwrap();
    let places: Vec<_> = (entries.iter().map(|b| (b.first, b.last, b.records))).collect();
    assert_eq!(places, [(1, 7, 4), (2, 8, 4)], "the rest, then the starts");
}

/// Given a reader that has read the blocks' entries, when a reset takes those blocks in and commits,
/// then the reader still reads every record of the blocks it found, once, and the next reader reads
/// all there is.
#[test]
fn a_reader_finds_the_blocks_it_picked_while_a_reset_replaces_them() {
    let dir = tempfile::tempdir().unwrap();
    let rows = rows_of(&log_of_two_runs(dir.path()));
    let first = &rows[..5];
    let mode = |r: &rusqlite::Row| r.get::<_, String>(0);
    let wal = archive_of(dir.path()).query_row("PRAGMA journal_mode = WAL", [], mode);
    assert_eq!(wal.unwrap(), "wal", "the mode a store keeps its file in");
    reset(dir.path(), first, true);

    let mut reader = archive_of(dir.path());
    let tx = reader.transaction().unwrap();
    let picked = blocks::blocks(&tx).unwrap();
    reset(dir.path(), &rows, true);

    let held = |block| positions_of(&blocks::records(&tx, block).unwrap());
    assert_eq!(
        picked.iter().map(held).collect::<Vec<_>>(),
        [vec![1, 3, 5], vec![2, 4]],
        "each block the reader picked"
    );
    assert_eq!(blocks::read(&tx, None, ALL).unwrap(), first);
    drop(tx);
    assert_eq!(read_anew(dir.path(), None, ALL), rows);
    let now = blocks::blocks(&reader).unwrap();
    assert!(
        picked.iter().all(|old| now.iter().all(|b| b.id != old.id)),
        "the reset replaced both blocks: {now:?}"
    );
}
