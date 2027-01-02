//! Periphery for spec 138, AN OBLIGATION LANDS THROUGH THE EMIT CORE: the operator's `rigger
//! emit` of a `DecisionMade` carrying `owed`, driven through the built binary over a temp
//! project's store.
//!
//! OWNED HERE: `rigger emit`, the CLI face of the one emit core the `rigger_emit` MCP tool also
//! calls, as the operator meets it: the line it prints, the event it leaves on disk, the decision
//! node it folds into the on-disk graph, the guard's refusal on stderr, and what
//! `rigger::obligations::is_obligation` reads off the event as the store hands it back.
//!
//! NOT OWNED HERE: the emit core's own table over an in-memory store (`rigger-servers`'s
//! `mcpserver.rs` tests, which share [`owed_rows`] with this suite), `is_obligation` over
//! hand-built events (`rigger-domain`'s `obligations.rs` tests), and a stamped writer's emit
//! (spec 138's ONLY THE OPERATOR WRITES THE LEDGER, `obligation_writer_periphery`).

use crate::common;

use common::cli::{open_graph, read_run_events, run_rigger, temp_store_project};
use common::fixtures::{obligation_payload, owed_rows, RecordsRead, OBLIGATION_ID};
use rigger::contextgraph::{fold_clause, Fold};
use rigger::obligations::is_obligation;
use serde_json::Value;

/// Given a temp project's store, when the operator runs `rigger emit DecisionMade` with each owed
/// row's `owed`, then a row that lands prints the emitted line, leaves exactly its payload on the
/// log, marked an obligation when its `owed` is set, and folds it as the graph's one decision
/// node; a row the guard refuses prints the guard's text on stderr, fails, and leaves the log and
/// the graph empty.
#[test]
fn rigger_emit_lands_a_well_shaped_obligation_and_refuses_a_malformed_owed() {
    let observed_and_expected = owed_rows()
        .into_iter()
        .map(|(case, owed, answer)| {
            let dir = temp_store_project();
            let root = dir.path();
            let payload = obligation_payload(&owed);
            let (stdout, stderr, ok) =
                run_rigger(root, &["emit", "DecisionMade", &payload.to_string()]);
            let log = read_run_events(root)
                .into_iter()
                .map(|e| {
                    let data = serde_json::from_slice::<Value>(&e.data).unwrap();
                    (e.position, e.type_.clone(), data, is_obligation(&e))
                })
                .collect::<Vec<_>>();
            let decisions = open_graph(root)
                .nodes_of_kind("decision")
                .unwrap()
                .into_iter()
                .map(|n| n.id)
                .collect::<Vec<_>>();
            let observed = (case, stdout, stderr, ok, log.clone(), decisions);
            let expected = match answer {
                Ok(()) => {
                    // The line names the position the store gave the one event it holds.
                    let position = log.first().map_or(0, |(position, ..)| *position);
                    (
                        case,
                        format!(
                            "emitted DecisionMade (position {position}){}\n",
                            fold_clause(&Fold::Folded)
                        ),
                        String::new(),
                        true,
                        vec![(
                            position,
                            "DecisionMade".to_string(),
                            payload,
                            !owed.is_null(),
                        )],
                        vec![OBLIGATION_ID.to_string()],
                    )
                }
                Err(text) => (
                    case,
                    String::new(),
                    format!("rigger: rigger_emit: {text}\n"),
                    false,
                    Vec::new(),
                    Vec::new(),
                ),
            };
            (observed, expected)
        })
        .collect::<Vec<_>>();
    let (observed, expected): (Vec<_>, Vec<_>) = observed_and_expected.into_iter().unzip();
    assert_eq!(
        observed, expected,
        "each landed row prints its line, leaves its payload on the log and folds one decision \
         node; each refused row prints the guard's text and leaves the log and the graph empty"
    );
}
