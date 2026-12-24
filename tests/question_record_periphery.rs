//! Periphery for spec 201, A QUESTION ABOUT A SPEC IS RAISED, ANSWERED AND READ: `rigger emit` of
//! a `DecisionMade` carrying `question`, or `answer`, by the operator and by a run's spawn
//! (`RIGGER_SPAWN` exported), and the `rigger_emit` tool of a spawn's own server (`rigger mcp
//! --spawn`), driven through the built binary over a temp project's store, and the question read
//! back by its id with its answers.
//!
//! OWNED HERE: the refusal the binary prints on stderr for either writer and the tool answers its
//! agent with, the event a landed question leaves on disk, a question raised with and without a run
//! started, what `rigger graph --show <id>` and the `rigger_graph` tool's `show` answer for one,
//! from the graph and from the log, and the decision lists that leave one out: `rigger peers`,
//! `rigger_peers` and `rigger prime`; and for an answer, who may give one, what it leaves on disk,
//! what a show of its question or of itself prints, the same lists, and every list of open
//! questions (`rigger owed`, `rigger prime`, `rigger watch`, `rigger status`, the page `rigger dash
//! --export` writes) once it stands.
//!
//! NOT OWNED HERE: the guard's step, the fold and the line over hand-built events
//! (`rigger-domain`'s `questions.rs` tests, which share [`question_rows`], [`answer_rows`],
//! [`held_id_rows`] and [`answer_held_id_rows`] with this suite), and the stamps of the conductor's in-process emits
//! (`rigger-conductor`'s tests).

use crate::common;

use std::path::Path;

use common::cli::{
    emit, emit_folded_line, exported_state, graph_ok, printed_of_questions, question_line,
    question_lines, read_run_events, run_rigger_envs, run_rigger_envs_ok, run_rigger_ok,
    seed_run_events, state_of_questions, temp_store_project,
};
use common::fixtures::{
    a_question, answer_held_id_rows, answer_rows, answering, asking_about, held_id_rows, named,
    not_knowing, question_rows, raising, ANSWER_ID, AS_SPACES, BREAKS_AND_CONTROLS, QUESTION_ID,
};
use common::mcp::{peer_listing, peer_surfaces, McpSession};
use rigger_domain::prompt_surface::{fill, ANSWER_REFUSED_SPAWN, QUESTION_REFUSED_ANSWERED};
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

    let line = |id: &str, who: &str| question_line(root, id, who, "holds\nno work");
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
    let line = question_line(root, "q-tool", "implementer on u1", "holds no work");
    assert_eq!(shown(root, "q-tool"), expected_show("q-tool", &line, None));
}

/// Given a question an earlier run raised, when a spawn of a later run raises another under the
/// same id, then it is refused and the earlier question still reads as it did; under an id of its
/// own it lands. Once the operator has answered the earlier one in the later run, when the operator
/// restates it, then that is refused too.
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

    let answer = answering("a-1", "q-1", "go on").to_string();
    emit(root, "DecisionMade", &answer);
    let before = shown(root, "q-1");
    let data = raising("q-1", "the third", &a_question()).to_string();
    let restated = run_rigger_envs(root, &["emit", "DecisionMade", &data], &[]);
    let refusal = "rigger: rigger_emit: refusing to emit DecisionMade \"q-1\": the question that \
                   holds that id is answered, and its answer was given to the words it has. Raise \
                   this question under a new id.\n";
    assert_eq!(restated, (String::new(), refusal.to_string(), false));
    assert_eq!(
        shown(root, "q-1"),
        before,
        "the answered question reads as it did"
    );
}

