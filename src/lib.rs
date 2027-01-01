//! Rigger: a config-driven, event-sourced multi-agent dev-loop harness.
//!
//! Clean Architecture: the interfaces are traits (EventStore, ...), the adapters live
//! beside them, and the conductor is the top-level use case depending only on
//! interfaces. It generalizes a proven internal multi-agent dev-loop harness into a
//! standalone, config-driven product.

// THE FEATURE SPLIT (spec 93, criterion 1): a `core` module is either wholly listed
// below with NO cfg gate (the pure subset: model, queries, folds - none of them touch a
// file, a socket, a process or the clock) or wholly behind
// `#[cfg(any(feature = "store", not(feature = "core")))]` (every module that does). The
// predicate is `store OR NOT core`, not a bare `feature = "store"` check, so that a bare
// `--no-default-features` (store off, core also off) still builds every store-gated
// module - see the `store` feature's own doc in Cargo.toml for why. Never gated function
// by function: where a file mixed both (`spawn.rs`, `run.rs`, `progress.rs`), the impure
// half moved to its own `_store` file (`spawn_store`, `run_store`, `progress_store`).

#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_conductor::asked;
/// The write half of [`canary`] (spec 93, criterion 1): see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_conductor::canary_store;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_conductor::conductor;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_conductor::held;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_conductor::hold_controller;
/// The driver's per-run verdict key: a gate verdict counts only when it verifies under it.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_conductor::verdict_mac;
pub use rigger_config_files::config;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_config_files::config_store;
/// The console's view models and ONE FOLD (spec 93, criterion 4): the pure
/// reconstruction of unit statuses, current-blocker lines, the needs-you dock and
/// the statusline from a recorded event stream, shared between `rigger status`
/// and the Mission Control console page (specs 94-98). Always compiled (`core`):
/// no `rusqlite`, `tokio`, `std::fs`, `std::process`, `std::net` or clock read.
pub use rigger_console::console;
pub use rigger_domain::blocker;
pub use rigger_domain::canary;
pub use rigger_domain::code_facts;
pub use rigger_domain::code_view;
pub use rigger_domain::community;
pub use rigger_domain::composed;
pub use rigger_domain::concepts;
/// The one reader of `claude auth status --json` (spec 105): the login the hold probe reads and
/// the auth method `rigger validate` reports.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_driver::claude_auth;
/// The one reader of the models the session host offers, which `rigger run` reads as it starts.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_driver::claude_models;
/// How the session host takes a push, by which `rigger mcp` wakes an idle session.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_driver::claude_push;
/// The one reader of the lines a person typed in a session, which `rigger say --owner` passes on.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_driver::claude_typed;
/// The one reader of `claude --version`: the session host's version, which `rigger validate`
/// warns of and `rigger run` refuses to launch on when the installed hooks need a newer one.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_driver::claude_version;
/// The machine-wide build concurrency budget (spec 65): a flock-based slot directory that
/// caps how many actual compiler invocations run at once, across every rigger process on
/// the machine. Wired at the gate-build call site ([`crate::gate::ExecRunner::run`]) only -
/// slots bound builds, never agents.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::budget;
/// The process tree a session is started and ended through, and the one timed line reader over a
/// child's stream.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::child_tree;
/// The code store as the composition root wires it: one opener for every writer and reader.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod code_store;
pub mod contextgraph;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_dash::dash;
/// The self-documenting discipline pipeline (spec 20, unit 1): a typed, code-derived
/// context rendered into the `using-rigger` skill and the handbook discipline chapter,
/// so the operating discipline stays in lock-step with the code the binary runs on.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_domain::docs;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_driver::driver;
pub mod eventstore;
pub use rigger_domain::failure;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_gates_shell::gate;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod grounder;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_config_files::playbooks;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_dash::mcpserver;
/// The gate request interface the run's driver serves and `rigger gate` asks over.
pub use rigger_domain::gate_channel;
/// The hold probe's delay and its progress line (spec 105 RELEASE).
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_domain::hold_probe;
pub use rigger_domain::instructions;
pub use rigger_domain::labels;
pub use rigger_domain::ledger;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_domain::listening;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_domain::messages;
pub use rigger_domain::metrics;
pub use rigger_domain::obligations;
pub mod operator_lines;
pub use rigger_domain::progress;
pub use rigger_domain::questions;
/// The binary crate's prompt texts and [`prompt_surface::all_groups`], every crate's registry
/// groups (spec 121, criterion 16): see that module's own doc.
pub mod prompt_surface;
/// The classes of event (spec 107): the perception and episodic type lists and the ledger entry.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_domain::retention;
/// The review verdict and the meeting on a spec's text (spec 229): its record, where it stands and
/// what a seat is handed.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_domain::review;
pub use rigger_domain::run;
pub use rigger_domain::safety;
pub use rigger_domain::sleep_hold;
pub use rigger_domain::spec_path;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_driver::hooks;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_driver::liveness;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_driver::matters;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_driver::sidecar;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_grounder::ingest;
/// The combined lookup engine `rigger graph --lookup` and `rigger_graph`'s `lookup` answer through.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_grounder::lookup;
/// The detached start of a process that outlives its starter: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::detached;
/// The gate request channel's adapters: the driver's socket and the verb's request over it.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::gate_socket;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::holders;
/// The trigger an interactive interrupt fires: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::interrupt;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::keep_awake;
/// The login-start interface a run registers its relaunch with: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::login_start;
/// The one interface every fact about a running process is read through: see that module's own
/// doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::os_process;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::parallel;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::reap;
/// The whole-line writer for a stream other processes share: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::whole_line;
/// What a clone chose to listen to, written and listed: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_store_sqlite::listening_store;
/// The one advisory lock-file guard every rigger lock is held through: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_store_sqlite::lockfile;
/// Messages between the orchestrators of a project's clones: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_store_sqlite::message_store;
/// The write half of [`progress`] (spec 93, criterion 1): see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_store_sqlite::progress_store;
/// The move of a project's record from its local file onto a server: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_store_sqlite::record_move;
/// Machine-global instance registry (spec 50): credential-free discovery metadata so a single
/// machine-level dash can find every local project's runs (and any configured shared store)
/// without a coordination protocol. Discovery only - never a source of truth, never a credential.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_store_sqlite::registry;
/// The write half of [`run`] (spec 93, criterion 1): see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_store_sqlite::run_store;
pub mod spawn;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_domain::spec;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_domain::watch;
/// The wave logic, the plan-critique gate's recognition and the seats of a spec's meeting (spec 229).
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_domain::wave;
/// The driver-independent watchdog (spec 69, criterion 2): `rigger watch`'s pure
/// domain core - the five `rigger-watch-a-run` signals plus a store-integrity check,
/// folded from already-gathered inputs into one line per anomaly, with in-process
/// streaming dedup. Never touches the driver.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_process::subprocess;
/// The write half of [`spawn`] (spec 93, criterion 1): see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_store_sqlite::spawn_store;
/// The one opener every SQLite store connection goes through: see that module's own doc.
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_store_sqlite::sqlite;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use rigger_worktree_git::worktree;

/// Parameterised tests: one shared case helper, one generated `#[test]` per named case.
pub use rigger_domain::test_cases;

/// The fixtures an inline `#[cfg(test)]` module shares with the integration suites: ONE source
/// tree, `tests/common/fixtures/`, compiled into each test crate that needs it (the integration
/// suites through `tests/common/`, this library's and the binary's unit tests through a
/// `#[path]` module), so a fixture both sides use is defined exactly once. The fixtures name the
/// library as `rigger::...` - the dependency's name in every other test crate - which
/// `extern crate self as rigger` makes resolve here too.
#[cfg(test)]
extern crate self as rigger;
#[cfg(test)]
#[path = "../tests/common/fixtures/mod.rs"]
mod test_support;
