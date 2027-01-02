//! Periphery for spec 201, A QUESTION ABOUT A SPEC IS RAISED, ANSWERED AND READ: `rigger emit` of
//! a `DecisionMade` carrying `question`, or `answer`, by the operator and by a run's spawn
//! (`RIGGER_SPAWN` exported), and the `rigger_emit` tool of a spawn's own server (`rigger mcp
//! --spawn`), driven through the built binary over a temp project's store, and the question read
//! back by its id with its answers.
//!
//! OWNED HERE: the refusal the binary prints on stderr for either writer and the tool answers its
//! agent with, a payload that is no JSON object among them, the event a landed question leaves on disk, a question raised with and without a run
//! started, what `rigger graph --show <id>` and the `rigger_graph` tool's `show` answer for one,
//! from the graph and from the log, and the decision lists that leave one out: `rigger peers`,
//! `rigger_peers` and `rigger prime`; and for an answer, who may give one, what it leaves on disk,
//! what a show of its question or of itself prints, the same lists, and every list of open
//! questions (`rigger owed`, `rigger prime`, `rigger watch`, `rigger status`, the state `rigger
//! dash` serves) once it stands; and for the owner's answer (spec 241), that it stands over any other's, which of
//! his stands, the refusal of another's while his does, what an agent started since is given, and that a piece
//! gone on with an earlier one does not wait again; and for a claim that a question holds a piece (spec 202), beside
//! its question or on one already asked, what each writer is told at once, what a show, `rigger owed`,
//! `rigger watch` and the dash's state say of it, in its run and in the next, the refusals of a claim on one
//! already asked, the same decision lists, and what each agent of a run `rigger run` drives is told
//! of its own claim, and how the run's end shows the piece it holds: the agents that plan, that review
//! a piece and that check the run in; and when a
//! reviewer's claim stops being undecided, whose driven outage is `tests/cli.rs`'s.
//!
//! NOT OWNED HERE: the guard's step, the fold and the line over hand-built events
//! (`rigger-domain`'s `questions.rs` tests, which share [`question_rows`], [`answer_rows`],
//! [`held_id_rows`], [`answer_held_id_rows`], [`claim_rows`] and the claims' grounds with this suite), and the stamps of the conductor's in-process emits
//! (`rigger-conductor`'s tests).

use crate::common;

use std::path::Path;
use std::time::Duration;

use common::cli::{
    answered_text, answers_by_his_line, append_whole_events, claimed_text, emit, emit_decision,
    emit_folded_line, graph_ok, handed_text, hours_ago, open_graph, printed_of_questions,
    question_line, question_lines, read_run_events, recorded_at, run_rigger_envs,
    run_rigger_envs_ok, run_rigger_ok, seed_aged_decision, seed_run_events, served_state,
    start_run, state_of_questions, temp_store_project, the_owners_since, typed_answer, unsure_text,
    HostsRecord,
};
use common::fixtures::{
    a_harm, a_question, an_unclear, answer_held_id_rows, answer_rows, answering, asking_about,
    claim_rows, claiming, folds, ground_rows, handing_over, held_id_rows, named, not_an_object,
    not_knowing, on_piece, question_rows, raising, waiting_on, what_an_answer_does, ANSWER_ID,
    AS_SPACES, BREAKS_AND_CONTROLS, CLAIM_ID, NOT_OBJECTS, QUESTION_ID,
};
use common::mcp::{peer_listing, peer_surfaces, McpSession};
use rigger::eventstore::Event;
use rigger_domain::prompt_surface::{
    fill, ANSWER_LINE, ANSWER_REFUSED_HIS, ANSWER_REFUSED_SPAWN, ANSWER_REFUSED_STANDS,
    ANSWER_REPLACED, ANSWER_UNKNOWN_LINE, QUESTION_REFUSED_ANSWERED, QUESTION_THE_ORCHESTRATORS,
};
use rigger_domain::questions::META_TO_THE_OWNER;
use serde_json::{json, Value};

/// The spawn every stamped question is raised by.
const SPAWN: &str = "u1/implementer#0";

/// The spec every run is started from.
const SPEC: &str = "specs/x.md";

/// What `rigger emit` prints of a record the guard refuses with `text`, and that it fails.
fn refused(text: &str) -> (String, String, bool) {
    (
        String::new(),
        format!("rigger: rigger_emit: {text}\n"),
        false,
    )
}

/// What the `rigger_emit` tool answers for a record the guard refuses with `text`
/// ([`raise_by_tool`]).
fn refused_by_tool(text: &str) -> (Value, Value) {
    (
        Value::Null,
        json!({"code": -32603, "message": format!("rigger_emit: {text}")}),
    )
}

/// A `DecisionMade` on the log: its position, its payload and the spawn stamped on it.
type Logged = (u64, Value, Option<String>);

/// What a record the guard `answer`s is printed as at the terminal and leaves on a log that held no
/// record of its own, whose first is now `log`'s: landed, the emitted line and exactly `payload` as
/// `spawn` stamps it; refused, the guard's text and nothing.
fn landed_or_refused(
    answer: Result<(), String>,
    log: &[Logged],
    payload: Value,
    spawn: Option<&str>,
) -> ((String, String, bool), Vec<Logged>) {
    let position = log.first().map_or(0, |(position, _, _)| *position);
    match answer {
        Ok(()) => {
            let line = emit_folded_line("DecisionMade", position);
            let landed = (position, payload, spawn.map(str::to_string));
            ((line, String::new(), true), vec![landed])
        }
        Err(text) => (refused(&text), vec![]),
    }
}

/// One writer of a question: its name, whether a run was started, and the spawn it emits as.
type Writer<'a> = (&'a str, bool, Option<&'a str>);

/// Given a project where no run was started, or one was, when the operator or a run's spawn runs
/// `rigger emit DecisionMade` with each question row, then a row that lands prints the emitted
/// line and leaves exactly its payload on the log, stamped with the spawn that wrote it alone; a row
/// the guard refuses prints the guard's text on stderr, fails and leaves nothing.
#[test]
fn rigger_emit_lands_a_whole_question_and_refuses_one_lacking_a_part_from_any_writer() {
    let writers: [Writer; 3] = [
        ("the operator, no run", false, None),
        ("the operator, in a run", true, None),
        ("a spawn of the run", true, Some(SPAWN)),
    ];
    for (writer, started, spawn) in writers {
        let envs: Vec<(&str, &str)> = spawn.map(|id| ("RIGGER_SPAWN", id)).into_iter().collect();
        for (case, payload, answer) in question_rows() {
            let dir = temp_store_project();
            let root = dir.path();
            if started {
                start_run(root, "r1", SPEC);
            }
            let argv = ["emit", "DecisionMade", &payload.to_string()];
            let observed = run_rigger_envs(root, &argv, &envs);
            let log = logged_decisions(root);
            let expected = landed_or_refused(answer, &log, payload, spawn);
            assert_eq!((observed, log), expected, "{writer}: {case}");
        }
    }
}

/// Every `DecisionMade` on `root`'s log.
fn logged_decisions(root: &Path) -> Vec<Logged> {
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
    expected_site(id, Some("wait?"), line, note)
}

/// What [`shown`] answers for the record `id`, a question summarized `summary` or an answer with no
/// summary of its own, whose question reads as `line`, under the source note `note`.
fn expected_site(
    id: &str,
    summary: Option<&str>,
    line: &str,
    note: Option<&str>,
) -> (String, Value, Value) {
    let printed = summary.map_or(String::new(), |summary| format!("  summary {summary}\n"));
    let suffix = note.map_or(String::new(), |note| format!("  ({note})\n"));
    let mut site = json!({"id": id, "kind": "decision", "degree": 0, "question": line});
    if let Some(summary) = summary {
        site["summary"] = json!(summary);
    }
    (
        format!(
            "show {id}\n  kind decision   degree 0\n{printed}  question {}\n{suffix}",
            line.replace('\n', " ")
        ),
        site,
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
    start_run(root, "r1", SPEC);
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

    start_run(root, "r2", SPEC);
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
                start_run(root, "r1", SPEC);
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
                Err(text) => (refused_by_tool(&text), vec![]),
            };
            assert_eq!(
                (replied, log),
                (expected, landed),
                "run started: {started}: {case}"
            );
        }
    }
}

