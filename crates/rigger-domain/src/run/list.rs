//! THE RUNS LIST (spec 212): what every run of a project set out to do, when it started and how
//! many of its pieces landed, latest first, folded from the few types of the run stream that say
//! so ([`RUN_LIST_TYPES`]). It is a fold over the log's read joined with the episode archive's,
//! whose state ([`Archive`]) decides what a run with no plan in that read is said to lack.

use std::collections::{BTreeSet, HashMap};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::agent::TYPE_UNIT_PROPOSED;
use crate::eventstore::{Error, Event, EventStore, TypeSelection};
use crate::ledger::{
    DagRecorded, RunState, TYPE_DAG_RECORDED, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_STARTED,
};
use crate::questions::stamp;
use crate::wave::served_criterion;

use super::live::said_run;
use super::{RunStarted, META_RUN_ID, TYPE_RUN_STARTED};

/// The run-stream types the list folds, and so the only ones a new event of can change a row: the
/// starts, what started, landed and was taken back, and the two records of a plan. The two plan
/// types are episodic, so `rigger reset --runs` moves an ended run's to the episode archive.
pub const RUN_LIST_TYPES: [&str; 6] = [
    TYPE_RUN_STARTED,
    TYPE_UNIT_STARTED,
    TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_FAILED,
    TYPE_DAG_RECORDED,
    TYPE_UNIT_PROPOSED,
];

/// Every run's [`RUN_LIST_TYPES`] events on `stream`, and nothing else.
pub fn read_runs(store: &dyn EventStore, stream: &str) -> Result<Vec<Event>, Error> {
    store.read_stream_typed(stream, 0, TypeSelection::Only(&RUN_LIST_TYPES))
}

/// What stands of the episode archive a read of the runs joined to the log's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Archive {
    /// The read holds all there is of the record: the archive was read, or the log is one whose
    /// episodes are never moved.
    Read,
    /// No archive file stands beside the log.
    Absent,
    /// The archive is there and nothing of it is in the read: it could not be read, or it is not that
    /// log's (spec 315). `reason` says which.
    Unreadable { reason: String },
}

/// What a run set out to do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SetOut {
    /// The spec it started from.
    Spec { spec: String },
    /// The criteria it started with, where its start names no spec.
    Criteria { criteria: Vec<String> },
    /// Its start names neither.
    NotRecorded,
    /// Its start does not decode.
    Unreadable,
}

/// How many of a run's pieces landed, and of how many it planned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Count {
    /// Its plan is on record ([`RunState::unit_tally`]).
    Counted { landed: usize, planned: usize },
    /// No plan of it is on record.
    PlanNotRecorded { landed: usize },
    /// The read holds no plan of it, and an archive that may hold one is [`Archive::Unreadable`].
    PlanUnreadable { landed: usize },
    /// One of its records does not decode.
    Unreadable,
}

/// One run of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRow {
    /// The run id its start names, `None` where it names none.
    pub id: Option<String>,
    pub set_out: SetOut,
    /// When it started: the valid time of its first start.
    pub started: SystemTime,
    pub count: Count,
}

/// The runs `events` holds, latest first, `archive` being what stands of the archive that read was
/// joined with. `events` are in log order, and each run's are those that say they are of it
/// (`said_run`), any number of runs being live at once, with those that say of no run and no clone,
/// from before the stamps, which stand from its start to the next. A run id that started more than
/// once is one row at its first start, and a record that says nothing before every start, one of
/// the project's own and one of a run whose start is not here are of no row. A record that does not
/// decode costs its own run's row alone: a start that does not decode opens a row here, where
/// [`run_attribution`](super::run_attribution) and [`run_of_each`](super::live::run_of_each) pass
/// over it and leave what stands after it to the run before.
pub fn runs_of(events: &[Event], archive: &Archive) -> Vec<RunRow> {
    let mut runs: Vec<Run> = Vec::new();
    let mut current = None;
    for e in events {
        if e.type_ != TYPE_RUN_STARTED {
            let of = match said_run(e) {
                Some(said) => {
                    (runs.iter()).rposition(|run| said.is_some() && run.id.as_deref() == said)
                }
                None => current,
            };
            if let Some(at) = of {
                let run: &mut Run = &mut runs[at];
                run.records.push(e);
            }
            continue;
        }
        let started = e.decode::<RunStarted>();
        let id = (started.as_ref().map(|s| s.run.as_str()))
            .or_else(|| e.meta.get(META_RUN_ID).map(String::as_str))
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        let known = runs.iter().position(|run| id.is_some() && run.id == id);
        current = known.or_else(|| {
            runs.push(Run {
                id,
                start: e,
                started,
                records: Vec::new(),
            });
            Some(runs.len() - 1)
        });
    }
    runs.iter().rev().map(|run| run.row(archive)).collect()
}

