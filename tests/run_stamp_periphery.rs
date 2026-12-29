//! Periphery for spec 215, criterion 1 (WHOSE A RECORD IS): drives `rigger run` through the real
//! compiled binary and reads, off the run's log and its progress store, what each record says of the
//! run it belongs to, the clone that started that run and the orchestrator whose it is. The agents
//! of the driven runs record through the surfaces an agent has (`rigger emit`, `hold`, `release`,
//! `progress`, the tell hook), in the trees the run gives them, which are never the clone's own.
//!
//! NOT OWNED HERE: a critique's records (`tests/spec_critique_periphery.rs`).

use crate::common;
use common::cli::{
    a_run_ended_mid_unit, clone_at, emit_unit_proposed, handed_over, init_event_log,
    progress_events, read_run_events, release_the_unit, run_on_arms, run_on_arms_beside_with,
    run_rigger_envs_ok, seed_on_the_run, stamps, temp_store_project, this_host, widget_unit,
    write_spec_project, write_workflow_fixture, ISOLATED_WORKER, ORCHESTRATOR,
    REVIEWLESS_GIT_UNIT_WORKFLOW, STAMPS,
};
use common::fixtures::{commit_definitions, temp_git_project_with_commit, WIDGET_CRITERION};
use common::mcp::McpSession;

use std::path::Path;

use rigger::eventstore::Event;
use rigger::run::{META_RUN_ID, TYPE_RUN_STARTED};
use serde_json::json;

const SPEC: &str = "specs/x.md";

/// The id of the first run on `root`'s log.
fn first_run(events: &[Event]) -> String {
    let start = events.iter().find(|e| e.type_ == TYPE_RUN_STARTED);
    start.unwrap().meta[META_RUN_ID].clone()
}

/// Assert every one of `events` is of `run`, of the clone at `root` and of `orchestrator`.
fn assert_all_are_of(events: &[Event], run: &str, root: &Path, orchestrator: &str, case: &str) {
    let (clone, host) = (clone_at(root).0, this_host());
    for event in events {
        assert_eq!(
            stamps(event),
            [Some(run), Some(&clone), Some(&host), Some(orchestrator)],
            "{case}: the {} {}",
            event.type_,
            String::from_utf8_lossy(&event.data)
        );
    }
}

const WORKFLOW: &str = r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
stages:
  plan:
    agent: planner
    produces: dag
  implement:
    needs: [plan]
    agent: worker
    strategy: fan-out
    gates: [ok]
    on_pass: merge
    review: { adjudicator: judge }
"#;

/// EVERYTHING A RUN APPENDS: given an orchestrator that named itself, one that named itself with
/// nothing and one that did not, when a run is driven whose planner proposes a piece, whose builder
/// records a decision and its progress, holds the run, releases it and is told what the operator
/// recorded, and whose judge records a finding and holds the run its landing then releases, then
/// every record of the run, on its log and on its progress store, names the run, the clone's full
/// path, this host and the orchestrator: the name it gave, else the clone's directory name.
#[test]
fn everything_a_run_appends_says_its_run_its_clone_and_its_orchestrator() {
    let planner =
        "---\nid: planner\nmodel: sonnet\ntools: [Read]\nisolation: none\n---\nPlan it.\n";
    let judge = "---\nid: judge\nmodel: sonnet\ntools: [Read]\n---\nJudge it.\n";
    let agents = [
        ("planner", planner),
        ("worker", ISOLATED_WORKER),
        ("judge", judge),
    ];
    let bin = common::rigger_bin();
    let arms = format!(
        r#"  *"Plan it."*)
{propose}    echo '{done}' ;;
  *"Do the unit."*)
    {{
        '{bin}' emit DecisionMade '{{"id":"d-1","summary":"chose","governs":["work.rs"]}}'
        '{bin}' progress "$RIGGER_SPAWN" "did a thing"
        '{bin}' hold --reason "look"
        '{bin}' release
        env -u RIGGER_SPAWN '{bin}' emit DecisionMade '{{"id":"d-op","summary":"a rule","governs":["{SPEC}"]}}'
        printf '%s' '{{"tool_name":"Read","tool_input":{{}}}}' | '{bin}' hook tell
    }} >&2 || exit 1
    echo "pub fn work() {{}}" > work.rs
    echo '{done}' ;;
  *"Judge it."*)
    '{bin}' emit ReviewFinding '{{"id":"f-1","by":"judge","summary":"fine","about":["work.rs"]}}' >&2 || exit 1
    '{bin}' hold --reason "wait" >&2 || exit 1
    echo '{{"verdict":"approve"}}' ;;
