//! Periphery tests for spec 323, a run's brief. The dash's route is asked for the brief of a run found
//! by its id on a log of hand-built records, as the dash finds one on the project's, for where that run
//! stands: its name, its figures and its state, each piece's state, the requests at work, what is next,
//! that it is no clone's current run, and what stands of the archive.
//!
//! NOT OWNED HERE: the table of what is next for every place a unit can stand (`rigger-console`'s
//! `next.rs` tests), the brief of a run rigger drove (`console_next_periphery`), and that the built dash
//! and a saved copy answer alike (`console_saved_copy_periphery`).

use crate::common;

use common::fixtures::{
    a_harm, claiming, dated, decision, ended_unmerged, ev, ev_value, of_run, of_unit,
    requested_spawn, waiting_on, HandBuiltLog,
};
use common::served::{get_raw_reading_run, split_response};
use rigger::blocker::{Blocker, Kind};
use rigger::conductor::STREAM;
use rigger::config::Stage;
use rigger::eventstore::Event;
use rigger::ledger::{
    TYPE_DAG_RECORDED, TYPE_SPEC_DEFECT, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED,
    TYPE_UNIT_INTEGRATED, TYPE_UNIT_STARTED,
};
use rigger::retention::EPISODIC_TYPES;
use rigger::run::landing::{entry, Landed};
use rigger::run::list::Archive;
use rigger::run::opened::{find_run, OpenedRun};
use rigger::run::workflow::RecordedStage;
use rigger::run::{
    carrying_workflow, RunHeld, RunReleased, RunStarted, META_DEFINITION, TYPE_RUN_RELEASED,
};
use rigger::spawn::{SpawnEvent, SpawnResult, META_SPAWN, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use rigger_domain::agent::TYPE_UNIT_PROPOSED;
use serde_json::{json, Value};

/// The route the page asks for the brief of a run, the run named by `id`.
const BRIEF: &str = "/api/console/run/brief";

/// The run asked about, and its id as every view prints it.
const RUN: &str = "run-0123456789";
const SHORT: &str = "run-01234567";

/// The clone that run is of, and another.
const OURS: &str = "/work/a";
const THEIRS: &str = "/work/b";

/// The second every log here counts its records' times from.
const FROM: u64 = 1_767_310_200;

/// The bound on a unit's attempts the served dash is given.
const MAX_RETRIES: u32 = 3;

/// The text a run records of a workflow of `stages`, each its name and the stages it needs, the one
/// named `implement` fanning out.
fn recorded(stages: &[(&str, &[&str])]) -> String {
    let stage = |(name, needs): &(&str, &[&str])| RecordedStage {
        name: name.to_string(),
        stage: Stage {
            agent: "worker".to_string(),
            needs: needs.iter().map(|need| need.to_string()).collect(),
            strategy: match *name {
                "implement" => "fan-out".to_string(),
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
fn start(run: &str, clone: &str, spec: &str, workflow: &str) -> Event {
    let started = RunStarted {
        run: run.to_string(),
        spec: spec.to_string(),
        workflow: workflow.to_string(),
        ..RunStarted::default()
    };
    of_run(started.to_event().unwrap(), run, clone)
}

/// The start of [`RUN`].
fn our_start() -> Event {
    start(RUN, OURS, "specs/9-views.md", &workflow())
}

/// The plan of the pieces `a`, `b` and `c`, the last of which needs the other two.
fn plan() -> Event {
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

fn began(unit: &str) -> Event {
    of_unit(TYPE_UNIT_STARTED, unit)
}

fn landed(unit: &str) -> Event {
    of_unit(TYPE_UNIT_INTEGRATED, unit)
}

fn escalated(unit: &str) -> Event {
    of_unit(TYPE_UNIT_ESCALATED, unit)
}

fn answered(id: &str) -> Event {
    SpawnResult::ok(id, "done").to_event().unwrap()
}

/// The failure of the first attempt of `unit`, from before a failure named the bound it is held to.
fn failed(unit: &str) -> Event {
    let failed = json!({"id": unit, "attempts": 1, "attempt": 0, "cause": "reject"});
    ev_value(TYPE_UNIT_FAILED, failed)
}

fn held() -> Event {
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
type Records = Vec<(u64, Event)>;

/// [`RUN`] started at 0 and planned by 30, then `rest`.
fn planned(rest: Records) -> Records {
    let made = vec![
        (0, our_start()),
        (10, plan()),
        (20, landed("plan")),
        (30, landed("critique")),
    ];
    [made, rest].concat()
}

/// The records of [`RUN`] through which each of its units lands.
fn done() -> Records {
    let units = ["a", "b", "c", "checkin"];
    let landings = units.into_iter().zip(40..);
    planned(landings.map(|(unit, at)| (at, landed(unit))).collect())
}

/// What the dash answers the brief's route about [`RUN`], `read` being its read of that run: the status
/// line and the body.
fn route_over(read: Result<Option<OpenedRun>, String>) -> (String, String) {
    let raw = get_raw_reading_run(&format!("{BRIEF}?id={RUN}"), move |id| {
        assert_eq!(id, RUN);
        read.clone()
    });
    let (headers, body) = split_response(&raw);
    let status = headers.lines().next().unwrap_or_default().to_string();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

/// The brief the dash answers of [`RUN`], found by its id on the log of `records`, the clone at `gone`
/// no longer there, `archive` being what stands of the archive.
fn brief_of(records: Records, gone: &str, archive: Archive) -> Value {
    let dated = (records.into_iter()).map(|(second, event)| dated(event, FROM + second));
    let log = HandBuiltLog::new(STREAM, dated.collect());
    let place = find_run(&log, STREAM, RUN, |clone, _| clone == gone).unwrap();
    let place = place.expect("the run is on the log");
    let run = OpenedRun {
        events: place.read(&log, STREAM).unwrap(),
        archive,
        latest: place.latest,
    };
    let (status, body) = route_over(Ok(Some(run)));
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
    let swept = || {
        let mut log = left();
        log.retain(|(_, event)| !EPISODIC_TYPES.contains(&event.type_.as_str()));
        log
    };
    let replaced = |log: Records| {
        let later = start("run-later", OURS, "specs/10-more.md", "");
        [log, vec![(60, later)]].concat()
    };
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
            replaced(swept()),
            unreadable(),
            of_a(json!({
                "latest": false, "no_clones_current": true, "plan": "unreadable",
                "archive": {"state": "unreadable", "reason": "no such file"},
            })),
        ),
        (
            "an earlier run, its plan in an archive that is gone",
            replaced(swept()),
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

/// THE BRIEF IS ASKED FOR AS THE RUN'S OTHER ANSWERS ARE: an id no run has is a 404, and a read of the
/// record that fails a 500 carrying its reason.
#[test]
fn the_briefs_route_answers_no_run_and_a_failed_read_as_its_siblings_do() {
    // (what the read answers, the status line, the body)
    let cases = [
        (
            Ok(None),
            "HTTP/1.1 404 Not Found",
            "dash: no run of this project has that id",
        ),
        (
            Err("the log is no log".to_string()),
            "HTTP/1.1 500 Internal Server Error",
            "dash: reading the store failed: the log is no log",
        ),
    ];
    for (read, status, said) in cases {
        assert_eq!(route_over(read), (status.to_string(), said.to_string()));
    }
}
