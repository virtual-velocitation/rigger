//! Rigger's agent-host adapters, ring 3 of the workspace: the drivers behind the `AgentDriver`
//! interface (the headless Claude Code host, the CLI, the Workflow and the replay driver), the
//! per-spawn liveness markers, a run's matters, the peers side-car, the installed Claude Code hooks
//! and the supervised child guard. They know `std::process`, the filesystem, the stores and the domain;
//! the root `rigger` crate re-exports every module under its historical path.

/// The session host, which binary it is and how it is started, and the one reader of `claude
/// auth status --json`: whether the operator's session is logged in, and the auth method it
/// reports.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod claude_auth;
/// The one reader of the models the session host offers: the value, the description and the
/// effort levels of each.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod claude_models;
/// How the session host takes a push from a server attached to a session, and how one is started to.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod claude_push;
/// The one reader of the lines a person typed in a session, as the session host recorded them.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod claude_typed;
/// The one reader of `claude --version`: the session host's version and whether the installed
/// hooks need a newer one.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod claude_version;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod driver;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod hooks;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod liveness;
/// A run's matters at a moment (spec 322): what has stopped or finished, who has it and when it
/// becomes the owner's.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod matters;
/// The driver's prompt texts (spec 121): the progress frame, the report verbs and the resume
/// note, each one const whose doc comment opens with its class.
pub mod prompt_surface;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod sidecar;

// The modules the moved code names by their historical `crate::` paths.
#[cfg(all(not(test), any(feature = "store", not(feature = "core"))))]
use rigger_domain::config;
#[cfg(all(not(test), any(feature = "store", not(feature = "core"))))]
use rigger_domain::contextgraph;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::retention;
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_domain::{agent, failure, hold_probe, ledger, progress, run};
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_os::{child_tree, reap, subprocess};
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_persistence::{progress_store, run_store, spawn_store};
#[cfg(any(feature = "store", not(feature = "core")))]
mod eventstore {
    /// The append-only double the seam tests share, defined once with the fixtures.
    #[cfg(test)]
    pub(crate) use crate::test_support::SilentStore;
    pub use rigger_persistence::eventstore::*;
}
#[cfg(any(feature = "store", not(feature = "core")))]
mod spawn {
    /// The minimal request the tests build, defined once with the shared fixtures.
    #[cfg(test)]
    pub(crate) use crate::test_support::test_request;
    pub use rigger_domain::spawn::*;
}
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::test_cases;
// The root-crate vocabulary the tests and the shared fixtures name (see the manifest's
// `rigger-root` dev-dependency).
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_root::{conductor, config, contextgraph, gate, worktree};

/// The fixtures an inline `#[cfg(test)]` module shares with the root crate's tests, compiled
/// here from the same files. They name the crate as `rigger::...`, which
/// `extern crate self as rigger` makes resolve to this crate, whose modules sit at the same
/// paths the root facade re-exports them under.
#[cfg(test)]
extern crate self as rigger;
/// The progress frame fixtures name this crate's texts as `rigger_agent_host::...`, its name in the
/// root crate's tests, which this alias makes resolve here too.
#[cfg(test)]
extern crate self as rigger_agent_host;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/conductor.rs"]
mod conductor_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/config.rs"]
mod config_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/events.rs"]
mod event_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/git.rs"]
mod git_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/progress_frames.rs"]
mod progress_frame_fixtures;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/prompt_surface.rs"]
mod prompt_surface_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/questions.rs"]
mod questions_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/spawn.rs"]
mod spawn_fixtures;
// The config, git and spawn fixtures the conductor fixtures name through `super::`.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use {
    config_fixtures::{agent, gate_def, gate_def_inputs},
    git_fixtures::git_out,
    spawn_fixtures::test_spawn_host,
};
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
mod test_support {
    pub use crate::conductor_fixtures::*;
    pub use crate::event_fixtures::*;
    pub use crate::progress_frame_fixtures::*;
    pub use crate::questions_fixtures::*;
    pub use crate::spawn_fixtures::*;
}
