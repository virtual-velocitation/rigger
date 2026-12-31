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
mod panic_message;
mod production_boundary;
mod project_skill;
mod python_definition_sources;
mod qualified_sources;
mod questions;
mod readers_source;
mod resolver_tree;
mod rust_definition_sources;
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
pub use panic_message::*;
pub use production_boundary::*;
pub use project_skill::*;
pub use python_definition_sources::*;
pub use qualified_sources::*;
pub use questions::*;
pub use readers_source::*;
pub use resolver_tree::*;
pub use rust_definition_sources::*;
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
mod passed_over;
#[cfg(any(feature = "store", not(feature = "core")))]
mod plan_critique;
#[cfg(any(feature = "store", not(feature = "core")))]
mod sqlite;
#[cfg(any(feature = "store", not(feature = "core")))]
mod store;
#[cfg(any(feature = "store", not(feature = "core")))]
mod write_lock;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use build_cache_guard::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use canary::*;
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
pub use passed_over::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use plan_critique::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use sqlite::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use store::*;
#[cfg(any(feature = "store", not(feature = "core")))]
pub use write_lock::*;

/// The persona `text`, which `at` names, holds each sentence of `holds` once, under its critique
/// section, and none of `leaves`. It lives here, beside the re-exports, because only the root
/// tests call it and it reads `rigger::wave`, which the crates mounting the instruction fixtures
/// one at a time need not name.
pub fn assert_holds_its_critique_method(at: &str, text: &str, holds: &[&str], leaves: &[&str]) {
    let whole = rigger::wave::normalize_ws(text);
    let section = rigger::wave::normalize_ws(markdown_section(text, WHEN_YOU_CRITIQUE_HEADING));
    for sentence in holds {
        assert_eq!(
            (
                section.matches(sentence).count(),
                whole.matches(sentence).count()
            ),
            (1, 1),
            "{at} holds {sentence:?} once, under its critique section:\n{section}"
        );
    }
    for sentence in leaves {
        assert_eq!(
            whole.matches(sentence).count(),
            0,
            "{at} leaves {sentence:?} to the other role"
        );
    }
}

/// The text of the README in `root`'s operator instruction directory. It lives here, beside the
/// re-exports, because it reads through two areas' fixtures ([`read_text`] and
/// [`instructions_dir`]) that other crates mount one at a time.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn instructions_readme_text(root: &std::path::Path) -> String {
    read_text(&instructions_dir(root).join(rigger::config_store::INSTRUCTIONS_README))
}
