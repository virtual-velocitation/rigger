//! Periphery for spec 215, criterion 1 (WHOSE A RECORD IS): drives `rigger run` through the real
//! compiled binary and reads, off the run's log and its progress store, what each record says of the
//! run it belongs to, the clone that started that run and the orchestrator whose it is. The agents
//! of the driven runs record through the surfaces an agent has (`rigger emit`, `hold`, `release`,
//! `progress`, the tell hook), in the trees the run gives them, which are never the clone's own. What
//! a person records at a terminal is read the same way, over a record two clones share.
//!
//! Beside it, criterion 2 (EACH ITS OWN): over a record another clone's run is live on, that this
//! clone's driver, `rigger status`, `rigger hold`, `rigger release` and `rigger watch` see and act on
//! its own run alone, that its agents' tools and what is owed read what the runs share, and that a
//! spec another clone's live run builds is not started here, two starting at once included, while a
//! clone whose machine was renamed goes on with its own. The
//! dashboard, and an answer that frees another run's piece, are read in `tests/cli.rs`, and what a
//! session at work is told in `tests/telling_periphery.rs`.
//!
//! NOT OWNED HERE: a critique's records (`tests/spec_critique_periphery.rs`), a canary's
//! (`tests/cli.rs`) and the units a reset closes
//! (`tests/reset_runs_closes_landed_run_periphery.rs`).

use crate::common;
use common::cli::{
    a_run_ended_mid_unit, assert_stopped_at_the_grounder, clone_at, edit_worker_prompt,
    emit_decision, emit_unit_proposed, failure_line, handed_over, hold_step_lock, init_event_log,
    pin_identity, printed_of_questions, progress_events, question_lines, read_run_events,
    recorded_on, refusal_line, release_the_unit, rigger_command, run_on_arms_beside_with,
    run_rigger, run_rigger_envs, run_rigger_envs_ok, run_rigger_ok, run_starts, seed_on_the_run,
    spawn_launches, stamps, stopping_at_the_grounder, temp_store_project, this_host, two_at_once,
    unit_started, widget_unit, write_spec_project, write_workflow_fixture, HOLDING_WORKER_ARM,
    ISOLATED_WORKER, NO_SPEC_ITEM, ORCHESTRATOR, REVIEWLESS_GIT_UNIT_WORKFLOW,
};
use common::fixtures::{
    a_harm, a_question, answering, asking_about, claiming, commit_definitions, decision, ev_value,
    held_event, lens_finding, linked_worktree, of_u1, on_piece, raising, run_held_event, stamped,
    started, temp_git_project_with_commit, waiting_hold, OF_B, STAMPS, WIDGET_CRITERION,
};
use common::mcp::{peer_listing, peer_surfaces, McpSession};

use std::path::Path;

use rigger::driver::replay::spawn_scratch_path;
use rigger::eventstore::Event;
use rigger::progress::{SpawnLaunched, ENDED_INTERRUPTED};
use rigger::run::{META_DEFINITION, META_RUN_ID, TYPE_RUN_STARTED};
use rigger::spawn::META_SPAWN;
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
        assert_eq!(
            told, 4,
            "{case}: the decision, the rule, its telling and the piece's account"
        );
    }
}

/// The agent of the first clone's run [`HANDED_BY_A`] is handed to. The second clone's run has one
/// of the same name.
const OF_A_SPAWN: &str = "u1/implementer#0";

/// What the first clone's run hands its agent's session.
const HANDED_BY_A: [(&str, &str); 5] = [
    ("RIGGER_SPAWN", OF_A_SPAWN),
    ("RIGGER_RUN", "run-a"),
    ("RIGGER_CLONE", "/work/a"),
    ("RIGGER_HOST", "host-a"),
    (ORCHESTRATOR, "engine"),
];

/// What a record of a session handed [`HANDED_BY_A`] says under each of [`STAMPS`].
const HANDED_BY_A_STAMPS: [Option<&str>; 4] = [
    Some("run-a"),
    Some("/work/a"),
    Some("host-a"),
    Some("engine"),
];

/// A project whose record holds the first clone's run, [`HANDED_BY_A`]'s, and after it a second
/// clone's, each with [`OF_A_SPAWN`] at work.
fn a_newer_run_of_another_clone() -> tempfile::TempDir {
    let dir = temp_store_project();
    let request = json!({"id": OF_A_SPAWN, "unit": "u1", "stage": "u1", "prompt": "p"});
    for (run, clone, host, name) in [
        ("run-a", "/work/a", "host-a", "engine"),
        ("run-b", "/work/b", "host-b", "console"),
    ] {
        for (type_, body) in [
            (TYPE_RUN_STARTED, json!({"run": run, "criteria": [run]})),
            ("SpawnRequested", request.clone()),
        ] {
            let event = Event::new(type_, body.to_string().into_bytes());
            seed_on_the_run(dir.path(), stamped(event, [run, clone, host, name]));
        }
    }
    dir
}

/// AN AGENT'S RECORDS NAME ITS OWN RUN: given a run of this clone at work on a record on which a
/// second clone has since started its own, when an agent of the first run records a decision, a
/// finding, a proposed piece, its result, its progress and a failed stop, by each surface it has,
/// then each names the first run, its clone, its host and its orchestrator, none the newest run's.
#[test]
fn an_agents_records_name_the_run_it_was_launched_for_and_not_the_newest() {
    let spawn = OF_A_SPAWN;
    let handed = HANDED_BY_A;
    let of_a = HANDED_BY_A_STAMPS;
    let dir = a_newer_run_of_another_clone();
    let root = dir.path();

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

    let mut server = McpSession::from_command(rigger_command(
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
            ("AgentProgress", of_a),
            ("AgentProgress", of_a),
            ("StopFailure", of_a)
        ],
        "the tool's progress, the command's and the hook's"
    );
}

/// A SESSION'S STOP AND ITS SCRATCH ARE ITS OWN RUN'S: given an agent of the first clone's run while
/// a second clone's is the newest, when its stop hook checks its tree and its server is asked for its
/// scratch, then each line the check leaves names the first run, its clone, its host and its
/// orchestrator, and the scratch is the container of the first run's agent.
#[test]
fn a_sessions_stop_check_and_its_scratch_are_of_the_run_it_was_handed() {
    let dir = a_newer_run_of_another_clone();
    let root = dir.path();
    let tree = temp_git_project_with_commit();
    let branch = common::git::git_out(tree.path(), &["branch", "--show-current"]);
    let tree = tree.path().to_str().unwrap();
    let stop = [
        "hook", "stop", "--spawn", OF_A_SPAWN, "--dir", tree, "--branch", &branch,
    ];
    let answer = run_rigger_envs_ok(root, &stop, &HANDED_BY_A);
    assert_eq!(answer, "", "a clean tree's stop is allowed");
    let left: Vec<_> = progress_events(root)
        .iter()
        .map(|e| stamps(e).map(|said| said.map(String::from)))
        .collect();
    let of_a = HANDED_BY_A_STAMPS.map(|said| said.map(String::from));
    assert_eq!(left, [of_a.clone(), of_a], "the check and its outcome");

    let scratch = tempfile::tempdir().unwrap();
    let scratch = scratch.path().to_str().unwrap();
    let envs = [&HANDED_BY_A[..], &[("RIGGER_TMPDIR", scratch)]].concat();
    let args = ["mcp", "--spawn", OF_A_SPAWN];
    let mut server = McpSession::from_command(rigger_command(root, &args, &envs, root));
    let answer = server.tool_call("rigger_scratch", json!({}));
    let container = spawn_scratch_path(scratch, "run-a", OF_A_SPAWN).unwrap();
    assert_eq!(
        answer["result"]["structuredContent"]["path"],
        container.to_str().unwrap(),
        "{answer}"
    );
}

