//! Periphery for spec 211 (AN ANSWER REACHES THE AGENT ALREADY AT WORK): runs `rigger hook tell`,
//! the hook a session rigger starts runs before each of its tool calls, through the real compiled
//! binary over a real `.rigger/`, with the payload Claude Code hands such a hook on its stdin, and
//! reads what the hook prints for the session, what it leaves on the run's log and what a person then
//! reads of that with `rigger graph`.
//!
//! The first tests stand the launches of a session on the progress store themselves; the last drives
//! `rigger run`, whose own launch says where its session began.
//!
//! NOT OWNED HERE: which settings carry the hook
//! ([`crate::common::repo::assert_carries_spawn_hooks`], over the launches of `tests/cli.rs`).

use crate::common;
use common::cli::{
    courier_project, read_run_events, rigger_db, run_rigger_ok, setup_ok, stamps, with_store_file,
    ORCHESTRATOR,
};
use common::fixtures::{
    answering, append_decisions, asking_about, ev_value, not_knowing, run_started_with_spec,
    stamped, told_line, wait_until_for, with_graph_locked,
};

use std::io::Write;
use std::path::Path;
use std::process::{Child, Output, Stdio};

use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::driver::SPAWN_ENV;
use rigger::eventstore::{utc, Event, ExpectedRevision, NO_STREAM};
use rigger::progress::{SpawnLaunched, ENDED_INTERRUPTED};
use rigger::spawn::META_SPAWN;
use serde_json::{json, Value};

const SPEC: &str = "specs/x.md";
/// The builder every session here is started for, unless a step names another.
const BUILDER: &str = "u/implementer#0";
const SECOND: &str = "u/implementer#1";
const REVIEWER: &str = "u/reviewer#0";

/// What an agent at work reads ahead of what is told, spelled whole.
const TOLD: &str = "From rigger: the operator of this run has recorded what follows since your \
     session began. It is on the run's log and is told to you once. Work and judge by it from here \
     on, in place of anything earlier it contradicts.";

