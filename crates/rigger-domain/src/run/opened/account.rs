//! THE SHORT ACCOUNT OF AN OPEN RUN (spec 301), from the facts it recorded: what was asked, whether
//! its plan is on record, and where each piece its count counts stood last. What the run says of
//! itself, its closing account among it, is read by [`crate::run::accounts`] and not told here.

use std::collections::HashMap;
use std::time::SystemTime;

use serde::Serialize;
use serde_json::Value;

use crate::agent::TYPE_UNIT_PROPOSED;
use crate::eventstore::Event;
use crate::ledger::{
    RunState, Status, TYPE_DAG_RECORDED, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED,
    TYPE_UNIT_INTEGRATED, TYPE_UNIT_RESUMED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use crate::run::list::{counted_pieces, runs_of, Count, Proposed, SetOut};
use crate::run::TYPE_RUN_STARTED;

use super::OpenedRun;

/// The run-stream types the account is told from, and so the only ones a new event of can change it.
pub const ACCOUNT_TYPES: [&str; 9] = [
    TYPE_RUN_STARTED,
    TYPE_DAG_RECORDED,
    TYPE_UNIT_PROPOSED,
    TYPE_UNIT_STARTED,
    TYPE_UNIT_STATUS,
    TYPE_UNIT_FAILED,
    TYPE_UNIT_ESCALATED,
    TYPE_UNIT_RESUMED,
    TYPE_UNIT_INTEGRATED,
];

/// What a run was asked and what came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    /// The spec the run started from, or its criteria.
    pub asked: SetOut,
    pub plan: Plan,
    /// How many of its records of [`ACCOUNT_TYPES`] do not decode, a start left aside, which
    /// [`Account::asked`] tells of.
    pub unread: usize,
    /// The pieces its count counts ([`counted_pieces`]), by id.
    pub pieces: Vec<Piece>,
}

/// What stands on record of a run's plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Plan {
    Recorded,
    NotRecorded,
    /// Its last record does not decode, or the archive that may hold it could not be read.
    Unreadable,
}

/// One piece of a run, where it stood last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub id: String,
    /// Whether the run plans in it, so that it is a step of the run's own and no piece of the work.
    pub own_step: bool,
    pub stood: Stood,
    /// When it came to stand there, `None` for one that nothing on record moved.
    pub at: Option<SystemTime>,
}

/// Where a piece stood last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stood {
    NotStarted,
    UnderWay,
    Built,
    ChecksPassed,
    Approved,
    Landed,
    AttemptFailed,
    /// The run was done with it unlanded: out of attempts, stopped, or waiting for an answer.
    HandedBack,
    /// Given more attempts by hand, none of them begun.
    Resumed,
}

impl From<Status> for Stood {
    fn from(status: Status) -> Self {
        match status {
            Status::Pending => Stood::NotStarted,
            Status::Grounding | Status::Red => Stood::UnderWay,
            Status::Green => Stood::Built,
            Status::Verified => Stood::ChecksPassed,
            Status::Reviewed => Stood::Approved,
            Status::Integrated => Stood::Landed,
            Status::Failed => Stood::AttemptFailed,
            Status::Escalated => Stood::HandedBack,
        }
    }
}

/// The piece `e` is a lifecycle record of, named by the key [`RunState::apply`] reads for its type,
/// `None` for any other record. A start carries both keys.
fn piece_of(e: &Event) -> Option<String> {
    let key = match e.type_.as_str() {
        TYPE_UNIT_RESUMED => "unit",
        TYPE_UNIT_STARTED | TYPE_UNIT_STATUS | TYPE_UNIT_FAILED | TYPE_UNIT_ESCALATED
        | TYPE_UNIT_INTEGRATED => "id",
        _ => return None,
    };
    e.decode::<Value>()?[key].as_str().map(str::to_string)
}