/// Given a decision governing a file, a lesson and a finding, recorded in the run or in an earlier
/// one, when the operator runs `rigger emit`, a run's spawn does, or a spawn's agent
/// calls `rigger_emit`, each raising a question under the id of one of them, and when the operator
/// answers a question under that id, then each is refused naming the holder's type, the log gains
/// nothing, and the holder reads by its id and lists among the peers' records as it did.
#[test]
fn a_question_or_answer_under_another_records_id_is_refused_and_the_record_reads_as_it_did() {
    for earlier in [true, false] {
        let dir = temp_store_project();
        let root = dir.path();
        start_run(root, "r1");
        let asked = raising(QUESTION_ID, "wait?", &a_question());
        emit(root, "DecisionMade", &asked.to_string());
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
        let rows = held_id_rows().into_iter().zip(answer_held_id_rows());
        for ((_, holder, answer), (_, _, answered)) in rows {
            let id = holder["id"].as_str().unwrap();
            let refused = answered.expect_err("each holder refuses the answer");
            let by_operator = answering(id, QUESTION_ID, "go on").to_string();
            assert_eq!(
                run_rigger_envs(root, &["emit", "DecisionMade", &by_operator], &[]),
                (
                    String::new(),
                    format!("rigger: rigger_emit: {refused}\n"),
                    false
                ),
                "an answer under {id}, held by an earlier run: {earlier}"
            );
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

/// The question `id` as [`a_question`] puts it, summarized `wait?` and quoting `quote`.
fn quoting(id: &str, quote: &str) -> Value {
    let mut question = a_question();
    question["quote"] = json!(quote);
    raising(id, "wait?", &question)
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
        let data = quoting("q-1", quote).to_string();
        run_rigger_envs_ok(root, &["emit", "DecisionMade", &data], envs);
        let line = question_line(root, "q-1", "implementer on u1", quote);
        assert_eq!(shown(root, "q-1"), expected_show("q-1", &line, None));
    }
}

/// THE WORDS AN ANSWER WAS GIVEN TO ARE FIXED: given a question a run's spawn raised and an "I
/// don't know" said to it, when the spawn restates it, then that lands and it reads with its new
/// words. Once the operator has answered it, when the spawn, its server's `rigger_emit` or the
/// operator restates it, then the refusal says to raise the doubt under a new id, the log gains
/// nothing, the question reads as it did and `rigger owed` lists none. Raised under a new id, the
/// reworded doubt lands and is listed.
#[test]
fn an_answered_question_is_restated_by_no_writer() {
    let dir = temp_store_project();
    let root = dir.path();
    start_run(root, "r1");
    let spawn: &[(&str, &str)] = &[("RIGGER_SPAWN", SPAWN)];
    let raise = |payload: &Value, envs: &[(&str, &str)]| {
        run_rigger_envs(root, &["emit", "DecisionMade", &payload.to_string()], envs)
    };
    let answer = |payload: Value| emit(root, "DecisionMade", &payload.to_string());
    assert!(raise(&quoting("q-1", "first words"), spawn).2);
    answer(not_knowing("a-1", "q-1"));
    assert!(
        raise(&quoting("q-1", "second words"), spawn).2,
        "still open"
    );
    answer(answering("a-2", "q-1", "go on"));

    let said = |id: &str, said: &str| answer_text(root, id, said);
    let line = question_line(root, "q-1", "implementer on u1", "second words")
        + &said(
            "a-1",
            "\"I don't know\" said by no name given at {at}, which settles nothing",
        )
        + &said("a-2", "answered by no name given at {at}: \"go on\"");
    let reads = || (shown(root, "q-1"), read_run_events(root).len());
    let before = reads();
    assert_eq!(before.0, expected_show("q-1", &line, None));
    let reworded = quoting("q-1", "third words");
    let text =
        "refusing to emit DecisionMade \"q-1\": the question that holds that id is answered, \
                and its answer was given to the words it has. Raise this question under a new id.";
    for envs in [spawn, &[]] {
        assert_eq!(
            raise(&reworded, envs),
            (
                String::new(),
                format!("rigger: rigger_emit: {text}\n"),
                false
            ),
            "from {envs:?}"
        );
    }
    assert_eq!(
        raise_by_tool(root, &reworded),
        (
            Value::Null,
            json!({"code": -32603, "message": format!("rigger_emit: {text}")})
        ),
        "from the tool"
    );
    assert_eq!(reads(), before, "nothing landed");
    assert_eq!(owed_questions(root), [""; 0]);

    assert!(raise(&quoting("q-2", "third words"), spawn).2);
    let line = question_line(root, "q-2", "implementer on u1", "third words");
    assert_eq!(owed_questions(root), [line]);
}

/// Given the operator's question, restated while open and then answered, with no run started,
/// before the first run or in an earlier one, when the operator restates it, then that is refused,
/// the log gains nothing and it reads as it did. A restatement already on the log, past the guard,
/// changes no word of what it reads as.
#[test]
fn an_answered_question_keeps_its_words_with_no_run_and_from_an_earlier_run() {
    // (the case, the run started before the question, the one started after its answer)
    for (case, asked_in, restated_in) in [
        ("no run", None, None),
        ("answered before the first run", None, Some("r1")),
        ("answered in an earlier run", Some("r1"), Some("r2")),
    ] {
        let dir = temp_store_project();
        let root = dir.path();
        let start = |run: Option<&str>| run.into_iter().for_each(|run| start_run(root, run));
        start(asked_in);
        for quote in ["first words", "second words"] {
            emit(root, "DecisionMade", &quoting("q-1", quote).to_string());
        }
        let answer = answering("a-1", "q-1", "go on").to_string();
        emit(root, "DecisionMade", &answer);
        start(restated_in);
        let line = question_line(root, "q-1", "no name given", "second words")
            + &answer_text(root, "a-1", "answered by no name given at {at}: \"go on\"");
        let reads = || (shown(root, "q-1"), read_run_events(root).len());
        let before = reads();
        assert_eq!(before.0, expected_show("q-1", &line, None), "{case}");

        let mut reworded = quoting("q-1", "third words");
        reworded["summary"] = json!("stop?");
        let reworded = reworded.to_string();
        let refusal = fill(QUESTION_REFUSED_ANSWERED, &[("id", "q-1")]);
        assert_eq!(
            run_rigger_envs(root, &["emit", "DecisionMade", &reworded], &[]),
            (
                String::new(),
                format!("rigger: rigger_emit: {refusal}\n"),
                false
            ),
            "{case}"
        );
        assert_eq!(reads(), before, "{case}: nothing landed");

        seed_run_events(root, &[("DecisionMade", &reworded)]);
        assert_eq!(shown(root, "q-1"), before.0, "{case}: past the guard");
    }
}

/// Given a question on the log, with no run started and with one, when the operator runs `rigger
/// emit DecisionMade` with each answer row, then a row that lands prints the emitted line and
/// leaves exactly its payload on the log after the question; a row the guard refuses prints the
/// guard's text on stderr, fails and leaves nothing.
#[test]
fn rigger_emit_lands_the_operators_whole_answer_and_refuses_one_lacking_a_part() {
    for started in [false, true] {
        for (case, payload, answer) in answer_rows() {
            let dir = temp_store_project();
            let root = dir.path();
            if started {
                start_run(root, "r1");
            }
            let question = raising(QUESTION_ID, "wait?", &a_question());
            emit(root, "DecisionMade", &question.to_string());
            let argv = ["emit", "DecisionMade", &payload.to_string()];
            let observed = run_rigger_envs(root, &argv, &[]);
            let mut log = logged_decisions(root);
            assert_eq!(log.remove(0).1, question, "{case}");
            let expected = match answer {
                Ok(()) => {
                    let position = log.first().map_or(0, |(position, _, _)| *position);
                    let line = emit_folded_line("DecisionMade", position);
                    ((line, String::new(), true), vec![(position, payload, None)])
                }
                Err(text) => (
                    (
                        String::new(),
                        format!("rigger: rigger_emit: {text}\n"),
                        false,
                    ),
                    vec![],
                ),
            };
            assert_eq!((observed, log), expected, "run started: {started}: {case}");
        }
    }
}

/// AN AGENT'S ANSWER IS REFUSED: given a question on the log of a run, when an agent working in
/// that run answers it, under no name or a person's, with a choice or an "I don't know", through
/// `rigger emit` with its spawn exported, named by `--spawn`, or hidden behind an empty `--spawn`,
/// or through its server's `rigger_emit`, then the refusal says who may answer, the log gains
/// nothing and `rigger owed` still lists the question as it did. The operator's own empty `--spawn`
/// stamps nothing, and that answer lands.
#[test]
fn an_answer_from_an_agent_of_a_run_is_refused_whatever_name_it_gives() {
    let dir = temp_store_project();
    let root = dir.path();
    start_run(root, "r1");
    emit(
        root,
        "DecisionMade",
        &asking_about(QUESTION_ID, "specs/x.md").to_string(),
    );
    let before = logged_decisions(root);
    let text = fill(ANSWER_REFUSED_SPAWN, &[("id", ANSWER_ID)]);
    let says = answering(ANSWER_ID, QUESTION_ID, "go on");
    let exported: &[(&str, &str)] = &[("RIGGER_SPAWN", SPAWN)];
    for payload in [
        says.clone(),
        named(says.clone(), "byran"),
        named(not_knowing(ANSWER_ID, QUESTION_ID), "byran"),
    ] {
        let data = payload.to_string();
        // (the arguments after `rigger emit`, the environment)
        type Way<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)]);
        let ways: [Way; 3] = [
            (&["DecisionMade", &data], exported),
            (&["--spawn", SPAWN, "DecisionMade", &data], &[]),
            (&["--spawn", "", "DecisionMade", &data], exported),
        ];
        for (args, envs) in ways {
            assert_eq!(
                run_rigger_envs(root, &[&["emit"], args].concat(), envs),
                (
                    String::new(),
                    format!("rigger: rigger_emit: {text}\n"),
                    false
                ),
                "{args:?} from {envs:?}"
            );
        }
        assert_eq!(
            raise_by_tool(root, &payload),
            (
                Value::Null,
                json!({"code": -32603, "message": format!("rigger_emit: {text}")})
            ),
            "{payload}, from the tool"
        );
    }
    assert_eq!(logged_decisions(root), before, "nothing landed");
    assert_eq!(owed_questions(root), question_lines(root, &[QUESTION_ID]));

    let argv = ["emit", "--spawn", "", "DecisionMade", &says.to_string()];
    run_rigger_envs_ok(root, &argv, &[]);
    assert_eq!(logged_decisions(root).last().unwrap().2, None);
    assert_eq!(owed_questions(root), [""; 0]);
}

