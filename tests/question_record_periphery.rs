//! Periphery for spec 201, A QUESTION ABOUT A SPEC IS RAISED AND READ: `rigger emit` of a
//! `DecisionMade` carrying `question`, by the operator and by a run's spawn (`RIGGER_SPAWN`
//! exported), and the `rigger_emit` tool of a spawn's own server (`rigger mcp --spawn`), driven
//! through the built binary over a temp project's store, and the question read back by its id.
//!
//! OWNED HERE: the refusal the binary prints on stderr for either writer and the tool answers its
//! agent with, the event a landed question leaves on disk, a question raised with and without a run
//! started, what `rigger graph --show <id>` and the `rigger_graph` tool's `show` answer for one,
//! from the graph and from the log, and the decision lists that leave one out: `rigger peers`,
//! `rigger_peers` and `rigger prime`.
//!
//! NOT OWNED HERE: the guard's step, the fold and the line over hand-built events
//! (`rigger-domain`'s `questions.rs` tests, which share [`question_rows`] and [`held_id_rows`] with
//! this suite), and the stamps of the conductor's in-process emits (`rigger-conductor`'s tests).

use crate::common;

use std::path::Path;

use common::cli::{
    emit, emit_folded_line, graph_ok, read_run_events, run_rigger_envs, run_rigger_envs_ok,
    run_rigger_ok, seed_run_events, temp_store_project,
};
use common::fixtures::{a_question, held_id_rows, question_rows, raising};
use common::mcp::{peer_listing, peer_surfaces, McpSession};
use rigger::eventstore::utc;
use serde_json::{json, Value};

/// The spawn every stamped question is raised by.
const SPAWN: &str = "u1/implementer#0";

/// Start run `run` on `root`'s log.
fn start_run(root: &Path, run: &str) {
    let started = json!({"run": run, "spec": "specs/x.md"}).to_string();
    seed_run_events(root, &[("RunStarted", &started)]);
}

/// One writer of a question: its name, whether a run was started, and the environment it emits from.
type Writer<'a> = (&'a str, bool, &'a [(&'a str, &'a str)]);

/// Given a project where no run was started, or one was, when the operator or a run's spawn runs
/// `rigger emit DecisionMade` with each question row, then a row that lands prints the emitted
/// line and leaves exactly its payload on the log; a row the guard refuses prints the guard's text
/// on stderr, fails and leaves nothing.
#[test]
fn rigger_emit_lands_a_whole_question_and_refuses_one_lacking_a_part_from_any_writer() {
    let writers: [Writer; 3] = [
        ("the operator, no run", false, &[]),
        ("the operator, in a run", true, &[]),
        ("a spawn of the run", true, &[("RIGGER_SPAWN", SPAWN)]),
    ];
    for (writer, started, envs) in writers {
        for (case, payload, answer) in question_rows() {
            let dir = temp_store_project();
            let root = dir.path();
            if started {
                start_run(root, "r1");
            }
            let argv = ["emit", "DecisionMade", &payload.to_string()];
            let observed = run_rigger_envs(root, &argv, envs);
            let log = logged_decisions(root);
            let position = log.first().map_or(0, |(position, _, _)| *position);
            let log: Vec<(u64, Value)> = (log.into_iter())
                .map(|(position, data, _)| (position, data))
                .collect();
            let (printed, landed) = match answer {
                Ok(()) => (
                    (
                        emit_folded_line("DecisionMade", position),
                        String::new(),
                        true,
                    ),
                    vec![(position, payload)],
                ),
                Err(text) => (
                    (
                        String::new(),
                        format!("rigger: rigger_emit: {text}\n"),
                        false,
                    ),
                    vec![],
                ),
            };
            assert_eq!((observed, log), (printed, landed), "{writer}: {case}");
        }
    }
}

/// Every `DecisionMade` on `root`'s log: its position, its payload and the spawn stamped on it.
fn logged_decisions(root: &Path) -> Vec<(u64, Value, Option<String>)> {
    (read_run_events(root).into_iter())
        .filter(|e| e.type_ == "DecisionMade")
        .map(|e| {
            let spawn = e.meta.get(rigger::conductor::META_SPAWN).cloned();
            (e.position, serde_json::from_slice(&e.data).unwrap(), spawn)
        })
        .collect()
}

