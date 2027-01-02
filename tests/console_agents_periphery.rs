//! Periphery tests for the Agents view (spec 324): every agent of the current run, by piece, and one. The
//! built binary's dash is asked for the agents beside `rigger status --json` over one store, as a run
//! starts, is held twice and ends, for the state of each agent of a run that used ids of an earlier one,
//! for one agent of such a run, and for each agent of a run the built `rigger` drove; and the served page's
//! own script is run under node, over the stand-in browser of `console_page`, for what a person reads of
//! each agent, which one is selected, what stands in the list's place with none started or a read that
//! failed, when the page asks again, and, in the pane beside the list, the page of the agent selected.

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
    self, SpawnRequest, SpawnResult, META_SPAWN, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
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

/// One agent of an answer: `id`, asked for at [`ASKED_AT`], in the state `state`, and `activity` where it is at work.
fn agent(id: &str, role: &str, state: &str, activity: Option<Value>) -> Value {
    let mut agent = json!({"id": id, "role": role, "state": state, "requested_at": ASKED_AT});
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
/// `pane`, what stands beside the list: null with no agent's page, `unknown`, `["failed", why]`, or each
/// block of the page that shows, top to bottom, as its id and the facts it holds, each as its kind and its
/// words, by record in `agentRecords`, a fact that says nothing was recorded as its kind alone; `when`, a
/// time in the words of the page; `folds`, whether the task and the instructions are open;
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
        const facts = function(e){{ return e.kids.flatMap(function(k){{
          if (k.kids.length) return facts(k);
          const kind = k.className.split(" ").filter(function(word){{ return word !== "hint" && word !== "mono"; }}).join(" ");
          return kind === "" ? [] : [/^none/.test(kind) ? [kind] : [kind, k.textContent]]; }}); }};
        const BLOCKS = __ALL.filter(function(e){{ return e.within === "agents" && /^agent(Id|Stands|Asked|TaskText|InstructionsText|Report|Records|Result)$/.test(e.id); }});
        const pane = function(){{
          if (held("agentPane").hidden) return null;
          const standing = ["agentUnknown", "agentFailed", "agentPage"].filter(function(id){{ return !held(id).hidden; }});
          same(standing.length, 1, "one thing stands in the pane, not " + standing);
          if (standing[0] === "agentUnknown") return "unknown";
          if (standing[0] === "agentFailed") return ["failed", held("agentFailed").textContent];
          return BLOCKS.filter(function(e){{ return !e.hidden; }}).map(function(e){{
            const items = e.id === "agentRecords" && e.kids.find(function(k){{ return k.tagName === "OL"; }});
            return [e.id, items ? items.kids.map(facts) : e.kids.length ? facts(e) : e.textContent]; }}); }};
        const when = function(seconds){{ return new Date(seconds * 1000).toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }}); }};
        const folds = function(){{ return [held("agentTask").open, held("agentInstructions").open]; }};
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
/// criterion its request carries, its role, id and state, and the report of the one at work; and in the
/// pane the page of the one at work and, once it is picked, of the one that ended.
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
    let pages = [working, ended].map(|id| {
        let encoded = id.replace('/', "%2F").replace('#', "%23");
        json_at(&served, &format!("{AGENT}{encoded}"))
    });
    let drive = over_the_answers(&format!(
        r##"
        const [WORKING, ENDED_PAGE] = {};
        askedAgents[0](true, {answer}); await settle();
        same([place(), marked()], [[[["u-a", "crit", [["working", "lens:sdet", "{working}", "-", "{STARTING}"],
          ["done", "implementer", "{ended}", "done"]]]], false, null, true], ["{working}"]], "the built dash's answer");
        const asked = function(page){{ return [["agentAsked", [["when", when(page.requested_at)], ["criterion", "crit"]]],
          ["agentTaskText", [["said", "go"]]], ["agentInstructionsText", [["none"]]]]; }};
        askedAgent[0](true, WORKING); await settle();
        same(pane(), [["agentId", "{working}"], ["agentStands", [["role", "lens:sdet"], ["state", "working"], ["none"]]]]
          .concat(asked(WORKING), [["agentReport", [["none"], ["life", "heartbeat -"]]], ["agentRecords", [["none"]]]]), "the one at work");
        links()[1].click(); await settle(); askedAgent[1](true, ENDED_PAGE); await settle();
        same(pane(), [["agentId", "{ended}"], ["agentStands", [["role", "implementer"], ["state", "done"], ["ran", "ran " + ENDED_PAGE.result.ran_s + "s"]]]]
          .concat(asked(ENDED_PAGE), [["agentRecords", [["none"]]], ["agentResult", [["said", "done"], ["none"], ["none"]]]]), "the one that ended");
        "##,
        json!(pages)
    ));
    let claim = "the Agents view reads the built dash's answer";
    drive_page("#/agents", "UTC", true, &drive, claim);
}

