//! Periphery for spec 138, THE OPEN FOLD: `rigger::obligations::open` over the run read of a temp
//! project's on-disk log, an obligation landed through the built `rigger emit`, before and after
//! the built `rigger reset --runs`.
//!
//! OWNED HERE: the fold over [`read_run`] of the real store keeping an obligation opened before the
//! latest `RunStarted`, and `reset --runs`, which prunes the graph alone, leaving what the fold
//! returns unchanged while it drops the obligation's dead-run node from the graph.
//!
//! NOT OWNED HERE: the fold's rows over hand-built events (`rigger-domain`'s `obligations.rs`
//! tests) and printing an obligation (spec 138's THE AGE BOUND MARKS OVERDUE).

use std::time::Duration;

use crate::common;

use common::cli::{
    open_graph, read_run_events, run_rigger, seed_run_events, temp_store_project, with_run_store,
};
use common::fixtures::{an_owed, obligation_payload, RecordsRead, OBLIGATION_ID};
use rigger::obligations::{open, Obligation, Owed};
use rigger::run::read::read_run;

/// Given an obligation the operator emitted in run r1, an ordinary decision after it and a later
/// `RunStarted` for r2, when the open fold reads the on-disk run read, then it keeps the
/// obligation, aged from its record; and when the operator runs `rigger reset --runs`, which prunes
/// the obligation's dead-run decision node from the graph, the fold returns the same obligation.
#[test]
fn the_open_fold_over_the_run_read_keeps_one_opened_before_the_latest_run_across_reset_runs() {
    let dir = temp_store_project();
    let root = dir.path();
    let emit = |payload: &str| {
        let (_out, err, ok) = run_rigger(root, &["emit", "DecisionMade", payload]);
        assert!(ok, "emit {payload} must land; stderr: {err}");
    };
    // `rigger emit` refuses RunStarted (spec 22), so each run boundary is seeded directly.
    seed_run_events(
        root,
        &[("RunStarted", r#"{"run":"r1","criteria":["crit"]}"#)],
    );
    emit(&obligation_payload(&an_owed()).to_string());
    emit(r#"{"id":"d1","summary":"no owed"}"#);
    seed_run_events(
        root,
        &[("RunStarted", r#"{"run":"r2","criteria":["crit"]}"#)],
    );

    let recorded_at = read_run_events(root)
        .into_iter()
        .find(|e| e.decode::<serde_json::Value>().unwrap()["id"] == OBLIGATION_ID)
        .unwrap()
        .recorded_at;
    let now = recorded_at + Duration::from_secs(90);
    let fold = || {
        with_run_store(root, |store| {
            open(&read_run(store, rigger::conductor::STREAM).unwrap(), now)
        })
    };
    let decisions = || {
        let mut ids = open_graph(root)
            .nodes_of_kind("decision")
            .unwrap()
            .into_iter()
            .map(|n| n.id)
            .collect::<Vec<_>>();
        ids.sort();
        ids
    };
    let expected = vec![Obligation {
        id: OBLIGATION_ID.to_string(),
        summary: "s".to_string(),
        owed: serde_json::from_value::<Owed>(an_owed()).unwrap(),
        age: Duration::from_secs(90),
    }];

    let before = (fold(), decisions());
    let (_out, err, ok) = run_rigger(root, &["reset", "--runs"]);
    assert!(ok, "reset --runs must succeed; stderr: {err}");
    let after = (fold(), decisions());

    assert_eq!(
        (before, after),
        (
            (
                expected.clone(),
                vec![OBLIGATION_ID.to_string(), "d1".to_string()]
            ),
            (expected, Vec::new()),
        ),
        "the fold keeps the obligation opened before r2's RunStarted, and reset --runs, which \
         prunes r1's decision nodes from the graph, changes nothing it returns"
    );
}