/// The questions `rigger owed` lists in `root`, a project owing nothing else, each less its age.
fn owed_questions(root: &Path) -> Vec<String> {
    let printed = run_rigger_ok(root, &["owed"]);
    let lines = printed.lines().filter_map(|line| line.split_once("s "));
    lines
        .filter(|(age, _)| age.bytes().all(|b| b.is_ascii_digit()))
        .map(|(_, question)| question.to_string())
        .collect()
}

/// What a question's line says of the record `id` on `root`'s log, an answer or an "I don't know",
/// as `; <id> <said>` with its time in `said`'s `{at}`.
fn answer_text(root: &Path, id: &str, said: &str) -> String {
    let events = read_run_events(root);
    let answer = (events.iter())
        .find(|e| rigger::run::graph_node_id(e).as_deref() == Some(id))
        .expect("the answer is on the log");
    let at = rigger::eventstore::utc(answer.recorded_at);
    format!("; {id} {}", said.replace("{at}", &at))
}

/// Given a question a run's spawn raised, and then, each at the terminal, an "I don't know", an
/// answer in one of its choices by no name, a later one in a person's own words once another run
/// has started, and another "I don't know", when the question or any of those records is read by
/// its id, then `rigger graph --show` and the `rigger_graph` tool print the question whole with
/// each of them in order: who, when, the words, the earlier answer as replaced, and each "I don't
/// know" as settling nothing. Once `rigger reset --runs` drops the earlier run's records from the
/// graph, each reads the same from the log.
#[test]
fn a_question_reads_by_its_id_with_every_answer_by_whom_when_and_how() {
    let dir = temp_store_project();
    let root = dir.path();
    let answer = |payload: Value| emit(root, "DecisionMade", &payload.to_string());
    start_run(root, "r1");
    let raised = raising("q-1", "wait?", &a_question()).to_string();
    let spawn = [("RIGGER_SPAWN", SPAWN)];
    run_rigger_envs_ok(root, &["emit", "DecisionMade", &raised], &spawn);
    let mut line = question_line(root, "q-1", "implementer on u1", "holds no work");
    let unknown = "\"I don't know\" said by sam at {at}, which settles nothing";
    let standing = |words: &str| format!("answered by no name given at {{at}}: \"{words}\"");

    assert_eq!(shown(root, "q-1"), expected_show("q-1", &line, None));
    answer(named(not_knowing("a-1", "q-1"), "sam"));
    line += &answer_text(root, "a-1", unknown);
    assert_eq!(shown(root, "q-1"), expected_show("q-1", &line, None));
    answer(answering("a-2", "q-1", "wait"));
    let first = format!("{line}{}", answer_text(root, "a-2", &standing("wait")));
    assert_eq!(shown(root, "q-1"), expected_show("q-1", &first, None));

    start_run(root, "r2");
    answer(named(
        answering("a-3", "q-1", "neither: split the piece"),
        "byran",
    ));
    answer(named(not_knowing("a-4", "q-1"), "sam"));
    line += &answer_text(root, "a-2", &format!("{} (replaced)", standing("wait")));
    let own_words = "answered by byran at {at}: \"neither: split the piece\"";
    line += &answer_text(root, "a-3", own_words);
    line += &answer_text(root, "a-4", unknown);
    let of_answer = |id: &str, note: Option<&str>| {
        let suffix = note.map_or(String::new(), |note| format!("  ({note})\n"));
        (
            format!("show {id}\n  kind decision   degree 0\n  question {line}\n{suffix}"),
            json!({"id": id, "kind": "decision", "degree": 0, "question": line}),
            json!(note),
        )
    };
    let noted = Some(rigger::sidecar::LOGGED_SITE_NOTE);
    assert_eq!(shown(root, "q-1"), expected_show("q-1", &line, None));
    for id in ["a-1", "a-2", "a-3", "a-4"] {
        assert_eq!(shown(root, id), of_answer(id, None), "{id}, from the graph");
    }
    run_rigger_ok(root, &["reset", "--runs"]);
    assert_eq!(shown(root, "q-1"), expected_show("q-1", &line, noted));
    assert_eq!(shown(root, "a-2"), of_answer("a-2", noted), "from the log");
}