/// WHAT A PERSON READS OF THE BUILT DASH'S PAGES, of agents that ended each in its own way: GIVEN a run whose
/// builder recorded two findings and a decision and ended with its usage, whose next builder's launch continued
/// a session, with a later turn that has no launch, and whose two judges failed and were stopped for silence,
/// WHEN the slider is stepped back and each agent's address is opened at that moment, THEN the page asks the
/// address the dash answers that agent at, and the pane shows each part of its answer as it stands now; AND
/// moving the slider neither asks again nor changes the pane.
#[test]
fn the_pane_reads_the_built_dashs_pages_whatever_moment_the_slider_is_at() {
    let project = temp_rigger_project();
    let root = project.path();
    init_event_log(root);
    start_run(root, "r1", "specs/x.md");
    let (built, resumed, turn) = (
        "a/implementer#0",
        "a/implementer#1",
        "a/implementer#1~turn2",
    );
    let (failed, silent) = ("a/adversary#0", "a/lens:sdet#0");
    let ids = [built, resumed, turn, failed, silent];
    for id in ids {
        let request = json!({"id": id, "unit": "a", "stage": "a", "prompt": "go", "title": "crit"});
        seed_run_events(root, &[(TYPE_SPAWN_REQUESTED, &request.to_string())]);
    }
    let by_builder = |type_: &str, body: Value| ev_value(type_, body).with_meta(META_SPAWN, built);
    append_whole_events(
        root,
        &[
            by_builder(
                "ReviewFinding",
                json!({"id": "f-1", "about": ["src/x.rs:12", "b.rs"], "file": "c.rs", "summary": "<i>off</i>"}),
            ),
            by_builder(
                TYPE_DECISION_MADE,
                json!({"id": "d-1", "summary": "one list"}),
            ),
            by_builder("ReviewFinding", json!({"id": "f-2", "summary": "no file"})),
        ],
    );
    record_launch(
        root,
        "r1",
        &SpawnLaunched {
            spawn: resumed.to_string(),
            session_id: "s-2".to_string(),
            resumed_from: Some("s-1".to_string()),
            ..Default::default()
        },
    );
    let usage = json!({"input": 1, "output": 20, "cache_creation": 300, "cache_read": 4000});
    for result in [
        SpawnResult::ok(built, "<b>built</b>\n\nall of it")
            .with_meta(json!({"usage": usage, "turns": 7})),
        SpawnResult::ok(resumed, ""),
        SpawnResult::ok(turn, "answered"),
        SpawnResult::failed(failed, "the host's <b>error</b>"),
        SpawnResult::liveness_fault(silent, "silent for 600s", "infra"),
    ] {
        let result = serde_json::to_string(&result).unwrap();
        seed_run_events(root, &[(TYPE_SPAWN_RESULT, &result)]);
    }

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let list = json_at(&served, AGENTS);
    let none = json!([["agentRecords", [["none"]]]]);
    let ended = |records: &Value, result: Value| {
        let mut blocks = records.as_array().unwrap().clone();
        blocks.push(json!(["agentResult", result]));
        json!(blocks)
    };
    // (the agent, its state, its tokens in the header, what it was asked beside when and the criterion, and
    // the blocks that follow its instructions, a record's time left out)
    let recorded = json!([[
        "agentRecords",
        [
            [
                ["kind", "finding"],
                ["id", "f-1"],
                ["at", "src/x.rs:12"],
                ["at", "b.rs"],
                ["at", "c.rs"],
                ["said", "<i>off</i>"]
            ],
            [["kind", "decision"], ["id", "d-1"], ["said", "one list"]],
            [
                ["kind", "finding"],
                ["id", "f-2"],
                ["none"],
                ["said", "no file"]
            ],
        ]
    ]]);
    let rows = [
        (
            built,
            "done",
            json!([["tokens", "4321 tokens"]]),
            json!([]),
            ended(
                &recorded,
                json!([
                    ["said", "<b>built</b>\n\nall of it"],
                    ["tokens", "4321 tokens"],
                    ["turns", "7 turns"]
                ]),
            ),
        ),
        (
            resumed,
            "done",
            json!([]),
            json!([["none sent"]]),
            ended(&none, json!([["none"], ["none"], ["none"]])),
        ),
        (
            turn,
            "done",
            json!([]),
            json!([]),
            ended(
                &json!([["agentRecords", [["none elsewhere"]]]]),
                json!([["said", "answered"], ["none"], ["none"]]),
            ),
        ),
        (
            failed,
            "failed",
            json!([]),
            json!([]),
            ended(
                &none,
                json!([
                    ["said error", "the host's <b>error</b>"],
                    ["none"],
                    ["none"]
                ]),
            ),
        ),
        (
            silent,
            "silent",
            json!([]),
            json!([]),
            ended(
                &none,
                json!([["said stopped", "silent for 600s"], ["none"], ["none"]]),
            ),
        ),
    ];
    let rows: Vec<Value> = (rows.into_iter())
        .map(|(id, state, tokens, sent, after)| {
            // As a page encodes an id: the dash answers 200 at this very address.
            let encoded = (id.replace('/', "%2F").replace('#', "%23")).replace(':', "%3A");
            let url = format!("{AGENT}{encoded}");
            json!([url, json_at(&served, &url), state, tokens, sent, after])
        })
        .collect();
    let drive = over_the_answers(&format!(
        r##"
        await settle(); slide(1); tab("agents"); askedAgents[0](true, {list}); await settle();
        cursor("event 1/5 . replay", "premise: stepped back");
        const untimed = function(block){{ return block[0] !== "agentRecords" || !Array.isArray(block[1][0][0]) ? block
          : [block[0], block[1].map(function(record){{ return record.slice(1); }})]; }};
        for (const [url, page, state, tokens, sent, after] of {rows}) {{
          location.hash = "#/agents/" + page.id + "?at=1"; await settle();
          same(askedAgent.at(-1).url, url, "asked at the address the dash answers");
          askedAgent.at(-1)(true, page); await settle();
          const stands = pane();
          same(stands.slice(0, 5).concat(stands.slice(5).map(untimed)), [["agentId", page.id],
            ["agentStands", [["role", page.role], ["state", state], ["ran", "ran " + page.result.ran_s + "s"]].concat(tokens)],
            ["agentAsked", [["when", when(page.requested_at)], ["criterion", "crit"]].concat(sent)],
            ["agentTaskText", [["said", "go"]]], ["agentInstructionsText", [["none"]]]].concat(after), page.id);
          same([marked(), location.hash], [[page.id], "#/agents/" + page.id + "?at=1"], "its row is marked, at that moment");
          const asks = askedAgent.length;
          slide(0); await settle(); slide(1); await settle();
          same([askedAgent.length, pane()], [asks, stands], "moving the slider changes nothing of it");
        }}
        "##,
        rows = json!(rows)
    ));
    let claim = "the pane reads the built dash's pages at any moment";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// The page `/api/console/agent` answers of the agent `id`, asked for 10 seconds into 2026, in the state
/// `state`, which holds nothing but what it was asked, with each part of `but` in its place.
fn page_of(id: &str, state: &str, but: Value) -> Value {
    let (unit, role) = (spawn::unit_of(id), spawn::spawn_role(id));
    let mut page = json!({
        "id": id, "unit": unit, "role": role, "criterion": "It <b>works</b>", "task": "do <b>it</b>\n\nall of it",
        "instructions": "you are <i>one</i>", "requested_at": ASKED_AT, "state": state, "resumed": false,
        "session_of_another": false, "records": [], "result": null, "activity": null,
    });
    let parts = but.as_object().unwrap().clone();
    page.as_object_mut().unwrap().extend(parts);
    page
}

/// The moment each [`agent`] and each [`page_of`] was asked for, in Unix seconds.
const ASKED_AT: u64 = 1_767_225_610;

/// A result of an agent as its page holds it.
fn outcome(
    ran_s: Option<u64>,
    output: &str,
    error: &str,
    [tokens, turns]: [Option<u64>; 2],
) -> Value {
    json!({"ran_s": ran_s, "output": output, "error": error, "tokens": tokens, "turns": turns})
}

/// WHAT THE PANE HOLDS of one agent, top to bottom: who it is, its state with how long it ran or how long
/// ago it last reported, and its tokens where some are recorded; when it was asked, for which criterion, and
/// whether it was also sent what no record holds; its task and its instructions whole; what it last
/// reported, while at work alone; its findings and decisions in record order; and, of one not at work, its
/// output or why it ended, its tokens and its turns. Each is text, whatever markup it holds, and each that
/// the record does not hold says so, and where another agent's page has it, that.
#[test]
fn the_pane_shows_each_part_of_the_agent_the_address_names() {
    let at = |seconds: u64| ASKED_AT + seconds;
    let activity = |more: Value| {
        let mut activity = json!({"id": "a", "unit": "a", "stage": "build"});
        (activity.as_object_mut().unwrap()).extend(more.as_object().unwrap().clone());
        json!({ "activity": activity })
    };
    // (the agent's page, what follows its role in the header, what it was asked beside when and the
    // criterion, and the blocks that follow its instructions)
    let rows = [
        (
            page_of(
                "a/implementer#0",
                "done",
                json!({
                    "records": [
                        {"kind": "finding", "at": at(60), "id": "f-1", "locations": ["src/x.rs:12", "b.rs"], "words": "<i>off</i>"},
                        {"kind": "decision", "at": at(120), "id": "d-1", "words": "one\nlist"},
                        {"kind": "finding", "at": at(180), "id": "f-2", "locations": [], "words": ""},
                        {"kind": "decision", "at": at(240), "id": "", "words": "no id"},
                    ],
                    "result": outcome(Some(30), "<b>built</b>\n\nall of it", "", [Some(4321), Some(7)]),
                }),
            ),
            json!([
                ["state", "done"],
                ["ran", "ran 30s"],
                ["tokens", "4321 tokens"]
            ]),
            json!([]),
            json!([
                [
                    "agentRecords",
                    [
                        [
                            ["when", at(60)],
                            ["kind", "finding"],
                            ["id", "f-1"],
                            ["at", "src/x.rs:12"],
                            ["at", "b.rs"],
                            ["said", "<i>off</i>"]
                        ],
                        [
                            ["when", at(120)],
                            ["kind", "decision"],
                            ["id", "d-1"],
                            ["said", "one\nlist"]
                        ],
                        [
                            ["when", at(180)],
                            ["kind", "finding"],
                            ["id", "f-2"],
                            ["none"],
                            ["none"]
                        ],
                        [
                            ["when", at(240)],
                            ["kind", "decision"],
                            ["none"],
                            ["said", "no id"]
                        ],
                    ]
                ],
                [
                    "agentResult",
                    [
                        ["said", "<b>built</b>\n\nall of it"],
                        ["tokens", "4321 tokens"],
                        ["turns", "7 turns"]
                    ]
                ],
            ]),
        ),
        (
            page_of(
                "a/lens:sdet#0",
                "working",
                activity(
                    json!({"latest_activity": "ran <b>the tests</b>", "activity_age_s": 45, "liveness_age_s": 15}),
                ),
            ),
            json!([["state", "working"], ["reported", "last reported 45s ago"]]),
            json!([]),
            json!([
                [
                    "agentReport",
                    [
                        ["said", "ran <b>the tests</b>"],
                        ["reported", "45s ago"],
                        ["life", "heartbeat 15s ago outside holds"]
                    ]
                ],
                ["agentRecords", [["none"]]],
            ]),
        ),
        (
            page_of(
                "a/judge#0",
                "working",
                activity(json!({"latest_activity": STARTING})),
            ),
            json!([["state", "working"], ["none"]]),
            json!([]),
            json!([
                ["agentReport", [["none"], ["life", "heartbeat -"]]],
                ["agentRecords", [["none"]]]
            ]),
        ),
        (
            page_of(
                "a/adversary#0",
                "failed",
                json!({"result": outcome(Some(5), "", "the host's <b>error</b>", [None; 2])}),
            ),
            json!([["state", "failed"], ["ran", "ran 5s"]]),
            json!([]),
            json!([
                ["agentRecords", [["none"]]],
                [
                    "agentResult",
                    [
                        ["said error", "the host's <b>error</b>"],
                        ["none"],
                        ["none"]
                    ]
                ],
            ]),
        ),
        (
            page_of(
                "b/implementer#0",
                "silent",
                json!({"result": outcome(None, "", "silent for 600s", [None, Some(1)])}),
            ),
            json!([["state", "silent"], ["none"]]),
            json!([]),
            json!([
                ["agentRecords", [["none"]]],
                [
                    "agentResult",
                    [
                        ["said stopped", "silent for 600s"],
                        ["none"],
                        ["turns", "1 turn"]
                    ]
                ],
            ]),
        ),
        (
            page_of(
                "b/implementer#1",
                "done",
                json!({"resumed": true, "result": outcome(Some(0), " \n", "", [Some(0); 2])}),
            ),
            json!([["state", "done"], ["ran", "ran 0s"], ["tokens", "0 tokens"]]),
            json!([["none sent"]]),
            json!([
                ["agentRecords", [["none"]]],
                [
                    "agentResult",
                    [["none"], ["tokens", "0 tokens"], ["turns", "0 turns"]]
                ],
            ]),
        ),
        (
            page_of(
                "b/implementer#1~turn2",
                "done",
                json!({"session_of_another": true, "result": outcome(Some(5), "answered", "", [None; 2])}),
            ),
            json!([["state", "done"], ["ran", "ran 5s"]]),
            json!([]),
            json!([
                ["agentRecords", [["none elsewhere"]]],
                ["agentResult", [["said", "answered"], ["none"], ["none"]]],
            ]),
        ),
        (
            page_of("b/implementer#1~turn3", "working", {
                let mut but = activity(json!({"latest_activity": STARTING, "liveness_age_s": 0}));
                but["session_of_another"] = json!(true);
                but
            }),
            json!([["state", "working"], ["none"]]),
            json!([]),
            json!([
                [
                    "agentReport",
                    [
                        ["none elsewhere"],
                        ["life", "heartbeat 0s ago outside holds"]
                    ]
                ],
                ["agentRecords", [["none elsewhere"]]],
            ]),
        ),
        (
            page_of("c/implementer#0", "no-result", json!({})),
            json!([["state", "no result"]]),
            json!([]),
            json!([["agentRecords", [["none"]]], ["agentResult", [["none"]]]]),
        ),
    ];
    let rows = json!(rows);
    let drive = over_the_answers(&format!(
        r##"
        const timed = function(said){{ return Array.isArray(said) ? said[0] === "when" ? ["when", when(said[1])] : said.map(timed) : said; }};
        for (const [n, [page, stands, sent, after]] of {rows}.entries()) {{
          location.hash = "#/agents/" + page.id; await settle();
          same([pane(), askedAgent.length], [null, n + 1], page.id + " is asked for at once, and nothing of another stands");
          same(askedAgent[n].url, "/api/console/agent?id=" + page.id.replace("/", "%2F").replace("#", "%23").replace(":", "%3A"), "by its id");
          askedAgent[n](true, page); await settle();
          same(pane(), [["agentId", page.id], ["agentStands", [["role", page.role]].concat(stands)],
            ["agentAsked", [["when", when({ASKED_AT})], ["criterion", page.criterion]].concat(sent)],
            ["agentTaskText", [["said", page.task]]], ["agentInstructionsText", [["said", page.instructions]]]].concat(timed(after)), page.id);
          same(folds(), [true, false], "the task open and the instructions closed");
        }}
        location.hash = "#/agents/d/judge#0"; await settle();
        askedAgent.at(-1)(true, Object.assign({bare}, {{ criterion: "", task: "", instructions: "" }})); await settle();
        same(pane().slice(2, 5), [["agentAsked", [["when", when({ASKED_AT})]]], ["agentTaskText", [["none"]]], ["agentInstructionsText", [["none"]]]],
          "a request that carries none of them");
        "##,
        bare = page_of("d/judge#0", "no-result", json!({})),
    ));
    let claim = "the pane shows each part of one agent's page";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// WHEN THE PANE ASKS: as an agent is selected, by the page or by a person; again with each answer of the
/// list while that agent is at work, one request at a time, and with a list that cannot be read too; once
/// more when the list has it in another state, when its result, its state and its tokens show; and not after
/// that, nor while the view is hidden. What a person opened or closed stays so from one answer to the next,
/// and another agent's page opens as it was first. An answer of an agent no longer selected is dropped.
#[test]
fn the_pane_keeps_the_agent_current_while_it_is_at_work_and_once_as_it_ends() {
    let id = "a/implementer#0";
    let report = json!({"activity": {"latest_activity": "ran the tests", "activity_age_s": 3, "liveness_age_s": 1}});
    let working = page_of(id, "working", report);
    let result = outcome(Some(30), "built", "", [Some(4321), Some(7)]);
    let ended = page_of(id, "done", json!({ "result": result }));
    let other = page_of(
        "plan/planner#0",
        "failed",
        json!({"result": outcome(Some(1), "", "why", [None; 2])}),
    );
    let drive = over_the_answers(&format!(
        r##"
        const WORKING = {working}, DONE = {ended}, OTHER = {other};
        let lists = 0, pages = 0;
        const list = async function(given){{ elapse(); askedAgents[lists++](given !== null, given || "down"); await settle(); }};
        const answer = async function(given){{ askedAgent[pages++](true, given); await settle(); }};
        const asks = function(want, what){{ same(askedAgent.length, want, what); }};
        const shown = function(){{ return pane().map(function(block){{ return block[0]; }}); }};
        const stands = function(){{ return pane()[1][1].map(function(fact){{ return fact[1]; }}); }};
        const START = ["agentId", "agentStands", "agentAsked", "agentTaskText", "agentInstructionsText"];
        await settle(); asks(0, "nothing is selected before the list is there"); same(pane(), null, "and nothing stands");
        await list(ONE); asks(1, "as the view selects one");
        same(askedAgent[0].url, "/api/console/agent?id=a%2Fimplementer%230", "by its id");
        await list(ONE); asks(1, "one request at a time");
        await answer(WORKING); asks(1, "its answer asks for nothing");
        same([shown(), stands()], [START.concat("agentReport", "agentRecords"), ["implementer", "working", "last reported 3s ago"]], "at work");
        await list(ONE); asks(2, "with the list's answer while it is at work");
        held("agentInstructions").open = true; held("agentTask").open = false;
        await answer(Object.assign({{}}, WORKING, {{ activity: Object.assign({{}}, WORKING.activity, {{ activity_age_s: 6 }}) }}));
        same([folds(), stands()[2]], [[false, true], "last reported 6s ago"], "a second answer leaves the folds");
        await list(null); asks(3, "and with a list that could not be read"); await answer(WORKING);
        await list(ONE); asks(4, "and the next");
        await list(ENDED); asks(4, "which is still awaited as it ends"); await answer(WORKING);
        await list(ENDED); asks(5, "once more now that it ended"); await answer(DONE);
        same([shown(), stands(), pane().at(-1)[1], folds()], [START.concat("agentRecords", "agentResult"),
          ["implementer", "done", "ran 30s", "4321 tokens"], [["said", "built"], ["tokens", "4321 tokens"], ["turns", "7 turns"]], [false, true]], "its end");
        await list(ENDED); await list(ENDED); await list(null); asks(5, "and no more");
        await list(MANY); asks(6, "another is chosen where the run has it no more");
        links()[5].click(); await settle(); asks(7, "a person picks one");
        same([location.hash, pane()], ["#/agents/plan/planner#0", null], "whose page is awaited");
        await answer(WORKING); same(pane(), null, "an answer of the one before is dropped");
        await answer(OTHER); same([pane()[0][1], folds()], ["plan/planner#0", [true, false]], "it opens as the first did");
        links()[4].click(); await settle(); asks(8, "one at work"); tab("plan");
        await answer(Object.assign({{}}, WORKING, {{ id: "plan/planner#1" }}));
        elapse(); tab("agents"); tab("plan"); await settle();
        const before = askedAgent.length;
        await list(MANY); asks(before, "a hidden view asks for no page");
        "##
    ));
    let claim = "the pane keeps current while its agent is at work";
    drive_page("#/agents", "UTC", true, &drive, claim);
}

/// AN AGENT THAT ENDED IS STILL THE PRESENT ONE: opened again after another view, it is asked for again, since
/// what a later turn of its session recorded is on its page; and where its id was asked for again and ended
/// the same way while the page did not ask, as while a new run started, the list's answer has its page asked
/// for once more, whether or not the view was left. The folds a person set stay, and with no newer request
/// nothing more is asked.
#[test]
fn the_pane_shows_the_latest_request_of_an_agent_that_ended() {
    let page = |words: &str| {
        let result = outcome(Some(1), words, "", [None; 2]);
        page_of("a/implementer#0", "done", json!({ "result": result }))
    };
    let pages = ["first", "later turn", "second", "third"].map(page);
    let drive = over_the_answers(&format!(
        r##"
        const PAGES = {}, HASH = "#/agents/a/implementer#0";
        // The list and the page of the agent, its request made that many seconds later.
        const listed = function(after){{ const list = JSON.parse(JSON.stringify(ENDED));
          list.pieces[0].agents[0].requested_at += after; return list; }};
        const list = async function(after){{ elapse(); askedAgents.at(-1)(true, listed(after)); await settle(); }};
        const answer = async function(n, after){{
          askedAgent[n](true, Object.assign({{}}, PAGES[n], {{ requested_at: PAGES[n].requested_at + after }})); await settle(); }};
        const stands = function(){{ return [askedAgent.length, pane().at(-1)[1][0][1], folds()]; }};
        await settle(); await answer(0, 0); await list(0);
        held("agentTask").open = false; held("agentInstructions").open = true;
        same(stands(), [1, "first", [false, true]], "premise: it ended");
        tab("plan"); await settle(); location.hash = HASH; await settle();
        same(stands(), [2, "first", [false, true]], "opened again it is asked for, and what stood stands until then");
        await answer(1, 0); await list(0); await list(0);
        same(stands(), [2, "later turn", [false, true]], "once");
        await list(9000); same(askedAgent.length, 3, "asked for again and ended the same way");
        await answer(2, 9000); await list(9000); await list(9000);
        same(stands(), [3, "second", [false, true]], "once, with the view never left");
        tab("plan"); await settle(); location.hash = HASH; await settle();
        await list(18000); await answer(3, 18000); await list(18000); await list(18000);
        same(stands(), [4, "third", [false, true]], "and once where the view was left");
        "##,
        json!(pages)
    ));
    let claim = "the pane shows the latest request of its agent";
    drive_page("#/agents/a/implementer#0", "UTC", true, &drive, claim);
}

/// WITH THE VIEW LEFT OR OPENED ANEW: an answer of the list that comes once the view is hidden asks for no
/// page, though the agent open is at work; and where the view is opened anew with no agent in its address, so
/// that none is selected until the list answers, a page or a failure still awaited from before draws nothing.
#[test]
fn the_pane_asks_nothing_while_hidden_and_shows_nothing_with_no_agent_selected() {
    let report = json!({"activity": {"latest_activity": "ran the tests", "activity_age_s": 3}});
    let working = page_of("a/implementer#0", "working", report);
    let drive = over_the_answers(&format!(
        r##"
        const list = async function(){{ askedAgents.at(-1)(true, ONE); await settle(); }};
        const asks = function(want, what){{ same(askedAgent.length, want, what); }};
        await list(); askedAgent[0](true, {working}); await settle();
        same(pane()[0], ["agentId", "a/implementer#0"], "premise: one at work is open");
        elapse(); tab("plan"); await list(); asks(1, "a hidden view");
        tab("agents"); await settle(); same(pane(), null, "opened anew");
        await list(); asks(2, "as the list answers");
        for (const [n, act] of [[1, function(ask){{ ask(true, {working}); }}], [2, function(ask){{ ask(false, "down"); }}]]) {{
          tab("agents"); act(askedAgent[n]); await settle();
          same(pane(), null, "what was awaited from before");
          await list(); asks(n + 2, "and the page is asked for anew");
        }}
        askedAgent[3](true, {working}); await settle();
        same(pane()[0], ["agentId", "a/implementer#0"], "which shows");
        "##
    ));
    let claim = "the pane shows nothing with no agent selected";
    drive_page("#/agents", "UTC", true, &drive, claim);
}

/// IN THE PAGE'S PLACE: a read that is refused or lost says why, the list stands, and the next good answer
/// takes its place, of an agent that ended too; an id the run does not have says that no such agent is in
/// this run, the list stands, and nothing asks for it again until the list holds it. Opened by its address,
/// an agent that ended is asked for once, before the list is there.
#[test]
fn the_pane_says_why_it_cannot_show_an_agent_and_keeps_the_list() {
    let id = "a/implementer#0";
    let ended = page_of(
        id,
        "done",
        json!({"result": outcome(Some(1), "built", "", [None; 2])}),
    );
    let drive = over_the_answers(&format!(
        r##"
        const DONE = {ended}, GROUPS = [["a", "It <b>works</b>", [["done", "implementer", "{id}", "done"]]]];
        let lists = 0, pages = 0;
        const list = async function(given){{ elapse(); askedAgents[lists++](true, given); await settle(); }};
        const next = async function(act){{ act(askedAgent[pages++]); await settle(); }};
        const good = function(ask){{ ask(true, DONE); }};
        const isOf = function(id){{ same([pane()[0], groups()], [["agentId", id], GROUPS], "the page beside the list"); }};
        await settle(); same(askedAgent.length, 1, "at once, by the address");
        await list(ENDED); await next(good); isOf("{id}");
        await list(ENDED); same(askedAgent.length, 1, "once, as it had ended");
        location.hash = "#/agents/x/y#0"; await settle();
        for (const [why, act] of [["dash: <b>why</b>", function(ask){{ ask(false, "dash: <b>why</b>"); }}],
            ["Failed to fetch", function(ask){{ ask.lost("Failed to fetch"); }}]]) {{
          await next(act);
          same([pane()[0], pane()[1].endsWith(why), groups()], ["failed", true, GROUPS], why);
          await list(ENDED); same(askedAgent.length, pages + 1, "asked again with the list");
        }}
        await next(function(ask){{ ask(false, "no request", 404); }});
        same([pane(), groups(), marked()], ["unknown", GROUPS, []], "an id the run does not have");
        await list(ENDED); await list(ENDED); same(askedAgent.length, pages, "is not asked for again");
        location.hash = "#/agents/{id}"; await settle(); await next(function(ask){{ ask(false, "down"); }});
        await list(ENDED); await next(good); isOf("{id}");
        await list(ENDED); same(askedAgent.length, pages, "and then no more");
        same(failures("agents").filter(function(said){{ return said.startsWith("This view failed"); }}), [], "no act failed");
        "##
    ));
    for boots in [true, false] {
        let claim = format!("the pane says what stands, its core loading: {boots}");
        drive_page(&format!("#/agents/{id}"), "UTC", boots, &drive, &claim);
    }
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