/// One run's records among those the list folds.
struct Run<'a> {
    id: Option<String>,
    start: &'a Event,
    /// Its start decoded, `None` when it does not decode.
    started: Option<RunStarted>,
    records: Vec<&'a Event>,
}

impl Run<'_> {
    fn row(&self, archive: &Archive) -> RunRow {
        RunRow {
            id: (self.started.as_ref().map(|s| s.run.clone())).filter(|id| !id.is_empty()),
            set_out: self.set_out(),
            started: self.start.valid_from,
            count: self.count(archive),
        }
    }

    fn set_out(&self) -> SetOut {
        match &self.started {
            None => SetOut::Unreadable,
            Some(start) if !start.spec.is_empty() => SetOut::Spec {
                spec: start.spec.clone(),
            },
            Some(start) if !start.criteria.is_empty() => SetOut::Criteria {
                criteria: start.criteria.clone(),
            },
            Some(_) => SetOut::NotRecorded,
        }
    }

    /// The run's count as the status line counts it ([`RunState::unit_tally`]), its latest
    /// proposals ([`Run::proposed`]) standing in for a plan the conductor recorded none of.
    fn count(&self, archive: &Archive) -> Count {
        let mut state = RunState::new();
        if self.records.iter().any(|e| state.apply(e).is_err()) {
            return Count::Unreadable;
        }
        let mut planned = self.records.iter().any(|e| e.type_ == TYPE_DAG_RECORDED);
        if !planned {
            state.owed = self.proposed();
            planned = !state.owed.is_empty();
        }
        let (landed, total) = state.unit_tally();
        match archive {
            _ if planned => Count::Counted {
                landed,
                planned: total,
            },
            Archive::Unreadable { .. } => Count::PlanUnreadable { landed },
            Archive::Read | Archive::Absent => Count::PlanNotRecorded { landed },
        }
    }

    /// The units the run's proposals leave planned: for each criterion, those the last planning
    /// pass to serve it proposed, whatever the order they were logged in. A pass is the spawn that
    /// proposed, else the `episode` the proposal's body names, the passes in the order each first
    /// proposed; a proposal with neither is of none, before them all. A proposal naming no
    /// criterion of the run is replaced by none; one naming no criterion at all in a run that has
    /// some was refused, and one that does not decode was never taken.
    fn proposed(&self) -> BTreeSet<String> {
        let criteria = self.started.as_ref().map_or(&[][..], |s| &s.criteria);
        let mut passes: HashMap<String, usize> = HashMap::new();
        let mut units: HashMap<String, (Option<usize>, Option<usize>)> = HashMap::new();
        for e in self
            .records
            .iter()
            .filter(|e| e.type_ == TYPE_UNIT_PROPOSED)
        {
            let Some(unit) = e.decode::<Proposed>().filter(|unit| !unit.id.is_empty()) else {
                continue;
            };
            let episode = stamp(e).unwrap_or(&unit.episode);
            let pass = (!episode.is_empty()).then(|| {
                let next = passes.len();
                *passes.entry(episode.to_string()).or_insert(next)
            });
            if let Some((_, last)) = units.get_mut(&unit.id) {
                *last = pass;
            } else if criteria.is_empty() || !unit.criterion.trim().is_empty() {
                let serves = served_criterion(criteria, &unit.criterion, &unit.criterion_id);
                units.insert(unit.id, (serves, pass));
            }
        }
        let mut latest: HashMap<usize, Option<usize>> = HashMap::new();
        for (serves, pass) in units.values() {
            if let Some(criterion) = serves {
                let last = latest.entry(*criterion).or_insert(*pass);
                *last = (*last).max(*pass);
            }
        }
        units
            .into_iter()
            .filter(|(_, (serves, pass))| {
                serves.is_none_or(|criterion| latest[&criterion] == *pass)
            })
            .map(|(id, _)| id)
            .collect()
    }
}

