//! Periphery tests for the Agents view (spec 324): every agent of the current run, by piece, and one. The
//! built binary's dash is asked for the agents beside `rigger status --json` over one store, as a run
//! starts, is held twice and ends, for the state of each agent of a run that used ids of an earlier one,
//! for one agent of such a run, and for each agent of a run the built `rigger` drove; and the served page's
//! own script is run under node, over the stand-in browser of `console_page`, for what a person reads of
//! each agent, which one is selected, what stands in the list's place with none started or a read that
//! failed, and when the page asks again.

use crate::common;
use crate::console_page::{copy_in, dash_over, drive_page, file_in, json_at};
use rigger::progress::{SpawnLaunched, ENDED_COMPLETED, ENDED_FAULT, ENDED_STOPPED, STARTING};

use common::cli::{
    another_project_records, append_run_events, append_whole_events, backdate_store_file_by,
    beside_the_agents, configure_workdir, current_run_id_of, init_event_log, judge_reports,
    judged_project, liveness_fault_body, one_unanswered_spawn, plant_marker, read_run_events,
    record_launch, rigger_file, run_on_arms, run_rigger_ok, seed_owned, seed_released_hold,
    seed_run_events, start_run, status_agents, temp_rigger_project, with_run_store,
    with_store_file, SPAWN,
};
use common::fixtures::{
    dated_ago, ev_value, run_held_event, subdirectory_of, temp_git_project_with_commit,
};
use common::git::{nested_worktree, relocated_worktree};
use common::served::{body_of, http_probe};
use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::eventstore::{Event, ExpectedRevision};
use rigger::progress::AgentProgress;
use rigger::run::{RunHeld, RunReleased};
use rigger::spawn::{
    SpawnRequest, SpawnResult, META_SPAWN, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The route the page asks for the agents of the run.
const AGENTS: &str = "/api/console/agents";

/// The route that answers one agent of the run, up to its id.
const AGENT: &str = "/api/console/agent?id=";

/// The ages the activity of an agent at work holds, in whole seconds.
const AGES: [&str; 3] = ["activity_age_s", "liveness_age_s", "milestone_age_s"];

/// `rows` with each age they hold said only to be there.
fn without_ages(rows: &[Value]) -> Vec<Value> {
    (rows.iter())
        .map(|row| {
            let mut row = row.clone();
            for age in AGES {
                if let Some(age) = row.get_mut(age) {
                    *age = json!("aged");
                }
            }
            row
        })
        .collect()
}

/// The agents the route's `answer` lists, in its order.
fn listed_in(answer: &Value) -> Vec<Value> {
    let pieces = answer["pieces"].as_array().unwrap();
    (pieces.iter())
        .flat_map(|piece| piece["agents"].as_array().unwrap().clone())
        .collect()
}

/// What `answer` says of each agent at work, by id, as `rigger status --json` lists them.
fn at_work_in(answer: &Value) -> Vec<Value> {
    let mut at_work: Vec<Value> = (listed_in(answer).into_iter())
        .filter(|agent| agent["state"] == "working")
        .map(|agent| agent["activity"].clone())
        .collect();
    at_work.sort_by_key(|activity| activity["id"].as_str().unwrap().to_string());
    at_work
}

/// The id, the role and the state of each agent `answer` lists, in its order.
fn states_in(answer: &Value) -> Vec<Value> {
    (listed_in(answer).iter())
        .map(|agent| json!([agent["id"], agent["role"], agent["state"]]))
        .collect()
}

/// GIVEN one running dash, WHEN it is asked for the agents before any run, while two are at work in a
/// run released from one hold and held again, and once both have answered, THEN it lists every agent
/// asked for, newest first, with its state, and of those at work what `rigger status --json` prints
/// then, each age between the one printed just before and the one just after.
#[test]
fn the_built_dash_lists_the_agents_rigger_status_prints() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    assert_eq!(json_at(&served, AGENTS)["pieces"], json!([]), "no log");
    assert!(
        !rigger_file(root, "events.db").exists(),
        "the read makes no log"
    );

    init_event_log(root);
    start_run(root, "r1", "specs/x.md");
    let (busy, starting) = ("a/implementer#0", "b/lens:sdet#1");
    seed_run_events(root, &[("UnitStarted", r#"{"id":"a"}"#)]);
    for (id, unit) in [(busy, "a"), (starting, "b"), ("c/adversary#0", "c")] {
        let request = json!({"id": id, "unit": unit, "stage": unit, "prompt": "go"});
        seed_run_events(root, &[(TYPE_SPAWN_REQUESTED, &request.to_string())]);
    }
    let answered = |id: &str| {
        let result = serde_json::to_string(&SpawnResult::ok(id, "done")).unwrap();
        seed_run_events(root, &[(TYPE_SPAWN_RESULT, &result)]);
    };
    answered("c/adversary#0");
    let run_id = current_run_id_of(root).unwrap();
    with_store_file(root, "progress.db", |store| {
        let report = AgentProgress {
            id: busy.to_string(),
            activity: "ran <b>the tests</b>".to_string(),
            revision: None,
        };
        rigger::progress_store::append_stamped(store, &run_id, &report, "a report").unwrap();
    });
    // Last touched 17 h 10 min ago, five minutes before a hold released five minutes ago; a second
    // hold has stood for two minutes. That leaves eight minutes outside the holds.
    let scratch = common::default_scratch_root(root);
    let marker = rigger::liveness::marker_path(scratch.to_str().unwrap(), &run_id, busy).unwrap();
    plant_marker(&marker, 17 * 3600 + 600);
    seed_released_hold(root, 17 * 3600 + 300, 300);
    with_run_store(root, |store| {
        let held = dated_ago(run_held_event(&RunHeld::default()), 120);
        store
            .append(rigger::conductor::STREAM, ExpectedRevision::Any, &[held])
            .unwrap();
    });

    let before = status_agents(root);
    let answer = json_at(&served, AGENTS);
    let after = status_agents(root);
    let agents = &at_work_in(&answer);
    assert_eq!(before.len(), 2, "status prints both: {before:?}");
    assert_eq!(without_ages(agents), without_ages(&before));
    let ended = json!(["c/adversary#0", "adversary", "done"]);
    let states = |state: &str| {
        let of_b = json!([starting, "lens:sdet", state]);
        vec![ended.clone(), of_b, json!([busy, "implementer", state])]
    };
    assert_eq!(states_in(&answer), states("working"));
    for age in AGES {
        let of = |rows: &[Value]| rows[0][age].as_u64().unwrap();
        // The dash reads a marker's age in whole seconds before this route counts the holds out of
        // it, so it may read one second under what status reads.
        let between = of(&before).saturating_sub(1)..=of(&after);
        assert!(between.contains(&of(agents)), "{age}: {answer} {before:?}");
    }
    let silent = agents[0]["liveness_age_s"].as_u64().unwrap();
    assert!((479..600).contains(&silent), "outside both holds: {silent}");

    answered(busy);
    answered(starting);
    assert_eq!(status_agents(root), Vec::<Value>::new(), "none by status");
    let answer = json_at(&served, AGENTS);
    assert_eq!(states_in(&answer), states("done"), "none at work");
}

/// GIVEN a run held, its agent stopped for silence, and released, and one dash running all along, WHEN a
/// later driver launches that agent again under its id, which writes no record of the run, THEN the dash
/// lists it as at work as `rigger status --json` does, with its last report and its sign of life outside a hold
/// since, the run's brief counts it at work, a copy of the run saved then, which is given no launch,
/// counts nobody, and the run's one matter is that the agent shows no sign of life; AND before that
/// launch, and once it closes, both list nobody at work, the brief counts nobody and the matter is that
/// nothing moves.
#[test]
fn the_built_dash_lists_an_agent_launched_again_while_that_launch_is_open() {
    let project = temp_rigger_project();
    let root = project.path();
    let opens = |launch| SpawnLaunched {
        spawn: SPAWN.to_string(),
        launch,
        ..Default::default()
    };
    let closes = |launch, ended| SpawnLaunched::closed(SPAWN, launch, "s", ended, "");
    let run_event = |event: Event| (event.type_.clone(), String::from_utf8(event.data).unwrap());
    seed_owned(root, &one_unanswered_spawn("r1", Some(600)));
    record_launch(root, "r1", &opens(0));
    run_rigger_ok(root, &["progress", SPAWN, "ran the tests"]);
    for (type_, body) in [
        run_event(run_held_event(&RunHeld::default())),
        (TYPE_SPAWN_RESULT.to_string(), liveness_fault_body(SPAWN)),
        run_event(RunReleased::default().to_event().unwrap()),
    ] {
        seed_run_events(root, &[(&type_, &body)]);
    }
    record_launch(root, "r1", &closes(0, ENDED_STOPPED));
    for store in ["events.db", "progress.db"] {
        backdate_store_file_by(root, store, Duration::from_secs(7200));
    }
    // Last touched 25 minutes ago, with ten minutes of it under a hold.
    seed_released_hold(root, 1000, 400);
    let scratch = common::default_scratch_root(root);
    let marker = rigger::liveness::marker_path(scratch.to_str().unwrap(), "r1", SPAWN).unwrap();
    plant_marker(&marker, 1500);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let listed = || (at_work_in(&json_at(&served, AGENTS)), status_agents(root));
    // What each matter of the run is and is about, and how many agents its brief counts at work.
    let counted = || {
        let matters = beside_the_agents(root).into_iter();
        let matters = matters.map(|matter| json!([matter["kind"], matter["about"]]));
        let brief = json_at(&served, "/api/console/run/brief?id=r1");
        (matters.collect::<Vec<_>>(), brief["at_work"].clone())
    };
    let nothing_moves = || (vec![json!(["nothing_moving", "run"])], json!(0));
    assert_eq!(listed(), (vec![], vec![]), "before it is launched again");
    assert_eq!(counted(), nothing_moves(), "before it is launched again");

    record_launch(root, "r1", &opens(1));
    let silent = json!(["no_sign_of_life", {"agents": [SPAWN]}]);
    assert_eq!(counted(), (vec![silent], json!(1)), "while it works");
    let file = http_probe(&served, "/api/console/run/file?id=r1").expect("the dash answers");
    let copy = copy_in(file_in(file.as_bytes()));
    let kept = &copy["answers"]["/api/console/run/brief"]["at_work"];
    assert_eq!(kept, &json!(0), "in a copy saved while it works");
    let (agents, by_status) = listed();
    let row = json!({"id": SPAWN, "unit": "a", "stage": "implement",
        "latest_activity": "ran the tests", "activity_age_s": "aged", "liveness_age_s": "aged",
        "last_milestone": "UnitStarted", "milestone_age_s": "aged"});
    assert_eq!(
        without_ages(&by_status),
        std::slice::from_ref(&row),
        "by status"
    );
    assert_eq!(without_ages(&agents), [row], "by the dash");
    for (age, want) in AGES.into_iter().zip([7200, 900, 7200]) {
        // Only this test's own wall-clock time sits above each age.
        for rows in [&agents, &by_status] {
            let said = rows[0][age].as_u64().unwrap();
            assert!((want - 1..want + 120).contains(&said), "{age}: {rows:?}");
        }
    }

    record_launch(root, "r1", &closes(1, ENDED_COMPLETED));
    assert_eq!(listed(), (vec![], vec![]), "once that launch closed");
    assert_eq!(counted(), nothing_moves(), "once that launch closed");
}

/// GIVEN a run whose agents ended each in its own way, after an earlier run that used two of their ids, WHEN
/// the built dash is asked for the agents, THEN an error over a liveness fault is silent or failed by how the
/// agent's launch closed in this run, whatever a later launch of that id did in the earlier one; AND once
/// the run stops on a spec defect, the agent that was at work has no result, and the newest is the last asked
/// for.
#[test]
fn the_built_dash_tells_each_state_by_the_launches_of_the_current_run() {
    let project = temp_rigger_project();
    let root = project.path();
    let (stopped, faulted) = ("a/adversary#0", SPAWN);
    let (fault_alone, open) = ("b/implementer#0", "b/adversary#0");
    let requested = |id: &str| {
        let unit = id.split('/').next().unwrap();
        let request = json!({"id": id, "unit": unit, "stage": unit, "prompt": "go"});
        seed_run_events(root, &[(TYPE_SPAWN_REQUESTED, &request.to_string())]);
    };
    let answered = |result: SpawnResult| {
        let result = serde_json::to_string(&result).unwrap();
        seed_run_events(root, &[(TYPE_SPAWN_RESULT, &result)]);
    };
    let closes = |run: &str, id: &str, launch, ended| {
        record_launch(
            root,
            run,
            &SpawnLaunched::closed(id, launch, "s", ended, ""),
        );
    };
    init_event_log(root);
    start_run(root, "r1", "specs/x.md");
    for (id, ended) in [(stopped, ENDED_FAULT), (faulted, ENDED_STOPPED)] {
        requested(id);
        closes("r1", id, 5, ended);
    }
    start_run(root, "r2", "specs/x.md");
    for id in ["plan/planner#0", fault_alone, open, stopped, faulted] {
        requested(id);
    }
    answered(SpawnResult::ok("plan/planner#0", "planned"));
    for id in [fault_alone, stopped, faulted] {
        seed_run_events(root, &[(TYPE_SPAWN_RESULT, &liveness_fault_body(id))]);
    }
    for (id, ended) in [(stopped, ENDED_STOPPED), (faulted, ENDED_FAULT)] {
        answered(SpawnResult::failed(id, "the host's error"));
        closes("r2", id, 0, ended);
    }

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let listed = || {
        let answer = json_at(&served, AGENTS);
        let units: Vec<Value> = (answer["pieces"].as_array().unwrap().iter())
            .map(|piece| piece["unit"].clone())
            .collect();
        (
            json!(units),
            answer["newest"].clone(),
            json!(states_in(&answer)),
        )
    };
    let want = |newest: &str, of_open: &str| {
        let states = json!([
            [faulted, "implementer", "failed"],
            [stopped, "adversary", "silent"],
            [open, "adversary", of_open],
            [fault_alone, "implementer", "silent"],
            ["plan/planner#0", "planner", "done"],
        ]);
        (json!(["a", "b", "plan"]), json!(newest), states)
    };
    assert_eq!(listed(), want(open, "working"), "while one is at work");
    seed_run_events(root, &[("SpecDefect", r#"{"reason":"r"}"#)]);
    assert_eq!(listed(), want(faulted, "no-result"), "once the run stopped");
}

/// GIVEN a run after an earlier one that used one of its ids, WHEN the built dash is asked for one agent
/// by its id, percent-encoded as the page sends it, THEN it answers what that agent was asked in the
/// current run and what it recorded there alone, with the report the list holds of it and the sign of life
/// outside holds; AND an id only the earlier run has is answered 404.
#[test]
fn the_built_dash_answers_one_agents_page_of_the_current_run() {
    let project = temp_rigger_project();
    let root = project.path();
    init_event_log(root);
    let finds = |id: &str, file: &str| {
        let finding = json!({"id": id, "file": file, "summary": id});
        ev_value("ReviewFinding", finding).with_meta(META_SPAWN, SPAWN)
    };
    let only_before = "old/implementer#0";
    for (run, prompt, found) in [
        ("r1", "the first", finds("f-1", "src/a.rs:1")),
        ("r2", "the second", finds("f-2", "src/b.rs:2")),
    ] {
        start_run(root, run, "specs/x.md");
        let asked = |id: &str| {
            let unit = id.split('/').next().unwrap();
            let request = json!({"id": id, "unit": unit, "stage": unit, "prompt": prompt});
            seed_run_events(root, &[(TYPE_SPAWN_REQUESTED, &request.to_string())]);
        };
        asked(SPAWN);
        if run == "r1" {
            asked(only_before);
        }
        append_whole_events(root, &[found]);
    }
    run_rigger_ok(root, &["progress", SPAWN, "ran <b>the tests</b>"]);
    let scratch = common::default_scratch_root(root);
    let marker = rigger::liveness::marker_path(scratch.to_str().unwrap(), "r2", SPAWN).unwrap();
    // Touched 15 minutes ago, ten of them outside a hold.
    plant_marker(&marker, 900);
    seed_released_hold(root, 600, 300);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let encoded = |id: &str| id.replace('/', "%2F").replace('#', "%23");
    let page = json_at(&served, &format!("{AGENT}{}", encoded(SPAWN)));
    let [listed] = &at_work_in(&json_at(&served, AGENTS))[..] else {
        panic!("one agent at work");
    };
    let said = std::slice::from_ref(&page["activity"]);
    assert_eq!(
        without_ages(said),
        without_ages(std::slice::from_ref(listed))
    );
    assert_eq!(listed["latest_activity"], "ran <b>the tests</b>");
    let silent = page["activity"]["liveness_age_s"].as_u64().unwrap();
    assert!((599..720).contains(&silent), "outside the hold: {silent}");
    let recorded: Vec<Value> = (page["records"].as_array().unwrap().iter())
        .map(|record| json!([record["kind"], record["id"], record["locations"]]))
        .collect();
    assert_eq!(
        json!([page["id"], page["state"], page["task"], recorded]),
        json!([
            SPAWN,
            "working",
            "the second",
            [["finding", "f-2", ["src/b.rs:2"]]]
        ])
    );

    let gone = http_probe(&served, &format!("{AGENT}{}", encoded(only_before)));
    let gone = gone.expect("the dash answers");
    assert_eq!(gone.lines().next(), Some("HTTP/1.1 404 Not Found"));
}

/// THE PAGES OF A RUN RIGGER DROVE (spec 324): GIVEN a run of the built `rigger` whose builder decides one
/// thing, tells another to the orchestrators and gives its piece's account, and whose judge records a finding and ends with each of its
/// counts as Claude Code names them, WHEN the built dash is asked for each agent, THEN its page holds the
/// request and the result as the log has them, its one decision or finding, and its tokens and
/// turns.
#[test]
fn the_built_dash_answers_the_pages_of_a_run_rigger_drove() {
    let project = judged_project();
    let root = project.path();
    let judged = judge_reports();
    let arms = format!(
        r#"  *"Do the unit."*)
    echo work > work.txt
    "$RIGGER_TEST_BIN" emit DecisionMade '{{"id":"d-1","summary":"Work <b>alone</b>"}}' >&2 || exit 1
    "$RIGGER_TEST_BIN" say "the work moves" >&2 || exit 1 ;;
  *"Rule on it."*)
    "$RIGGER_TEST_BIN" emit ReviewFinding '{{"id":"f-1","by":"judge","summary":"One word","about":["work.txt:1"]}}' >&2 || exit 1
{judged}"#
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, _fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
    assert!(ok, "the run ends well; stderr:\n{err}\nstdout:\n{out}");

    let log = read_run_events(root);
    let stamped = (log.iter())
        .filter(|event| event.type_ == TYPE_DECISION_MADE)
        .filter(|event| event.meta.get(META_SPAWN).map(String::as_str) == Some("a/implementer#0"));
    assert_eq!(
        stamped.count(),
        3,
        "premise: a decision, a message and an account"
    );
    let seconds = |event: &Event| {
        let since = event.recorded_at.duration_since(std::time::UNIX_EPOCH);
        since.unwrap().as_secs()
    };
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    // (the agent, its role, the kind, id, locations and words of the record it made, its tokens, zero
    // where its session told no count, and its turns)
    let rows = [
        (
            "a/implementer#0",
            "implementer",
            json!({"kind": "decision", "id": "d-1", "words": "Work <b>alone</b>"}),
            [0, 1],
        ),
        (
            "a/adjudicator#0",
            "adjudicator",
            json!({"kind": "finding", "id": "f-1", "locations": ["work.txt:1"], "words": "One word"}),
            [4321, 3],
        ),
    ];
    for (id, role, mut recorded, [tokens, turns]) in rows {
        let (asked, request) = (log.iter())
            .filter(|event| event.type_ == TYPE_SPAWN_REQUESTED)
            .map(|event| (event, event.decode::<SpawnRequest>().unwrap()))
            .find(|(_, request)| request.id == id)
            .unwrap();
        let (ended, result) = (log.iter())
            .filter(|event| event.type_ == TYPE_SPAWN_RESULT)
            .map(|event| (event, event.decode::<SpawnResult>().unwrap()))
            .find(|(_, result)| result.id == id)
            .unwrap();
        let made = (log.iter())
            .find(|event| event.decode::<Value>().unwrap()["id"] == recorded["id"])
            .unwrap();
        recorded["at"] = json!(seconds(made));
        let ran = ended.recorded_at.duration_since(asked.recorded_at);
        assert_ne!(request.prompt, "", "premise: {id} was asked something");
        let want = json!({
            "id": id, "unit": "a", "role": role, "criterion": request.title,
            "task": request.prompt, "instructions": request.system_prompt,
            "requested_at": seconds(asked), "state": "done", "resumed": false,
            "session_of_another": false, "records": [recorded], "activity": null,
            "result": {"ran_s": ran.unwrap().as_secs(), "output": result.output, "error": "",
                "tokens": tokens, "turns": turns},
        });
        let encoded = id.replace('/', "%2F").replace('#', "%23");
        assert_eq!(json_at(&served, &format!("{AGENT}{encoded}")), want, "{id}");
    }
}

/// GIVEN a log that is no database, WHEN the built dash is asked for the agents, THEN it answers a
/// 500 with the reason, and the next answer over a log stands again.
#[test]
fn a_store_the_built_dash_cannot_read_is_no_answer_of_none_started() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let db = rigger_file(root, "events.db");
    std::fs::write(&db, "this is no database, whatever its name").unwrap();
    let why = rigger::eventstore::sqlite::Store::open(db.to_str().unwrap());
    let why = why.err().unwrap().to_string();
    let answer = http_probe(&served, AGENTS).expect("the dash answers");
    assert_eq!(
        (answer.lines().next(), body_of(&answer)),
        (
            Some("HTTP/1.1 500 Internal Server Error"),
            format!("dash: reading the store failed: {why}").as_str()
        )
    );
    std::fs::remove_file(&db).unwrap();
    init_event_log(root);
    with_run_store(root, |store| {
        append_run_events(store, &[("RunStarted", r#"{"run":"r1"}"#)])
    });
    assert_eq!(json_at(&served, AGENTS)["pieces"], json!([]));
}

/// One agent of an answer: `id` in the state `state`, and `activity` where it is at work.
fn agent(id: &str, role: &str, state: &str, activity: Option<Value>) -> Value {
    let mut agent = json!({"id": id, "role": role, "state": state, "requested_at": 1});
    if let Some(activity) = activity {
        agent["activity"] = activity;
    }
    agent
}

/// `drive` with what it reads and answers: `held`, an element of the Agents view by its id; `groups`,
/// what each group of the list holds, as the piece, its criterion or null, and each row as its state,
/// its role, its id, what stands at its end and, where the row has one, what its agent last reported;
/// `titles`, what each row at work says under the pointer, by id; `marked`, the ids of the rows marked
/// as selected; `place`, what stands in the view as `[the groups or null with no list shown, whether it
/// says that none was started, why it could not be read or null, whether it says the moment it is of]`;
/// and the answers `NONE`, `ONE`, `ENDED` and `MANY`, whose newest agent at work is neither its newest
/// nor the first at work in the list.
fn over_the_answers(drive: &str) -> String {
    let markup = "<img src=x onerror=alert(1)>";
    let doing = |words: &str, age: Option<u64>, life: Option<u64>| {
        Some(json!({"latest_activity": words, "activity_age_s": age, "liveness_age_s": life}))
    };
    let answer = |newest: Option<&str>, pieces: Value| json!({"as_of": 1_767_310_210_u64, "newest": newest, "pieces": pieces});
    let builder = |state: &str, activity: Option<Value>| {
        let builder = agent("a/implementer#0", "implementer", state, activity);
        answer(
            Some("a/implementer#0"),
            json!([{"unit": "a", "criterion": "It <b>works</b>", "agents": [builder]}]),
        )
    };
    let many = answer(
        Some("plan/planner#1"),
        json!([
            {"unit": "b", "criterion": format!("crit {markup}"), "agents": [
                agent("b/lens:sdet#1", "lens:sdet", "done", None),
                agent(&format!("b/{markup}"), &format!("role {markup}"), "working",
                    doing(&format!("doing {markup}"), Some(86_410), Some(3_700))),
                agent("b/adversary#0", "adversary", "silent", None),
                agent("b/implementer#0", "implementer", "no-result", None),
            ]},
            {"unit": "plan", "agents": [
                agent("plan/planner#1", "planner", "working", Some(json!({"latest_activity": "starting"}))),
                agent("plan/planner#0", "planner", "failed", None),
            ]},
        ]),
    );
    format!(
        r##"
        const NONE = {}, ONE = {}, ENDED = {}, MANY = {many};
        const held = function(id){{ const e = document.getElementById(id);
          if (!e || e.within !== "agents") throw new Error("the Agents view holds no element " + id); return e; }};
        const rowsOf = function(group){{ return group.kids[2].kids.map(function(li){{ return li.kids[0]; }}); }};
        const spans = function(a){{ return a.kids.filter(function(k){{ return k.tagName === "SPAN"; }})
          .map(function(k){{ return k.textContent; }}); }};
        const groups = function(){{ return held("agentsList").kids.map(function(group){{
          return [group.kids[0].textContent, group.kids[1].hidden ? null : group.kids[1].textContent,
            rowsOf(group).map(function(a){{ return [a.getAttribute("data-state")].concat(spans(a)); }})]; }}); }};
        const links = function(){{ return held("agentsList").kids.flatMap(rowsOf); }};
        const idOf = function(a){{ return spans(a)[1]; }};
        const titles = function(){{ return Object.fromEntries(links().filter(function(a){{ return a.title; }})
          .map(function(a){{ return [idOf(a), a.title]; }})); }};
        const marked = function(){{ return links().filter(function(a){{ return a.getAttribute("aria-current") === "true"; }}).map(idOf); }};
        const shows = function(id){{ return !held(id).hidden && held(id).textContent !== ""; }};
        const place = function(){{ return [held("agentsList").hidden ? null : groups(), shows("agentsNone"),
          held("agentsFailed").hidden ? null : held("agentsFailed").textContent, shows("agentsAsOf")]; }};
        const ONE_GROUP = [["a", "It <b>works</b>", [["working", "implementer", "a/implementer#0", "0s ago", "ran the tests"]]]];
        {drive}
        "##,
        answer(None, json!([])),
        builder("working", doing("ran the tests", Some(0), Some(1))),
        builder("done", None),
    )
}

/// WHAT THE LIST HOLDS: each piece in the order answered, named with its criterion where it has one, and
/// under it each agent in that order, as text: its state, role and id, and at its end the state in a word
/// or, for one at work, how long ago it last reported, a dash where it has not, over what it last reported
/// doing. An agent that ended shows no report. Each row leads to its agent's address, and a row that
/// stood keeps its element in the next answer, so that a reader loses no focus in it.
#[test]
fn the_view_lists_each_agent_under_its_piece_with_its_state() {
    let drive = over_the_answers(
        r##"
        same(place(), [null, false, null, false], "nothing is said before an answer");
        askedAgents[0](true, MANY); await settle();
        const M = "<img src=x onerror=alert(1)>";
        same(place(), [[
          ["b", "crit " + M, [
            ["done", "lens:sdet", "b/lens:sdet#1", "done"],
            ["working", "role " + M, "b/" + M, "86410s ago", "doing " + M],
            ["silent", "adversary", "b/adversary#0", "silent"],
            ["no-result", "implementer", "b/implementer#0", "no result"]]],
          ["plan", null, [
            ["working", "planner", "plan/planner#1", "-", "starting"],
            ["failed", "planner", "plan/planner#0", "failed"]]],
        ], false, null, true], "every agent");
        same(links().map(function(a){ return a.getAttribute("href"); }),
          ["#/agents/b/lens:sdet#1", "#/agents/b/" + M, "#/agents/b/adversary#0", "#/agents/b/implementer#0",
            "#/agents/plan/planner#1", "#/agents/plan/planner#0"], "each leads to its agent");
        elapse(); askedAgents[1](true, ONE); await settle();
        const stood = links()[0], group = held("agentsList").kids[0];
        elapse(); askedAgents[2](true, ENDED); await settle();
        same(groups(), [["a", "It <b>works</b>", [["done", "implementer", "a/implementer#0", "done"]]]], "once it ended");
        same([links()[0] === stood, held("agentsList").kids[0] === group], [true, true], "in the same elements");
        same(titles(), {}, "and nothing of its last sign of life");
        "##,
    );
    let claim = "the Agents view lists the agents by piece";
    drive_page("#/agents", "UTC", true, &drive, claim);
}

/// WHICH AGENT IS SELECTED: the one the address names, marked at once as it is picked, and none where the
/// run has no such agent. Where the address names none, the one the answer says is newest is, and it
/// stays when a newer one appears, until a person picks another; opened again, the view chooses anew, as
/// it does where the run has the chosen one no more.
#[test]
fn the_view_marks_the_agent_selected_and_keeps_it_while_newer_ones_appear() {
    let chosen = over_the_answers(
        r##"
        let n = 0;
        const answer = async function(given){ askedAgents[n++](true, given); await settle(); };
        const newer = function(id){ const agent = { id: id, role: "lens", state: "working", requested_at: 2,
            activity: { latest_activity: "starting" } };
          return Object.assign({}, MANY, { newest: id, pieces: [{ unit: "c", agents: [agent] }].concat(MANY.pieces) }); };
        await answer(MANY); same(marked(), ["plan/planner#1"], "the newest at work");
        elapse(); await answer(newer("c/lens#0"));
        same([links().length, marked()], [7, ["plan/planner#1"]], "it stays when a newer one appears");
        links()[3].click(); await settle();
        same([location.hash, marked()], ["#/agents/b/adversary#0", ["b/adversary#0"]], "a person picks another");
        elapse(); await answer(newer("c/lens#1")); same(marked(), ["b/adversary#0"], "which stays");
        tab("plan"); tab("agents"); await answer(newer("c/lens#2"));
        same([location.hash, marked()], ["#/agents", ["c/lens#2"]], "opened again, it chooses anew");
        tab("agents"); await answer(newer("c/lens#3")); same(marked(), ["c/lens#3"], "and by its own tab");
        elapse(); await answer(ONE); same(marked(), ["a/implementer#0"], "a run without the one chosen");
        elapse(); await answer(NONE); elapse(); await answer(MANY);
        same(marked(), ["plan/planner#1"], "after a run with none");
        "##,
    );
    drive_page(
        "#/agents",
        "UTC",
        true,
        &chosen,
        "the Agents view selects the newest agent at work as it opens",
    );
    for (hash, want) in [
        ("#/agents/plan/planner#0", json!(["plan/planner#0"])),
        ("#/agents/plan/planner#7", json!([])),
    ] {
        let drive = over_the_answers(&format!(
            r##"
            askedAgents[0](true, MANY); await settle();
            same(marked(), {want}, "the one the address names");
            elapse(); askedAgents[1](true, MANY); await settle();
            same([location.hash, marked()], ["{hash}", {want}], "and with the next answer");
            "##
        ));
        drive_page(hash, "UTC", true, &drive, &format!("{hash} selects {want}"));
    }
}

/// IN THE LIST'S PLACE: in a run that asked for no agent it says that none was started; a read that is
/// refused or lost says why, with no row and no moment of an earlier answer, and never that none was
/// started; and each answer replaces what the one before drew. The page's core and snapshot failing
/// changes none of it.
#[test]
fn the_place_of_the_list_says_none_was_started_or_why_it_cannot_tell() {
    let drive = over_the_answers(
        r#"
        const none = [null, true, null, true], one = [ONE_GROUP, false, null, true];
        for (const [n, [what, answer, want, why]] of [
          ["none", function(ask){ ask(true, NONE); }, none],
          ["one", function(ask){ ask(true, ONE); }, one],
          ["refused", function(ask){ ask(false, "dash: <b>why</b>"); }, null, "dash: <b>why</b>"],
          ["none again", function(ask){ ask(true, NONE); }, none],
          ["lost", function(ask){ ask.lost("Failed to fetch"); }, null, "Failed to fetch"],
          ["one again", function(ask){ ask(true, ONE); }, one],
        ].entries()) {
          answer(askedAgents[n]); await settle();
          const stands = place();
          if (why) same([stands[0], stands[1], stands[2].endsWith(why), stands[3]], [null, false, true, false], what);
          else same(stands, want, what);
          elapse();
        }
        same(failures("agents").filter(function(said){ return said.startsWith("This view failed"); }), [], "no act failed");
        "#,
    );
    for boots in [true, false] {
        let claim = format!("the Agents view says what stands, its core loading: {boots}");
        drive_page("#/agents", "UTC", boots, &drive, &claim);
    }
}

/// THE PRESENT WHATEVER THE SLIDER SHOWS: the view says so, live and stepped back, and moving the slider
/// neither asks anew nor changes what is drawn or selected; a row leads to its agent at the moment the
/// slider is at.
#[test]
fn the_view_shows_the_present_while_the_slider_is_back_and_says_so() {
    let drive = over_the_answers(
        r##"
        same(shows("agentsNow"), true, "before an answer");
        await settle(); askedAgents[0](true, MANY); await settle();
        const stands = function(){ return [held("agentsNow").textContent, place(), marked(), askedAgents.length]; };
        const live = stands();
        slide(1); await settle(); cursor("event 1/5 . replay", "stepped back");
        same([shows("agentsNow"), stands()], [true, live], "stepped back");
        same(links()[0].getAttribute("href"), "#/agents/b/lens:sdet#1?at=1", "a row keeps the moment");
        elapse(); same(askedAgents.length, 2, "it keeps current while the slider is back");
        askedAgents[1](true, ONE); await settle();
        same(place(), [ONE_GROUP, false, null, true], "with the present");
        "##,
    );
    let claim = "the Agents view shows the present whatever the slider shows";
    drive_page("#/agents", "UTC", true, &drive, claim);
}

/// WHAT A PERSON READS OF THE BUILT DASH'S OWN ANSWER: each agent the log holds, its piece with the
/// criterion its request carries, its role, id and state, and the report of the one at work.
#[test]
fn the_view_reads_the_built_dashs_own_answer() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    init_event_log(root);
    start_run(root, "r1", "specs/x.md");
    let (ended, working) = ("u-a/implementer#0", "u-a/lens:sdet#0");
    for id in [ended, working] {
        let request =
            json!({"id": id, "unit": "u-a", "stage": "u-a", "prompt": "go", "title": "crit"});
        seed_run_events(root, &[(TYPE_SPAWN_REQUESTED, &request.to_string())]);
    }
    let result = serde_json::to_string(&SpawnResult::ok(ended, "done")).unwrap();
    seed_run_events(root, &[(TYPE_SPAWN_RESULT, &result)]);
    let (_dash, served) = dash_over(root, state.path());
    let answer = json_at(&served, AGENTS);
    let drive = over_the_answers(&format!(
        r#"
        askedAgents[0](true, {answer}); await settle();
        same([place(), marked()], [[[["u-a", "crit", [["working", "lens:sdet", "{working}", "-", "{STARTING}"],
          ["done", "implementer", "{ended}", "done"]]]], false, null, true], ["{working}"]], "the built dash's answer");
        "#
    ));
    let claim = "the Agents view reads the built dash's answer";
    drive_page("#/agents", "UTC", true, &drive, claim);
}

/// WHEN THE PAGE ASKS: when the view is shown and never while it is hidden, and again three seconds
/// after each answer, a failed one too, for as long as it is shown. However often it is shown, one
/// request is under way at most and one timer waits.
#[test]
fn the_view_asks_again_by_itself_while_it_is_shown_and_stops_when_it_is_hidden() {
    let drive = over_the_answers(
        r#"
        const count = function(want, when){ same(askedAgents.length, want, when); };
        await settle(); count(0, "a hidden view asks for nothing");
        tab("agents"); tab("agents"); count(1, "shown twice, it asks once");
        same(elapse(), [], "and nothing waits beside the request");
        askedAgents[0](true, ONE); await settle(); count(1, "an answer asks for nothing at once");
        same(elapse(), [3000], "one timer after the answer"); count(2, "which asks again");
        askedAgents[1](false, "down"); await settle();
        same(elapse(), [3000], "and after a failure"); count(3, "which asks again too");
        askedAgents[2](true, ONE); await settle();
        tab("agents"); count(4, "shown again, it asks at once");
        same(elapse(), [], "in the place of the timer that waited");
        askedAgents[3](true, ONE); await settle();
        tab("plan"); same(elapse(), [3000], "the timer of a view that was left"); count(4, "asks for nothing");
        same(elapse(), [], "and none is set after it");
        tab("agents"); count(5, "shown once more"); tab("plan");
        askedAgents[4](true, NONE); await settle(); elapse(); count(5, "left while it asked");
        same(elapse(), [], "it stops");
        "#,
    );
    let claim = "the Agents view keeps current while it is shown";
    drive_page("", "UTC", true, &drive, claim);
}

/// THE CURRENT RUN OF THE OPEN PROJECT ALONE, in the words `rigger status` prints for a person: from
/// wherever in the project the dash is opened, over a log that also holds an earlier run's agents that
/// never answered and a later run of another project. An agent whose id the earlier run used too says
/// nothing of what was reported, or of the marker that was touched, in that run.
#[test]
fn the_view_says_what_rigger_status_prints_of_the_current_run_of_the_open_project() {
    // (where the dash is opened, the directory that placement makes)
    type Placement = (&'static str, fn(&Path) -> PathBuf);
    let placements: [Placement; 4] = [
        ("the root", Path::to_path_buf),
        ("a subdirectory", subdirectory_of),
        ("a nested worktree", |root| {
            nested_worktree(root, "rigger-wt-agents")
        }),
        ("a relocated worktree", |root| {
            relocated_worktree(root, "rigger-wt-agents")
        }),
    ];
    for (placement, place) in placements {
        let repo = temp_git_project_with_commit();
        let root = &repo.path().canonicalize().unwrap();
        init_event_log(root);
        let (_workdir, scratch) = configure_workdir(root, "");
        let touched = |run: &str, id: &str, ago: u64| {
            let marker = rigger::liveness::marker_path(&scratch, run, id).unwrap();
            plant_marker(&marker, ago);
        };
        let requested = |id: &str, unit: &str| {
            let request = json!({"id": id, "unit": unit, "stage": unit, "prompt": "go"});
            seed_run_events(root, &[(TYPE_SPAWN_REQUESTED, &request.to_string())]);
        };
        seed_owned(root, &one_unanswered_spawn("r1", None));
        requested("old/implementer#0", "old");
        run_rigger_ok(root, &["progress", SPAWN, "did the earlier run's work"]);
        touched("r1", SPAWN, 5);
        let lens = "b/lens:sdet#1";
        seed_owned(root, &one_unanswered_spawn("r2", None));
        requested(lens, "b");
        run_rigger_ok(root, &["progress", lens, "read <b>the diff</b>"]);
        touched("r2", lens, 100);
        another_project_records(root, &one_unanswered_spawn("x1", None));

        let printed = run_rigger_ok(root, &["status"]);
        let lines: Vec<&str> = printed.lines().collect();
        let said: Vec<Value> = (lines.windows(2))
            .filter_map(|pair| {
                let doing = pair[1].trim().strip_prefix("doing: ")?;
                let id = pair[0].trim().split(" [").next().unwrap();
                Some(json!([
                    id,
                    doing.split(" | last store event").next().unwrap()
                ]))
            })
            .collect();
        assert_eq!(said.len(), 2, "status prints both agents: {printed}");

        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(&place(root), state.path());
        let answer = json_at(&served, AGENTS);
        let drive = format!(
            "const REAL = {answer}, SAID = {}, NOTHING = {};",
            json!(said),
            json!(STARTING)
        ) + r#"
            // The two were read moments apart, so an age is held to its words and not its number.
            const aged = function(words){ return words.replace(/\d+s ago/g, "Ns ago"); };
            askedAgents[0](true, REAL); await settle();
            same(groups().map(function(group){ return [group[0], group[2].map(function(row){ return row[1]; })]; }),
              [["b", ["lens:sdet"]], ["a", ["implementer"]]], "each piece and role");
            same(groups().flatMap(function(group){ return group[2]; }).map(function(row){
                return [row[2], aged(row[4] + " (" + row[3] + ") | " + titles()[row[2]])]; }).reverse(),
              SAID.map(function(said){ return [said[0], aged(said[1])]; }), "as rigger status prints them");
            same(SAID.map(function(said){ return aged(said[1]); }), [NOTHING + " (-) | heartbeat -",
              "read <b>the diff</b> (Ns ago) | heartbeat Ns ago outside holds"], "of this run alone");
            "#;
        let claim = format!("the Agents view says what rigger status prints, from {placement}");
        let drive = over_the_answers(&drive);
        drive_page("#/agents", "UTC", true, &drive, &claim);
    }
}
