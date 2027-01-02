//! Rigger's domain: the entities and use-case rules, ring 1 of the workspace. Nothing here
//! touches a file, a process, the network, the clock, a store or the agent host; the root
//! `rigger` crate re-exports the modules it names under their historical path.

/// The agent-host interface: the `AgentDriver` trait, its options, result and error, and the park and
/// failure-class sentinels that cross it.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod agent;
pub mod blocker;
pub mod canary;
pub mod code_facts;
pub mod code_graph;
pub mod code_view;
/// Deterministic coupling-community detection (spec 53, the CODE lens): the offline pass that
/// groups code entities and files by how densely they call and reference one another, regardless of
/// directory, and records the result as `CommunityAssigned` events the always-compiled fold turns
/// into `IN_COMMUNITY` membership edges. Always compiled and proven in both feature lanes.
pub mod community;
pub mod composed;
pub mod concepts;
pub mod config;
pub mod contextgraph;
pub mod cycle;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod docs;
pub mod eventstore;
pub mod failure;
/// The gate model: what a gate is, the interface one runs through, and the environment and build
/// budget it runs under.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod gate;
/// The gate request interface: how `rigger gate` asks the run's driver to gate a unit's commit.
pub mod gate_channel;
pub mod glob;
/// The grounding interface: the `Grounder` trait and the plain values it returns.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod grounder;
pub mod groupings;
/// The one stable hash, FNV-1a/64: always compiled, so every lane derives its ids through it.
pub mod hash;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod hold_probe;
/// The ingest fold rules (spec 45): the replay-key vocabulary and the project-scoped suppression
/// predicate the live run and the standalone `rigger graph build` both seed from.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod ingest;
/// Instruction injection: the built-in engineering law, working discipline and communication
/// discipline, each unless a same-named operator file replaces or switches it off, and every
/// other `.rigger/instructions/*.md` file, layered into every spawned agent's system prompt; a
/// same-named file is never layered itself. It also holds the seat's built-in list, resolved by
/// the same rule, which reaches no spawn.
pub mod instructions;
/// What a message is about and what a clone listens to (spec 223): see that module's own doc.
pub mod labels;
pub mod ledger;
/// What a clone chose to listen to (spec 223): see that module's own doc.
pub mod listening;
/// When a spawn's silence is a fault: the rules over its records and its marker's times.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod liveness;
/// The combined lookup interface: the `Lookup` trait one call answers graph, text and prose through.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod lookup;
/// A run's matters at a moment (spec 322): what has stopped or finished, who has it and when it
/// becomes the owner's.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod matters;
/// What is said and heard on the record (spec 216).
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod message_store;
/// What the orchestrators of a project's clones say to each other (spec 216).
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod messages;
pub mod metrics;
mod near;
pub mod obligations;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod playbooks;
pub mod progress;
/// What a spawn says of its progress, kept on a store of its own.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod progress_store;
/// The prompt-surface registry (spec 121): the `Group` type, `fill`, and the domain's own prompt
/// texts, each one const whose doc comment opens with its class.
pub mod prompt_surface;
pub mod questions;
pub mod quoting;
pub mod reply;
pub mod resolve;
/// The classes of event (spec 107): the perception and episodic type lists and the ledger entry
/// of perception. Under `ingest`'s gate, whose derived index it cites.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod retention;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod review;
pub mod run;
pub mod run_at;
/// A run started, adopted, re-pinned and held on the record.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod run_store;
pub mod safety;
/// What a run's agents decided, learned and found: read from the log, labelled and ranked.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod sidecar;
/// The keep-awake interface (spec 105): the hold a run's driver takes so the machine does not sleep.
pub mod sleep_hold;
pub mod spawn;
/// A spawn's request and its result put on the record.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod spawn_store;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod spec;
pub mod spec_path;
/// What an agent at work is told of what the operator records (spec 211) and of what others say and
/// decide about its piece's files (spec 225).
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod telling;
pub mod test_view;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod watch;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod wave;
/// The worktree adapter's error value the agent interface's `Error` converts from.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod worktree;

/// Parameterised tests: one shared case helper, one generated `#[test]` per named case.
mod test_cases;

/// The fixtures an inline `#[cfg(test)]` module shares with the root crate's tests: the files of
/// `tests/common/fixtures/` this crate's tests read, compiled here from the same files. They name the
/// crate as `rigger::...`, which `extern crate self as rigger` makes resolve to this crate, whose
/// modules sit at the same paths the root facade re-exports them under.
#[cfg(test)]
extern crate self as rigger;
/// The spawn fixtures name the domain's own types as `rigger_domain::...`, the dependency's name
/// in every other crate that compiles them, which this alias makes resolve to this crate too.
#[cfg(test)]
extern crate self as rigger_domain;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[path = "../../../tests/common/fixtures/build_declarations.rs"]
mod build_declarations;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/critique.rs"]
mod critique_fixtures;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/events.rs"]
mod event_fixtures;
#[cfg(test)]
#[path = "../../../tests/common/fixtures/extractors.rs"]
mod extractors_fixtures;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/graph.rs"]
mod graph_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/hold_probe.rs"]
mod hold_probe_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/ingest.rs"]
mod ingest_fixtures;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/instructions.rs"]
mod instructions_fixtures;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/obligations.rs"]
mod obligations_fixtures;
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/page.rs"]
mod page_fixtures;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/panic_message.rs"]
mod panic_message_fixtures;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/prompt_surface.rs"]
mod prompt_surface_fixtures;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/questions.rs"]
mod questions_fixtures;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/common/fixtures/spawn_request.rs"]
mod spawn_request_fixtures;
#[cfg(test)]
mod test_support {
    pub use crate::event_fixtures::*;
    pub use crate::extractors_fixtures::*;
    pub use crate::graph_fixtures::*;
    #[cfg(any(feature = "store", not(feature = "core")))]
    pub use crate::ingest_fixtures::*;
    pub use crate::instructions_fixtures::*;
    pub use crate::obligations_fixtures::*;
    #[cfg(any(feature = "store", not(feature = "core")))]
    pub use crate::page_fixtures::*;
    pub use crate::panic_message_fixtures::*;
    pub use crate::questions_fixtures::*;
    pub use crate::spawn_request_fixtures::*;
}