/// The ids of the pieces a run's [`Count`] counts ([`Run::count`]), `events` being that run's from
/// its start: those of its latest plan, or where it recorded none those its proposals leave planned,
/// and every one it started. A record that does not decode names none.
pub fn counted_pieces(events: &[Event]) -> BTreeSet<String> {
    let mut state = RunState::new();
    for e in events.iter().filter(|e| e.type_ != TYPE_RUN_STARTED) {
        let _ = state.apply(e);
    }
    state.owed.extend(proposed_alone(events));
    state.unit_ids().into_iter().map(str::to_string).collect()
}

/// The units the proposals of a run that recorded no plan leave planned ([`Run::proposed`]), `events`
/// being that run's from its start: none of one that recorded a plan, though it does not decode.
fn proposed_alone(events: &[Event]) -> BTreeSet<String> {
    let (starts, records): (Vec<&Event>, Vec<&Event>) =
        events.iter().partition(|e| e.type_ == TYPE_RUN_STARTED);
    let planned = records.iter().any(|e| e.type_ == TYPE_DAG_RECORDED);
    let Some(start) = starts.first().filter(|_| !planned) else {
        return BTreeSet::new();
    };
    let run = Run {
        id: None,
        start,
        started: start.decode(),
        records,
    };
    run.proposed()
}

/// A stand-in for the plan of a run that recorded its proposals alone, which a fold that knows no
/// proposal reads in that plan's place: of its [`counted_pieces`], made when the run started. `None`
/// where a plan is on record, one that does not decode included, or no proposal stands for one.
pub fn plan_proposed(events: &[Event]) -> Option<Event> {
    if proposed_alone(events).is_empty() {
        return None;
    }
    let plan = DagRecorded::of(&counted_pieces(events), Vec::new());
    let mut plan = Event::new(
        TYPE_DAG_RECORDED,
        serde_json::json!(plan).to_string().into_bytes(),
    );
    plan.recorded_at = events.first()?.recorded_at;
    Some(plan)
}

/// What the list reads of a proposal's body.
#[derive(Deserialize)]
pub(super) struct Proposed {
    id: String,
    /// The text of the criterion it serves, under either name the conductor takes it by.
    #[serde(default, alias = "coverage")]
    criterion: String,
    #[serde(default)]
    criterion_id: String,
    /// The planning pass it names, read where no spawn is stamped on it.
    #[serde(default)]
    episode: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn::META_SPAWN;
    use crate::test_support::{
        at, ev, ev_at, positions_of, stamped, CountedRead, HandBuiltLog, ReadCountingStore,
    };
    use serde_json::json;

    const STREAM: &str = "run";
    /// The criteria a run of these tests starts with.
    const CRITERIA: [&str; 2] = ["the first thing", "the second thing"];

    /// `events` placed at positions 1, 2, ... and dated at their position, in seconds.
    fn placed(events: Vec<Event>) -> Vec<Event> {
        let place = |(i, mut e): (usize, Event)| {
            e.position = i as u64 + 1;
            e.valid_from = at(e.position);
            e
        };
        events.into_iter().enumerate().map(place).collect()
    }

    /// A start of `run` from `spec` and [`CRITERIA`].
    fn started(run: &str, spec: &str) -> Event {
        ev_at(
            0,
            TYPE_RUN_STARTED,
            json!({"run": run, "spec": spec, "criteria": CRITERIA}),
        )
    }

    /// A record of `type_` naming the unit `id`.
    fn of(type_: &str, id: &str) -> Event {
        ev_at(0, type_, json!({ "id": id }))
    }

    /// The units `ids` started and landed.
    fn landed(ids: &[&str]) -> Vec<Event> {
        let both = |id: &&str| [of(TYPE_UNIT_STARTED, id), of(TYPE_UNIT_INTEGRATED, id)];
        ids.iter().flat_map(both).collect()
    }

    /// A recorded plan of `units`.
    fn dag(units: &[&str]) -> Event {
        let units: Vec<String> = units.iter().map(|u| u.to_string()).collect();
        ev_at(
            0,
            TYPE_DAG_RECORDED,
            json!(DagRecorded::of(&units, Vec::new())),
        )
    }

