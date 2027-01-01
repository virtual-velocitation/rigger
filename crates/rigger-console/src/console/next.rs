//! What is next in a run (spec 323): its state where one holds, a line for each unit that has one, in
//! the Theater's order, then one for the run, and which of them is at hand. The console's rail and a
//! run's brief draw this one answer. `core`, like the module above it.

use serde::Serialize;

use super::theater::DeclaredStage;
use crate::eventstore::Event;

/// What [`next`] answers of a run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Next {
    /// What holds of the run as a whole, a done run being nothing else besides.
    pub states: Vec<State>,
    /// What comes next: one at most of each unit, in the Theater's order, then one at most of the run.
    /// None of a run that is done or stopped.
    pub entries: Vec<Entry>,
    /// The place in `entries` of the one at hand.
    pub at_hand: Option<usize>,
    /// Where each unit that has not landed is, as `rigger status` lists them, where there is no state
    /// and no entry.
    pub standing: Vec<String>,
}

/// What holds of a run as a whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum State {
    Done,
    /// It is held, by who its latest hold record names.
    Held {
        by: String,
    },
    /// It stopped on a defect of its spec.
    SpecDefect,
}

/// One thing that comes next. An attempt is numbered as the Theater numbers it, from 1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Entry {
    /// The judge is at work on the unit.
    JudgeRules {
        unit: String,
        attempt: u32,
    },
    /// Another agent is at work on it, the one last asked for where several are.
    AtWork {
        role: String,
        unit: String,
        attempt: u32,
    },
    /// It goes back to build, for the attempt to come.
    GoesBack {
        unit: String,
        attempt: u32,
    },
    /// The closing stage runs once every piece lands. `pieces` is none while no piece is planned.
    OnceEveryPieceLands {
        unit: String,
        pieces: Option<Tally>,
    },
    /// It waits for the units it needs that have not landed.
    Waits {
        unit: String,
        needs: Vec<String>,
    },
    /// It is approved, and its merge is next.
    MergeNext {
        unit: String,
        attempt: u32,
    },
    ReadyToBuild {
        unit: String,
    },
    /// These gates failed at the run's end.
    GatesFailed {
        gates: Vec<String>,
    },
    /// Every piece landed, and these gates at the run's end are still to pass.
    GatesToPass {
        gates: Vec<String>,
    },
}

/// How many of a run's planned pieces have landed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Tally {
    pub landed: usize,
    pub planned: usize,
}

/// What is next in the current run of `read`, in the stages `declared`, both as
/// [`theater`](super::theater::theater) takes them.
pub fn next(
    _read: &[Event],
    _configured_max_retries: u32,
    _declared: Vec<DeclaredStage>,
) -> Result<Next, serde_json::Error> {
    Ok(Next::default())
}

#[cfg(test)]
mod tests {
    use super::super::theater::tests::stage;
    use super::*;
    use crate::contextgraph::TYPE_DECISION_MADE;
    use crate::ledger::{
        STATUS_ANSWERED, STATUS_FIRST_CHECKS_START, TYPE_DAG_RECORDED, TYPE_MANUAL_REVIEW,
        TYPE_SPEC_DEFECT, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED,
        TYPE_UNIT_RESUMED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
    };
    use crate::run::{RunHeld, RunReleased};
    use crate::spawn::{SpawnEvent, SpawnResult, META_SPAWN};
    use crate::test_support::{
        a_harm, a_question, claiming, ended_unmerged, ev_value, of_unit, raising, requested_spawn,
        run_started, unit_status, verdict_at_the_end,
    };
    use serde_json::json;

    /// A workflow as this project declares its own, the last stage first by name.
    fn workflow() -> Vec<DeclaredStage> {
        vec![
            stage("checkin", &["implement"], false),
            stage("critique", &["plan"], false),
            stage("implement", &["critique"], true),
            stage("plan", &[], false),
        ]
    }

    fn started(unit: &str) -> Event {
        of_unit(TYPE_UNIT_STARTED, unit)
    }

