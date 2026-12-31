//! Spec 47 - KurrentDB is always available: packaging invariants.
//!
//! The shared-store capability (many users' rigger instances appending to one
//! KurrentDB so agent context is shared across a team) is a first-class product
//! capability. A consumer who installs the DEFAULT build must be able to point at a
//! shared store with a runtime flag, never a recompile - so the adapter compiles
//! into every build and its old build-time cargo feature is retired.
//!
//! Two properties hold it: the adapter resolves as a public symbol of the library in every lane,
//! and no source gates on the retired `kurrentdb` feature. The file is not feature-gated, so it
//! runs identically in both feature lanes.

use crate::retired_feature;
use retired_feature::assert_no_src_line_gates_on;

/// LIBRARY-CONSUMER EDGE (spec 47): retiring the cargo feature un-gates
/// `pub mod kurrentdb` (`src/eventstore/mod.rs`), so a downstream crate that embeds the
/// harness "imports the same modules from the rigger crate directly" (architecture) -
/// no `-F kurrentdb` recompile. This ungated test crate IS such a consumer. Naming the
/// fully-qualified path `rigger::eventstore::kurrentdb::Store::open` forces the compiler
/// to resolve the adapter as a PUBLIC, unconditionally-compiled module: if a regression
/// re-gated it behind `#[cfg(feature = ...)]`, this would fail to COMPILE in the
/// `--no-default-features` lane, so its compilation is the guarantee. The runtime check
/// only proves the resolved symbol is a real function pointer (never null); opening a
/// real backend needs a server, so it is not called here.
///
/// This is the LIBRARY edge, distinct from the binary's internal `open_store` unit
/// test: an internal caller says nothing about the module's visibility to an external
/// crate, which is exactly the embed-the-harness promise spec 47 makes.
#[test]
fn kurrentdb_adapter_is_a_public_library_symbol_in_every_lane() {
    // The type annotation coerces the zero-sized fn item to a fn pointer; the `_`
    // infers the adapter's error type without naming it, so this stays robust to that
    // type's visibility.
    let open: fn(&str) -> Result<rigger::eventstore::kurrentdb::Store, _> =
        rigger::eventstore::kurrentdb::Store::open;
    assert!(
        open as usize != 0,
        "the adapter's `open` constructor must resolve as a public library symbol (spec 47)"
    );
}

/// SOURCE HYGIENE (spec 47): retiring the cargo feature is only half the story - NO
/// `#[cfg(feature = "kurrentdb")]` (nor `cfg!(feature = "kurrentdb")`) may remain
/// anywhere under `src/`. A lingering gate would be WORSE than a dead flag: a
/// `cfg(feature = "...")` predicate on a feature that no longer exists always evaluates
/// FALSE, so it would silently compile the guarded code OUT of every build - the adapter
/// (or any code it still gated) would vanish with no error and no failing build. The
/// Cargo.toml guard proves the feature is undeclared; this proves no source still
/// branches on it. Space-insensitive so it catches `feature="kurrentdb"` too.
#[test]
fn no_source_still_gates_on_the_retired_kurrentdb_feature() {
    assert_no_src_line_gates_on(
        &["cfg(feature=\"kurrentdb\"", "cfg!(feature=\"kurrentdb\""],
        "the `kurrentdb` cargo feature is retired (spec 47), so no source may still gate on it - \
         a `cfg(feature = \"kurrentdb\")` predicate on a now-undefined feature evaluates FALSE and \
         silently compiles the guarded code out of every build.",
    );
}