/// WHOSE A RECORD IS IS NOT AN AGENT'S TO SAY: given an agent of a run, when it emits by its tool a
/// record whose `meta` names a run, a clone, a host or an orchestrator, then the tool refuses it,
/// naming the key, and nothing lands on the record.
#[test]
fn an_agents_tool_refuses_a_record_that_says_whose_it_is() {
    let dir = a_newer_run_of_another_clone();
    let root = dir.path();
    let before = read_run_events(root).len();
    let args = ["mcp", "--spawn", OF_A_SPAWN];
    let mut server = McpSession::from_command(rigger_command(root, &args, &HANDED_BY_A, root));
    for key in STAMPS {
        let forged = json!({
            "type": "DecisionMade",
            "data": {"id": "d-1", "summary": "forged"},
            "meta": {key: "run-b"},
        });
        let answer = server.tool_call("rigger_emit", forged);
        assert_eq!(
            answer["error"]["message"],
            format!("rigger_emit: meta may not name {key:?}: rigger stamps whose each record is"),
            "{answer}"
        );
    }
    drop(server);
    assert_eq!(read_run_events(root).len(), before, "nothing landed");
}

/// A project whose run `engine` started, interrupted mid-unit, and `rigger <args>` of a shell naming
/// `console` then drove to its end, once `meanwhile` acted on the project and its scratch root; and
/// the id of the run `engine` started, which `{run}` stands for in `args`.
fn started_again_by_another(
    args: &[&str],
    meanwhile: impl FnOnce(&Path, &Path),
) -> (tempfile::TempDir, String) {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_workflow_fixture(root, &REVIEWLESS_GIT_UNIT_WORKFLOW);
    let scratch = tempfile::tempdir().unwrap();
    let scratch = scratch.path();
    let ended = a_run_ended_mid_unit(root, scratch, &[(ORCHESTRATOR, "engine")], |driver| {
        assert!(
            common::interrupt_pid(driver.id()),
            "the interrupt reaches the driver"
        );
        driver.wait().unwrap();
    });
    release_the_unit(ended.fake.path());
    let run = first_run(&read_run_events(root));
    meanwhile(root, scratch);
    let arm = "  *\"Do the unit.\"*) echo \"pub fn work() {}\" > work.rs ;;\n";
    let by = [(ORCHESTRATOR, "console")];
    let args: Vec<String> = args.iter().map(|arg| arg.replace("{run}", &run)).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (out, err, ok, _fake) = run_on_arms_beside_with(root, &args, &by, scratch, arm, |_| {});
    assert!(
        ok && out.contains("done: every unit integrated"),
        "{args:?}: the run lands; stderr:\n{err}\nstdout:\n{out}"
    );
    (dir, run)
}

/// How many launches of `run` a later start closed as `interrupted`, among `root`'s progress.
fn closed_by_a_start(root: &Path, run: &str) -> usize {
    let launches = spawn_launches(&progress_events(root));
    let closed = |(of, launch): &&(String, SpawnLaunched)| {
        of == run && launch.ended.as_deref() == Some(ENDED_INTERRUPTED)
    };
    launches.iter().filter(closed).count()
}

/// A RUN STAYS ITS ORCHESTRATOR'S: given a run a named orchestrator started, whose driver was
/// interrupted, when the clone resumes it from a shell that names another, as it stands or with
/// `--rebase-definition` over a definition changed since, then every record of the resumed run, the
/// close of the interrupted launch and the re-pin included, still names the one that started it.
#[test]
fn a_resumed_run_keeps_the_orchestrator_that_started_it() {
    // (the resume, whether the definition changed since the run started)
    let rows: [(&[&str], bool); 2] = [(&["run"], false), (&["run", "--rebase-definition"], true)];
    for (args, changed) in rows {
        let (dir, run) = started_again_by_another(args, |root, scratch| {
            if changed {
                let tree = common::fixtures::item_tree(root, scratch, NO_SPEC_ITEM);
                edit_worker_prompt(&tree, "Do the unit. Do it well.");
            }
        });
        let root = dir.path();
        let events = read_run_events(root);
        let re_pins = events
            .iter()
            .filter(|e| e.meta.contains_key(META_DEFINITION));
        assert_eq!(
            re_pins.filter(|e| e.type_ == "DecisionMade").count(),
            usize::from(changed),
            "{args:?}: the re-pins"
        );
        assert_eq!(closed_by_a_start(root, &run), 1, "{args:?}");
        let case = format!("{args:?}");
        assert_all_are_of(&events, &run, root, "engine", &case);
        assert_all_are_of(&progress_events(root), &run, root, "engine", &case);
    }
}

/// A RENAMED MACHINE'S CLONE IS STILL THAT CLONE: given a run of this clone, interrupted mid-unit or
/// stopped as it began, whose machine has another name since, when a person here starts it again, then
/// the start takes that run up, or, afresh, ends it and begins the next, and is not refused its spec as
/// another clone's; and every record since is of the clone as the run's start names it.
#[test]
fn a_clone_starts_its_own_run_again_after_its_machine_is_renamed() {
    let renamed = format!("was-{}", this_host());
    let rows: [(&[&str], usize); 2] = [(&["run"], 1), (&["run", "--fresh"], 2)];
    for (args, runs) in rows {
        let (dir, _) = started_again_by_another(args, |root, _| recorded_on(root, &renamed));
        let root = dir.path();
        assert_eq!(run_starts(root).len(), runs, "{args:?}");
        for event in [read_run_events(root), progress_events(root)].concat() {
            assert_eq!(event.meta["host"], renamed, "{args:?}: {}", event.type_);
        }
    }

    let project = a_project_stopping_as_its_run_begins();
    let (root, scratch) = (project.0.path(), project.1.path().to_str().unwrap());
    let start = |args: &[&str]| run_rigger_envs(root, args, &[("RIGGER_TMPDIR", scratch)]);
    assert_stopped_at_the_grounder(&start(&["run", SPEC]), "the first start");
    // What a run that got to its agents leaves in the clone's own progress store.
    run_rigger_ok(root, &["progress", OF_A_SPAWN, "did a thing"]);
    recorded_on(root, &renamed);
    assert_stopped_at_the_grounder(&start(&["run", SPEC]), "the resume since");
    assert_eq!(run_starts(root).len(), 1);
    assert_stopped_at_the_grounder(&start(&["run", SPEC, "--fresh"]), "the fresh start since");
    assert_eq!(run_starts(root).len(), 2);
}

