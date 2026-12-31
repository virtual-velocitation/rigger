//! Episode archive fixtures (spec 143): the run stream rows the move is seeded with, how they are
//! seeded, the bytes of a store file that is no database, and what the archive's readers answer
//! for an archive holding them, or for one that is not the log's; and the rows that make an archive
//! another log's ([`seed_another_history`]).

use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_GATE_VERDICT};
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::{Event, EventStore, ExpectedRevision, Position};
use rigger::progress::TYPE_AGENT_PROGRESS;
use rigger::run::TYPE_RUN_STARTED;
use rigger::spawn::TYPE_SPAWN_REQUESTED;

/// The episode move's seeded run stream rows, `(project, type, due)` in log order: the owner
/// `alpha`'s episodic and kept rows below and above the cut, three of them due, and the other
/// project `beta`'s rows. The cut is the position of `EPISODE_SEEDS[EPISODE_CUT_AT]`.
pub const EPISODE_SEEDS: [(&str, &str, bool); 10] = [
    ("alpha", TYPE_RUN_STARTED, false),
    ("alpha", TYPE_SPAWN_REQUESTED, true),
    ("beta", TYPE_SPAWN_REQUESTED, false),
    ("alpha", TYPE_DECISION_MADE, false),
    ("alpha", TYPE_AGENT_PROGRESS, true),
    ("beta", TYPE_GATE_VERDICT, false),
    ("alpha", TYPE_GATE_VERDICT, true),
    ("alpha", TYPE_SPAWN_REQUESTED, false),
    ("alpha", TYPE_DECISION_MADE, false),
    ("beta", TYPE_SPAWN_REQUESTED, false),
];

/// The index in [`EPISODE_SEEDS`] of the row whose position is the episode move's cut.
pub const EPISODE_CUT_AT: usize = 7;

/// Append [`EPISODE_SEEDS`] to `log` in order, each row one `{"seed":<index>}` event through its
/// project's view of the run stream `stream`, and answer the due rows' positions and the cut:
/// three rows are due, the last directly below the cut.
pub fn seed_episode_rows(log: &dyn EventStore, stream: &str) -> (Vec<Position>, Position) {
    let positions: Vec<Position> = (EPISODE_SEEDS.iter().enumerate())
        .map(|(i, (project, type_, _))| {
            let event = Event::new(*type_, format!("{{\"seed\":{i}}}").into_bytes());
            (Namespaced::new(log, project))
                .append(stream, ExpectedRevision::Any, &[event])
                .unwrap()
                .last()
                .unwrap()
        })
        .collect();
    let due: Vec<Position> = (EPISODE_SEEDS.iter().zip(&positions))
        .filter(|((_, _, due), _)| *due)
        .map(|(_, p)| *p)
        .collect();
    let cut = positions[EPISODE_CUT_AT];
    assert_eq!(
        (due.len(), due[2] + 1),
        (3, cut),
        "three rows seeded due, the last directly below the cut"
    );
    (due, cut)
}

/// The bytes of a store file that is no database: an episode archive's, or a corrupted log's.
pub const NOT_A_DATABASE_BYTES: &[u8] = b"this file is not a sqlite database\n";

/// The error a reader of the episode archive at `archive` fails on when SQLite answers `sqlite`
/// for it (the shared `NOT_A_DATABASE` for a file holding [`NOT_A_DATABASE_BYTES`], or [`NO_STORE`]):
/// the file named, and how to read the log alone.
pub fn unreadable_archive(archive: impl std::fmt::Display, sqlite: &str) -> String {
    format!(
        "the episode archive {archive} could not be read: event store: {sqlite}; move it aside \
         with its -wal and -shm to read the log alone"
    )
}

/// The SQL that makes a new database file one that can be looked at and that the store's open refuses
/// with [`NO_STORE`], as it refuses an empty file it may not write: its `events` is a view, which takes
/// no index.
pub const NO_STORE_SQL: &str = "CREATE VIEW events AS SELECT 1 AS position, 'a' AS id WHERE 0;";

/// What SQLite answers the store's open of a file [`NO_STORE_SQL`] made.
pub const NO_STORE: &str = "views may not be indexed";

/// Append to the archive `archive` a whole run of another log's history, from its first position on: its
/// start, its plan and a gate's verdict. It is not the archive of any log that has handed out no
/// position, or that holds an event of its own at its first.
pub fn seed_another_history(archive: &dyn EventStore, stream: &str) {
    let rows = [
        (
            TYPE_RUN_STARTED,
            r#"{"run":"foreign","spec":"specs/foreign.md"}"#,
        ),
        ("DagRecorded", r#"{"units":["f1"]}"#),
        (TYPE_GATE_VERDICT, r#"{"gate":"foreign","pass":true}"#),
    ];
    let rows = rows.map(|(type_, body)| Event::new(type_, body.as_bytes().to_vec()));
    (archive.append(stream, ExpectedRevision::Any, &rows)).unwrap();
}

/// What rigger says of the episode archive at `archive` where the log beside it did not write it: the
/// file named, and how to read the log alone.
pub fn archive_not_the_logs(archive: impl std::fmt::Display) -> String {
    format!(
        "the episode archive {archive} is not this log's: it holds a row this log never recorded; \
         move it aside with its -wal and -shm to read the log alone"
    )
}
