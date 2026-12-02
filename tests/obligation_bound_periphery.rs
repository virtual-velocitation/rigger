//! Periphery for spec 138, THE AGE BOUND MARKS OVERDUE: the age bound a project's on-disk
//! `.rigger/workflow.yml` declares, read through `config_store::read_scratch_defaults` and
//! `rigger::obligations::bound`, judging and rendering an obligation landed through the built
//! `rigger emit` and folded from the on-disk run read.
//!
//! OWNED HERE: the seam from the workflow file to `bound`, `overdue` and `line` over a folded
//! obligation's age, on both sides of the bound.
//!
//! NOT OWNED HERE: `bound`, `overdue` and `line` over hand-built values (`rigger-domain`'s
//! `obligations.rs` tests), the key's parse table (`rigger-config-files`' `config_store.rs`
//! tests), and any command printing an obligation (spec 138's owed, prime and watch criteria).

use std::time::Duration;

use crate::common;

use common::cli::{
    emit, obligation_recorded_at, open_obligations_at, seed_run_events, temp_store_project,
};
use common::fixtures::{an_owed, obligation_payload};
use rigger::config::{RIGGER_DIR, WORKFLOW_FILE};
use rigger::config_store::read_scratch_defaults;
use rigger::obligations::{bound, line, overdue};

/// Given an obligation the operator emitted 90 seconds before the fold, when its age bound is
/// read from the project's workflow file, then it is overdue, and its line carries ` OVERDUE`,
/// exactly when the declared bound is below 90 seconds; no workflow file and a bound of 0 are no
/// bound.
#[test]
fn an_obligation_older_than_the_workflow_bound_renders_overdue() {
    let dir = temp_store_project();
    let root = dir.path();
    seed_run_events(
        root,
        &[("RunStarted", r#"{"run":"r1","criteria":["crit"]}"#)],
    );
    emit(
        root,
        "DecisionMade",
        &obligation_payload(&an_owed()).to_string(),
    );
    let now = obligation_recorded_at(root) + Duration::from_secs(90);
    let [aged] = <[_; 1]>::try_from(open_obligations_at(root, now))
        .expect("the one emitted obligation is open");
    let rigger_dir = root.join(RIGGER_DIR);
    let workflow = rigger_dir.join(WORKFLOW_FILE);
    let unmarked = "90s d-x operator: s (why: r; closes: c)";
    let marked = "90s d-x OVERDUE operator: s (why: r; closes: c)";
    // (the case, the declared bound or no workflow file, the bound read, overdue, the line)
    let cases = [
        ("no workflow file", None, None, false, unmarked),
        ("a bound of 0", Some(0), None, false, unmarked),
        ("a second below the age", Some(89), Some(89), true, marked),
        ("at the age", Some(90), Some(90), false, unmarked),
        (
            "a second above the age",
            Some(91),
            Some(91),
            false,
            unmarked,
        ),
    ];
    for (case, declared, read, is_overdue, expected_line) in cases {
        match declared {
            Some(secs) => std::fs::write(
                &workflow,
                format!("defaults:\n  obligation_age_bound: {secs}\n"),
            )
            .unwrap(),
            None if workflow.exists() => std::fs::remove_file(&workflow).unwrap(),
            None => {}
        }
        let bound = bound(&read_scratch_defaults(&rigger_dir).unwrap());
        assert_eq!(
            (bound, overdue(aged.age, bound), line(&aged, bound)),
            (
                read.map(Duration::from_secs),
                is_overdue,
                expected_line.to_string()
            ),
            "{case}"
        );
    }
}
