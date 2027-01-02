//! Test fixtures shared by the integration suites AND the crate's own inline `#[cfg(test)]`
//! modules - the one definition of every fixture both sides need.
//!
//! This tree is compiled into three kinds of test crate: each integration suite (through
//! `tests/common/mod.rs`), the library's unit tests and the binary's unit tests (each through a
//! `#[cfg(test)] #[path = ...] mod test_support;`). It therefore names the library only as
//! `rigger::...`, which resolves in all three (the library aliases itself with
//! `extern crate self as rigger`). A submodule that builds `store`-gated types carries the same
//! gate as those types, so every feature lane compiles exactly the fixtures it can use.
//! Every fixture is reachable at this module's root - re-exported flat, or defined here when it
//! reads through two submodules' fixtures - so a caller never spells the submodule path.

#![allow(dead_code, unused_imports)]

mod build_env;
mod caller_sources;
mod canned_reply;
mod config;
mod csharp_definition_sources;
mod dir_listing;
mod docs_overlay;
mod events;
mod extraction_tree;
mod extractor_stub;
mod extractors;
mod git;
mod go_definition_sources;
mod graph;
mod hold_probe;
mod host;
mod instructions;
mod item_reap;
mod js_ts_definition_sources;
mod language_markers;
mod liveness;
mod manifest;
mod name_filter_sources;
mod obligations;
mod orphan_sweep;
mod page;
mod panic_message;
mod production_boundary;
mod project_skill;
mod python_definition_sources;
mod qualified_sources;
mod questions;
mod readers_source;
mod resolver_tree;
mod rust_definition_sources;
mod rust_set;
mod scratch;
#[cfg(any(feature = "store", not(feature = "core")))]
mod shown;
mod spawn;
mod text_scan;
pub use build_env::*;
pub use caller_sources::*;
pub use canned_reply::*;
pub use config::*;
pub use csharp_definition_sources::*;
pub use dir_listing::*;
pub use docs_overlay::*;
pub use events::*;
pub use extraction_tree::*;
pub use extractor_stub::*;
pub use extractors::*;
pub use git::*;
pub use go_definition_sources::*;
pub use graph::*;
pub use hold_probe::*;
pub use host::*;
pub use instructions::*;
pub use item_reap::*;
pub use js_ts_definition_sources::*;
pub use language_markers::*;
pub use liveness::*;
pub use manifest::*;
pub use name_filter_sources::*;
pub use obligations::*;
pub use orphan_sweep::*;
pub use page::*;
pub use panic_message::*;
pub use production_boundary::*;
pub use project_skill::*;
pub use python_definition_sources::*;
pub use qualified_sources::*;
pub use questions::*;
pub use readers_source::*;
pub use resolver_tree::*;
pub use rust_definition_sources::*;
pub use rust_set::*;
pub use scratch::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use shown::*;
pub use spawn::*;
pub use text_scan::*;

#[cfg(any(feature = "store", not(feature = "core")))]
mod build_cache_guard;
#[cfg(any(feature = "store", not(feature = "core")))]
mod canary;
#[cfg(any(feature = "store", not(feature = "core")))]
mod catch_up_lines;
#[cfg(any(feature = "store", not(feature = "core")))]
mod conductor;
#[cfg(any(feature = "store", not(feature = "core")))]
mod critique;
#[cfg(any(feature = "store", not(feature = "core")))]
mod cursor;
#[cfg(any(feature = "store", not(feature = "core")))]
mod episodes;
#[cfg(any(feature = "store", not(feature = "core")))]
mod fold;
#[cfg(any(feature = "store", not(feature = "core")))]
mod ingest;
#[cfg(any(feature = "store", not(feature = "core")))]
mod kurrentdb;
#[cfg(any(feature = "store", not(feature = "core")))]
mod ledger;
#[cfg(any(feature = "store", not(feature = "core")))]
mod parked_spawns;
#[cfg(any(feature = "store", not(feature = "core")))]
mod passed_over;
#[cfg(any(feature = "store", not(feature = "core")))]
mod plan_critique;
#[cfg(any(feature = "store", not(feature = "core")))]
mod progress_frames;
#[cfg(any(feature = "store", not(feature = "core")))]
mod spawn_call;
#[cfg(any(feature = "store", not(feature = "core")))]
mod sqlite;
#[cfg(any(feature = "store", not(feature = "core")))]
mod store;
#[cfg(any(feature = "store", not(feature = "core")))]
mod worktree_race;
#[cfg(any(feature = "store", not(feature = "core")))]
mod write_lock;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use build_cache_guard::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use canary::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use catch_up_lines::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use conductor::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use critique::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use cursor::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use episodes::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use fold::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use ingest::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use kurrentdb::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use ledger::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use parked_spawns::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use passed_over::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use plan_critique::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use progress_frames::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use spawn_call::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use sqlite::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use store::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use worktree_race::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use write_lock::*;