/// A RENAMED MACHINE'S CLONE STILL SEES, HOLDS AND RELEASES ITS RUN: given this clone's live run, another
/// clone's begun since, and a machine that has another name since, when a person here reads the status,
/// holds and releases, then the status says what it said before the rename, and the hold and the release
/// are of this clone's run, naming the clone as that run's start does.
#[test]
fn a_clone_sees_holds_and_releases_its_own_run_after_its_machine_is_renamed() {
    let dir = temp_store_project();
    let root = dir.path();
    let ((clone, directory), host) = (clone_at(root), this_host());
    let whose = of_this_clone("run-a", &clone, &host);
    for event in [
        started(whose),
        of_u1("UnitStarted", whose),
        started(OF_B),
        of_u1("UnitStarted", OF_B),
    ] {
        seed_on_the_run(root, event);
    }
    run_rigger_ok(root, &["progress", OF_A_SPAWN, "did a thing"]);
    let status = || run_rigger_ok(root, &["status", "--line"]);
    let before = status();
    let renamed = format!("was-{host}");
    recorded_on(root, &renamed);
    assert_eq!(status(), before);
    let expected = ["run-a", &clone, &renamed, &directory].map(Some);
    let verbs: [(&str, &[&str]); 2] = [
        ("RunHeld", &["hold", "--reason", "look"]),
        ("RunReleased", &["release"]),
    ];
    for (type_, argv) in verbs {
        let event = left_by(root, argv, &[]);
        assert_eq!((&*event.type_, stamps(&event)), (type_, expected));
    }
}

/// A START THAT ENDS ANOTHER'S RUN LEAVES IT THEIRS: given a held run a named orchestrator started,
/// whose driver was interrupted, when a shell that names another starts afresh, then the release and
/// the launch's close that start records for the run it ends name the one that started that run, and
/// every record of the new run names the new one.
#[test]
fn a_fresh_start_leaves_the_run_it_ends_to_the_orchestrator_that_started_it() {
    let (dir, ended) = started_again_by_another(&["run", "--fresh"], |root, _| {
        let mut held = held_event("rate_limit", "host");
        held.meta = read_run_events(root)[0].meta.clone();
        seed_on_the_run(root, held);
    });
    let root = dir.path();
    let (events, progress) = (read_run_events(root), progress_events(root));
    let begun = events.iter().rfind(|e| e.type_ == TYPE_RUN_STARTED);
    let begun = begun.unwrap().meta[META_RUN_ID].clone();
    assert_ne!(begun, ended);
    let released = events.iter().find(|e| e.type_ == "RunReleased").unwrap();
    assert_eq!(released.meta[META_RUN_ID], ended);
    assert_eq!(closed_by_a_start(root, &ended), 1);
    for (store, events) in [("the log", events), ("the progress", progress)] {
        let (theirs, new): (Vec<Event>, Vec<Event>) =
            (events.into_iter()).partition(|e| e.meta[META_RUN_ID] == ended);
        assert_all_are_of(&theirs, &ended, root, "engine", store);
        assert_all_are_of(&new, &begun, root, "console", store);
    }
}

/// Whose the run `run` of the clone at `root` is: `engine` started it.
fn of_this_clone<'a>(run: &'a str, clone: &'a str, host: &'a str) -> [&'a str; 4] {
    [run, clone, host, "engine"]
}

/// The start of `run` as a rigger from before the stamps recorded it.
fn run_start(run: &str) -> Event {
    let body = json!({"run": run, "criteria": [run]});
    Event::new(TYPE_RUN_STARTED, body.to_string().into_bytes())
}

/// Run `rigger <argv>` at `root` under `envs` and answer the one record it left on the run stream.
fn left_by(root: &Path, argv: &[&str], envs: &[(&str, &str)]) -> Event {
    let before = read_run_events(root).len();
    run_rigger_envs_ok(root, argv, envs);
    let mut left = read_run_events(root).split_off(before);
    assert_eq!(left.len(), 1, "{argv:?} left {left:?}");
    left.remove(0)
}

/// A DECISION RECORDED AT A TERMINAL, as an argv.
const DECIDES: [&str; 3] = ["emit", "DecisionMade", r#"{"id":"d-1","summary":"chose"}"#];

/// WHAT A PERSON RECORDS SAYS WHOSE IT IS: given a record on which this clone's run and a newer run
/// of another clone are both live, their records interleaved and their units and agents of one name,
/// when a person at this clone's terminal decides, takes an obligation, holds, releases, records an
/// agent's result and resumes a unit, then each record names this clone's run, this clone's path and
/// host, and the orchestrator at the terminal: the name it gives, else the clone's directory name.
#[test]
fn what_a_terminal_records_names_its_clones_live_run_and_its_own_orchestrator() {
    let owed = r#"{"id":"o-1","summary":"later","owed":{"owner":"me","reason":"r","closes":"c"}}"#;
    let verbs: [(&str, &[&str]); 6] = [
        ("DecisionMade", &DECIDES),
        ("DecisionMade", &["emit", "DecisionMade", owed]),
        ("RunHeld", &["hold", "--reason", "look"]),
        ("RunReleased", &["release"]),
        ("SpawnResult", &["result", OF_A_SPAWN, "done"]),
        ("UnitResumed", &["resume-unit", "u1"]),
    ];
    for given in [Some("desk"), None] {
        let dir = temp_store_project();
        let root = dir.path();
        let ((clone, directory), host) = (clone_at(root), this_host());
        let of_a = of_this_clone("run-a", &clone, &host);
        seed_on_the_run(root, started(of_a));
        seed_on_the_run(root, started(OF_B));
        let request = json!({"id": OF_A_SPAWN, "unit": "u1", "stage": "u1", "prompt": "p"});
        for whose in [of_a, OF_B] {
            let request = Event::new("SpawnRequested", request.to_string().into_bytes());
            seed_on_the_run(root, stamped(request, whose));
        }
        for type_ in ["UnitStarted", "UnitEscalated"] {
            for whose in [of_a, OF_B] {
                seed_on_the_run(root, of_u1(type_, whose));
            }
        }
        let envs: Vec<(&str, &str)> = given.map(|name| (ORCHESTRATOR, name)).into_iter().collect();
        let expected = ["run-a", &clone, &host, given.unwrap_or(&directory)].map(Some);
        for (type_, argv) in verbs {
            let event = left_by(root, argv, &envs);
            assert_eq!(
                (&*event.type_, stamps(&event)),
                (type_, expected),
                "{argv:?} of {given:?}"
            );
        }
    }
}

/// A RECORD MADE WITH NO RUN LIVE IS THE PROJECT'S: given what each record holds of this clone's runs
/// and another's, when a person at this clone's terminal decides, then the decision names the run
/// live in this clone, and where none is, this clone and the orchestrator alone.
#[test]
fn a_terminals_record_names_a_run_only_while_one_is_live_in_its_clone() {
    let host = this_host();
    let elsewhere = "another-machine";
    /// A row: the case, the record before the decision for this clone's path, and the run it names.
    type Row<'a> = (&'a str, &'a dyn Fn(&str) -> Vec<Event>, Option<&'a str>);
    let rows: [Row; 9] = [
        ("no run started", &|_| vec![], None),
        ("another clone's run alone", &|_| vec![started(OF_B)], None),
        (
            "a clone of this path on another machine",
            &|clone| vec![started(of_this_clone("run-a", clone, elsewhere))],
            None,
        ),
        (
            "its run done, another's of the same unit at work",
            &|clone| {
                let of_a = of_this_clone("run-a", clone, &host);
                vec![
                    started(of_a),
                    started(OF_B),
                    of_u1("UnitStarted", of_a),
                    of_u1("UnitStarted", OF_B),
                    of_u1("UnitIntegrated", of_a),
                ]
            },
            None,
        ),
        (
            "its run at work, another's of the same unit done",
            &|clone| {
                let of_a = of_this_clone("run-a", clone, &host);
                vec![
                    started(of_a),
                    started(OF_B),
                    of_u1("UnitStarted", of_a),
                    of_u1("UnitStarted", OF_B),
                    of_u1("UnitIntegrated", OF_B),
                ]
            },
            Some("run-a"),
        ),
        (
            "its next run, the one before left unfinished",
            &|clone| {
                let of_a = of_this_clone("run-a", clone, &host);
                let next = of_this_clone("run-a2", clone, &host);
                vec![
                    started(of_a),
                    of_u1("UnitStarted", of_a),
                    started(next),
                    started(OF_B),
                ]
            },
            Some("run-a2"),
        ),
        (
            "a run from before the stamps",
            &|_| vec![run_start("run-0")],
            Some("run-0"),
        ),
        (
            "a run from before the stamps, done",
            &|_| {
                let of_u1 = |type_| Event::new(type_, br#"{"id":"u1"}"#.to_vec());
                vec![
                    run_start("run-0"),
                    of_u1("UnitStarted"),
                    of_u1("UnitIntegrated"),
                ]
            },
            None,
        ),
        (
            "a run from before the stamps, another clone's after it",
            &|_| vec![run_start("run-0"), started(OF_B)],
            None,
        ),
    ];
    for (case, record, run) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        let (clone, _) = clone_at(root);
        for event in record(&clone) {
            seed_on_the_run(root, event);
        }
        let event = left_by(root, &DECIDES, &[(ORCHESTRATOR, "desk")]);
        let expected = [run, Some(&clone), Some(&host), Some("desk")];
        assert_eq!(stamps(&event), expected, "{case}");
    }
}

