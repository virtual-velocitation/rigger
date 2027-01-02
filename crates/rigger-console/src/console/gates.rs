//! How each gate last ended for each piece of a run (spec 326), as the Plan's table says it: a row for each
//! piece, a column for each gate declared for the pieces or run for one, and a cell for the two, never blank.
//! `core`, like the module above it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::RunRead;
use crate::contextgraph::TYPE_GATE_VERDICT;
use crate::eventstore::{Event, META_REPLAY_KEY};
use crate::ledger::{is_verdict_at_the_end, recorded_dag, run_of_gate_key, TYPE_UNIT_PROPOSED};
use crate::metrics::GateVerdictView;

/// The gates of a run's pieces, and how each last ended for each. Empty of a run that has no piece.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Gates {
    /// The gates by name: those of the stage the pieces stand in, in declared order, then, by name, every
    /// other one that a proposal of a piece names or that a piece has a run of.
    pub columns: Vec<String>,
    /// A row for each piece, by id.
    pub rows: Vec<Row>,
}

/// A piece, with a cell for each column.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Row {
    pub piece: String,
    pub cells: Vec<Cell>,
}

/// How a gate last ended for a piece, by this run's record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "is", rename_all = "kebab-case")]
pub enum Cell {
    /// Its latest run by its place in the log ended so.
    Ran {
        passed: bool,
        /// The attempt it ran at, from 1 as [`super::theater::Piece::attempt`] is, where the piece is at a
        /// later one.
        earlier_attempt: Option<u32>,
        is_on_merged_tree: bool,
    },
    /// It has no run, and the plan leaves the gate to the run's end.
    AtTheEnd,
    /// It has no run, and the gate is declared for the piece, or no workflow is on record to say so.
    NotRun,
    /// It has no run, and neither the workflow on record nor a proposal of the piece names the gate for it.
    NotDeclared,
}

/// The gates of `pieces`, those of the run `read`, each with the attempt it is at. `declared` is the gates of
/// the stage they stand in, `None` where no workflow is on record.
pub(super) fn gates(
    read: &RunRead,
    declared: Option<Vec<String>>,
    pieces: &BTreeMap<String, Option<u32>>,
) -> Result<Gates, serde_json::Error> {
    if pieces.is_empty() {
        return Ok(Gates::default());
    }
    let named = named_by_proposals(&read.events, pieces);
    let runs = latest_runs(&read.events, pieces);
    let deferred = recorded_dag(&read.events)?.deferred;
    let others: BTreeSet<&String> = (named.iter().chain(runs.keys()))
        .map(|(_, gate)| gate)
        .collect();
    let mut columns: Vec<String> = Vec::new();
    for gate in declared.iter().flatten().chain(others) {
        if !columns.contains(gate) {
            columns.push(gate.clone());
        }
    }
    let is_declared = |of: &(String, String)| match &declared {
        Some(gates) => gates.contains(&of.1) || named.contains(of),
        None => true,
    };
    let cell = |piece: &String, gate: &String| {
        let of = (piece.clone(), gate.clone());
        match runs.get(&of) {
            Some(run) => *run,
            None if deferred.contains(gate) => Cell::AtTheEnd,
            None if is_declared(&of) => Cell::NotRun,
            None => Cell::NotDeclared,
        }
    };
    let rows = pieces.keys().map(|piece| Row {
        piece: piece.clone(),
        cells: columns.iter().map(|gate| cell(piece, gate)).collect(),
    });
    let rows = rows.collect();
    Ok(Gates { columns, rows })
}

/// Each of `pieces` with each gate a proposal of it among `events` names. One that does not decode proposes
/// nothing, as for the conductor.
fn named_by_proposals(
    events: &[Event],
    pieces: &BTreeMap<String, Option<u32>>,
) -> BTreeSet<(String, String)> {
    #[derive(Deserialize)]
    struct Proposal {
        id: String,
        #[serde(default)]
        gates: Vec<String>,
    }
    (events.iter().filter(|e| e.type_ == TYPE_UNIT_PROPOSED))
        .filter_map(|e| e.decode::<Proposal>())
        .filter(|proposal| pieces.contains_key(&proposal.id))
        .flat_map(|Proposal { id, gates }| gates.into_iter().map(move |gate| (id.clone(), gate)))
        .collect()
}

