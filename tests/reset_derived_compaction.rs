//! Periphery (CLI) test of `rigger reset --derived` on a backend the delete does not run on.
//!
//! The delete removes rows of the embedded `.rigger/events.db` and vacuums the file, which no
//! server-backed store offers. This test drives the COMPILED binary against a project configured
//! for the server-backed store and holds the refusal to its wording and to leaving the local log
//! and the code facts memo as they stand, then the same project without that configuration to
//! deleting.

use crate::common;

use common::cli::append_run_events;
use common::cli::code_facts_memo_bytes;
use common::cli::deleted_line;
use common::cli::log_and_graph_files;
use common::cli::read_run_events;
use common::cli::run_rigger;
use common::cli::run_rigger_envs;
use common::cli::run_stream_identity;
use common::cli::seed_code_facts_memo;
use common::cli::seed_derived_duplicates;
use common::cli::stream_shape;
use common::cli::temp_rigger_project;
use common::cli::{
    log_left_as_it_stands_line, server_backed_derived_refusal, SEEDED_MEMO_REMOVED_LINE,
};
use common::fixtures::with_kurrentdb;
use rigger::eventstore::namespace::Namespaced;
use rigger::run::TYPE_RUN_STARTED;

/// Not the server's default port, 2113: a real server may listen there, and nothing listens on 1.
const UNANSWERED_SERVER: &str = "esdb://127.0.0.1:1?tls=false";

#[test]
fn reset_derived_on_a_backend_that_cannot_compact_fails_loudly_naming_the_backend_it_needs() {
    let dir = temp_rigger_project();
    let root = dir.path();
    seed_derived_duplicates(root);
    let db_before = read_run_events(root).len();
    let found = log_and_graph_files(root);

    // Deleting rows and reclaiming the file is a mechanic of the embedded log. Configured for the
    // server-backed store, `--derived` must FAIL - never silently report a delete that did not
    // happen, which is the one outcome an operator cannot detect. Composed with `--runs` it is
    // refused before the server is asked for anything, and before any other mode in the command.
    for args in [
        &["reset", "--derived"][..],
        &["reset", "--runs", "--derived"],
        &["reset", "--runs", "--build-cache", "--derived"],
    ] {
        let (out, err, ok) = run_rigger_envs(root, args, &[("KURRENTDB_CONN", UNANSWERED_SERVER)]);
        assert_eq!(
            (
                ok,
                out.as_str(),
                err.as_str(),
                log_and_graph_files(root) == found
            ),
            (false, "", server_backed_derived_refusal().as_str(), true),
            "{args:?}: the refusal names the mode, the backend the delete needs, the backend the \
             project is configured for and what to do instead, advises no pruning of the server \
             store, and leaves the local log and graph files byte for byte"
        );
    }

    // And it must be a REFUSAL, not a half-done delete: the local log is untouched.
    assert_eq!(
        (read_run_events(root).len(), db_before),
        (common::cli::DUP_ROUNDS, common::cli::DUP_ROUNDS),
        "a refused delete must leave the log exactly as it was"
    );

    // WITHOUT THE VARIABLE the same project is on the sqlite backend, and the delete empties the
    // stream of its derived rows.
    let (out, err, ok) = run_rigger(root, &["reset", "--derived"]);
    assert_eq!(
        (ok, out, stream_shape(root),),
        (
            true,
            deleted_line(common::cli::DUP_ROUNDS) + &log_left_as_it_stands_line(),
            vec![],
        ),
        "on the sqlite backend the same log's derived rows are deleted; its stderr: {err}"
    );
}

/// GIVEN a server-backed project whose graph holds a decision from before any run, WHEN
/// `reset --runs --derived` runs against the answering server, in either order, THEN it is refused
/// and the graph is left byte for byte; `--runs` alone then prunes that decision. Skipped when no
/// container runtime is reachable.
#[test]
fn reset_runs_with_derived_on_an_answering_server_record_refuses_and_prunes_nothing() {
    with_kurrentdb(|conn| {
        let dir = temp_rigger_project();
        let root = dir.path();
        let server = [("KURRENTDB_CONN", conn)];
        let decision = r#"{"id":"d1","summary":"s","governs":["src/f.rs"],"supersedes":""}"#;
        let (_, err, ok) = run_rigger_envs(root, &["emit", "DecisionMade", decision], &server);
        assert!(ok, "the decision is recorded and folded; stderr: {err}");
        let backend = rigger::eventstore::kurrentdb::Store::open(conn).unwrap();
        append_run_events(
            &Namespaced::new(&backend, &run_stream_identity(root)),
            &[(TYPE_RUN_STARTED, r#"{"run":"r1","spec":"s.md"}"#)],
        );
        let found = log_and_graph_files(root);

        for args in [
            &["reset", "--runs", "--derived"][..],
            &["reset", "--derived", "--runs"],
        ] {
            let (out, err, ok) = run_rigger_envs(root, args, &server);
            assert_eq!(
                (
                    ok,
                    out.as_str(),
                    err.as_str(),
                    log_and_graph_files(root) == found
                ),
                (false, "", server_backed_derived_refusal().as_str(), true),
                "{args:?} is refused and prunes nothing"
            );
        }

        let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &server);
        assert_eq!(
            (
                ok,
                out.contains("reset --runs: pruned 1 dead-run node(s) and reclaimed 0 ")
            ),
            (true, true),
            "the graph held a node the refused reset left; stdout: {out} stderr: {err}"
        );
    });
}

/// `rigger reset --derived` clears the code store's facts memo only once the delete may run: GIVEN
/// a project whose memo holds two entries, WHEN `--derived` runs configured for the server-backed
/// store, alone or composed with `--runs`, THEN it is refused before any pruning, says nothing of
/// the memo and leaves it as it stands; and WHEN it runs on the sqlite backend, THEN it deletes
/// the derived rows and then names the bytes of the memo it removed.
#[test]
fn reset_derived_clears_the_code_facts_memo_only_once_the_delete_may_run() {
    let dir = temp_rigger_project();
    let root = dir.path();
    seed_derived_duplicates(root);
    seed_code_facts_memo(root);

    for args in [
        &["reset", "--derived"][..],
        &["reset", "--runs", "--derived"],
    ] {
        let (out, err, ok) = run_rigger_envs(root, args, &[("KURRENTDB_CONN", UNANSWERED_SERVER)]);
        assert_eq!(
            (ok, out.as_str(), code_facts_memo_bytes(root)),
            (false, "", Some(30)),
            "{args:?} is refused before any pruning and leaves the memo as it stands; stderr: {err}"
        );
    }

    let (out, err, ok) = run_rigger(root, &["reset", "--derived"]);
    assert_eq!(
        (ok, out, code_facts_memo_bytes(root)),
        (
            true,
            deleted_line(common::cli::DUP_ROUNDS)
                + &log_left_as_it_stands_line()
                + SEEDED_MEMO_REMOVED_LINE,
            None
        ),
        "on the sqlite backend the delete runs, then the memo goes and is named; stderr: {err}"
    );
}