/// The line the question `id` on `root`'s log reads as, asked by `who`: [`a_question`] summarized
/// `wait?` and quoting `quote`, at the time its record was written.
fn expected_line(root: &Path, id: &str, who: &str, quote: &str) -> String {
    let event = read_run_events(root)
        .into_iter()
        .find(|e| rigger::run::graph_node_id(e).as_deref() == Some(id))
        .expect("the question is on the log");
    format!(
        "{id} asked by {who} at {} about specs/x.md: wait? (quotes: \"{quote}\"; choices: (1) \
         wait, leading to: the piece stops; (2) go on, leading to: the piece lands; recommends: \
         go on)",
        utc(event.recorded_at)
    )
}

/// What [`shown`] answers for the question `id` reading as `line`, under the source note `note`.
fn expected_show(id: &str, line: &str, note: Option<&str>) -> (String, Value, Value) {
    let suffix = note.map_or(String::new(), |note| format!("  ({note})\n"));
    (
        format!(
            "show {id}\n  kind decision   degree 0\n  summary wait?\n  question {}\n{suffix}",
            line.replace('\n', " ")
        ),
        json!({"id": id, "kind": "decision", "degree": 0, "summary": "wait?",
               "question": line}),
        json!(note),
    )
}

/// What `rigger graph --show <id>` prints under its label in `root`, and the `rigger_graph` tool's
/// `site` and `note` for the same `show`.
fn shown(root: &Path, id: &str) -> (String, Value, Value) {
    let printed = graph_ok(root, &["graph", "--show", id]);
    let mut mcp = McpSession::start(root);
    let mut answer = mcp.graph_tool(json!({"show": id}));
    mcp.finish_cleanly();
    (printed, answer["site"].take(), answer["note"].take())
}

/// The structured answer and the error of one `rigger_emit` call raising `data` as a
/// `DecisionMade`, made to [`SPAWN`]'s own server over `root`; the one not answered is null.
fn raise_by_tool(root: &Path, data: &Value) -> (Value, Value) {
    let mut mcp = McpSession::start_with(root, &["mcp", "--spawn", SPAWN]);
    let mut reply = mcp.tool_call("rigger_emit", json!({"type": "DecisionMade", "data": data}));
    mcp.finish_cleanly();
    (
        reply["result"]["structuredContent"].take(),
        reply["error"].take(),
    )
}

