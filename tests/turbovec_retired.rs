//! Spec 57 - Retire turbovec: no source gates on the retired feature.
//!
//! The vector-embedding grounder and its `turbovec` cargo feature are retired. A
//! `#[cfg(feature = "turbovec")]` gate left anywhere under `src/` evaluates FALSE on the
//! undeclared feature and would silently compile the guarded code out of every build. The file is
//! not feature-gated, so it runs identically in both feature lanes.

use crate::retired_feature;
use retired_feature::assert_no_src_line_gates_on;

/// SOURCE HYGIENE (spec 57): retiring the cargo feature is only half the story - NO
/// `#[cfg(feature = "turbovec")]` (nor `cfg!(feature = "turbovec")`, nor the `not(...)`
/// form) may remain anywhere under `src/`. A lingering gate would be WORSE than a dead
/// flag: a `cfg(feature = "...")` predicate on a feature that no longer exists always
/// resolves deterministically (the positive form to FALSE, the `not` form to TRUE), so it
/// would silently compile the guarded code into or out of every build with no error. Space-insensitive so it catches `feature="turbovec"` too.
#[test]
fn no_source_still_gates_on_the_retired_turbovec_feature() {
    assert_no_src_line_gates_on(
        &["feature=\"turbovec\""],
        "the `turbovec` cargo feature is retired (spec 57), so no source may still gate on it - \
         a `cfg(feature = \"turbovec\")` predicate on a now-undefined feature resolves \
         deterministically and silently compiles the guarded code in or out of every build.",
    );
}