/// The account of `run`. Its pieces and its plan are those its heading counts, but that a record
/// which does not decode is left out here, where it costs the heading its count.
pub fn account(run: &OpenedRun) -> Account {
    let mut state = RunState::new();
    let mut last: HashMap<String, (Stood, SystemTime)> = HashMap::new();
    let mut read = Vec::new();
    let mut unread = 0;
    let mut plan_unread = false;
    let told_from = |e: &&Event| ACCOUNT_TYPES.contains(&e.type_.as_str());
    for e in run.events.iter().filter(told_from) {
        let piece = piece_of(e);
        let status = |state: &RunState| {
            let unit = piece.as_ref().and_then(|id| state.units.get(id));
            unit.map(|unit| unit.status).unwrap_or_default()
        };
        let before = status(&state);
        let decoded = match e.type_.as_str() {
            TYPE_UNIT_PROPOSED => e.decode::<Proposed>().is_some(),
            _ => state.apply(e).is_ok(),
        };
        if e.type_ == TYPE_DAG_RECORDED {
            plan_unread = !decoded;
        }
        if decoded || e.type_ == TYPE_RUN_STARTED {
            read.push(e.clone());
        } else {
            unread += 1;
        }
        let after = status(&state);
        // Most of a piece's `UnitStatus` records mark a step and leave where it stands as it was.
        let moved = decoded && (e.type_ != TYPE_UNIT_STATUS || after != before);
        if let Some(id) = piece.filter(|_| moved) {
            let stood = match e.type_.as_str() {
                TYPE_UNIT_RESUMED => Stood::Resumed,
                _ => after.into(),
            };
            last.insert(id, (stood, e.valid_from));
        }
    }
    let row = runs_of(&read, run.may_hold_more()).pop();
    let (asked, count) = row.map_or((SetOut::NotRecorded, None), |row| {
        (row.set_out, Some(row.count))
    });
    let plan = match count {
        _ if plan_unread => Plan::Unreadable,
        Some(Count::Counted { .. }) => Plan::Recorded,
        Some(Count::PlanUnreadable { .. } | Count::Unreadable) => Plan::Unreadable,
        Some(Count::PlanNotRecorded { .. }) | None => Plan::NotRecorded,
    };
    let pieces = counted_pieces(&read).into_iter().map(|id| {
        let last = last.get(&id);
        Piece {
            own_step: state.planning.contains(&id),
            stood: last.map_or(Stood::NotStarted, |(stood, _)| *stood),
            at: last.map(|(_, at)| *at),
            id,
        }
    });
    Account {
        asked,
        plan,
        unread,
        pieces: pieces.collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::of;
    use super::*;
    use crate::eventstore::Event;
    use crate::run::list::{runs_of, Archive, Count};
    use crate::spawn::META_SPAWN;
    use crate::test_support::{at, ev, ev_value, run_started};
    use serde_json::json;
    use Stood::*;

    /// The run `events` make, each dated at its place among them, 1, 2, ..., in seconds.
    fn opened(mut events: Vec<Event>, archive: Archive) -> OpenedRun {
        for (i, e) in events.iter_mut().enumerate() {
            e.valid_from = at(i as u64 + 1);
        }
        OpenedRun {
            events,
            archive,
            latest: false,
        }
    }

    /// The `UnitStatus` of `id` that says `status`.
    fn status(id: &str, status: &str) -> Event {
        ev_value("UnitStatus", json!({"id": id, "status": status}))
    }

    /// The recorded plan of `units`, `planning` those the run plans in.
    fn plan(units: &[&str], planning: &[&str]) -> Event {
        ev_value("DagRecorded", json!({"units": units, "planning": planning}))
    }

    /// A proposal of `id` for the criterion `serves`, made by the planning pass `spawn`.
    fn proposed(id: &str, serves: &str, spawn: &str) -> Event {
        ev_value("UnitProposed", json!({"id": id, "criterion": serves}))
            .with_meta(META_SPAWN, spawn)
    }

    /// A piece of the work as an account lists it.
    fn piece(id: &str, stood: Stood, since: Option<u64>) -> Piece {
        Piece {
            id: id.to_string(),
            own_step: false,
            stood,
            at: since.map(at),
        }
    }

    /// WHERE A PIECE STOOD LAST is what the last record that moved it says, dated by that record: a
    /// mark that moves nothing leaves both as they were.
    #[test]
    fn a_piece_stands_where_the_last_record_that_moved_it_left_it() {
        let started = || of("UnitStarted", "u");
        let failed = || of("UnitFailed", "u");
        let handed_back = || of("UnitEscalated", "u");
        let resumed = || ev_value("UnitResumed", json!({"unit": "u", "attempts_granted": 1}));
        // (the case, the piece's records from second 2 on, where it stood last and since when)
        let cases = [
            ("only planned", vec![], NotStarted, None),
            (
                "marked before it started",
                vec![status("u", "adoption-recorded")],
                NotStarted,
                None,
            ),
            ("started", vec![started()], UnderWay, Some(3)),
            (
                "started, by a record naming it twice as the conductor writes one",
                vec![ev_value("UnitStarted", json!({"id": "u", "unit": "u"}))],
                UnderWay,
                Some(3),
            ),
            (
                "its tests written",
                vec![started(), status("u", "red")],
                UnderWay,
                Some(4),
            ),
            (
                "built",
                vec![started(), status("u", "green")],
                Built,
                Some(4),
            ),
            (
                "checked",
                vec![started(), status("u", "green"), status("u", "verified")],
                ChecksPassed,
                Some(5),
            ),
            (
                "approved on a stage that does not merge",
                vec![
                    started(),
                    status("u", "reviewed"),
                    status("u", "ended-unmerged"),
                ],
                Approved,
                Some(4),
            ),
            (
                "landed, and marked since",
                vec![
                    started(),
                    of("UnitIntegrated", "u"),
                    status("u", "compensation-queued"),
                ],
                Landed,
                Some(4),
            ),
            (
                "a landing taken back",
                vec![started(), of("UnitIntegrated", "u"), failed()],
                AttemptFailed,
                Some(5),
            ),
            (
                "failed twice with nothing between",
                vec![started(), failed(), failed()],
                AttemptFailed,
                Some(5),
            ),
            (
                "handed back",
                vec![started(), failed(), handed_back()],
                HandedBack,
                Some(5),
            ),
            (
                "resumed, and marked since",
                vec![
                    started(),
                    failed(),
                    handed_back(),
                    resumed(),
                    status("u", "checks-start"),
                ],
                Resumed,
                Some(6),
            ),
            (
                "failed again once resumed",
                vec![started(), handed_back(), resumed(), failed()],
                AttemptFailed,
                Some(6),
            ),
            (
                "gone on with an answer",
                vec![started(), handed_back(), status("u", "answered")],
                UnderWay,
                Some(5),
            ),
        ];
        for (case, records, stood, since) in cases {
            let start = vec![run_started("r", &["a"]), plan(&["u"], &[])];
            let run = opened([start, records].concat(), Archive::Read);
            assert_eq!(account(&run).pieces, [piece("u", stood, since)], "{case}");
        }
    }

    /// THE PIECES ARE THOSE THE HEADING COUNTS, whatever the run recorded of its plan, and the plan
    /// is said to be on record, not recorded or unreadable as the count takes it; a record that does
    /// not decode is left out and counted.
    #[test]
    fn an_account_lists_the_pieces_the_count_counts_and_what_stands_of_the_plan() {
        let unreadable = || Archive::Unreadable {
            reason: "why".to_string(),
        };
        let landed = |id: &str| of("UnitIntegrated", id);
        let own_step = |id: &str, since| Piece {
            own_step: true,
            ..piece(id, Landed, Some(since))
        };
        // (the case, the records from second 2 on, the archive, the plan, those left out, the pieces)
        let cases = [
            (
                "a plan with the run's own steps and a piece started outside it",
                vec![
                    plan(&["plan", "a", "b"], &["plan"]),
                    landed("plan"),
                    landed("a"),
                    of("UnitStarted", "extra"),
                ],
                Archive::Read,
                Plan::Recorded,
                0,
                vec![
                    piece("a", Landed, Some(4)),
                    piece("b", NotStarted, None),
                    piece("extra", UnderWay, Some(5)),
                    own_step("plan", 3),
                ],
            ),
            (
                "a piece a later plan dropped before it started",
                vec![plan(&["a", "b"], &[]), plan(&["a"], &[])],
                unreadable(),
                Plan::Recorded,
                0,
                vec![piece("a", NotStarted, None)],
            ),
            (
                "the last pass's proposals standing in for a plan",
                vec![
                    proposed("old", "a", "plan/implementer#0"),
                    proposed("new", "a", "plan/replan#1"),
                    landed("new"),
                ],
                Archive::Read,
                Plan::Recorded,
                0,
                vec![piece("new", Landed, Some(4))],
            ),
            (
                "proposals a recorded plan left out",
                vec![proposed("p", "a", "plan/implementer#0"), plan(&["q"], &[])],
                Archive::Read,
                Plan::Recorded,
                0,
                vec![piece("q", NotStarted, None)],
            ),
            (
                "no plan",
                vec![landed("a")],
                Archive::Absent,
                Plan::NotRecorded,
                0,
                vec![piece("a", Landed, Some(2))],
            ),
            (
                "no plan where the archive could not be read",
                vec![landed("a")],
                unreadable(),
                Plan::Unreadable,
                0,
                vec![piece("a", Landed, Some(2))],
            ),
            (
                "nothing past the start",
                vec![],
                Archive::Read,
                Plan::NotRecorded,
                0,
                vec![],
            ),
            (
                "records that do not decode, no plan among them, one of a type it is not told from",
                vec![
                    plan(&["a"], &[]),
                    ev("UnitIntegrated", "{"),
                    ev("RunHeld", "{"),
                    of("UnitStarted", "a"),
                ],
                Archive::Read,
                Plan::Recorded,
                1,
                vec![piece("a", UnderWay, Some(5))],
            ),
            (
                "a proposal that does not decode among those standing in for a plan",
                vec![
                    proposed("p", "a", "plan/implementer#0"),
                    ev("UnitProposed", "{"),
                ],
                Archive::Read,
                Plan::Recorded,
                1,
                vec![piece("p", NotStarted, None)],
            ),
            (
                "a last plan that does not decode",
                vec![plan(&["a"], &[]), ev("DagRecorded", "{")],
                Archive::Read,
                Plan::Unreadable,
                1,
                vec![piece("a", NotStarted, None)],
            ),
            (
                "a plan that does not decode before one that does",
                vec![ev("DagRecorded", "{"), plan(&["a"], &[])],
                Archive::Read,
                Plan::Recorded,
                1,
                vec![piece("a", NotStarted, None)],
            ),
        ];
        for (case, records, archive, plan, unread, pieces) in cases {
            let start = vec![run_started("r", &["a"])];
            let run = opened([start, records].concat(), archive);
            let expected = Account {
                asked: SetOut::Criteria {
                    criteria: vec!["a".to_string()],
                },
                plan,
                unread,
                pieces,
            };
            let told = account(&run);
            assert_eq!(told, expected, "{case}");
            let landed = told.pieces.iter().filter(|p| p.stood == Landed).count();
            let listed = told.pieces.len();
            match runs_of(&run.events, &run.archive)[0].count {
                Count::Counted { landed: l, planned } => {
                    assert_eq!(
                        (landed, listed),
                        (l, planned),
                        "{case}: the heading's count"
                    )
                }
                Count::PlanNotRecorded { landed: l } | Count::PlanUnreadable { landed: l } => {
                    assert_eq!(landed, l, "{case}: the heading's count")
                }
                Count::Unreadable => assert_ne!(unread, 0, "{case}: the heading's count"),
            }
        }
    }

    /// AN ARCHIVE THAT COULD NOT BE READ may hold an earlier run's plan and never the latest's, whose
    /// records are all in the log.
    #[test]
    fn only_an_earlier_runs_plan_may_be_in_an_archive_that_cannot_be_read() {
        for (latest, plan) in [(false, Plan::Unreadable), (true, Plan::NotRecorded)] {
            let reason = "why".to_string();
            let run = OpenedRun {
                latest,
                ..opened(vec![run_started("r", &[])], Archive::Unreadable { reason })
            };
            assert_eq!(account(&run).plan, plan, "latest: {latest}");
        }
    }

    /// WHAT WAS ASKED is what the run's first start says, and a start that does not decode leaves the
    /// rest of the account standing. A run started again under its id is one account.
    #[test]
    fn an_account_says_what_the_runs_start_asked() {
        let spec = |spec: &str| ev_value("RunStarted", json!({"run": "r", "spec": spec}));
        let of_spec = |spec: &str| SetOut::Spec {
            spec: spec.to_string(),
        };
        let unread_start = || ev("RunStarted", "{").with_meta("run_id", "r");
        // (the run's first start, a later one, what was asked)
        let cases = [
            (
                spec("specs/1.md"),
                spec("specs/2.md"),
                of_spec("specs/1.md"),
            ),
            (spec(""), unread_start(), SetOut::NotRecorded),
            (unread_start(), spec("specs/2.md"), SetOut::Unreadable),
        ];
        for (first, again, asked) in cases {
            let records = vec![first, plan(&["a"], &[]), again, of("UnitStarted", "a")];
            let told = Account {
                asked,
                plan: Plan::Recorded,
                unread: 0,
                pieces: vec![piece("a", UnderWay, Some(4))],
            };
            assert_eq!(account(&opened(records, Archive::Read)), told);
        }
    }
}