"#,
        propose = emit_unit_proposed(&widget_unit("worker")),
        done = handed_over("done"),
        bin = bin.display(),
    );
    let named: [(&str, Option<&str>, Option<&str>); 3] = [
        ("a named orchestrator", Some("engine"), Some("engine")),
        ("an empty name", Some(""), None),
        ("no name", None, None),
    ];
    for (case, given, expected) in named {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        let spec = format!("# X\n\n## Done when\n\n- [ ] {WIDGET_CRITERION}\n");
        write_spec_project(root, &agents, WORKFLOW, SPEC, &spec);
        commit_definitions(root);
        init_event_log(root);
        let scratch = tempfile::tempdir().unwrap();
        let envs: Vec<(&str, &str)> = given.map(|name| (ORCHESTRATOR, name)).into_iter().collect();
        let (out, err, ok, _fake) =
            run_on_arms_beside_with(root, &["run", SPEC], &envs, scratch.path(), &arms, |_| {});
        assert!(ok, "{case}: the run lands; stderr:\n{err}\nstdout:\n{out}");

        let directory = clone_at(root).1;
        let orchestrator = expected.unwrap_or(&directory);
        let events = read_run_events(root);
        let run = first_run(&events);
        assert_all_are_of(&events, &run, root, orchestrator, case);
        assert_all_are_of(&progress_events(root), &run, root, orchestrator, case);

        // Each kind of record an agent, a hook or the host leaves is among them, and as often.
        let counted = |type_: &str| events.iter().filter(|e| e.type_ == type_).count();
        let recorded = [
            ("RunStarted", 1),
            ("UnitProposed", 1),
            ("ReviewFinding", 1),
            ("RunHeld", 2),
            ("RunReleased", 2),
            ("SpawnResult", 3),
        ];
        for (type_, times) in recorded {
            assert_eq!(counted(type_), times, "{case}: the {type_} records");
        }
        let told = events.iter().filter(|e| e.type_ == "DecisionMade").count();
        assert_eq!(told, 3, "{case}: the decision, the rule and its telling");
    }
}

