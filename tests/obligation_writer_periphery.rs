//! Periphery for spec 138, ONLY THE OPERATOR WRITES THE LEDGER: `rigger emit` by a run's spawn
//! (`RIGGER_SPAWN` exported) and by the operator, driven through the built binary over a temp
//! project's store whose obligations were opened either in an earlier run or in the current one.
//!
//! OWNED HERE: the writer rule as `rigger emit` meets it: the refusal the binary prints on stderr
//! for a stamped record writing the ledger, the exit status, the log left untouched by a refused
//! emit, and a passing or unstamped row's emitted line and the one event it appends. Also owned
//! here: the open obligations reaching the rule across a `RunStarted` boundary (the run read's
//! carried-over decisions, which the id step does not hold), and the rule answering before the id
//! step for obligations opened in the current run (whose ids the id step holds for the operator).
//!
//! NOT OWNED HERE: the emit core's own table over an in-memory store and its one read of the run
//! (`rigger-dash`'s `mcpserver.rs` tests, which share [`writer_rows`] and [`writer_log`] with this
//! suite; a read count is not observable through the binary), the shape refusals of a malformed
//! `owed` (`obligation_emit_periphery`), and the open fold itself (spec 138's THE OPEN FOLD).

use crate::common;

use std::path::Path;

use common::cli::{
    emit, emit_folded_line, read_run_events, run_rigger_envs, seed_run_events, temp_store_project,
};
use common::fixtures::{writer_log, writer_rows};
use serde_json::Value;

/// The spawn every stamped row is emitted by.
const SPAWN: &str = "u1/implementer#0";

/// One emit's (stdout, stderr, success, the (position, type, payload, spawn stamp) of each event
/// it appended).
type Answer = (
    String,
    String,
    bool,
    Vec<(u64, String, Value, Option<String>)>,
);

/// Given obligations `o-1` and `""` open and `o-2` closed, recorded by the operator in an earlier
/// run or in the current one, when a run's spawn runs `rigger emit` with each writer row, then a
/// row writing the ledger fails with the writer rule's refusal on stderr, not the id step's, and
/// leaves the log as it was. Every other row prints its emitted line and appends exactly its
/// payload stamped by the spawn. When the operator emits the same row unstamped, it lands. The
/// array-payload row never reaches the emit core here: `rigger emit` refuses a payload that is
/// not a JSON object, for either writer, so that row reaches the writer rule only through
/// `rigger_emit`.
#[test]
fn rigger_emit_refuses_a_spawn_writing_the_ledger_and_lands_the_operators() {
    let run_started = || ("RunStarted", r#"{"run":"r1","spec":"s.md"}"#);
    // (the layout, whether the operator's log is recorded before the run's boundary)
    let layouts = [
        ("opened in an earlier run", true),
        ("opened in this run", false),
    ];
    let (observed, expected): (Vec<_>, Vec<_>) = layouts
        .into_iter()
        .flat_map(|layout| writer_rows().into_iter().map(move |row| (layout, row)))
        .map(|((layout, log_first), (case, typ, data, answer))| {
            let dir = temp_store_project();
            let root = dir.path();
            if !log_first {
                seed_run_events(root, &[run_started()]);
            }
            for seed in writer_log() {
                emit(root, "DecisionMade", &seed.to_string());
            }
            if log_first {
                seed_run_events(root, &[run_started()]);
            }
            let payload = data.to_string();
            let argv = ["emit", typ, payload.as_str()];
            let stamped = emit_once(root, &argv, &[("RIGGER_SPAWN", SPAWN)]);
            let unstamped = emit_once(root, &argv, &[]);

            // `rigger emit` takes a JSON object only, so a payload that is not one is refused by
            // the CLI's own argument check, for either writer, before the emit core judges it.
            let not_an_object: Answer = (
                String::new(),
                "rigger: emit: <json-object> must be a JSON object, got an array\n".to_string(),
                false,
                Vec::new(),
            );
            let landed = |answer: &Answer, stamp: Option<&str>| -> Answer {
                let position = answer.3.first().map_or(0, |(position, ..)| *position);
                (
                    emit_folded_line(typ, position),
                    String::new(),
                    true,
                    vec![(
                        position,
                        typ.to_string(),
                        data.clone(),
                        stamp.map(String::from),
                    )],
                )
            };
            let expected = if !data.is_object() {
                (not_an_object.clone(), not_an_object)
            } else {
                let expected_stamped = match answer {
                    Ok(()) => landed(&stamped, Some(SPAWN)),
                    Err(text) => (
                        String::new(),
                        format!("rigger: rigger_emit: {text}\n"),
                        false,
                        Vec::new(),
                    ),
                };
                (expected_stamped, landed(&unstamped, None))
            };
            (
                (layout, case, stamped, unstamped),
                (layout, case, expected.0, expected.1),
            )
        })
        .unzip();
    assert_eq!(
        observed, expected,
        "in either layout, a stamped row writing the ledger is refused with the writer rule's \
         text and appends nothing; a stamped row that passes and every unstamped object row \
         print the emitted line and append exactly their payload, stamped by the spawn or by no \
         one; the array row is refused by the CLI for either writer"
    );
}

/// Run `rigger <argv>` in `root` with `envs`, answering what it printed, whether it succeeded,
/// and the events it appended to the run stream.
fn emit_once(root: &Path, argv: &[&str], envs: &[(&str, &str)]) -> Answer {
    let before = read_run_events(root).len();
    let (stdout, stderr, ok) = run_rigger_envs(root, argv, envs);
    let appended = read_run_events(root)
        .into_iter()
        .skip(before)
        .map(|e| {
            let data = serde_json::from_slice::<Value>(&e.data).unwrap();
            let stamp = e.meta.get(rigger::conductor::META_SPAWN).cloned();
            (e.position, e.type_.clone(), data, stamp)
        })
        .collect();
    (stdout, stderr, ok, appended)
}