/// A RELEASE IS OF THE RUN WHOSE HOLD IT ENDS: given a held run of this clone, stamped or from before
/// the stamps, whose last unit landed while the hold stood, when a person releases it, then the
/// release names that run, though no run is live.
#[test]
fn a_release_names_the_run_whose_hold_it_ends_though_that_run_is_done() {
    for stamps_it in [true, false] {
        let dir = temp_store_project();
        let root = dir.path();
        let ((clone, directory), host) = (clone_at(root), this_host());
        let whose = of_this_clone("run-a", &clone, &host);
        let of_u1 = |type_: &str| Event::new(type_, br#"{"id":"u1"}"#.to_vec());
        for event in [
            run_start("run-a"),
            of_u1("UnitStarted"),
            held_event("operator", "operator"),
            of_u1("UnitIntegrated"),
        ] {
            let event = if stamps_it {
                stamped(event, whose)
            } else {
                event
            };
            seed_on_the_run(root, event);
        }
        let event = left_by(root, &["release"], &[]);
        let expected = ["run-a", &clone, &host, &directory].map(Some);
        assert_eq!(
            (&*event.type_, stamps(&event)),
            ("RunReleased", expected),
            "a stamped run: {stamps_it}"
        );
    }
}

/// THE OTHER RECORDS A TERMINAL LEAVES: given this clone's live run, when a person records an agent's
/// progress, or a command moves the project's history to its minted identity, then what it leaves
/// names the run, this clone and the orchestrator at the terminal.
#[test]
fn a_terminals_progress_and_the_identity_migration_say_whose_they_are() {
    /// A row: the command, what readies the project for it, and the record it left.
    type Row<'a> = (&'a [&'a str], fn(&Path), fn(&Path) -> Vec<Event>);
    let rows: [Row; 2] = [
        (
            &["progress", OF_A_SPAWN, "by hand"],
            |_| (),
            progress_events,
        ),
        (
            &["reset", "--runs"],
            |root| pin_identity(root, "minted"),
            |root| {
                let mut events = read_run_events(root);
                events.retain(|e| e.type_ == "DecisionMade");
                events
            },
        ),
    ];
    for (argv, ready, left) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        let ((clone, _), host) = (clone_at(root), this_host());
        seed_on_the_run(root, started(of_this_clone("run-a", &clone, &host)));
        ready(root);
        run_rigger_envs_ok(root, argv, &[(ORCHESTRATOR, "desk")]);
        let left = left(root);
        let said: Vec<_> = left.iter().map(stamps).collect();
        let expected = ["run-a", &clone, &host, "desk"].map(Some);
        assert_eq!(said, [expected], "{argv:?}");
    }
}

/// A CLONE IS ONE CLONE WHEREVER ITS TERMINAL STANDS: given this clone's live run, when a person
/// decides from a directory below the clone's own or from a worktree linked to it, then the decision
/// names the clone's own path, its run and its directory's name, never where the terminal stood.
#[test]
fn a_terminal_anywhere_in_a_clone_names_the_clone_and_its_run() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    init_event_log(root);
    let ((clone, directory), host) = (clone_at(root), this_host());
    seed_on_the_run(root, started(of_this_clone("run-a", &clone, &host)));
    let below = root.join("below/it");
    std::fs::create_dir_all(&below).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let linked = linked_worktree(root, elsewhere.path().join("linked"));
    let expected = ["run-a", &clone, &host, &directory].map(Some);
    for cwd in [below, linked] {
        run_rigger_envs_ok(&cwd, &DECIDES, &[]);
        let event = read_run_events(root).pop().unwrap();
        assert_eq!(
            (&*event.type_, stamps(&event)),
            ("DecisionMade", expected),
            "{cwd:?}"
        );
    }
}

/// AN ANSWER'S TWO RECORDS SAY WHOSE THEY ARE: given this clone's run held for a question, its driver
/// still ending, when a person of another orchestrator answers it at a terminal, then the answer and
/// the release of the hold it ends each name the run, this clone and the orchestrator that answered.
#[test]
fn an_answer_at_a_terminal_and_the_release_it_makes_say_whose_they_are() {
    let dir = temp_store_project();
    let root = dir.path();
    let ((clone, _), host) = (clone_at(root), this_host());
    let whose = of_this_clone("run-a", &clone, &host);
    seed_on_the_run(root, started(whose));
    seed_on_the_run(root, of_u1("UnitStarted", whose));
    emit_decision(root, &raising("q-1", "wait?", &a_question()));
    emit_decision(root, &claiming("c-1", "q-1", on_piece(a_harm(), "u1")));
    let held = run_held_event(&waiting_hold("the question", ""));
    seed_on_the_run(root, stamped(held, whose));
    let before = read_run_events(root).len();
    let _ending = hold_step_lock(root);
    let answer = answering("a-1", "q-1", "go on").to_string();
    let argv = ["emit", "DecisionMade", &answer];
    run_rigger_envs_ok(root, &argv, &[(ORCHESTRATOR, "desk")]);
    let left = read_run_events(root).split_off(before);
    let said: Vec<_> = left.iter().map(|e| (&*e.type_, stamps(e))).collect();
    let expected = ["run-a", &clone, &host, "desk"].map(Some);
    assert_eq!(
        said,
        [("DecisionMade", expected), ("RunReleased", expected)]
    );
}