/// One thing that happens in a run, in order.
enum Step {
    /// The operator records a decision.
    Operator(Value),
    /// The spawn records a decision.
    Agent(&'static str, Value),
    /// A session starts for the spawn as its launch of this ordinal, under this id, continuing the
    /// session named after it, told what the log holds then.
    Starts(&'static str, u32, &'static str, Option<&'static str>),
    /// That launch ends.
    Ends(&'static str, u32, &'static str),
    /// The spawn's agent calls a tool, and is told the records of these ids, or nothing for none.
    Call(&'static str, &'static [&'static str]),
}
use Step::{Agent, Call, Ends, Operator, Starts};

/// A decision `id` that governs `governs`.
fn governing(id: &str, governs: &str) -> Value {
    json!({"id": id, "summary": format!("{id} is\nthe rule"), "governs": ["src/a.rs", governs]})
}

/// A project whose log holds a run started from [`SPEC`] and the question `q` about it.
fn a_run() -> tempfile::TempDir {
    let project = courier_project();
    append(project.path(), run_started_with_spec(SPEC));
    operator(project.path(), asking_about("q", SPEC));
    project
}

/// Append `event` to `root`'s run stream.
fn append(root: &Path, event: Event) {
    with_store_file(root, "events.db", |store| {
        store.append(rigger::run::STREAM, ExpectedRevision::Any, &[event])
    })
    .expect("the event lands");
}

/// Record `data` as the operator's decision.
fn operator(root: &Path, data: Value) {
    with_store_file(root, "events.db", |store| {
        append_decisions(store, rigger::run::STREAM, [data]);
    });
}

/// Record `launch` of the run `run` as a host does.
fn record(root: &Path, run: &str, launch: &SpawnLaunched) {
    with_store_file(root, "progress.db", |store| {
        rigger::progress_store::record_launch(store, run, launch)
    })
    .expect("the launch lands");
}

/// The revision a launch starting now is told the log up to: its newest decision's.
fn mark(root: &Path) -> i64 {
    let events = read_run_events(root);
    let newest = events.iter().rfind(|e| e.type_ == TYPE_DECISION_MADE);
    newest.map_or(NO_STREAM, |e| e.revision)
}

/// Start [`BUILDER`]'s first session, `s`, as [`Starts`] does.
fn builder_starts(root: &Path) {
    run(
        root,
        "the first session",
        vec![Starts(BUILDER, 0, "s", None)],
    );
}

/// The hook, started in `root` for `spawn`, with a `PreToolUse` payload of any tool holding `extra`
/// on its stdin.
fn hook(root: &Path, spawn: Option<&str>, extra: Value) -> Child {
    let handed: Vec<(&str, &str)> = spawn.map(|spawn| (SPAWN_ENV, spawn)).into_iter().collect();
    hook_handed(root, &handed, extra)
}

/// [`hook`] in a session whose environment is `handed`.
fn hook_handed(root: &Path, handed: &[(&str, &str)], extra: Value) -> Child {
    let mut command = common::rigger_courier();
    command
        .args(["hook", "tell"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .envs(handed.iter().copied());
    let mut payload = json!({
        "session_id": "s", "hook_event_name": "PreToolUse", "tool_name": "Read", "tool_input": {},
    });
    let fields = payload.as_object_mut().unwrap();
    fields.extend(extra.as_object().unwrap().clone());
    let mut child = command.spawn().expect("the rigger binary runs");
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(payload.to_string().as_bytes()).unwrap();
    child
}

/// What an ended hook printed: exit 0 and one JSON object, whatever it had to say.
fn printed(case: &str, out: &Output) -> Value {
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(out.status.success(), "{case}: the hook exits 0: {stderr}");
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{case}: {e}: {stdout:?} {stderr}"))
}

/// What the hook prints for a tool call of `spawn`'s agent, saying nothing on stderr.
fn call(root: &Path, spawn: &str, case: &str) -> Value {
    let out = hook(root, Some(spawn), json!({}))
        .wait_with_output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{case}: stderr");
    printed(case, &out)
}

/// NOTHING IS TOLD FROM A FILE WHOSE RECORD MOVED (spec 217): given a session at work on a local record
/// that has moved onto a server, when its agent calls a tool, then the call goes ahead with nothing
/// told, since that file could not keep that it was, and the hook says on stderr where the record went.
#[test]
fn a_session_on_the_old_file_of_a_record_that_moved_is_told_nothing_and_says_where_it_went() {
    let project = a_run();
    let root = project.path();
    builder_starts(root);
    operator(root, answering("a", "q", "go on"));
    let mark = "CREATE TABLE moved (server TEXT NOT NULL);
                INSERT INTO moved VALUES ('kurrentdb://db.example:2113')";
    rigger_db(root, "events.db").execute_batch(mark).unwrap();
    let before = read_run_events(root).len();

    let out = hook(root, Some(BUILDER), json!({}))
        .wait_with_output()
        .unwrap();

    assert_eq!(printed("a moved record", &out), json!({}));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "rigger hook tell: this local record has moved onto kurrentdb://db.example:2113 and takes no \
         more records: run `rigger reset --onto <connection string>` in this clone, naming that \
         server, to record there; the call goes ahead\n"
    );
    assert_eq!(read_run_events(root).len(), before);
}

/// The answer of a hook that adds `words` to the call and leaves whether it runs to the host.
fn adding(words: &str) -> Value {
    json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext": words}})
}

/// How a governing decision is told.
fn decision_row(id: &str, at: &str, record: &str) -> String {
    format!(
        "\n- The operator's decision {id}, which governs this run's spec, as recorded at {at}: \
         {record}"
    )
}

/// The latest record under `id` in `events`.
fn recorded<'a>(events: &'a [Event], id: &str) -> &'a Event {
    let holds = |e: &&Event| e.decode::<Value>().is_some_and(|data| data["id"] == id);
    events.iter().rfind(holds).expect("a recorded id")
}

/// The words telling an agent the latest records of `ids` on `root`'s log: an answer as an agent
/// that starts later is given its question, a decision as its own record.
fn words(root: &Path, ids: &[&str]) -> String {
    let events = read_run_events(root);
    let asked = rigger::questions::asked(&events);
    let row = |id: &&str| {
        let event = recorded(&events, id);
        let data: Value = event.decode().unwrap();
        match data["answer"]["question"].as_str() {
            Some(question) => {
                let asked = asked.iter().find(|q| q.id == question).unwrap();
                let says = data["answer"]["says"].as_str();
                let line = rigger::questions::one_line(asked);
                format!("\n- {}", told_line(&line, says))
            }
            None => {
                let record = String::from_utf8(event.data.clone()).unwrap();
                decision_row(id, &utc(event.recorded_at), &record)
            }
        }
    };
    TOLD.to_string() + &ids.iter().map(row).collect::<String>()
}

/// Walk `steps` over `root`, asserting what each call is told.
fn run(root: &Path, case: &str, steps: Vec<Step>) {
    for (n, step) in steps.into_iter().enumerate() {
        match step {
            Operator(data) => operator(root, data),
            Agent(spawn, data) => append(
                root,
                ev_value(TYPE_DECISION_MADE, data).with_meta(META_SPAWN, spawn),
            ),
            Starts(spawn, launch, session, from) => record(
                root,
                "r",
                &SpawnLaunched {
                    spawn: spawn.to_string(),
                    launch,
                    session_id: session.to_string(),
                    resumed_from: from.map(str::to_string),
                    revision: Some(mark(root)),
                    ..Default::default()
                },
            ),
            Ends(spawn, launch, session) => {
                let end = SpawnLaunched::closed(spawn, launch, session, ENDED_INTERRUPTED, "");
                record(root, "r", &end);
            }
            Call(spawn, ids) => {
                let case = format!("{case}, step {n}");
                let expected = match ids {
                    [] => json!({}),
                    ids => adding(&words(root, ids)),
                };
                assert_eq!(call(root, spawn, &case), expected, "{case}");
            }
        }
    }
}

/// AN AGENT AT WORK IS GIVEN EACH ANSWER AND GOVERNING DECISION THE OPERATOR RECORDS AFTER ITS
/// SESSION BEGAN, by its next tool call, whole and once: GIVEN each run below, WHEN an agent of it
/// calls a tool, THEN it is told exactly the records the step names, in the order recorded.
#[test]
fn an_agent_at_work_is_given_each_answer_and_ruling_recorded_since_its_session_began() {
    let begins = || Starts(BUILDER, 0, "s", None);
    let answer = |id, says| Operator(answering(id, "q", says));
    let rules = |id| Operator(governing(id, SPEC));
    let cases: Vec<(&str, Vec<Step>)> = vec![
        ("nothing recorded", vec![begins(), Call(BUILDER, &[])]),
        (
            "an answer, then a ruling, each told once",
            vec![
                begins(),
                answer("a-1", "wait"),
                Call(BUILDER, &["a-1"]),
                Call(BUILDER, &[]),
                rules("d-1"),
                Call(BUILDER, &["d-1"]),
                Call(BUILDER, &[]),
            ],
        ),
        (
            "several at once, in the order recorded",
            vec![
                begins(),
                rules("d-1"),
                answer("a-1", "wait"),
                rules("d-2"),
                Call(BUILDER, &["d-1", "a-1", "d-2"]),
                Call(BUILDER, &[]),
            ],
        ),
        (
            "what was recorded before the session began",
            vec![
                answer("a-0", "wait"),
                rules("d-0"),
                begins(),
                Call(BUILDER, &[]),
                rules("d-1"),
                Call(BUILDER, &["d-1"]),
            ],
        ),
        (
            "an I-do-not-know settles nothing, and re-tells no answer it follows",
            vec![
                begins(),
                Operator(not_knowing("a-1", "q")),
                Call(BUILDER, &[]),
                answer("a-2", "wait"),
                Operator(not_knowing("a-3", "q")),
                Call(BUILDER, &["a-2"]),
                Operator(not_knowing("a-4", "q")),
                Call(BUILDER, &[]),
            ],
        ),
        (
            "of two answers before the next call, the one that stands; a later one is told",
            vec![
                begins(),
                answer("a-1", "wait"),
                answer("a-2", "go on"),
                Call(BUILDER, &["a-2"]),
                Call(BUILDER, &[]),
                answer("a-3", "wait"),
                Call(BUILDER, &["a-3"]),
            ],
        ),
        (
            "a ruling restated under its id is a new record",
            vec![
                begins(),
                rules("d-1"),
                Call(BUILDER, &["d-1"]),
                Operator(json!({"id": "d-1", "summary": "changed", "governs": [SPEC]})),
                Call(BUILDER, &["d-1"]),
                Call(BUILDER, &[]),
            ],
        ),
        (
            "the spec named another way",
            vec![
                begins(),
                Operator(governing("d-1", "./specs/x.md")),
                Operator(governing("d-2", "specs/x.md:12-14")),
                Call(BUILDER, &["d-1", "d-2"]),
            ],
        ),
        (
            "what is not the operator's, or not about this run's spec",
            vec![
                begins(),
                Agent(REVIEWER, governing("d-1", SPEC)),
                Agent(REVIEWER, answering("a-1", "q", "wait")),
                Operator(governing("d-2", "specs/xy.md")),
                Operator(json!({"id": "d-3", "summary": "governs nothing"})),
                Operator(asking_about("q-other", "specs/y.md")),
                Operator(answering("a-other", "q-other", "wait")),
                Operator(asking_about("q-open", SPEC)),
                Call(BUILDER, &[]),
            ],
        ),
        (
            "each session at work is told for itself",
            vec![
                begins(),
                Starts(REVIEWER, 0, "r", None),
                rules("d-1"),
                Call(REVIEWER, &["d-1"]),
                Call(BUILDER, &["d-1"]),
                Call(REVIEWER, &[]),
            ],
        ),
        (
            "a session another spawn continues, which its launch told the answers alone",
            vec![
                begins(),
                rules("d-1"),
                Call(BUILDER, &["d-1"]),
                Ends(BUILDER, 0, "s"),
                answer("a-1", "wait"),
                rules("d-2"),
                Starts(SECOND, 0, "s", Some("s")),
                Call(SECOND, &["d-2"]),
                Call(SECOND, &[]),
            ],
        ),
        (
            "a relaunch that forks the session holds what that one was told",
            vec![
                begins(),
                rules("d-1"),
                answer("a-1", "wait"),
                Call(BUILDER, &["d-1", "a-1"]),
                Ends(BUILDER, 0, "s"),
                rules("d-2"),
                Starts(BUILDER, 1, "fork", Some("s")),
                Call(BUILDER, &["d-2"]),
                Ends(BUILDER, 1, "fork"),
                Starts(BUILDER, 2, "again", Some("fork")),
                Call(BUILDER, &[]),
            ],
        ),
        (
            "a relaunch with a session of its own began when it did",
            vec![
                begins(),
                rules("d-1"),
                Ends(BUILDER, 0, "s"),
                Starts(BUILDER, 1, "new", None),
                Call(BUILDER, &[]),
                rules("d-2"),
                Call(BUILDER, &["d-2"]),
            ],
        ),
        (
            "a session that is over, and one the run never started",
            vec![
                begins(),
                rules("d-1"),
                Ends(BUILDER, 0, "s"),
                Call(BUILDER, &[]),
                Call(REVIEWER, &[]),
            ],
        ),
    ];
    for (case, steps) in cases {
        let project = a_run();
        run(project.path(), case, steps);
    }
}

/// WHAT WAS TOLD IS ON THE RUN'S LOG: one decision of the agent's spawn, under an id of its own,
/// naming the session and each record by id and position, and holding none of the operator's words.
/// A call told nothing writes nothing.
#[test]
fn what_a_session_was_told_is_one_entry_on_the_runs_log() {
    let project = a_run();
    let root = project.path();
    builder_starts(root);
    operator(root, answering("a-1", "q", "wait"));
    operator(root, governing("d-1", SPEC));
    let before = read_run_events(root);
    let at = |id: &str| recorded(&before, id).position;
    let (answer, ruling) = (at("a-1"), at("d-1"));
    call(root, BUILDER, "both due");
    call(root, BUILDER, "nothing due");

    let after = read_run_events(root);
    let [entry] = &after[before.len()..] else {
        panic!("one entry past {}: {after:?}", before.len());
    };
    assert_eq!(
        (
            entry.type_.as_str(),
            entry.meta.get(META_SPAWN).map(String::as_str),
            entry.decode::<Value>().unwrap(),
        ),
        (
            TYPE_DECISION_MADE,
            Some(BUILDER),
            json!({
                "id": format!("told-s-{ruling}"),
                "summary": format!(
                    "Told session s of {BUILDER}, at work: a-1 (position {answer}), d-1 (position \
                     {ruling})"
                ),
                "told": {
                    "session": "s",
                    "records": [
                        {"id": "a-1", "position": answer}, {"id": "d-1", "position": ruling},
                    ],
                },
            }),
        )
    );
}

/// A PERSON CAN SEE THAT AN ANSWER ARRIVED: GIVEN two sessions at work, one told a ruling and one
/// told that ruling and an answer, and a second ruling recorded that no session has called a tool
/// since, WHEN a person who knows the id of an operator's record looks it up, THEN each session
/// given it shows as one entry, which `rigger graph --show` prints naming the session, its agent and
/// every record given; a record given to no session shows none.
#[test]
fn a_person_reads_which_session_was_given_which_record() {
    let project = a_run();
    let root = project.path();
    setup_ok(root, &[]);
    run(
        root,
        "two sessions told",
        vec![
            Starts(BUILDER, 0, "s", None),
            Starts(REVIEWER, 0, "r", None),
            Operator(governing("alpha-ruling", SPEC)),
            Call(BUILDER, &["alpha-ruling"]),
            Operator(answering("bravo-answer", "q", "go on")),
            Call(REVIEWER, &["alpha-ruling", "bravo-answer"]),
        ],
    );
    // The hook folds no graph: the run's next record takes the entries in.
    let unheard = governing("delta-unheard", SPEC).to_string();
    run_rigger_ok(root, &["emit", TYPE_DECISION_MADE, &unheard]);
    let events = read_run_events(root);
    let at = |id: &str| recorded(&events, id).position;
    let (ruling, answer) = (at("alpha-ruling"), at("bravo-answer"));
    let builders = format!("told-s-{ruling}");
    let reviewers = format!("told-r-{answer}");

    let entries_naming = |id: &str| {
        let found = run_rigger_ok(root, &["graph", "--lookup", id]);
        let mut entries: Vec<String> = (found.lines())
            .filter_map(|line| line.strip_prefix("- prose:decision "))
            .filter_map(|row| row.split_once(": "))
            .map(|(entry, _)| entry.to_string())
            .filter(|entry| entry.starts_with("told-"))
            .collect();
        entries.sort();
        entries
    };
    for (id, expected) in [
        ("alpha-ruling", vec![&reviewers, &builders]),
        ("bravo-answer", vec![&reviewers]),
        ("delta-unheard", vec![]),
    ] {
        assert_eq!(
            entries_naming(id).iter().collect::<Vec<_>>(),
            expected,
            "{id}"
        );
    }

    for (entry, summary) in [
        (
            &builders,
            format!("Told session s of {BUILDER}, at work: alpha-ruling (position {ruling})"),
        ),
        (
            &reviewers,
            format!(
                "Told session r of {REVIEWER}, at work: alpha-ruling (position {ruling}), \
                 bravo-answer (position {answer})"
            ),
        ),
    ] {
        let shown = run_rigger_ok(root, &["graph", "--show", entry]);
        let body = shown.split_once('\n').map(|(_label, body)| body);
        assert_eq!(
            body,
            Some(&*format!(
                "show {entry}\n  kind decision   degree 0\n  summary {summary}\n"
            )),
            "{entry}"
        );
    }
}

/// AN AGENT IS TOLD OF ITS OWN RUN (spec 215): GIVEN two clones' runs live on one record, each of its
/// own spec and with a builder of one name at work, WHEN an answer about each spec and a ruling that
/// governs each are recorded, one of each run's in the other's clone, and both builders call a tool,
/// THEN each is told what is about its own run's spec, whichever clone recorded it, and nothing of the
/// other's, once, and what it was told is on the log as its own run's.
#[test]
fn builders_of_one_name_in_two_live_runs_are_each_told_what_is_about_their_own_runs_spec() {
    const OTHER_SPEC: &str = "specs/y.md";
    let project = courier_project();
    let root = project.path();
    let of_a = ["run-a", "/work/a", "host-a", "engine"];
    let of_b = ["run-b", "/work/b", "host-b", "console"];
    let decided =
        |data: Value, whose| append(root, stamped(ev_value(TYPE_DECISION_MADE, data), whose));
    for (whose, spec, question) in [(of_a, SPEC, "q-a"), (of_b, OTHER_SPEC, "q-b")] {
        let start = json!({"run": whose[0], "criteria": [], "spec": spec});
        append(root, stamped(ev_value("RunStarted", start), whose));
        decided(asking_about(question, spec), whose);
    }
    for [run, ..] in [of_a, of_b] {
        let launch = SpawnLaunched {
            spawn: BUILDER.to_string(),
            session_id: format!("s-{run}"),
            revision: Some(mark(root)),
            ..Default::default()
        };
        record(root, run, &launch);
    }
    decided(answering("a-of-a", "q-a", "wait"), of_b);
    decided(governing("d-of-b", OTHER_SPEC), of_a);
    decided(governing("d-of-a", SPEC), of_a);
    decided(answering("a-of-b", "q-b", "go on"), of_b);

    for (whose, ids) in [(of_a, ["a-of-a", "d-of-a"]), (of_b, ["d-of-b", "a-of-b"])] {
        let vars = ["RIGGER_RUN", "RIGGER_CLONE", "RIGGER_HOST", ORCHESTRATOR];
        let handed: Vec<_> = (vars.into_iter().zip(whose))
            .chain([(SPAWN_ENV, BUILDER)])
            .collect();
        let expected = adding(&words(root, &ids));
        let before = read_run_events(root).len();
        let told = [(); 2].map(|()| {
            let hook = hook_handed(root, &handed, json!({}));
            printed(whose[0], &hook.wait_with_output().unwrap())
        });
        assert_eq!(told, [expected, json!({})], "{}", whose[0]);
        let left = read_run_events(root).split_off(before);
        let left: Vec<_> = left.iter().map(stamps).collect();
        assert_eq!(left, [whose.map(Some)], "one telling, of {}", whose[0]);
    }
}

/// THE RECORD OF A TELLING IS NO RULING: `rigger peers` and `rigger prime` print the same before a
/// session is told and after.
#[test]
fn what_a_session_was_told_is_not_listed_among_the_decisions() {
    let project = a_run();
    let root = project.path();
    builder_starts(root);
    operator(root, governing("d-1", SPEC));
    let listed = || [["peers"], ["prime"]].map(|verb| run_rigger_ok(root, &verb));
    let before = listed();
    call(root, BUILDER, "told");
    assert_eq!(read_run_events(root).len(), 4, "the telling is on the log");
    assert_eq!(listed(), before);
}

/// CALLS MADE AT ONCE TELL A RECORD ONCE: of the hooks of several calls, one adds the words.
#[test]
fn calls_made_at_once_are_told_a_record_once() {
    let project = a_run();
    let root = project.path();
    builder_starts(root);
    operator(root, governing("d-1", SPEC));
    let hooks: Vec<Child> = (0..6)
        .map(|_| hook(root, Some(BUILDER), json!({})))
        .collect();
    let mut told: Vec<Value> = hooks
        .into_iter()
        .map(|hook| printed("at once", &hook.wait_with_output().unwrap()))
        .collect();
    told.retain(|answer| *answer != json!({}));
    assert_eq!(told, [adding(&words(root, &["d-1"]))]);
}

/// THE WORDS WAIT ON NO GRAPH: GIVEN a project set up, a ruling due and another writer holding the graph's write lock
/// for as long as the call lasts, WHEN the agent calls a tool, THEN it has the whole words within ten
/// seconds, of the sixty the host gives the hook, and its next call is told nothing. The graph holds
/// what the session was told once the next record of the run is folded.
#[test]
fn a_graph_another_writer_holds_keeps_no_words_back() {
    let project = a_run();
    let root = project.path();
    setup_ok(root, &[]);
    builder_starts(root);
    let emit = |data: Value| run_rigger_ok(root, &["emit", TYPE_DECISION_MADE, &data.to_string()]);
    emit(governing("d-1", SPEC));
    let ruling = read_run_events(root).last().unwrap().position;
    let graph = root.join(".rigger/graph.db");
    assert!(graph.is_file(), "setup made the graph");

    let (first, in_time, next) = with_graph_locked(&graph, || {
        let mut first = hook(root, Some(BUILDER), json!({}));
        let in_time = wait_until_for(400, || matches!(first.try_wait(), Ok(Some(_))));
        (first, in_time, call(root, BUILDER, "the next call"))
    });
    let first = printed("the first call", &first.wait_with_output().unwrap());
    assert_eq!(first, adding(&words(root, &["d-1"])));
    assert!(in_time, "the words came only once the graph was let go");
    assert_eq!(next, json!({}));

    let told = format!("told-s-{ruling}");
    emit(json!({"id": "d-2", "summary": "a later record"}));
    let found = run_rigger_ok(root, &["graph", "--lookup", "d-1"]);
    assert!(found.contains(&told), "{told} is in the graph: {found}");
}

/// WORDS LONGER THAN THE HOST ADDS WHOLE REFUSE THE ONE CALL, whole, beside a note of where each
/// record is read: the host adds 10,000 UTF-16 units and cuts one more to a preview.
#[test]
fn words_too_long_to_come_beside_a_call_come_as_its_refusal() {
    let units = |text: &str| text.encode_utf16().count();
    let told = |summary: &str| json!({"id": "d-1", "summary": summary, "governs": [SPEC]});
    let at = "2026-12-28T00:00:00Z";
    let bare = TOLD.to_string() + &decision_row("d-1", at, &told("\u{1f600}").to_string());
    for (case, total) in [("the most the host adds", 10_000), ("one more", 10_001)] {
        let project = a_run();
        let root = project.path();
        builder_starts(root);
        let padding = "x".repeat(total - units(&bare));
        operator(root, told(&format!("\u{1f600}{padding}")));
        let words = words(root, &["d-1"]);
        assert_eq!(units(&words), total, "{case}: the words' length");
        let expected = if total == 10_000 {
            adding(&words)
        } else {
            json!({"hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": format!(
                    "This call was not run, only because the words below are too long to come \
                     beside its result. Read them, then make the call again.\n\n{words}"
                ),
                "additionalContext":
                    "rigger refused this call to give you what the operator has recorded since \
                     your session began: d-1. If the refusal you see does not hold it, read each \
                     id with the rigger_graph tool's `show`. Then make the call again.",
            }})
        };
        assert_eq!(call(root, BUILDER, case), expected, "{case}");
        assert_eq!(
            call(root, BUILDER, case),
            json!({}),
            "{case}: the call again"
        );
    }
}

/// A CALL WITH NO ONE TO TELL TELLS NOTHING AND WRITES NOTHING: a helper's, whose words would reach
/// the helper alone, one outside a spawn, one of a session whose launch does not say where it began,
/// as an older binary recorded it, and one of a run with no spec. The agent's own next call is told
/// all the same.
#[test]
fn a_helpers_call_and_one_outside_a_run_of_a_spec_are_told_nothing() {
    let project = a_run();
    let root = project.path();
    builder_starts(root);
    operator(root, governing("d-1", SPEC));
    let before = read_run_events(root).len();
    let told = |spawn, extra| {
        let out = hook(root, spawn, extra).wait_with_output().unwrap();
        printed("no one to tell", &out)
    };
    assert_eq!(
        told(Some(BUILDER), json!({"agent_id": "helper"})),
        json!({})
    );
    assert_eq!(told(None, json!({})), json!({}));
    assert_eq!(told(Some(""), json!({})), json!({}));
    let unmarked = SpawnLaunched {
        spawn: REVIEWER.to_string(),
        session_id: "r".to_string(),
        ..Default::default()
    };
    record(root, "r", &unmarked);
    assert_eq!(
        told(Some(REVIEWER), json!({})),
        json!({}),
        "a launch that names no mark"
    );
    assert_eq!(read_run_events(root).len(), before);
    assert_eq!(
        told(Some(BUILDER), json!({"agent_id": null})),
        adding(&words(root, &["d-1"]))
    );

    append(root, run_started_with_spec(""));
    operator(root, governing("d-2", SPEC));
    assert_eq!(
        told(Some(BUILDER), json!({})),
        json!({}),
        "a run of no spec"
    );
}

/// A HOOK THAT CANNOT READ LETS THE CALL GO: over a log that is no store it exits 0 saying nothing
/// to the session, and says why on stderr.
#[test]
fn a_log_that_cannot_be_read_holds_no_call_up() {
    let project = a_run();
    let root = project.path();
    builder_starts(root);
    for file in ["events.db-wal", "events.db-shm"] {
        let _ = std::fs::remove_file(root.join(".rigger").join(file));
    }
    std::fs::write(root.join(".rigger/events.db"), "no store at all").unwrap();
    let out = hook(root, Some(BUILDER), json!({}))
        .wait_with_output()
        .unwrap();
    assert_eq!(printed("no store", &out), json!({}));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.starts_with("rigger hook tell: ") && stderr.ends_with("; the call goes ahead\n"),
        "{stderr}"
    );
}

/// IN A RUN `rigger run` DRIVES: given an answer and a ruling recorded before the run, when the
/// operator answers again and rules while the builder's session is at work, then the hook of its
/// next tool call gives it those two alone, and the hook of the one after nothing.
#[cfg(unix)]
#[test]
fn a_session_of_a_driven_run_is_told_what_is_recorded_while_it_works() {
    use common::cli::{handed_over, run_on_arms, write_spec_project, ISOLATED_WORKER};
    const WORKFLOW: &str = r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
stages:
  implement:
    agent: worker
    strategy: fan-out
    gates: [ok]
    on_pass: merge
    review: { adjudicator: judge }
"#;
    let judge = "---\nid: judge\nmodel: sonnet\ntools: [Read]\n---\nJudge it.\n";
    let dir = common::fixtures::temp_git_project_with_commit();
    let root = dir.path();
    let spec = "# X\n\n## Done when\n\n- [ ] It works\n";
    let agents = [("worker", ISOLATED_WORKER), ("judge", judge)];
    write_spec_project(root, &agents, WORKFLOW, SPEC, spec);
    common::fixtures::commit_definitions(root);
    common::cli::init_event_log(root);
    operator(root, asking_about("q", SPEC));
    operator(root, answering("a-0", "q", "wait"));
    operator(root, governing("d-0", SPEC));
    let bin = common::rigger_bin();
    let bin = bin.display();
    let arms = format!(
        r#"  *"Do the unit."*)
    record() {{ env -u RIGGER_SPAWN '{bin}' emit DecisionMade "$1" > /dev/null; }}
    tell() {{ printf '%s' '{{"tool_name":"Read","tool_input":{{}}}}' | '{bin}' hook tell; }}
    record '{answer}'
    record '{ruling}'
    tell > "$here/told-first"
    tell > "$here/told-second"
    echo "pub fn work() {{}}" > work.rs
    echo '{done}'
    ;;
  *"Judge it."*) echo '{{"verdict":"approve"}}' ;;
"#,
        answer = answering("a-1", "q", "go on"),
        ruling = governing("d-1", SPEC),
        done = handed_over("done"),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run", SPEC], scratch.path(), &arms);
    assert!(ok, "the run lands; stderr:\n{err}\nstdout:\n{out}");
    let told = ["told-first", "told-second"].map(|file| {
        let printed = std::fs::read_to_string(fake.path().join("bin").join(file)).unwrap();
        serde_json::from_str::<Value>(&printed)
            .unwrap_or_else(|e| panic!("{file}: {e}: {printed:?}; stderr:\n{err}"))
    });
    assert_eq!(told, [adding(&words(root, &["a-1", "d-1"])), json!({})]);
}