/// How the latest run among `events` of each gate ended for each of `pieces` that has one, each of them with
/// the attempt it is at.
fn latest_runs(
    events: &[Event],
    pieces: &BTreeMap<String, Option<u32>>,
) -> BTreeMap<(String, String), Cell> {
    let run_of = |event: &Event| {
        let key = event.meta.get(META_REPLAY_KEY)?;
        let run = run_of_gate_key(key)?;
        let is_at = *pieces.get(run.unit)?;
        let verdict: GateVerdictView = event.decode()?;
        if !verdict.row.records_a_run() || is_verdict_at_the_end(key, &verdict.gate) {
            return None;
        }
        let attempt = run.attempt + 1;
        let cell = Cell::Ran {
            passed: verdict.pass,
            earlier_attempt: is_at.is_some_and(|at| attempt < at).then_some(attempt),
            is_on_merged_tree: run.is_on_merged_tree,
        };
        Some(((run.unit.to_string(), verdict.gate), cell))
    };
    let verdicts = events.iter().filter(|e| e.type_ == TYPE_GATE_VERDICT);
    verdicts.filter_map(run_of).collect()
}

#[cfg(test)]
mod tests {
    use super::super::next::tests::{landed, plan as planned, started, workflow};
    use super::super::plan::plan;
    use super::super::theater::{DeclaredStage, META_STAGES};
    use super::*;
    use crate::ledger::TYPE_DAG_RECORDED;
    use crate::test_support::{ev_value, failed, gate_record, run_started, verdict_at_the_end};
    use serde_json::{json, Value};

    /// [`workflow`], the stage of the pieces declaring `gates` and every other stage a gate of its own.
    fn declaring(gates: &[&str]) -> Vec<DeclaredStage> {
        let with_gates = |stage: DeclaredStage| DeclaredStage {
            gates: match stage.fans_out {
                true => gates.iter().map(|gate| gate.to_string()).collect(),
                false => vec![format!("of-{}", stage.name)],
            },
            ..stage
        };
        workflow().into_iter().map(with_gates).collect()
    }

    /// A run of the pieces `a`, `b` and `c` that recorded [`declaring`] `gates`, then `rest`. The plan
    /// leaves `e2e` and `lint` to the run's end.
    fn run(gates: &[&str], rest: Vec<Event>) -> Vec<Event> {
        let stages = serde_json::to_string(&declaring(gates)).unwrap();
        let start = run_started("r", &[]).with_meta(META_STAGES, stages);
        [vec![start, planned()], rest].concat()
    }

    /// [`run`], its workflow not recorded.
    fn unrecorded(rest: Vec<Event>) -> Vec<Event> {
        [vec![run_started("r", &[]), planned()], rest].concat()
    }

    /// The gates of the run `read`, which the page passes a workflow that declares `todays` for a piece.
    fn gates_of(read: &[Event]) -> Gates {
        let answer = plan(read, &[], 0, declaring(&["todays"])).expect("the records fold");
        answer.answer.gates
    }

    fn proposed(unit: &str, gates: &[&str]) -> Event {
        ev_value(TYPE_UNIT_PROPOSED, json!({"id": unit, "gates": gates}))
    }

    /// The verdict of `gate` under `key`.
    fn ran(key: &str, gate: &str, pass: bool) -> Event {
        gate_record(key, json!({"gate": gate, "pass": pass}))
    }

