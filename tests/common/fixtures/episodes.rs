//! Episode move fixtures (spec 143): the run stream rows the move is seeded with.

use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_GATE_VERDICT};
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

/// The bytes of an episode archive that is no database.
pub const NOT_A_DATABASE_BYTES: &[u8] = b"this file is not a sqlite database\n";

/// The error a reader of the episode archive at `archive` fails on when SQLite answers `sqlite`
/// for it (the shared `NOT_A_DATABASE` for a file holding [`NOT_A_DATABASE_BYTES`]): the file
/// named, and how to read the log alone.
pub fn unreadable_archive(archive: impl std::fmt::Display, sqlite: &str) -> String {
    format!(
        "the episode archive {archive} could not be read: event store: {sqlite}; move it aside \
         with its -wal and -shm to read the log alone"
    )
}