/// A CLONE DRIVES ITS OWN RUN BESIDE ANOTHER'S (criterion 2): given this clone's run, interrupted
/// while its agent worked, and another clone's run begun since on the same criteria, whose unit and
/// agent of the same names have reported and landed, when this clone starts again, as it stands or
/// by its run's id, then it takes up its own run and lands that run's unit from its own agent's
/// work, and records nothing of the other's.
#[test]
fn a_clone_resumes_and_lands_its_own_run_beside_a_newer_one_of_another_clone() {
    for args in [&["run"][..], &["run", "--adopt", "{run}"]] {
        let theirs = [
            (TYPE_RUN_STARTED, json!({"run": "run-b", "criteria": []})),
            ("UnitStarted", json!({"id": "solo"})),
            (
                "SpawnResult",
                json!({"id": "solo/implementer#0", "output": "theirs"}),
            ),
            ("UnitIntegrated", json!({"id": "solo", "commit": "abc"})),
        ];
        let mut before = 0;
        let (dir, run) = started_again_by_another(args, |root, _| {
            for (type_, body) in theirs {
                let event = Event::new(type_, body.to_string().into_bytes());
                seed_on_the_run(root, stamped(event, OF_B));
            }
            before = read_run_events(root).len();
        });
        let after = read_run_events(dir.path()).split_off(before);
        assert_all_are_of(&after, &run, dir.path(), "engine", &format!("{args:?}"));
        let mut landed: Vec<&str> = (after.iter())
            .map(|event| &*event.type_)
            .filter(|type_| ["RunStarted", "SpawnResult", "UnitIntegrated"].contains(type_))
            .collect();
        landed.dedup();
        assert_eq!(landed, ["SpawnResult", "UnitIntegrated"], "{args:?}");
    }
}

/// A clone holding [`SPEC`], with a log, whose every run stops as soon as it is begun or taken up, and
/// a scratch root for it.
fn a_project_stopping_as_its_run_begins() -> (tempfile::TempDir, tempfile::TempDir) {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    let spec = format!("# X\n\n## Done when\n\n- [ ] {WIDGET_CRITERION}\n");
    let workflow = stopping_at_the_grounder(WORKFLOW);
    let agents = ["planner", "worker", "judge"].map(|id| {
        (
            id,
            ISOLATED_WORKER.replace("id: worker", &format!("id: {id}")),
        )
    });
    let agents = agents.each_ref().map(|(id, text)| (*id, &**text));
    write_spec_project(root, &agents, &workflow, SPEC, &spec);
    commit_definitions(root);
    init_event_log(root);
    (dir, tempfile::tempdir().unwrap())
}

/// A SPEC ANOTHER CLONE'S LIVE RUN BUILDS IS NOT STARTED HERE (criterion 2): given another clone's
/// live run of a spec, when a person here starts that spec, as it stands or afresh, then the start
/// fails naming that run, its clone and its host, and records nothing; and where the run here is this
/// clone's own, begun before the other's, starting it again takes it up.
#[test]
fn a_start_of_a_spec_another_clones_live_run_builds_is_refused_and_a_resume_is_not() {
    let theirs = |root: &Path| {
        let body = json!({"run": OF_B[0], "criteria": [WIDGET_CRITERION], "spec": SPEC});
        let start = Event::new(TYPE_RUN_STARTED, body.to_string().into_bytes());
        seed_on_the_run(root, stamped(start, OF_B));
    };
    // (the start, whether this clone began the spec before the other did)
    let rows: [(&[&str], bool); 3] = [
        (&["run", SPEC], false),
        (&["run", SPEC, "--fresh"], false),
        (&["run", SPEC], true),
    ];
    for (args, ours) in rows {
        let (dir, scratch) = a_project_stopping_as_its_run_begins();
        let root = dir.path();
        let envs = [("RIGGER_TMPDIR", scratch.path().to_str().unwrap())];
        if ours {
            let output = run_rigger_envs(root, args, &envs);
            assert_stopped_at_the_grounder(&output, "this clone's first start");
        }
        theirs(root);
        let before = read_run_events(root).len();
        let output = run_rigger_envs(root, args, &envs);
        assert_eq!(read_run_events(root).len(), before, "{args:?}, {ours}");
        if ours {
            assert_stopped_at_the_grounder(&output, "this clone's resume");
            continue;
        }
        let (out, err, ok) = output;
        let item = "rigger/item/x";
        let tree = common::fixtures::item_tree(root, scratch.path(), item);
        let (tree, tip) = (
            tree.display(),
            common::git::git_out(root, &["rev-parse", item]),
        );
        let refusal = format!(
            "run run-b of the clone /work/b on host-b is live and builds {item:?}, so no second run \
             of it is started; it is live until it is done or that clone starts another run. The \
             item {item:?} is at {tip}, in its tree {tree}: once nothing there is wanted, `git \
             worktree remove {tree}` then `git branch -D {item}` remove them, and `git branch \
             {item} {tip}` restores the item"
        );
        let said = failure_line(ok, &err);
        assert_eq!(
            said,
            Some(refusal_line(&refusal)),
            "{args:?}; stdout:\n{out}"
        );
    }

    // With no repository no item was anchored, so the refusal tells of none left.
    let dir = tempfile::tempdir().unwrap();
    let spec = format!("# X\n\n## Done when\n\n- [ ] {WIDGET_CRITERION}\n");
    let agents = [("worker", REVIEWLESS_GIT_UNIT_WORKFLOW.worker)];
    let workflow = stopping_at_the_grounder(REVIEWLESS_GIT_UNIT_WORKFLOW.body);
    write_spec_project(dir.path(), &agents, &workflow, SPEC, &spec);
    init_event_log(dir.path());
    theirs(dir.path());
    let (_, err, ok) = run_rigger(dir.path(), &["run", SPEC]);
    let refusal = "run run-b of the clone /work/b on host-b is live and builds \"rigger/item/x\", so \
                   no second run of it is started; it is live until it is done or that clone starts \
                   another run.";
    assert_eq!(failure_line(ok, &err), Some(refusal_line(refusal)));
}