    /// The records of `gate` that are no run of it, each `of` the piece `a`: a skip before and after the
    /// merge, the file an older log keeps of a landing, a settle record, a verdict an agent asked for and
    /// one with no key.
    fn no_run_of(gate: &str) -> Vec<Event> {
        let skipped = |infix: &str| {
            let skip = json!({"gate": gate, "pass": true, "skipped": true});
            gate_record(&format!("a/{infix}:{gate}#0"), skip)
        };
        let of_a_file = json!({"gate": gate, "pass": true, "artifact": "src/a.rs"});
        let settled = json!({"gate": "", "pass": true, "skipped": true, "settled": ["v1"]});
        vec![
            skipped("gate-skip"),
            skipped("postmerge-gate-skip"),
            skipped("gate"),
            gate_record(&format!("a/gate:{gate}#0"), of_a_file),
            gate_record("a/gates-settled:00ff", settled),
            ran(&format!("a/gate-verb:{gate}@abc#0"), gate, true),
            ev_value(TYPE_GATE_VERDICT, json!({"gate": gate, "pass": true})),
        ]
    }

    /// THE COLUMNS are the gates of the stage the pieces stand in, in declared order and each once, then by
    /// name those a proposal of a piece names and those a piece has a run of, on the merged tree too. A
    /// record that is no run adds none, nor does a run or a proposal of a unit that is no piece of this run.
    /// With no workflow on record the latter two are all, and today's file gives none; with no piece there is
    /// no table.
    #[test]
    fn the_columns_are_the_gates_declared_for_the_pieces_and_those_that_ran() {
        let declared = ["tests", "fmt", "e2e", "fmt"];
        let proposals = || vec![proposed("a", &["fmt", "zeta"]), proposed("b", &["alpha"])];
        let others = || {
            vec![
                proposed("plan", &["x"]),
                proposed("gone", &["x"]),
                ran("checkin/gate:x#0", "x", true),
                ran("gone/gate:x#0", "x", true),
                verdict_at_the_end("x", true),
                ev_value(TYPE_UNIT_PROPOSED, json!("x")),
                gate_record("a/gate:x#0", json!("x")),
            ]
        };
        let runs = || {
            vec![
                ran("b/postmerge-gate:types#0", "types", false),
                ran("a/gate:lint#0", "lint", true),
            ]
        };
        let before = vec![run_started("r0", &[]), planned()];
        let before = [before, proposals(), runs()].concat();
        let no_piece = ev_value(
            TYPE_DAG_RECORDED,
            json!({"units": ["plan"], "planning": ["plan"]}),
        );
        let of_the_stage = ["tests", "fmt", "e2e"];
        // (the case, the records, the columns)
        let rows: Vec<(&str, Vec<Event>, Vec<&str>)> = vec![
            ("declared", run(&declared, vec![]), of_the_stage.to_vec()),
            (
                "two proposals that add a gate",
                run(&declared, proposals()),
                [&of_the_stage[..], &["alpha", "zeta"]].concat(),
            ),
            (
                "gates no one names that ran",
                run(&declared, runs()),
                [&of_the_stage[..], &["lint", "types"]].concat(),
            ),
            (
                "records that are no run",
                run(&declared, no_run_of("x")),
                of_the_stage.to_vec(),
            ),
            (
                "of no piece of the run",
                run(&declared, others()),
                of_the_stage.to_vec(),
            ),
            (
                "of an earlier run",
                [before, run(&declared, vec![])].concat(),
                of_the_stage.to_vec(),
            ),
            (
                "no workflow on record",
                unrecorded([proposals(), runs(), no_run_of("x")].concat()),
                vec!["alpha", "fmt", "lint", "types", "zeta"],
            ),
            ("no workflow and no gate", unrecorded(vec![]), vec![]),
        ];
        for (case, read, want) in rows {
            let gates = gates_of(&read);
            assert_eq!(gates.columns, want, "{case}");
            let rows: Vec<(&str, usize)> = (gates.rows.iter())
                .map(|row| (row.piece.as_str(), row.cells.len()))
                .collect();
            let all = ["a", "b", "c"].map(|piece| (piece, want.len()));
            assert_eq!(rows, all, "{case}: a row per piece, by id");
        }
        let start = run(&declared, vec![]).remove(0);
        for read in [vec![start.clone()], vec![start, no_piece]] {
            assert_eq!(gates_of(&read), Gates::default(), "no piece");
        }
    }

