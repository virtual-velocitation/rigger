//! Rigger's delivery ring, ring 4 of the workspace: the HTTP dashboard (the Mission
//! Control console page, with the console core's WebAssembly module the build script embeds, and
//! the read-only JSON routes) and the MCP server the agents talk to. It reaches
//! the conductor's use cases and the adapters it reads through; the root `rigger` crate
//! re-exports both modules under their historical `rigger::dash` and `rigger::mcpserver` paths.

#[cfg(any(feature = "store", not(feature = "core")))]
pub mod dash;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod mcpserver;
// The dash's prompt texts (spec 121): every tool and `inputSchema` property description the MCP
// server advertises, each one const whose doc comment opens with its class.
pub mod prompt_surface;

// The modules the moved code names by their historical `crate::` paths.
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_conductor::conductor;
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_console::console;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::ingest;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::retention;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::test_cases;
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_domain::{blocker, ledger, matters, metrics, progress, run, sidecar};
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_grounder::grounder;
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_os::os_process;
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_persistence::{progress_store, registry};
#[cfg(any(feature = "store", not(feature = "core")))]
mod contextgraph {
    pub use rigger_domain::contextgraph::*;
    /// The SQLite projector the tests fold events through.
    #[cfg(test)]
    pub use rigger_graph::contextgraph::sqlite;
}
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

/// The fixtures an inline `#[cfg(test)]` module shares with the root crate's tests, compiled
/// here from the same files. They name the crate as `rigger::...`, which
/// `extern crate self as rigger` makes resolve to this crate, whose modules sit at the same
/// paths the root facade re-exports them under.
#[cfg(test)]
extern crate self as rigger;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[path = "../../../tests/common/fixtures/canned_reply.rs"]
mod canned_reply_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/events.rs"]
mod event_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/fold.rs"]
mod fold_fixtures;
// The scratch fixture the fold fixtures name through `super::`, compiled here from the same
// file as the root crate's tests.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[path = "../../../tests/common/fixtures/scratch.rs"]
mod scratch_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use scratch_fixtures::temp_root;
// The composed view the shared graph fixtures read a record half through.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::{code_facts, code_view, composed};
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/graph.rs"]
mod graph_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/obligations.rs"]
mod obligation_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/prompt_surface.rs"]
mod prompt_surface_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/questions.rs"]
mod questions_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/shown.rs"]
mod shown_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/spawn.rs"]
mod spawn_fixtures;
// The planted tree fixtures the shown tree is built from, named through `super::`.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use graph_fixtures::{planted_file, PlantedTree};
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[path = "../../../tests/common/fixtures/whole_line.rs"]
mod whole_line_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
mod test_support {
    pub use crate::canned_reply_fixtures::*;
    pub use crate::event_fixtures::*;
    pub use crate::fold_fixtures::*;
    pub use crate::graph_fixtures::*;
    pub use crate::obligation_fixtures::*;
    pub use crate::questions_fixtures::*;
    pub use crate::shown_fixtures::*;
    pub use crate::spawn_fixtures::*;
    pub use crate::whole_line_fixtures::*;
}