/// OF TWO CLONES STARTING ONE SPEC AT ONCE ONE BUILDS IT (criterion 2): given two clones on one record,
/// when each starts the same spec at the same moment, then the record holds one start, of one of them,
/// and the other is refused naming that run, its clone and its host; and once the first starts another
/// spec, the refused one starts the spec it was refused.
#[cfg(unix)]
#[test]
fn of_two_clones_starting_one_spec_at_once_one_begins_it_and_the_other_once_that_one_moves_on() {
    const NEXT: &str = "specs/y.md";
    let clones = [(); 2].map(|()| temp_git_project_with_commit());
    let roots = clones.each_ref().map(|dir| dir.path());
    let text = format!("# X\n\n## Done when\n\n- [ ] {WIDGET_CRITERION}\n");
    let next = "# Y\n\n## Done when\n\n- [ ] the next thing works\n";
    let agents = [("worker", REVIEWLESS_GIT_UNIT_WORKFLOW.worker)];
    let workflow = stopping_at_the_grounder(REVIEWLESS_GIT_UNIT_WORKFLOW.body);
    for root in roots {
        write_spec_project(root, &agents, &workflow, SPEC, &text);
        std::fs::write(root.join(NEXT), next).unwrap();
        commit_definitions(root);
        pin_identity(root, "one-record");
    }
    init_event_log(roots[0]);
    let log = |root: &Path| root.join(".rigger/events.db");
    std::os::unix::fs::symlink(log(roots[0]), log(roots[1])).unwrap();
    let scratch = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let start = |at: usize, spec: &str| {
        let envs = [("RIGGER_TMPDIR", scratch[at].path().to_str().unwrap())];
        run_rigger_envs(roots[at], &["run", spec], &envs)
    };
    let starts = || run_starts(roots[0]);

    let told = two_at_once(|at| start(at, SPEC));

    let paths = roots.map(|root| clone_at(root).0);
    let began = starts();
    let first = usize::from(began[0].0 == paths[1]);
    let second = 1 - first;
    let of = |at: usize, spec: &str| (paths[at].clone(), spec.to_string());
    assert_eq!(began, [of(first, SPEC)], "one start; told: {told:?}");
    assert_stopped_at_the_grounder(&told[first], "the start that landed first");
    let (_, err, ok) = &told[second];
    let refusal = refusal_line(&format!(
        "run {} of the clone {} on {} is live and builds \"rigger/item/x\", so no second run of it is \
         started; it is live until it is done or that clone starts another run.",
        first_run(&read_run_events(roots[0])),
        paths[first],
        this_host()
    ));
    let said = failure_line(*ok, err).expect("the start that landed second fails");
    assert_eq!(said.get(..refusal.len()), Some(&*refusal), "{said}");

    assert_stopped_at_the_grounder(&start(first, NEXT), "the first clone's next start");
    assert_stopped_at_the_grounder(&start(second, SPEC), "the refused clone's start since");
    assert_eq!(
        starts(),
        [of(first, SPEC), of(first, NEXT), of(second, SPEC)]
    );
}

/// What one command tells the person who runs it: its stdout, its stderr and whether it succeeded.
type Told = (String, String, bool);

/// What a person at this clone's terminal is told by the status in each form, a hold, two releases
/// and a watch, and whose each record they leave is: over a record holding this clone's run, begun
/// `ours_first` or last, or none, and, `beside` it, another clone's live one, held, with an agent at
/// work on its unit of the same name.
fn told_at_a_terminal(
    ours_first: Option<bool>,
    beside: bool,
) -> (Vec<Told>, Vec<(String, String)>) {
    let dir = temp_store_project();
    let root = dir.path();
    let (clone, host) = (clone_at(root).0, this_host());
    let whose = of_this_clone("run-a", &clone, &host);
    let ours = [
        started(whose),
        of_u1("UnitStarted", whose),
        of_u1("UnitEscalated", whose),
    ];
    let request = json!({"id": OF_A_SPAWN, "unit": "u1", "stage": "u1", "prompt": "p"});
    let request = Event::new("SpawnRequested", request.to_string().into_bytes());
    let theirs = [
        started(OF_B),
        of_u1("UnitStarted", OF_B),
        stamped(request, OF_B),
        stamped(held_event("rate_limit", "host"), OF_B),
    ];
    let ours = ours.into_iter().filter(|_| ours_first.is_some()).map(Some);
    let theirs = theirs.into_iter().filter(|_| beside).map(Some);
    // The two runs' records alternate, in the order the runs began.
    let mut runs = [ours.collect::<Vec<_>>(), theirs.collect()];
    if ours_first != Some(true) {
        runs.reverse();
    }
    let [mut first, mut then] = runs;
    first.resize(4, None);
    then.resize(4, None);
    let log = first.into_iter().zip(then).flat_map(|(a, b)| [a, b]);
    for event in log.flatten() {
        seed_on_the_run(root, event);
    }
    let before = read_run_events(root).len();
    let asks: [&[&str]; 7] = [
        &["status"],
        &["status", "--line"],
        &["status", "--json"],
        &["hold", "--reason", "look"],
        &["release"],
        &["release"],
        &["watch", "--once"],
    ];
    let told = asks.map(|argv| run_rigger(root, argv)).to_vec();
    let left = read_run_events(root).split_off(before);
    let left = left.iter().map(|event| {
        let run = event.meta.get(META_RUN_ID).cloned().unwrap_or_default();
        (event.type_.to_string(), run)
    });
    (told, left.collect())
}

/// A CLONE'S COMMANDS SEE AND ACT ON ITS OWN RUN ALONE (criterion 2): given another clone's run live
/// on this clone's record, when a person in this clone, whose own run began before it, after it or
/// never, reads the status, holds, releases and watches, then each command says what it says with this
/// clone's own records alone on the record, the readable status naming the other's run after all of
/// it (spec 216), and what it records is of this clone's run.
#[test]
fn a_clones_status_hold_and_release_are_of_its_own_run_alone() {
    for ours_first in [Some(true), Some(false), None] {
        let (told, left) = told_at_a_terminal(ours_first, true);
        let (mut alone, left_alone) = told_at_a_terminal(ours_first, false);
        alone[0].0.push_str(
            "live runs of other clones:\n  console: no spec (run run-b in /work/b on host-b)\n      \
             driver: not known from this machine\n      files: not known yet\n",
        );
        assert_eq!(told, alone, "begun first: {ours_first:?}");
        assert_eq!(left, left_alone, "begun first: {ours_first:?}");
        let (hold, records) = match ours_first {
            Some(_) => (
                (
                    "held run run-a for the operator; `rigger release` ends the hold\n",
                    "",
                    true,
                ),
                vec![("RunHeld", "run-a"), ("RunReleased", "run-a")],
            ),
            None => (
                (
                    "",
                    "rigger: hold: no run is live: this clone has started no run\n",
                    false,
                ),
                vec![],
            ),
        };
        let (out, err, ok) = &told[3];
        assert_eq!((&**out, &**err, *ok), hold, "begun first: {ours_first:?}");
        let left: Vec<_> = left.iter().map(|(type_, run)| (&**type_, &**run)).collect();
        assert_eq!(left, records, "begun first: {ours_first:?}");
    }
}