/// Given a run's spawn's own server, when its agent calls `rigger_emit` with a payload that is no
/// JSON object, an array the fold would read by position included, then the call's error says so and
/// the log gains nothing.
#[test]
fn a_spawns_rigger_emit_tool_refuses_a_payload_that_is_no_json_object() {
    let dir = temp_store_project();
    let root = dir.path();
    start_run(root, "r1", SPEC);
    for payload in NOT_OBJECTS {
        let data = serde_json::from_str(payload).expect("the payload is JSON");
        assert_eq!(
            (raise_by_tool(root, &data), logged_decisions(root)),
            (refused_by_tool(&not_an_object("DecisionMade")), vec![]),
            "{payload}"
        );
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
    start_run(root, "r1", SPEC);
    assert!(raise("q-1", "the first").2, "the first question lands");
    start_run(root, "r2", SPEC);
    let before = shown(root, "q-1");
    assert_eq!(
        raise("q-1", "the second"),
        refused(
            "refusing to emit DecisionMade \"q-1\": a question raised before this run holds that \
             id, and this one would replace it. Pick a new id."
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
/// calls `rigger_emit`, each raising a question under the id of one of them, and when the operator
/// answers a question under that id, then each is refused naming the holder's type, the log gains
/// nothing, and the holder reads by its id and lists among the peers' records as it did.
#[test]
fn a_question_or_answer_under_another_records_id_is_refused_and_the_record_reads_as_it_did() {
    for earlier in [true, false] {
        let dir = temp_store_project();
        let root = dir.path();
        start_run(root, "r1", SPEC);
        let asked = raising(QUESTION_ID, "wait?", &a_question());
        emit_decision(root, &asked);
        for (type_, holder, _) in held_id_rows() {
            emit(root, type_, &holder.to_string());
        }
        if earlier {
            start_run(root, "r2", SPEC);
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
            let text = answered.expect_err("each holder refuses the answer");
            let by_operator = answering(id, QUESTION_ID, "go on").to_string();
            assert_eq!(
                run_rigger_envs(root, &["emit", "DecisionMade", &by_operator], &[]),
                refused(&text),
                "an answer under {id}, held by an earlier run: {earlier}"
            );
            let text = answer.expect_err("each holder refuses the question");
            let question = raising(id, "wait?", &a_question());
            let argv = ["emit", "DecisionMade", &question.to_string()];
            for envs in [&[][..], &[("RIGGER_SPAWN", SPAWN)]] {
                assert_eq!(
                    run_rigger_envs(root, &argv, envs),
                    refused(&text),
                    "{id}, from {envs:?}, held by an earlier run: {earlier}"
                );
            }
            assert_eq!(
                raise_by_tool(root, &question),
                refused_by_tool(&text),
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
    start_run(root, "r1", SPEC);
    // (the quoted words, the run started before the raise, the environment it emits from)
    for (quote, run, envs) in [
        ("first words", None, &[("RIGGER_SPAWN", SPAWN)][..]),
        ("second words", None, &[("RIGGER_SPAWN", SPAWN)]),
        ("third words", None, &[]),
        ("fourth words", Some("r2"), &[]),
    ] {
        if let Some(run) = run {
            start_run(root, run, SPEC);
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
    start_run(root, "r1", SPEC);
    let spawn: &[(&str, &str)] = &[("RIGGER_SPAWN", SPAWN)];
    let raise = |payload: &Value, envs: &[(&str, &str)]| {
        run_rigger_envs(root, &["emit", "DecisionMade", &payload.to_string()], envs)
    };
    let answer = |payload: Value| emit_decision(root, &payload);
    assert!(raise(&quoting("q-1", "first words"), spawn).2);
    answer(not_knowing("a-1", "q-1"));
    assert!(
        raise(&quoting("q-1", "second words"), spawn).2,
        "still open"
    );
    answer(answering("a-2", "q-1", "go on"));

    let line = question_line(root, "q-1", "implementer on u1", "second words")
        + &unsure_text(root, "a-1", "no name given")
        + &answered_text(root, "a-2", "no name given", "go on");
    let reads = || (shown(root, "q-1"), read_run_events(root).len());
    let before = reads();
    assert_eq!(before.0, expected_show("q-1", &line, None));
    let reworded = quoting("q-1", "third words");
    let text = fill(QUESTION_REFUSED_ANSWERED, &[("id", "q-1")]);
    for envs in [spawn, &[]] {
        assert_eq!(raise(&reworded, envs), refused(&text), "from {envs:?}");
    }
    assert_eq!(
        raise_by_tool(root, &reworded),
        refused_by_tool(&text),
        "from the tool"
    );
    assert_eq!(reads(), before, "nothing landed");
    assert_eq!(owed_questions(root), [""; 0]);

    assert!(raise(&quoting("q-2", "third words"), spawn).2);
    let line = question_line(root, "q-2", "implementer on u1", "third words");
    assert_eq!(owed_questions(root), [line]);
}

/// Given the operator's question, restated while open and then answered, with no run started,
/// before the first run, in an earlier one or in the one after it was asked, when the operator
/// restates it, then that is refused, the log gains nothing and it reads as it did. A restatement
/// already on the log and folded into the graph, past the guard, changes no word of what it reads
/// as.
#[test]
fn an_answered_question_keeps_its_words_whichever_run_it_was_asked_and_answered_in() {
    // (the case, the run started before the question, before its answer and after it)
    for (case, asked_in, answered_in, restated_in) in [
        ("no run", None, None, None),
        ("answered before the first run", None, None, Some("r1")),
        ("answered in an earlier run", Some("r1"), None, Some("r2")),
        ("answered in the run after", Some("r1"), Some("r2"), None),
    ] {
        let dir = temp_store_project();
        let root = dir.path();
        let start = |run: Option<&str>| run.into_iter().for_each(|run| start_run(root, run, SPEC));
        start(asked_in);
        for quote in ["first words", "second words"] {
            emit_decision(root, &quoting("q-1", quote));
        }
        start(answered_in);
        emit_decision(root, &answering("a-1", "q-1", "go on"));
        start(restated_in);
        let line = question_line(root, "q-1", "no name given", "second words")
            + &answered_text(root, "a-1", "no name given", "go on");
        let reads = || (shown(root, "q-1"), read_run_events(root).len());
        let before = reads();
        assert_eq!(before.0, expected_show("q-1", &line, None), "{case}");

        let mut reworded = quoting("q-1", "third words");
        reworded["summary"] = json!("stop?");
        let reworded = reworded.to_string();
        let refusal = fill(QUESTION_REFUSED_ANSWERED, &[("id", "q-1")]);
        assert_eq!(
            run_rigger_envs(root, &["emit", "DecisionMade", &reworded], &[]),
            refused(&refusal),
            "{case}"
        );
        assert_eq!(reads(), before, "{case}: nothing landed");

        seed_run_events(root, &[("DecisionMade", &reworded)]);
        let landed = read_run_events(root).pop().expect("the restatement");
        folds(&open_graph(root), &[landed]);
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
                start_run(root, "r1", SPEC);
            }
            let question = raising(QUESTION_ID, "wait?", &a_question());
            emit_decision(root, &question);
            let argv = ["emit", "DecisionMade", &payload.to_string()];
            let observed = run_rigger_envs(root, &argv, &[]);
            let mut log = logged_decisions(root);
            assert_eq!(log.remove(0).1, question, "{case}");
            let expected = landed_or_refused(answer, &log, payload, None);
            assert_eq!((observed, log), expected, "run started: {started}: {case}");
        }
    }
}

/// AN AGENT'S ANSWER IS REFUSED: given a question on the log of a run, when an agent working in
/// that run answers it, under no name or a person's, with a choice or an "I don't know", or hands it to the owner, through
/// `rigger emit` with its spawn exported, named by `--spawn`, or hidden behind an empty `--spawn`,
/// or through its server's `rigger_emit`, then the refusal says who may answer, the log gains
/// nothing and `rigger owed` still lists the question as it did. The operator's own empty `--spawn`
/// stamps nothing, and that answer lands.
#[test]
fn an_answer_from_an_agent_of_a_run_is_refused_whatever_name_it_gives() {
    let dir = temp_store_project();
    let root = dir.path();
    start_run(root, "r1", SPEC);
    emit_decision(root, &asking_about(QUESTION_ID, SPEC));
    let before = logged_decisions(root);
    let text = fill(ANSWER_REFUSED_SPAWN, &[("id", ANSWER_ID)]);
    let says = answering(ANSWER_ID, QUESTION_ID, "go on");
    let exported: &[(&str, &str)] = &[("RIGGER_SPAWN", SPAWN)];
    for payload in [
        says.clone(),
        named(says.clone(), "byran"),
        named(not_knowing(ANSWER_ID, QUESTION_ID), "byran"),
        named(
            handing_over(ANSWER_ID, QUESTION_ID, "only he knows"),
            "byran",
        ),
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
                refused(&text),
                "{args:?} from {envs:?}"
            );
        }
        assert_eq!(
            raise_by_tool(root, &payload),
            refused_by_tool(&text),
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

/// What the line `rigger owed`, `rigger status` under "needs you" and `rigger watch --once` each list of
/// the one open question of `root`'s run, and what a show of its id prints of it, asserted to be one.
fn read_everywhere(root: &Path, id: &str, case: &str) -> String {
    let [owed] = &owed_questions(root)[..] else {
        panic!("{case}: one question is owed");
    };
    let watched = run_rigger_ok(root, &["watch", "--once"]);
    let printed = format!("open question: {id} - {owed} (respond: ");
    let found = watched.lines().filter(|line| line.starts_with(&printed));
    assert_eq!(found.count(), 1, "{case}: watch\n{watched}");
    let status = run_rigger_ok(root, &["status"]);
    let (_, needs) = status.split_once("needs you:\n").expect("a needs-you list");
    let listed = needs.lines().next().unwrap();
    assert!(
        listed.starts_with(&format!("  run: {owed}")),
        "{case}: status\n{listed}"
    );
    let show = graph_ok(root, &["graph", "--show", id]);
    assert!(
        show.contains(&format!("  question {owed}\n")),
        "{case}: a show of it\n{show}"
    );
    owed.clone()
}

/// WHOSE A QUESTION IS (spec 241): given a question about the run's spec, raised by an agent,
/// at a terminal before rigger marked one raised there, or at a terminal now, WHEN it is handed to
/// the owner, an "I don't know" is said to it, it is stated again and it is handed over again, THEN after
/// each `rigger owed`, `rigger status`, `rigger watch` and a show of its id all say whose it is: the
/// orchestrator's until the first handing over and from then on the owner's, since that one, with who
/// handed it over, when and why, both times; and one raised at a terminal now the owner's from when it was
/// raised, whatever is said to it since.
#[test]
fn a_question_reads_as_the_orchestrators_until_it_is_handed_over_and_then_as_the_owners() {
    const HOUR: Duration = Duration::from_secs(3600);
    let asks = || asking_about("q-1", SPEC);
    let by_an_agent = |root: &Path| {
        let asked = Event::new("DecisionMade", asks().to_string().into_bytes());
        append_whole_events(root, &[asked.with_meta("spawn", SPAWN)]);
    };
    // (who asked, how the question was raised, who its line says asked, whether it is the owner's from then)
    type Row<'a> = (&'a str, &'a dyn Fn(&Path), &'a str, bool);
    let rows: [Row; 3] = [
        ("an agent", &by_an_agent, "implementer on u1", false),
        (
            "a terminal, before the mark",
            &|root| seed_aged_decision(root, &asks(), 2 * HOUR),
            "no name given",
            false,
        ),
        (
            "a terminal",
            &|root| emit_decision(root, &asks()),
            "no name given",
            true,
        ),
    ];
    for (asker, raise, who, his) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        start_run(root, "r1", SPEC);
        raise(root);
        let asked = question_line(root, "q-1", who, "holds no work");
        let orchestrators = QUESTION_THE_ORCHESTRATORS;
        let raised = the_owners_since(&recorded_at(root, "q-1"));
        let at_first = if his { &*raised } else { orchestrators };
        let asked = asked.strip_suffix(at_first);
        let asked = asked.unwrap_or_else(|| panic!("by {asker}: it reads as `{at_first}`"));
        let reads = |whose: &str, said: &str, when: &str| {
            let read = read_everywhere(root, "q-1", &format!("by {asker}, {when}"));
            assert_eq!(read, format!("{asked}{whose}{said}"), "by {asker}, {when}");
        };
        reads(at_first, "", "raised");

        let first = named(handing_over("h-1", "q-1", "only he knows"), "lead");
        seed_aged_decision(root, &first, HOUR);
        let handed = the_owners_since(&recorded_at(root, "h-1"));
        let whose = if his { &raised } else { &handed };
        let mut said = handed_text(root, "h-1", "lead", "only he knows");
        reads(whose, &said, "handed over");
        emit_decision(root, &named(not_knowing("a-1", "q-1"), "sam"));
        emit_decision(root, &not_knowing("a-2", "q-1"));
        said += &unsure_text(root, "a-1", "sam");
        said += &unsure_text(root, "a-2", "no name given");
        reads(whose, &said, "not known to others");
        emit_decision(root, &asks());
        reads(whose, &said, "stated again at a terminal");
        emit_decision(root, &handing_over("h-2", "q-1", "it still is\nhis"));
        said += &handed_text(root, "h-2", "no name given", "it still is his");
        reads(whose, &said, "handed over again");
    }
}

/// A question stated again at a terminal stays whose it was: an agent's, or one from before the mark,
/// the orchestrator's, though that later record carries the mark.
#[test]
fn a_question_that_is_the_orchestrators_is_still_once_stated_again_at_a_terminal() {
    let asks = asking_about("q-1", SPEC);
    for spawn in [Some(SPAWN), None] {
        let dir = temp_store_project();
        let root = dir.path();
        let asked = Event::new("DecisionMade", asks.to_string().into_bytes());
        let asked = spawn.map_or(asked.clone(), |id| asked.with_meta("spawn", id));
        append_whole_events(root, &[asked]);
        emit_decision(root, &asks);
        let marks: Vec<bool> = (read_run_events(root).iter())
            .map(|e| e.meta.contains_key(META_TO_THE_OWNER))
            .collect();
        assert_eq!(marks, [false, true], "asked by {spawn:?}");
        let [owed] = &owed_questions(root)[..] else {
            panic!("one question is owed");
        };
        assert!(owed.ends_with(QUESTION_THE_ORCHESTRATORS), "{owed}");
    }
}

/// RIGGER ALONE MARKS A QUESTION AS THE OWNER'S: given an agent's own `rigger mcp`, when its `rigger_emit`
/// raises a question whose `meta` names the mark, then it is refused and lands nothing, and without it the
/// question lands unmarked; one raised at a terminal is marked, and no record but a question is.
#[test]
fn rigger_alone_marks_a_question_raised_at_a_terminal() {
    let dir = temp_store_project();
    let root = dir.path();
    let mut raised = json!({"type": "DecisionMade", "data": asking_about("q-1", SPEC)});
    raised["meta"] = json!({META_TO_THE_OWNER: "true"});
    let mut mcp = McpSession::start_with(root, &["mcp", "--spawn", SPAWN]);
    let refused = mcp.tool_call("rigger_emit", raised.clone());
    assert_eq!(
        refused["error"]["message"],
        format!(
            "rigger_emit: meta may not name {META_TO_THE_OWNER:?}: rigger stamps whose each record \
             is"
        )
    );
    assert_eq!(read_run_events(root).len(), 0, "the refused one landed");
    raised.as_object_mut().unwrap().remove("meta");
    let landed = mcp.tool_call("rigger_emit", raised);
    assert_eq!(landed["error"], Value::Null);
    mcp.finish_cleanly();
    emit_decision(root, &asking_about("q-2", SPEC));
    emit(root, "DecisionMade", r#"{"id":"d-1","summary":"chose"}"#);
    emit_decision(root, &handing_over("h-1", "q-1", "only he knows"));
    let marks: Vec<bool> = (read_run_events(root).iter())
        .map(|e| e.meta.contains_key(META_TO_THE_OWNER))
        .collect();
    assert_eq!(marks, [false, true, false, false]);
}

/// A SETTLED QUESTION IS HANDED TO NOBODY: given a question an answer stands for, an "I don't know" said
/// since included, when it is handed to the owner, then the refusal names that answer, nothing lands and
/// the question reads as it did, saying of nobody that it is his. One with an "I don't know" alone is
/// handed over.
#[test]
fn a_question_an_answer_stands_for_is_handed_to_nobody() {
    let hand = handing_over("h-1", "q-1", "only he knows");
    let argv = ["emit", "DecisionMade", &hand.to_string()];
    let says = |id: &str| answering(id, "q-1", "go on");
    // (what was said to the question, the answer that stands)
    let rows = [
        (vec![says("a-1")], Some("a-1")),
        (vec![says("a-1"), says("a-2")], Some("a-2")),
        (vec![says("a-1"), not_knowing("a-2", "q-1")], Some("a-1")),
        (vec![not_knowing("a-1", "q-1")], None),
    ];
    for (said, stands) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        emit_decision(root, &asking_about("q-1", SPEC));
        for answer in &said {
            emit_decision(root, answer);
        }
        let (log, line) = (logged_decisions(root), question_lines(root, &["q-1"]));
        let observed = run_rigger_envs(root, &argv, &[]);
        let Some(stands) = stands else {
            let landed = logged_decisions(root).pop().expect("it landed");
            let printed = emit_folded_line("DecisionMade", landed.0);
            assert_eq!(observed, (printed, String::new(), true));
            assert_eq!(landed.1, hand);
            continue;
        };
        let slots = [("id", "h-1"), ("question", "q-1"), ("answer", stands)];
        assert_eq!(observed, refused(&fill(ANSWER_REFUSED_STANDS, &slots)));
        assert_eq!(logged_decisions(root), log, "nothing landed");
        let show = graph_ok(root, &["graph", "--show", "q-1"]);
        assert!(
            show.contains(&format!("  question {}\n", line[0])),
            "{show}"
        );
    }
}

/// What the line of the question `id` says after the question itself, once an answer stands for it, as a show of
/// its id prints it.
fn said_of(root: &Path, id: &str) -> String {
    let asked = question_line(root, id, "no name given", "holds no work");
    let show = graph_ok(root, &["graph", "--show", id]);
    let printed = show.lines().find_map(|line| {
        let said = line.strip_prefix("  question ")?.strip_prefix(&*asked)?;
        Some(said.to_string())
    });
    printed.unwrap_or_else(|| panic!("the settled question {asked}\n{show}"))
}

/// The owner answers the question `q-1` with the words `says`: by a line he typed `typed` hours ago, which a seat
/// passes on, or by `rigger emit` under his name for none. Answers the answer's id and what the question's line
/// says of it.
fn the_owner_answers(
    root: &Path,
    host: &HostsRecord,
    typed: Option<u64>,
    says: &str,
) -> (String, String) {
    let Some(hours) = typed else {
        let id = format!("a-{says}");
        emit_decision(root, &named(answering(&id, "q-1", says), "The owner"));
        let text = answered_text(root, &id, "the owner", says);
        return (id, text);
    };
    let at = hours_ago(hours);
    let line = common::cli::typed(&format!("l-{says}"), &at, says);
    let said = answers_by_his_line(root, host, line, "q-1");
    let id = said["id"].as_str().unwrap().to_string();
    let text = typed_answer(ANSWER_LINE, root, &id, &at, says);
    (id, text)
}

/// THE OWNER'S ANSWER STANDS OVER ANY OTHER'S (spec 241): given a question the orchestrator answered, WHEN the
/// owner answers it, by a line of his passed on or by `rigger emit` under his name, THEN the orchestrator's
/// reads as replaced and his stands; another's answer since, an "I don't know" and a handing over included,
/// under a name or none, is refused, naming his, and records nothing; one that reached the record all the same
/// is shown and his stands; and his own next answer is taken and stands.
#[test]
fn the_owners_answer_replaces_the_orchestrators_and_anothers_since_is_refused() {
    for typed in [None, Some(2)] {
        let dir = temp_store_project();
        let (root, host) = (dir.path(), HostsRecord::new());
        start_run(root, "r1", SPEC);
        let asks = raising("q-1", "wait?", &a_question());
        seed_aged_decision(root, &asks, Duration::from_secs(4 * 3600));
        emit_decision(root, &named(answering("a-1", "q-1", "wait"), "lead"));
        let first = answered_text(root, "a-1", "lead", "wait");
        assert_eq!(said_of(root, "q-1"), first, "{typed:?}: the orchestrator's");

        let (id, his) = the_owner_answers(root, &host, typed, "go on");
        let settled = format!("{first}{ANSWER_REPLACED}{his}");
        assert_eq!(said_of(root, "q-1"), settled, "{typed:?}: his");

        let log = logged_decisions(root);
        let slots = [("id", "a-2"), ("question", "q-1"), ("answer", &*id)];
        let stop = || answering("a-2", "q-1", "stop");
        for (payload, text) in [
            (named(stop(), "lead"), ANSWER_REFUSED_HIS),
            (stop(), ANSWER_REFUSED_HIS),
            (not_knowing("a-2", "q-1"), ANSWER_REFUSED_HIS),
            (
                handing_over("a-2", "q-1", "only he knows"),
                ANSWER_REFUSED_STANDS,
            ),
        ] {
            let argv = ["emit", "DecisionMade", &payload.to_string()];
            let observed = run_rigger_envs(root, &argv, &[]);
            assert_eq!(observed, refused(&fill(text, &slots)), "{payload}");
        }
        assert_eq!(logged_decisions(root), log, "{typed:?}: nothing landed");

        let landed = Event::new("DecisionMade", stop().to_string().into_bytes());
        append_whole_events(root, &[landed]);
        let late = answered_text(root, "a-2", "no name given", "stop") + ANSWER_REPLACED;
        let beside = format!("{settled}{late}");
        assert_eq!(said_of(root, "q-1"), beside, "{typed:?}: past the guard");
        assert_eq!(owed_questions(root), [""; 0], "{typed:?}");

        let (_, next) = the_owner_answers(root, &host, None, "neither");
        let anew = format!("{first}{ANSWER_REPLACED}{his}{ANSWER_REPLACED}{late}{next}");
        assert_eq!(said_of(root, "q-1"), anew, "{typed:?}: his next");
    }
}

/// ANOTHER'S ANSWER IS REFUSED WHICHEVER RUN THE OWNER'S WAS GIVEN IN (spec 241): given a question the owner
/// answered, by a line of his passed on or under his name, with no run started or in an earlier one than the
/// newest, whose records `rigger reset --runs` has since dropped from the graph, WHEN the orchestrator answers
/// it, THEN the refusal names his and nothing lands; and an "I don't know" of his own since is taken and leaves
/// his answer standing.
#[test]
fn anothers_answer_is_refused_whichever_run_the_owner_answered_in() {
    for (typed, answered_in) in [(None, None), (None, Some("r1")), (Some(2), Some("r1"))] {
        let case = format!("{typed:?} in {answered_in:?}");
        let dir = temp_store_project();
        let (root, host) = (dir.path(), HostsRecord::new());
        let asks = raising("q-1", "wait?", &a_question());
        seed_aged_decision(root, &asks, Duration::from_secs(4 * 3600));
        if let Some(run) = answered_in {
            start_run(root, run, SPEC);
        }
        let (id, his) = the_owner_answers(root, &host, typed, "go on");
        start_run(root, "r2", SPEC);
        run_rigger_ok(root, &["reset", "--runs"]);

        let log = logged_decisions(root);
        let anothers = named(answering("a-2", "q-1", "stop"), "lead");
        let slots = [("id", "a-2"), ("question", "q-1"), ("answer", &*id)];
        let text = fill(ANSWER_REFUSED_HIS, &slots);
        let argv = ["emit", "DecisionMade", &anothers.to_string()];
        assert_eq!(run_rigger_envs(root, &argv, &[]), refused(&text), "{case}");
        assert_eq!(logged_decisions(root), log, "{case}: nothing landed");

        emit_decision(root, &named(not_knowing("a-3", "q-1"), "Owner"));
        let said = his + &unsure_text(root, "a-3", "the owner");
        assert_eq!(said_of(root, "q-1"), said, "{case}: his answer stands");
    }
}

/// WHICH OF THE OWNER'S ANSWERS STANDS (spec 241): given a question and two answers of his, WHEN they are
/// recorded in either order, THEN the one he typed last stands and the other reads as replaced, one given by
/// `rigger emit` typed when it was recorded.
#[test]
fn of_two_answers_of_the_owners_the_one_he_typed_last_stands_in_whichever_order_they_are_recorded()
{
    // (when each was typed, in hours before now or by `rigger emit`, in the order recorded, whether the first
    // stands)
    let rows = [
        ([Some(3), Some(2)], false),
        ([Some(2), Some(3)], true),
        ([Some(2), None], false),
        ([None, Some(2)], true),
        ([None, None], false),
    ];
    for (typed, first_stands) in rows {
        let dir = temp_store_project();
        let (root, host) = (dir.path(), HostsRecord::new());
        start_run(root, "r1", SPEC);
        let asks = raising("q-1", "wait?", &a_question());
        seed_aged_decision(root, &asks, Duration::from_secs(4 * 3600));
        let (_, first) = the_owner_answers(root, &host, typed[0], "wait");
        let (_, second) = the_owner_answers(root, &host, typed[1], "go on");
        let said = match first_stands {
            true => format!("{first}{second}{ANSWER_REPLACED}"),
            false => format!("{first}{ANSWER_REPLACED}{second}"),
        };
        assert_eq!(said_of(root, "q-1"), said, "{typed:?}");
    }
}

/// AN OLDER "I DON'T KNOW" OF THE OWNER'S CHANGES NOTHING (spec 241): given a question handed to him twice,
/// WHEN one he typed between the two is passed on after the second, THEN the question is his still, since the
/// first, in each place that lists it; and one he typed since the second gives it back.
#[test]
fn an_i_dont_know_typed_before_a_second_handing_over_leaves_the_question_the_owners() {
    const HOUR: Duration = Duration::from_secs(3600);
    for (typed_ago, is_his) in [(2, true), (0, false)] {
        let dir = temp_store_project();
        let (root, host) = (dir.path(), HostsRecord::new());
        start_run(root, "r1", SPEC);
        seed_aged_decision(root, &asking_about("q-1", SPEC), 4 * HOUR);
        for (id, age) in [("h-1", 3 * HOUR), ("h-2", HOUR)] {
            seed_aged_decision(root, &handing_over(id, "q-1", "only he knows"), age);
        }
        let asked = question_line(root, "q-1", "no name given", "holds no work");
        let his = the_owners_since(&recorded_at(root, "h-1"));
        let asked = asked.strip_suffix(&his).expect("it is his").to_string();
        let handed = ["h-1", "h-2"]
            .map(|id| handed_text(root, id, "no name given", "only he knows"))
            .concat();

        let at = hours_ago(typed_ago);
        let line = common::cli::typed("l-1", &at, "I don't know");
        let said = answers_by_his_line(root, &host, line, "q-1");
        let id = said["id"].as_str().unwrap();
        let unsure = typed_answer(ANSWER_UNKNOWN_LINE, root, id, &at, "");
        let whose = if is_his {
            &*his
        } else {
            QUESTION_THE_ORCHESTRATORS
        };
        assert_eq!(
            read_everywhere(root, "q-1", &format!("typed {typed_ago} hours ago")),
            format!("{asked}{whose}{handed}{unsure}")
        );
    }
}

/// A PIECE THAT WENT ON WITH THE OWNER'S EARLIER ANSWER DOES NOT WAIT AGAIN (spec 241): given a piece a question
/// held, which went on with a line of his, WHEN he answers the question anew, THEN the claim holds the piece no
/// longer and `rigger status` reads it as answered by him, and as handed back for nothing.
#[test]
fn a_piece_that_went_on_with_the_owners_earlier_answer_does_not_wait_again() {
    let dir = temp_store_project();
    let (root, host) = (dir.path(), HostsRecord::new());
    start_run(root, "r1", SPEC);
    seed_run_events(
        root,
        &[
            ("DagRecorded", r#"{"units":["u1"]}"#),
            ("UnitStarted", r#"{"id":"u1","agent":"worker"}"#),
        ],
    );
    let asks = raising("q-1", "wait?", &a_question());
    seed_aged_decision(root, &asks, Duration::from_secs(4 * 3600));
    emit_decision(root, &claiming("c-1", "q-1", on_piece(a_harm(), "u1")));
    let (_, first) = the_owner_answers(root, &host, Some(2), "wait");
    seed_run_events(
        root,
        &[
            ("UnitEscalated", r#"{"id":"u1"}"#),
            (
                "UnitStatus",
                r#"{"id":"u1","status":"answered","attempt":1}"#,
            ),
        ],
    );
    let claim = claimed_text(
        root,
        "c-1",
        "for u1 by no name given",
        &format!("it holds no piece, since u1 went on with the answer{HARM}"),
    );
    let reads = |said: &str, when: &str| {
        assert_eq!(said_of(root, "q-1"), format!("{said}{claim}"), "{when}");
        let status = run_rigger_ok(root, &["status"]);
        assert!(
            status.contains("answered by the owner (q-1)"),
            "{when}: {status}"
        );
        assert!(!status.contains("handed back"), "{when}: {status}");
    };
    reads(&first, "gone on");
    let (_, next) = the_owner_answers(root, &host, None, "go on");
    reads(&format!("{first}{ANSWER_REPLACED}{next}"), "answered anew");
}

/// AGENTS STARTED AFTERWARDS ARE GIVEN THE OWNER'S ANSWER (spec 241): given a question about a spec that the
/// orchestrator answered, then the owner, and then another past the guard, WHEN `rigger run` starts an agent on
/// that spec, THEN its task tells of the question with his answer as the one that stands.
#[cfg(unix)]
#[test]
fn an_agent_started_after_the_owner_answered_is_given_his_answer() {
    use common::cli::{
        handed_over, init_event_log, run_on_arms, write_spec_project, DEFERRED_GATE_WORKFLOW,
    };
    use common::fixtures::{
        commit_definitions, served_task, shown_as_asked, temp_git_project_with_commit, told_line,
        RECORD_EACH_LAUNCH,
    };
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    let fixture = DEFERRED_GATE_WORKFLOW;
    let agents = [("worker", fixture.worker)];
    let workflow = format!("{}    coverage: It works\n", fixture.body);
    let spec = "# X\n\n## Done when\n\n- [ ] It works\n";
    write_spec_project(root, &agents, &workflow, SPEC, spec);
    commit_definitions(root);
    init_event_log(root);
    emit_decision(root, &raising("q-1", "wait?", &a_question()));
    emit_decision(root, &answering("a-1", "q-1", "wait"));
    let (_, his) = the_owner_answers(root, &HostsRecord::new(), None, "go on");
    let stop = answering("a-2", "q-1", "stop").to_string();
    append_whole_events(root, &[Event::new("DecisionMade", stop.into_bytes())]);

    let line = question_line(root, "q-1", "no name given", "holds no work")
        + &answered_text(root, "a-1", "no name given", "wait")
        + ANSWER_REPLACED
        + &his
        + &answered_text(root, "a-2", "no name given", "stop")
        + ANSWER_REPLACED;
    let done = handed_over("done");
    let arms = format!(
        "  *\"Do the unit.\"*)\n{RECORD_EACH_LAUNCH}    echo \"pub fn work() {{}}\" > work.rs\n    \
         echo '{done}'\n    ;;\n"
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run", SPEC], scratch.path(), &arms);
    assert!(ok, "stderr: {err}\nstdout: {out}");
    let task = served_task(&fake.path().join("bin/launches"), "solo/implementer#0");
    assert_eq!(
        shown_as_asked(&task),
        [[told_line(&line, Some("go on"))]],
        "{task}"
    );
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
    let answer = |payload: Value| emit_decision(root, &payload);
    start_run(root, "r1", SPEC);
    let raised = raising("q-1", "wait?", &a_question()).to_string();
    let spawn = [("RIGGER_SPAWN", SPAWN)];
    run_rigger_envs_ok(root, &["emit", "DecisionMade", &raised], &spawn);
    let mut line = question_line(root, "q-1", "implementer on u1", "holds no work");

    assert_eq!(shown(root, "q-1"), expected_show("q-1", &line, None));
    answer(named(not_knowing("a-1", "q-1"), "sam"));
    line += &unsure_text(root, "a-1", "sam");
    assert_eq!(shown(root, "q-1"), expected_show("q-1", &line, None));
    answer(answering("a-2", "q-1", "wait"));
    line = question_line(root, "q-1", "implementer on u1", "holds no work");
    line += &unsure_text(root, "a-1", "sam");
    line += &answered_text(root, "a-2", "no name given", "wait");
    assert_eq!(shown(root, "q-1"), expected_show("q-1", &line, None));

    start_run(root, "r2", SPEC);
    answer(named(
        answering("a-3", "q-1", "neither: split the piece"),
        "byran",
    ));
    answer(named(not_knowing("a-4", "q-1"), "sam"));
    line += " (replaced)";
    line += &answered_text(root, "a-3", "byran", "neither: split the piece");
    line += &unsure_text(root, "a-4", "sam");
    let of_answer = |id: &str, note: Option<&str>| expected_site(id, None, &line, note);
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
/// reads the dashboard's `/api/state`, then each names the questions still open, each with who said "I don't
/// know" to it and when, counts them, or says none; an "I don't know" said after an answer, and a
/// later run of the same spec, open nothing again. The second question quotes words holding each
/// kind of line break, and each prints it on one line.
#[test]
fn an_answered_question_leaves_every_list_and_an_i_dont_know_shows_in_each() {
    let dir = temp_store_project();
    let root = dir.path();
    let answer = |payload: Value| emit_decision(root, &payload);
    let ready_run = |run: &str| {
        start_run(root, run, SPEC);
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
        let lines: Vec<String> = (open.iter())
            .map(|(id, unknowns)| {
                let said = unknowns.iter().map(|a| unsure_text(root, a, "sam"));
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
        let dash = state_of_questions(&served_state(root));
        assert_eq!(dash, named, "{case}: the dash's state");
    }
}

/// Given an open question and one answered, each restated since it was first asked, and the answer
/// summarized as both questions first were, then a show of the answer prints that summary, its own.
/// When the operator records a decision, a lesson or a finding under the first one's id and under
/// the answer's, summarized so too, then each lands, a show of the id prints that record's summary
/// and the question whole as it read, and `rigger owed` still lists the first question alone. Once
/// `rigger reset --runs` has run in a later run, each show prints the same.
#[test]
fn a_later_record_under_a_questions_or_an_answers_id_leaves_the_question_as_it_was() {
    for (type_, holder, _) in held_id_rows() {
        let dir = temp_store_project();
        let root = dir.path();
        let first = holder["summary"].as_str().unwrap();
        for id in ["q-open", "q-settled"] {
            emit_decision(root, &raising(id, first, &a_question()));
            emit_decision(root, &quoting(id, "holds no work"));
        }
        let mut answer = answering("a-1", "q-settled", "go on");
        answer["summary"] = json!(first);
        emit_decision(root, &answer);
        let lines = question_lines(root, &["q-open", "q-settled"]);
        let answered = expected_site("a-1", Some(first), &lines[1], None);
        assert_eq!(shown(root, "a-1"), answered, "the answer itself");
        let later = [("q-open", &lines[0]), ("a-1", &lines[1])];
        let reads_as_recorded = |id: &str, line: &str, when: &str| {
            let (_, site, _) = shown(root, id);
            assert_eq!(
                (&site["summary"], &site["question"]),
                (&holder["summary"], &json!(line)),
                "a {type_} under {id}, {when}"
            );
        };
        for (id, line) in later {
            let mut record = holder.clone();
            record["id"] = json!(id);
            emit(root, type_, &record.to_string());
            reads_as_recorded(id, line, "as it lands");
        }
        assert_eq!(owed_questions(root), lines[..1], "{type_}");
        start_run(root, "r1", SPEC);
        run_rigger_ok(root, &["reset", "--runs"]);
        for (id, line) in later {
            reads_as_recorded(id, line, "after the reset");
        }
    }
}

/// What a line says of [`a_harm`], after what the claim holds.
const HARM: &str = " (harm that cannot be undone: every stored row is dropped)";

/// THE CLAIMANT IS TOLD AT ONCE: given a run owing the pieces `u1` and `u2` and an open question,
/// when the operator or a run's spawn claims on it through `rigger emit`, or a spawn's agent through
/// its server's `rigger_emit`, then the claim lands and the reply says what it holds, that it holds
/// none and why, or what decides it: a builder's holds the piece it works on, whatever piece it
/// names; the operator's the piece it names; one with no ground, of unclear words from none of the
/// piece's builders, or for no piece of the run holds none; and a reviewer's whose review ends in a
/// final verdict is not yet decided. The question then shows each claim with those words, and for a
/// piece it holds what any answer does.
#[test]
fn whoever_claims_is_told_at_once_what_the_claim_holds() {
    let lens = "u1/lens:sdet#0";
    let no_ground = "it holds no piece, since it does not show its ground: harm that cannot be \
                     undone is named in `harm`";
    // (the case, the claim, the spawn that makes it, who a line says made it, what it says)
    type Row<'a> = (&'a str, Value, Option<&'a str>, &'a str, &'a str, &'a str);
    let rows: [Row; 8] = [
        (
            "a builder's",
            a_harm(),
            Some(SPAWN),
            "for u1 by implementer",
            "it holds u1",
            HARM,
        ),
        (
            "a builder's that names another piece",
            on_piece(a_harm(), "u2"),
            Some(SPAWN),
            "for u1 by implementer",
            "it holds u1",
            HARM,
        ),
        (
            "the operator's",
            on_piece(a_harm(), "u2"),
            None,
            "for u2 by no name given",
            "it holds u2",
            HARM,
        ),
        (
            "the operator's that names no piece",
            a_harm(),
            None,
            "by no name given",
            "it holds no piece, since it names no piece of this run in `piece`",
            HARM,
        ),
        (
            "one that shows no ground",
            json!({"ground": "harm"}),
            Some(SPAWN),
            "for u1 by implementer",
            no_ground,
            "",
        ),
        (
            "a reviewer's of unclear words",
            an_unclear(),
            Some(lens),
            "for u1 by lens:sdet",
            "it holds no piece, since only the agents that write a piece's code and tests claim \
             unclear words on it",
            " (unclear words: \"at once\", read as (1) before it lands; (2) in one second)",
        ),
        (
            "a merge-conflict resolver's of unclear words",
            an_unclear(),
            Some("u1/implementer#0~retry1"),
            "for u1 by implementer",
            "it holds no piece, since only the agents that write a piece's code and tests claim \
             unclear words on it",
            " (unclear words: \"at once\", read as (1) before it lands; (2) in one second)",
        ),
        (
            "a reviewer's whose review ends in a verdict",
            a_harm(),
            Some(lens),
            "for u1 by lens:sdet",
            "whether it holds u1 is not yet decided; the final verdict of the review decides it",
            HARM,
        ),
    ];
    let reviewer = json!({"id": lens, "unit": "u1", "stage": "u1", "prompt": "p",
                          "verdict_follows": true});
    for (case, claim, spawn, who, holds, ground) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        start_run(root, "r1", SPEC);
        seed_run_events(
            root,
            &[
                ("DagRecorded", r#"{"units":["u1","u2"]}"#),
                ("SpawnRequested", &reviewer.to_string()),
            ],
        );
        emit_decision(root, &raising(QUESTION_ID, "wait?", &a_question()));
        let claimed = claiming(CLAIM_ID, QUESTION_ID, claim.clone());
        let envs: Vec<(&str, &str)> = spawn.map(|id| ("RIGGER_SPAWN", id)).into_iter().collect();
        let argv = ["emit", "DecisionMade", &claimed.to_string()];
        let observed = run_rigger_envs(root, &argv, &envs);
        let landed = logged_decisions(root).pop().expect("the claim landed");
        assert_eq!(
            (&landed.1, landed.2.as_deref()),
            (&claimed, spawn),
            "{case}"
        );
        let told = format!("the claim on {QUESTION_ID}: {holds}");
        let printed = emit_folded_line("DecisionMade", landed.0) + &told + "\n";
        assert_eq!(observed, (printed, String::new(), true), "{case}");
        let held = holds.strip_prefix("it holds ");
        let held = held.filter(|held| !held.starts_with("no piece"));
        let line = question_line(root, QUESTION_ID, "no name given", "holds no work")
            + &claimed_text(root, CLAIM_ID, who, &format!("{holds}{ground}"))
            + &held.map_or_else(String::new, what_an_answer_does);
        let show = expected_show(QUESTION_ID, &line, None);
        assert_eq!(shown(root, QUESTION_ID), show, "{case}");
        assert_eq!(owed_questions(root), [line], "{case}");

        if spawn == Some(SPAWN) {
            let (reply, error) = raise_by_tool(root, &claiming("c-tool", QUESTION_ID, claim));
            assert_eq!(error, Value::Null, "{case}, by the tool");
            assert_eq!(reply["claim"], json!(told), "{case}, by the tool");
        }
    }
}

/// Given a question raised with a claim beside it, for each way of showing a ground and of leaving
/// one out, when a run's spawn runs `rigger emit`, then the question lands whatever the claim shows,
/// and its agent is told that it holds the piece, or that it holds none and what the claim lacks.
#[test]
fn a_question_raised_with_a_claim_lands_whether_or_not_the_claim_shows_its_ground() {
    let dir = temp_store_project();
    let root = dir.path();
    start_run(root, "r1", SPEC);
    for (n, (case, claim, shows)) in ground_rows().into_iter().enumerate() {
        let id = format!("q-{n}");
        let mut raised = raising(&id, "wait?", &a_question());
        raised["claim"] = claim;
        let argv = ["emit", "DecisionMade", &raised.to_string()];
        let (printed, _, landed) = run_rigger_envs(root, &argv, &[("RIGGER_SPAWN", SPAWN)]);
        assert!(landed, "{case}");
        let holds = match shows {
            Ok(_) => "it holds u1".to_string(),
            Err(lacks) => {
                format!("it holds no piece, since it does not show its ground: {lacks}")
            }
        };
        assert_eq!(
            printed.lines().nth(1),
            Some(&format!("the claim on {id}: {holds}")[..]),
            "{case}"
        );
    }
}

/// A HOLD LASTS FOR THE RUN IT WAS CLAIMED IN: given a question about a run's spec and a claim that
/// holds a piece, when the claim is read by its own id or the question by its, or in `rigger owed`,
/// `rigger watch --once`, `rigger status` of a run ready to merge and the dash's state, then each
/// says what it holds, and that any answer sends the piece back to be worked on and what dropping it
/// takes. Once the piece lands each says so, once a new run starts each says it holds
/// none there, and made again in that run it holds again.
#[test]
fn every_place_a_question_shows_says_what_a_claim_on_it_holds_in_that_run() {
    let dir = temp_store_project();
    let root = dir.path();
    let claim = |id: &str| emit_decision(root, &claiming(id, "q-1", on_piece(a_harm(), "u1")));
    let owing = [("DagRecorded", r#"{"units":["u1"]}"#)];
    start_run(root, "r1", SPEC);
    seed_run_events(root, &owing);
    emit_decision(root, &raising("q-1", "wait?", &a_question()));
    claim("c-1");
    let reads = |claims: &[(&str, &str)], case: &str| {
        let said: String = (claims.iter())
            .map(|(id, holds)| {
                claimed_text(
                    root,
                    id,
                    "for u1 by no name given",
                    &format!("{holds}{HARM}"),
                )
            })
            .collect();
        let holds = claims.iter().any(|(_, holds)| *holds == "it holds u1");
        let does = match holds {
            true => what_an_answer_does("u1"),
            false => String::new(),
        };
        let line = question_line(root, "q-1", "no name given", "holds no work") + &said + &does;
        for (id, summary) in [("q-1", Some("wait?")), ("c-1", None)] {
            let site = expected_site(id, summary, &line, None);
            assert_eq!(shown(root, id), site, "{case}: a show of {id}");
        }
        assert_eq!(owed_questions(root), [&line[..]], "{case}: owed");
        let watched = run_rigger_ok(root, &["watch", "--once"]);
        let printed = format!("open question: q-1 - {line} (respond: ");
        let found = watched.lines().filter(|line| line.starts_with(&printed));
        assert_eq!(found.count(), 1, "{case}: watch");
        line
    };
    reads(&[("c-1", "it holds u1")], "claimed");
    seed_run_events(
        root,
        &[
            ("UnitStarted", r#"{"id":"u1","agent":"worker"}"#),
            ("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
        ],
    );
    let line = reads(
        &[("c-1", "it holds no piece, since u1 has landed")],
        "landed",
    );
    let named = Some(Some(vec![line]));
    let status = printed_of_questions(&run_rigger_ok(root, &["status"]));
    assert_eq!(status, named, "status");
    let dash = state_of_questions(&served_state(root));
    assert_eq!(dash, named, "the dash's state");

    start_run(root, "r2", SPEC);
    seed_run_events(root, &owing);
    let anothers = "it holds no piece, since it was made in another run, and a claim holds only \
                   in the run it is made in";
    reads(&[("c-1", anothers)], "a new run");
    claim("c-2");
    let line = reads(
        &[("c-1", anothers), ("c-2", "it holds u1")],
        "claimed again",
    );
    run_rigger_ok(root, &["reset", "--runs"]);
    let logged = expected_site("c-1", None, &line, Some(rigger::sidecar::LOGGED_SITE_NOTE));
    assert_eq!(
        shown(root, "c-1"),
        logged,
        "the earlier claim, from the log"
    );
}

/// WHOEVER ANSWERS IS TOLD AT ONCE (spec 202): given a run no driver is at work on and an open
/// question, when `sam` answers it through `rigger emit`, then the reply names each piece the
/// question holds and all it still waits for, a question left, an agent at work, the step it is
/// at or a piece to land, or that it goes on once the run does; of a claim not yet decided it gives the
/// very words the question then shows for that claim; where the answer leaves a piece no open question,
/// it says why nothing is started, no driver having worked on the run since the claim, and what sets
/// the piece going; and it names no piece when the question holds none.
#[test]
fn whoever_answers_is_told_at_once_what_each_piece_still_waits_for() {
    let lens = "u1/lens:sdet#0";
    let requested = |id: &str| {
        let request = json!({"id": id, "unit": "u1", "stage": "u1", "prompt": "p",
                             "verdict_follows": id == lens});
        ("SpawnRequested", request.to_string())
    };
    let of = |type_: &'static str, id: &str| (type_, json!({"id": id}).to_string());
    let marked = |status: &str| {
        let mark = json!({"id": "u1", "status": status, "attempt": 0});
        ("UnitStatus", mark.to_string())
    };
    let by_operator = |piece: &str| (None, on_piece(a_harm(), piece));
    let undecided = "whether it holds u1 is not yet decided;";
    let by_verdict = &*format!("{undecided} the final verdict of the review decides it");
    let by_landing =
        &*format!("{undecided} u1 is landing, and the claim holds it only if it does not land");
    // (the case, the run's records before the claims, each claim's spawn and ground, whether another
    // question holds `u1` too, the run's records after them, what the question shows of each claim,
    // what the answerer is told)
    type Records = Vec<(&'static str, String)>;
    type Row<'a> = (
        &'a str,
        Records,
        Vec<(Option<&'a str>, Value)>,
        bool,
        Records,
        Vec<(&'a str, &'a str)>,
        Option<String>,
    );
    let u1_held = ("for u1 by no name given", "it holds u1");
    let mut rows: Vec<Row> = vec![
        (
            "nothing claims it",
            vec![],
            vec![],
            true,
            vec![],
            vec![],
            None,
        ),
        (
            "its piece is handed back",
            vec![],
            vec![by_operator("u1")],
            false,
            vec![of("UnitEscalated", "u1")],
            vec![u1_held],
            Some("u1 goes on once the run does".into()),
        ),
        (
            "its piece was resumed by hand after it was handed back, and nothing has started on it since",
            vec![
                of("UnitStarted", "u1"),
                of("UnitEscalated", "u1"),
                (
                    "UnitResumed",
                    json!({"unit": "u1", "attempts_granted": 1, "by": "operator"}).to_string(),
                ),
            ],
            vec![by_operator("u1")],
            false,
            vec![],
            vec![u1_held],
            Some("u1 goes on once the run does".into()),
        ),
        (
            "another question holds its piece",
            vec![],
            vec![by_operator("u1")],
            true,
            vec![of("UnitEscalated", "u1")],
            vec![u1_held],
            Some("u1 still waits for an answer to q-2".into()),
        ),
        (
            "an agent is at work on its piece, and another question holds it",
            vec![of("UnitStarted", "u1"), requested(SPAWN)],
            vec![(Some(SPAWN), a_harm())],
            true,
            vec![],
            vec![("for u1 by implementer", "it holds u1")],
            Some(format!(
                "u1 still waits for an answer to q-2, for {SPAWN} to finish"
            )),
        ),
        (
            "its piece has not started and needs another",
            vec![],
            vec![by_operator("u2")],
            false,
            vec![],
            vec![("for u2 by no name given", "it holds u2")],
            Some("u2 still waits for u1 to land".into()),
        ),
        (
            "its piece has not started, and the run's record says nothing of what any needs",
            vec![("DagRecorded", r#"{"units":["u1","u2"]}"#.to_string())],
            vec![by_operator("u2")],
            false,
            vec![],
            vec![("for u2 by no name given", "it holds u2")],
            Some("u2 goes on once the run does".into()),
        ),
        (
            "it holds two pieces, one of them handed back",
            vec![],
            vec![by_operator("u1"), by_operator("u2")],
            false,
            vec![of("UnitEscalated", "u1")],
            vec![u1_held, ("for u2 by no name given", "it holds u2")],
            Some("u1 goes on once the run does; u2 still waits for u1 to land".into()),
        ),
        (
            "a review's final verdict decides its claim",
            vec![of("UnitStarted", "u1"), requested(lens)],
            vec![(Some(lens), a_harm())],
            false,
            vec![],
            vec![("for u1 by lens:sdet", by_verdict)],
            Some(format!("claim c-0: {by_verdict}")),
        ),
        (
            "its claim was made as the piece lands",
            vec![of("UnitStarted", "u1"), marked("landing-start")],
            vec![by_operator("u1")],
            false,
            vec![],
            vec![("for u1 by no name given", by_landing)],
            Some(format!("claim c-0: {by_landing}")),
        ),
    ];
    let stopped = json!({"id": "plan-critique", "reason": "criterion 2 says two things"});
    let stopped = vec![("UnitEscalated", stopped.to_string())];
    rows.push((
        "the run had stopped on a defect in its spec",
        vec![],
        vec![by_operator("u1")],
        false,
        stopped.clone(),
        vec![u1_held],
        Some("u1 goes on once the run does".into()),
    ));
    // With no agent at work, the step the piece is at.
    for (case, at, step) in [
        ("it has just started", None, "the step it is at"),
        ("its checks run", Some("green"), "its checks"),
        ("its review is under way", Some("verified"), "its review"),
        (
            "its approve's checks run",
            Some("reviewed"),
            "its last checks",
        ),
    ] {
        rows.push((
            case,
            vec![of("UnitStarted", "u1")],
            vec![by_operator("u1")],
            false,
            at.map(marked).into_iter().collect(),
            vec![u1_held],
            Some(format!("u1 still waits for {step} to finish")),
        ));
    }
    for (case, before, claims, second, after, shows, told) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        start_run(root, "r1", SPEC);
        let seed = |records: &Records| {
            let records = records.iter().map(|(type_, body)| (*type_, &**body));
            seed_run_events(root, &records.collect::<Vec<_>>());
        };
        let dag = r#"{"units":["u1","u2"],"needs":{"u2":["u1"]}}"#;
        seed(&vec![("DagRecorded", dag.to_string())]);
        seed(&before);
        emit_decision(root, &raising(QUESTION_ID, "wait?", &a_question()));
        if second {
            emit_decision(root, &raising("q-2", "and?", &a_question()));
            let claim = claiming("c-second", "q-2", on_piece(a_harm(), "u1"));
            emit_decision(root, &claim);
        }
        for (n, (spawn, ground)) in claims.into_iter().enumerate() {
            let claim = claiming(&format!("c-{n}"), QUESTION_ID, ground).to_string();
            let envs: Vec<_> = spawn.map(|id| ("RIGGER_SPAWN", id)).into_iter().collect();
            run_rigger_envs_ok(root, &["emit", "DecisionMade", &claim], &envs);
        }
        seed(&after);

        let answer = named(answering(ANSWER_ID, QUESTION_ID, "go on"), "sam");
        let argv = ["emit", "DecisionMade", &answer.to_string()];
        let observed = run_rigger_envs(root, &argv, &[]);
        let landed = logged_decisions(root).pop().expect("the answer landed");
        assert_eq!(landed.1, answer, "{case}");
        let stays = match second {
            true => String::new(),
            false if after == stopped => format!(
                "; the answer starts nothing: the run stopped on a defect in its spec; nothing sets \
                 this run's pieces going, and `rigger run {SPEC}`, once the spec is amended on the \
                 run's branch and in the main checkout alike, starts a new run"
            ),
            false => format!(
                "; the answer starts nothing: the run had ended, or was stopped, before the claim \
                 was made; `rigger run {SPEC}` sets it going"
            ),
        };
        let told =
            told.map(|told| format!("the answer to {QUESTION_ID} is taken: {told}{stays}\n"));
        let printed = emit_folded_line("DecisionMade", landed.0) + &told.unwrap_or_default();
        assert_eq!(observed, (printed, String::new(), true), "{case}");

        let mut line = question_line(root, QUESTION_ID, "no name given", "holds no work")
            + &answered_text(root, ANSWER_ID, "sam", "go on");
        for (n, (who, holds)) in shows.iter().enumerate() {
            line += &claimed_text(root, &format!("c-{n}"), who, &format!("{holds}{HARM}"));
        }
        let held = shows
            .iter()
            .filter_map(|(_, says)| says.strip_prefix("it holds "));
        line.extend(held.map(what_an_answer_does));
        let show = expected_show(QUESTION_ID, &line, None);
        assert_eq!(shown(root, QUESTION_ID), show, "{case}");
    }
}

/// Given an open question in a run that owes `u1`, when a builder of `u1` claims on it after an "I
/// don't know", after an answer or after `u1` landed, then `rigger emit` and the spawn's own
/// `rigger_emit` each tell it at once what the claim holds: the piece after an "I don't know",
/// which is no answer, and none, with the reason, after the others.
#[test]
fn a_claimant_is_told_at_once_that_its_question_was_answered_or_its_piece_landed() {
    // (the record before the claim, what the claimant is told)
    let rows = [
        (
            ("DecisionMade", not_knowing(ANSWER_ID, QUESTION_ID)),
            "it holds u1",
        ),
        (
            ("DecisionMade", answering(ANSWER_ID, QUESTION_ID, "go on")),
            "it holds no piece, since its question already had an answer when it was made",
        ),
        (
            ("UnitIntegrated", json!({"id": "u1", "commit": "abc"})),
            "it holds no piece, since u1 has landed",
        ),
    ];
    for ((type_, before), holds) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        start_run(root, "r1", SPEC);
        seed_run_events(root, &[("DagRecorded", r#"{"units":["u1"]}"#)]);
        emit_decision(root, &raising(QUESTION_ID, "wait?", &a_question()));
        seed_run_events(root, &[(type_, &before.to_string())]);
        let told = format!("the claim on {QUESTION_ID}: {holds}");
        let data = claiming(CLAIM_ID, QUESTION_ID, a_harm()).to_string();
        let argv = ["emit", "DecisionMade", &data];
        let (printed, _, landed) = run_rigger_envs(root, &argv, &[("RIGGER_SPAWN", SPAWN)]);
        let line = printed.lines().nth(1);
        assert_eq!((line, landed), (Some(&told[..]), true), "after {before}");
        let (reply, _) = raise_by_tool(root, &claiming("c-tool", QUESTION_ID, a_harm()));
        assert_eq!(reply["claim"], json!(told), "after {before}, by the tool");
    }
}

/// Given an open question, when the operator, a run's spawn or a spawn's agent through its server's
/// `rigger_emit` records each claim row the guard refuses, then each is refused with the guard's
/// text and the log gains nothing.
#[test]
fn a_claim_the_guard_refuses_is_refused_for_any_writer_and_leaves_nothing() {
    let dir = temp_store_project();
    let root = dir.path();
    start_run(root, "r1", SPEC);
    emit_decision(root, &raising(QUESTION_ID, "wait?", &a_question()));
    let before = logged_decisions(root);
    for (case, claim, answer) in claim_rows() {
        let Err(text) = answer else {
            continue;
        };
        let argv = ["emit", "DecisionMade", &claim.to_string()];
        assert_eq!(run_rigger_envs(root, &argv, &[]), refused(&text), "{case}");
        // An agent's answer is refused for being an agent's, whatever it carries.
        if claim.get("answer").is_none() {
            let by_spawn = run_rigger_envs(root, &argv, &[("RIGGER_SPAWN", SPAWN)]);
            assert_eq!(by_spawn, refused(&text), "{case}, from a spawn");
            let by_tool = raise_by_tool(root, &claim);
            assert_eq!(by_tool, refused_by_tool(&text), "{case}, from the tool");
        }
        assert_eq!(logged_decisions(root), before, "{case}: nothing landed");
    }
}

/// What an agent that plans or judges the plan is told of its claim: it works on no piece.
#[cfg(unix)]
const ON_NO_PIECE: &str =
    "it holds no piece, since the agent that made it is working on no piece of this run";

/// A plan, the critique of it, the reviewed unit it fans out to and the check-in after that.
#[cfg(unix)]
const PLANNED_WORKFLOW: &str = r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
stages:
  plan:
    agent: planner
    produces: dag
  plan-critique:
    needs: [plan]
    adversary: adv
    adjudicator: judge
  implement:
    needs: [plan-critique]
    agent: worker
    strategy: fan-out
    gates: [ok]
    on_pass: merge
    review:
      lenses: [lens]
      adversary: adv
      adjudicator: judge
  checkin:
    needs: [implement]
    agent: worker
    gates: [ok]
    on_pass: merge
"#;

/// WHAT EACH AGENT OF A RUN IS TOLD OF ITS OWN CLAIM, in a run `rigger run` drives: given an open
/// question about its spec, when the planner, its re-plan and each critic of the plan claim on it,
/// then each is told that it holds none, being at work on no piece, and the question shows so, and
/// every piece starts all the same; when a lens and an adversary of a piece's review claim, each is
/// told that the final verdict decides it; and when the check-in's own agent claims, that it holds
/// the check-in. The run then ends with the piece whose claim holds it waiting for that question, a
/// final verdict that approved it saying nothing of the claims included: the check-in's own work
/// waits, only the checks it starts with run and none after its writer, once every piece it needs has
/// landed, and a waiting piece's
/// check-in is never started. The operator naming the plan or its critique is told that it names no
/// piece.
#[cfg(unix)]
#[test]
fn each_agent_of_a_driven_run_is_told_what_its_claim_holds_by_the_work_it_does() {
    use common::cli::{
        emit_unit_proposed, handed_over, run_on_arms_beside, run_state_line, settle_spec,
        widget_unit, write_spec_project, ISOLATED_WORKER,
    };
    use common::fixtures::{commit_definitions, temp_git_project_with_commit, WIDGET_CRITERION};
    let undecided =
        "whether it holds u-widget is not yet decided; the final verdict of the review \
                     decides it";
    let waits = &*waiting_on("q-x");
    // (the case, each spawn that claims, in the order the run starts them, and what it is told, how
    // the run's end shows each piece after the plan, and the checks that ran, by piece and kind)
    type Row<'a> = (
        &'a str,
        &'a [(&'a str, &'a str)],
        &'a [(&'a str, &'a str)],
        &'a [&'a str],
    );
    let rows: [Row; 2] = [
        (
            "the check-in",
            &[("checkin/implementer#0", "it holds checkin")],
            &[("checkin", waits), ("u-widget", "integrated")],
            &[
                "u-widget/gate",
                "u-widget/postmerge-gate",
                "checkin/first-gate",
            ],
        ),
        (
            "those that plan and those that review",
            &[
                ("plan/implementer#0", ON_NO_PIECE),
                ("plan-critique/adversary#0", ON_NO_PIECE),
                ("plan-critique/adjudicator#0", ON_NO_PIECE),
                ("plan/replan#1", ON_NO_PIECE),
                ("u-widget/lens:lens#0", undecided),
                ("u-widget/adversary#0", undecided),
            ],
            &[("u-widget", waits)],
            &["u-widget/gate"],
        ),
    ];
    let agent = |id: &str, isolation: &str| {
        format!("---\nid: {id}\nmodel: sonnet\ntools: [Read]\n{isolation}---\nWork.\n")
    };
    let agents = [
        ("planner", agent("planner", "isolation: none\n")),
        ("adv", agent("adv", "")),
        ("judge", agent("judge", "")),
        ("lens", agent("lens", "")),
        ("worker", ISOLATED_WORKER.to_string()),
    ];
    let agents: Vec<(&str, &str)> = (agents.iter())
        .map(|(id, text)| (*id, text.as_str()))
        .collect();
    let harm = a_harm();
    let bin = common::rigger_bin();
    let propose = emit_unit_proposed(&widget_unit("worker"));
    let done = handed_over("done");
    for (case, claimants, pieces, checks) in rows {
        let claiming_spawns: Vec<&str> = claimants.iter().map(|(spawn, _)| *spawn).collect();
        // Each claimant records the last line `rigger emit` prints it, beside its spawn.
        let arms = format!(
            r#"  *)
    case "$RIGGER_SPAWN" in
    {claimants})
        said=$('{bin}' emit --spawn "$RIGGER_SPAWN" DecisionMade '{{"id":"c '"$RIGGER_SPAWN"'","claim":{{"question":"{QUESTION_ID}","ground":{ground},"harm":{harm}}}}}' 2>&1)
        printf '%s|%s\n' "$RIGGER_SPAWN" "$(printf '%s\n' "$said" | tail -n 1)" >> "$here/told" ;;
    esac
    case "$RIGGER_SPAWN" in
    plan/*)
{propose}        echo '{done}' ;;
    plan-critique/adjudicator#0) echo '{{"verdict":"reject","cause":"genuine-defect","upheld":[]}}' ;;
    */adjudicator#*) echo '{{"verdict":"approve"}}' ;;
    */implementer#*)
        echo "pub fn work() {{}}" > "$(printf '%s' "${{RIGGER_SPAWN%%/*}}" | tr -d -).rs"
        echo '{done}' ;;
    *) echo reviewed ;;
    esac
    ;;
"#,
            claimants = claiming_spawns.join("|"),
            bin = bin.display(),
            ground = harm["ground"],
            harm = harm["harm"],
        );
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        let spec = format!("# X\n\n## Done when\n\n- [ ] {WIDGET_CRITERION}\n");
        write_spec_project(root, &agents, PLANNED_WORKFLOW, SPEC, &spec);
        commit_definitions(root);
        common::cli::init_event_log(root);
        settle_spec(root, SPEC);
        emit_decision(root, &raising(QUESTION_ID, "wait?", &a_question()));
        let scratch = tempfile::tempdir().unwrap();
        let (out, err, _, fake) =
            run_on_arms_beside(root, &["run", SPEC], scratch.path(), &arms, |_| {});
        let told = std::fs::read_to_string(fake.path().join("bin/told")).unwrap_or_default();
        let expected: String = (claimants.iter())
            .map(|(spawn, holds)| format!("{spawn}|the claim on {QUESTION_ID}: {holds}\n"))
            .collect();
        assert_eq!(told, expected, "{case}; stderr:\n{err}\nstdout:\n{out}");
        let ended: Vec<&str> = (out.lines())
            .filter(|line| line.starts_with("  ") && !line.starts_with("  plan"))
            .collect();
        let shown = pieces.iter().map(|(id, reads)| run_state_line(id, reads));
        assert_eq!(ended, shown.collect::<Vec<_>>(), "{case}; stdout:\n{out}");
        let mut checked: Vec<String> = (read_run_events(root).iter())
            .filter(|event| event.type_ == rigger::contextgraph::TYPE_GATE_VERDICT)
            .filter(|event| !crate::common::fixtures::is_settle_record(event))
            .filter_map(|event| event.meta.get(rigger::conductor::META_REPLAY_KEY))
            .map(|key| key.split(':').next().unwrap().to_string())
            .collect();
        checked.dedup();
        assert_eq!(
            checked, checks,
            "{case}: the checks that ran, none of a held check-in after its writer and none of one \
             never started"
        );
        let on_none = claimants.iter().filter(|(_, holds)| *holds == ON_NO_PIECE);
        let show = graph_ok(root, &["graph", "--show", QUESTION_ID]);
        assert_eq!(
            show.matches(ON_NO_PIECE).count(),
            on_none.count(),
            "{case}: the question shows each claim that has no piece:\n{show}"
        );
        for stage in ["plan", "plan-critique"] {
            let claim = claiming(
                &format!("c {stage}"),
                QUESTION_ID,
                on_piece(a_harm(), stage),
            );
            let printed = run_rigger_ok(root, &["emit", "DecisionMade", &claim.to_string()]);
            let told = format!(
                "the claim on {QUESTION_ID}: it holds no piece, since it names no piece of this \
                 run in `piece`"
            );
            assert_eq!(
                printed.lines().nth(1),
                Some(&told[..]),
                "{case}: the operator names {stage}"
            );
        }
    }
}

/// Given a lens's claim made in the first rerun of its review, which a final verdict ends, when
/// the question is shown after each thing that may follow, then the claim is not yet decided after
/// an earlier rerun's verdict or an earlier attempt's failure, and holds its piece once its own
/// rerun or a later one gives the verdict, or once its attempt fails with none.
#[test]
fn a_reviewers_claim_shows_as_holding_once_its_review_gives_a_verdict_or_its_attempt_fails() {
    let lens = "u1/lens:sdet#1~retry3";
    let undecided =
        "whether it holds u1 is not yet decided; the final verdict of the review decides it";
    let unmentioned = "it holds u1, and the final verdict of the review did not mention the claim";
    let verdict = |id: &str| {
        let result = json!({"id": id, "output": "{\"verdict\":\"reject\"}"});
        ("SpawnResult", result.to_string())
    };
    let failed = |attempts: u32| {
        let failure = json!({"id": "u1", "attempts": attempts});
        ("UnitFailed", failure.to_string())
    };
    // (the record after the claim, what the question then says of it)
    let rows = [
        (verdict("u1/adjudicator#1~retry2"), undecided),
        (verdict("u1/adjudicator#1~retry3"), unmentioned),
        (verdict("u1/adjudicator#1~retry6"), unmentioned),
        (failed(1), undecided),
        (failed(2), "it holds u1"),
    ];
    let reviewer = json!({"id": lens, "unit": "u1", "stage": "u1", "prompt": "p",
                          "verdict_follows": true});
    for ((type_, body), holds) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        start_run(root, "r1", SPEC);
        seed_run_events(root, &[("SpawnRequested", &reviewer.to_string())]);
        emit_decision(root, &raising(QUESTION_ID, "wait?", &a_question()));
        let claimed = claiming(CLAIM_ID, QUESTION_ID, a_harm()).to_string();
        let argv = ["emit", "DecisionMade", &claimed];
        run_rigger_envs_ok(root, &argv, &[("RIGGER_SPAWN", lens)]);
        let does = |holds: &str| match holds == undecided {
            true => String::new(),
            false => what_an_answer_does("u1"),
        };
        let shows = |holds: &str| {
            let said = format!("{holds}{HARM}");
            question_line(root, QUESTION_ID, "no name given", "holds no work")
                + &claimed_text(root, CLAIM_ID, "for u1 by lens:sdet", &said)
                + &does(holds)
        };
        assert_eq!(owed_questions(root), [shows(undecided)], "before {body}");
        seed_run_events(root, &[(type_, &body)]);
        assert_eq!(owed_questions(root), [shows(holds)], "after {body}");
    }
}

/// NOT A PEER DECISION: given a decision, and a question, a claim on it and an answer to it recorded after it,
/// when an agent or the operator lists the decisions, through `rigger peers`, `rigger_peers` and
/// `rigger prime`, then each lists the decision alone, since a question's recommendation is no
/// ruling and a claim and an answer read with their question.
#[test]
fn a_question_and_what_is_recorded_to_it_are_left_out_of_every_list_of_decisions() {
    let dir = temp_store_project();
    let root = dir.path();
    emit(root, "DecisionMade", r#"{"id":"d-1","summary":"chose"}"#);
    emit_decision(root, &raising("q-1", "wait?", &a_question()));
    emit_decision(root, &claiming("c-1", "q-1", a_harm()));
    emit_decision(root, &answering("a-1", "q-1", "go on"));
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