    /// A proposal of `id` serving `criterion` by its text, made by `spawn` (unstamped when empty).
    fn proposed(id: &str, criterion: &str, spawn: &str) -> Event {
        ev_at(
            0,
            TYPE_UNIT_PROPOSED,
            json!({"id": id, "criterion": criterion}),
        )
        .with_meta(META_SPAWN, spawn)
    }

    /// `event`, a proposal, naming `episode` in its body as the planning pass that made it.
    fn in_episode(mut event: Event, episode: &str) -> Event {
        let mut body: serde_json::Value = event.decode().unwrap();
        body["episode"] = json!(episode);
        event.data = body.to_string().into_bytes();
        event
    }

    const FIRST: &str = "plan/implementer#0";
    const REPLAN: &str = "plan/replan#1";

    /// THE COUNT OF ONE RUN: landed of the latest recorded plan and every unit started, the
    /// proposals of the last planning pass standing in where no plan was recorded.
    #[test]
    fn a_runs_count_is_what_landed_of_its_latest_plan() {
        let [one, two] = CRITERIA;
        let counted = |landed, planned| Count::Counted { landed, planned };
        let not_recorded = |landed| Count::PlanNotRecorded { landed };
        // (the case, the run's records past its start, its count)
        let cases: Vec<(&str, Vec<Event>, Count)> = vec![
            (
                "a recorded plan with nothing started",
                vec![dag(&["a", "b"])],
                counted(0, 2),
            ),
            (
                "a recorded plan, one of its units landed",
                [vec![dag(&["plan", "a", "b"])], landed(&["a"])].concat(),
                counted(1, 3),
            ),
            (
                "a unit started outside the recorded plan",
                [vec![dag(&["a"])], landed(&["a", "extra"])].concat(),
                counted(2, 2),
            ),
            (
                "a recorded plan replaced by a later one",
                [
                    vec![dag(&["a", "b", "c"]), dag(&["a", "d"])],
                    landed(&["a"]),
                ]
                .concat(),
                counted(1, 2),
            ),
            (
                "a recorded plan beside proposals it left out",
                vec![
                    proposed("p", one, FIRST),
                    proposed("q", two, FIRST),
                    dag(&["p"]),
                ],
                counted(0, 1),
            ),
            (
                "proposals alone, with the units no planner proposes",
                [
                    landed(&["plan", "plan-critique"]),
                    vec![proposed("a", one, FIRST), proposed("b", two, FIRST)],
                    landed(&["a"]),
                ]
                .concat(),
                counted(3, 4),
            ),
            (
                "a criterion split into two proposals of one pass",
                vec![proposed("a", one, FIRST), proposed("b", one, FIRST)],
                counted(0, 2),
            ),
            (
                "proposals re-planned under new ids",
                vec![
                    proposed("a", one, FIRST),
                    proposed("b", two, FIRST),
                    proposed("a2", one, REPLAN),
                    proposed("a3", one, REPLAN),
                ],
                counted(0, 3),
            ),
            (
                "proposals re-planned under one kept id and one new",
                vec![
                    proposed("a", one, FIRST),
                    proposed("b", one, FIRST),
                    proposed("c", one, REPLAN),
                    proposed("a", one, REPLAN),
                ],
                counted(0, 2),
            ),
            (
                "a re-planned unit that had landed still counts",
                [
                    vec![proposed("a", one, FIRST)],
                    landed(&["a"]),
                    vec![proposed("a2", one, REPLAN)],
                ]
                .concat(),
                counted(1, 2),
            ),
            (
                "an unstamped proposal logged after a stamped one replaces nothing",
                vec![
                    proposed("a", one, FIRST),
                    proposed("b", one, ""),
                    proposed("c", two, ""),
                    proposed("d", two, ""),
                ],
                counted(0, 3),
            ),
            (
                "an unstamped proposal is of the pass its body names",
                vec![
                    in_episode(proposed("a", one, ""), FIRST),
                    in_episode(proposed("b", one, ""), REPLAN),
                    in_episode(proposed("c", one, ""), REPLAN),
                ],
                counted(0, 2),
            ),
            (
                "a stamp outranks the pass the body names",
                vec![
                    in_episode(proposed("a", one, FIRST), REPLAN),
                    in_episode(proposed("b", one, REPLAN), REPLAN),
                ],
                counted(0, 1),
            ),
            (
                "proposals serving no criterion of the run are replaced by none",
                vec![
                    proposed("a", "something else", FIRST),
                    proposed("b", "something else", REPLAN),
                ],
                counted(0, 2),
            ),
            (
                "a proposal with no criterion was refused, and one that does not decode never read",
                vec![
                    proposed("a", " ", FIRST),
                    ev(TYPE_UNIT_PROPOSED, "{"),
                    proposed("b", one, FIRST),
                ],
                counted(0, 1),
            ),
            (
                "neither a plan nor a proposal",
                landed(&["a", "b"]),
                not_recorded(2),
            ),
            ("nothing past the start", vec![], not_recorded(0)),
            (
                "a landing taken back",
                [
                    vec![dag(&["a", "b"])],
                    landed(&["a", "b"]),
                    vec![of(TYPE_UNIT_FAILED, "a")],
                ]
                .concat(),
                counted(1, 2),
            ),
            (
                "a record that does not decode",
                [landed(&["a"]), vec![ev(TYPE_DAG_RECORDED, "{")]].concat(),
                Count::Unreadable,
            ),
        ];
        for (case, records, count) in cases {
            let events = placed([vec![started("r", "specs/a.md")], records].concat());
            let row = RunRow {
                id: Some("r".to_string()),
                set_out: SetOut::Spec {
                    spec: "specs/a.md".to_string(),
                },
                started: at(1),
                count,
            };
            assert_eq!(runs_of(&events, &Archive::Read), [row], "{case}");
        }
    }