/// Given a question raised at the terminal with no run live, one raised there under a name in a
/// run, and one a run's spawn raises, when each is read by its id, then `rigger graph --show` and
/// the `rigger_graph` tool print it whole: who asked, on which piece where there was one, when,
/// the spec, the quoted words, each choice with what it leads to, and the one it recommends. A
/// decision reads as it did, with no question. Once a later run starts and `rigger reset --runs`
/// drops the records from the graph, each reads the same from the log.
#[test]
fn a_question_reads_by_its_id_with_who_asked_when_and_on_which_piece() {
    let dir = temp_store_project();
    let root = dir.path();
    // A quote on two lines prints on one at the terminal and as given through the tool.
    let mut question = a_question();
    question["quote"] = json!("holds\nno work");
    let raise = |id: &str, by: Option<&str>, envs: &[(&str, &str)]| {
        let mut data = raising(id, "wait?", &question);
        if let Some(by) = by {
            data["by"] = json!(by);
        }
        run_rigger_envs_ok(root, &["emit", "DecisionMade", &data.to_string()], envs);
    };
    raise("q-bare", None, &[]);
    start_run(root, "r1");
    raise("q-named", Some("byran"), &[]);
    raise("q-spawn", Some("byran"), &[("RIGGER_SPAWN", SPAWN)]);
    emit(root, "DecisionMade", r#"{"id":"d-1","summary":"chose"}"#);

    let line = |id: &str, who: &str| expected_line(root, id, who, "holds\nno work");
    let asked = [
        ("q-bare", line("q-bare", "no name given")),
        ("q-named", line("q-named", "byran")),
        ("q-spawn", line("q-spawn", "implementer on u1")),
    ];
    for (id, line) in &asked {
        assert_eq!(
            shown(root, id),
            expected_show(id, line, None),
            "{id}, from the graph"
        );
    }
    assert_eq!(
        shown(root, "d-1"),
        (
            "show d-1\n  kind decision   degree 0\n  summary chose\n".to_string(),
            json!({"id": "d-1", "kind": "decision", "degree": 0, "summary": "chose"}),
            Value::Null
        ),
        "a decision asks nothing"
    );

    start_run(root, "r2");
    run_rigger_ok(root, &["reset", "--runs"]);
    let note = Some(rigger::sidecar::LOGGED_SITE_NOTE);
    for (id, line) in &asked {
        assert_eq!(
            shown(root, id),
            expected_show(id, line, note),
            "{id}, from the log"
        );
    }
}

/// Given a run's spawn's own server, with no run started and with one, when its agent calls
/// `rigger_emit` with each question row, then a row that lands answers its position as folded and
/// leaves exactly its payload on the log, stamped with the bound spawn; a row the guard refuses
/// answers the guard's text as the call's error and leaves nothing.
#[test]
fn a_spawns_rigger_emit_tool_lands_a_whole_question_and_refuses_one_lacking_a_part() {
    for started in [false, true] {
        for (case, payload, answer) in question_rows() {
            let dir = temp_store_project();
            let root = dir.path();
            if started {
                start_run(root, "r1");
            }
            let replied = raise_by_tool(root, &payload);
            let log = logged_decisions(root);
            let (expected, landed) = match answer {
                Ok(()) => {
                    let position = log.first().map_or(0, |(position, _, _)| *position);
                    (
                        (json!({"position": position, "folded": true}), Value::Null),
                        vec![(position, payload, Some(SPAWN.to_string()))],
                    )
                }
                Err(text) => (
                    (
                        Value::Null,
                        json!({"code": -32603, "message": format!("rigger_emit: {text}")}),
                    ),
                    vec![],
                ),
            };
            assert_eq!(
                (replied, log),
                (expected, landed),
                "run started: {started}: {case}"
            );
        }
    }
}

/// Given a question a spawn's agent raises through its server's `rigger_emit`, naming itself
/// someone else, when it is read by its id, then it reads as asked by the bound spawn's role on its
/// piece.
#[test]
fn a_question_raised_by_the_rigger_emit_tool_reads_the_bound_spawn_as_who_asked() {
    let dir = temp_store_project();
    let root = dir.path();
    let mut data = raising("q-tool", "wait?", &a_question());
    data["by"] = json!("byran");
    let (_, error) = raise_by_tool(root, &data);
    assert_eq!(error, Value::Null);
    let line = expected_line(root, "q-tool", "implementer on u1", "holds no work");
    assert_eq!(shown(root, "q-tool"), expected_show("q-tool", &line, None));
}

/// Given a question an earlier run raised, when a spawn of a later run raises another under the
/// same id, then it is refused and the earlier question still reads as it did; under an id of its
/// own it lands.
#[test]
fn a_later_runs_question_never_replaces_an_earlier_runs() {
    let dir = temp_store_project();
    let root = dir.path();
    let spawn = [("RIGGER_SPAWN", SPAWN)];
    let raise = |id: &str, summary: &str| {
        let data = raising(id, summary, &a_question()).to_string();
        run_rigger_envs(root, &["emit", "DecisionMade", &data], &spawn)
    };
    start_run(root, "r1");
    assert!(raise("q-1", "the first").2, "the first question lands");
    start_run(root, "r2");
    let before = shown(root, "q-1");
    assert_eq!(
        raise("q-1", "the second"),
        (
            String::new(),
            "rigger: rigger_emit: refusing to emit DecisionMade \"q-1\": a question raised before \
             this run holds that id, and this one would replace it. Pick a new id.\n"
                .to_string(),
            false
        )
    );
    assert_eq!(
        shown(root, "q-1"),
        before,
        "the earlier question is untouched"
    );
    assert!(raise("q-2", "the second").2, "its own id lands it");
}

/// Given a decision governing a file, a lesson and a finding, recorded in the run or in an earlier
/// one, when the operator runs `rigger emit`, a run's spawn does, or a spawn's agent
/// calls `rigger_emit`, each raising a question under the id of one of them, then it is refused
/// naming the holder's type, the log gains nothing, and the holder reads by its id and lists among
/// the peers' records as it did.
#[test]
fn a_question_under_another_records_id_is_refused_and_the_record_reads_as_it_did() {
    for earlier in [true, false] {
        let dir = temp_store_project();
        let root = dir.path();
        start_run(root, "r1");
        for (type_, holder, _) in held_id_rows() {
            emit(root, type_, &holder.to_string());
        }
        if earlier {
            start_run(root, "r2");
        }
        let reads = || {
            let ids = held_id_rows().into_iter().map(|(_, holder, _)| holder);
            let sites = ids.map(|holder| shown(root, holder["id"].as_str().unwrap()));
            let peers = peer_surfaces(root, &["a.rs"]);
            (
                sites.collect::<Vec<_>>(),
                peers,
                read_run_events(root).len(),
            )
        };
        let before = reads();
        for (_, holder, answer) in held_id_rows() {
            let id = holder["id"].as_str().unwrap();
            let text = answer.expect_err("each holder refuses the question");
            let question = raising(id, "wait?", &a_question());
            let argv = ["emit", "DecisionMade", &question.to_string()];
            for envs in [&[][..], &[("RIGGER_SPAWN", SPAWN)]] {
                assert_eq!(
                    run_rigger_envs(root, &argv, envs),
                    (
                        String::new(),
                        format!("rigger: rigger_emit: {text}\n"),
                        false
                    ),
                    "{id}, from {envs:?}, held by an earlier run: {earlier}"
                );
            }
            assert_eq!(
                raise_by_tool(root, &question),
                (
                    Value::Null,
                    json!({"code": -32603, "message": format!("rigger_emit: {text}")})
                ),
                "{id}, from the tool, held by an earlier run: {earlier}"
            );
        }
        assert_eq!(reads(), before, "held by an earlier run: {earlier}");
    }
}

/// Given a question a run's spawn raised, when the same spawn and then the operator raise it again
/// under its id with other words, and the operator once more after a later run has started, then
/// each lands, and it reads with its newest words as asked by the spawn at the time it was first
/// raised.
#[test]
fn a_question_restated_under_its_own_id_lands_and_keeps_who_first_asked_it() {
    let dir = temp_store_project();
    let root = dir.path();
    start_run(root, "r1");
    // (the quoted words, the run started before the raise, the environment it emits from)
    for (quote, run, envs) in [
        ("first words", None, &[("RIGGER_SPAWN", SPAWN)][..]),
        ("second words", None, &[("RIGGER_SPAWN", SPAWN)]),
        ("third words", None, &[]),
        ("fourth words", Some("r2"), &[]),
    ] {
        if let Some(run) = run {
            start_run(root, run);
        }
        let mut question = a_question();
        question["quote"] = json!(quote);
        let data = raising("q-1", "wait?", &question).to_string();
        run_rigger_envs_ok(root, &["emit", "DecisionMade", &data], envs);
        let line = expected_line(root, "q-1", "implementer on u1", quote);
        assert_eq!(shown(root, "q-1"), expected_show("q-1", &line, None));
    }
}

/// NOT A PEER DECISION: given a decision and a question raised after it, when an agent or the
/// operator lists the decisions, through `rigger peers`, `rigger_peers` and `rigger prime`, then
/// each lists the decision alone, since a question's recommendation is no ruling.
#[test]
fn a_question_is_listed_with_no_decision() {
    let dir = temp_store_project();
    let root = dir.path();
    emit(root, "DecisionMade", r#"{"id":"d-1","summary":"chose"}"#);
    emit(
        root,
        "DecisionMade",
        &raising("q-1", "wait?", &a_question()).to_string(),
    );
    assert_eq!(
        peer_surfaces(root, &[]),
        peer_listing(&["decision d-1 | LIVE | chose"])
    );
    let prime = run_rigger_envs_ok(root, &["prime"], &[(rigger::driver::SPAWN_ENV, SPAWN)]);
    let listed = prime
        .split_once(rigger::prompt_surface::PRIME_DECISIONS_HEADER)
        .map(|(_, listed)| listed);
    assert_eq!(listed, Some("\n- d-1: chose\n"));
}
