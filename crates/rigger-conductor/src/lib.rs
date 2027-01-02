//! Rigger's application ring, ring 2 of the workspace: the conductor, the top-level use case
//! that walks the stage DAG, runs each stage's agent through the `AgentDriver` interface and its gates
//! through the gate runner, advances units under the safety rails and emits the event stream the
//! ledger and the context graph project from. It names no adapter: what it asks of the world it is
//! handed in [`conductor::Deps`]. The root `rigger` crate re-exports it under its historical
//! `rigger::conductor` path.

#[cfg(any(feature = "store", not(feature = "core")))]
pub mod asked;
/// Spec 16 unit 2 - the partitioning + routing SAFETY EVAL (architecture 5.5.8). A GATE, not a
/// runtime surface: it is compiled ONLY under `cfg(test)` and adds no API and no event. It
/// authorizes unit 3 wiring
/// `blast_radius` into the conductor by proving the safe view carries every text hit of a span
/// the index cannot resolve and the structural set of one it can, and that the
/// safe-superset partitioning retains parallelism and a non-collapsed tier split.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
mod blast_radius_eval;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod canary_store;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod conductor;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod held;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod hold_controller;
/// A map over a slice on several threads, its results in the slice's order.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod parallel;
/// The conductor's and the canary's prompt texts (spec 121): the protocols, the retry and
/// review-round blocks, the grounding sections and the plan-critique and canary prompts, each one
/// const whose doc comment opens with its class.
pub mod prompt_surface;
#[cfg(any(feature = "store", not(feature = "core")))]
mod replay_keys;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod room;
/// The per-run verdict key and the MAC every gate verdict the driver records carries.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod verdict_mac;

// The modules the moved code names by their historical `crate::` paths.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_agent_host::driver;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_config::config_store;
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_domain::spawn_store;
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_domain::{
    blocker, canary, config, failure, ingest, instructions, ledger, metrics, playbooks, retention,
    run, safety,
};
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::{spec, test_cases};
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_os::spawn_files;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_persistence::run_store;
#[cfg(any(feature = "store", not(feature = "core")))]
mod contextgraph {
    pub use rigger_domain::contextgraph::*;
    /// The one emit guard the tests bind a run's `Deps::check_emit` to, as the composition root
    /// does.
    #[cfg(test)]
    pub use rigger_graph::contextgraph::check_emit;
    /// The SQLite projector the tests project the run's events through.
    #[cfg(test)]
    pub use rigger_graph::contextgraph::sqlite;
}
#[cfg(any(feature = "store", not(feature = "core")))]
mod eventstore {
    /// The append-only double the seam tests share, defined once with the fixtures.
    #[cfg(test)]
    pub(crate) use crate::test_support::SilentStore;
    pub use rigger_domain::eventstore::*;
    /// The stores the tests run over.
    #[cfg(test)]
    pub use rigger_persistence::eventstore::*;
}
#[cfg(any(feature = "store", not(feature = "core")))]
mod gate {
    pub use rigger_domain::gate::*;
    /// The runner the tests run a gate's own command through.
    #[cfg(test)]
    pub use rigger_gates::gate::*;
}
#[cfg(any(feature = "store", not(feature = "core")))]
mod grounder {
    pub use rigger_domain::grounder::*;
    /// The grounders the tests ground a run through.
    #[cfg(test)]
    pub use rigger_grounder::grounder::*;
}
#[cfg(any(feature = "store", not(feature = "core")))]
mod spawn {
    /// The minimal request the tests build, defined once with the shared fixtures.
    #[cfg(test)]
    pub(crate) use crate::test_support::test_request;
    pub use rigger_domain::spawn::*;
}

#[cfg(any(feature = "store", not(feature = "core")))]
mod worktree {
    pub use rigger_domain::worktree::*;
    /// The trees git keeps, which the tests run over.
    #[cfg(test)]
    pub use rigger_worktree::worktree::*;
}

/// The fixtures an inline `#[cfg(test)]` module shares with the root crate's tests, compiled
/// here from the same files. They name the crate as `rigger::...`, which
/// `extern crate self as rigger` makes resolve to this crate, whose modules sit at the same
/// paths the root facade re-exports them under.
#[cfg(test)]
extern crate self as rigger;
/// The plan-critique fixtures name this crate's texts as `rigger_conductor::...`, its name in the
/// root crate's tests, which this alias makes resolve here too.
#[cfg(test)]
extern crate self as rigger_conductor;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/build_env.rs"]
mod build_env_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/canary.rs"]
mod canary_fixtures;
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
#[path = "../../../tests/common/fixtures/fold.rs"]
mod fold_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[path = "../../../tests/common/fixtures/spawn_call.rs"]
mod spawn_call_fixtures;
// The scratch fixture the fold fixtures name through `super::`, compiled here from the same
// file as the root crate's tests.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[path = "../../../tests/common/fixtures/scratch.rs"]
mod scratch_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use scratch_fixtures::temp_root;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/git.rs"]
mod git_fixtures;
/// The ledger fixtures the fold report's test owing its rebuild shares with the root crate's
/// tests, compiled here from the same file.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code)]
#[path = "../../../tests/common/fixtures/ledger.rs"]
mod ledger_fixtures;
// The composed view the shared graph fixtures read a record half through.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use rigger_domain::{code_facts, code_view, composed};
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/graph.rs"]
mod graph_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/host.rs"]
mod host_fixtures;
// The reaper and the open-files reader the shared host fixtures name as `rigger::reap` and
// `rigger::holders`.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(unused_imports)]
use rigger_os::{holders, reap};
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/ingest.rs"]
mod ingest_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/instructions.rs"]
mod instructions_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/plan_critique.rs"]
mod plan_critique_fixtures;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/prompt_surface.rs"]
mod prompt_surface_fixtures;
#[cfg(test)]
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
    spawn_call_fixtures::hold_naming,
    spawn_fixtures::test_spawn_host,
};
// The needle the plan-critique fixtures name through `super::`.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use questions_fixtures::QUESTION_DATA;
// The fixtures the ledger fixtures name through `super::`.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
use fold_fixtures::{decision_json, event_of, folds, placed_at};
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
mod test_support {
    pub use crate::build_env_fixtures::*;
    pub use crate::canary_fixtures::*;
    pub use crate::conductor_fixtures::*;
    pub use crate::config_fixtures::*;
    pub use crate::event_fixtures::*;
    pub use crate::fold_fixtures::*;
    pub use crate::git_fixtures::*;
    pub use crate::graph_fixtures::*;
    pub use crate::host_fixtures::*;
    pub use crate::ingest_fixtures::*;
    pub use crate::instructions_fixtures::*;
    pub use crate::ledger_fixtures::*;
    pub use crate::plan_critique_fixtures::*;
    pub use crate::questions_fixtures::*;
    pub use crate::spawn_call_fixtures::*;
    pub use crate::spawn_fixtures::*;
}