/// WHAT ANOTHER RUN RECORDS MEANWHILE TOUCHES NOTHING OF THIS ONE (criterion 2): given this clone's
/// driver with its agent at work, when another clone's run begins on the record, its agent of the
/// same name reports, its unit of the same name lands and its host then holds it, then this clone's
/// driver records its own agent's result, lands its own unit under no hold, and leaves the other
/// run's hold open.
#[test]
fn a_live_run_lands_its_own_work_while_another_begins_reports_lands_and_is_held() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_workflow_fixture(root, &REVIEWLESS_GIT_UNIT_WORKFLOW);
    commit_definitions(root);
    let scratch = tempfile::tempdir().unwrap();
    let result = json!({"id": "solo/implementer#0", "output": "theirs"});
    let mut theirs = vec![
        run_start(OF_B[0]),
        Event::new("UnitStarted", br#"{"id":"solo"}"#.to_vec()),
        Event::new("SpawnResult", result.to_string().into_bytes()),
        Event::new(
            "UnitIntegrated",
            br#"{"id":"solo","commit":"abc"}"#.to_vec(),
        ),
        held_event("rate_limit", "host"),
    ];
    let seeded = theirs.len();
    let by = [(ORCHESTRATOR, "engine")];
    let (out, err, ok, _fake) = run_on_arms_beside_with(
        root,
        &["run"],
        &by,
        scratch.path(),
        HOLDING_WORKER_ARM,
        |fake| {
            if !theirs.is_empty() && unit_started(fake).exists() {
                for event in theirs.drain(..) {
                    seed_on_the_run(root, stamped(event, OF_B));
                }
                release_the_unit(fake);
            }
        },
    );
    assert!(
        ok && out.contains("done: every unit integrated"),
        "the run lands; stderr:\n{err}\nstdout:\n{out}"
    );
    let events = read_run_events(root);
    let run = first_run(&events);
    let begun = events.iter().position(|e| e.meta[META_RUN_ID] == OF_B[0]);
    let (before, since) = events.split_at(begun.unwrap());
    let (of_b, ours): (Vec<Event>, Vec<Event>) =
        (since.iter().cloned()).partition(|e| e.meta[META_RUN_ID] == OF_B[0]);
    assert_eq!(
        of_b.len(),
        seeded,
        "nothing more is recorded of the other's run"
    );
    assert_all_are_of(before, &run, root, "engine", "before the other run");
    assert_all_are_of(&ours, &run, root, "engine", "beside the other run");
    let told = [
        "RunStarted",
        "SpawnResult",
        "UnitIntegrated",
        "RunHeld",
        "RunReleased",
    ];
    let ours: Vec<&str> = (ours.iter().map(|event| &*event.type_))
        .filter(|type_| told.contains(type_))
        .collect();
    assert_eq!(ours, ["SpawnResult", "UnitIntegrated"]);
}

/// A HAND ON AN AGENT OR A UNIT REACHES THIS CLONE'S (criterion 2): given this clone's run, its unit
/// escalated and its agent's result still owed, and another clone's newer run whose agent and unit of
/// the same names are done, when a person here records the agent's result or resumes the unit, then
/// it is done to this clone's run, never refused for what the other's has done.
#[test]
fn a_result_and_a_resume_at_a_terminal_are_of_this_clones_own_agent_and_unit() {
    let rows: [(&[&str], &str, serde_json::Value); 2] = [
        (
            &["result", OF_A_SPAWN, "ours"],
            "SpawnResult",
            json!({"id": OF_A_SPAWN, "output": "ours"}),
        ),
        (
            &["resume-unit", "u1"],
            "UnitResumed",
            json!({"unit": "u1", "attempts_granted": 1, "by": "operator"}),
        ),
    ];
    for (argv, type_, body) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        let ((clone, _), host) = (clone_at(root), this_host());
        let of_a = of_this_clone("run-a", &clone, &host);
        let request = json!({"id": OF_A_SPAWN, "unit": "u1", "stage": "u1", "prompt": "p"});
        let request = Event::new("SpawnRequested", request.to_string().into_bytes());
        let result = json!({"id": OF_A_SPAWN, "output": "theirs"});
        let result = Event::new("SpawnResult", result.to_string().into_bytes());
        for event in [
            started(of_a),
            of_u1("UnitStarted", of_a),
            stamped(request.clone(), of_a),
            of_u1("UnitEscalated", of_a),
            started(OF_B),
            of_u1("UnitStarted", OF_B),
            stamped(request, OF_B),
            stamped(result, OF_B),
            of_u1("UnitIntegrated", OF_B),
        ] {
            seed_on_the_run(root, event);
        }
        let event = left_by(root, argv, &[(ORCHESTRATOR, "desk")]);
        let expected = ["run-a", &clone, &host, "desk"].map(Some);
        assert_eq!((&*event.type_, stamps(&event)), (type_, expected));
        let said: serde_json::Value = serde_json::from_slice(&event.data).unwrap();
        assert_eq!(said, body, "{argv:?}");
    }
}

/// THE PEERS OF A RUN ARE THE OTHER LIVE RUNS' TOO (criterion 2): given another clone's run that
/// recorded a finding and a decision before this clone's run began, when a person here lists the peers
/// and an agent asks its tool, then while the other run is live its finding reads LIVE and both rank
/// with this run's records, above an earlier run's of this clone; and once that run is done, its clone
/// began another or its clone is gone from this machine, they read as an earlier run's: the finding
/// HISTORICAL, and the decision, the project's, LIVE below this run's.
#[test]
fn a_finding_of_another_live_run_reads_live_and_one_of_a_run_that_ended_does_not() {
    let elsewhere = tempfile::tempdir().unwrap();
    let (standing, _) = clone_at(elsewhere.path());
    let gone = elsewhere.path().join("gone");
    let gone = gone.to_str().unwrap();
    let host = this_host();
    let theirs = |clone, host| ["run-b", clone, host, "console"];
    let on = |whose| vec![of_u1("UnitStarted", whose)];
    let landed = vec![of_u1("UnitStarted", OF_B), of_u1("UnitIntegrated", OF_B)];
    /// A row: the case, whose the finding is, what its run left since, whether it reads LIVE.
    type Row<'a> = (&'a str, [&'a str; 4], Vec<Event>, bool);
    let rows: [Row; 6] = [
        ("live on another machine", OF_B, on(OF_B), true),
        (
            "live in another clone of this machine",
            theirs(&standing, &host),
            vec![],
            true,
        ),
        ("done", OF_B, landed, false),
        (
            "its clone began another run",
            OF_B,
            vec![started(["run-b2", OF_B[1], OF_B[2], OF_B[3]])],
            false,
        ),
        ("its clone gone", theirs(gone, &host), vec![], false),
        (
            "this clone's own earlier run",
            ["run-b", "", "", ""],
            vec![],
            false,
        ),
    ];
    for (case, whose, since, live) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        let (clone, _) = clone_at(root);
        let of_a = of_this_clone("run-a", &clone, &host);
        let whose = match whose[1] {
            "" => of_this_clone(whose[0], &clone, &host),
            _ => whose,
        };
        let ruled = |id: &str| decision(json!({"id": id, "summary": "s"}));
        let earlier = of_this_clone("run-a0", &clone, &host);
        let log = [
            vec![
                started(whose),
                stamped(lens_finding("f-b"), whose),
                stamped(ruled("d-b"), whose),
            ],
            since,
            vec![started(earlier), stamped(ruled("d-a0"), earlier)],
            vec![started(of_a), stamped(lens_finding("f-a"), of_a)],
        ];
        for event in log.concat() {
            seed_on_the_run(root, event);
        }
        let ours = "finding f-a | LIVE | by lens | s";
        let (of_theirs, of_an_earlier) = ("decision d-b | LIVE | s", "decision d-a0 | LIVE | s");
        let lines = match live {
            true => [
                ours,
                of_theirs,
                "finding f-b | LIVE | by lens | s",
                of_an_earlier,
            ],
            false => [
                ours,
                of_an_earlier,
                of_theirs,
                "finding f-b | HISTORICAL: recorded before this run | by lens | s",
            ],
        };
        assert_eq!(peer_surfaces(root, &[]), peer_listing(&lines), "{case}");
    }
}

