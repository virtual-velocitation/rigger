//! The source-hygiene check of a retired cargo feature, shared by the suites that retire one
//! (`tests/kurrentdb_always_available.rs`, `tests/symbols_feature_retired.rs`,
//! `tests/turbovec_retired.rs`).
//! Mounted once by `tests/all.rs`; a suite reaches it with `use crate::retired_feature;`.
//! It drives `common::repo`'s walker.

use std::path::PathBuf;

use crate::common::repo::for_each_rs_file;

/// No line under `src/` still gates on a retired cargo feature ([`assert_no_line_gates_on`]).
pub fn assert_no_src_line_gates_on(gates: &[&str], why: &str) {
    assert_no_line_gates_on(&["src"], gates, why);
}

/// No line of a `.rs` file under the repository's `dirs` still gates on a retired cargo feature:
/// none whose text, with every whitespace character removed (so `feature="x"` and
/// `feature = "x"` both match), contains any of `gates`. `why` states the retirement for the
/// failure message, which then lists the offending `path:line`s.
pub fn assert_no_line_gates_on(dirs: &[&str], gates: &[&str], why: &str) {
    let mut offenders = Vec::new();
    for dir in dirs {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(dir);
        for_each_rs_file(&root, &mut |path, text| {
            for (idx, line) in text.lines().enumerate() {
                let squeezed: String = line.chars().filter(|c| !c.is_whitespace()).collect();
                if gates.iter().any(|gate| squeezed.contains(gate)) {
                    offenders.push(format!("{}:{}", path.display(), idx + 1));
                }
            }
        });
    }
    assert!(offenders.is_empty(), "{why} Offending lines: {offenders:?}");
}
