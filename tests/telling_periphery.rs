//! Periphery for spec 211 (AN ANSWER REACHES THE AGENT ALREADY AT WORK): runs `rigger hook tell`,
//! the hook a session rigger starts runs before each of its tool calls, through the real compiled
//! binary over a real `.rigger/`, with the payload Claude Code hands such a hook on its stdin, and
//! reads what the hook prints for the session, what it leaves on the run's log and what a person then
//! reads of that with `rigger graph`. And for spec 225, criteria 2 and 3: the same hook, `rigger say --read`
//! and the `rigger_messages` tool give an agent at work each message about a file its piece's criteria
//! name, and each decision about one that an agent of another piece records. And for spec 314: which of
//! the operator's decisions on its spec a launch sends its session, so that each is given once. And for
//! spec 241, criterion 2: the owner's answer, a line of his passed on or one emitted under his name. And for
//! spec 242, criterion 3: an answer a call leaves out is entered for its session apart from what it was told.
//! And for spec 245, criterion 3: where more is due than the host shows beside a call, each call is told a
//! page of it, behind how many stay unread, and none is refused.
//!
//! Most tests stand the launches of a session on the progress store themselves; those of a driven run
//! drive `rigger run`, whose own launch says where its session began.
//!
//! NOT OWNED HERE: which settings carry the hook
//! ([`crate::common::repo::assert_carries_spawn_hooks`], over the launches of `tests/cli.rs`).

use crate::common;
use common::cli::{
    courier_project, decided_row, handed, hook_adding as adding, hook_handed,
    hook_printed as printed, launch_mark as mark, message_line, read_run_events,
    record_launch as record, recorded, release_the_unit, rigger_command, rigger_db,
    run_on_arms_beside_with, run_rigger_envs_ok, run_rigger_ok, say_with, session_starts, setup_ok,
    stamps, this_host, two_at_once, unit_started, with_store_file, write_a_spec_that_names_code,
    ORCHESTRATOR, SAID_AT_WORK as SAID,
};
use common::fixtures::{
    answering, append_decisions, asking_about, decision_line, ev_value, handing_over, not_knowing,
    obligation, run_started_with_spec, stamped, told_line, too_long_to_tell, units, wait_until_for,
    with_graph_locked, with_unread, STAMPS,
};
use common::mcp::{as_text, messages_given, McpSession};

use std::path::Path;
use std::process::Child;

use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::driver::SPAWN_ENV;
use rigger::eventstore::{utc, Event, ExpectedRevision};
use rigger::messages::{sent, Named, Saying, TypedLine};
use rigger::progress::{SpawnLaunched, ENDED_INTERRUPTED};
use rigger::run::live::{LiveRun, Meeting};
use rigger::run::stamp::Stamp;
use rigger::spawn::META_SPAWN;
use rigger_domain::telling::{LEFT_OUT_SUMMARY, TOLD_SUMMARY};
use serde_json::{json, Value};

const SPEC: &str = "specs/x.md";
/// The builder every session here is started for, unless a step names another.
const BUILDER: &str = "u/implementer#0";
const SECOND: &str = "u/implementer#1";
const REVIEWER: &str = "u/reviewer#0";

/// What an agent at work reads ahead of what is told.
const TOLD: &str = rigger_domain::prompt_surface::TELLING;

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

/// Start [`BUILDER`]'s first session, `s`, as [`Starts`] does.
fn builder_starts(root: &Path) {
    run(
        root,
        "the first session",
        vec![Starts(BUILDER, 0, "s", None)],
    );
}

/// [`session_starts`] in `root`, whose own record its run is on.
fn starts(root: &Path, run: &str, spawn: &str, session: &str, from: Option<&str>) {
    session_starts(root, root, run, spawn, session, from);
}