    fn landed(unit: &str) -> Event {
        of_unit(TYPE_UNIT_INTEGRATED, unit)
    }

    fn escalated(unit: &str) -> Event {
        of_unit(TYPE_UNIT_ESCALATED, unit)
    }

    fn paused(unit: &str) -> Event {
        of_unit(TYPE_MANUAL_REVIEW, unit)
    }

    /// The failure that ends the attempt of `unit` numbered `attempt` from 0, the second its last.
    fn failed(unit: &str, attempt: u32) -> Event {
        let failed = json!({
            "id": unit, "attempts": attempt + 1, "attempt": attempt, "cause": "reject",
            "max_retries": 2,
        });
        ev_value(TYPE_UNIT_FAILED, failed)
    }

    fn resumed(unit: &str) -> Event {
        let grant = json!({"unit": unit, "attempts_granted": 1, "by": "operator"});
        ev_value(TYPE_UNIT_RESUMED, grant)
    }

    /// The mark `unit` goes on by at the attempt an answer gave it, numbered from 0.
    fn went_on(unit: &str, attempt: u32) -> Event {
        let mark = json!({"id": unit, "status": STATUS_ANSWERED, "attempt": attempt});
        ev_value(TYPE_UNIT_STATUS, mark)
    }

    fn asked(id: &str) -> Event {
        requested_spawn(id)
    }

    fn answered(id: &str) -> Event {
        SpawnResult::ok(id, "done").to_event().unwrap()
    }

    fn held(by: &str) -> Event {
        let held = RunHeld {
            by: by.to_string(),
            ..RunHeld::default()
        };
        held.to_event().unwrap()
    }

    fn defect() -> Event {
        ev_value(TYPE_SPEC_DEFECT, json!({"reason": "no stage covers it"}))
    }

    /// The plan of the pieces `a`, `b` and `c`, the last of which needs the other two, with the gates
    /// `e2e` and `lint` at the run's end.
    fn plan() -> Event {
        let plan = json!({
            "units": ["a", "b", "c", "checkin", "critique", "plan"],
            "planning": ["critique", "plan"],
            "needs": {
                "a": ["critique"], "b": ["critique"], "c": ["a", "b"],
                "checkin": ["a", "b", "c"], "critique": ["plan"],
            },
            "deferred": ["e2e", "lint"],
        });
        ev_value(TYPE_DAG_RECORDED, plan)
    }

    /// A run of [`plan`], then `rest`.
    fn run(rest: Vec<Event>) -> Vec<Event> {
        [vec![run_started("r", &[]), plan()], rest].concat()
    }

    /// [`run`], its plan made and approved.
    fn planned(rest: Vec<Event>) -> Vec<Event> {
        run([vec![landed("plan"), landed("critique")], rest].concat())
    }

    /// [`planned`], `a` and `b` landed.
    fn down_to_c(rest: Vec<Event>) -> Vec<Event> {
        planned([vec![landed("a"), landed("b")], rest].concat())
    }