/// AN AGENT'S RECORDS NAME ITS OWN RUN: given a run of this clone at work on a record on which a
/// second clone has since started its own, when an agent of the first run records a decision, a
/// finding, a proposed piece, its result, its progress and a failed stop, by each surface it has,
/// then each names the first run, its clone, its host and its orchestrator, none the newest run's.
#[test]
fn an_agents_records_name_the_run_it_was_launched_for_and_not_the_newest() {
    let spawn = "u1/implementer#0";
    let handed = [
        ("RIGGER_SPAWN", spawn),
        ("RIGGER_RUN", "run-a"),
        ("RIGGER_CLONE", "/work/a"),
        ("RIGGER_HOST", "host-a"),
        (ORCHESTRATOR, "engine"),
    ];
    let of_a = [
        Some("run-a"),
        Some("/work/a"),
        Some("host-a"),
        Some("engine"),
    ];
    let dir = temp_store_project();
    let root = dir.path();
    let request = json!({"id": spawn, "unit": "u1", "stage": "u1", "prompt": "p"});
    for (run, clone, host, name) in [
        ("run-a", "/work/a", "host-a", "engine"),
        ("run-b", "/work/b", "host-b", "console"),
    ] {
        for (type_, body) in [
            (TYPE_RUN_STARTED, json!({"run": run, "criteria": [run]})),
            ("SpawnRequested", request.clone()),
        ] {
            let mut event = Event::new(type_, body.to_string().into_bytes());
            for (key, value) in STAMPS.into_iter().zip([run, clone, host, name]) {
                event = event.with_meta(key, value);
            }
            seed_on_the_run(root, event);
        }
    }

    let newest = || read_run_events(root).pop().unwrap();
    let recorded: [(&str, &[&str]); 4] = [
        (
            "DecisionMade",
            &["emit", "DecisionMade", r#"{"id":"d-1","summary":"chose"}"#],
        ),
        (
            "ReviewFinding",
            &[
                "emit",
                "ReviewFinding",
                r#"{"id":"f-1","by":"a","summary":"s","about":["a.rs"]}"#,
            ],
        ),
        (
            "UnitProposed",
            &[
                "emit",
                "UnitProposed",
                r#"{"id":"u2","agent":"w","criterion":"c"}"#,
            ],
        ),
        ("SpawnResult", &["result", spawn, "done"]),
    ];
    for (type_, argv) in recorded {
        run_rigger_envs_ok(root, argv, &handed);
        let event = newest();
        assert_eq!((&*event.type_, stamps(&event)), (type_, of_a), "{argv:?}");
    }

    let mut server = McpSession::from_command(common::cli::rigger_command(
        root,
        &["mcp", "--spawn", spawn],
        &handed,
        root,
    ));
    let decision = json!({"id": "d-2", "summary": "by the tool"});
    let calls = [
        (
            "rigger_emit",
            json!({"type": "DecisionMade", "data": decision}),
        ),
        ("rigger_progress", json!({"activity": "by the tool"})),
    ];
    for (tool, arguments) in calls {
        let answer = server.call("tools/call", json!({"name": tool, "arguments": arguments}));
        assert!(answer.get("error").is_none(), "{tool}: {answer}");
    }
    drop(server);
    let event = newest();
    assert_eq!(event.decode::<serde_json::Value>().unwrap(), decision);
    assert_eq!(stamps(&event), of_a, "the tool's emit");

    run_rigger_envs_ok(root, &["progress", spawn, "by the command"], &handed);
    let stop = [
        "hook",
        "stop-failure",
        "--spawn",
        spawn,
        "--class",
        "rate_limit",
    ];
    run_rigger_envs_ok(root, &stop, &handed);
    let progress = progress_events(root);
    let left: Vec<_> = (progress.iter()).map(|e| (&*e.type_, stamps(e))).collect();
    assert_eq!(
        left,
        [
            ("SpawnProgress", of_a),
            ("SpawnProgress", of_a),
            ("StopFailure", of_a)
        ],
        "the tool's progress, the command's and the hook's"
    );
}

/// A RUN STAYS ITS ORCHESTRATOR'S: given a run a named orchestrator started, whose driver was
/// interrupted, when the clone resumes it from a shell that names no orchestrator, then every
/// record of the resumed run still names the one that started it.
#[test]
fn a_resumed_run_keeps_the_orchestrator_that_started_it() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_workflow_fixture(root, &REVIEWLESS_GIT_UNIT_WORKFLOW);
    let scratch = tempfile::tempdir().unwrap();
    let named = [(ORCHESTRATOR, "engine")];
    let ended = a_run_ended_mid_unit(root, scratch.path(), &named, |driver| {
        assert!(
            common::interrupt_pid(driver.id()),
            "the interrupt reaches the driver"
        );
        driver.wait().unwrap();
    });
    release_the_unit(ended.fake.path());
    let arm = "  *\"Do the unit.\"*) echo \"pub fn work() {}\" > work.rs ;;\n";
    let before = read_run_events(root).len();
    let (out, err, ok, _fake) = run_on_arms(root, &["run"], scratch.path(), arm);
    assert!(ok, "the resumed run lands; stderr:\n{err}\nstdout:\n{out}");

    let events = read_run_events(root);
    assert!(events.len() > before, "the resumed run recorded its work");
    let run = first_run(&events);
    assert_all_are_of(&events, &run, root, "engine", "resumed");
}