/// A SETTLED QUESTION LEAVES EVERY LIST OF OPEN ONES, and one answered "I don't know" stays in each
/// saying so: given two questions about the spec of a run ready to merge, taken step by step, when
/// a person runs `rigger owed`, `rigger prime`, `rigger watch --once` and `rigger status`, and
/// exports the dashboard page, then each names the questions still open, each with who said "I don't
/// know" to it and when, counts them, or says none; an "I don't know" said after an answer, and a
/// later run of the same spec, open nothing again. The second question quotes words holding each
/// kind of line break, and each prints it on one line.
#[test]
fn an_answered_question_leaves_every_list_and_an_i_dont_know_shows_in_each() {
    let dir = temp_store_project();
    let root = dir.path();
    let answer = |payload: Value| emit(root, "DecisionMade", &payload.to_string());
    let ready_run = |run: &str| {
        start_run(root, run);
        seed_run_events(
            root,
            &[
                ("UnitStarted", r#"{"id":"u1","agent":"worker"}"#),
                ("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
            ],
        );
    };
    let ask = |id: &str| answer(asking_about(id, "specs/x.md"));
    let ask_broken = |id: &str| {
        let mut question = asking_about(id, "specs/x.md");
        question["question"]["quote"] = json!(format!("holds{BREAKS_AND_CONTROLS}no work"));
        answer(question);
    };
    // (the case, the step taken, the ids left open, each with the "I don't know"s said to it)
    type Step<'a> = (&'a str, Box<dyn Fn() + 'a>, &'a [(&'a str, &'a [&'a str])]);
    let steps: [Step; 7] = [
        (
            "two asked",
            Box::new(|| {
                ready_run("r1");
                ask("q-1");
                ask_broken("q-2");
            }),
            &[("q-1", &[]), ("q-2", &[])],
        ),
        (
            "an I don't know to the first",
            Box::new(|| answer(named(not_knowing("a-1", "q-1"), "sam"))),
            &[("q-1", &["a-1"]), ("q-2", &[])],
        ),
        (
            "another",
            Box::new(|| answer(named(not_knowing("a-2", "q-1"), "sam"))),
            &[("q-1", &["a-1", "a-2"]), ("q-2", &[])],
        ),
        (
            "the first answered",
            Box::new(|| answer(answering("a-3", "q-1", "go on"))),
            &[("q-2", &[])],
        ),
        (
            "an I don't know after that answer",
            Box::new(|| answer(not_knowing("a-4", "q-1"))),
            &[("q-2", &[])],
        ),
        (
            "a later run of the same spec",
            Box::new(|| ready_run("r2")),
            &[("q-2", &[])],
        ),
        (
            "the second answered in the answerer's own words",
            Box::new(|| answer(answering("a-5", "q-2", "neither"))),
            &[],
        ),
    ];
    for (case, step, open) in steps {
        step();
        let unknown = "\"I don't know\" said by sam at {at}, which settles nothing";
        let lines: Vec<String> = (open.iter())
            .map(|(id, unknowns)| {
                let said = unknowns.iter().map(|a| answer_text(root, a, unknown));
                let quote = match *id {
                    "q-2" => format!("holds{AS_SPACES}no work"),
                    _ => "holds no work".to_string(),
                };
                question_line(root, id, "no name given", &quote) + &said.collect::<String>()
            })
            .collect();
        assert_eq!(owed_questions(root), lines, "{case}: owed");
        let counted = match lines.len() {
            0 => rigger::prompt_surface::NOTHING_OWED.to_string(),
            n => format!("open obligations: 0, open questions: {n} - rigger owed lists them"),
        };
        let primed = run_rigger_ok(root, &["prime"]);
        assert_eq!(primed.lines().next(), Some(&counted[..]), "{case}: prime");
        let watched = run_rigger_ok(root, &["watch", "--once"]);
        let watched: Vec<&str> = (watched.lines())
            .filter_map(|line| line.strip_prefix("open question: "))
            .filter_map(|line| line.split_once(" - ")?.1.split(" (respond: ").next())
            .collect();
        assert_eq!(watched, lines, "{case}: watch");
        let named = Some(Some(lines));
        let status = printed_of_questions(&run_rigger_ok(root, &["status"]));
        assert_eq!(status, named, "{case}: status");
        let page = state_of_questions(&exported_state(root));
        assert_eq!(page, named, "{case}: the exported page");
    }
}

/// NOT A PEER DECISION: given a decision, and a question and an answer to it recorded after it,
/// when an agent or the operator lists the decisions, through `rigger peers`, `rigger_peers` and
/// `rigger prime`, then each lists the decision alone, since a question's recommendation is no
/// ruling and an answer reads with its question.
#[test]
fn a_question_and_its_answer_are_listed_with_no_decision() {
    let dir = temp_store_project();
    let root = dir.path();
    emit(root, "DecisionMade", r#"{"id":"d-1","summary":"chose"}"#);
    emit(
        root,
        "DecisionMade",
        &raising("q-1", "wait?", &a_question()).to_string(),
    );
    emit(
        root,
        "DecisionMade",
        &answering("a-1", "q-1", "go on").to_string(),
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