    /// [`down_to_c`], `c` landed too, so that only the closing stage is left.
    fn down_to_the_close(rest: Vec<Event>) -> Vec<Event> {
        down_to_c([vec![landed("c")], rest].concat())
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn judge(unit: &str, attempt: u32) -> Entry {
        let unit = unit.to_string();
        Entry::JudgeRules { unit, attempt }
    }

    fn at_work(role: &str, unit: &str, attempt: u32) -> Entry {
        let (role, unit) = (role.to_string(), unit.to_string());
        Entry::AtWork {
            role,
            unit,
            attempt,
        }
    }

    fn back(unit: &str, attempt: u32) -> Entry {
        let unit = unit.to_string();
        Entry::GoesBack { unit, attempt }
    }

    fn waits(unit: &str, needs: &[&str]) -> Entry {
        let (unit, needs) = (unit.to_string(), names(needs));
        Entry::Waits { unit, needs }
    }

    fn merge(unit: &str, attempt: u32) -> Entry {
        let unit = unit.to_string();
        Entry::MergeNext { unit, attempt }
    }

    fn ready(unit: &str) -> Entry {
        let unit = unit.to_string();
        Entry::ReadyToBuild { unit }
    }

    /// The closing stage waiting for three pieces, `landed` of them landed.
    fn close(landed: usize) -> Entry {
        let (unit, planned) = ("checkin".to_string(), 3);
        let pieces = Some(Tally { landed, planned });
        Entry::OnceEveryPieceLands { unit, pieces }
    }

    /// The closing stage while no piece is planned.
    fn close_of_no_plan() -> Entry {
        let (unit, pieces) = ("checkin".to_string(), None);
        Entry::OnceEveryPieceLands { unit, pieces }
    }

    /// What a run with no state answers: `entries`, the one at `at_hand` at hand.
    fn goes_on(entries: Vec<Entry>, at_hand: Option<usize>) -> Next {
        Next {
            entries,
            at_hand,
            ..Next::default()
        }
    }

    /// That [`next`] answers `want` of each run, in the stages `declared`.
    fn assert_next(declared: &[DeclaredStage], rows: Vec<(&str, Vec<Event>, Next)>) {
        for (case, read, want) in rows {
            let answer = next(&read, 0, declared.to_vec()).expect("the records fold");
            assert_eq!(answer, want, "{case}");
        }
    }

    /// WHAT COMES NEXT OF A UNIT, by where it stands: the first line of the Notes' table that fits,
    /// seen here on `a` beside two pieces that stand as they do from the plan on, and the entry at
    /// hand: the first with an agent at work, else the first that waits for nothing.
    #[test]
    fn a_piece_has_the_first_entry_that_fits_where_it_stands() {
        let builder = "a/implementer#0";
        let judges = "a/adjudicator#0";
        // What each run answers: `a`'s entry, where it has one, before those of the others.
        let beside = |of_a: Option<Entry>| {
            let others = [ready("b"), waits("c", &["a", "b"]), close(0)];
            goes_on(of_a.into_iter().chain(others).collect(), Some(0))
        };
        // (the case, the records after the plan is approved, the entry of `a`)
        let rows = [
            ("not started", vec![], Some(ready("a"))),
            (
                "started, nobody asked",
                vec![started("a")],
                Some(ready("a")),
            ),
            (
                "a builder at work",
                vec![started("a"), asked(builder)],
                Some(at_work("implementer", "a", 1)),
            ),
            (
                "a builder asked for before it started",
                vec![asked(builder)],
                Some(at_work("implementer", "a", 1)),
            ),
            (
                "the builder answered",
                vec![started("a"), asked(builder), answered(builder)],
                None,
            ),
            (
                "the judge at work",
                vec![
                    started("a"),
                    asked(builder),
                    answered(builder),
                    asked(judges),
                ],
                Some(judge("a", 1)),
            ),
            (
                "the judge at work, a reviewer asked since",
                vec![started("a"), asked(judges), asked("a/lens:sdet#0")],
                Some(judge("a", 1)),
            ),
            (
                "two reviewers at work, the one last asked for first by id",
                vec![started("a"), asked("a/lens:sdet#0"), asked("a/adversary#0")],
                Some(at_work("adversary", "a", 1)),
            ),
            (
                "a request another replaced, which answered",
                vec![
                    started("a"),
                    asked(builder),
                    asked("a/implementer#0~retry1"),
                    answered("a/implementer#0~retry1"),
                ],
                None,
            ),
            (
                "a request from before its failure",
                vec![started("a"), asked(builder), failed("a", 0)],
                Some(back("a", 2)),
            ),
            (
                "a request of a unit the latest plan does not name",
                vec![asked("gone/implementer#0")],
                Some(ready("a")),
            ),
            (
                "its checks running",
                vec![started("a"), unit_status("a", STATUS_FIRST_CHECKS_START)],
                None,
            ),
            (
                "failed, a builder at work again",
                vec![
                    started("a"),
                    asked(builder),
                    failed("a", 0),
                    asked("a/implementer#1"),
                ],
                Some(at_work("implementer", "a", 2)),
            ),
            (
                "failed, the builder asked since answered",
                vec![
                    started("a"),
                    failed("a", 0),
                    asked("a/implementer#1"),
                    answered("a/implementer#1"),
                ],
                None,
            ),
            (
                "failed, its lanes numbered past the attempt they were",
                vec![
                    started("a"),
                    asked(builder),
                    asked("a/implementer#1"),
                    failed("a", 0),
                ],
                Some(back("a", 2)),
            ),
            (
                "failed out of attempts, so there is none to come",
                vec![started("a"), failed("a", 0), failed("a", 1)],
                None,
            ),
            (
                "resumed by hand",
                vec![
                    started("a"),
                    failed("a", 0),
                    failed("a", 1),
                    escalated("a"),
                    resumed("a"),
                ],
                Some(back("a", 3)),
            ),
            (
                "resumed by hand and started, nobody asked",
                vec![
                    started("a"),
                    failed("a", 0),
                    failed("a", 1),
                    escalated("a"),
                    resumed("a"),
                    started("a"),
                ],
                Some(back("a", 3)),
            ),
            (
                "resumed by hand after a hand-back that no failure came before",
                vec![
                    started("a"),
                    asked(builder),
                    answered(builder),
                    escalated("a"),
                    resumed("a"),
                ],
                Some(back("a", 1)),
            ),
            (
                "failed, with the unmerged mark of the attempt before",
                vec![started("a"), failed("a", 0), ended_unmerged("a", 0)],
                Some(back("a", 2)),
            ),
            (
                "approved, an agent at work on its landing",
                vec![started("a"), asked(builder), unit_status("a", "reviewed")],
                Some(at_work("implementer", "a", 1)),
            ),
            (
                "approved and not merged",
                vec![
                    started("a"),
                    asked(builder),
                    answered(builder),
                    unit_status("a", "reviewed"),
                ],
                Some(merge("a", 1)),
            ),
            (
                "resumed, rebuilt and approved",
                vec![
                    started("a"),
                    failed("a", 0),
                    failed("a", 1),
                    escalated("a"),
                    resumed("a"),
                    asked("a/implementer#2"),
                    answered("a/implementer#2"),
                    unit_status("a", "reviewed"),
                ],
                Some(merge("a", 3)),
            ),
            (
                "on with an answer, nobody asked since",
                vec![
                    started("a"),
                    asked(builder),
                    answered(builder),
                    went_on("a", 1),
                ],
                Some(ready("a")),
            ),
            (
                "in review, nobody at work",
                vec![started("a"), unit_status("a", "verified")],
                None,
            ),
            ("escalated", vec![started("a"), escalated("a")], None),
            (
                "escalated, an agent asked for since",
                vec![started("a"), escalated("a"), asked("a/implementer#1")],
                None,
            ),
            ("paused for a person", vec![paused("a")], None),
            (
                "paused, let go, a builder at work",
                vec![paused("a"), started("a"), asked(builder)],
                Some(at_work("implementer", "a", 1)),
            ),
            (
                "paused again after it was let go",
                vec![
                    paused("a"),
                    started("a"),
                    asked(builder),
                    answered(builder),
                    paused("a"),
                ],
                None,
            ),
            (
                "over with its work unmerged",
                vec![
                    started("a"),
                    unit_status("a", "reviewed"),
                    ended_unmerged("a", 0),
                ],
                None,
            ),
        ];
        let rows = rows.map(|(case, rest, of_a)| {
            // The first that waits for nothing is `a`'s where it has one, else `b`'s.
            (case, planned(rest), beside(of_a))
        });
        assert_next(&workflow(), rows.into());
    }

    /// A PIECE HELD FOR A QUESTION has no entry, whether the question was asked in the run or before
    /// it, and whatever its status, here that of one resumed by hand before the claim.
    #[test]
    fn a_piece_held_for_a_question_has_no_entry() {
        let question = ev_value(TYPE_DECISION_MADE, raising("q-1", "wait?", &a_question()));
        let claim = ev_value(TYPE_DECISION_MADE, claiming("c-1", "q-1", a_harm()))
            .with_meta(META_SPAWN, "a/implementer#0");
        let held_back = [started("a"), escalated("a"), resumed("a"), claim];
        let asked_in_it = planned([vec![question.clone()], held_back.to_vec()].concat());
        let asked_before = [vec![question], planned(held_back.to_vec())].concat();
        let others = vec![ready("b"), waits("c", &["a", "b"]), close(0)];
        let want = goes_on(others, Some(0));
        let rows = vec![
            ("asked in the run", asked_in_it, want.clone()),
            ("asked before the run", asked_before, want),
        ];
        assert_next(&workflow(), rows);
    }

    /// WHILE THE PLAN IS MADE its own units have their entries and no piece has one, though the plan
    /// records them, and the closing stage says no piece is planned; a re-plan is the planner's, and
    /// while it is made the critique does not go back.
    #[test]
    fn while_the_plan_is_made_only_its_own_units_and_the_closing_stage_have_entries() {
        let critique_rejects = [
            landed("plan"),
            started("critique"),
            asked("critique/adjudicator#0"),
            answered("critique/adjudicator#0"),
            failed("critique", 0),
        ];
        let after_the_reject = |rest: Vec<Event>| run([critique_rejects.to_vec(), rest].concat());
        let rows = vec![
            (
                "the planner at work",
                run(vec![started("plan"), asked("plan/implementer#0")]),
                goes_on(
                    vec![
                        at_work("implementer", "plan", 1),
                        waits("critique", &["plan"]),
                        close_of_no_plan(),
                    ],
                    Some(0),
                ),
            ),
            (
                "the critique's judge at work, and a builder asked before the plan changed",
                run(vec![
                    landed("plan"),
                    started("critique"),
                    asked("critique/adjudicator#0"),
                    started("a"),
                    asked("a/implementer#0"),
                ]),
                goes_on(vec![judge("critique", 1), close_of_no_plan()], Some(0)),
            ),
            (
                "the critique rejected",
                after_the_reject(vec![]),
                goes_on(vec![back("critique", 2), close_of_no_plan()], Some(0)),
            ),
            (
                "a re-plan at work after the reject",
                after_the_reject(vec![asked("plan/replan#1")]),
                goes_on(
                    vec![at_work("replan", "plan", 1), close_of_no_plan()],
                    Some(0),
                ),
            ),
        ];
        assert_next(&workflow(), rows);
    }

    /// THE ORDER is the Theater's, over more than one stage, and THE ENTRY AT HAND is the first with an
    /// agent at work though one that could start stands before it; with all that is left waiting,
    /// none is.
    #[test]
    fn the_entries_follow_the_theater_and_the_first_at_work_is_at_hand() {
        let builds_b = || vec![started("b"), asked("b/implementer#0")];
        let rows = vec![
            (
                "the second piece at work",
                planned(builds_b()),
                goes_on(
                    vec![
                        ready("a"),
                        at_work("implementer", "b", 1),
                        waits("c", &["a", "b"]),
                        close(0),
                    ],
                    Some(1),
                ),
            ),
            (
                "the judge of the first and the builder of the second at work",
                planned([builds_b(), vec![started("a"), asked("a/adjudicator#0")]].concat()),
                goes_on(
                    vec![
                        judge("a", 1),
                        at_work("implementer", "b", 1),
                        waits("c", &["a", "b"]),
                        close(0),
                    ],
                    Some(0),
                ),
            ),
            (
                "an agent asked for on a piece that landed",
                planned(vec![landed("a"), asked("a/implementer#1")]),
                goes_on(vec![ready("b"), waits("c", &["b"]), close(1)], Some(0)),
            ),
            (
                "one landed, one handed back",
                planned(vec![landed("a"), started("b"), escalated("b")]),
                goes_on(vec![waits("c", &["b"]), close(1)], None),
            ),
        ];
        assert_next(&workflow(), rows);
    }

    /// THE CLOSING STAGE AND THE GATES AT THE RUN'S END: once every piece landed the closing stage is
    /// ready and at hand, and the gates still to pass are the run's one entry, after the units'; a gate
    /// that failed comes before those still to pass, at any time.
    #[test]
    fn once_every_piece_landed_the_closing_stage_is_ready_and_the_gates_come_after_it() {
        let both = || names(&["e2e", "lint"]);
        let to_pass = |gates: Vec<String>| Entry::GatesToPass { gates };
        let e2e_failed = || Entry::GatesFailed {
            gates: names(&["e2e"]),
        };
        let closed = |rest: Vec<Event>| down_to_the_close([vec![landed("checkin")], rest].concat());
        let rows = vec![
            (
                "the last piece to build",
                down_to_c(vec![]),
                goes_on(vec![ready("c"), close(2)], Some(0)),
            ),
            (
                "the closing stage not started",
                down_to_the_close(vec![]),
                goes_on(vec![ready("checkin"), to_pass(both())], Some(0)),
            ),
            (
                "the closing stage at work",
                down_to_the_close(vec![started("checkin"), asked("checkin/implementer#0")]),
                goes_on(
                    vec![at_work("implementer", "checkin", 1), to_pass(both())],
                    Some(0),
                ),
            ),
            (
                "every unit landed",
                closed(vec![]),
                goes_on(vec![to_pass(both())], Some(0)),
            ),
            (
                "one gate passed",
                closed(vec![verdict_at_the_end("e2e", true)]),
                goes_on(vec![to_pass(names(&["lint"]))], Some(0)),
            ),
            (
                "one gate failed, the other to pass",
                closed(vec![verdict_at_the_end("e2e", false)]),
                goes_on(vec![e2e_failed()], Some(0)),
            ),
            (
                "a gate failed and a piece not landed",
                down_to_c(vec![
                    started("c"),
                    escalated("c"),
                    verdict_at_the_end("e2e", false),
                ]),
                goes_on(vec![close(2), e2e_failed()], Some(1)),
            ),
        ];
        assert_next(&workflow(), rows);
    }

    /// THE STATE OF A RUN: a done one is done and no more; a held one says who holds it, with its
    /// entries; one stopped on a spec defect has none, held or not, until an agent is asked for again.
    /// With no state and no entry each unit that has not landed is said where it stands.
    #[test]
    fn a_run_says_its_state_and_with_no_state_and_no_entry_where_its_units_stand() {
        let all_passed = || {
            vec![
                landed("checkin"),
                verdict_at_the_end("e2e", true),
                verdict_at_the_end("lint", true),
            ]
        };
        let of_the_plan = || vec![ready("a"), ready("b"), waits("c", &["a", "b"]), close(0)];
        let is = |states: &[State]| Next {
            states: states.to_vec(),
            ..Next::default()
        };
        let by = |by: &str| State::Held { by: by.to_string() };
        let in_its_last_review = |rest: Vec<Event>| {
            let gates = [
                verdict_at_the_end("e2e", true),
                verdict_at_the_end("lint", true),
            ];
            let in_review = [started("checkin"), unit_status("checkin", "verified")];
            down_to_the_close([in_review.to_vec(), gates.to_vec(), rest].concat())
        };
        let released = || RunReleased::default().to_event().unwrap();
        let goes_on_held = |states: &[State], entries: Vec<Entry>| Next {
            states: states.to_vec(),
            ..goes_on(entries, Some(0))
        };
        let rows = vec![
            ("done", down_to_the_close(all_passed()), is(&[State::Done])),
            (
                "done and held",
                down_to_the_close([all_passed(), vec![held("operator")]].concat()),
                is(&[State::Done]),
            ),
            (
                "held",
                planned(vec![held("host"), held("operator")]),
                goes_on_held(&[by("operator")], of_the_plan()),
            ),
            (
                "released",
                planned(vec![held("operator"), released()]),
                goes_on(of_the_plan(), Some(0)),
            ),
            (
                "stopped on a spec defect, an agent never answered",
                planned(vec![started("a"), asked("a/implementer#0"), defect()]),
                is(&[State::SpecDefect]),
            ),
            (
                "stopped on a spec defect, which holds it",
                planned(vec![defect(), held("conductor")]),
                is(&[by("conductor"), State::SpecDefect]),
            ),
            (
                "stopped on a spec defect with every unit landed",
                down_to_the_close([all_passed(), vec![defect()]].concat()),
                is(&[State::SpecDefect]),
            ),
            (
                "going on since a spec defect",
                down_to_c(vec![defect(), started("c"), asked("c/implementer#0")]),
                goes_on(vec![at_work("implementer", "c", 1), close(2)], Some(0)),
            ),
            (
                "no entry and no state",
                in_its_last_review(vec![]),
                Next {
                    standing: names(&["checkin: reviewing (gates green, awaiting adjudication)"]),
                    ..Next::default()
                },
            ),
            (
                "no entry, and held",
                in_its_last_review(vec![held("operator")]),
                is(&[by("operator")]),
            ),
            ("nothing recorded", vec![], Next::default()),
        ];
        assert_next(&workflow(), rows);
    }

    /// WITH NO WORKFLOW every unit the run does not plan in is a piece, by id, and none closes it; and
    /// where the stages declared do not name a unit the run plans in, it is no piece either.
    #[test]
    fn with_no_stage_to_stand_in_every_unit_but_the_plans_is_a_piece() {
        let read = || planned(vec![landed("a")]);
        let all = || {
            vec![
                ready("b"),
                waits("c", &["b"]),
                waits("checkin", &["b", "c"]),
            ]
        };
        assert_next(
            &[],
            vec![
                ("no stage", read(), goes_on(all(), Some(0))),
                (
                    "the planner at work",
                    run(vec![started("plan"), asked("plan/implementer#0")]),
                    goes_on(
                        vec![
                            waits("critique", &["plan"]),
                            at_work("implementer", "plan", 1),
                        ],
                        Some(1),
                    ),
                ),
            ],
        );
        let only_builds = [
            stage("checkin", &["implement"], false),
            stage("implement", &[], true),
        ];
        let want = goes_on(vec![ready("b"), waits("c", &["b"]), close(1)], Some(0));
        assert_next(&only_builds, vec![("no stage of the plan", read(), want)]);
    }

    /// A run of units that are each a stage's own has no piece: its gates are still to pass once every
    /// unit landed, and not before.
    #[test]
    fn the_gates_of_a_run_with_no_piece_wait_for_every_unit() {
        let alone = [stage("build", &[], false)];
        let plan = json!({"units": ["build"], "deferred": ["e2e"]});
        let start = vec![run_started("r", &[]), ev_value(TYPE_DAG_RECORDED, plan)];
        let gates = names(&["e2e"]);
        let rows = vec![
            (
                "not built",
                start.clone(),
                goes_on(vec![ready("build")], Some(0)),
            ),
            (
                "built",
                [start, vec![landed("build")]].concat(),
                goes_on(vec![Entry::GatesToPass { gates }], Some(0)),
            ),
        ];
        assert_next(&alone, rows);
    }

    /// The records of a run before the current one say nothing of it, as the Theater reads it, and a
    /// record that does not decode is the fold's own failure.
    #[test]
    fn next_reads_the_current_run_and_fails_where_the_fold_does() {
        let earlier = planned(vec![started("a"), asked("a/implementer#0")]);
        let read = [earlier, down_to_c(vec![])].concat();
        let want = goes_on(vec![ready("c"), close(2)], Some(0));
        assert_next(&workflow(), vec![("a run after another", read, want)]);

        let broken = [
            run_started("r", &[]),
            crate::test_support::ev(TYPE_DAG_RECORDED, "null"),
        ];
        let why = next(&broken, 0, workflow()).unwrap_err().to_string();
        let undecoded = "invalid type: null, expected struct DagRecorded at line 1 column 4";
        assert_eq!(why, undecoded);
    }
}