    /// EACH CELL SAYS HOW ITS GATE LAST ENDED FOR ITS PIECE, seen on the piece `a`: as its latest run by its
    /// place in the log ended, on its own tree or on the merged one, naming the attempt where that is an
    /// earlier one than the piece is at; or, with no run, that the gate waits for the run's end, that it did
    /// not run, or that no one declares it for the piece. Each moment reads the records by then alone.
    #[test]
    fn a_cell_says_how_its_gate_last_ended_for_its_piece() {
        let ran_then =
            |passed: bool, earlier_attempt: Option<u32>, is_on_merged_tree: bool| Cell::Ran {
                passed,
                earlier_attempt,
                is_on_merged_tree,
            };
        let (passed, red) = (ran_then(true, None, false), ran_then(false, None, false));
        let own = |tail: &str, pass: bool| ran(&format!("a/gate:tests{tail}"), "tests", pass);
        let merged =
            |tail: &str, pass: bool| ran(&format!("a/postmerge-gate:tests{tail}"), "tests", pass);
        let flaky = json!({"gate": "tests", "pass": true, "flaky": true});
        let flaky = gate_record("a/gate:tests#0", flaky);
        let begun = |rest: Vec<Event>| [vec![started("a")], rest].concat();
        let of = |rest: Vec<Event>| run(&["tests", "e2e"], rest);
        let rebuilt = || begun(vec![own("#0", false), failed("a", 0)]);
        // (the case, the records, the gate, the cell of `a`)
        let rows: Vec<(&str, Vec<Event>, &str, Cell)> = vec![
            ("a pass", of(begun(vec![own("#0", true)])), "tests", passed),
            ("a flaky pass", of(begun(vec![flaky])), "tests", passed),
            ("a fail", of(begun(vec![own("#0", false)])), "tests", red),
            (
                "records that are no run",
                of(begun(no_run_of("tests"))),
                "tests",
                Cell::NotRun,
            ),
            (
                "records that are no run, after one",
                of(begun([vec![own("#0", false)], no_run_of("tests")].concat())),
                "tests",
                red,
            ),
            (
                "run again at the same attempt",
                of(begun(vec![own("#0", false), own("#0~retry1", true)])),
                "tests",
                passed,
            ),
            (
                "checked again at the same attempt",
                of(begun(vec![own("#0", true), own("~reverify1#0", false)])),
                "tests",
                red,
            ),
            (
                "of an earlier attempt",
                of(rebuilt()),
                "tests",
                ran_then(false, Some(1), false),
            ),
            (
                "run again at the next attempt",
                of([rebuilt(), vec![own("#1", true)]].concat()),
                "tests",
                passed,
            ),
            (
                "of the last attempt, with none to come",
                of([rebuilt(), vec![own("#1", false), failed("a", 1)]].concat()),
                "tests",
                red,
            ),
            (
                "failed on the merged tree after it passed",
                of(begun(vec![own("#0", true), merged("#0", false)])),
                "tests",
                ran_then(false, None, true),
            ),
            (
                "of an earlier attempt, on the merged tree",
                of(begun(vec![merged("#0", false), failed("a", 0)])),
                "tests",
                ran_then(false, Some(1), true),
            ),
            (
                "on its own tree after the merged one",
                of(begun(vec![merged("#0", false), own("#0", true)])),
                "tests",
                passed,
            ),
            ("deferred", of(vec![]), "e2e", Cell::AtTheEnd),
            (
                "deferred, and passed at the run's end",
                of(vec![verdict_at_the_end("e2e", true)]),
                "e2e",
                Cell::AtTheEnd,
            ),
            (
                "deferred, and run for the piece all the same",
                of(begun(vec![ran("a/gate:e2e#0", "e2e", true)])),
                "e2e",
                passed,
            ),
            ("not run", of(vec![]), "tests", Cell::NotRun),
            (
                "not run on a landed piece",
                of(vec![landed("a")]),
                "tests",
                Cell::NotRun,
            ),
            (
                "run for another piece alone",
                of(vec![ran("b/gate:tests#0", "tests", true)]),
                "tests",
                Cell::NotRun,
            ),
            (
                "named by its own proposal",
                of(vec![proposed("a", &["extra"]), proposed("a", &[])]),
                "extra",
                Cell::NotRun,
            ),
            (
                "named by another's proposal",
                of(vec![proposed("b", &["extra"])]),
                "extra",
                Cell::NotDeclared,
            ),
            (
                "run for another piece that does not declare it either",
                of(vec![ran("b/gate:extra#0", "extra", true)]),
                "extra",
                Cell::NotDeclared,
            ),
            (
                "named by another's proposal, with no workflow on record",
                unrecorded(vec![proposed("b", &["extra"])]),
                "extra",
                Cell::NotRun,
            ),
        ];
        let cell_of_a = |read: &[Event], gate: &str| {
            let gates = gates_of(read);
            let at = gates.columns.iter().position(|column| column == gate);
            gates.rows[0].cells[at.expect(gate)]
        };
        for (case, read, gate, want) in rows {
            assert_eq!(cell_of_a(&read, gate), want, "{case}");
        }
        let read = of(begun(vec![own("#0", true), merged("#0", false)]));
        let by_then = |left: usize| cell_of_a(&read[..read.len() - left], "tests");
        assert_eq!(by_then(1), passed, "before the last verdict");
        assert_eq!(by_then(2), Cell::NotRun, "before the first");
    }