    /// WITH NO PLAN IN THE READ, the archive's state decides what is said of it: not recorded,
    /// unless an archive that could not be read may hold it. A plan in the read is counted
    /// whatever became of the archive.
    #[test]
    fn a_run_with_no_plan_in_the_read_lacks_what_the_archives_state_says() {
        let unreadable = Archive::Unreadable {
            reason: "why".to_string(),
        };
        let cases = [
            (Archive::Read, Count::PlanNotRecorded { landed: 1 }),
            (Archive::Absent, Count::PlanNotRecorded { landed: 1 }),
            (unreadable, Count::PlanUnreadable { landed: 1 }),
        ];
        for (archive, without) in cases {
            let events = placed(
                [
                    vec![started("r1", "")],
                    landed(&["a"]),
                    vec![started("r2", ""), dag(&["a", "b"])],
                ]
                .concat(),
            );
            let counts: Vec<Count> = runs_of(&events, &archive).iter().map(|r| r.count).collect();
            assert_eq!(
                counts,
                [
                    Count::Counted {
                        landed: 0,
                        planned: 2
                    },
                    without
                ],
                "{archive:?}"
            );
        }
    }

    /// ONE ROW PER RUN, LATEST FIRST, each folded from its own records alone: a start no reader
    /// decodes costs its own row what it set out to do, and a run id started twice is one row at
    /// its first start.
    #[test]
    fn the_runs_are_listed_latest_first_each_by_what_its_start_says() {
        let events = placed(
            [
                landed(&["before any run"]),                            // 1, 2
                vec![ev_at(0, TYPE_RUN_STARTED, json!({"run": "r1"}))], // 3
                landed(&["a"]),                                         // 4, 5
                vec![started("r2", "")],                                // 6
                vec![ev(TYPE_RUN_STARTED, "{")],                        // 7
                landed(&["b", "c"]),                                    // 8 to 11
                vec![ev(TYPE_RUN_STARTED, "{")],                        // 12
                vec![started("r3", "specs/<b>c</b>.md"), dag(&["d"])],  // 13, 14
                vec![started("r2", "")],                                // 15
                landed(&["e"]),                                         // 16, 17
            ]
            .concat(),
        );
        let row = |id: Option<&str>, set_out, start, count| RunRow {
            id: id.map(str::to_string),
            set_out,
            started: at(start),
            count,
        };
        let not_recorded = |landed| Count::PlanNotRecorded { landed };
        assert_eq!(
            runs_of(&events, &Archive::Read),
            [
                row(
                    Some("r3"),
                    SetOut::Spec {
                        spec: "specs/<b>c</b>.md".to_string()
                    },
                    13,
                    Count::Counted {
                        landed: 0,
                        planned: 1
                    },
                ),
                row(None, SetOut::Unreadable, 12, not_recorded(0)),
                row(None, SetOut::Unreadable, 7, not_recorded(2)),
                row(
                    Some("r2"),
                    SetOut::Criteria {
                        criteria: CRITERIA.map(String::from).to_vec()
                    },
                    6,
                    not_recorded(1),
                ),
                row(Some("r1"), SetOut::NotRecorded, 3, not_recorded(1)),
            ]
        );
        assert_eq!(runs_of(&[], &Archive::Read), []);
    }

