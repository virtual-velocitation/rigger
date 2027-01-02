//! Periphery tests for spec 323, a run's brief. The dash's route is asked for the brief of a run found
//! by its id on a log of hand-built records, as the dash finds one on the project's, for where that run
//! stands: its name, its figures, the tokens its agents' results report (spec 324) and its state, each piece's state, the requests at work, what is next,
//! that it is no clone's current run, and what stands of the archive; and for what came of it: its closing
//! account and each piece's, what landed, each attempt a review rejected and why, and the decisions its
//! planner and its operator took.
//!
//! NOT OWNED HERE: the table of what is next for every place a unit can stand (`rigger-console`'s
//! `next.rs` tests), which record is an account and who checked one (`rigger-domain`'s `run::accounts`
//! tests), the brief of a run rigger drove (`console_next_periphery`), what the page draws of a brief
//! (`console_brief_page_periphery`), and that the built dash and a saved copy answer alike
//! (`console_saved_copy_periphery`).

use crate::common;

use common::fixtures::{
    a_harm, a_question, answering, claiming, closing_account, dated, decision, ended_unmerged, ev,
    ev_value, launched_again, obligation, of_run, of_unit, piece_account, raising, reported_result,
    requested_spawn, stamped, stopped_for_silence, unit_status, waiting_on, HandBuiltLog,
};
use common::served::{get_raw_reading_run_beside, split_response};
use rigger::blocker::{Blocker, Kind};
use rigger::conductor::{META_COMPENSATED, META_CONTRADICTION, REVIEW_ONLY_NO_ARTIFACT, STREAM};
use rigger::config::Stage;
use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::dash::{DashInputs, Questions};
use rigger::eventstore::Event;
use rigger::ledger::{
    TYPE_DAG_RECORDED, TYPE_SPEC_DEFECT, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED,
    TYPE_UNIT_INTEGRATED, TYPE_UNIT_STARTED,
};
use rigger::listening;
use rigger::messages::{self, Act, Saying};
use rigger::retention::EPISODIC_TYPES;
use rigger::run::accounts::META_ACCOUNTS;
use rigger::run::landing::{entry, Landed};
use rigger::run::list::Archive;
use rigger::run::opened::{find_run, OpenedRun};
use rigger::run::stamp::{made_by_rigger, Stamp, META_ORCHESTRATOR};
use rigger::run::workflow::RecordedStage;
use rigger::run::{
    carrying_workflow, RunHeld, RunReleased, RunStarted, META_DEFINITION, TYPE_RUN_RELEASED,
};
use rigger::spawn::{SpawnEvent, SpawnResult, META_SPAWN, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use rigger_domain::agent::TYPE_UNIT_PROPOSED;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The route the page asks for the brief of a run, the run named by `id`.
pub const BRIEF: &str = "/api/console/run/brief";

/// The run asked about, and its id as every view prints it.
pub const RUN: &str = "run-0123456789";
pub const SHORT: &str = "run-01234567";

/// The clone that run is of, and another.
pub const OURS: &str = "/work/a";
const THEIRS: &str = "/work/b";

/// The second every log here counts its records' times from.
pub const FROM: u64 = 1_767_310_200;

/// The bound on a unit's attempts the served dash is given.
const MAX_RETRIES: u32 = 3;

/// The text a run records of a workflow of `stages`, each its name and the stages it needs, the one
/// named `plan` making the plan and the one named `implement` fanning out.
pub fn recorded(stages: &[(&str, &[&str])]) -> String {
    let stage = |(name, needs): &(&str, &[&str])| RecordedStage {
        name: name.to_string(),
        stage: Stage {
            agent: "worker".to_string(),
            needs: needs.iter().map(|need| need.to_string()).collect(),
            strategy: match *name {
                "implement" => "fan-out".to_string(),
                _ => String::new(),
            },
            produces: match *name {
                "plan" => "dag".to_string(),
                _ => String::new(),
            },
            ..Stage::default()
        },
        test_author: String::new(),
    };
    json!(stages.iter().map(stage).collect::<Vec<_>>()).to_string()
}

/// A workflow as this project declares its own.
fn workflow() -> String {
    recorded(&[
        ("plan", &[]),
        ("critique", &["plan"]),
        ("implement", &["critique"]),
        ("checkin", &["implement"]),
    ])
}

/// The start of the run `run` of the clone `clone`, from the spec at `spec`, recording `workflow`.
pub fn start(run: &str, clone: &str, spec: &str, workflow: &str) -> Event {
    let started = RunStarted {
        run: run.to_string(),
        spec: spec.to_string(),
        workflow: workflow.to_string(),
        ..RunStarted::default()
    };
    of_run(started.to_event().unwrap(), run, clone)
}

/// The start of [`RUN`].
pub fn our_start() -> Event {
    start(RUN, OURS, "specs/9-views.md", &workflow())
}

/// The plan of the pieces `a`, `b` and `c`, the last of which needs the other two.
pub fn plan() -> Event {
    let plan = json!({
        "units": ["a", "b", "c", "checkin", "critique", "plan"],
        "planning": ["critique", "plan"],
        "needs": {
            "a": ["critique"], "b": ["critique"], "c": ["a", "b"],
            "checkin": ["a", "b", "c"], "critique": ["plan"],
        },
    });
    ev_value(TYPE_DAG_RECORDED, plan)
}

pub fn began(unit: &str) -> Event {
    of_unit(TYPE_UNIT_STARTED, unit)
}

pub fn landed(unit: &str) -> Event {
    of_unit(TYPE_UNIT_INTEGRATED, unit)
}

pub fn escalated(unit: &str) -> Event {
    of_unit(TYPE_UNIT_ESCALATED, unit)
}

pub fn answered(id: &str) -> Event {
    SpawnResult::ok(id, "done").to_event().unwrap()
}

/// The failure of the first attempt of `unit`, from before a failure named the bound it is held to.
fn failed(unit: &str) -> Event {
    let failed = json!({"id": unit, "attempts": 1, "attempt": 0, "cause": "reject"});
    ev_value(TYPE_UNIT_FAILED, failed)
}

pub fn held() -> Event {
    let held = RunHeld {
        by: "operator".to_string(),
        ..RunHeld::default()
    };
    held.to_event().unwrap()
}

/// The release of a hold that says it lasted `held_for_s`.
fn released(held_for_s: u64) -> Event {
    let released = RunReleased {
        held_for_s,
        ..RunReleased::default()
    };
    released.to_event().unwrap()
}

/// A record of a run that says nothing of where it stands.
fn noted() -> Event {
    decision(json!({"id": "d", "summary": "a working note"}))
}

/// A run's `records`, each beside the second past [`FROM`] it is dated at.
pub type Records = Vec<(u64, Event)>;

/// [`RUN`] started at 0 and planned by 30, then `rest`.
pub fn planned(rest: Records) -> Records {
    let made = vec![
        (0, our_start()),
        (10, plan()),
        (20, landed("plan")),
        (30, landed("critique")),
    ];
    [made, rest].concat()
}

/// The records of [`RUN`] through which each of its units lands.
pub fn done() -> Records {
    let units = ["a", "b", "c", "checkin"];
    let landings = units.into_iter().zip(40..);
    planned(landings.map(|(unit, at)| (at, landed(unit))).collect())
}

/// What the log holds of `records` once `rigger reset --runs` moved the run's mechanics to the archive.
pub fn swept(mut records: Records) -> Records {
    records.retain(|(_, event)| !EPISODIC_TYPES.contains(&event.type_.as_str()));
    records
}

/// `records` with a later run of the same clone started after them.
pub fn replaced(records: Records) -> Records {
    let later = start("run-later", OURS, "specs/10-more.md", "");
    [records, vec![(100, later)]].concat()
}

/// The current run of the clone a dash is started in, as the dash reads it: its start and its progress,
/// or why it cannot be read.
type Current = Result<(Event, Vec<Event>), String>;

/// What the dash answers the brief's route about [`RUN`], `read` being its read of that run and `current`
/// that of its own clone's current run: the status line and the body. Only for a run that is its clone's
/// latest may the second be read.
fn route_over(read: Result<Option<OpenedRun>, String>, current: Current) -> (String, String) {
    let is_latest = matches!(&read, Ok(Some(run)) if run.latest);
    let inputs = move |instance: Option<&str>| -> Result<DashInputs, String> {
        assert!(is_latest, "no earlier run is the clone's current one");
        assert_eq!(instance, None, "the dash's own project");
        let (start, progress) = current.clone()?;
        let ages = Default::default();
        Ok((vec![start], progress, ages, Questions::none(), None))
    };
    let read = move |id: &str| {
        assert_eq!(id, RUN);
        read.clone()
    };
    let raw = get_raw_reading_run_beside(&format!("{BRIEF}?id={RUN}"), read, inputs);
    let (headers, body) = split_response(&raw);
    let status = headers.lines().next().unwrap_or_default().to_string();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

/// The parts of a brief that say what came of its run.
const CAME: [&str; 5] = ["closing", "accounts", "landed", "rejected", "decisions"];

/// Where [`RUN`] stands by the brief the dash answers of it ([`whole_brief_of`]), what came of it left out.
fn brief_of(records: Records, gone: &str, archive: Archive) -> Value {
    let mut brief = whole_brief_of(records, gone, archive);
    for part in CAME {
        brief.as_object_mut().unwrap().remove(part);
    }
    brief
}

/// What came of [`RUN`] by the brief the dash answers of it ([`whole_brief_of`]).
fn came_of(records: Records, gone: &str, archive: Archive) -> Value {
    let brief = whole_brief_of(records, gone, archive);
    let part = |name: &str| (name.to_string(), brief.get(name).expect(name).clone());
    Value::Object(CAME.into_iter().map(part).collect())
}

/// The brief the dash answers of [`RUN`], the current run of the clone the dash is started in, with no
/// progress ([`brief_beside`]).
pub fn whole_brief_of(records: Records, gone: &str, archive: Archive) -> Value {
    brief_beside(records, gone, archive, (our_start(), Vec::new()))
}

/// The brief the dash answers of [`RUN`], found by its id on the log of `records`, the clone at `gone`
/// no longer there, `archive` being what stands of the archive and `current` the current run of the
/// clone the dash is started in, as its start and its progress.
fn brief_beside(
    records: Records,
    gone: &str,
    archive: Archive,
    current: (Event, Vec<Event>),
) -> Value {
    let dated = (records.into_iter()).map(|(second, event)| dated(event, FROM + second));
    let log = HandBuiltLog::new(STREAM, dated.collect());
    let place = find_run(&log, STREAM, RUN, |clone, _| clone == gone).unwrap();
    let place = place.expect("the run is on the log");
    let run = OpenedRun {
        events: place.read(&log, STREAM).unwrap(),
        archive,
        latest: place.latest,
    };
    let (status, body) = route_over(Ok(Some(run)), Ok(current));
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    serde_json::from_str(&body).unwrap()
}

/// What the dash answers of [`planned`] with nothing after it, but for what `but` says: its pieces at
/// work are to come, its newest record is its critique's landing.
fn told(but: Value) -> Value {
    let mut told = json!({
        "latest": true,
        "archive": {"state": "read"},
        "plan": "recorded",
        "no_clones_current": false,
        "run": SHORT,
        "name": "9-views",
        "at": FROM + 30,
        "elapsed_s": 30,
        "spawns": 0,
        "tokens": tokens(0, 0, 0),
        "tally": {"landed": 0, "planned": 3},
        "workflow_recorded": true,
        "planning": [],
        "pieces": [not_started("a"), not_started("b"), not_started("c")],
        "at_work": 0,
        "next": next(json!([ready("a"), ready("b"), waits("c", &["a", "b"]), close(0)]), Some(0)),
        "unread": 0,
    });
    for (key, value) in but.as_object().unwrap() {
        assert!(told.get(key).is_some(), "{key} is a part of the answer");
        told[key] = value.clone();
    }
    told
}

/// The token figure of a brief: `sum` from `reported` of its `results`.
fn tokens(sum: u64, reported: u64, results: u64) -> Value {
    json!({"sum": sum, "reported": reported, "results": results})
}

/// What is next of a run with no state: `entries`, the one at `at_hand` at hand.
fn next(entries: Value, at_hand: Option<usize>) -> Value {
    json!({"states": [], "entries": entries, "at_hand": at_hand, "standing": []})
}

/// What is next of a run with `states` and nothing else said.
fn only(states: Value) -> Value {
    json!({"states": states, "entries": [], "at_hand": null, "standing": []})
}

fn ready(unit: &str) -> Value {
    json!({"kind": "ready-to-build", "unit": unit})
}

fn waits(unit: &str, needs: &[&str]) -> Value {
    json!({"kind": "waits", "unit": unit, "needs": needs})
}

fn at_work(unit: &str, attempt: u32) -> Value {
    json!({"kind": "at-work", "role": "implementer", "unit": unit, "attempt": attempt})
}

/// The closing stage while it waits for three pieces, `landed` of them landed.
fn close(landed: usize) -> Value {
    let pieces = json!({"landed": landed, "planned": 3});
    json!({"kind": "once-every-piece-lands", "unit": "checkin", "pieces": pieces})
}

/// The closing stage while no piece is planned.
fn close_of_no_plan() -> Value {
    json!({"kind": "once-every-piece-lands", "unit": "checkin", "pieces": null})
}

fn piece(id: &str, state: &str, attempt: Option<u32>) -> Value {
    json!({"id": id, "state": state, "attempt": attempt})
}

fn not_started(id: &str) -> Value {
    piece(id, "not started", None)
}

/// A piece that landed at its first attempt.
fn integrated(id: &str) -> Value {
    piece(id, "integrated", Some(1))
}

/// `id` at `attempt`, standing as `kind` says.
fn standing(id: &str, kind: Kind, attempt: u32) -> Value {
    piece(id, &blocker(id, kind).line(), Some(attempt))
}

fn blocker(id: &str, kind: Kind) -> Blocker {
    let subject = id.to_string();
    Blocker { subject, kind }
}

fn building(attempt: u32) -> Kind {
    Kind::Building { attempt }
}

/// WHERE A RUN STANDS: given a run found by its id on the log, when its brief is asked for, then the
/// dash answers its name, the moment of its newest record, the time it took but for its holds, the
/// agents it asked for and the pieces it landed of those it planned, in the workflow it last recorded;
/// where each of its pieces stands, or while its plan is being made where the units that make it stand,
/// and no piece; how many agents are at work; and what is next, its state told whenever one holds. A
/// record that cannot be read is left out and counted, and one that only says where the work landed
/// moves no time.
#[test]
fn the_brief_says_where_a_run_stands() {
    let builder = "a/implementer#0";
    let again = "b/implementer#1";
    let found = Landed {
        run: RUN.to_string(),
        base: "main".to_string(),
        commit: "c0ffee".to_string(),
        pieces: Vec::new(),
    };
    let asked_of_a = |rest: Records| {
        let asked = vec![(40, began("a")), (50, requested_spawn(builder))];
        planned([asked, rest].concat())
    };
    // `a` at work beside what [`told`] says of the other pieces.
    let a_builds = vec![
        standing("a", building(1), 1),
        not_started("b"),
        not_started("c"),
    ];
    let beside_a = json!([
        at_work("a", 1),
        ready("b"),
        waits("c", &["a", "b"]),
        close(0)
    ]);
    let wait = ev_value(
        "DecisionMade",
        claiming("c-1", "asked-before-the-run", a_harm()),
    )
    .with_meta(META_SPAWN, builder);
    let changed = recorded(&[
        ("plan", &[]),
        ("critique", &["plan"]),
        ("implement", &["critique"]),
    ]);
    let pin = carrying_workflow(noted().with_meta(META_DEFINITION, "2"), &changed);
    let all_four = json!([
        not_started("a"),
        not_started("b"),
        not_started("c"),
        not_started("checkin")
    ]);
    let next_of_four = next(
        json!([
            ready("a"),
            ready("b"),
            waits("c", &["a", "b"]),
            waits("checkin", &["a", "b", "c"])
        ]),
        Some(0),
    );
    let unrecorded = |records: Records| {
        let bare = (0, start(RUN, OURS, "", ""));
        [vec![bare], records[1..].to_vec()].concat()
    };
    let mut unreadable_start = our_start();
    unreadable_start.data = b"{".to_vec();
    let one_piece = ev_value(TYPE_DAG_RECORDED, json!({"units": ["a"]}));

    // (the case, the run's records, what the dash answers but for what [`told`] says)
    let rows: Vec<(&str, Records, Value)> =
        vec![
        ("planned, nobody asked yet", planned(vec![]), json!({})),
        (
            "one piece landed and one rejected, its landing recorded days later",
            asked_of_a(vec![
                (100, held()),
                // The record of a release is later than the release, so it is the hold's own length.
                (160, released(50)),
                (170, answered(builder)),
                (180, landed("a")),
                (190, began("b")),
                (195, requested_spawn("b/implementer#0")),
                (200, answered("b/implementer#0")),
                (210, failed("b")),
                (230, requested_spawn(again)),
                (400_000, of_run(entry(&our_start(), &found), RUN, OURS)),
            ]),
            json!({
                "at": FROM + 230, "elapsed_s": 180, "spawns": 3,
                "tokens": tokens(0, 0, 2),
                "tally": {"landed": 1, "planned": 3}, "at_work": 1,
                "pieces": [
                    integrated("a"),
                    standing("b", Kind::RejectRecurrence {
                        n: 1, max: MAX_RETRIES, cause: "reject".to_string(),
                    }, 2),
                    not_started("c"),
                ],
                "next": next(json!([at_work("b", 2), waits("c", &["b"]), close(1)]), Some(0)),
            }),
        ),
        (
            "held, and recorded in since",
            asked_of_a(vec![(100, held()), (120, held()), (130, noted())]),
            json!({
                "at": FROM + 130, "elapsed_s": 100, "spawns": 1, "at_work": 1,
                "pieces": a_builds,
                "next": {
                    "states": [{"state": "held", "by": "operator"}],
                    "entries": beside_a, "at_hand": 0, "standing": [],
                },
            }),
        ),
        (
            "held twice, the second release no record can be read of",
            asked_of_a(vec![
                (60, held()),
                (70, released(10)),
                (80, held()),
                (100, ev(TYPE_RUN_RELEASED, "{")),
                (110, noted()),
            ]),
            json!({
                "at": FROM + 110, "elapsed_s": 80, "spawns": 1, "at_work": 1,
                "pieces": a_builds, "next": next(beside_a.clone(), Some(0)),
            }),
        ),
        (
            "of no spec, its workflow not recorded",
            unrecorded(planned(vec![])),
            json!({
                "name": "", "workflow_recorded": false,
                "tally": {"landed": 0, "planned": 4},
                "pieces": all_four, "next": next_of_four,
            }),
        ),
        (
            "gone on in another workflow, which has no closing stage",
            planned(vec![(40, pin)]),
            json!({
                "at": FROM + 40, "elapsed_s": 40, "tally": {"landed": 0, "planned": 4},
                "pieces": all_four, "next": next_of_four,
            }),
        ),
        (
            "its plan being made, the pieces recorded already",
            vec![(0, our_start()), (10, plan()), (20, landed("plan"))],
            json!({
                "at": FROM + 20, "elapsed_s": 20, "tally": null, "pieces": [],
                "planning": [not_started("critique")],
                "next": next(json!([ready("critique"), close_of_no_plan()]), Some(0)),
            }),
        ),
        (
            "its plan's critique escalated",
            vec![
                (0, our_start()),
                (10, plan()),
                (20, landed("plan")),
                (30, began("critique")),
                (40, escalated("critique")),
            ],
            json!({
                "at": FROM + 40, "elapsed_s": 40, "tally": null, "pieces": [],
                "planning": [standing("critique", Kind::Escalated, 1)],
                "next": next(json!([close_of_no_plan()]), None),
            }),
        ),
        (
            "started twice, a piece of the first stretch waiting on a question from before the run",
            vec![
                (0, our_start()),
                (10, plan()),
                (20, landed("plan")),
                (30, landed("critique")),
                (40, landed("b")),
                (50, began("a")),
                (60, wait),
                (70, escalated("a")),
                (100, our_start()),
                (110, requested_spawn("c/implementer#0")),
            ],
            json!({
                "at": FROM + 110, "elapsed_s": 110, "spawns": 1, "at_work": 1,
                "tally": {"landed": 1, "planned": 3},
                "pieces": [
                    piece("a", &waiting_on("asked-before-the-run"), Some(1)),
                    integrated("b"),
                    not_started("c"),
                ],
                "next": next(json!([at_work("c", 1), close(1)]), Some(0)),
            }),
        ),
        (
            "started twice, its first start unreadable",
            [
                vec![(0, unreadable_start)],
                planned(vec![])[1..].to_vec(),
                vec![(50, our_start())],
            ]
            .concat(),
            json!({"at": FROM + 50, "elapsed_s": 50}),
        ),
        (
            "some of its records unreadable",
            asked_of_a(vec![
                (60, ev(TYPE_UNIT_STARTED, "{")),
                (70, ev(TYPE_SPAWN_REQUESTED, "{")),
                (80, ev(TYPE_SPAWN_RESULT, "{")),
            ]),
            json!({
                "at": FROM + 80, "elapsed_s": 80, "spawns": 1, "at_work": 1, "unread": 3,
                "pieces": a_builds, "next": next(beside_a.clone(), Some(0)),
            }),
        ),
        (
            "stopped on a defect of its spec, an agent's request left open",
            asked_of_a(vec![(60, ev(TYPE_SPEC_DEFECT, r#"{"reason":"no stage covers it"}"#))]),
            json!({
                "at": FROM + 60, "elapsed_s": 60, "spawns": 1, "pieces": a_builds,
                "next": only(json!([{"state": "spec-defect"}])),
            }),
        ),
        (
            "over with its one piece escalated",
            vec![
                (0, our_start()),
                (10, one_piece),
                (20, began("a")),
                (30, escalated("a")),
            ],
            json!({
                "tally": {"landed": 0, "planned": 1},
                "pieces": [standing("a", Kind::Escalated, 1)],
                "next": {
                    "states": [], "entries": [], "at_hand": null,
                    "standing": [blocker("a", Kind::Escalated).full_line()],
                },
            }),
        ),
        (
            "over with a piece's work unmerged",
            planned(vec![(40, began("a")), (50, ended_unmerged("a", 0))]),
            json!({
                "at": FROM + 50, "elapsed_s": 50, "pieces": a_builds,
                "next": next(json!([ready("b"), waits("c", &["a", "b"]), close(0)]), Some(0)),
            }),
        ),
    ];
    for (case, records, but) in rows {
        assert_eq!(brief_of(records, "", Archive::Read), told(but), "{case}");
    }
}

/// A run in which some agents' results report their tokens, one in which each does, one in which none
/// does and one in which each reports none spent, each with the token figure of its brief: `sum`,
/// `reported` and `results`.
pub fn token_runs() -> [(&'static str, Records, Value); 4] {
    let asked = |at: u64, id: &str| (at, requested_spawn(id));
    let spent = |at: u64, id: &str, counts| (at, reported_result(id, counts));
    let some = planned(vec![
        asked(40, "a/implementer#0"),
        spent(41, "a/implementer#0", [1, 2, 3, 4]),
        asked(42, "b/implementer#0"),
        spent(43, "b/implementer#0", [100, 200, 300, 400]),
        asked(44, "c/implementer#0"),
        (45, answered("c/implementer#0")),
        asked(46, "a/adjudicator#0"),
        asked(47, "b/adjudicator#0"),
        spent(48, "b/adjudicator#0", [5000, 0, 0, 0]),
        spent(49, "b/adjudicator#0", [10, 20, 30, 40]),
    ]);
    let every = planned(vec![
        asked(40, "a/implementer#0"),
        spent(41, "a/implementer#0", [1, 2, 3, 4]),
        asked(42, "b/implementer#0"),
        spent(43, "b/implementer#0", [100, 200, 300, 400]),
    ]);
    let none = planned(vec![
        asked(40, "a/implementer#0"),
        (41, answered("a/implementer#0")),
        (42, answered("a/implementer#0")),
        asked(43, "b/implementer#0"),
    ]);
    let nothing_spent = planned(vec![
        asked(40, "a/implementer#0"),
        spent(41, "a/implementer#0", [0; 4]),
    ]);
    [
        ("some report", some, tokens(1110, 3, 4)),
        ("every one reports", every, tokens(1010, 2, 2)),
        ("none reports", none, tokens(0, 0, 1)),
        ("none spent is a figure", nothing_spent, tokens(0, 1, 1)),
    ]
}

/// WHAT A RUN'S AGENTS SPENT IN TOKENS (spec 324): given a run whose agents' results report their usage,
/// some of them, each of them, none, or one of nothing spent, when its brief is asked for, then the dash answers the sum of what
/// the latest result of each agent reports, how many of those report it and how many there are.
#[test]
fn the_brief_says_what_the_runs_agents_spent_in_tokens() {
    for (case, records, figure) in token_runs() {
        let brief = brief_of(records, "", Archive::Read);
        assert_eq!(brief["tokens"], figure, "{case}");
    }
}

/// AN AGENT LAUNCHED AGAIN IS AT WORK IN THE CLONE'S CURRENT RUN ALONE (spec 324): given a run whose
/// agent was stopped for silence, when a later driver launched that agent again, then the brief of the
/// run counts it at work and holds it in what comes next while that launch is open, where the run is the
/// current one of the clone the dash is started in; before the launch, once it closes and once the run
/// stops on a defect of its spec it does neither. A run that is another clone's latest, or an earlier one
/// of this clone, is given no launch of the run that is current here, though that one launched an agent of
/// the same id.
#[test]
fn the_brief_holds_an_agent_launched_again_in_the_clones_current_run_alone() {
    let agent = "a/implementer#0";
    let silent = |rest: Records| {
        let began = vec![(40, began("a"))];
        planned([began, stopped_for_silence(agent), rest].concat())
    };
    let launches = launched_again(agent).map(|(second, event)| dated(event, FROM + second));
    let another = || start("run-other", THEIRS, "specs/10-more.md", "");
    let later = || start("run-later", OURS, "specs/10-more.md", "");
    let defect = ev(TYPE_SPEC_DEFECT, r#"{"reason":"no stage covers it"}"#);
    let others = || json!([ready("b"), waits("c", &["a", "b"]), close(0)]);
    let nobody = || (0, next(others(), Some(0)));
    let works = || {
        let mut entries = vec![at_work("a", 1)];
        entries.extend(others().as_array().unwrap().iter().cloned());
        (1, next(json!(entries), Some(0)))
    };
    let stopped = (0, only(json!([{"state": "spec-defect"}])));
    // (the case, the log, the current run of the dash's clone, how many of the launch records it holds,
    // how many agents are at work and what is next)
    let rows = [
        (
            "before it is launched again",
            silent(vec![]),
            our_start(),
            2,
            nobody(),
        ),
        ("while it works", silent(vec![]), our_start(), 3, works()),
        (
            "once that launch closed",
            silent(vec![]),
            our_start(),
            4,
            nobody(),
        ),
        (
            "stopped on a defect of its spec since",
            silent(vec![(92, defect)]),
            our_start(),
            3,
            stopped,
        ),
        (
            "another clone's latest",
            silent(vec![]),
            another(),
            3,
            nobody(),
        ),
        (
            "an earlier run",
            replaced(silent(vec![])),
            later(),
            3,
            (0, only(json!([]))),
        ),
    ];
    for (case, records, current, held, (at_work, next)) in rows {
        let current = (current, launches[..held].to_vec());
        let brief = brief_beside(records, "", Archive::Read, current);
        assert_eq!(
            (&brief["at_work"], &brief["next"]),
            (&json!(at_work), &next),
            "{case}"
        );
    }
}

/// WHOSE CURRENT RUN IT IS: given a run that is not done, when a later run of its clone took its place
/// or its clone is gone, then its brief says it is no clone's current run, with no entry, nowhere its
/// units stand and no agent at work, though a request is left open, beside the state it holds; where it
/// is its clone's latest it says nothing of that, and a done run says done and no more. What stands of
/// the archive is said of each as it is.
#[test]
fn the_brief_says_of_an_unfinished_run_that_it_is_no_clones_current_one() {
    let open = || {
        planned(vec![
            (40, began("a")),
            (50, requested_spawn("a/implementer#0")),
        ])
    };
    let and = |records: Records, more: Event| [records, vec![(60, more)]].concat();
    let later = |clone: &str| start("run-later", clone, "specs/10-more.md", "");
    let of_open = |rest: Value| {
        let mut but = json!({
            "at": FROM + 50, "elapsed_s": 50, "spawns": 1,
            "pieces": [standing("a", building(1), 1), not_started("b"), not_started("c")],
        });
        for (key, value) in rest.as_object().unwrap() {
            but[key] = value.clone();
        }
        but
    };
    let goes_on = json!({
        "at_work": 1,
        "next": next(
            json!([at_work("a", 1), ready("b"), waits("c", &["a", "b"]), close(0)]), Some(0),
        ),
    });
    let nobodys =
        |states: Value| json!({"latest": false, "no_clones_current": true, "next": only(states)});
    let of_done = |latest: bool| {
        json!({
            "at": FROM + 43, "elapsed_s": 43, "latest": latest,
            "tally": {"landed": 3, "planned": 3},
            "pieces": [integrated("a"), integrated("b"), integrated("c")],
            "next": only(json!([{"state": "done"}])),
        })
    };
    let mut held_and_replaced = of_open(nobodys(json!([{"state": "held", "by": "operator"}])));
    held_and_replaced["at"] = json!(FROM + 60);
    held_and_replaced["elapsed_s"] = json!(60);
    // (the case, the log, the clone that is gone, what the dash answers but for what [`told`] says)
    let rows: Vec<(&str, Records, &str, Value)> = vec![
        ("its clone's latest", open(), "", of_open(goes_on.clone())),
        (
            "its clone's latest beside another clone's later run",
            and(open(), later(THEIRS)),
            "",
            of_open(goes_on),
        ),
        (
            "a later run in its clone",
            and(open(), later(OURS)),
            "",
            of_open(nobodys(json!([]))),
        ),
        ("its clone gone", open(), OURS, of_open(nobodys(json!([])))),
        (
            "held, and a later run in its clone",
            [and(open(), held()), vec![(70, later(OURS))]].concat(),
            "",
            held_and_replaced,
        ),
        (
            "nothing to come but where its units stand, its clone gone",
            vec![
                (0, our_start()),
                (10, ev_value(TYPE_DAG_RECORDED, json!({"units": ["a"]}))),
                (20, began("a")),
                (30, escalated("a")),
            ],
            OURS,
            json!({
                "latest": false, "no_clones_current": true, "next": only(json!([])),
                "tally": {"landed": 0, "planned": 1},
                "pieces": [standing("a", Kind::Escalated, 1)],
            }),
        ),
        ("done", done(), "", of_done(true)),
        (
            "done, and a later run in its clone",
            and(done(), later(OURS)),
            "",
            of_done(false),
        ),
    ];
    let unreadable = || Archive::Unreadable {
        reason: "no such file".to_string(),
    };
    for (case, records, gone, but) in rows {
        for (archive, said) in [
            (Archive::Read, json!({"state": "read"})),
            (Archive::Absent, json!({"state": "absent"})),
            (
                unreadable(),
                json!({"state": "unreadable", "reason": "no such file"}),
            ),
        ] {
            let mut answer = told(but.clone());
            answer["archive"] = said;
            assert_eq!(brief_of(records.clone(), gone, archive), answer, "{case}");
        }
    }
}

/// WITH NO PLAN TO READ A RUN IS NOT CALLED DONE: given a run whose every started unit landed, when its
/// plan does not decode, went with the records `rigger reset --runs` moved to an archive that is not
/// there or cannot be read, or was never recorded, then its brief says what stands of the plan, as its
/// account does, and neither that it is done nor how many pieces landed of how many, and an earlier run
/// is still no clone's current one. The same records with the archive read say how it was left. Where a
/// run recorded its proposals alone they are its plan, and it is done once they all landed.
#[test]
fn the_brief_calls_no_run_done_whose_plan_cannot_be_read() {
    let left = || planned(vec![(40, landed("a")), (50, held())]);
    let mut garbled = planned(vec![(40, landed("a"))]);
    garbled[1].1.data = b"{".to_vec();
    let no_plan = |units: &[&str], landings: &[&str]| {
        let proposed = |unit: &&str| (10, of_unit(TYPE_UNIT_PROPOSED, unit));
        let landed = |unit: &&str| (40, landed(unit));
        let proposals = units.iter().map(proposed);
        let start = vec![(0, our_start())];
        [
            start,
            proposals.chain(landings.iter().map(landed)).collect(),
        ]
        .concat()
    };
    let unreadable = || Archive::Unreadable {
        reason: "no such file".to_string(),
    };
    // What is told of a run of which `a` landed and nothing more is known.
    let of_a = |but: Value| {
        let mut told = told(json!({
            "at": FROM + 40, "elapsed_s": 40, "tally": null,
            "pieces": [integrated("a")], "next": only(json!([])),
        }));
        for (key, value) in but.as_object().unwrap() {
            told[key] = value.clone();
        }
        told
    };
    // (the case, the log, what stands of the archive, what the dash answers)
    let rows = [
        (
            "its plan does not decode",
            garbled,
            Archive::Read,
            of_a(json!({"plan": "unreadable", "unread": 1})),
        ),
        (
            "an earlier run, all its records read",
            replaced(left()),
            Archive::Read,
            of_a(json!({
                "latest": false, "no_clones_current": true,
                "at": FROM + 50, "elapsed_s": 50, "tally": {"landed": 1, "planned": 3},
                "pieces": [integrated("a"), not_started("b"), not_started("c")],
                "next": only(json!([{"state": "held", "by": "operator"}])),
            })),
        ),
        (
            "an earlier run, its plan in an archive that cannot be read",
            replaced(swept(left())),
            unreadable(),
            of_a(json!({
                "latest": false, "no_clones_current": true, "plan": "unreadable",
                "archive": {"state": "unreadable", "reason": "no such file"},
            })),
        ),
        (
            "an earlier run, its plan in an archive that is gone",
            replaced(swept(left())),
            Archive::Absent,
            of_a(json!({
                "latest": false, "no_clones_current": true, "plan": "not-recorded",
                "archive": {"state": "absent"},
            })),
        ),
        (
            "no plan and no proposal recorded",
            no_plan(&[], &["a"]),
            Archive::Read,
            of_a(json!({"plan": "not-recorded"})),
        ),
        (
            "proposals alone, one of them landed",
            no_plan(&["a", "b"], &["a"]),
            Archive::Read,
            of_a(json!({
                "tally": {"landed": 1, "planned": 2},
                "pieces": [integrated("a"), not_started("b")],
                "next": next(json!([ready("b")]), Some(0)),
            })),
        ),
        (
            "proposals alone, all of them landed",
            no_plan(&["a", "b"], &["a", "b"]),
            Archive::Read,
            of_a(json!({
                "tally": {"landed": 2, "planned": 2},
                "pieces": [integrated("a"), integrated("b")],
                "next": only(json!([{"state": "done"}])),
            })),
        ),
    ];
    for (case, records, archive, answer) in rows {
        assert_eq!(brief_of(records, "", archive), answer, "{case}");
    }
}

/// The start of `unit`, for the criterion `serves`.
pub fn began_for(unit: &str, serves: &str) -> Event {
    let began = json!({"id": unit, "unit": unit, "spec_criterion": serves});
    ev_value(TYPE_UNIT_STARTED, began)
}

/// The landing of `unit` at `commit`.
pub fn landed_at(unit: &str, commit: &str) -> Event {
    ev_value(TYPE_UNIT_INTEGRATED, json!({"id": unit, "commit": commit}))
}

/// The failure of `unit`'s attempt numbered `attempt`, from 0, for `cause`, `rest` being what else its
/// record says.
pub fn sent_back(unit: &str, attempt: u32, cause: &str, rest: Value) -> Event {
    let mut failed = json!({
        "id": unit, "attempt": attempt, "attempts": attempt + 1, "max_retries": 3, "cause": cause,
        "gate_evidence": [], "refusal": "", "review_reason": "", "required": [], "kept": [],
    });
    for (key, value) in rest.as_object().unwrap() {
        failed[key] = value.clone();
    }
    ev_value(TYPE_UNIT_FAILED, failed)
}

/// The failure that takes back `unit`'s landing, as the conductor records one a later review proved wrong
/// for `contradiction`.
fn taken_back(unit: &str, contradiction: &str) -> Event {
    sent_back(unit, 0, "reject", json!({}))
        .with_meta(META_COMPENSATED, "c-0")
        .with_meta(META_CONTRADICTION, contradiction)
}

/// The items a reject requires changed, one for each of `findings`.
fn required(findings: &[&str]) -> Value {
    let item = |finding: &&str| json!({"finding": finding, "path": "src/a.rs", "correctness": true, "pattern": ""});
    json!(findings.iter().map(item).collect::<Vec<_>>())
}

/// What a decider that rejects answers: `said`, and under it its verdict line, which requires `findings`.
pub fn verdict(said: &str, findings: &[&str]) -> String {
    let line = json!({"verdict": "reject", "required": required(findings)});
    format!("{said}\n{line}")
}

/// `event` as the session `spawn` recorded it.
fn by(event: Event, spawn: &str) -> Event {
    event.with_meta(META_SPAWN, spawn)
}

/// The account of the piece `unit` its writer recorded at its first attempt.
pub fn account(unit: &str, not_done: &str) -> Event {
    accounting(unit, &format!("{unit} is drawn."), not_done)
}

/// [`account`] in the words `summary`.
fn accounting(unit: &str, summary: &str, not_done: &str) -> Event {
    let told = piece_account(unit, summary, not_done);
    by(decision(told), &format!("{unit}/implementer#0"))
}

/// The closing account of [`RUN`] its check-in recorded.
pub fn closing() -> Event {
    let told = closing_account(RUN, "Every view is drawn.");
    by(decision(told), "checkin/implementer#0")
}

/// A part of what came of a run: `entries`, every record of it read.
fn all(entries: Value) -> Value {
    json!({"entries": entries, "unread": 0})
}

/// [`account`] as the brief tells it.
fn told_account(unit: &str, not_done: &str) -> Value {
    json!({"unit": unit, "summary": format!("{unit} is drawn."), "not_done": not_done})
}

/// [`closing`] as the brief tells it, `checked` being who checked it.
fn told_closing(checked: Value) -> Value {
    let account = json!({
        "run": RUN, "summary": "Every view is drawn.", "planned": "What was asked.",
        "delivered": "All of it.", "changed": "Nothing.",
    });
    json!({"state": "written", "account": account, "checked": checked})
}

/// A piece of no account and no criterion on record that landed `at` seconds past [`FROM`], at no commit on
/// record.
fn bare_landing(unit: &str, at: u64, rejects: u32) -> Value {
    json!({
        "unit": unit, "account": "", "asked": "", "commit": "", "at": FROM + at,
        "rejects": rejects, "left_undone": false,
    })
}

/// `landing` but for what `but` says of it.
fn landing_with(mut landing: Value, but: Value) -> Value {
    for (key, value) in but.as_object().unwrap() {
        assert!(landing.get(key).is_some(), "{key} is a part of a landing");
        landing[key] = value.clone();
    }
    landing
}

/// [`bare_landing`] of a piece with [`account`], which says that something was not done or does not.
fn accounted_landing(unit: &str, at: u64, rejects: u32, left_undone: bool) -> Value {
    let account = format!("{unit} is drawn.");
    let but = json!({"account": account, "left_undone": left_undone});
    landing_with(bare_landing(unit, at, rejects), but)
}

/// A reject of `unit` as the brief tells it, `more` being how many findings it holds beside `why`.
fn rejected(unit: &str, attempt: u32, why: &str, more: usize) -> Value {
    json!({"unit": unit, "attempt": attempt, "why": why, "more": more})
}

/// The decision `id` as the brief tells it, whose words are `id` too, made by the planner or the operator.
fn decided(id: &str, by: &str, replaced_by: Option<&str>) -> Value {
    json!({"id": id, "by": by, "words": id, "replaced_by": replaced_by})
}

/// The record of the decision `id` that replaces `old`, none where that is empty.
pub fn deciding(id: &str, old: &str) -> Event {
    decision(json!({"id": id, "summary": id, "supersedes": old}))
}

/// The words of the first decision of [`worked`], of two paragraphs.
pub const LIST_WORDS: &str = "The list is drawn first.\n\nA reader looks there first.";

/// The records of [`RUN`] whose plan was rejected once, with a piece that landed at once, one rejected twice
/// and one rejected and then failed on a check, both landed since, two decisions, the planner's and the
/// operator's in place of it, an account of each piece and a closing one.
pub fn worked() -> Records {
    vec![
        (0, our_start()),
        (10, plan()),
        (20, landed("plan")),
        (
            22,
            sent_back(
                "critique",
                0,
                "reject",
                json!({"review_reason": verdict("", &["no piece draws the list"])}),
            ),
        ),
        (30, landed("critique")),
        (40, began_for("a", "the alpha view is drawn")),
        (
            41,
            by(
                decision(json!({"id": "d-list", "summary": LIST_WORDS})),
                "plan/implementer#0",
            ),
        ),
        (42, account("a", "")),
        (43, began_for("b", "the beta view is drawn")),
        (
            44,
            sent_back(
                "b",
                0,
                "reject",
                json!({
                    "review_reason": verdict("two things are wrong", &[]),
                    "required": required(&["the list is empty", "the count is off"]),
                }),
            ),
        ),
        (50, landed_at("a", "c-a")),
        (51, began_for("c", "the gamma view is drawn")),
        (
            52,
            sent_back(
                "c",
                0,
                "reject",
                json!({
                    "review_reason": verdict("", &["the view is blank"]),
                    "required": required(&["the view is blank"]),
                }),
            ),
        ),
        (
            53,
            sent_back(
                "b",
                1,
                "reject",
                json!({"review_reason": verdict("the count is still off", &[])}),
            ),
        ),
        (
            54,
            sent_back(
                "c",
                1,
                "gate:fmt",
                json!({
                    "gate_evidence": ["fmt: one file is not formatted"],
                    "review_reason": "the view is blank",
                    "required": required(&["the view is blank"]),
                }),
            ),
        ),
        (
            55,
            decision(json!({
                "id": "d-table", "summary": "A table, not a list.", "by": "operator",
                "supersedes": "d-list",
            })),
        ),
        (56, account("c", "the legend")),
        (57, account("b", "")),
        (60, landed_at("c", "c-c")),
        (61, landed_at("b", "c-b")),
        (70, began("checkin")),
        (71, closing()),
        (72, unit_status("checkin", "reviewed")),
        (73, landed_at("checkin", "c-checkin")),
    ]
}

/// WHAT CAME OF A RUN: given a run whose plan was rejected once, with a piece that landed at once, one
/// rejected twice and one rejected and then failed on a check, both landed since, when its brief is asked
/// for, then the dash answers its closing account and who checked it; each piece's account, with what it
/// left undone; each piece that landed, in the order they did, with the first sentence of its account, its
/// commit, when, how many rejects came before and whether something was not done; each attempt a review
/// rejected in its order, the plan's among them, with one sentence of why and how many findings more, the
/// one the check failed not among them; and each decision of its planner and its operator, with which of
/// the two made it, its words whole and what replaced it. A run that is no clone's current one, or whose
/// archive cannot be read, had the same come of it.
#[test]
fn the_brief_says_what_came_of_a_run() {
    let landing = |unit: &str, at: u64, rejects: u32, left_undone: bool| {
        let commit = json!({"commit": format!("c-{unit}")});
        landing_with(accounted_landing(unit, at, rejects, left_undone), commit)
    };
    let came = json!({
        "closing": told_closing(json!({"by": "adjudicator"})),
        "accounts": all(json!([
            told_account("a", ""), told_account("c", "the legend"), told_account("b", ""),
        ])),
        "landed": all(json!([
            landing("a", 50, 0, false), landing("c", 60, 1, true), landing("b", 61, 2, false),
        ])),
        "rejected": all(json!([
            rejected("critique", 1, "no piece draws the list", 0),
            rejected("b", 1, "the list is empty", 1),
            rejected("c", 1, "the view is blank", 0),
            rejected("b", 2, "the count is still off", 0),
        ])),
        "decisions": all(json!([
            {"id": "d-list", "by": "planner", "words": LIST_WORDS, "replaced_by": "d-table"},
            {"id": "d-table", "by": "operator", "words": "A table, not a list.", "replaced_by": null},
        ])),
    });
    let unreadable = Archive::Unreadable {
        reason: "no such file".to_string(),
    };
    for (gone, archive) in [("", Archive::Read), (OURS, unreadable)] {
        assert_eq!(came_of(worked(), gone, archive), came, "{gone:?} gone");
    }
}

/// EACH PART OF WHAT CAME OF A RUN, of none, of some and of what cannot be read: given a run of which
/// nothing came yet, when its brief is asked for, then each part is there with no entry; where a record of
/// a part does not decode that part counts it, and holds the rest; and a run from before accounts says its
/// accounts were not recorded. An account says whether it was checked and by whom. A landing taken back is
/// none, and one of an earlier run's work names that work's commit. A decision says whether the planner or
/// the operator made it, and names the first later one that replaced it; what is no decision of the run's,
/// a question or a message say, is none.
#[test]
fn the_brief_tells_a_part_with_nothing_in_it_from_one_that_cannot_be_read() {
    let of_planned = |but: Value| {
        let mut came = json!({
            "closing": {"state": "not-yet"}, "accounts": all(json!([])), "landed": all(json!([])),
            "rejected": all(json!([])), "decisions": all(json!([])),
        });
        for (key, value) in but.as_object().unwrap() {
            assert!(came.get(key).is_some(), "{key} is a part of what came");
            came[key] = value.clone();
        }
        came
    };
    let one_unread = |entries: Value| json!({"entries": entries, "unread": 1});
    let mut from_before = our_start();
    from_before.meta.remove(META_ACCOUNTS);
    let no_check_in = recorded(&[
        ("plan", &[]),
        ("critique", &["plan"]),
        ("implement", &["critique"]),
    ]);
    let one_piece = json!({"units": ["a", "critique", "plan"], "planning": ["critique", "plan"]});
    let earlier = json!({
        "id": "a", "commit": REVIEW_ONLY_NO_ARTIFACT,
        "landed_from": {"unit": "u-old", "run": "run-old", "spec": "s", "commit": "c-old"},
    });
    let owing_in_place_of = |old: &str| {
        let mut owed = obligation("owed", "one day");
        owed["supersedes"] = json!(old);
        owed
    };
    let said = Saying {
        text: "the list moves".to_string(),
        about: BTreeSet::new(),
        act: Act::Tells,
    };
    let ours = Stamp::of_clone(OURS, "host", None);
    let none = BTreeMap::new();
    let (_, message) = messages::sent("1", &said, &ours, None, None, &BTreeMap::new(), &none);
    let found = Landed {
        run: RUN.to_string(),
        base: "main".to_string(),
        commit: "c0ffee".to_string(),
        pieces: Vec::new(),
    };

    // (the case, the run's records, what came of it but for what `of_planned` says)
    let rows: Vec<(&str, Records, Value)> = vec![
        ("nothing came yet", planned(vec![]), json!({})),
        (
            "one record of each part, none of which decodes",
            planned(vec![
                (40, ev(TYPE_UNIT_INTEGRATED, "{")),
                (41, ev(TYPE_UNIT_FAILED, "{")),
                (42, ev(TYPE_DECISION_MADE, "{")),
            ]),
            json!({
                "accounts": one_unread(json!([])), "landed": one_unread(json!([])),
                "rejected": one_unread(json!([])), "decisions": one_unread(json!([])),
            }),
        ),
        (
            "records that do not decode beside some that do",
            planned(vec![
                (
                    40,
                    sent_back("a", 0, "reject", json!({"review_reason": verdict("", &[])})),
                ),
                (41, ev(TYPE_UNIT_FAILED, "{")),
                (42, account("a", "")),
                (43, ev(TYPE_DECISION_MADE, "{")),
                (44, deciding("d", "")),
                (45, ev(TYPE_UNIT_INTEGRATED, "{")),
                (46, landed("a")),
            ]),
            json!({
                "accounts": one_unread(json!([told_account("a", "")])),
                "landed": one_unread(json!([accounted_landing("a", 46, 1, false)])),
                "rejected": one_unread(json!([rejected("a", 1, "", 0)])),
                "decisions": one_unread(json!([decided("d", "operator", None)])),
            }),
        ),
        (
            "from before accounts",
            [vec![(0, from_before)], planned(vec![])[1..].to_vec()].concat(),
            json!({"closing": {"state": "not-recorded"}, "accounts": null}),
        ),
        (
            "done, and no account written",
            done(),
            json!({
                "closing": {"state": "not-written"},
                "landed": all(json!([
                    bare_landing("a", 40, 0), bare_landing("b", 41, 0), bare_landing("c", 42, 0),
                ])),
            }),
        ),
        (
            "done, its workflow not on record, so its closing stage is a piece",
            [
                vec![(0, start(RUN, OURS, "specs/9-views.md", ""))],
                done()[1..].to_vec(),
            ]
            .concat(),
            json!({
                "closing": {"state": "not-written"},
                "landed": all(json!([
                    bare_landing("a", 40, 0), bare_landing("b", 41, 0), bare_landing("c", 42, 0),
                    bare_landing("checkin", 43, 0),
                ])),
            }),
        ),
        (
            "its closing account refused",
            planned(vec![
                (40, closing()),
                (41, requested_spawn("checkin/adjudicator#0")),
                (42, answered("checkin/adjudicator#0")),
                (43, sent_back("checkin", 0, "reject", json!({}))),
            ]),
            json!({
                "closing": told_closing(json!({"refused-by": "adjudicator"})),
                "rejected": all(json!([rejected("checkin", 1, "", 0)])),
            }),
        ),
        (
            "its closing account not checked yet",
            planned(vec![(40, closing())]),
            json!({"closing": told_closing(json!("nobody"))}),
        ),
        (
            "of one piece and no closing stage",
            vec![
                (0, start(RUN, OURS, "specs/9-views.md", &no_check_in)),
                (10, ev_value(TYPE_DAG_RECORDED, one_piece)),
                (20, landed("plan")),
                (30, landed("critique")),
                (40, began("a")),
                (41, account("a", "the legend")),
                (42, unit_status("a", "reviewed")),
                (43, landed("a")),
            ],
            json!({
                "closing": {
                    "state": "one-piece", "account": told_account("a", "the legend"),
                    "checked": {"by": "adjudicator"},
                },
                "accounts": all(json!([told_account("a", "the legend")])),
                "landed": all(json!([accounted_landing("a", 43, 0, true)])),
            }),
        ),
        (
            "a landing taken back, and one taken back and made again",
            planned(vec![
                (40, landed("a")),
                (41, landed("b")),
                (42, landed("c")),
                (43, taken_back("a", "the list lies")),
                (44, taken_back("b", "the count lies")),
                (45, landed("b")),
            ]),
            json!({
                "landed": all(json!([bare_landing("c", 42, 0), bare_landing("b", 45, 1)])),
                "rejected": all(json!([
                    rejected("a", 1, "the list lies", 0), rejected("b", 1, "the count lies", 0),
                ])),
            }),
        ),
        (
            "a piece an earlier run landed, and one that left nothing to commit",
            planned(vec![
                (40, ev_value(TYPE_UNIT_INTEGRATED, earlier)),
                (41, landed_at("b", REVIEW_ONLY_NO_ARTIFACT)),
            ]),
            json!({
                "landed": all(json!([
                    landing_with(bare_landing("a", 40, 0), json!({"commit": "c-old"})),
                    bare_landing("b", 41, 0),
                ])),
            }),
        ),
        (
            "started twice",
            planned(vec![
                (40, landed("a")),
                (50, our_start()),
                (60, landed("b")),
            ]),
            json!({
                "landed": all(json!([bare_landing("a", 40, 0), bare_landing("b", 60, 0)])),
            }),
        ),
        (
            "decisions, each replaced, replacing or neither",
            planned(vec![
                // It names one recorded after it, which it cannot have replaced.
                (40, by(deciding("early", "first"), "plan/implementer#0")),
                (
                    41,
                    deciding("first", "").with_meta(META_ORCHESTRATOR, "docs"),
                ),
                (42, deciding("second", "first")),
                (43, deciding("third", "second")),
                (44, deciding("fourth", "first")),
                (45, deciding("third", "third")),
                (46, decision(owing_in_place_of("fourth"))),
            ]),
            json!({
                "decisions": all(json!([
                    decided("early", "planner", None),
                    decided("first", "operator", Some("second")),
                    decided("second", "operator", Some("third")),
                    decided("third", "operator", Some("third")),
                    // What replaced it is owed work, which is no decision of this list.
                    decided("fourth", "operator", Some("owed")),
                    decided("third", "operator", None),
                ])),
            }),
        ),
        (
            "every other record a decision is made as",
            planned(vec![
                (40, decision(raising("q", "which?", &a_question()))),
                (41, decision(answering("answer", "q", "go on"))),
                (42, decision(claiming("claim", "q", a_harm()))),
                (43, decision(obligation("owed", "one day"))),
                (44, stamped(message, [RUN, OURS, "host", "docs"])),
                (
                    45,
                    of_run(
                        listening::choice("1", &"tag:docs".parse().unwrap(), true),
                        RUN,
                        OURS,
                    ),
                ),
                (46, of_run(entry(&our_start(), &found), RUN, OURS)),
            ]),
            json!({}),
        ),
    ];
    for (case, records, but) in rows {
        assert_eq!(
            came_of(records, "", Archive::Read),
            of_planned(but),
            "{case}"
        );
    }
}

/// WHAT IS MISSING OF A RUN IS NOT TOLD AS FACT OF ITS CLOSING ACCOUNT: given an earlier run, asked about
/// once with its whole log and once with its plan, its holds and its requests gone to an archive that
/// cannot be read, when its brief is asked for, then the second tells a closing account the log holds, and
/// who checked it, as the first does; and where the log holds none, that it cannot be told, never that none
/// was written or that the account of the one piece known serves as the run's. The pieces that landed are
/// the same in both, no stage among them.
#[test]
fn the_brief_says_of_a_closing_account_what_the_records_left_can_tell() {
    let ruled = |outcome: Event| {
        planned(vec![
            (40, closing()),
            (41, requested_spawn("checkin/adjudicator#0")),
            (42, answered("checkin/adjudicator#0")),
            (43, outcome),
        ])
    };
    let of_one_stage = |units: &[&str]| {
        let workflow = recorded(&[("implement", &[])]);
        vec![
            (0, start(RUN, OURS, "specs/9-views.md", &workflow)),
            (10, ev_value(TYPE_DAG_RECORDED, json!({"units": units}))),
            (20, began("a")),
            (30, account("a", "")),
            (40, unit_status("a", "reviewed")),
            (50, landed("a")),
        ]
    };
    let not_told = || json!({"state": "cannot-tell"});
    let none: Value = json!([]);
    let a_at = |at: u64| json!([bare_landing("a", at, 0)]);
    let accounted_a = || json!([accounted_landing("a", 50, 0, false)]);
    // (the case, the run's records, its closing account by all of them and by those left, what landed)
    let rows: Vec<(&str, Records, Value, Value, Value)> = vec![
        (
            "held with one of its pieces landed",
            planned(vec![(40, landed("a")), (50, held())]),
            json!({"state": "not-yet"}),
            not_told(),
            a_at(40),
        ),
        (
            "done, and no account written",
            planned(vec![
                (40, landed("a")),
                (41, landed("b")),
                (42, landed("c")),
                (43, landed("checkin")),
            ]),
            json!({"state": "not-written"}),
            not_told(),
            json!([
                bare_landing("a", 40, 0),
                bare_landing("b", 41, 0),
                bare_landing("c", 42, 0)
            ]),
        ),
        (
            "with a piece not landed",
            planned(vec![(40, began("a"))]),
            json!({"state": "not-yet"}),
            json!({"state": "not-yet"}),
            none.clone(),
        ),
        (
            "of one piece and no closing stage",
            of_one_stage(&["a"]),
            json!({
                "state": "one-piece", "account": told_account("a", ""),
                "checked": {"by": "adjudicator"},
            }),
            not_told(),
            accounted_a(),
        ),
        (
            "of two pieces and no closing stage, one of them never started",
            of_one_stage(&["a", "b"]),
            json!({"state": "not-yet"}),
            not_told(),
            accounted_a(),
        ),
        (
            "its closing account approved",
            ruled(unit_status("checkin", "reviewed")),
            told_closing(json!({"by": "adjudicator"})),
            told_closing(json!({"by": "adjudicator"})),
            none.clone(),
        ),
        (
            "its closing account refused",
            ruled(sent_back("checkin", 0, "reject", json!({}))),
            told_closing(json!({"refused-by": "adjudicator"})),
            told_closing(json!({"refused-by": "adjudicator"})),
            none,
        ),
    ];
    for (case, records, whole, left, pieces) in rows {
        let gone = Archive::Unreadable {
            reason: "no such file".to_string(),
        };
        let asked = [
            (records.clone(), Archive::Read, whole),
            (swept(records), gone, left),
        ];
        for (log, archive, closing) in asked {
            let came = came_of(replaced(log), "", archive.clone());
            assert_eq!(came["closing"], closing, "{case}, {archive:?}");
            assert_eq!(came["landed"], all(pieces.clone()), "{case}, {archive:?}");
        }
    }
}

/// WHAT A LANDED PIECE'S LINE HOLDS: given a landed piece, when the run's brief is asked for, then the dash
/// answers the first sentence of its newest account, or, where it has none, that of its criterion as what
/// was asked, or neither; the first 7 characters of its commit; and whether its account says that something
/// was not done. An account that does not decode is none. A run from before accounts has no account to tell a landing by.
#[test]
fn a_landed_piece_is_told_in_the_first_sentence_of_its_account() {
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let criterion = "The alpha view is drawn! As the mock has it.";
    let mut from_before = our_start();
    from_before.meta.remove(META_ACCOUNTS);
    let of_a = |but: Value| landing_with(bare_landing("a", 50, 0), but);
    // An account that names no piece, so none can be read of it.
    let garbled_account = |unit: &str| {
        let mut told = piece_account(unit, "Not to be told. More.", "");
        told["account"].as_object_mut().unwrap().remove("unit");
        by(decision(told), &format!("{unit}/implementer#0"))
    };
    // (the case, the run's records, what landed)
    let rows: Vec<(&str, Records, Value)> = vec![
        (
            "several sentences over several lines, at a commit of 40 characters",
            planned(vec![
                (40, began_for("a", criterion)),
                (
                    41,
                    accounting(
                        "a",
                        "It draws\nthe list.  A reader\nlooks there. Then stops.",
                        "",
                    ),
                ),
                (50, landed_at("a", commit)),
            ]),
            json!([of_a(
                json!({"account": "It draws the list.", "commit": "0123456"})
            )]),
        ),
        (
            "its account told twice, at a commit of 8 characters",
            planned(vec![
                (
                    41,
                    accounting("a", "The first telling. More.", "the legend"),
                ),
                (42, accounting("a", "The second telling. More.", "")),
                (50, landed_at("a", "abcdefgh")),
            ]),
            json!([of_a(
                json!({"account": "The second telling.", "commit": "abcdefg"})
            )]),
        ),
        (
            "an account with no closing mark, at a commit of 7 characters",
            planned(vec![
                (41, accounting("a", "the list is drawn first", "")),
                (50, landed_at("a", "abcdefg")),
            ]),
            json!([of_a(
                json!({"account": "the list is drawn first", "commit": "abcdefg"})
            )]),
        ),
        (
            "a criterion and no account",
            planned(vec![(40, began_for("a", criterion)), (50, landed("a"))]),
            json!([of_a(json!({"asked": "The alpha view is drawn!"}))]),
        ),
        (
            "neither",
            planned(vec![(50, landed("a"))]),
            json!([of_a(json!({}))]),
        ),
        (
            "something left undone beside nothing, and blank words for it",
            planned(vec![
                (41, account("a", "the legend")),
                (42, account("b", "")),
                (43, account("c", " \n")),
                (50, landed("a")),
                (51, landed("b")),
                (52, landed("c")),
            ]),
            json!([
                accounted_landing("a", 50, 0, true),
                accounted_landing("b", 51, 0, false),
                accounted_landing("c", 52, 0, false),
            ]),
        ),
        (
            "an account that does not decode, alone and after one that does",
            planned(vec![
                (40, began_for("a", criterion)),
                (41, garbled_account("a")),
                (42, account("b", "the legend")),
                (43, garbled_account("b")),
                (50, landed("a")),
                (51, landed("b")),
            ]),
            json!([
                of_a(json!({"asked": "The alpha view is drawn!"})),
                accounted_landing("b", 51, 0, true),
            ]),
        ),
        (
            "a run from before accounts",
            [
                vec![(0, from_before)],
                planned(vec![
                    (40, began_for("a", criterion)),
                    (41, account("a", "the legend")),
                    (50, landed("a")),
                ])[1..]
                    .to_vec(),
            ]
            .concat(),
            json!([of_a(json!({"asked": "The alpha view is drawn!"}))]),
        ),
    ];
    for (case, records, landed) in rows {
        let came = came_of(records, "", Archive::Read);
        assert_eq!(came["landed"], all(landed), "{case}");
    }
}

/// EACH TIME A REVIEW SENT A PIECE BACK, AND WHY IN ONE SENTENCE: given a run with failed attempts, when its
/// brief is asked for, then the dash answers those a review rejected alone, in record order: one whose
/// record holds a verdict line, one a later review took back, and one whose own adjudicator answered, each
/// of the three enough by itself. Why is the first finding of what the record requires, else of what the
/// verdict line does, with how many more that list holds, else the decider's own words, else nothing. What
/// rigger refused itself and what failed for any other cause is not listed, whatever review it still
/// carries, and a landed piece counts the rejects listed of it. All of it is the same once the run's
/// mechanics are moved to the archive.
#[test]
fn the_brief_lists_each_reject_with_one_sentence_of_why() {
    let reject = |unit: &str, attempt: u32, reason: &str, findings: &[&str]| {
        let rest = json!({"review_reason": reason, "required": required(findings)});
        sent_back(unit, attempt, "reject", rest)
    };
    let of_a = |why: &str, more: usize| json!([rejected("a", 1, why, more)]);
    let (empty, off) = ("The list is empty.", "The count is off.");
    let lies = verdict("The list\nlies. So does b.", &[empty]);
    let said = |id: &str| SpawnResult::ok(id, "Not done. Go on.").to_event().unwrap();
    let crashed = SpawnResult::failed("b/adjudicator#0", "it crashed");
    let refusal = "the decision \"d\" has no summary";
    let old = json!({"review_reason": verdict("", &[empty]), "required": required(&[empty])});

    // (the case, the run's records, its rejects, each piece that landed with its count of them)
    let rows: Vec<(&str, Records, Value, Value)> = vec![
        (
            "three findings, the first of several sentences and one blank",
            planned(vec![(
                40,
                reject(
                    "a",
                    0,
                    &verdict("It is not done.", &[off]),
                    &["It lists\nnothing. The fold drops it.", " \n", off],
                ),
            )]),
            of_a("It lists nothing.", 1),
            json!([]),
        ),
        (
            "a blank finding ahead of the one there is",
            planned(vec![(40, reject("a", 0, &verdict("", &[]), &["", empty]))]),
            of_a(empty, 0),
            json!([]),
        ),
        (
            "fewer findings on record than in the verdict line",
            planned(vec![(
                40,
                reject("a", 0, &verdict("", &[empty, off, "No."]), &[off]),
            )]),
            of_a(off, 0),
            json!([]),
        ),
        (
            "a reject of the plan, which records none beside its verdict line",
            vec![
                (0, our_start()),
                (10, plan()),
                (20, landed("plan")),
                (22, reject("critique", 0, &verdict("No.", &[empty]), &[])),
            ],
            json!([rejected("critique", 1, empty, 0)]),
            json!([]),
        ),
        (
            "blank findings alone on record, three in the verdict line",
            planned(vec![(
                40,
                reject("a", 0, &verdict("No.", &[empty, " ", off]), &[" "]),
            )]),
            of_a(empty, 1),
            json!([]),
        ),
        (
            "no finding in either, and several sentences above the verdict line",
            planned(vec![(
                40,
                reject(
                    "a",
                    0,
                    &verdict("7\nof 9 views are blank. Go on.", &[" "]),
                    &[],
                ),
            )]),
            of_a("7 of 9 views are blank.", 0),
            json!([]),
        ),
        (
            "the verdict line alone, naming no finding",
            planned(vec![(40, reject("a", 0, &verdict("", &[]), &[]))]),
            of_a("", 0),
            json!([]),
        ),
        (
            "a landing taken back, told by the words of the contradiction alone",
            planned(vec![
                (40, landed("a")),
                (
                    41,
                    reject("a", 0, " \n", &[off]).with_meta(META_CONTRADICTION, lies),
                ),
            ]),
            of_a("The list lies.", 0),
            json!([]),
        ),
        (
            "an adjudicator's answer with no verdict line, told by its words alone",
            planned(vec![
                (40, said("a/adjudicator#1~retry1")),
                (41, reject("a", 1, "Not done. Go on.", &[off])),
            ]),
            json!([rejected("a", 2, "Not done.", 0)]),
            json!([]),
        ),
        (
            "no answer of the attempt's own adjudicator",
            planned(vec![
                (40, said("a/adjudicator#0")),
                (41, said("a/adjudicator#2")),
                (42, said("a/adversary#1")),
                (43, requested_spawn("a/adjudicator#1")),
                (44, reject("a", 1, refusal, &[off])),
                (45, crashed.to_event().unwrap()),
                (46, reject("b", 0, refusal, &[off])),
                (47, said("a/adjudicator#1")),
            ]),
            json!([]),
            json!([]),
        ),
        (
            "a refused record after a reject whose findings it still carries",
            planned(vec![
                (40, said("a/adjudicator#0")),
                (41, reject("a", 0, &verdict("", &[empty]), &[empty])),
                (42, reject("a", 1, refusal, &[empty])),
                (43, landed("a")),
            ]),
            of_a(empty, 0),
            json!([["a", 1]]),
        ),
        (
            "a plan's commit rigger refused",
            vec![
                (0, our_start()),
                (10, plan()),
                (
                    20,
                    reject("plan", 0, "it touched paths outside specs: src/a.rs", &[]),
                ),
            ],
            json!([]),
            json!([]),
        ),
        (
            "failed for each other cause, its adjudicator having answered",
            planned(vec![
                (40, said("a/adjudicator#0")),
                (41, sent_back("a", 0, "gate:fmt", old.clone())),
                (42, sent_back("a", 1, "git-refused", old.clone())),
                (43, sent_back("a", 2, "integrate-conflict", old.clone())),
                (44, sent_back("a", 3, "", old)),
                (45, landed("a")),
            ]),
            json!([]),
            json!([["a", 0]]),
        ),
        (
            "sent back twice and then landed, another piece between",
            planned(vec![
                (40, reject("a", 0, &verdict("", &[empty]), &[empty])),
                (41, reject("b", 0, &verdict("", &[off]), &[off])),
                (42, reject("a", 1, &verdict("", &[off]), &[off])),
                (43, landed("a")),
            ]),
            json!([
                rejected("a", 1, empty, 0),
                rejected("b", 1, off, 0),
                rejected("a", 2, off, 0),
            ]),
            json!([["a", 2]]),
        ),
    ];
    for (case, records, rejects, counts) in rows {
        let gone = Archive::Unreadable {
            reason: "no such file".to_string(),
        };
        for (log, archive) in [(records.clone(), Archive::Read), (swept(records), gone)] {
            let came = came_of(log, "", archive.clone());
            assert_eq!(
                came["rejected"],
                all(rejects.clone()),
                "{case}, {archive:?}"
            );
            let landed = came["landed"]["entries"].as_array().unwrap().iter();
            let counted = landed.map(|landed| json!([landed["unit"], landed["rejects"]]));
            assert_eq!(
                json!(counted.collect::<Vec<_>>()),
                counts,
                "{case}, {archive:?}"
            );
        }
    }
}

/// THE DECISIONS OF THE PLANNER AND THE OPERATOR: given a run in which each of its agents, rigger and the
/// operator took a decision, when its brief is asked for, then the dash answers those of the planner, at
/// any attempt and in any re-plan, and of the operator alone, in record order, each with which of the two
/// made it, its words whole and what replaced it, which may be one not listed. Whose one is, is read from
/// the record and never from the name its words give. It is the same once the run's mechanics are moved to
/// the archive, and for a run with no workflow on record, whose plan says which unit plans; with neither
/// on record nothing says who planned.
#[test]
fn the_brief_lists_the_decisions_of_the_planner_and_the_operator_alone() {
    let naming = |id: &str, who: &str| decision(json!({"id": id, "summary": id, "by": who}));
    let paragraphs = "Cards it is.\n\nA card holds more.\n\nSo says the mock.";
    let agents = [
        "plan/implementer#0",
        "plan/implementer#1",
        "critique/adversary#0",
        "critique/adjudicator#0",
        "plan/replan#1",
        "plan/replan#1~retry1",
        "a/implementer#0",
        "a/sdet-author#0",
        "a/lens:sdet#0",
    ];
    let of_agents = agents.map(|spawn| by(deciding(spawn, ""), spawn));
    let others = [
        by(
            naming("a builder's, naming the operator", "operator"),
            "a/implementer#1",
        ),
        made_by_rigger(naming("rigger's, naming the operator", "operator")),
        naming("the operator's, naming him", "byran"),
        deciding("the operator's, naming nobody", ""),
        decision(json!({"id": "of paragraphs", "summary": paragraphs})),
        deciding("replaced", ""),
        by(
            deciding("a builder's in its place", "replaced"),
            "a/implementer#0",
        ),
    ];
    let taken_in = |workflow: &str| {
        let decisions = (40..).zip(of_agents.iter().chain(&others).cloned());
        let start = (0, start(RUN, OURS, "specs/9-views.md", workflow));
        let rest = planned(decisions.collect())[1..].to_vec();
        [vec![start], rest].concat()
    };
    let the_planners = [
        "plan/implementer#0",
        "plan/implementer#1",
        "plan/replan#1",
        "plan/replan#1~retry1",
    ]
    .map(|id| decided(id, "planner", None));
    let the_operators = [
        decided("the operator's, naming him", "operator", None),
        decided("the operator's, naming nobody", "operator", None),
        json!({"id": "of paragraphs", "by": "operator", "words": paragraphs, "replaced_by": null}),
        decided("replaced", "operator", Some("a builder's in its place")),
    ];
    let both = json!([&the_planners[..], &the_operators[..]].concat());
    let no_planner = json!(the_operators);
    let gone = || Archive::Unreadable {
        reason: "no such file".to_string(),
    };
    let of_no_plan = recorded(&[("implement", &[])]);

    // (the case, the run's records, what stands of the archive, the decisions listed)
    let rows = [
        (
            "its workflow on record",
            taken_in(&workflow()),
            Archive::Read,
            &both,
        ),
        (
            "its mechanics in the archive",
            swept(taken_in(&workflow())),
            gone(),
            &both,
        ),
        ("no workflow on record", taken_in(""), Archive::Read, &both),
        (
            "neither its workflow nor its plan on record",
            swept(taken_in("")),
            gone(),
            &no_planner,
        ),
        (
            "its workflow on record, in which nothing plans",
            taken_in(&of_no_plan),
            Archive::Read,
            &no_planner,
        ),
    ];
    for (case, records, archive, decisions) in rows {
        let came = came_of(records, "", archive);
        assert_eq!(came["decisions"], all(decisions.clone()), "{case}");
    }
}

/// THE BRIEF IS ASKED FOR AS THE RUN'S OTHER ANSWERS ARE: an id no run has is a 404, and a read of the
/// record that fails a 500 carrying its reason, the read of the clone's current run among them.
#[test]
fn the_briefs_route_answers_no_run_and_a_failed_read_as_its_siblings_do() {
    let latest = OpenedRun {
        events: vec![our_start()],
        archive: Archive::Read,
        latest: true,
    };
    let current = || Ok((our_start(), Vec::new()));
    let no_log = || "the log is no log".to_string();
    // (what the read answers, what that of the current run does, the status line, the body)
    let cases = [
        (
            Ok(None),
            current(),
            "HTTP/1.1 404 Not Found",
            "dash: no run of this project has that id",
        ),
        (
            Err(no_log()),
            current(),
            "HTTP/1.1 500 Internal Server Error",
            "dash: reading the store failed: the log is no log",
        ),
        (
            Ok(Some(latest)),
            Err(no_log()),
            "HTTP/1.1 500 Internal Server Error",
            "dash: reading the store failed: the log is no log",
        ),
    ];
    for (read, current, status, said) in cases {
        let answer = route_over(read, current);
        assert_eq!(answer, (status.to_string(), said.to_string()));
    }
}
