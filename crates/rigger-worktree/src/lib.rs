//! Rigger's git worktree adapter, ring 3 of the workspace: the throwaway per-unit worktree,
//! its landing onto the run branch, the scratch root it lives under and every reclaim of the
//! scratch it leaves. It knows git, the filesystem, the process adapters, a
//! spawn's file names and the domain; the root `rigger` crate re-exports it
//! under its historical `rigger::worktree` path.

#[cfg(any(feature = "store", not(feature = "core")))]
pub mod discover;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod tree_source;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod trees;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod worktree;

// The modules the moved code names by their historical `crate::` paths.
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_domain::{config, eventstore, gate};
#[cfg(any(feature = "store", not(feature = "core")))]
mod spawn {
    /// The minimal request the tests build, defined once with the shared fixtures.
    #[cfg(test)]
    pub(crate) use crate::test_support::test_request;
    pub use rigger_domain::spawn::*;
}
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::test_cases;
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_os::{reap, spawn_files, subprocess};
// The open-files reader the shared host fixtures name as `rigger::os_process`.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_os::os_process;

/// The fixtures an inline `#[cfg(test)]` module shares with the root crate's tests, compiled
/// here from the same files. They name the crate as `rigger::...`, which
/// `extern crate self as rigger` makes resolve to this crate, whose modules sit at the same
/// paths the root facade re-exports them under.
#[cfg(test)]
extern crate self as rigger;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/git.rs"]
mod git_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/host.rs"]
mod host_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/spawn_request.rs"]
mod spawn_request_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[path = "../../../tests/common/fixtures/worktree_race.rs"]
mod worktree_race_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
mod test_support {
    pub use crate::git_fixtures::*;
    pub use crate::host_fixtures::*;
    pub use crate::spawn_request_fixtures::*;
    pub use crate::worktree_race_fixtures::*;
}
