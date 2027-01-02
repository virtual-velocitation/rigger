//! Rigger's persistence adapters, ring 3 of the workspace: the event-store backends behind the
//! `EventStore` interface, the one SQLite opener every store connection goes through, the write
//! halves of the run, spawn, progress, message and listening vocabularies, and the machine-global
//! instance registry. They know rusqlite, the filesystem, the domain, the user's home directory
//! (`rigger_os::home_dir`), whether a registry temp's writer is still alive
//! (`rigger_os::os_process::start_time`) and whether the clone another run was started from still
//! stands (`rigger_os::host::clone_is_gone`); the root `rigger` crate re-exports every module
//! under its historical path.

pub mod eventstore;
/// What a clone chose to listen to (spec 223), written and listed: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod listening_store;
/// The one advisory lock-file guard every rigger lock is held through: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod lockfile;
/// Messages between the orchestrators of a project's clones (spec 216), sent from this machine: see that
/// module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod message_store;
/// The domain's rules for what a spawn says of its progress: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod progress_store;
/// The move of a project's record from its local file onto a server (spec 217): see that module's
/// own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod record_move;
/// Machine-global instance registry (spec 50): credential-free discovery metadata so a single
/// machine-level dash can find every local project's runs (and any configured shared store)
/// without a coordination protocol. Discovery only - never a source of truth, never a credential.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod registry;
/// A run started on this machine: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod run_store;
/// The domain's rules for a spawn's request and its result: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod spawn_store;
/// The one opener every SQLite store connection goes through: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod sqlite;

// The domain modules the moved code names by their historical `crate::` paths.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::{contextgraph, progress};
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_domain::{retention, run};
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
mod spawn {
    /// The minimal request the spawn store's tests build, defined once with the shared fixtures.
    pub(crate) use crate::test_support::test_request;
    pub use rigger_domain::spawn::*;
}
#[cfg(test)]
use rigger_domain::test_cases;

/// The fixtures an inline `#[cfg(test)]` module shares with the root crate's tests, compiled
/// here from the same files. They name the crate as `rigger::...`, which
/// `extern crate self as rigger` makes resolve to this crate, whose modules sit at the same
/// paths the root facade re-exports them under. Only the store-gated modules' tests use them, so
/// they compile where those modules do.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
extern crate self as rigger;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/episodes.rs"]
mod episode_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/events.rs"]
mod event_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/kurrentdb.rs"]
mod kurrentdb_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/page.rs"]
mod page_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/questions.rs"]
mod questions_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/spawn.rs"]
mod spawn_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/sqlite.rs"]
mod sqlite_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
mod test_support {
    pub use crate::episode_fixtures::*;
    pub use crate::event_fixtures::*;
    pub use crate::kurrentdb_fixtures::*;
    pub use crate::page_fixtures::*;
    pub use crate::questions_fixtures::*;
    pub use crate::spawn_fixtures::*;
    pub use crate::sqlite_fixtures::*;
}