    /// A verdict at the run's end is none of a piece named `deferred`, whose own verdicts' keys open as its
    /// key does, whatever the gate's name.
    #[test]
    fn a_verdict_at_the_runs_end_is_none_of_a_piece_named_deferred() {
        let cells = |verdict: Event| {
            let planned = ev_value(TYPE_DAG_RECORDED, json!({"units": ["deferred"]}));
            let gates = vec![proposed("deferred", &["late#0"]), verdict];
            let read = [vec![run_started("r", &[]), planned], gates].concat();
            gates_of(&read).rows.remove(0).cells
        };
        assert_eq!(cells(verdict_at_the_end("late#0", true)), [Cell::NotRun]);
        let its_own = Cell::Ran {
            passed: true,
            earlier_attempt: None,
            is_on_merged_tree: false,
        };
        let verdict = ran("deferred/gate:late#0#0", "late#0", true);
        assert_eq!(cells(verdict), [its_own]);
    }

    /// WHAT THE PAGE READS: the columns, and each row's piece with its cells, each by what it `is`.
    #[test]
    fn the_page_is_answered_the_table_as_it_draws_it() {
        let verdicts = vec![
            started("a"),
            ran("a/gate:tests#0", "tests", false),
            failed("a", 0),
            ran("b/postmerge-gate:extra#0", "extra", true),
        ];
        let answer: Value = json!(gates_of(&run(&["tests", "e2e"], verdicts)));
        let of = |is: &str| json!({ "is": is });
        let red =
            json!({"is": "ran", "passed": false, "earlier_attempt": 1, "is_on_merged_tree": false});
        let green = json!({"is": "ran", "passed": true, "earlier_attempt": null, "is_on_merged_tree": true});
        let want = json!({
            "columns": ["tests", "e2e", "extra"],
            "rows": [
                {"piece": "a", "cells": [red, of("at-the-end"), of("not-declared")]},
                {"piece": "b", "cells": [of("not-run"), of("at-the-end"), green]},
                {"piece": "c", "cells": [of("not-run"), of("at-the-end"), of("not-declared")]},
            ],
        });
        assert_eq!(answer, want);
    }
}