/// The text of the README in `root`'s operator instruction directory. It lives here, beside the
/// re-exports, because it reads through two areas' fixtures ([`read_text`] and
/// [`instructions_dir`]) that other crates mount one at a time.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn instructions_readme_text(root: &std::path::Path) -> String {
    read_text(&instructions_dir(root).join(rigger::config_store::INSTRUCTIONS_README))
}

/// A LOG OF TWO CLONES AND AN OLDER RIGGER, which names no clone: a question the clone `b` asked before
/// any run and its answer since, the starts of `a`'s run, of one that names no clone and of `b`'s run in
/// that order, each with an agent at work, records of each run after every later start, and a later run of
/// each. Each run's id is its clone's letter and its number, or `old`. The clones are at the paths
/// `clones` on the machine `host`; `a`'s first start, and both of `b`'s, are in their clone's group where
/// `grouped`. It lives here as [`instructions_readme_text`] does.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn a_shared_log(
    clones: [&str; 2],
    host: &str,
    grouped: bool,
) -> Vec<rigger::eventstore::Event> {
    use rigger::eventstore::META_GROUP;
    let clone_of = |run: &str| clones[usize::from(run.starts_with('b'))];
    let of = |run: &str, event| of_run(event, run, clone_of(run)).with_meta("host", host);
    let bare = |run: &str| of(run, run_started(run, &[]));
    let start = |run: &str| {
        let whose = rigger::run::stamp::Stamp::of_clone(clone_of(run), host, None);
        match grouped {
            true => bare(run).with_meta(META_GROUP, whose.starts_group()),
            false => bare(run),
        }
    };
    let unit = |id: &str| ev_value("UnitStarted", serde_json::json!({"id": id}));
    let agent = |run: &str| {
        let id = format!("{run}/implementer#0");
        let asked = serde_json::json!({"id": id, "unit": run, "stage": run, "prompt": "go"});
        ev_value("SpawnRequested", asked)
    };
    let note = |run: &str, id: &str| of(run, unit(id));
    let by_b = |data| of_run(ev_value("DecisionMade", data), "", clones[1]).with_meta("host", host);
    let perceived = || ev(rigger::retention::TYPE_GENERATION_INGESTED, "{}");
    vec![
        unit("before"),
        by_b(asking_about("q-b", "specs/x.md")),
        start("a-1"),
        of("a-1", agent("a-1")),
        perceived(),
        ev("RunStarted", r#"{"run":"old"}"#),
        agent("old"),
        note("a-1", "a-u1"),
        start("b-1"),
        of("b-1", agent("b-1")),
        by_b(answering("an-b", "q-b", "go on")),
        of("b-1", ev("DecisionMade", r#"{"id":"d-b"}"#)),
        unit("old-u1"),
        note("a-1", "a-u2"),
        bare("a-2"),
        of("a-2", agent("a-2")),
        note("a-1", "a-u3"),
        perceived(),
        start("b-2"),
        note("a-2", "a-u1"),
        note("b-2", "b-u1"),
    ]
}