    /// A RUN'S ROW IS FOLDED FROM THE RECORDS THAT RUN APPENDED (spec 215): given two clones' runs live
    /// at once, their units named alike and their records interleaved, then each row counts its own
    /// run's wherever they stand, one whose start does not decode included; a record of the project's
    /// own, or of a run not on the read, is of no row, that of a start naming no run included; and one
    /// that names neither is of the run it stands in.
    #[test]
    fn a_live_runs_row_is_folded_from_its_own_records_among_anothers() {
        let of_a = |event| stamped(event, ["a", "/work/a", "host", "engine"]);
        let of_b = |event| stamped(event, ["b", "/work/b", "host", "console"]);
        let of_none = |event| stamped(event, ["", "/work/a", "host", "engine"]);
        let of_a_run_not_read = |event| stamped(event, ["c", "/work/c", "host", "third"]);
        let [one, two] = CRITERIA;
        let events = placed(vec![
            of_a(started("a", "specs/a.md")),                  // 1
            of_a(proposed("u1", one, FIRST)),                  // 2
            of_b(ev(TYPE_RUN_STARTED, "{")),                   // 3
            of_a(proposed("u2", two, FIRST)),                  // 4
            of_b(dag(&["u1", "u2", "u3"])),                    // 5
            of_a(of(TYPE_UNIT_STARTED, "u1")),                 // 6
            of_b(of(TYPE_UNIT_STARTED, "u1")),                 // 7
            of_a(of(TYPE_UNIT_INTEGRATED, "u1")),              // 8
            of_none(of(TYPE_UNIT_INTEGRATED, "u2")),           // 9
            of_a_run_not_read(of(TYPE_UNIT_INTEGRATED, "u3")), // 10
            of(TYPE_UNIT_INTEGRATED, "u2"),                    // 11
            of_a(of(TYPE_UNIT_INTEGRATED, "u2")),              // 12
            ev(TYPE_RUN_STARTED, "{"),                         // 13
            of_none(of(TYPE_UNIT_INTEGRATED, "u4")),           // 14
        ]);
        let row = |id: Option<&str>, set_out, start, landed, planned| RunRow {
            id: id.map(str::to_string),
            set_out,
            started: at(start),
            count: Count::Counted { landed, planned },
        };
        let of_a_spec = SetOut::Spec {
            spec: "specs/a.md".to_string(),
        };
        let of_no_run = RunRow {
            count: Count::PlanNotRecorded { landed: 0 },
            ..row(None, SetOut::Unreadable, 13, 0, 0)
        };
        assert_eq!(
            runs_of(&events, &Archive::Read),
            [
                of_no_run,
                row(None, SetOut::Unreadable, 3, 1, 3),
                row(Some("a"), of_a_spec, 1, 2, 2)
            ]
        );
    }

    /// THE READ takes the list's types and no other, in one read of the whole stream.
    #[test]
    fn the_runs_are_read_by_the_types_the_list_folds_alone() {
        let mut events: Vec<Event> = RUN_LIST_TYPES.map(|t| ev(t, "{}")).to_vec();
        events.insert(3, ev("SpawnRequested", "{}"));
        events.push(ev("UnitStatus", "{}"));
        let log = HandBuiltLog::new(STREAM, events);
        let store = ReadCountingStore::new(&log);
        let read = read_runs(&store, STREAM).unwrap();
        assert_eq!(positions_of(&read), [1, 2, 3, 5, 6, 7]);
        assert_eq!(
            store.reads(),
            [CountedRead::Typed {
                stream: STREAM.to_string(),
                from: 0,
                only: true,
                types: RUN_LIST_TYPES.map(String::from).to_vec(),
                materialized: 6,
            }]
        );
    }
}