/// AN AGENT'S OWN UNIT IS ITS RUN'S (criterion 2): given two live runs whose units and agents have one
/// name, when an agent of the older asks its tool for the peers, then what its own unit recorded comes
/// first, and what the other run's unit of that name recorded ranks with what any other unit did, the
/// newest first.
#[test]
fn the_records_of_another_runs_unit_of_the_same_name_do_not_rank_as_the_agents_own() {
    let dir = a_newer_run_of_another_clone();
    let root = dir.path();
    let of_a = HANDED_BY_A_STAMPS.map(Option::unwrap);
    for (id, spawn, whose) in [
        ("d-own", OF_A_SPAWN, of_a),
        ("d-theirs", OF_A_SPAWN, OF_B),
        ("d-beside", "u2/implementer#0", of_a),
    ] {
        let ruled = decision(json!({"id": id, "summary": "s"}));
        seed_on_the_run(root, stamped(ruled.with_meta(META_SPAWN, spawn), whose));
    }
    let args = ["mcp", "--spawn", OF_A_SPAWN];
    let mut server = McpSession::from_command(rigger_command(root, &args, &HANDED_BY_A, root));
    let answer = server.peers(&[]);
    let ranked = ["d-own", "d-beside", "d-theirs"].map(|id| format!("decision {id} | LIVE | s"));
    assert_eq!(
        answer["result"]["structuredContent"],
        json!({"records": ranked}),
        "{answer}"
    );
}

/// WHAT IS OWED IS THE RECORD'S, WHAT STATUS ASKS IS THE RUN'S (criterion 2): given this clone's run
/// done, and another clone's newer live run on another spec, each with an obligation and a question
/// about its own spec, when a person here asks what is owed and reads the status, then `rigger owed`
/// lists both obligations and both questions, whoever recorded them, and the status names the other's
/// live run (spec 216) and then hands over this clone's run with the question about its own spec alone.
#[test]
fn owed_lists_every_runs_and_status_the_questions_of_its_own_clones_run() {
    let dir = temp_store_project();
    let root = dir.path();
    let (clone, host) = (clone_at(root).0, this_host());
    let of_a = of_this_clone("run-a", &clone, &host);
    let start = |whose: [&str; 4], spec: &str| {
        let body = json!({"run": whose[0], "criteria": [], "spec": spec});
        stamped(ev_value(TYPE_RUN_STARTED, body), whose)
    };
    let owes = |id: &str| {
        let owed = json!({"owner": "me", "reason": "r", "closes": "c"});
        decision(json!({"id": id, "summary": "later", "owed": owed}))
    };
    for event in [
        start(of_a, SPEC),
        of_u1("UnitStarted", of_a),
        start(OF_B, "specs/y.md"),
        stamped(owes("o-a"), of_a),
        stamped(owes("o-b"), OF_B),
        stamped(decision(asking_about("q-a", SPEC)), of_a),
        stamped(decision(asking_about("q-b", "specs/y.md")), OF_B),
        of_u1("UnitStarted", OF_B),
        of_u1("UnitIntegrated", of_a),
    ] {
        seed_on_the_run(root, event);
    }
    let owed = run_rigger_ok(root, &["owed"]);
    let id = |line: &str| {
        let ids = ["o-a", "o-b", "q-a", "q-b"];
        ids.into_iter().find(|id| line.contains(id))
    };
    let listed: Vec<&str> = owed.lines().filter_map(id).collect();
    assert_eq!(listed, ["o-a", "o-b", "q-a", "q-b"], "{owed}");

    let status = run_rigger_ok(root, &["status"]);
    let asked = question_lines(root, &["q-a"]);
    assert_eq!(printed_of_questions(&status), Some(Some(asked)), "{status}");
    let named = "  console: specs/y.md (run run-b in /work/b on host-b)";
    let at = |said: &str| status.lines().position(|line| line.starts_with(said));
    let (named, handed_over) = (at(named).unwrap(), at("release-ready: ").unwrap());
    assert!(named < handed_over, "{status}");
}

/// EACH OTHER RUN IS NAMED WITH ITS OWN FILES (spec 216): given this clone's run live beside those of two
/// others, each with a unit of the same name at work, when a person here reads the status, then it names
/// both others in the order they started, each with its own orchestrator, spec and files: those of its
/// units started and not landed, and none of a unit that landed, of one not started or of this clone's.
#[test]
fn a_clones_status_names_each_of_the_other_live_runs_with_the_files_of_its_own_pieces() {
    const OF_C: [&str; 4] = ["run-c", "/work/c", "host-c", "engine"];
    let dir = temp_store_project();
    let root = dir.path();
    let (clone, host) = (clone_at(root).0, this_host());
    let of_a = of_this_clone("run-a", &clone, &host);
    let start = |whose: [&str; 4], spec: &str| {
        let body = json!({"run": whose[0], "criteria": [], "spec": spec});
        stamped(ev_value(TYPE_RUN_STARTED, body), whose)
    };
    let of_unit = |type_: &str, unit: &str, files: &[&str], whose: [&str; 4]| {
        let body = json!({"id": unit, "precise": files, "safe": ["src/wide.rs"]});
        stamped(ev_value(type_, body), whose)
    };
    let radius = "BlastRadiusComputed";
    for event in [
        start(OF_C, "specs/z.md"),
        start(of_a, SPEC),
        start(OF_B, "specs/y.md"),
        of_unit(radius, "u1", &["src/a.rs"], of_a),
        of_unit(radius, "u1", &["src/b1.rs"], OF_B),
        of_unit(radius, "u2", &["src/b2.rs"], OF_B),
        of_unit(radius, "u3", &["src/b3.rs"], OF_B),
        of_unit(radius, "u1", &["src/c.rs", "src/both.rs"], OF_C),
        of_u1("UnitStarted", of_a),
        of_u1("UnitStarted", OF_B),
        of_unit("UnitStarted", "u2", &[], OF_B),
        of_u1("UnitStarted", OF_C),
        of_u1("UnitIntegrated", OF_B),
    ] {
        seed_on_the_run(root, event);
    }

    let status = run_rigger_ok(root, &["status"]);

    let heading = "live runs of other clones:";
    let named: Vec<&str> = status.lines().skip_while(|l| *l != heading).collect();
    let expected = [
        heading,
        "  engine: specs/z.md (run run-c in /work/c on host-c)",
        "      driver: not known from this machine",
        "      files: src/both.rs, src/c.rs",
        "  console: specs/y.md (run run-b in /work/b on host-b)",
        "      driver: not known from this machine",
        "      files: src/b2.rs",
    ];
    assert_eq!(named, expected, "{status}");
}