/// Whose a run is: its id, its clone's path and host, and the orchestrator that started it.
type Whose = [&'static str; 4];
const OURS: Whose = ["run-a", "/work/a", "host-a", "engine"];
const THEIRS: Whose = ["run-b", "/work/b", "host-b", "console"];

/// The hook, started in `root` for `spawn`, with a `PreToolUse` payload of any tool holding `extra`
/// on its stdin.
fn hook(root: &Path, spawn: Option<&str>, extra: Value) -> Child {
    let handed: Vec<(&str, &str)> = spawn.map(|spawn| (SPAWN_ENV, spawn)).into_iter().collect();
    hook_handed(root, &handed, extra)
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

/// How a governing decision is told.
fn decision_row(id: &str, at: &str, record: &str) -> String {
    format!("\n- {}", decision_line(id, at, record))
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
            "a handing over to the owner settles nothing, and holds back no answer that follows it",
            vec![
                begins(),
                Operator(handing_over("h-1", "q", "only he knows")),
                Call(BUILDER, &[]),
                answer("a-1", "wait"),
                Call(BUILDER, &["a-1"]),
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
            "an answer left out is never told, and holds back no answer about this run's spec",
            vec![
                Operator(asking_about("q-other", "specs/y.md")),
                begins(),
                Starts(REVIEWER, 0, "r", None),
                Operator(answering("a-other", "q-other", "wait")),
                Call(BUILDER, &[]),
                answer("a-1", "wait"),
                Call(BUILDER, &["a-1"]),
                Operator(answering("a-other-2", "q-other", "go on")),
                Call(BUILDER, &[]),
                Call(REVIEWER, &["a-1"]),
                Call(REVIEWER, &[]),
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

/// AN AGENT AT WORK IS GIVEN THE OWNER'S ANSWER (spec 241): given a question about its run's spec handed to the
/// owner since its session began, when his answer is a line of his passed on, or is emitted under his name, then
/// its next tool call gives it that answer, once, as his, in his words; and his "I don't know", and a word of
/// his that answers nothing, give it nothing.
#[test]
fn an_agent_at_work_is_given_the_owners_answer_once_as_his() {
    let passed = |text: &str, answers: Option<&str>| {
        let line = TypedLine {
            id: text.to_string(),
            text: text.to_string(),
            at: std::time::SystemTime::now(),
            clock: String::new(),
        };
        let by = Stamp::of_clone("/work/b", "host-b", Some("engine".to_string()));
        let saying = Saying::passing_on(line, answers.map(str::to_string));
        let (id, event) = sent(
            &uuid::Uuid::new_v4().to_string(),
            &saying,
            &by,
            None,
            None,
            &Named::new(),
            &[].into(),
        );
        (id, by.mark(event))
    };
    let emitted = |id: &str, data: Value| {
        let data = common::fixtures::named(data, "The owner");
        (id.to_string(), ev_value(TYPE_DECISION_MADE, data))
    };
    for (case, (id, event), is_told) in [
        ("a line of his", passed("go on, both", Some("q")), true),
        (
            "under his name",
            emitted("a-1", answering("a-1", "q", "go on")),
            true,
        ),
        ("his I don't know", passed("I don't know", Some("q")), false),
        (
            "the same under his name",
            emitted("a-1", not_knowing("a-1", "q")),
            false,
        ),
        ("a word that answers nothing", passed("go on", None), false),
    ] {
        let project = a_run();
        let root = project.path();
        builder_starts(root);
        operator(root, handing_over("h-1", "q", "only he knows"));
        append(root, event);
        let expected = match is_told {
            true => adding(&words(root, &[&id])),
            false => json!({}),
        };
        assert_eq!(call(root, BUILDER, case), expected, "{case}");
        assert_eq!(call(root, BUILDER, case), json!({}), "{case}, again");
        if is_told {
            let said = expected.to_string();
            let as_his = format!("{id} answered by the owner at ");
            assert!(said.contains(&as_his), "{case}: {said}");
        }
    }
}

/// WHAT A SESSION'S LOOK DEALT WITH IS ON THE RUN'S LOG: one decision of the agent's spawn, under an id of
/// its own, naming the session and each record by id and position, and holding none of the operator's words:
/// those it was told, and apart from them, in its data and its summary, each answer the look left out (spec
/// 242), one about another spec or one replaced. The call after it writes nothing.
#[test]
fn what_a_session_was_told_and_what_its_look_left_out_are_one_entry_on_the_runs_log() {
    let answer = |id, question| answering(id, question, "wait");
    let other = || answer("a-other", "q-other");
    // (what the operator records once the session is at work, what it is told, what the look leaves out)
    type Ids = &'static [&'static str];
    let rows: [(Vec<Value>, Ids, Ids); 4] = [
        (
            vec![answer("a-1", "q"), governing("d-1", SPEC)],
            &["a-1", "d-1"],
            &[],
        ),
        (vec![other()], &[], &["a-other"]),
        (
            vec![answer("a-1", "q"), answer("a-2", "q")],
            &["a-2"],
            &["a-1"],
        ),
        (
            vec![answer("a-1", "q"), answer("a-2", "q"), other()],
            &["a-2"],
            &["a-1", "a-other"],
        ),
    ];
    for (recorded_since, told, left_out) in rows {
        let case = format!("{told:?} told, {left_out:?} left out");
        let project = a_run();
        let root = project.path();
        operator(root, asking_about("q-other", "specs/y.md"));
        builder_starts(root);
        for data in recorded_since {
            operator(root, data);
        }
        let before = read_run_events(root);
        call(root, BUILDER, &case);
        call(root, BUILDER, &case);

        let after = read_run_events(root);
        let [entry] = &after[before.len()..] else {
            panic!("{case}: one entry past {}: {after:?}", before.len());
        };
        let at = |id: &str| recorded(&before, id).position;
        let held = |ids: Ids| -> Vec<Value> {
            let record = |id: &&str| json!({"id": id, "position": at(id)});
            ids.iter().map(record).collect()
        };
        let said = |lead: &str, ids: Ids| {
            let named: Vec<String> = (ids.iter())
                .map(|id| format!("{id} (position {})", at(id)))
                .collect();
            let named = named.join(", ");
            (!ids.is_empty()).then(|| format!("{lead} session s of {BUILDER}, at work: {named}"))
        };
        let summary: Vec<String> = [said(TOLD_SUMMARY, told), said(LEFT_OUT_SUMMARY, left_out)]
            .into_iter()
            .flatten()
            .collect();
        let id = match told.last() {
            Some(last) => format!("told-s-{}", at(last)),
            None => format!("left-out-s-{}", at(left_out.last().unwrap())),
        };
        let mut holds = json!({"session": "s", "records": held(told)});
        if !left_out.is_empty() {
            holds["left_out"] = json!(held(left_out));
        }
        assert_eq!(
            (
                entry.type_.as_str(),
                entry.meta.get(META_SPAWN).map(String::as_str),
                entry.decode::<Value>().unwrap(),
            ),
            (
                TYPE_DECISION_MADE,
                Some(BUILDER),
                json!({"id": id, "summary": summary.join(". "), "told": holds}),
            ),
            "{case}"
        );
    }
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
    let (of_a, of_b) = (OURS, THEIRS);
    let decided =
        |data: Value, whose| append(root, stamped(ev_value(TYPE_DECISION_MADE, data), whose));
    for (whose, spec, question) in [(of_a, SPEC, "q-a"), (of_b, OTHER_SPEC, "q-b")] {
        let start = json!({"run": whose[0], "criteria": [], "spec": spec});
        append(root, stamped(ev_value("RunStarted", start), whose));
        decided(asking_about(question, spec), whose);
    }
    for [run, ..] in [of_a, of_b] {
        starts(root, run, BUILDER, &format!("s-{run}"), None);
    }
    decided(answering("a-of-a", "q-a", "wait"), of_b);
    decided(governing("d-of-b", OTHER_SPEC), of_a);
    decided(governing("d-of-a", SPEC), of_a);
    decided(answering("a-of-b", "q-b", "go on"), of_b);

    for (whose, ids) in [(of_a, ["a-of-a", "d-of-a"]), (of_b, ["d-of-b", "a-of-b"])] {
        let handed = handed(whose, BUILDER);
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
/// session's look and after, whether it was told a ruling or only left an answer out (spec 242).
#[test]
fn what_a_session_was_told_or_had_left_out_is_not_listed_among_the_decisions() {
    for (case, data) in [
        ("told", governing("d-1", SPEC)),
        ("left out", answering("a-other", "q-other", "wait")),
    ] {
        let project = a_run();
        let root = project.path();
        operator(root, asking_about("q-other", "specs/y.md"));
        builder_starts(root);
        operator(root, data);
        let listed = || [["peers"], ["prime"]].map(|verb| run_rigger_ok(root, &verb));
        let before = listed();
        call(root, BUILDER, case);
        let entries = read_run_events(root).len();
        assert_eq!(entries, 5, "{case}: the entry is on the log");
        assert_eq!(listed(), before, "{case}");
    }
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

/// A CALL WITH NO ONE TO TELL TELLS NOTHING AND WRITES NOTHING: a helper's, whose words would reach
/// the helper alone, one outside a spawn, one of a session whose launch does not say where it began,
/// as an older binary recorded it, and one of a run with no spec. The agent's own next call is told
/// all the same. The one outside a spawn is an orchestrator's session, whose first look enters the receipt
/// that says where it starts among the messages, once (spec 245).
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
    let entered = &read_run_events(root)[before..];
    let receipts: Vec<bool> = entered
        .iter()
        .map(|entry| rigger_domain::telling::receipt_of(entry).is_some())
        .collect();
    assert_eq!(receipts, [true], "the orchestrator's session's, alone");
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
/// next tool call gives it those two alone, and the hook of the one after nothing. What was recorded before a
/// session closes its prompt: the rulings (spec 314), then the question with the answer that stands, those of
/// before the run for the builder, and the two since with them for the judge.
#[cfg(unix)]
#[test]
fn a_session_of_a_driven_run_is_told_what_is_recorded_while_it_works() {
    use common::cli::{handed_over, run_on_arms, told_lines, write_spec_project, ISOLATED_WORKER};
    use common::fixtures::{
        already_asked, already_decided, headless_progress_frame, RECORD_EACH_LAUNCH,
    };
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
    let closes = |rulings: &[&str], stands| {
        let decided = already_decided(&handed_over_rows(root, rulings));
        let asked = already_asked(&told_lines(root, &[("q", Some(stands))]));
        let frame = headless_progress_frame();
        format!("\n\n{decided}\n\n{asked}{frame}")
    };
    let before = closes(&["d-0"], "wait");
    let bin = common::rigger_bin();
    let bin = bin.display();
    let arms = format!(
        r#"  *"Do the unit."*)
{RECORD_EACH_LAUNCH}    record() {{ env -u RIGGER_SPAWN '{bin}' emit DecisionMade "$1" > /dev/null; }}
    tell() {{ printf '%s' '{{"tool_name":"Read","tool_input":{{}}}}' | '{bin}' hook tell; }}
    record '{answer}'
    record '{ruling}'
    tell > "$here/told-first"
    tell > "$here/told-second"
    echo "pub fn work() {{}}" > work.rs
    echo '{done}'
    ;;
  *"Judge it."*)
{RECORD_EACH_LAUNCH}    echo '{{"verdict":"approve"}}'
    ;;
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

    let unit = rigger::wave::unit_slug(1, "It works");
    let since = closes(&["d-0", "d-1"], "go on");
    let expected = [("adjudicator#0", since), ("implementer#0", before)];
    let launches = common::fixtures::stand_in_launches(&fake.path().join("bin/launches"));
    assert_eq!(launches.len(), expected.len());
    for (launch, (spawn, closing)) in launches.into_iter().zip(expected) {
        assert_eq!(launch.spawn, format!("{unit}/{spawn}"));
        let task = common::fixtures::first_message_task(&launch.first_message.unwrap());
        assert!(task.ends_with(&closing), "{spawn}: {closing}\nin: {task}");
    }
}

/// The agents of the runs below: what each is, and its definition.
#[cfg(unix)]
const DIRECTED: [(&str, &str); 3] = [
    ("worker", common::cli::ISOLATED_WORKER),
    (
        "closer",
        "---\nid: closer\nmodel: sonnet\ntools: [Read, Edit]\n---\nClose the run.\n",
    ),
    (
        "judge",
        "---\nid: judge\nmodel: sonnet\ntools: [Read]\n---\nJudge it.\n",
    ),
];

/// A piece for the spec's one criterion, which the judge judges, then a check-in.
#[cfg(unix)]
const DIRECTED_WORKFLOW: &str = r#"defaults:
  grounder: nop
  max_retries: 2
gates:
  ok: { run: "true", kind: core }
stages:
  implement:
    agent: worker
    strategy: fan-out
    gates: [ok]
    on_pass: merge
    review: { adjudicator: judge }
  checkin:
    agent: closer
    needs: [implement]
    gates: [ok]
    on_pass: merge
"#;

/// A project with a spec of one criterion, about which nothing is asked and one decision, `d-0`, is recorded.
#[cfg(unix)]
fn a_directed_project() -> tempfile::TempDir {
    let project = common::fixtures::temp_git_project_with_commit();
    let root = project.path();
    let spec = "# X\n\n## Done when\n\n- [ ] It works\n";
    common::cli::write_spec_project(root, &DIRECTED, DIRECTED_WORKFLOW, SPEC, spec);
    common::fixtures::commit_definitions(root);
    common::cli::init_event_log(root);
    operator(root, governing("d-0", SPEC));
    project
}

/// The shell of an arm below that defines `record`, which records its argument as the operator's decision, and
/// `hears`, which leaves what the hooks of two tool calls in a row print in `told-first` and `told-second`.
#[cfg(unix)]
fn records_and_hears() -> String {
    let bin = common::rigger_bin();
    let bin = bin.display();
    format!(
        r#"    record() {{ env -u RIGGER_SPAWN '{bin}' emit DecisionMade "$1" > /dev/null; }}
    tell() {{ printf '%s' '{{"tool_name":"Read","tool_input":{{}}}}' | '{bin}' hook tell; }}
    hears() {{ tell > "$here/told-first"; tell > "$here/told-second"; }}
"#
    )
}

/// A launch: its spawn, whether it continues a session, and the operator's decisions its first message hands
/// over, one list per time it does.
#[cfg(unix)]
type Sent = (String, bool, Vec<Vec<String>>);

/// Each launch the stand-in at `fake` recorded, in the order of its spawn, and what `hears` left.
#[cfg(unix)]
fn sent_and_told(fake: &Path) -> (Vec<Sent>, [Value; 2]) {
    let bin = fake.join("bin");
    let mut launches: Vec<_> = common::fixtures::stand_in_launches(&bin.join("launches"))
        .into_iter()
        .map(|launch| {
            let task = common::fixtures::first_message_task(&launch.first_message.unwrap());
            let continues = launch.argv.iter().any(|arg| arg == "--resume");
            let decided = common::fixtures::shown_as_decided(&task);
            (launch.spawn, continues, decided)
        })
        .collect();
    launches.sort();
    let told = ["told-first", "told-second"].map(|file| {
        let printed = std::fs::read_to_string(bin.join(file)).unwrap();
        serde_json::from_str(&printed).unwrap_or_else(|e| panic!("{file}: {e}: {printed:?}"))
    });
    (launches, told)
}

/// The rows handing a new session the operator's decisions of `ids` on `root`'s log.
#[cfg(unix)]
fn handed_over_rows(root: &Path, ids: &[&str]) -> Vec<String> {
    let events = read_run_events(root);
    common::fixtures::decision_lines(ids.iter().map(|id| recorded(&events, id)))
}

/// A DIRECTION RECORDED WHILE A RUN IS LIVE REACHES EACH SESSION STARTED AFTER IT (spec 314): GIVEN a spec
/// nothing was asked about and one decision governs, WHEN the operator records another as the builder works, and
/// an agent of the run one of its own, THEN the judge and the check-in, launched since, are each sent the
/// operator's two, whole and in the order recorded, and the builder the first alone; and one recorded as the
/// check-in works is told it by the hook of its next tool call, alone and once.
#[cfg(unix)]
#[test]
fn the_check_in_is_sent_what_the_operator_decided_on_its_spec_since_the_run_began() {
    use common::fixtures::RECORD_EACH_LAUNCH;
    let project = a_directed_project();
    let root = project.path();
    let bin = common::rigger_bin();
    let arms = format!(
        r#"  *"Do the unit."*)
{RECORD_EACH_LAUNCH}{records}    record '{since}'
    '{bin}' emit DecisionMade '{agents}' > /dev/null
    echo "pub fn work() {{}}" > work.rs
    ;;
  *"Judge it."*)
{RECORD_EACH_LAUNCH}    echo '{{"verdict":"approve"}}'
    ;;
  *"Close the run."*)
{RECORD_EACH_LAUNCH}{records}    record '{late}'
    hears
    ;;
"#,
        records = records_and_hears(),
        bin = bin.display(),
        since = json!({"id": "d-1", "summary": "close the seam too", "governs": [SPEC]}),
        agents = json!({"id": "d-agents", "summary": "mine", "governs": [SPEC]}),
        late = json!({"id": "d-late", "summary": "and the door", "governs": [SPEC]}),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) =
        common::cli::run_on_arms(root, &["run", SPEC], scratch.path(), &arms);
    assert!(ok, "the run lands; stderr:\n{err}\nstdout:\n{out}");

    let (sent, told) = sent_and_told(fake.path());
    let unit = rigger::wave::unit_slug(1, "It works");
    let before = handed_over_rows(root, &["d-0"]);
    let both = handed_over_rows(root, &["d-0", "d-1"]);
    assert_eq!(
        sent,
        [
            (
                "checkin/implementer#0".to_string(),
                false,
                vec![both.clone()]
            ),
            (format!("{unit}/adjudicator#0"), false, vec![both]),
            (format!("{unit}/implementer#0"), false, vec![before]),
        ]
    );
    assert_eq!(told, [adding(&words(root, &["d-late"])), json!({})]);
}

/// A SESSION IS GIVEN EACH DECISION ONCE, HOWEVER IT GOES ON (spec 314): GIVEN a builder sent the decision that
/// stood as its session began, WHEN the operator records a second before the builder's next launch and a third
/// while that one works, THEN a launch that continues the session, for a new attempt or after an interruption, is
/// sent none, old or new, and the hook of its next tool call tells it the second and the third, once; and where
/// the session is gone, the new one started in its place is sent the first two, and told the third alone.
#[cfg(unix)]
#[test]
fn a_session_that_goes_on_is_sent_no_decision_and_one_started_in_its_place_is_sent_each() {
    use common::cli::{release_the_unit, run_on_arms_beside, unit_started};
    use common::fixtures::RECORD_EACH_LAUNCH;
    const WAITS: &str = r#"        : > "$here/started"
        while [ ! -e "$here/release" ]; do sleep 0.05; done
"#;
    let dies = &*format!("{WAITS}        exit 1\n");
    let rejects = &*format!(
        r#"{WAITS}        echo '{{"verdict":"reject","required":[{{"finding":"say more","path":"work.rs","correctness":true}}]}}'
"#
    );
    const APPROVES: &str = "        echo '{\"verdict\":\"approve\"}'\n";
    const GONE: &str = r#"    case " $* " in *" --resume "*) exit 1 ;; esac
"#;
    /// A launch of the builder's after its first: its spawn, whether it continues a session, and the decisions
    /// it is sent, `None` for no word of any.
    type Launch = (&'static str, bool, Option<&'static [&'static str]>);
    // (the case, how a launch that continues a session opens, how the builder's first launch ends, how the
    // judge first answers, whether the run is held as that first launch ends, each later launch, what the last
    // of them is told)
    type Row<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        bool,
        &'a [Launch],
        &'a [&'a str],
    );
    let rows: [Row; 4] = [
        (
            "a second attempt",
            "",
            "",
            rejects,
            false,
            &[("implementer#1", true, None)],
            &["d-1", "d-2"],
        ),
        (
            "a second attempt whose session is gone",
            GONE,
            "",
            rejects,
            false,
            &[
                ("implementer#1", false, Some(&["d-0", "d-1"])),
                ("implementer#1", true, None),
            ],
            &["d-2"],
        ),
        (
            "a relaunch after an interruption",
            "",
            dies,
            APPROVES,
            true,
            &[("implementer#0", true, None)],
            &["d-1", "d-2"],
        ),
        (
            "a relaunch after an interruption whose session is gone",
            GONE,
            dies,
            APPROVES,
            true,
            &[
                ("implementer#0", false, Some(&["d-0", "d-1"])),
                ("implementer#0", true, None),
            ],
            &["d-2"],
        ),
    ];
    for (case, on_resume, first_ends, judged_first, held, later, tells) in rows {
        let project = a_directed_project();
        let root = project.path();
        let arms = format!(
            r#"  *"Do the unit."*)
{RECORD_EACH_LAUNCH}{on_resume}{records}    if [ -e "$here/began" ]; then
        record '{third}'
        hears
    else
        : > "$here/began"
{first_ends}    fi
    echo "pub fn work() {{}}" >> work.rs
    ;;
  *"Judge it."*)
    if [ -e "$here/judged" ]; then
{APPROVES}    else
        : > "$here/judged"
{judged_first}    fi
    ;;
  *"Close the run."*) echo done ;;
"#,
            records = records_and_hears(),
            third = json!({"id": "d-2", "summary": "third", "governs": [SPEC]}),
        );
        let scratch = tempfile::tempdir().unwrap();
        let (mut decided, mut released) = (false, !held);
        let (out, err, ok, fake) =
            run_on_arms_beside(root, &["run", SPEC], scratch.path(), &arms, |fake| {
                if !decided && unit_started(fake).exists() {
                    operator(root, governing("d-1", SPEC));
                    if held {
                        run_rigger_ok(root, &["hold", "--reason", "wait"]);
                    }
                    release_the_unit(fake);
                    decided = true;
                }
                // The host reads the hold before it writes that launch's close, which decides the relaunch.
                if decided && !released {
                    let launches = common::cli::recorded_progress::<SpawnLaunched>(root);
                    if launches.iter().any(|launch| launch.ended.is_some()) {
                        run_rigger_ok(root, &["release"]);
                        released = true;
                    }
                }
            });
        assert!(ok, "{case}: the run lands; stderr:\n{err}\nstdout:\n{out}");

        let (sent, told) = sent_and_told(fake.path());
        let unit = rigger::wave::unit_slug(1, "It works");
        let first: Launch = ("implementer#0", false, Some(&["d-0"]));
        let expected: Vec<_> = ([first].iter().chain(later))
            .map(|(spawn, continues, ids)| {
                let decided = ids.map(|ids| handed_over_rows(root, ids));
                let spawn = format!("{unit}/{spawn}");
                (spawn, *continues, decided.into_iter().collect::<Vec<_>>())
            })
            .collect();
        assert_eq!(sent, expected, "{case}: what each launch is sent");
        let expected = [adding(&words(root, tells)), json!({})];
        assert_eq!(told, expected, "{case}: what the last is told");
    }
}

/// A planner, and the builder of a piece started for no criterion.
const PLANNER: &str = "plan/planner#0";
const FREE: &str = "free/implementer#0";

/// A project on whose record two clones' runs are live on [`SPEC`], [`OURS`] and [`THEIRS`], each at work on
/// a piece `u` whose criteria name `src/a.rs` and `src/b.rs`, by the latest recorded, and which only might
/// touch `src/wide.rs`; on `free`, started for no criterion, and planning in `plan`, each recorded with
/// `src/a.rs` too.
fn two_runs() -> tempfile::TempDir {
    let project = courier_project();
    for whose in [OURS, THEIRS] {
        let begins =
            |unit: &str, of: &str| ("UnitStarted", json!({"id": unit, "spec_criterion": of}));
        let names = |unit: &str, named: &[&str]| {
            let radius = json!({"id": unit, "precise": named, "safe": ["src/wide.rs"]});
            ("BlastRadiusComputed", radius)
        };
        let units = json!({"units": ["plan", "u", "free"], "planning": ["plan"]});
        for (type_, data) in [
            (
                "RunStarted",
                json!({"run": whose[0], "criteria": [], "spec": SPEC}),
            ),
            ("DagRecorded", units),
            begins("plan", "it works"),
            names("plan", &["src/a.rs"]),
            begins("u", "it works"),
            names("u", &["src/old.rs"]),
            names("u", &["src/a.rs", "src/b.rs"]),
            begins("free", ""),
            names("free", &["src/a.rs"]),
        ] {
            append(project.path(), stamped(ev_value(type_, data), whose));
        }
    }
    project
}

/// What the hook prints for a tool call of the agent `spawn` of the run of `whose`, saying nothing on stderr.
fn told(root: &Path, whose: Whose, spawn: &str) -> Value {
    let hook = hook_handed(root, &handed(whose, spawn), json!({}));
    let out = hook.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{spawn}: stderr");
    printed(spawn, &out)
}

/// `text` about `labels`, said by the orchestrator `docs` of the clone at `root`: the message's id.
fn docs_says(root: &Path, labels: &[&str], text: &str) -> String {
    say_with(root, &[(ORCHESTRATOR, "docs")], &[], labels, text)
}

/// How an agent at work is told the message `id` of `from`, `words` its labels and its text, whole.
fn said_row(root: &Path, id: &str, from: &str, words: &str) -> String {
    let events = read_run_events(root);
    let event = recorded(&events, id);
    let [clone, host] = ["clone", "host"].map(|key| &*event.meta[key]);
    let line = message_line(id, from, (clone, host), &utc(event.recorded_at), words);
    format!("\n- {line}")
}

/// Record `data` as the decision of the agent `spawn` of the run of `whose`, as its session does.
fn decides(root: &Path, whose: Whose, spawn: &str, data: &Value) {
    let args = ["emit", TYPE_DECISION_MADE, &data.to_string()];
    run_rigger_envs_ok(root, &args, &handed(whose, spawn));
}

/// AN AGENT AT WORK IS GIVEN EACH DECISION OF ANOTHER PIECE'S ABOUT A FILE ITS PIECE NAMES (spec 225), at its
/// next tool call, whole and once: GIVEN two live runs, each with a piece of one name, WHEN an agent of either
/// or the operator records a decision, THEN the builder is told it where an agent that does not work on its
/// piece recorded it, a judge's verdict among them, and one of the files it governs is one the criteria of the
/// builder's piece name by the latest recorded; and never one of its own piece's, whoever made it there, nor
/// one recorded before its session began, nor what `rigger peers` lists as no decision. One that says a fix is
/// owed is told as any other, each time an agent states it and never where the operator does (spec 250).
#[test]
fn an_agent_at_work_is_given_each_decision_of_another_piece_about_a_file_its_piece_names() {
    let project = two_runs();
    let root = project.path();
    let long = format!("two\nlines: {}", "x".repeat(481));
    let about = |id: &str, files: &[&str]| json!({"id": id, "summary": long, "governs": files});
    decides(root, OURS, PLANNER, &about("before", &["src/a.rs"]));
    starts(root, OURS[0], BUILDER, "s", None);
    assert_eq!(told(root, OURS, BUILDER), json!({}), "recorded before");

    const JUDGE: &str = "v/adjudicator#0";
    let verdict = json!({
        "id": "verdict", "summary": "v is approved", "governs": ["src/a.rs"], "verdict": "approve",
    });
    let asks = json!({
        "id": "asks", "summary": "which?", "governs": [],
        "question": {
            "spec": SPEC, "quote": "it works", "recommends": "one",
            "choices": [{"choice": "one", "leads_to": "a"}],
        },
    });
    let owes = |id: &str| {
        let mut data = obligation(id, &long);
        data["governs"] = json!(["src/a.rs"]);
        data
    };
    /// A row: whose agent decides, or `None` for the operator, what, and whether the builder is told it.
    type Row = (Option<(Whose, &'static str)>, Value, bool);
    let rows: Vec<Row> = vec![
        (Some((OURS, PLANNER)), about("d-0", &["src/a.rs"]), true),
        (
            Some((OURS, FREE)),
            about("d-1", &["src/x.rs", "./src/b.rs:12-20"]),
            true,
        ),
        (Some((OURS, JUDGE)), verdict, true),
        (
            Some((THEIRS, BUILDER)),
            about("d-3", &["src/a.rs", "src/b.rs"]),
            true,
        ),
        (Some((THEIRS, PLANNER)), about("d-4", &["src/a.rs"]), true),
        (Some((THEIRS, PLANNER)), about("d-4", &["src/a.rs"]), true),
        (Some((OURS, BUILDER)), about("d-5", &["src/a.rs"]), false),
        (Some((OURS, REVIEWER)), about("d-6", &["src/a.rs"]), false),
        (
            Some((OURS, FREE)),
            about("d-7", &["src/wide.rs", "src/old.rs", "src"]),
            false,
        ),
        (Some((OURS, FREE)), about("d-8", &[]), false),
        (Some((OURS, FREE)), asks, false),
        (None, about("d-9", &["src/a.rs"]), false),
        (Some((OURS, FREE)), owes("o-0"), true),
        (Some((THEIRS, PLANNER)), owes("o-1"), true),
        (Some((OURS, FREE)), owes("o-0"), true),
        (Some((THEIRS, PLANNER)), owes("o-1"), true),
        (Some((OURS, REVIEWER)), owes("o-2"), false),
        (None, owes("o-0"), false),
        (None, owes("o-3"), false),
    ];
    for (n, (by, data, tells)) in rows.into_iter().enumerate() {
        match by {
            Some((whose, spawn)) => decides(root, whose, spawn, &data),
            None => operator(root, data.clone()),
        }
        let id = data["id"].as_str().unwrap();
        let expected = match by.filter(|_| tells) {
            Some((whose, spawn)) => {
                adding(&format!("{SAID}{}", decided_row(root, id, whose, spawn)))
            }
            None => json!({}),
        };
        assert_eq!(told(root, OURS, BUILDER), expected, "row {n}");
        assert_eq!(told(root, OURS, BUILDER), json!({}), "row {n}, again");
    }
}

/// A DECISION OF ANOTHER RUN IS GIVEN WHATEVER HAS BECOME OF THAT RUN (spec 225): GIVEN a builder at work, and
/// a decision about its file recorded by an agent of another run and one by its own run's planner, WHEN that
/// other run is still at work, is done, is followed by its clone's next or has a clone that is gone by the
/// builder's next tool call, THEN it is told both, once; and WHEN the agent said no run, as a critique's says
/// none, THEN it is told its own run's alone.
#[test]
fn a_decision_of_another_run_is_given_whatever_has_become_of_that_run() {
    let host = this_host();
    let theirs = THEIRS.map(String::from);
    let gone = ["run-g", "/work/gone", &host, "ghost"].map(String::from);
    let of_none = ["", "/work/b", "host-b", "console"].map(String::from);
    let lands = |unit: &str| ("UnitIntegrated", json!({"id": unit}));
    let begins = |run: &str| {
        (
            "RunStarted",
            json!({"run": run, "criteria": [], "spec": SPEC}),
        )
    };
    // (the case, whose agent decides, what stands on its run's record ahead of the call, whether it is told)
    let rows = [
        ("at work", &theirs, vec![lands("u")], true),
        (
            "done",
            &theirs,
            vec![lands("plan"), lands("u"), lands("free")],
            true,
        ),
        (
            "followed by its clone's next",
            &theirs,
            vec![begins("run-c")],
            true,
        ),
        ("its clone gone", &gone, vec![begins("run-g")], true),
        ("of no run", &of_none, vec![], false),
    ];
    for (case, whose, since, tells) in rows {
        let project = two_runs();
        let root = project.path();
        starts(root, OURS[0], BUILDER, "s", None);
        let whose = whose.each_ref().map(String::as_str);
        let decision = |id| ev_value(TYPE_DECISION_MADE, governing(id, SPEC));
        let theirs = stamped(decision("theirs"), whose).with_meta(META_SPAWN, BUILDER);
        append(root, theirs);
        for (type_, data) in since {
            let run = data["run"].as_str().unwrap_or(whose[0]).to_string();
            let [_, clone, host, who] = whose;
            append(
                root,
                stamped(ev_value(type_, data), [&run, clone, host, who]),
            );
        }
        decides(root, OURS, PLANNER, &governing("ours", "src/x.rs"));
        let theirs = match tells {
            true => decided_row(root, "theirs", whose, BUILDER),
            false => String::new(),
        };
        let ours = decided_row(root, "ours", OURS, PLANNER);
        let expected = adding(&format!("{SAID}{theirs}{ours}"));
        assert_eq!(told(root, OURS, BUILDER), expected, "{case}");
        assert_eq!(told(root, OURS, BUILDER), json!({}), "{case}, again");
    }
}

/// AN AGENT AT WORK IS GIVEN EACH MESSAGE ABOUT A FILE ITS PIECE NAMES (spec 225), at its next tool call,
/// whole and once: GIVEN two live runs, each with a builder of one name at work, WHEN a message is sent by an
/// orchestrator, by rigger itself, by a reviewer or the planner of the builder's own run or by the other
/// run's builder, THEN the builder is told it where one of its labels is a file the criteria of its piece
/// name by the latest recorded, and never one of its own, one with no label, one about something else of that
/// spelling, or one about a file it only might touch or that an earlier record named.
#[test]
fn an_agent_at_work_is_given_each_message_about_a_file_its_piece_names() {
    let project = two_runs();
    let root = project.path();
    starts(root, OURS[0], BUILDER, "s", None);
    let long = format!("leave it\n\n  to me: {}", "x".repeat(481));
    /// Who sends a message.
    enum By {
        Docs(&'static [&'static str]),
        Agent(Whose, &'static str),
        Rigger,
    }
    use By::{Agent as AnAgent, Docs, Rigger};
    /// A row: who sends, the labels, and how it is told, by whom and with what ahead of its words, or `None`.
    type Row = (
        By,
        &'static [&'static str],
        Option<(&'static str, &'static str)>,
    );
    let rows: Vec<Row> = vec![
        (
            Docs(&[]),
            &["file:src/a.rs"],
            Some(("docs", "about file:src/a.rs | ")),
        ),
        (
            Docs(&[]),
            &["spec:9", "file:./src/b.rs:12", "tag:x"],
            Some(("docs", "about tag:x, file:src/b.rs, spec:9 | ")),
        ),
        (
            Docs(&["--ask"]),
            &["file:src/a.rs"],
            Some((
                "docs",
                "asks the orchestrators, not you | about file:src/a.rs | ",
            )),
        ),
        (
            AnAgent(OURS, REVIEWER),
            &["file:src/a.rs"],
            Some(("reviewer of run run-a on piece u", "about file:src/a.rs | ")),
        ),
        (
            AnAgent(OURS, PLANNER),
            &["file:src/a.rs"],
            Some(("planner of run run-a", "about file:src/a.rs | ")),
        ),
        (
            AnAgent(THEIRS, BUILDER),
            &["file:src/a.rs"],
            Some((
                "implementer of run run-b on piece u",
                "about file:src/a.rs | ",
            )),
        ),
        (
            Rigger,
            &[],
            Some((
                "rigger itself",
                "about file:src/a.rs, run:run-a, run:run-b | ",
            )),
        ),
        (AnAgent(OURS, BUILDER), &["file:src/a.rs"], None),
        (Docs(&[]), &[], None),
        (
            Docs(&[]),
            &["topic:src/a.rs", "tag:src/a.rs", "run:run-a"],
            None,
        ),
        (
            Docs(&[]),
            &["file:src/wide.rs", "file:src/old.rs", "file:src"],
            None,
        ),
    ];
    for (n, (by, labels, tells)) in rows.into_iter().enumerate() {
        let (id, text) = match by {
            Docs(flags) => {
                let envs = [(ORCHESTRATOR, "docs")];
                (say_with(root, &envs, flags, labels, &long), long.clone())
            }
            AnAgent(whose, spawn) => {
                let envs = handed(whose, spawn);
                (say_with(root, &envs, &[], labels, &long), long.clone())
            }
            Rigger => {
                let runs = [OURS, THEIRS].map(|[run, _, _, orchestrator]| LiveRun {
                    run: run.to_string(),
                    orchestrator: orchestrator.to_string(),
                });
                let files = ["src/a.rs".to_string()].into();
                let saying = Saying::of(Meeting { runs, files }, 0);
                let [_, clone, host, who] = THEIRS;
                let driver = Stamp::of_clone(clone, host, Some(who.to_string()));
                let named = Named::new();
                let (id, event) = sent(
                    &uuid::Uuid::new_v4().to_string(),
                    &saying,
                    &driver,
                    None,
                    None,
                    &named,
                    &[].into(),
                );
                append(root, driver.mark(event));
                (id, saying.text)
            }
        };
        let expected = match tells {
            None => json!({}),
            Some((from, opens)) => {
                let row = said_row(root, &id, from, &format!("{opens}{text}"));
                adding(&format!("{SAID}{row}"))
            }
        };
        assert_eq!(told(root, OURS, BUILDER), expected, "row {n}");
        assert_eq!(told(root, OURS, BUILDER), json!({}), "row {n}, again");
    }
}

/// WHO LISTENS (spec 225): GIVEN agents at work on one piece of one run, on the piece of that name of another
/// run, on a piece started for no criterion and on none, WHEN an orchestrator says something about a file
/// both pieces name and an agent of a third piece decides something about it, THEN each agent of those two is
/// told both for itself, though its piece has landed since, and no other agent is, nor a helper of one, whose
/// call leaves them to the agent's own.
#[test]
fn each_agent_of_a_piece_that_names_the_file_is_told_for_itself_and_no_other_agent() {
    let project = two_runs();
    let root = project.path();
    let at_work = [
        (OURS, BUILDER, true),
        (OURS, REVIEWER, true),
        (THEIRS, BUILDER, true),
        (OURS, PLANNER, false),
        (OURS, FREE, false),
    ];
    for (n, (whose, spawn, _)) in at_work.into_iter().enumerate() {
        starts(root, whose[0], spawn, &format!("s-{n}"), None);
    }
    let id = docs_says(root, &["file:src/a.rs"], "mine");
    const THIRD: &str = "v/implementer#0";
    decides(root, OURS, THIRD, &governing("p-1", "src/x.rs"));
    let lands = ev_value("UnitIntegrated", json!({"id": "u"}));
    append(root, stamped(lands, OURS));

    let helper = hook_handed(root, &handed(OURS, BUILDER), json!({"agent_id": "helper"}));
    let helper = printed("a helper", &helper.wait_with_output().unwrap());
    assert_eq!(helper, json!({}));
    let row = said_row(root, &id, "docs", "about file:src/a.rs | mine")
        + &decided_row(root, "p-1", OURS, THIRD);
    for (whose, spawn, hears) in at_work {
        let case = format!("{spawn} of {}", whose[0]);
        let expected = match hears {
            true => adding(&format!("{SAID}{row}")),
            false => json!({}),
        };
        assert_eq!(told(root, whose, spawn), expected, "{case}");
        assert_eq!(told(root, whose, spawn), json!({}), "{case}, again");
    }
}

/// SINCE WHEN (spec 225): GIVEN a session that a later spawn of its role continues, WHEN messages about its
/// file are sent before it began, while it worked, by itself, between its two launches and while it goes on, and
/// another piece's agent decides something about it while it worked and between those launches,
/// THEN it is told each recorded since it began that it was not told and did not send, whichever spawn it was
/// then, and nothing older; and a session that starts afresh is told only what follows its own start.
#[test]
fn a_session_is_told_what_is_said_from_its_start_to_its_end_whichever_spawn_goes_on_with_it() {
    let project = two_runs();
    let root = project.path();
    let says = |text: &str| docs_says(root, &["file:src/a.rs"], text);
    let row =
        |id: &str, text: &str| said_row(root, id, "docs", &format!("about file:src/a.rs | {text}"));
    says("before");
    starts(root, OURS[0], BUILDER, "s", None);
    assert_eq!(told(root, OURS, BUILDER), json!({}), "sent before");
    let first = says("while it works");
    let decision = |id: &str| {
        decides(root, OURS, PLANNER, &governing(id, "src/x.rs"));
        decided_row(root, id, OURS, PLANNER)
    };
    let decided = decision("p-1");
    let expected = adding(&format!("{SAID}{}{decided}", row(&first, "while it works")));
    assert_eq!(told(root, OURS, BUILDER), expected);
    let own = handed(OURS, BUILDER);
    say_with(root, &own, &[], &["file:src/a.rs"], "its own");
    let end = SpawnLaunched::closed(BUILDER, 0, "s", ENDED_INTERRUPTED, "");
    record(root, OURS[0], &end);
    let between = says("between");
    let decided = decision("p-2");
    assert_eq!(told(root, OURS, BUILDER), json!({}), "its session is over");

    starts(root, OURS[0], SECOND, "fork", Some("s"));
    starts(root, OURS[0], REVIEWER, "fresh", None);
    let last = says("goes on");
    let rows = [row(&between, "between") + &decided, row(&last, "goes on")];
    let expected = adding(&format!("{SAID}{}", rows.concat()));
    assert_eq!(told(root, OURS, SECOND), expected);
    assert_eq!(told(root, OURS, SECOND), json!({}));
    let expected = adding(&format!("{SAID}{}", rows[1]));
    assert_eq!(
        told(root, OURS, REVIEWER),
        expected,
        "one that starts afresh"
    );
}

/// THE RECORD SAYS WHICH SESSION WAS HANDED WHICH RECORD, AND A RULING STAYS APART (spec 225): GIVEN a
/// message, a ruling of the operator's, a decision of the planner's and a second message, all due at once, WHEN
/// the agent calls a tool, THEN it is told the ruling under the operator's words and the others, in the order
/// recorded, under theirs, and one entry of its run names its session and the four in the order recorded.
#[test]
fn a_ruling_messages_and_a_decision_due_at_once_are_told_apart_in_one_entry_on_the_record() {
    let project = two_runs();
    let root = project.path();
    starts(root, OURS[0], BUILDER, "s", None);
    let first = docs_says(root, &["file:src/a.rs"], "one");
    operator(root, governing("d-1", SPEC));
    decides(root, OURS, PLANNER, &governing("p-1", "src/x.rs"));
    let second = docs_says(root, &["file:src/b.rs"], "two");
    let before = read_run_events(root);
    let rows = [(&first, "a", "one"), (&second, "b", "two")].map(|(id, file, text)| {
        said_row(
            root,
            id,
            "docs",
            &format!("about file:src/{file}.rs | {text}"),
        )
    });
    let ruling = words(root, &["d-1"]);
    let [one, two] = rows;
    let decision = decided_row(root, "p-1", OURS, PLANNER);
    let expected = adding(&format!("{ruling}\n\n{SAID}{one}{decision}{two}"));
    assert_eq!(told(root, OURS, BUILDER), expected);
    assert_eq!(told(root, OURS, BUILDER), json!({}));

    let ids = [&*first, "d-1", "p-1", &second];
    let records = ids.map(|id| json!({"id": id, "position": recorded(&before, id).position}));
    let named = records.each_ref().map(|record| {
        let id = record["id"].as_str().unwrap();
        format!("{id} (position {})", record["position"])
    });
    let after = read_run_events(root);
    let [entry] = &after[before.len()..] else {
        panic!("one entry past {}: {after:?}", before.len());
    };
    let summary = format!("Told session s of {BUILDER}, at work: {}", named.join(", "));
    assert_eq!(stamps(entry), OURS.map(Some));
    assert_eq!(
        entry.meta.get(META_SPAWN).map(String::as_str),
        Some(BUILDER)
    );
    assert_eq!(
        entry.decode::<Value>().unwrap(),
        json!({
            "id": format!("told-s-{}", records[3]["position"]),
            "summary": summary,
            "told": {"session": "s", "records": records},
        })
    );
}

/// A project in which a ruling, a message, another piece's decision and then an answer to a question about the
/// run's spec are due to the builder at work, and the words of the first three and of the answer. Told at
/// once they come to `total` units.
fn due_in_all(total: usize) -> (tempfile::TempDir, String, String) {
    let holding = |padding: usize| {
        let project = two_runs();
        let root = project.path();
        operator(root, asking_about("q", SPEC));
        starts(root, OURS[0], BUILDER, "s", None);
        let summary = format!("\u{1f600}{}", "x".repeat(padding));
        let ruling = json!({"id": "d-1", "summary": summary, "governs": [SPEC]});
        operator(root, ruling);
        let id = docs_says(root, &["file:src/a.rs"], "one\nof two lines");
        decides(root, OURS, PLANNER, &governing("p-1", "src/x.rs"));
        operator(root, answering("a", "q", "wait"));
        let said = said_row(root, &id, "docs", "about file:src/a.rs | one\nof two lines")
            + &decided_row(root, "p-1", OURS, PLANNER);
        (project, format!("{SAID}{said}"))
    };
    let all = |root: &Path, said: &str| format!("{}\n\n{said}", words(root, &["d-1", "a"]));
    let (bare, said) = holding(0);
    let (project, said) = holding(total - units(&all(bare.path(), &said)));
    let root = project.path();
    assert_eq!(units(&all(root, &said)), total);
    let first = format!("{}\n\n{said}", words(root, &["d-1"]));
    let answer = words(root, &["a"]);
    (project, first, answer)
}

/// A PAGE A CALL (spec 245): GIVEN a ruling, a message, a decision and an answer due that come to what the host shows
/// beside a call, exactly, WHEN the agent calls a tool, THEN it is told them all, with no count. GIVEN one unit
/// more, THEN the first call is told the first three, in no more than the host shows, behind how many stay
/// unread, and the next the answer with a message sent since, or `rigger say --read` prints that in the same
/// words; and the call after that is told nothing.
#[test]
fn a_call_is_told_what_the_host_shows_and_the_next_the_rest_an_answer_among_it() {
    for (total, by_command) in [(10_000, false), (10_001, false), (10_001, true)] {
        let case = format!("{total}, the command {by_command}");
        let (project, first, answer) = due_in_all(total);
        let root = project.path();
        if total == 10_000 {
            let (ruling, said) = first.split_once("\n\n").unwrap();
            let row = answer.strip_prefix(TOLD).unwrap();
            let all = adding(&format!("{ruling}{row}\n\n{said}"));
            assert_eq!(told(root, OURS, BUILDER), all, "{case}");
        } else {
            let first = with_unread(1, &first);
            assert!(units(&first) <= 10_000, "{case}");
            assert_eq!(told(root, OURS, BUILDER), adding(&first), "{case}");
            let id = docs_says(root, &["file:src/b.rs"], "later");
            let later = said_row(root, &id, "docs", "about file:src/b.rs | later");
            let rest = format!("{answer}\n\n{SAID}{later}");
            match by_command {
                false => assert_eq!(told(root, OURS, BUILDER), adding(&rest), "{case}"),
                true => {
                    let printed =
                        run_rigger_envs_ok(root, &["say", "--read"], &handed(OURS, BUILDER));
                    assert_eq!(printed, format!("{rest}\n"), "{case}");
                }
            }
        }
        assert_eq!(told(root, OURS, BUILDER), json!({}), "{case}: again");
    }
}

/// TWO CALLS AT ONCE WITH MORE THAN A PAGE DUE (spec 245): GIVEN records that come to one unit more than the host
/// shows, WHEN two calls of the agent run their hooks at the same moment, THEN one is told the first page and the
/// other the rest, no record in both and none missed.
#[test]
fn of_two_calls_at_once_each_is_told_a_page_of_its_own() {
    let (project, first, answer) = due_in_all(10_001);
    let root = project.path();
    let mut both = two_at_once(|_| told(root, OURS, BUILDER));
    let rest = adding(&answer);
    both.sort_by_key(|told| *told == rest);
    assert_eq!(both, [adding(&with_unread(1, &first)), rest]);
    assert_eq!(told(root, OURS, BUILDER), json!({}));
}

/// A RECORD LONGER THAN A CALL SHOWS WAITS FOR THE COMMAND (spec 245): GIVEN a ruling, a message or another piece's
/// decision longer than the host shows, a message before it and one behind it, WHEN the agent calls tools, THEN
/// the first call is told the message before and how many stay unread, each after it how many are, that the next
/// is too long and which command gives them, and nothing else, and no call is refused or enters a thing;
/// `rigger say --read` prints the long one whole and the one behind it, and the next call is told nothing.
#[test]
fn a_record_longer_than_a_call_shows_waits_for_the_command_with_those_behind_it() {
    let long = "x".repeat(10_001);
    let about_a = |id: &str, root: &Path, text: &str| {
        said_row(root, id, "docs", &format!("about file:src/a.rs | {text}"))
    };
    for kind in ["ruling", "message", "decision"] {
        let project = two_runs();
        let root = project.path();
        starts(root, OURS[0], BUILDER, "s", None);
        let says = |text: &str| about_a(&docs_says(root, &["file:src/a.rs"], text), root, text);
        let before = says("before");
        let data = json!({"id": "long", "summary": long, "governs": [SPEC, "src/a.rs"]});
        let (ruling, said) = match kind {
            "ruling" => {
                operator(root, data);
                (format!("{}\n\n", words(root, &["long"])), String::new())
            }
            "message" => (String::new(), says(&long)),
            _ => {
                decides(root, OURS, PLANNER, &data);
                (String::new(), decided_row(root, "long", OURS, PLANNER))
            }
        };
        let behind = says("behind");

        let first = adding(&with_unread(2, &format!("{SAID}{before}")));
        assert_eq!(told(root, OURS, BUILDER), first, "{kind}");
        let entered = read_run_events(root).len();
        for _ in 0..2 {
            let waits = adding(&too_long_to_tell(2));
            assert_eq!(told(root, OURS, BUILDER), waits, "{kind}");
        }
        assert_eq!(read_run_events(root).len(), entered, "{kind}");
        let printed = run_rigger_envs_ok(root, &["say", "--read"], &handed(OURS, BUILDER));
        let rest = format!("{ruling}{SAID}{said}{behind}\n");
        assert_eq!(printed, rest, "{kind}");
        assert_eq!(told(root, OURS, BUILDER), json!({}), "{kind}: once read");
    }
}

/// AN AGENT READS WHAT IT WAS NOT HANDED (spec 225), on a host that adds no words to a session at work: GIVEN a
/// message about its file, a ruling and a decision of the planner's about its file, WHEN its session asks by `rigger say --read`, by that with `--json`, by
/// the `rigger_messages` tool of its own server, told its spawn alone by how it was started, or by that of a
/// plain `rigger mcp`, THEN it is given the three in the hook's very words, or each whole as JSON, and neither that
/// way, any other nor the hook gives them again; and where the hook gave them first, none does. Whichever way it
/// was, one entry of its run, made by its spawn, says that its session was given the three.
#[test]
fn an_agent_takes_what_it_was_not_handed_by_the_command_or_the_tool_once() {
    let project = two_runs();
    let root = project.path();
    starts(root, OURS[0], BUILDER, "s", None);
    let agents = handed(OURS, BUILDER);
    let outside: Vec<_> = agents[..4].to_vec();
    let read = || run_rigger_envs_ok(root, &["say", "--read"], &agents);
    let as_json = || run_rigger_envs_ok(root, &["say", "--read", "--json"], &agents);
    let server = |args: &[&str], envs: &[(&str, &str)]| {
        McpSession::from_command(rigger_command(root, args, envs, root))
    };
    let mut bound = server(&["mcp", "--spawn", BUILDER], &outside);
    let mut plain = server(&["mcp"], &agents);
    let nothing = as_text("Nothing that was not given already.");

    for way in [
        "the command",
        "its json",
        "its server",
        "a plain server",
        "the hook",
    ] {
        let id = docs_says(root, &["file:src/a.rs"], "one\n\nand two");
        operator(root, governing("d-1", SPEC));
        let decision = governing("p-1", "src/x.rs");
        decides(root, OURS, PLANNER, &decision);
        let row = said_row(root, &id, "docs", "about file:src/a.rs | one\n\nand two");
        let ruling = words(root, &["d-1"]);
        let whole = format!(
            "{ruling}\n\n{SAID}{row}{}",
            decided_row(root, "p-1", OURS, PLANNER)
        );
        let before = read_run_events(root);
        match way {
            "the command" => assert_eq!(read(), format!("{whole}\n")),
            "its json" => {
                let events = read_run_events(root);
                let event = recorded(&events, &id);
                let ruling = ruling.split_once("\n- ").unwrap().1;
                let expected = json!([
                    {
                        "id": id, "orchestrator": "docs", "agent": null,
                        "clone": event.meta["clone"], "host": event.meta["host"],
                        "at": utc(event.recorded_at), "about": ["file:src/a.rs"], "asks": false,
                        "answers": null, "owner": false, "typed": null, "text": "one\n\nand two",
                    },
                    {"id": "d-1", "ruling": ruling},
                    {
                        "id": "p-1",
                        "agent": {"run": OURS[0], "role": "planner", "spawn": PLANNER},
                        "clone": OURS[1], "host": OURS[2],
                        "at": utc(recorded(&events, "p-1").recorded_at), "decision": decision,
                    },
                ]);
                assert_eq!(serde_json::from_str::<Value>(&as_json()).unwrap(), expected);
            }
            "its server" => assert_eq!(messages_given(&mut bound), as_text(&whole)),
            "a plain server" => assert_eq!(messages_given(&mut plain), as_text(&whole)),
            _ => assert_eq!(told(root, OURS, BUILDER), adding(&whole)),
        }
        assert_eq!(read(), "", "{way}, then the command");
        assert_eq!(as_json(), "[]\n", "{way}, then its json");
        assert_eq!(
            messages_given(&mut bound),
            nothing,
            "{way}, then its server"
        );
        assert_eq!(
            messages_given(&mut plain),
            nothing,
            "{way}, then a plain one"
        );
        assert_eq!(told(root, OURS, BUILDER), json!({}), "{way}, then the hook");

        let records = [&*id, "d-1", "p-1"]
            .map(|id| json!({"id": id, "position": recorded(&before, id).position}));
        let after = read_run_events(root);
        let entries: Vec<_> = (after[before.len()..].iter())
            .map(|entry| {
                let spawn = entry.meta.get(META_SPAWN).map(String::as_str);
                let told = entry.decode::<Value>().unwrap()["told"].take();
                (stamps(entry), spawn, told)
            })
            .collect();
        let told = json!({"session": "s", "records": records});
        let entry = (OURS.map(Some), Some(BUILDER), told);
        assert_eq!(entries, [entry], "{way}: what the record says");
    }
    bound.finish_cleanly();
    plain.finish_cleanly();
}

/// OF TWO CALLS AT ONCE ONE IS GIVEN A MESSAGE (spec 225): the hook's and the command's.
#[test]
fn a_hook_and_a_read_made_at_once_give_an_agent_a_message_once() {
    let project = two_runs();
    let root = project.path();
    starts(root, OURS[0], BUILDER, "s", None);
    let id = docs_says(root, &["file:src/a.rs"], "one");
    let row = said_row(root, &id, "docs", "about file:src/a.rs | one");
    let given = two_at_once(|at| match at {
        0 => match told(root, OURS, BUILDER)["hookSpecificOutput"]["additionalContext"].take() {
            Value::String(words) => words,
            _ => String::new(),
        },
        _ => {
            let read = run_rigger_envs_ok(root, &["say", "--read"], &handed(OURS, BUILDER));
            read.trim_end().to_string()
        }
    });
    assert_eq!(given.concat(), format!("{SAID}{row}"), "{given:?}");
}

/// A RUN OF NO SPEC HEARS TOO (spec 225): GIVEN a run started from no spec whose piece names a file, WHEN an
/// operator's ruling and a message about that file are recorded, THEN its builder is told the message alone.
#[test]
fn an_agent_of_a_run_of_no_spec_is_told_the_messages_about_its_files() {
    let project = courier_project();
    let root = project.path();
    for (type_, data) in [
        ("RunStarted", json!({"run": "r", "spec": ""})),
        (
            "UnitStarted",
            json!({"id": "u", "spec_criterion": "it works"}),
        ),
        (
            "BlastRadiusComputed",
            json!({"id": "u", "precise": ["src/a.rs"], "safe": []}),
        ),
    ] {
        append(root, ev_value(type_, data));
    }
    builder_starts(root);
    operator(
        root,
        json!({"id": "d-1", "summary": "s", "governs": ["", SPEC]}),
    );
    let id = docs_says(root, &["file:src/a.rs"], "mine");
    let row = said_row(root, &id, "docs", "about file:src/a.rs | mine");
    let expected = adding(&format!("{SAID}{row}"));
    assert_eq!(call(root, BUILDER, "no spec"), expected);
    assert_eq!(call(root, BUILDER, "no spec, again"), json!({}));
}

/// IN A RUN `rigger run` DRIVES (spec 225), from a spec or from none: GIVEN a message about the file its piece's
/// criterion names sent before the run, WHEN an orchestrator sends two more while the builder's session is at
/// work, one about that file and one about a file it only might touch, and an agent of another piece and one of
/// its own each record a decision about that file, THEN the hook of its next tool call gives it the first of
/// those messages and the first of those decisions alone, and neither the hook of the one after nor `rigger say
/// --read` gives anything.
#[cfg(unix)]
#[test]
fn a_session_of_a_driven_run_is_told_what_is_said_and_decided_about_its_file_while_it_works() {
    for args in [&["run", SPEC][..], &["run"]] {
        let dir = common::fixtures::temp_git_project_with_commit();
        let root = dir.path();
        write_a_spec_that_names_code(root, SPEC);
        common::cli::init_event_log(root);
        docs_says(root, &["file:src/named.rs"], "before the run");
        const OTHERS: &str = "other/implementer#0";
        let [others, own] = ["d-others", "d-own"]
            .map(|id| json!({"id": id, "summary": "it is mine", "governs": ["src/named.rs"]}));
        let bin = common::rigger_bin();
        let bin = bin.display();
        let arm = format!(
            r#"  *"Do the unit."*)
    tell() {{ printf '%s' '{{"tool_name":"Read","tool_input":{{}}}}' | '{bin}' hook tell; }}
    : > "$here/started"
    while [ ! -e "$here/release" ]; do sleep 0.05; done
    RIGGER_SPAWN={OTHERS} '{bin}' emit DecisionMade '{others}' > /dev/null
    RIGGER_SPAWN="${{RIGGER_SPAWN%/*}}/reviewer#0" '{bin}' emit DecisionMade '{own}' > /dev/null
    tell > "$here/told-first"
    tell > "$here/told-second"
    '{bin}' say --read > "$here/read" 2>&1
    echo "pub fn work() {{}}" > work.rs
    ;;
"#
        );
        let scratch = tempfile::tempdir().unwrap();
        let mut said = None;
        let (out, err, ok, fake) =
            run_on_arms_beside_with(root, args, &[], scratch.path(), &arm, |fake| {
                if said.is_none() && unit_started(fake).exists() {
                    docs_says(root, &["file:src/caller.rs"], "not its file");
                    said = Some(docs_says(root, &["file:src/named.rs"], "its file"));
                    release_the_unit(fake);
                }
            });
        assert!(
            ok,
            "{args:?}: the run lands; stderr:\n{err}\nstdout:\n{out}"
        );
        let left =
            |file: &str| std::fs::read_to_string(fake.path().join("bin").join(file)).unwrap();
        let id = said.expect("the builder was at work");
        let row = said_row(root, &id, "docs", "about file:src/named.rs | its file");
        let events = read_run_events(root);
        let decided = recorded(&events, "d-others");
        assert_eq!(
            recorded(&events, "d-own").meta["run_id"],
            decided.meta["run_id"]
        );
        let whose = STAMPS.map(|key| &*decided.meta[key]);
        let row = row + &decided_row(root, "d-others", whose, OTHERS);
        let hooks = ["told-first", "told-second"]
            .map(|file| serde_json::from_str::<Value>(&left(file)).unwrap());
        assert_eq!(
            hooks,
            [adding(&format!("{SAID}{row}")), json!({})],
            "{args:?}"
        );
        assert_eq!(left("read"), "", "{args:?}");
    }
}
