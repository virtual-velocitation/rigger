//! PERIPHERY (contract / API / integration) tests for the edges of `rigger reset --derived`, the
//! delete of the event log's derived events, that the delete's own behavior test in
//! `tests/cli.rs` does not walk. Each drives the built binary and reads back what an operator can
//! read.
//!
//!   1. **The mode list.** A `rigger reset` handed flags but no mode names every mode, and names
//!      `--derived` as the delete it is.
//!   2. **The next writer.** A delete that emptied the run stream leaves a log the next append
//!      lands on: above every position the log ever held, and folded into the graph.

use crate::common;

use common::cli::{
    applied_positions, deleted_line, emit, log_and_graph_files, log_left_as_it_stands_line,
    pre_ledger_batch, rigger_file, run_rigger, stream_shape, temp_rigger_project,
};
use rigger::contextgraph::{TYPE_CODE_ENTITY_EXTRACTED, TYPE_DECISION_MADE, TYPE_EDGE_INFERRED};
use std::path::Path;

/// Record, in `root`'s run stream, one pre-ledger batch of two derived events - an entity at
/// position 1 and an edge at position 2 - which the delete removes, the stream's whole content.
fn seed_a_two_event_batch(root: &Path) {
    common::cli::seed_pre_ledger_events(root, &pre_ledger_batch("alpha", 10));
}

// ---------------------------------------------------------------------------------------
// 1. The mode list
// ---------------------------------------------------------------------------------------

/// Given any project, when the operator runs `rigger reset --force-live`, a flag that is no
/// mode, then the command fails naming every mode, `--derived` as the delete of the event log's
/// derived events, and the log holding a pre-ledger batch is left as it stands.
#[test]
fn reset_handed_no_mode_names_the_derived_mode_as_the_delete() {
    let dir = temp_rigger_project();
    let root = dir.path();
    seed_a_two_event_batch(root);
    let found = log_and_graph_files(root);

    let (out, err, ok) = run_rigger(root, &["reset", "--force-live"]);

    assert_eq!(
        (
            ok,
            out.as_str(),
            err.as_str(),
            log_and_graph_files(root) == found
        ),
        (
            false,
            "",
            (common::cli::refusal_line(
                "reset: expected at least one mode: rigger reset --runs (prune the context \
                 graph), rigger reset --derived (delete the event log's derived events), rigger \
                 reset --build-cache (reclaim the shared gate build \
                 cache), and/or rigger reset --scratch-orphans (reclaim cache-home scratch roots \
                 whose repo is gone)"
            ) + "\n")
                .as_str(),
            true,
        ),
        "a reset handed no mode names the modes and changes nothing"
    );
}

// ---------------------------------------------------------------------------------------
// 2. The next writer
// ---------------------------------------------------------------------------------------

/// Given a run stream whose every event was a derived row the delete removed, when an agent then
/// records a decision, then the decision stands above every position the log ever held (3,
/// never the deleted rows' 1 or 2), the stream reads back as that decision alone, and the graph
/// folded the decision at its position.
#[test]
fn the_append_after_a_delete_that_emptied_the_stream_lands_above_it_and_folds() {
    let dir = temp_rigger_project();
    let root = dir.path();
    seed_a_two_event_batch(root);
    assert_eq!(
        stream_shape(root),
        vec![
            (1, 0, TYPE_CODE_ENTITY_EXTRACTED.to_string()),
            (2, 1, TYPE_EDGE_INFERRED.to_string()),
        ],
        "premise: the stream's tail is a derived row"
    );
    let (out, err, ok) = run_rigger(root, &["reset", "--derived"]);
    assert_eq!(
        (ok, out, stream_shape(root)),
        (
            true,
            deleted_line(2) + &log_left_as_it_stands_line(),
            vec![],
        ),
        "premise: the delete emptied the stream; its stderr: {err}"
    );

    emit(
        root,
        TYPE_DECISION_MADE,
        r#"{"id":"d-after","summary":"s","governs":["src/a.rs"],"supersedes":""}"#,
    );

    assert_eq!(
        (
            stream_shape(root),
            applied_positions(&rigger_file(root, "graph.db")),
        ),
        (vec![(3, 0, TYPE_DECISION_MADE.to_string())], vec![3],),
        "the next append lands above the deleted rows and is folded"
    );
}
