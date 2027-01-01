//! `rigger critique <spec>` (specs 229 and 232) - periphery: the verb driven as the compiled binary,
//! with the checked-in critique stub first on `PATH` as every seat's `claude`, a session that stays
//! open and answers each message it is given. Given a project whose workflow names a critic, when the
//! operator critiques a spec, then the spec's meeting is held in that one call: the seats that owe a
//! turn on the text are started together through the headless host, each in a read-only session of
//! its own persona that stays open, handed the text, what the seats said and what the author and the
//! questions say; a seat's words are recorded on the critique's own stream, printed, and given to the
//! others in their open sessions, each once its turn under way has ended, until no seat has anything
//! to add. The call prints each turn, then where the meeting stands; where the room is quiet with
//! words left open it says what waits for the author and waits, and takes a text the author edits with
//! the author's next decision; on a text that is settled or closed
//! by its author it starts nothing. A seat whose session is lost in mid turn is started again, that turn on
//! record as failed with the reason the call prints, a call
//! ended from outside holds nobody, and a second call on an open meeting is refused. A session silent
//! past its bound is stopped, since this
//! verb's host is the one wired with no beat source (spec 105 LIVENESS), and a session ending
//! API-side closes `fault` whatever its class, since it is the one wired with no hold sink (spec 105
//! HELD).
//!
//! What a prompt says is the prompt-surface registry's; a test here reads which of the words on the
//! record a seat was given, and in which order. A request a call leaves behind, when a turn of
//! another seat's lands as it is recorded, shifts the attempts after it, so a test of seats at work
//! together reads the turns said, and never the attempt each was said at.
//!
//! NOT OWNED HERE: the refusal a new run meets on a text neither settled nor closed, and the
//! plan-critique stop on a spec defect.

use crate::common;

use std::path::Path;

use common::cli::spec_meeting::{
    critique, deciding, edit_spec, live_critique, scaffold, seats_stub, stub, BUILDER, CRITIC,
    CRITIC_WORKFLOW, PAIR_WORKFLOW, SPEC, SPEC_HASH, SPEC_REL,
};
use common::cli::{
    assert_selected_server, clone_at, close_as_printed, declare_grep_guard, emit, emit_decision,
    failure_line, init_event_log, no_result_failure, pin_identity, progress_events, question_line,
    read_run_events, recorded_progress, refusal_line, resolve, rigger_db, rigger_file,
    run_payloads, run_rigger, run_rigger_envs, run_rigger_envs_ok, run_rigger_ok,
    run_stream_identity, scratch_of_another_clone, seed_a_run, seed_critique, seed_on_the_run,
    seed_store, seed_turn, seed_turn_start, seed_turn_words, stamps, temp_project,
    temp_repoless_project, temp_store_project, this_host, told_lines, with_run_store,
    write_store_conn, SeatTurn, Standing, ORCHESTRATOR,
};
use common::fixtures::{
    answering, asking_about, claiming_an_answer, composed_system_prompt, git_ok, held_event,
    helper_copies_in, helper_files, not_knowing, sorted_dir_names, temp_git_project_with_commit,
    told_line, wait_until_for, write_helper_copies, HelperFile, ASKS_THE_AUTHOR, AS_SPACES,
    BREAKS_AND_CONTROLS, NOTHING, OPERATOR_HELPER_COPIES, REMARK,
};
use common::repo::{
    assert_carries_spawn_hooks, bound_grant, collect_files, critique_stub_argv, critique_stub_dies,
    critique_stub_given, critique_stub_launch_helpers, critique_stub_record, critique_stub_refused,
    critique_stub_seat, critique_stub_sessions, critique_stub_spawns, critique_stub_task,
    critique_stub_writes, end_critique_stub_after_each_turn, flag_value,
    handed_helpers_agents_json, hold_critique_refusal, hold_critique_seat, hold_critique_stub,
    hold_critique_turns, hook_words, stub_path, words_in, write_critique_stub_reporting, StubEnds,
    StubHold, CRITIQUE_CONN, CRITIQUE_SYSTEM_PROMPT, SILENT_PAST_THE_POLL,
};
use common::workflow_probe::{rigger_dir, write_workflow};
use rigger::conductor::strip_failure_marker;
use rigger::driver::claude_code::{framed, AGENT_STREAM_SUBDIR};
use rigger::driver::replay::spawn_scratch_path;
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Direction, Event, EventStore, Filter};
use rigger::liveness::{marker_path, scratch_subpath};
use rigger::progress::{RunStamped, SpawnLaunched, StopFailure};
use rigger::questions::asked;
use rigger::review::{
    critique_hash, critique_unit, meeting, turn_spawn_id, turns, Meeting, CRITIC_DENIED_TOOLS,
};
use rigger::run::read_decisions;
use rigger::spawn::{SpawnEvent, SpawnResult, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use rigger::wave::NO_CRITIC_CLAUSE;
use serde_json::{json, Value};

/// A workflow whose meeting has the four [`SEATS`]: its critic, the agent of its fan-out stage, its
/// test author and the one lens of its default review.
const SEATS_WORKFLOW: &str = "defaults:\n  grounder: nop\n  test_author: tester\n  review:\n    \
     lenses: [lens]\n    adjudicator: judge\nstages:\n  plan:\n    agent: planner\n    \
     produces: dag\n  plan-critique:\n    needs: [plan]\n    adversary: critic\n    \
     adjudicator: judge\n  implement:\n    needs: [plan-critique]\n    agent: builder\n    \
     strategy: fan-out\n    on_pass: none\n";

/// The seats of [`SEATS_WORKFLOW`]'s meeting, in order.
const SEATS: [&str; 4] = ["critic", "builder", "tester", "lens"];

/// A workflow naming neither the plan-critique gate's adversary nor an adversary step in
/// `defaults.review`.
const NO_CRITIC_WORKFLOW: &str =
    "defaults:\n  grounder: nop\nstages:\n  a:\n    agent: planner\n    on_pass: none\n";

/// A seat's `--allowed-tools`: its replacement tools, which already hold every rigger tool the
/// embedded helpers and the operator's copies declare, then the host's own grant to `spawn` under
/// the scratch root `scratch`.
fn seat_pre_approval(scratch: &Path, spawn: &str) -> String {
    let (critique, _) = spawn.split_once('/').unwrap();
    format!(
        "Read,Glob,mcp__rigger__rigger_graph,mcp__rigger__rigger_ground,mcp__rigger__rigger_peers,{}",
        bound_grant(scratch, critique, spawn)
    )
}

/// Bound the persona `persona` of the seat `seat` under `root` to `secs` seconds, the workflow bounding
/// none.
fn bound_seat(root: &Path, (seat, persona): (&str, &str), secs: u32) {
    let bounded = format!("isolation: none\nmax_wall_clock: {secs}\n");
    let bounded = persona.replacen("isolation: none\n", &bounded, 1);
    assert_ne!(bounded, persona, "{seat}'s persona takes a bound");
    std::fs::write(rigger_file(root, &format!("agents/{seat}.md")), bounded).unwrap();
}

/// The last words a call that waits for its author, having printed `waiting`, says wait for it: each as
/// `(seat, words)`, in line order.
fn last_words(waiting: &str) -> Vec<(&str, &str)> {
    let lines = waiting.lines().filter_map(|line| line.strip_prefix("  "));
    let words = lines.filter_map(|line| line.split_once(": "));
    words.filter(|(seat, _)| SEATS.contains(seat)).collect()
}

/// Every event of the critique's own stream: the project's namespace plus `-critique`.
fn critique_events(root: &Path) -> Vec<Event> {
    let backend = Store::open(rigger_file(root, "events.db").to_str().unwrap()).unwrap();
    let store = Namespaced::new(&backend, &format!("{}-critique", run_stream_identity(root)));
    store
        .read_stream(rigger::conductor::STREAM, 0, Direction::Forward)
        .unwrap()
}

/// The `(type, spawn id)` of each critique-stream event.
fn spawn_events(events: &[Event]) -> Vec<(String, String)> {
    events
        .iter()
        .map(|e| {
            let data: Value = serde_json::from_slice(&e.data).unwrap();
            (e.type_.clone(), data["id"].as_str().unwrap().to_string())
        })
        .collect()
}

/// The `(type, spawn id)` of whole turns on the text of `hash`, each `(seat, attempt)` its request
/// and then its result, in order.
fn turn_events(hash: &str, turns: &[(&str, u32)]) -> Vec<(String, String)> {
    let ids = turns.iter().map(|(seat, n)| turn_spawn_id(hash, seat, *n));
    ids.flat_map(|id| {
        [TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT].map(|type_| (type_.to_string(), id.clone()))
    })
    .collect()
}

/// Every event in the project's `events.db`, every stream and namespace included.
fn every_event(root: &Path) -> usize {
    let backend = Store::open(rigger_file(root, "events.db").to_str().unwrap()).unwrap();
    backend
        .read_all(0, Direction::Forward, &Filter::default())
        .unwrap()
        .len()
}

/// The payload of each request on the critique stream, oldest first.
fn requests(root: &Path) -> Vec<Value> {
    let events = critique_events(root);
    let requests = events.iter().filter(|e| e.type_ == TYPE_SPAWN_REQUESTED);
    requests
        .map(|e| serde_json::from_slice(&e.data).unwrap())
        .collect()
}

/// The seat each session of the critique stub under `work` was started for, sorted.
fn session_seats(work: &Path) -> Vec<String> {
    let seat_of = |spawn: String| {
        let (_, seat) = spawn.rsplit_once("/seat:").expect("a seat's spawn");
        seat.split('#').next().unwrap().to_string()
    };
    let mut seats: Vec<String> = critique_stub_sessions(work)
        .into_iter()
        .map(seat_of)
        .collect();
    seats.sort();
    seats
}

/// Each turn said in the meeting of [`SPEC_REL`] under `root`, on whichever text, as `(seat, words)`
/// in the order their words were recorded.
fn said_turns(root: &Path) -> Vec<(String, String)> {
    let said = turns(&critique_events(root), SPEC_REL, root).said;
    said.into_iter()
        .map(|turn| (turn.seat, turn.words))
        .collect()
}

/// What each turn of `seat` on the critique stream under `root` came to, in the order recorded: the error
/// it was lost in, `None` for one with none. Each is held to be the one result of the turn `seat` was last
/// asked for.
fn came_to(root: &Path, seat: &str) -> Vec<Option<String>> {
    let mut asked = None;
    let mut came = Vec::new();
    let events = critique_events(root);
    for (event, (of, id)) in events.iter().zip(spawn_events(&events)) {
        if !id.contains(&format!("/seat:{seat}#")) {
            continue;
        }
        if of == TYPE_SPAWN_REQUESTED {
            asked = Some(id);
        } else {
            assert_eq!(
                asked.take(),
                Some(id),
                "the one result of the turn asked for"
            );
            let result = SpawnResult::from_event(event).unwrap();
            came.push(Some(result.error).filter(|why| !why.is_empty()));
        }
    }
    came
}

/// Why each turn of `seat` was lost, as `err`, what a call on [`SPEC`] printed on stderr, says it, in
/// order.
fn losses_told(err: &str, seat: &str) -> Vec<String> {
    let loss = format!("{}no turn of {seat} was recorded - ", verb_head(SPEC_HASH));
    let told = err.lines().filter_map(|line| line.split_once(&loss));
    told.map(|(_, why)| why.to_string()).collect()
}

/// `turns`, each a `(seat, words)`, as [`said_turns`] reads them.
fn as_said(turns: &[(&str, &str)]) -> Vec<(String, String)> {
    let said = turns.iter();
    said.map(|(seat, words)| (seat.to_string(), words.to_string()))
        .collect()
}

/// The head of every line the verb prints about [`SPEC_REL`]'s text of `hash`.
fn verb_head(hash: &str) -> String {
    format!("rigger critique: {SPEC_REL} (hash {hash}): ")
}

/// Where `out`, what a call on [`SPEC_REL`]'s text of `hash` printed, says the meeting stands, once
/// it has printed `turns`, each a `(seat, words)`, and nothing else before them. Seats asked together
/// answer in whichever order, so the turns are compared as a set of lines.
fn after_turns(out: &str, hash: &str, turns: &[(&str, &str)]) -> Standing {
    let turns = turns.iter().map(|(seat, words)| format!("{seat}: {words}"));
    let turns: Vec<String> = turns.collect();
    let mut turns: Vec<&str> = turns.iter().flat_map(|turn| turn.lines()).collect();
    turns.sort_unstable();
    let (before, stands) = Standing::read(out, &verb_head(hash), &SEATS);
    let mut printed: Vec<&str> = before.lines().collect();
    printed.sort_unstable();
    assert_eq!(printed, turns, "the turns printed first");
    stands
}

/// What the critic saying [`NOTHING`] on [`SPEC`], under a workflow of that one seat, prints.
fn assert_settled_by_the_critic(out: &str) {
    let stands = after_turns(out, SPEC_HASH, &[("critic", NOTHING)]);
    assert_eq!(stands, Standing::settled(), "{out}");
}

/// Which of the `known` words `prompt`, one a session is started with, holds ahead of the spec's
/// `text`, which ends it, in the order it holds them.
fn handed<'a>(prompt: &str, text: &str, known: &[&'a str]) -> Vec<&'a str> {
    let ahead = prompt.strip_suffix(text);
    let ahead =
        ahead.unwrap_or_else(|| panic!("the prompt ends with the text verbatim:\n{prompt}"));
    words_in(ahead, known)
}

/// Which of the `known` words each seat's first turn on `text` was handed ([`handed`]), in seat
/// order: the seats of [`SEATS_WORKFLOW`]'s meeting are asked together, so the first requests on a
/// text are theirs.
fn first_turns_handed<'a>(root: &Path, text: &str, known: &[&'a str]) -> Vec<Vec<&'a str>> {
    let unit = json!(critique_unit(&critique_hash(text)));
    let requests = requests(root);
    let on_the_text = requests.iter().filter(|r| r["unit"] == unit);
    let first_turns = on_the_text.take(SEATS.len());
    first_turns
        .map(|r| handed(r["prompt"].as_str().unwrap(), text, known))
        .collect()
}

/// WHERE A SPEC'S MEETING STANDS, over the record as the product keeps it (spec 229): the seats' turns
/// on the critique's own stream and the author's words, through `rigger emit`, on the project's.
/// Given a meeting of two seats, when a turn or a word of the author's is recorded, then the
/// reading places it among those of the other stream: the words recorded since a seat was started
/// call it back, a spawn's decision and an "I don't know" do not, a close counts only once every
/// seat has spoken, one whose session failed and that is named no more included until a turn is
/// started without it, and an edited text opens its own meeting while the closed one stays closed.
#[test]
fn a_meeting_is_read_across_the_critique_stream_and_what_the_author_emits() {
    let dir = temp_store_project();
    let root = dir.path();
    let named = |seats: &[&str]| seats.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let seats = named(&["critic", "builder"]);
    let edited = critique_hash("an edited text");
    let turn_of =
        |seats: &[String], hash: &str, seat: &str, attempt: u32, act: &dyn Fn(SeatTurn)| {
            let seats: Vec<&str> = seats.iter().map(String::as_str).collect();
            act(SeatTurn {
                spec: SPEC_REL,
                hash,
                seats: &seats,
                seat,
                attempt,
            });
        };
    let start_among = |seats: &[String], hash: &str, seat: &str, attempt: u32| {
        turn_of(seats, hash, seat, attempt, &|turn| {
            seed_turn_start(root, turn)
        });
    };
    let start_on = |hash: &str, seat: &str, attempt| start_among(&seats, hash, seat, attempt);
    let say_on = |hash: &str, seat: &str, attempt: u32, words: &str| {
        turn_of(&seats, hash, seat, attempt, &|turn| {
            seed_turn_words(root, turn, words)
        });
    };
    let turn_on = |hash: &str, seat: &str, attempt: u32, words: &str| {
        start_on(hash, seat, attempt);
        say_on(hash, seat, attempt, words);
    };
    let nothing = NOTHING;
    let governing = |id: &str| json!({"id": id, "summary": "s", "governs": [SPEC_REL]});
    let close_on = |hash: &str, id: &str| resolve(root, id, SPEC_REL, &[critique_unit(hash)]);
    let close = |id: &str| close_on(SPEC_HASH, id);
    let stands = |hash: &str| {
        let turns = turns(&critique_events(root), SPEC_REL, root);
        let decisions = with_run_store(root, |store| {
            read_decisions(store, rigger::conductor::STREAM).unwrap()
        });
        let asked = asked(&decisions);
        meeting(&seats, &turns, &decisions, &asked, SPEC_REL, root, hash)
    };
    let owing = |seats: &[&str], all_spoke, unheard_at_close: &[&str]| Meeting::Owing {
        seats: named(seats),
        all_spoke,
        unheard_at_close: named(unheard_at_close),
    };
    let both = ["critic", "builder"];
    let early = ["builder"];
    let closed = || Meeting::Closed {
        owed: named(&["builder"]),
    };

    // (what is recorded, recording it, where the meeting then stands on the text), in order.
    type Step<'a> = (&'a str, Box<dyn Fn() + 'a>, Meeting);
    let steps: Vec<Step> = vec![
        ("nothing", Box::new(|| ()), owing(&both, false, &[])),
        (
            "the critic's first turn",
            Box::new(|| turn_on(SPEC_HASH, "critic", 0, nothing)),
            owing(&["builder"], false, &[]),
        ),
        (
            "a close before the builder's first turn",
            Box::new(|| close("close-1")),
            owing(&both, false, &early),
        ),
        (
            "the builder's remark",
            Box::new(|| turn_on(SPEC_HASH, "builder", 0, "What is a turn?")),
            owing(&both, true, &early),
        ),
        (
            "the critic's second turn",
            Box::new(|| turn_on(SPEC_HASH, "critic", 1, nothing)),
            owing(&["builder"], true, &early),
        ),
        (
            "a decision a run's spawn emits",
            Box::new(|| {
                let decision = governing("d-spawn").to_string();
                let spawn = ["emit", "--spawn", "u1/implementer#0"];
                run_rigger_ok(root, &[&spawn[..], &["DecisionMade", &decision]].concat());
            }),
            owing(&["builder"], true, &early),
        ),
        (
            "a question about the spec",
            Box::new(|| emit_decision(root, &asking_about("q-1", SPEC_REL))),
            owing(&both, true, &early),
        ),
        (
            "the critic's third turn",
            Box::new(|| turn_on(SPEC_HASH, "critic", 2, nothing)),
            owing(&["builder"], true, &early),
        ),
        (
            "an answer that says the answer is not known",
            Box::new(|| emit_decision(root, &not_knowing("a-1", "q-1"))),
            owing(&["builder"], true, &early),
        ),
        (
            "an answer",
            Box::new(|| emit_decision(root, &answering("a-2", "q-1", "go on"))),
            owing(&both, true, &early),
        ),
        (
            "the critic's fourth turn, a decision emitted while it was under way",
            Box::new(|| {
                start_on(SPEC_HASH, "critic", 3);
                emit_decision(root, &governing("d-1"));
                say_on(SPEC_HASH, "critic", 3, nothing);
            }),
            owing(&both, true, &early),
        ),
        (
            "the critic's fifth turn",
            Box::new(|| turn_on(SPEC_HASH, "critic", 4, nothing)),
            owing(&["builder"], true, &early),
        ),
        (
            "a close once every seat has spoken",
            Box::new(|| close("close-2")),
            closed(),
        ),
        (
            "a decision after the close",
            Box::new(|| emit_decision(root, &governing("d-2"))),
            closed(),
        ),
    ];
    for (recorded, record, expected) in steps {
        record();
        assert_eq!(stands(SPEC_HASH), expected, "after {recorded}");
    }

    assert_eq!(stands(&edited), owing(&both, false, &[]), "an edited text");
    for seat in both {
        turn_on(&edited, seat, 0, nothing);
    }
    assert_eq!(stands(&edited), Meeting::Settled, "the edited text");
    assert_eq!(stands(SPEC_HASH), closed(), "the text it was edited from");

    // A third seat named for one turn, whose session failed, and not since.
    let again = critique_hash("a text edited again");
    turn_on(&again, "critic", 0, "What is a turn?");
    turn_on(&again, "builder", 0, nothing);
    let three = named(&["critic", "builder", "tester"]);
    start_among(&three, &again, "tester", 0);
    let failed = SpawnResult::failed(turn_spawn_id(&again, "tester", 0), "it ended");
    let failed = serde_json::to_value(failed).unwrap();
    seed_critique(root, &[(TYPE_SPAWN_RESULT, failed)]);
    close_on(&again, "close-3");
    let waits = owing(&both, false, &["tester"]);
    assert_eq!(stands(&again), waits, "a close the failed seat never heard");
    turn_on(&again, "critic", 1, nothing);
    let spoke = owing(&["builder"], true, &["tester"]);
    assert_eq!(stands(&again), spoke, "a turn started without that seat");
    close_on(&again, "close-4");
    assert_eq!(stands(&again), closed(), "a close after that turn");
}

/// ONE CALL HOLDS THE CONVERSATION (spec 232): given a meeting of two seats, when the builder asks the
/// critic by name, then in that one call the critic, whose cold read was given no seat's words, is
/// given the question and answers it, the builder is given the answer and has nothing to add, the
/// critic, asked whether anything in its answer still waits for the author, says the same, and the
/// text is settled. Where the sessions stay open no seat's session is started twice: each later turn
/// is given to the session of the seat's first, on the model that session was started on. Where every
/// session ends after its turn, the same conversation is held in that one call, each turn in a new
/// session handed the record, on the model of its own attempt, and the call says so each time; and no
/// answer is lost where a session's process is gone before its answer can be read.
#[test]
fn one_seat_asks_another_by_name_and_the_text_is_settled_in_that_one_call() {
    let (asked, answer) = ("critic, what is hidden?", "builder, the frame is.");
    let known = [asked, answer];
    let nothing: &[&str] = &[];
    struct Row<'a> {
        name: &'a str,
        /// When each session ends by itself; `None` where it stays open.
        ends: Option<StubEnds>,
        /// The seat of each session started, sorted.
        sessions: &'a [&'a str],
        /// How many times the call says a new session is handed the record.
        said_so: usize,
        /// Which of the two remarks each turn of the critic's, then each of the builder's, was given.
        given: [&'a [&'a str]; 5],
        /// The model each turn of the critic's was requested on.
        models: [&'a str; 3],
    }
    // What sessions that end by themselves come to, whenever they do.
    let ending = Row {
        name: "",
        ends: None,
        sessions: &["builder", "builder", "critic", "critic", "critic"],
        said_so: 3,
        given: [nothing, &known[..1], &known, nothing, &known],
        models: ["sonnet", "opus", "opus"],
    };
    let rows = [
        Row {
            name: "sessions that stay open",
            ends: None,
            sessions: &["builder", "critic"],
            said_so: 0,
            given: [nothing, &known[..1], nothing, nothing, &known[1..]],
            models: ["sonnet"; 3],
        },
        Row {
            name: "sessions that end after every turn",
            ends: Some(StubEnds::Answered),
            ..ending
        },
        Row {
            name: "sessions that end as they answer",
            ends: Some(StubEnds::Answering),
            ..ending
        },
    ];
    for row in rows {
        let name = row.name;
        let dir = temp_project();
        let root = dir.path();
        scaffold(root, PAIR_WORKFLOW);
        let (work, path) = seats_stub(&[
            ("critic", &[NOTHING, answer, NOTHING]),
            ("builder", &[asked, NOTHING]),
        ]);
        if let Some(ends) = row.ends {
            end_critique_stub_after_each_turn(work.path(), ends);
        }
        let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));

        assert!(ok, "{name}: the call exits 0; stderr:\n{err}");
        // The two first turns are asked together, the builder's sorting first.
        let said = [
            ("builder", asked),
            ("critic", NOTHING),
            ("critic", answer),
            ("builder", NOTHING),
            ("critic", NOTHING),
        ];
        assert_eq!(
            after_turns(&out, SPEC_HASH, &said),
            Standing::settled(),
            "{name}:\n{out}"
        );
        let mut recorded = said_turns(root);
        recorded[..2].sort();
        assert_eq!(recorded, as_said(&said), "{name}: the turns, in order");
        assert_eq!(session_seats(work.path()), row.sessions, "{name}");
        assert_eq!(
            err.matches("a new one is handed the record").count(),
            row.said_so,
            "{name}:\n{err}"
        );
        let turns = [
            ("critic", 0),
            ("critic", 1),
            ("critic", 2),
            ("builder", 0),
            ("builder", 1),
        ];
        let given = turns
            .map(|(seat, turn)| words_in(&critique_stub_given(work.path(), seat, turn), &known));
        assert_eq!(given, row.given, "{name}: what each turn was given");
        assert_eq!(
            turn_models(root, "critic"),
            row.models,
            "{name}: the model of each turn of the critic's"
        );
    }
}

/// The model the request of each turn `seat` said records, in the order the turns were said.
fn turn_models(root: &Path, seat: &str) -> Vec<String> {
    let recorded = critique_payloads(root);
    let of_the_seat = format!("/seat:{seat}#");
    let said = recorded.iter().filter(|(type_, data)| {
        type_ == TYPE_SPAWN_RESULT && data["id"].as_str().unwrap().contains(&of_the_seat)
    });
    let model_of = |id: &Value| {
        let requested = recorded
            .iter()
            .find(|(type_, data)| type_ == TYPE_SPAWN_REQUESTED && &data["id"] == id);
        requested.unwrap().1["model"].as_str().unwrap().to_string()
    };
    said.map(|(_, data)| model_of(&data["id"])).collect()
}

/// GIVEN AS THEY COME (spec 232): given a meeting of four seats started together, each on its own
/// persona, model and read-only tools, the tester still at work on its first turn, when the builder
/// remarks, then the critic and the lens, idle after a first turn that was given no seat's words, are
/// woken by the remark and answer it while the tester works on, given nothing; and when the tester's
/// turn ends it is given the remark in the same session and answers it, its answer is given to the
/// others in theirs, and the tester, asked whether anything in it still waits for the author, lets it
/// go: the text is settled in that call, each seat having had one session.
#[test]
fn a_seat_at_work_is_given_a_remark_when_its_turn_ends_and_an_idle_one_is_woken_by_it() {
    let dir = temp_project();
    let root = dir.path().to_path_buf();
    scaffold(&root, SEATS_WORKFLOW);
    let (remark, answer) = ("What is hidden?", "builder, the frame is.");
    let known = [remark, answer];
    let (work, path) = seats_stub(&[
        ("builder", &[remark, NOTHING]),
        ("tester", &[NOTHING, answer, NOTHING]),
    ]);
    // What is on record once the critic and the lens have answered the remark, the tester's first
    // turn held all the while.
    let woken = [
        ("builder", remark),
        ("critic", NOTHING),
        ("critic", NOTHING),
        ("lens", NOTHING),
        ("lens", NOTHING),
    ];
    let (at, was_woken) = (root.clone(), as_said(&woken));
    let (seen, at_work) = std::sync::mpsc::channel();
    let held = hold_critique_seat(work.path(), "tester", move || {
        let sorted = || {
            let mut said = said_turns(&at);
            said.sort();
            said
        };
        let waited = wait_until_for(2400, || sorted() == was_woken);
        let asked = requests(&at);
        let of_the_tester = asked
            .iter()
            .filter(|r| r["id"].as_str().unwrap().contains("/seat:tester#"));
        seen.send((waited, of_the_tester.count())).unwrap();
    });
    let (out, err, ok) = critique(&root, SPEC_REL, &path, &root.join("scratch"));
    held.join()
        .expect("the tester's turn was held and released");

    assert!(ok, "the call exits 0; stderr:\n{err}");
    assert_eq!(
        at_work.recv().unwrap(),
        (true, 1),
        "the idle seats answer the remark while the tester works on, asked for nothing more"
    );
    let said = [
        &woken[..],
        &[
            ("tester", NOTHING),
            ("tester", answer),
            ("builder", NOTHING),
            ("critic", NOTHING),
            ("lens", NOTHING),
            ("tester", NOTHING),
        ],
    ]
    .concat();
    assert_eq!(
        after_turns(&out, SPEC_HASH, &said),
        Standing::settled(),
        "{out}"
    );
    assert_eq!(
        session_seats(work.path()),
        ["builder", "critic", "lens", "tester"],
        "one session a seat"
    );
    let nothing: &[&str] = &[];
    // Which of the two remarks each seat's turns were given, in turn order.
    let given: [(&str, &[&[&str]]); 4] = [
        ("critic", &[nothing, &known[..1], &known[1..]]),
        ("builder", &[nothing, &known[1..]]),
        ("tester", &[nothing, &known[..1], nothing]),
        ("lens", &[nothing, &known[..1], &known[1..]]),
    ];
    for (seat, turns) in given {
        let was_given = |turn| words_in(&critique_stub_given(work.path(), seat, turn), &known);
        let was_given: Vec<_> = (0..turns.len()).map(was_given).collect();
        assert_eq!(was_given, turns, "what each turn of {seat}'s was given");
    }

    let personas = [
        ("critic", "You are the CRITIC-PERSONA adversary.", "sonnet"),
        ("builder", "You are the BUILDER-PERSONA.", "opus"),
        ("tester", "You are the TESTER-PERSONA.", "haiku"),
        ("lens", "You are the LENS-PERSONA.", "sonnet"),
    ];
    for request in requests(&root) {
        let id = request["id"].as_str().unwrap();
        let of_the_seat = |(seat, ..): &&(&str, &str, &str)| id.contains(&format!("/seat:{seat}#"));
        let (seat, persona, model) = personas.iter().find(of_the_seat).unwrap();
        let system = request["system_prompt"].as_str().unwrap();
        assert!(system.starts_with(persona), "{seat}'s persona: {system}");
        assert_eq!(
            (&request["model"], &request["title"], &request["reviews"]),
            (&json!(model), &json!(SPEC_REL), &json!(SEATS)),
            "{id}: {seat}'s turns are asked on the model its one session was started on, each \
             naming the spec and the seats"
        );
        assert_eq!(
            request["tools"],
            json!(rigger::review::CRITIC_TOOLS),
            "{id}"
        );
    }
}

/// THE COLD READ MISSES NOTHING (spec 232): given a builder's remark recorded before the critic's first
/// turn on the text has ended, whether a call that ended left it or the builder made it while the critic
/// read, when the meeting is held, then the critic's first turn is given no word of it, the critic is
/// given it right after, in the same session, and answers it, though its cold read had nothing to add,
/// and the text is settled in that call.
#[test]
fn a_remark_recorded_before_the_critics_cold_read_ends_is_given_to_it_right_after() {
    let (remark, answer) = ("What is hidden?", "builder, the frame is.");
    let known = [remark, answer];
    // (the builder's remark, whether an ended call left it, the builder's turns in this call)
    let rows: [(&str, bool, &[&str]); 2] = [
        ("left by an ended call", true, &[NOTHING]),
        ("made while the critic reads", false, &[remark, NOTHING]),
    ];
    for (name, left_by_an_ended_call, builder) in rows {
        let dir = temp_project();
        let root = dir.path().to_path_buf();
        scaffold(&root, PAIR_WORKFLOW);
        if left_by_an_ended_call {
            let turn = SeatTurn {
                spec: SPEC_REL,
                hash: SPEC_HASH,
                seats: &["critic", "builder"],
                seat: "builder",
                attempt: 0,
            };
            seed_turn(&root, turn, remark);
        }
        let (work, path) = seats_stub(&[
            ("critic", &[NOTHING, answer, NOTHING]),
            ("builder", builder),
        ]);
        let at = root.clone();
        let held = hold_critique_seat(work.path(), "critic", move || {
            let remarked = wait_until_for(2400, || said_turns(&at).len() == 1);
            assert!(remarked, "the remark is on record while the critic reads");
        });
        let (out, err, ok) = critique(&root, SPEC_REL, &path, &root.join("scratch"));
        held.join()
            .expect("the critic's turn was held and released");

        assert!(ok, "{name}: the call exits 0; stderr:\n{err}");
        let said = [
            ("builder", remark),
            ("critic", NOTHING),
            ("critic", answer),
            ("builder", NOTHING),
            ("critic", NOTHING),
        ];
        assert_eq!(said_turns(&root), as_said(&said), "{name}: in order");
        let in_this_call = &said[usize::from(left_by_an_ended_call)..];
        assert_eq!(
            after_turns(&out, SPEC_HASH, in_this_call),
            Standing::settled(),
            "{name}:\n{out}"
        );
        assert_eq!(session_seats(work.path()), ["builder", "critic"], "{name}");
        let given = [0, 1, 2]
            .map(|turn| words_in(&critique_stub_given(work.path(), "critic", turn), &known));
        assert_eq!(
            given,
            [vec![], vec![remark], vec![]],
            "{name}: what each turn of the critic's was given"
        );
    }
}

/// EIGHT ASKS (spec 232): given two seats that answer each other with a remark every turn, when the
/// meeting is held, then each is asked eight times and no more, and the call prints the last words of
/// both and the command that closes the text, and waits; and when the author then records a decision
/// that governs the spec, each is asked again in its open session, and the text is settled in that
/// call.
#[test]
fn two_seats_that_keep_answering_are_each_asked_eight_times_and_then_the_call_waits_for_the_author()
{
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, PAIR_WORKFLOW);
    let to = |seat: &str| -> Vec<String> { (0..8).map(|n| format!("{seat}, no {n}")).collect() };
    let (to_builder, to_critic) = (to("builder"), to("critic"));
    let then_nothing = |remarks: &[String]| -> Vec<String> {
        let nothing = [NOTHING.to_string()];
        remarks.iter().chain(&nothing).cloned().collect()
    };
    let (critic, builder) = (then_nothing(&to_builder), then_nothing(&to_critic));
    let critic: Vec<&str> = critic.iter().map(String::as_str).collect();
    let builder: Vec<&str> = builder.iter().map(String::as_str).collect();
    let (work, path) = seats_stub(&[("critic", &critic), ("builder", &builder)]);
    let mut call = live_critique(root, &path, &root.join("scratch"));

    let waiting = call.waiting("");
    let eight: Vec<(&str, &str)> = critic[..8]
        .iter()
        .map(|words| ("critic", *words))
        .chain(builder[..8].iter().map(|words| ("builder", *words)))
        .collect();
    assert_eq!(
        after_turns(&waiting, SPEC_HASH, &eight),
        Standing::waiting(SPEC_REL, SPEC, &["critic", "builder"]),
        "each seat's eight turns, then what waits for the author:\n{waiting}"
    );
    assert_eq!(
        last_words(&waiting),
        [("critic", critic[7]), ("builder", builder[7])],
        "the last word of each:\n{waiting}"
    );

    emit_decision(root, &deciding("answer", "it is so"));
    let (out, err, ok) = call.ended();
    assert!(ok, "the call exits 0; stderr:\n{err}");
    let after = out.strip_prefix(&*waiting);
    let after = after.expect("the call goes on from what it printed");
    assert_eq!(
        after_turns(
            after,
            SPEC_HASH,
            &[("critic", NOTHING), ("builder", NOTHING)]
        ),
        Standing::settled(),
        "the decision has each asked again:\n{after}"
    );
    assert_eq!(said_turns(root).len(), 18, "nine turns a seat");
    assert_eq!(
        session_seats(work.path()),
        ["builder", "critic"],
        "each is asked again in its open session"
    );
}

/// WHAT A SEAT IS HANDED (spec 229): given a meeting settled on one text, an author who then decides
/// and answers and changes the text, when the meeting on the new text is held, then every seat is
/// handed the author's decisions on the spec, the question and the answer that stands, in the order
/// they were recorded, among the turns made on the earlier text; a spawn's decision and one on another
/// spec reach none; and the critic reads the new text cold, handed no turn of any seat, though it had
/// spoken on the earlier text.
#[test]
fn an_edited_text_is_read_cold_by_the_critic_and_with_the_whole_meeting_by_every_other_seat() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    init_event_log(root);
    let scratch = root.join("scratch");
    let governing = |id: &str, spec: &str| json!({"id": id, "summary": id, "governs": [spec]});
    let (ruled, later) = ("the frame stays", "the frame goes");
    let (asked, answer) = ("reads two ways", "read it the second way");
    emit_decision(root, &governing(ruled, SPEC_REL));
    let elsewhere = "decided elsewhere";
    emit_decision(root, &governing(elsewhere, "specs/other.md"));
    let by_a_spawn = "decided by a spawn";
    let spawned = governing(by_a_spawn, SPEC_REL).to_string();
    run_rigger_ok(
        root,
        &[
            "emit",
            "--spawn",
            "u1/implementer#0",
            "DecisionMade",
            &spawned,
        ],
    );

    // The critic remarks, and the builder answers it: the second is recorded after the first.
    let (first, second) = ("What is hidden?", "critic, what is framed.");
    let (_work, path) = seats_stub(&[
        ("critic", &[first, NOTHING]),
        ("builder", &[NOTHING, second, NOTHING]),
    ]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &scratch);
    assert!(ok, "the first text's meeting is held; stderr:\n{err}");
    let (_turns, stands) = Standing::read(&out, &verb_head(SPEC_HASH), &SEATS);
    assert_eq!(stands, Standing::settled(), "{out}");

    let mut question = asking_about("q-1", SPEC_REL);
    question["question"]["quote"] = json!(asked);
    emit_decision(root, &question);
    emit_decision(root, &governing(later, SPEC_REL));
    emit_decision(root, &answering("a-1", "q-1", answer));
    let edited = SPEC.replace("The widget renders.", "The widget renders twice.");
    std::fs::write(root.join(SPEC_REL), &edited).unwrap();
    let (_work, path) = seats_stub(&[("critic", &[REMARK, NOTHING])]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &scratch);
    assert!(ok, "the edited text's meeting is held; stderr:\n{err}");
    let hash = critique_hash(&edited);
    let others = ["builder", "tester", "lens"].map(|seat| (seat, NOTHING));
    let said = [
        &[("critic", REMARK), ("critic", NOTHING)][..],
        &others,
        &others,
    ]
    .concat();
    assert_eq!(
        after_turns(&out, &hash, &said),
        Standing::settled(),
        "every seat has a turn on the new text, and one more on the critic's remark:\n{out}"
    );

    let known = [
        ruled, later, asked, answer, elsewhere, by_a_spawn, first, second, REMARK,
    ];
    // A question stands where it was asked, opening with the answer that stands.
    let cold = vec![ruled, answer, asked, later];
    let after_the_meeting = vec![ruled, first, second, answer, asked, later];
    assert_eq!(
        first_turns_handed(root, SPEC, &known),
        vec![vec![ruled]; SEATS.len()],
        "the first text's meeting"
    );
    assert_eq!(
        first_turns_handed(root, &edited, &known),
        [
            cold,
            after_the_meeting.clone(),
            after_the_meeting.clone(),
            after_the_meeting
        ],
        "the edited text's meeting"
    );
}

/// THE REQUEST IS IN THE ROOM (spec 232): given an author who records an answer and then the request a
/// spec is written for, when `rigger critique` is called, then every seat's first turn, the critic's
/// cold read included, is handed the requester's words ahead of the answer recorded before them; and
/// given no request on record, the same meeting is held and the call says so in one line more.
#[test]
fn every_seat_has_the_request_apart_from_the_other_decisions_and_a_call_with_none_says_so() {
    let (answer, request) = ("the frame stays", "hide the widget on Sundays");
    // The lines a call on a project whose author recorded `decisions` says of the spec beside the
    // turns, and which of the author's words each seat was handed.
    let held = |decisions: &[Value]| -> (usize, Vec<Vec<&str>>) {
        let dir = temp_project();
        let root = dir.path();
        scaffold(root, SEATS_WORKFLOW);
        init_event_log(root);
        for decision in decisions {
            emit_decision(root, decision);
        }
        let (_work, path) = stub(&[NOTHING]);
        let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));
        assert!(ok, "the meeting is held; stderr:\n{err}");
        let turns = SEATS.map(|seat| (seat, NOTHING));
        assert_eq!(after_turns(&out, SPEC_HASH, &turns), Standing::settled());
        let requests = requests(root);
        let prompts = requests.iter().map(|r| r["prompt"].as_str().unwrap());
        let handed = prompts.map(|prompt| handed(prompt, SPEC, &[answer, request]));
        let said = err.lines().filter(|l| l.starts_with(&verb_head(SPEC_HASH)));
        (said.count(), handed.collect())
    };
    let answered = json!({"id": "d-1", "summary": answer, "governs": [SPEC_REL]});
    let asked = json!({"id": "r-1", "summary": "the request", "governs": [SPEC_REL],
        "request": request});

    let one_a_seat = SEATS.len();
    assert_eq!(
        held(&[answered.clone(), asked]),
        (one_a_seat, vec![vec![request, answer]; one_a_seat]),
        "with a request on record"
    );
    assert_eq!(
        held(&[answered]),
        (one_a_seat + 1, vec![vec![answer]; one_a_seat]),
        "with none"
    );
}

/// A REQUEST RECORDED WHILE THE MEETING GOES ON (spec 232): given a meeting begun with no request on
/// record, when its author records one while the seats speak, then each seat is given it in its open
/// session once its turn has ended, and has a turn more; and when the author then replaces that
/// request and edits the text, the next call no longer says that none is on record, and hands every
/// seat, the critic's cold read of the new text included, the later request ahead of the author's
/// decisions, the replaced one last among them.
#[test]
fn a_request_recorded_or_replaced_during_a_meeting_reaches_every_seat_started_after_it() {
    let dir = temp_project();
    let root = dir.path().to_path_buf();
    scaffold(&root, SEATS_WORKFLOW);
    init_event_log(&root);
    let scratch = root.join("scratch");
    let (answer, first, second) = (
        "the frame stays",
        "hide the widget on Sundays",
        "hide the widget on Mondays",
    );
    let known = [answer, first, second];
    let request = |id: &str, words: &str, old: &str| {
        json!({"id": id, "summary": "the request", "governs": [SPEC_REL], "request": words,
            "supersedes": old})
    };
    emit_decision(
        &root,
        &json!({"id": "d-1", "summary": answer, "governs": [SPEC_REL]}),
    );
    // How many lines a call says of the text of `hash` beside its turns.
    let said = |err: &str, hash: &str| {
        let head = verb_head(hash);
        err.lines().filter(|l| l.starts_with(&head)).count()
    };
    let turns = SEATS.map(|seat| (seat, NOTHING));

    let (work, path) = stub(&[NOTHING]);
    let (author, asked) = (root.clone(), request("r-1", first, ""));
    let held = hold_critique_stub(work.path(), move || emit_decision(&author, &asked));
    let (out, err, ok) = critique(&root, SPEC_REL, &path, &scratch);
    held.join().expect("the turn was held and released");
    assert!(ok, "the meeting is held; stderr:\n{err}");
    assert_eq!(
        after_turns(&out, SPEC_HASH, &[turns, turns].concat()),
        Standing::settled(),
        "every seat was started before the request, and has a turn more on it:\n{out}"
    );
    assert_eq!(
        said(&err, SPEC_HASH),
        2 * SEATS.len() + 1,
        "none was on record when the call began:\n{err}"
    );
    assert_eq!(
        first_turns_handed(&root, SPEC, &known),
        vec![vec![answer]; SEATS.len()],
        "no request was on record when the seats were started"
    );
    let given_next = SEATS.map(|seat| critique_stub_given(work.path(), seat, 1));
    let given_next: Vec<_> = given_next.iter().map(|g| words_in(g, &known)).collect();
    assert_eq!(
        given_next,
        vec![vec![first]; SEATS.len()],
        "the request recorded while the seats spoke"
    );

    emit_decision(&root, &request("r-2", second, "r-1"));
    let edited = SPEC.replace("The widget renders.", "The widget renders twice.");
    std::fs::write(root.join(SPEC_REL), &edited).unwrap();
    let hash = critique_hash(&edited);
    let (out, err, ok) = critique(&root, SPEC_REL, &path, &scratch);
    assert!(ok, "the edited text's meeting is held; stderr:\n{err}");
    assert_eq!(after_turns(&out, &hash, &turns), Standing::settled());
    assert_eq!(said(&err, &hash), SEATS.len(), "one is on record:\n{err}");
    assert_eq!(
        first_turns_handed(&root, &edited, &known),
        vec![vec![second, answer, first]; SEATS.len()],
        "the request that replaced it, on the edited text"
    );
}

/// CLOSED BY THE AUTHOR (specs 229 and 232): given a call that waits for its author, every seat
/// having had a turn on the text, when the author's decision has called the seats back and, while they
/// speak, the author runs the close command as the call printed it, then the call ends there: no turn
/// under way is recorded, and the call says the author closed the text and which seats owed a turn
/// then; and the next call starts nothing and says so too, whatever the author decides since.
#[test]
fn a_close_recorded_while_a_seat_speaks_ends_the_call_with_no_turn_of_that_seat() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    let scratch = root.join("scratch");
    let (work, path) = seats_stub(&[("builder", &[ASKS_THE_AUTHOR])]);
    let mut call = live_critique(root, &path, &scratch);
    let waiting = call.waiting("");
    let asks = |seat| {
        if seat == "builder" {
            ASKS_THE_AUTHOR
        } else {
            NOTHING
        }
    };
    let all = SEATS.map(|seat| (seat, asks(seat)));
    assert_eq!(
        after_turns(&waiting, SPEC_HASH, &all),
        Standing::waiting(SPEC_REL, SPEC, &["builder"]),
        "{waiting}"
    );

    let hold = hold_critique_turns(work.path(), None);
    emit_decision(root, &deciding("answer", "it is so"));
    hold.await_held();
    close_as_printed(root, &waiting);
    let (out, err, ok) = call.ended();
    hold.release();
    assert!(ok, "the call exits 0; stderr:\n{err}");
    let after = out.strip_prefix(&*waiting);
    let after = after.expect("the call goes on from what it printed");
    assert_eq!(
        after_turns(after, SPEC_HASH, &[]),
        Standing::closed(&SEATS),
        "{after}"
    );
    let (mut said, mut first_turns) = (said_turns(root), as_said(&all));
    said.sort();
    first_turns.sort();
    assert_eq!(
        said, first_turns,
        "no turn under way at the close is recorded"
    );

    let later = json!({"id": "later", "summary": "a word more", "governs": [SPEC_REL]});
    emit_decision(root, &later);
    let (again, err, ok) = critique(root, SPEC_REL, &path, &scratch);
    assert!(ok, "a call on a closed text exits 0; stderr:\n{err}");
    assert_eq!(
        critique_stub_spawns(work.path()),
        SEATS.len(),
        "a closed text starts nothing"
    );
    assert_eq!(
        after_turns(&again, SPEC_HASH, &[]),
        Standing::closed(&SEATS),
        "{again}"
    );
}

/// EACH QUESTION WAITS UNTIL ITS SEAT LETS IT GO (spec 232): given two seats that each address the
/// author while the two others hold an exchange that ends, when the room is quiet, then the call prints
/// both questions and waits; and when the author's decision has every seat asked again and one of the
/// two has nothing to add, then the call prints the other's question alone and waits, until that one is
/// let go too and the text is settled, each seat having had one session.
#[test]
fn the_call_prints_the_question_of_each_seat_until_that_seat_lets_it_go() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    let (frame, widget) = (
        "For the author: which frame?",
        "For the author: which widget?",
    );
    let (asked, answer) = ("critic, what is hidden?", "tester, the frame is.");
    let (work, path) = seats_stub(&[
        ("critic", &[NOTHING, answer, NOTHING]),
        ("builder", &[frame]),
        ("tester", &[asked, NOTHING]),
        ("lens", &[widget]),
    ]);
    let mut call = live_critique(root, &path, &root.join("scratch"));
    let stands_and_words = |printed: &str| {
        let (_turns, stands) = Standing::read(printed, &verb_head(SPEC_HASH), &SEATS);
        let words = last_words(printed).into_iter();
        let words = words.map(|(seat, words)| (seat.to_string(), words.to_string()));
        (stands, words.collect::<Vec<_>>())
    };

    let both = call.waiting("");
    let of_both = as_said(&[("builder", frame), ("lens", widget)]);
    let waits = Standing::waiting(SPEC_REL, SPEC, &["builder", "lens"]);
    assert_eq!(stands_and_words(&both), (waits, of_both), "{both}");
    let mut exchange = said_turns(root);
    exchange.retain(|(seat, _)| seat == "critic" || seat == "tester");
    exchange[..2].sort();
    let held = [
        ("critic", NOTHING),
        ("tester", asked),
        ("critic", answer),
        ("tester", NOTHING),
        ("critic", NOTHING),
    ];
    assert_eq!(exchange, as_said(&held), "the exchange has ended");

    critique_stub_seat(work.path(), "builder", &[NOTHING]);
    emit_decision(root, &deciding("d-1", "the outer frame"));
    let one = call.waiting(&both);
    let since = &one[both.len()..];
    let waits = Standing::waiting(SPEC_REL, SPEC, &["lens"]);
    let of_the_lens = as_said(&[("lens", widget)]);
    assert_eq!(stands_and_words(since), (waits, of_the_lens), "{since}");

    critique_stub_seat(work.path(), "lens", &[NOTHING]);
    emit_decision(root, &deciding("d-2", "the inner widget"));
    let (out, err, ok) = call.ended();
    assert!(ok, "the call exits 0; stderr:\n{err}");
    let after = out.strip_prefix(&*one);
    let after = after.expect("the call goes on from what it printed");
    assert_eq!(
        after_turns(after, SPEC_HASH, &SEATS.map(|seat| (seat, NOTHING))),
        Standing::settled(),
        "{after}"
    );
    assert_eq!(
        session_seats(work.path()),
        ["builder", "critic", "lens", "tester"],
        "each seat answers in the session it had"
    );
}

/// A DECISION RECORDED WHILE THE SEATS WORK (spec 232): given four seats at work on their first turns,
/// the critic on its cold read, when the author records a decision that governs the spec, then no turn
/// under way is given it and each seat is once its turn has ended, in the same session, and the text is
/// settled in that call.
#[test]
fn a_decision_recorded_while_the_seats_work_is_given_to_each_once_its_turn_has_ended() {
    let dir = temp_project();
    let root = dir.path().to_path_buf();
    scaffold(&root, SEATS_WORKFLOW);
    let ruled = "the frame stays";
    let (work, path) = stub(&[NOTHING]);
    let author = root.clone();
    let held = hold_critique_stub(work.path(), move || {
        emit_decision(&author, &deciding("d-1", ruled))
    });
    let (out, err, ok) = critique(&root, SPEC_REL, &path, &root.join("scratch"));
    held.join().expect("the turns were held and released");

    assert!(ok, "the call exits 0; stderr:\n{err}");
    let a_turn_each = SEATS.map(|seat| (seat, NOTHING));
    assert_eq!(
        after_turns(&out, SPEC_HASH, &[a_turn_each, a_turn_each].concat()),
        Standing::settled(),
        "each seat has one turn more, on the decision:\n{out}"
    );
    for seat in SEATS {
        let given =
            [0, 1].map(|turn| words_in(&critique_stub_given(work.path(), seat, turn), &[ruled]));
        assert_eq!(
            given,
            [vec![], vec![ruled]],
            "what each turn of {seat}'s was given"
        );
    }
    assert_eq!(
        session_seats(work.path()),
        ["builder", "critic", "lens", "tester"],
        "one session a seat"
    );
}

/// Each turn said on the text of `hash` in the meeting of [`SPEC_REL`] under `root`, as
/// `(seat, words)`, sorted.
fn said_on(root: &Path, hash: &str) -> Vec<(String, String)> {
    let said = turns(&critique_events(root), SPEC_REL, root).said;
    let on_it = said.into_iter().filter(|turn| turn.hash == hash);
    let mut on_it: Vec<_> = on_it.map(|turn| (turn.seat, turn.words)).collect();
    on_it.sort();
    on_it
}

/// THE AUTHOR CHANGES THE TEXT (spec 232): given a call that waits for its author, when a decision has
/// every seat asked again and the author, the builder still at work on that turn, edits the file and
/// records a decision that governs the spec, then the seats that are idle are given that decision and the
/// new text whole, each open one in the session it has, the critic reading it cold in a new one, handed
/// no seat's words; the builder's turn ends on the text it was asked on, and only then is it given the new
/// one, in its session; and the new text is settled in that call, every record of a turn naming the
/// critique of the text it was made on.
#[test]
fn an_edited_text_is_taken_with_the_authors_decision_and_settled_in_the_same_call() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    let (first, second) = ("it renders once", "it renders twice");
    let at_work = "critic, what renders?";
    let (work, path) = seats_stub(&[("builder", &[ASKS_THE_AUTHOR, at_work, NOTHING])]);
    let mut call = live_critique(root, &path, &root.join("scratch"));
    let waiting = call.waiting("");

    let hold = hold_critique_turns(work.path(), Some("builder"));
    emit_decision(root, &deciding("d-1", first));
    hold.await_held();
    let edited = SPEC.replace("The widget renders.", "The widget renders twice.");
    let hash = edit_spec(root, &edited);
    emit_decision(root, &deciding("d-2", second));
    let others = [("critic", NOTHING), ("lens", NOTHING), ("tester", NOTHING)];
    let read = wait_until_for(2400, || said_on(root, &hash) == as_said(&others));
    assert!(
        read,
        "the idle seats have a turn on the new text while the builder works"
    );
    let of_the_builder = |request: &Value| {
        let id = request["id"].as_str().unwrap();
        id == turn_spawn_id(&hash, "builder", 0)
    };
    assert!(
        !requests(root).iter().any(of_the_builder),
        "a seat at work is asked nothing"
    );
    hold.release();
    let (out, err, ok) = call.ended();

    assert!(ok, "the call exits 0; stderr:\n{err}");
    let after = out.strip_prefix(&*waiting);
    let after = after.expect("the call goes on from what it printed");
    let nothing = SEATS.map(|seat| (seat, NOTHING));
    let on_the_old = [&others[..], &[("builder", at_work)]].concat();
    assert_eq!(
        after_turns(after, &hash, &[&on_the_old[..], &nothing].concat()),
        Standing::settled(),
        "the new text is settled:\n{after}"
    );
    let mut old = [&others[..], &on_the_old, &[("builder", ASKS_THE_AUTHOR)]].concat();
    old.sort_unstable();
    assert_eq!(said_on(root, SPEC_HASH), as_said(&old), "the old text");
    let mut new = nothing;
    new.sort_unstable();
    assert_eq!(said_on(root, &hash), as_said(&new), "the new text");
    assert_eq!(
        session_seats(work.path()),
        ["builder", "critic", "critic", "lens", "tester"],
        "the critic alone has a new session"
    );
    assert_eq!(
        err.matches("a new one is handed the record").count(),
        0,
        "no session had ended by itself:\n{err}"
    );

    // What each seat was asked with on the new text, which ends it whole. Each was given the first
    // decision on the old text; the critic's cold read is handed it again and no seat's words.
    let known = [ASKS_THE_AUTHOR, at_work, first, second];
    let asked = requests(root);
    let of_the_new = asked
        .iter()
        .filter(|r| r["unit"] == json!(critique_unit(&hash)));
    let mut given: Vec<(&str, Vec<&str>)> = of_the_new
        .map(|r| {
            let (_, seat) = r["id"].as_str().unwrap().split_once("/seat:").unwrap();
            let prompt = r["prompt"].as_str().unwrap();
            (
                seat.split('#').next().unwrap(),
                handed(prompt, &edited, &known),
            )
        })
        .collect();
    given.sort_unstable();
    given.dedup();
    assert_eq!(
        given,
        [
            ("builder", vec![second]),
            ("critic", vec![first, second]),
            ("lens", vec![second]),
            ("tester", vec![second]),
        ],
        "what each seat was handed with the new text"
    );

    for event in critique_events(root) {
        let data: Value = serde_json::from_slice(&event.data).unwrap();
        let (critique, _) = data["id"].as_str().unwrap().split_once('/').unwrap();
        assert_eq!(stamps(&event)[0], Some(critique), "{data}");
    }
}

/// THE TEXT CHANGES UNDER THE CRITIC'S COLD READ, AND IS THEN PUT BACK (spec 232): given a critic still at
/// its cold read of a text the other seats have spoken on, when the author edits the file and records a
/// decision that governs the spec, then that read ends on the text it was asked on and the critic reads
/// the new one cold in a new session, handed not even its own earlier words; and when the author, asked a
/// question on the new text, puts the first one back with a decision, then each seat has a turn on that
/// one in the session it has, the critic given there what its cold read was not, and it is settled in
/// that call.
#[test]
fn a_cold_read_under_way_ends_on_its_text_and_a_text_put_back_is_settled_by_the_sessions_open() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    let (first, second) = ("it renders twice", "it renders once after all");
    let at_work = "builder, what renders?";
    let (work, path) = seats_stub(&[
        ("critic", &[at_work, NOTHING]),
        ("builder", &[NOTHING, ASKS_THE_AUTHOR, NOTHING]),
    ]);
    let hold = hold_critique_turns(work.path(), Some("critic"));
    let mut call = live_critique(root, &path, &root.join("scratch"));
    hold.await_held();
    let others = ["builder", "lens", "tester"].map(|seat| (seat, NOTHING));
    let spoke = wait_until_for(2400, || said_on(root, SPEC_HASH) == as_said(&others));
    assert!(spoke, "the others do not wait for the cold read");

    let edited = SPEC.replace("The widget renders.", "The widget renders twice.");
    let hash = edit_spec(root, &edited);
    emit_decision(root, &deciding("d-1", first));
    let on_the_new = [
        ("builder", ASKS_THE_AUTHOR),
        ("lens", NOTHING),
        ("tester", NOTHING),
    ];
    let spoke = wait_until_for(2400, || said_on(root, &hash) == as_said(&on_the_new));
    assert!(
        spoke,
        "the idle seats have a turn on the new text while the critic reads the old"
    );
    assert_eq!(
        session_seats(work.path()),
        ["builder", "critic", "lens", "tester"],
        "the critic is not started on the new text while it reads the old"
    );
    hold.release();
    let waiting = call.waiting("");
    let cold = [("critic", at_work), ("critic", NOTHING)];
    assert_eq!(
        after_turns(&waiting, &hash, &[&others[..], &on_the_new, &cold].concat()),
        Standing::waiting(SPEC_REL, &edited, &["builder"]),
        "{waiting}"
    );
    let mut old = [&others[..], &cold[..1]].concat();
    old.sort_unstable();
    assert_eq!(said_on(root, SPEC_HASH), as_said(&old), "the old text");

    assert_eq!(edit_spec(root, SPEC), SPEC_HASH);
    emit_decision(root, &deciding("d-2", second));
    let (out, err, ok) = call.ended();
    assert!(ok, "the call exits 0; stderr:\n{err}");
    let after = out.strip_prefix(&*waiting);
    let after = after.expect("the call goes on from what it printed");
    assert_eq!(
        after_turns(after, SPEC_HASH, &SEATS.map(|seat| (seat, NOTHING))),
        Standing::settled(),
        "each seat has one turn more, on the text put back:\n{after}"
    );
    assert_eq!(
        session_seats(work.path()),
        ["builder", "critic", "critic", "lens", "tester"],
        "the critic alone has a new session, for the text it had not read"
    );

    // What each later turn was asked with ahead of the text, which ends its message whole.
    let known = [ASKS_THE_AUTHOR, at_work, first, second];
    let rows = [
        ("critic", 0, &*edited, vec![first]),
        ("critic", 1, SPEC, vec![ASKS_THE_AUTHOR, at_work, second]),
        ("builder", 0, &*edited, vec![first]),
        ("builder", 1, SPEC, vec![at_work, second]),
    ];
    let asked = requests(root);
    for (seat, attempt, text, expected) in rows {
        let turn = turn_spawn_id(&critique_hash(text), seat, attempt);
        let request = asked.iter().rfind(|r| r["id"] == json!(turn));
        let prompt = request.unwrap()["prompt"].as_str().unwrap();
        assert_eq!(handed(prompt, text, &known), expected, "{turn}");
    }
}

/// Have the decision `payload` land under `root` as another process's, recorded as the last decision
/// before it was, right behind the next request the log takes.
fn lands_behind_the_next_request(root: &Path, payload: &Value) {
    rigger_db(root, "events.db")
        .execute_batch(&format!(
            "CREATE TRIGGER lands_behind AFTER INSERT ON events
             WHEN NEW.type = 'SpawnRequested'
                 AND NOT EXISTS (SELECT 1 FROM events WHERE id = 'lands-behind')
             BEGIN
                 INSERT INTO events
                     (stream, type, id, data, meta, valid_from, recorded_at, revision)
                 SELECT stream, type, 'lands-behind', CAST('{payload}' AS BLOB), meta,
                     NEW.valid_from, NEW.recorded_at,
                     (SELECT MAX(revision) + 1 FROM events WHERE stream = last.stream)
                 FROM events last WHERE type = 'DecisionMade' ORDER BY position DESC LIMIT 1;
             END;"
        ))
        .unwrap();
}

/// A DECISION THAT LANDS AS THE SEATS ARE ASKED (spec 232): given a text edited while the call waits for
/// its author, when a question about the spec, which is no decision that governs it, calls the seats
/// back, and the author's decision lands right behind the first request recorded for that, then no seat
/// has a turn more on the text the author replaced, and the new one is settled in that call.
#[test]
fn no_seat_is_asked_on_the_replaced_text_once_the_authors_decision_has_landed() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    let (_work, path) = seats_stub(&[("builder", &[ASKS_THE_AUTHOR, NOTHING])]);
    let mut call = live_critique(root, &path, &root.join("scratch"));
    let waiting = call.waiting("");

    let edited = SPEC.replace("The widget renders.", "The widget renders twice.");
    let hash = edit_spec(root, &edited);
    lands_behind_the_next_request(root, &deciding("d-1", "it renders twice"));
    emit_decision(root, &asking_about("q-1", SPEC_REL));
    let (out, err, ok) = call.ended();

    assert!(ok, "the call exits 0; stderr:\n{err}");
    let after = out.strip_prefix(&*waiting);
    let after = after.expect("the call goes on from what it printed");
    let nothing = SEATS.map(|seat| (seat, NOTHING));
    assert_eq!(
        after_turns(after, &hash, &nothing),
        Standing::settled(),
        "each seat has one turn more, on the new text:\n{after}"
    );
    let mut first = nothing.map(|(seat, words)| match seat {
        "builder" => (seat, ASKS_THE_AUTHOR),
        _ => (seat, words),
    });
    first.sort_unstable();
    assert_eq!(said_on(root, SPEC_HASH), as_said(&first), "the old text");
}

/// A DECISION THAT LANDS AS THE FIRST SEATS ARE ASKED (spec 232): given a text no seat has spoken on, when
/// a decision that governs the spec lands right behind the first request of a call, then every seat's
/// one turn is given it, and the call, which has had no quiet room, never says it waits for the author.
#[test]
fn a_decision_that_lands_as_the_first_seats_are_asked_is_in_the_turn_of_each() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    init_event_log(root);
    let (before, behind) = ("the frame stays", "the frame goes");
    emit_decision(root, &deciding("d-1", before));
    lands_behind_the_next_request(root, &deciding("d-2", behind));
    let (work, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));

    assert!(ok, "the call exits 0; stderr:\n{err}");
    assert_eq!(
        after_turns(&out, SPEC_HASH, &SEATS.map(|seat| (seat, NOTHING))),
        Standing::settled(),
        "{out}"
    );
    for seat in SEATS {
        let given = critique_stub_given(work.path(), seat, 0);
        let given = words_in(&given, &[before, behind]);
        assert_eq!(given, [before, behind], "what {seat} was given");
    }
}

/// Record the decision `payload` under `root` as its author does, and do `next` right after it, before a
/// call under way can read that decision: until then the log holds it on a stream of its own.
fn decide_and_before_it_is_read(root: &Path, payload: &Value, next: impl FnOnce()) {
    let log = rigger_db(root, "events.db");
    log.execute_batch(
        "CREATE TRIGGER held_back AFTER INSERT ON events WHEN NEW.type = 'DecisionMade'
         BEGIN
             UPDATE events SET stream = 'held-back:' || NEW.stream WHERE position = NEW.position;
         END;",
    )
    .unwrap();
    emit_decision(root, payload);
    next();
    let shown = "UPDATE events SET stream = substr(stream, length('held-back:') + 1)
                 WHERE stream LIKE 'held-back:%'";
    log.execute_batch("DROP TRIGGER held_back").unwrap();
    assert_eq!(log.execute(shown, []).unwrap(), 1, "the decision held back");
}

/// A TEXT SAVED AFTER A DECISION IS NOT THE ONE IT CAME WITH (spec 232): given a call that waits for its
/// author, when the author records a decision that governs the spec, and the file holds an edited text
/// right after it, saved there or written before the decision and only then moved there, and no decision
/// follows, then every seat is given the decision in the session it has, on the text it had, no seat is
/// asked on the edited one, the call says that text waits for the next decision, and it ends on the text
/// its seats spoke on, saying the file holds another.
#[test]
fn a_text_saved_after_the_authors_decision_is_not_the_one_it_came_with() {
    let ruled = "the frame stays";
    let edited = SPEC.replace("The widget renders.", "The widget ren");
    let hash = critique_hash(&edited);
    for (name, is_moved) in [("saved there", false), ("moved there", true)] {
        let dir = temp_project();
        let root = dir.path();
        scaffold(root, SEATS_WORKFLOW);
        let draft = root.join("draft.md");
        std::fs::write(&draft, &edited).unwrap();
        let (work, path) = seats_stub(&[("builder", &[ASKS_THE_AUTHOR, NOTHING])]);
        let mut call = live_critique(root, &path, &root.join("scratch"));
        let waiting = call.waiting("");
        decide_and_before_it_is_read(root, &deciding("d-1", ruled), || {
            if is_moved {
                std::fs::rename(&draft, root.join(SPEC_REL)).unwrap();
            } else {
                edit_spec(root, &edited);
            }
        });
        let (out, err, ok) = call.ended();

        assert!(ok, "{name}: the call exits 0; stderr:\n{err}");
        let after = out.strip_prefix(&*waiting);
        let after = after.expect("the call goes on from what it printed");
        assert_eq!(
            after_turns(after, SPEC_HASH, &SEATS.map(|seat| (seat, NOTHING))),
            Standing::settled(),
            "{name}: each seat has one turn more, on the text it had:\n{after}"
        );
        for seat in SEATS {
            let given = critique_stub_given(work.path(), seat, 1);
            assert_eq!(words_in(&given, &[ruled]), [ruled], "{name}: {seat}");
        }
        assert_eq!(
            session_seats(work.path()),
            ["builder", "critic", "lens", "tester"],
            "{name}: one session a seat"
        );
        let of_the_edited = json!(critique_unit(&hash));
        let asked = requests(root);
        let asked = asked.iter().filter(|r| r["unit"] == of_the_edited);
        assert_eq!(asked.count(), 0, "{name}: no seat is asked on that text");
        assert_eq!(left_for_the_next(&err), 1, "{name}: said once:\n{err}");
        let of_the_file = after.lines().filter(|l| l.starts_with(&verb_head(&hash)));
        let of_the_file: Vec<bool> = of_the_file
            .map(|line| line.contains("no seat has spoken on it"))
            .collect();
        assert_eq!(of_the_file, [true], "{name}:\n{after}");
    }
}

/// How often a call that wrote `err` said of [`SPEC_REL`], open on [`SPEC`], that its file was saved after
/// the author's decision and waits for the next.
fn left_for_the_next(err: &str) -> usize {
    let of_the_text = verb_head(SPEC_HASH);
    let lines = err.lines().filter(|line| line.starts_with(&of_the_text));
    lines
        .filter(|line| line.contains("saved after the author's decision"))
        .count()
}

/// THE NEXT DECISION BRINGS IT IN (spec 232): given a text saved after a decision, which the open call has
/// left alone, when the author records another decision that governs the spec, the file as it was, then
/// the call takes that text and settles it.
#[test]
fn a_text_left_alone_for_a_decision_before_it_is_taken_with_the_next_one() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    let edited = SPEC.replace("The widget renders.", "The widget renders twice.");
    let hash = critique_hash(&edited);
    let (_work, path) = seats_stub(&[("builder", &[ASKS_THE_AUTHOR, ASKS_THE_AUTHOR, NOTHING])]);
    let mut call = live_critique(root, &path, &root.join("scratch"));
    let waiting = call.waiting("");
    decide_and_before_it_is_read(root, &deciding("d-1", "the frame stays"), || {
        edit_spec(root, &edited);
    });
    let left = call.waiting(&waiting);
    assert_eq!(said_on(root, &hash), [], "the text is left alone:\n{left}");

    emit_decision(root, &deciding("d-2", "it renders twice"));
    let (out, err, ok) = call.ended();
    assert!(ok, "the call exits 0; stderr:\n{err}");
    let after = out.strip_prefix(&*left);
    let after = after.expect("the call goes on from what it printed");
    assert_eq!(
        after_turns(after, &hash, &SEATS.map(|seat| (seat, NOTHING))),
        Standing::settled(),
        "the text is settled:\n{after}"
    );
    assert_eq!(
        left_for_the_next(&err),
        1,
        "said for the first alone:\n{err}"
    );
}

/// AN EDIT WITH NO DECISION AFTER IT CHANGES NOTHING IN THE ROOM (spec 232): given a text edited while the
/// call holds the meeting on the one before, when no decision governing the spec follows, then no seat is
/// asked on the edited text, and the call ends on the text its seats spoke on, settled by them or closed
/// by the command the call printed, and says beside that that the file holds another, and whether no
/// seat has spoken on it; and a call whose text nobody edited says nothing of one.
#[test]
fn an_edit_with_no_decision_after_it_is_not_taken_and_the_call_says_what_the_file_holds() {
    let edited = SPEC.replace("The widget renders.", "The widget renders twice.");
    let hash = critique_hash(&edited);
    // (the case, whether the author edits the text, whether a seat spoke on the edited text in an
    // earlier call, whether the author then closes the text)
    let rows = [
        ("settled, nothing edited", false, false, false),
        ("settled once the text was edited", true, false, false),
        ("closed once the text was edited", true, false, true),
        (
            "closed once a text a seat had spoken on was back",
            true,
            true,
            true,
        ),
    ];
    for (name, is_edited, is_spoken_on, is_closed) in rows {
        let dir = temp_project();
        let root = dir.path();
        scaffold(root, PAIR_WORKFLOW);
        if is_spoken_on {
            let turn = SeatTurn {
                spec: SPEC_REL,
                hash: &hash,
                seats: &["critic", "builder"],
                seat: "builder",
                attempt: 0,
            };
            seed_turn(root, turn, NOTHING);
        }
        let asks = if is_closed { ASKS_THE_AUTHOR } else { NOTHING };
        let (work, path) = seats_stub(&[("builder", &[asks])]);
        // The critic is at work as the text is edited, so the call goes on after it.
        let hold = hold_critique_turns(work.path(), Some("critic"));
        let mut call = live_critique(root, &path, &root.join("scratch"));
        hold.await_held();
        if is_edited {
            edit_spec(root, &edited);
        }
        hold.release();
        let waited = if is_closed {
            let waiting = call.waiting("");
            close_as_printed(root, &waiting);
            waiting
        } else {
            String::new()
        };
        let (out, err, ok) = call.ended();

        assert!(ok, "{name}: the call exits 0; stderr:\n{err}");
        let after = out.strip_prefix(&*waited);
        let after = after.expect("the call goes on from what it printed");
        let turns = [("builder", asks), ("critic", NOTHING)];
        let (turns, stands) = if is_closed {
            (&[][..], Standing::closed(&["builder"]))
        } else {
            (&turns[..], Standing::settled())
        };
        assert_eq!(
            after_turns(after, SPEC_HASH, turns),
            stands,
            "{name}:\n{out}"
        );
        let of_the_edited = json!(critique_unit(&hash));
        let asked = requests(root);
        let asked = asked.iter().filter(|r| r["unit"] == of_the_edited);
        assert_eq!(
            asked.count(),
            usize::from(is_spoken_on),
            "{name}: no seat is asked on the edited text"
        );
        let of_the_file = after.lines().filter(|l| l.starts_with(&verb_head(&hash)));
        let of_the_file: Vec<bool> = of_the_file
            .map(|line| line.contains("no seat has spoken on it"))
            .collect();
        let expected = if is_edited {
            vec![!is_spoken_on]
        } else {
            vec![]
        };
        assert_eq!(of_the_file, expected, "{name}:\n{after}");
    }
}

/// A TEXT NO MEETING CAN BE HELD ON (spec 232): given a call that waits for its author, when the author
/// leaves the file with no criterion and records a decision, then the seats are given the decision on the
/// text they had, the call says why the file's is not taken, and waits again; and when the author mends
/// the text and decides again, then that text is taken and settled in the same call.
#[test]
fn a_text_that_cannot_be_critiqued_is_not_taken_and_the_room_stays_on_the_one_it_had() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, PAIR_WORKFLOW);
    let (work, path) = seats_stub(&[("builder", &[ASKS_THE_AUTHOR])]);
    let mut call = live_critique(root, &path, &root.join("scratch"));
    let waiting = call.waiting("");

    let bare = edit_spec(root, "# 9 - A demo spec\n\nThe widget renders.\n");
    emit_decision(root, &deciding("d-1", "it renders"));
    let again = call.waiting(&waiting);
    let since = &again[waiting.len()..];
    assert_eq!(
        after_turns(
            since,
            SPEC_HASH,
            &[("critic", NOTHING), ("builder", ASKS_THE_AUTHOR)]
        ),
        Standing::waiting(SPEC_REL, SPEC, &["builder"]),
        "each seat has a turn more on the text it had:\n{since}"
    );

    critique_stub_seat(work.path(), "builder", &[NOTHING]);
    let mended = SPEC.replace("The widget renders.", "The widget renders twice.");
    let hash = edit_spec(root, &mended);
    emit_decision(root, &deciding("d-2", "it renders twice"));
    let (out, err, ok) = call.ended();
    assert!(ok, "the call exits 0; stderr:\n{err}");
    let after = out.strip_prefix(&*again);
    let after = after.expect("the call goes on from what it printed");
    assert_eq!(
        after_turns(after, &hash, &[("critic", NOTHING), ("builder", NOTHING)]),
        Standing::settled(),
        "{after}"
    );
    assert_eq!(said_on(root, &bare), as_said(&[]), "no seat is asked on it");
    let why = format!("loop-ready: spec {SPEC_REL} has no enumerable Done-when criteria");
    assert_eq!(err.matches(&why).count(), 1, "said once:\n{err}");
}

/// NOBODY ANSWERS (spec 232): given a critic bounded to a few seconds and a builder bounded to many
/// minutes, when the builder's question waits and the author says nothing, then the call ends once the
/// critic's bound has passed since it began to wait, exits 0, says where the text stands and what its
/// author can do, and leaves nothing of its sessions.
#[test]
fn a_wait_nobody_answers_ends_at_the_critics_bound() {
    const BOUND: u32 = 4;
    let dir = temp_project();
    let root = dir.path();
    scaffold(
        root,
        &PAIR_WORKFLOW.replacen("defaults:\n", "defaults:\n  max_wall_clock: 900\n", 1),
    );
    bound_seat(root, ("critic", CRITIC), BOUND);
    let scratch = root.join("scratch");
    let (work, path) = seats_stub(&[("builder", &[ASKS_THE_AUTHOR])]);
    // The critic is at work for half its bound first, so a wait counted from the call's start ends early.
    let hold = hold_critique_turns(work.path(), Some("critic"));
    let mut call = live_critique(root, &path, &scratch);
    hold.await_held();
    std::thread::sleep(std::time::Duration::from_secs(u64::from(BOUND) / 2));
    // The call can begin to wait only after the critic is let go.
    let released = std::time::Instant::now();
    hold.release();
    let waiting = call.waiting("");
    let (out, err, ok) = call.ended();

    assert!(ok, "the call exits 0; stderr:\n{err}");
    let waited = released.elapsed();
    let bound = std::time::Duration::from_secs(BOUND.into());
    assert!(waited >= bound, "it waited {waited:?}");
    let after = out.strip_prefix(&*waiting);
    let after = after.expect("the call goes on from what it printed");
    assert_eq!(
        after_turns(after, SPEC_HASH, &[]),
        Standing::owing_closable(SPEC_REL, SPEC, &["builder"]),
        "{after}"
    );
    let mut left = Vec::new();
    for area in ["agent-live", "agent-scratch", "agent-stream"] {
        collect_files(&scratch.join(area), &mut left);
    }
    let nothing: [std::path::PathBuf; 0] = [];
    assert_eq!(left, nothing, "every session is ended and reaped");
}

/// AN IDLE SEAT IS NOT A SILENT ONE (spec 232): given a builder that has had its turn and is idle past its
/// own bound while the critic is still at its cold read, when the critic then remarks, then the builder is
/// given the remark in the session it had and answers it, and the text is settled in that call.
#[test]
fn a_seat_idle_past_its_own_bound_while_the_meeting_goes_on_answers_in_the_session_it_had() {
    const BOUND: u32 = 3;
    let dir = temp_project();
    let root = dir.path().to_path_buf();
    scaffold(&root, PAIR_WORKFLOW);
    let persona = BUILDER.replacen("isolation: worktree", "isolation: none", 1);
    bound_seat(&root, ("builder", &persona), BOUND);
    let (work, path) = seats_stub(&[("critic", &[REMARK, NOTHING])]);
    let at = root.clone();
    let held = hold_critique_seat(work.path(), "critic", move || {
        let idle = wait_until_for(2400, || said_turns(&at).len() == 1);
        assert!(idle, "the builder has had its turn");
        std::thread::sleep(std::time::Duration::from_secs(u64::from(BOUND) + 1));
    });
    let (out, err, ok) = critique(&root, SPEC_REL, &path, &root.join("scratch"));
    held.join()
        .expect("the critic's turn was held and released");

    assert!(ok, "the call exits 0; stderr:\n{err}");
    let said = [
        ("builder", NOTHING),
        ("critic", REMARK),
        ("builder", NOTHING),
        ("critic", NOTHING),
    ];
    assert_eq!(said_turns(&root), as_said(&said), "in order");
    assert_eq!(after_turns(&out, SPEC_HASH, &said), Standing::settled());
    assert_eq!(session_seats(work.path()), ["builder", "critic"]);
}

/// NO TURN RECORDED (specs 229 and 232): given a seat whose session ends its turn with no words, when
/// the meeting is held, then the seat is started again in a new session, and, wordless there too, stops
/// the call, the turns the other seats had by then printed and kept, naming that seat and saying nothing
/// of how the meeting stands, every session reaped; and the next call starts that seat again and goes on
/// from the record, asking no seat that owes nothing.
#[test]
fn a_seat_that_twice_says_nothing_at_all_stops_the_call_and_the_next_call_starts_it_again() {
    let dir = temp_project();
    let root = dir.path().to_path_buf();
    scaffold(&root, SEATS_WORKFLOW);
    let scratch = root.join("scratch");
    let (work, path) = seats_stub(&[("builder", &[" \n\t"])]);
    // The builder's turn ends once the three other seats have had theirs.
    let at = root.clone();
    let held = hold_critique_seat(work.path(), "builder", move || {
        let others_spoke = wait_until_for(2400, || said_turns(&at).len() == 3);
        assert!(others_spoke, "the three other seats have their turns");
    });
    let (out, err, ok) = critique(&root, SPEC_REL, &path, &scratch);
    held.join()
        .expect("the builder's turn was held and released");

    let mut printed: Vec<&str> = out.lines().collect();
    printed.sort_unstable();
    assert_eq!(
        printed,
        ["critic", "lens", "tester"].map(|seat| format!("{seat}: {NOTHING}")),
        "the turns held"
    );
    assert_eq!(
        session_seats(work.path()),
        ["builder", "builder", "critic", "lens", "tester"],
        "the seats are started together, and the builder once more"
    );
    let failed = failure_line(ok, &err).expect("the call fails");
    let of_the_builder = refusal_line(&format!(
        "{}no turn of builder was recorded - ",
        verb_head(SPEC_HASH)
    ));
    assert!(failed.starts_with(&of_the_builder), "{err}");
    let mut left = Vec::new();
    for area in ["agent-live", "agent-scratch", "agent-stream"] {
        collect_files(&scratch.join(area), &mut left);
    }
    let nothing: [std::path::PathBuf; 0] = [];
    assert_eq!(
        left, nothing,
        "every session is reaped, the one that took no turn like those that took one"
    );

    let (work, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(&root, SPEC_REL, &path, &scratch);
    assert!(ok, "the next call goes on from the record; stderr:\n{err}");
    assert_eq!(
        after_turns(&out, SPEC_HASH, &[("builder", NOTHING)]),
        Standing::settled(),
        "{out}"
    );
    assert_eq!(session_seats(work.path()), ["builder"]);
    let mut recorded = spawn_events(&critique_events(&root));
    recorded.sort();
    let mut turns = turn_events(
        SPEC_HASH,
        &[
            ("critic", 0),
            ("builder", 0),
            ("builder", 1),
            ("builder", 2),
            ("tester", 0),
            ("lens", 0),
        ],
    );
    turns.sort();
    assert_eq!(recorded, turns);
}

/// Given a critique, when a seat launches, then its spawn-bound server runs the running
/// executable, and the launch carries the write guard rooted at the seat's working directory and
/// its spawn scratch container, the session's grep guard exactly when the workflow declares
/// `defaults.grep_guard`, and one `StopFailure` entry per category for its own spawn id, all on
/// that same executable, beside the deny the spawn's own settings hold.
#[test]
fn a_critique_launch_carries_the_spawn_hooks_on_its_own_settings() {
    for grep_guard in [false, true] {
        let dir = temp_project();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        scaffold(&root, CRITIC_WORKFLOW);
        if grep_guard {
            declare_grep_guard(&root);
        }
        let scratch = root.join("scratch");
        let (work, path) = stub(&[NOTHING]);
        let (_, err, ok) = critique(&root, SPEC_REL, &path, &scratch);
        assert!(ok, "the meeting is held; stderr:\n{err}");

        let spawn = turn_spawn_id(SPEC_HASH, "critic", 0);
        let container =
            spawn_scratch_path(scratch.to_str().unwrap(), &critique_unit(SPEC_HASH), &spawn)
                .unwrap();
        let roots = [root, container].map(|root| root.to_str().unwrap().to_string());
        let argv = critique_stub_argv(work.path());
        let bin = std::fs::canonicalize(common::rigger_bin()).unwrap();
        let mcp: Value = serde_json::from_str(flag_value(&argv, "--mcp-config")).unwrap();
        assert_eq!(
            mcp["mcpServers"]["rigger"],
            serde_json::json!({"command": bin, "args": ["mcp", "--spawn", spawn], "alwaysLoad": true}),
            "the seat's spawn-bound server runs the running executable, its tools loaded up front"
        );
        let settings: Value = serde_json::from_str(flag_value(&argv, "--settings")).unwrap();
        assert_carries_spawn_hooks(
            &settings,
            bin.to_str().unwrap(),
            &spawn,
            &roots,
            grep_guard,
            None,
        );
        assert_eq!(
            settings["permissions"]["deny"].as_array().map(Vec::len),
            Some(CRITIC_DENIED_TOOLS.len()),
            "the spawn's own settings survive the merge: {settings}"
        );
    }
}

/// Given a project holding the operator's own copies of both fan-out helpers, or of neither, or
/// gaining a lookup copy as its first turn runs, when the seats of its meeting launch, then each
/// launch defines the helpers from the copies the checkout held as the critique started, else from
/// the embedded text, and its pre-approval holds the rigger tools they declare once each among the
/// seat's own: the operator's copy is the definition, resolved once at the critique's root, so a copy
/// the first turn writes changes no seat's launch.
#[test]
fn a_critique_launch_defines_the_helpers_from_the_operators_copies() {
    let [lookup, _] = OPERATOR_HELPER_COPIES;
    // Each row: the copies the checkout holds as the critique starts, and those its first turn
    // writes into the checkout as it runs.
    let rows: [(&str, &[HelperFile], &[HelperFile]); 3] = [
        ("no copy", &[], &[]),
        ("both copies", &OPERATOR_HELPER_COPIES, &[]),
        ("a lookup copy written mid-run", &[], &[lookup]),
    ];
    for (name, copies, mid_run) in rows {
        let dir = temp_project();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        scaffold(&root, SEATS_WORKFLOW);
        write_helper_copies(&root, copies);
        let (work, path) = stub(&[NOTHING]);
        write_helper_copies(&critique_stub_writes(work.path()), mid_run);
        let (_, err, ok) = critique(&root, SPEC_REL, &path, &root.join("scratch"));
        assert!(ok, "{name}: the meeting is held; stderr:\n{err}");
        assert_eq!(
            helper_copies_in(&root),
            helper_files(&[copies, mid_run]),
            "{name}: the checkout holds the copies it started with and those written mid-run"
        );

        let mut expected = SEATS.map(|seat| {
            let spawn = turn_spawn_id(SPEC_HASH, seat, 0);
            let granted = seat_pre_approval(&root.join("scratch"), &spawn);
            (spawn, handed_helpers_agents_json(copies), granted)
        });
        expected.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            critique_stub_launch_helpers(work.path()),
            expected,
            "{name}: each seat's helpers are the copies the checkout held at the start, else the \
             embedded ones, and its tools already hold the rigger tools either declares, so the \
             pre-approval adds only the host's own"
        );
    }
}

/// WHOSE A CRITIQUE IS (spec 215): given an orchestrator that named itself, when its critique holds
/// a meeting, then every record of it, its stream's and its session's, names the critique, the clone,
/// this host and that orchestrator, and the project's record holds nothing of it.
#[cfg(unix)]
#[test]
fn everything_a_critique_records_says_its_clone_and_its_orchestrator() {
    let dir = temp_project();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    scaffold(&root, CRITIC_WORKFLOW);
    let scratch = root.join("scratch");
    let (_work, path) = stub(&[NOTHING]);
    let envs = [
        ("PATH", &*path),
        ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
        (ORCHESTRATOR, "engine"),
    ];
    run_rigger_envs_ok(&root, &["critique", SPEC_REL], &envs);

    let (clone, host) = (clone_at(&root).0, this_host());
    let unit = critique_unit(SPEC_HASH);
    let of_all = |events: &[Event], times: usize, what: &str| {
        let said: Vec<_> = events.iter().map(stamps).collect();
        let whose = [Some(&*unit), Some(&*clone), Some(&*host), Some("engine")];
        assert_eq!(said, vec![whose; times], "{what}");
    };
    of_all(&critique_events(&root), 2, "the one turn");
    assert_eq!(read_run_events(&root).len(), 0, "the project's record");
    let session = progress_events(&root);
    assert!(!session.is_empty(), "the session left its launches");
    of_all(&session, session.len(), "the session");
}

/// Spec 105's stray record: given a project with a run, when a critic's session ends on an API
/// error and fires the `StopFailure` command its launch's settings carry, then the record stands
/// on the project's run under the critic's own spawn id, which is what leaves every other launch's
/// class alone.
#[test]
fn a_critics_stop_failure_hook_leaves_its_record_on_the_run_under_its_own_spawn() {
    let dir = temp_project();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    scaffold(&root, CRITIC_WORKFLOW);
    seed_store(&root);
    seed_a_run(&root);
    let scratch = root.join("scratch");
    let (work, path) = stub(&[NOTHING]);
    let (_, err, ok) = critique(&root, SPEC_REL, &path, &scratch);
    assert!(ok, "the meeting is held; stderr:\n{err}");

    let argv = critique_stub_argv(work.path());
    let settings: Value = serde_json::from_str(flag_value(&argv, "--settings")).unwrap();
    let (class, words) = hook_words(&settings, "StopFailure")
        .into_iter()
        .find(|(class, _)| class == "rate_limit")
        .expect("the launch carries an entry per category");
    let command: Vec<&str> = words[1..].iter().map(String::as_str).collect();
    run_rigger_ok(&root, &command);

    assert_eq!(
        recorded_progress::<StopFailure>(&root),
        vec![StopFailure {
            spawn: turn_spawn_id(SPEC_HASH, "critic", 0),
            class,
        }],
        "the one record, on the project's run, naming the critic"
    );
}

/// HOW A SEAT RUNS (spec 229): given a persona whose own tools build, when its seat is started, then
/// its session is sent the prompt its request records and nothing else, runs the read-only tools with
/// every tool that builds, records or edits denied, on the persona composed as every spawn's is; the
/// meeting leaves nothing under the scratch root; a later call on the settled text starts nothing and
/// removes what an ended critique left there, a loop run's scratch never; and an edit of one line is a
/// new text, whose turn is started afresh.
#[test]
fn a_seat_runs_read_only_on_its_own_persona_and_a_settled_text_starts_none_until_it_is_edited() {
    let dir = temp_project();
    let root = &std::fs::canonicalize(dir.path()).unwrap();
    scaffold(root, CRITIC_WORKFLOW);
    let scratch = root.join("scratch");
    let (first, first_path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(root, SPEC_REL, &first_path, &scratch);
    assert!(ok, "the call exits 0; stderr:\n{err}");
    assert_settled_by_the_critic(&out);

    let request = &requests(root)[0];
    assert_eq!(
        critique_stub_task(first.path()),
        framed(request["prompt"].as_str().unwrap()),
        "the task is the recorded prompt under the host's frame and nothing else"
    );
    let argv = critique_stub_argv(first.path());
    assert_eq!(
        flag_value(&argv, "--allowed-tools"),
        seat_pre_approval(&scratch, &turn_spawn_id(SPEC_HASH, "critic", 0)),
        "the persona's tools are replaced: no Bash, Agent or Grep, and the host's own grant, which \
         the deny below wins over"
    );
    let settings: Value = serde_json::from_str(flag_value(&argv, "--settings")).unwrap();
    assert_eq!(
        settings["permissions"]["deny"],
        json!([
            "Bash",
            "Agent",
            "Task",
            "Grep",
            "Edit",
            "MultiEdit",
            "Write",
            "NotebookEdit",
            "mcp__rigger__rigger_emit",
            "mcp__rigger__rigger_progress",
            "mcp__rigger__rigger_scratch",
            "mcp__rigger__rigger_say",
            "mcp__rigger__rigger_messages"
        ]),
        "a seat is denied every tool that builds, records or edits, whatever the checkout's own \
         settings allow: {settings}"
    );
    assert_eq!(
        flag_value(&argv, "--model"),
        "sonnet",
        "the persona's rung for attempt 0"
    );
    assert_eq!(
        critique_stub_record(first.path(), CRITIQUE_CONN),
        "unset",
        "a sqlite selection hands the seat no server: its bound rigger server resolves the local \
         store through configuration"
    );
    assert!(
        !argv.iter().any(|a| a == "--system-prompt"),
        "the persona never travels as an argv string: {argv:?}"
    );
    assert_eq!(
        critique_stub_record(first.path(), CRITIQUE_SYSTEM_PROMPT),
        composed_system_prompt(CRITIC),
        "the seat's system prompt is compose's output over its persona, as every spawn's is"
    );
    let recorded = turn_events(SPEC_HASH, &[("critic", 0)]);
    assert_eq!(spawn_events(&critique_events(root)), recorded);
    for sub in ["agent-live", "agent-stream", "agent-scratch"] {
        assert!(
            !scratch.join(sub).join(critique_unit(SPEC_HASH)).exists(),
            "the critique run's {sub} directory goes once its turns return"
        );
    }

    // When the unchanged text is critiqued again, with a leftover critique scratch dir planted
    // beside a loop run's ...
    let leftover = scratch.join("agent-live").join("critique-fedcba9876543210");
    let loop_run = scratch.join("agent-live").join("run-1");
    for d in [&leftover, &loop_run] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("marker"), "").unwrap();
    }
    let (again, err, ok) = critique(root, SPEC_REL, &first_path, &scratch);
    assert!(ok, "a call on a settled text exits 0; stderr:\n{err}");
    // ... it says the text is settled, starts nothing and appends nothing.
    assert_eq!(
        after_turns(&again, SPEC_HASH, &[]),
        Standing::settled(),
        "{again}"
    );
    assert_eq!(critique_stub_spawns(first.path()), 1, "no session");
    assert_eq!(spawn_events(&critique_events(root)), recorded);
    assert!(
        !leftover.exists(),
        "every ended critique's scratch goes with the next call"
    );
    assert!(
        loop_run.exists(),
        "a loop run's scratch is never a critique's to remove"
    );

    // When one line of the spec is deleted, the new text is a new text.
    let edited = SPEC.replace("- [ ] a test proves the widget hides\n", "");
    std::fs::write(root.join(SPEC_REL), &edited).unwrap();
    let (second, second_path) = stub(&[REMARK, NOTHING]);
    let (fresh, err, ok) = critique(root, SPEC_REL, &second_path, &scratch);
    assert!(ok, "the edited text's meeting is held; stderr:\n{err}");
    let hash = critique_hash(&edited);
    assert_eq!(
        after_turns(&fresh, &hash, &[("critic", REMARK), ("critic", NOTHING)]),
        Standing::settled(),
        "{fresh}"
    );
    assert_eq!(critique_stub_spawns(second.path()), 1, "one session");
    assert_eq!(
        spawn_events(&critique_events(root))[2..],
        turn_events(&hash, &[("critic", 0), ("critic", 1)])
    );
}

#[test]
fn under_a_workflow_with_no_critic_the_verb_refuses_naming_both_keys_and_records_nothing() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let scratch = root.join("scratch");
    let (stub, path) = stub(&[NOTHING]);
    let (_out, err, ok) = critique(root, SPEC_REL, &path, &scratch);
    assert!(ok, "the meeting under a critic is held; stderr:\n{err}");
    let before = every_event(root);

    // Given the workflow drops its critic, when the same, already settled text is critiqued ...
    std::fs::write(root.join(".rigger/workflow.yml"), NO_CRITIC_WORKFLOW).unwrap();
    let (out, err, ok) = critique(root, SPEC_REL, &path, &scratch);

    // ... the verb refuses, naming both critic sources, printing nothing and recording nothing.
    assert!(!ok, "a workflow with no critic refuses the verb");
    assert!(
        err.contains(NO_CRITIC_CLAUSE),
        "the refusal names the gate adversary and the adversary step:\n{err}"
    );
    assert_eq!(out, "", "a refusal prints no turn");
    assert_eq!(
        critique_stub_spawns(stub.path()),
        1,
        "no spawn past the first call's one turn"
    );
    assert_eq!(every_event(root), before, "nothing is recorded");
}

#[test]
fn a_spec_outside_the_repository_or_with_no_criteria_is_refused_before_any_store() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let scratch = root.join("scratch");
    let (stub, path) = stub(&[NOTHING]);

    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().join("9-demo.md");
    std::fs::write(&outside, SPEC).unwrap();
    let (_out, err, ok) = critique(root, outside.to_str().unwrap(), &path, &scratch);
    assert!(!ok, "a spec outside the repository is refused");
    assert!(
        err.contains("outside the repository"),
        "the refusal says why:\n{err}"
    );

    std::fs::write(
        root.join("specs/no-criteria.md"),
        "# A spec\n\nNo checkboxes.\n",
    )
    .unwrap();
    let (_out, err, ok) = critique(root, "specs/no-criteria.md", &path, &scratch);
    assert!(!ok, "a spec with no Done-when criteria is refused");
    assert!(err.contains("loop-ready"), "the loop-ready refusal:\n{err}");

    assert_eq!(critique_stub_spawns(stub.path()), 0, "no spawn");
    assert!(
        !rigger_file(root, "events.db").exists(),
        "neither refusal opened or created the store"
    );
}

#[test]
fn a_project_with_no_git_repository_critiques_its_spec_against_the_project_root() {
    let dir = temp_repoless_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let (stub, path) = stub(&[NOTHING]);
    let absolute = root.join(SPEC_REL);
    let (out, err, ok) = critique(
        root,
        absolute.to_str().unwrap(),
        &path,
        &root.join("scratch"),
    );
    assert!(ok, "a repo-less project critiques; stderr:\n{err}");
    assert_settled_by_the_critic(&out);
    assert_eq!(critique_stub_spawns(stub.path()), 1, "one turn");
    assert_eq!(
        requests(root)[0]["title"],
        SPEC_REL,
        "the absolute path is made relative to the project root"
    );
    assert!(
        !root.join("scratch").exists(),
        "a project with no git repository has no scratch root: the session writes no liveness \
         marker or transcript, even with RIGGER_TMPDIR set"
    );
}

/// Given a critic bounded to one second, when its session goes silent past the bound, then the
/// host stops it, and the one started in its place too: no beat ever lands on a critique, so this verb wires no beat source and counts
/// from the session's last line, and a source here would read the whole silence as unsupervised
/// and let a hung seat run on. The verb fails on the stop, never on the answer the session would
/// have gone on to give.
#[test]
fn a_critique_session_silent_past_its_bound_is_stopped_since_no_beat_source_is_wired() {
    let dir = temp_project();
    let root = dir.path();
    let bounded = BOUNDED_CRITIC_WORKFLOW.replace("max_wall_clock: 900", "max_wall_clock: 1");
    scaffold(root, &bounded);
    let work = tempfile::tempdir().unwrap();
    let path = stub_path(work.path(), "claude", Some(SILENT_PAST_THE_POLL));

    let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));

    assert!(!ok, "a stopped critique exits non-zero");
    assert_eq!(out, "", "no turn is printed");
    let ids = [0, 1].map(|attempt| turn_spawn_id(SPEC_HASH, "critic", attempt));
    let id = &ids[1];
    let stopped = format!(
        "rigger: rigger critique: {SPEC_REL} (hash {SPEC_HASH}): no turn of critic was recorded - \
         spawn {id:?} stopped: its agent stream stayed silent for 1s (its \
         max_wall_clock bound) with no result"
    );
    assert_eq!(
        err.lines()
            .last()
            .and_then(|line| line.split_once(" - no remediation"))
            .map(|(head, _)| head),
        Some(stopped.as_str()),
        "stderr:\n{err}"
    );
    let events = critique_events(root);
    assert_eq!(
        spawn_events(&events),
        turn_events(SPEC_HASH, &[("critic", 0), ("critic", 1)])
    );
    for result in [&events[1], &events[3]] {
        assert!(
            SpawnResult::from_event(result).unwrap().is_liveness_fault(),
            "each session's one result is the stop's liveness fault: {result:?}"
        );
    }
}

/// How each launch of the critique of `hash` closed, in log order: its ordinal, ending and class.
fn critique_closes(root: &Path, hash: &str) -> Vec<(u32, String, Option<String>)> {
    let backend = Store::open(rigger_file(root, "progress.db").to_str().unwrap()).unwrap();
    let store = Namespaced::new(&backend, &run_stream_identity(root));
    rigger::progress::read_run(&store, &critique_unit(hash))
        .unwrap()
        .iter()
        .filter(|e| e.type_ == SpawnLaunched::EVENT_TYPE)
        .filter_map(|e| {
            let launch: SpawnLaunched = serde_json::from_slice(&e.data).unwrap();
            let ended = launch.ended?;
            Some((launch.launch, ended, launch.class))
        })
        .collect()
}

/// Spec 105, the host's `interrupted` close behind its hold sink: given a seat's session that ends
/// API-side, when `rigger critique` hosts it, then the launch closes `fault` under its class, a
/// hold or wait class and a run standing held on the project included, as does that of the session
/// started in its place, whose error is the verb's, each turn is on record as failed with the reason the
/// verb printed, which names no mark of its class, and no hold lands: this verb's host is wired with no hold sink, since nothing decorates
/// it to wait out a hold or to launch again.
#[test]
fn a_critique_session_ending_api_side_closes_fault_since_no_hold_sink_is_wired() {
    struct Case {
        name: &'static str,
        ending: &'static str,
        retried: &'static str,
        class: &'static str,
        /// What the session left on its stderr, the tail of the verb's error.
        tail: &'static str,
        run_held: bool,
    }
    let cases = [
        Case {
            name: "a wait class",
            ending: "retried-eof",
            retried: "rate_limit",
            class: "rate_limit",
            tail: "",
            run_held: false,
        },
        Case {
            name: "a hold class",
            ending: "retried-eof",
            retried: "billing_error",
            class: "billing_error",
            tail: "",
            run_held: false,
        },
        Case {
            name: "an unclassed ending",
            ending: "refused-eof",
            retried: "",
            class: "unknown",
            tail: "No conversation found with session ID: sess-prior",
            run_held: false,
        },
        Case {
            name: "a FAULT class on a held run",
            ending: "retried-eof",
            retried: "invalid_request",
            class: "invalid_request",
            tail: "",
            run_held: true,
        },
    ];
    for case in cases {
        let Case { name, class, .. } = case;
        let dir = temp_project();
        let root = dir.path();
        scaffold(root, CRITIC_WORKFLOW);
        if case.run_held {
            seed_store(root);
            seed_a_run(root);
            seed_on_the_run(
                root,
                held_event("rate_limit", rigger::run::HOLD_BY_OPERATOR),
            );
        }
        let work = tempfile::tempdir().unwrap();
        let path = stub_path(
            work.path(),
            "claude",
            Some("claude-code-resume-ending-agent.sh"),
        );
        let scratch = root.join("scratch");

        let (out, err, ok) = run_rigger_envs(
            root,
            &["critique", SPEC_REL],
            &[
                ("PATH", path.as_str()),
                ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
                ("RIGGER_TEST_FRESH_ENDING", case.ending),
                ("RIGGER_TEST_RETRY_CATEGORY", case.retried),
            ],
        );

        assert!(!ok, "{name}: the verb fails on the session's error");
        assert_eq!(out, "", "{name}: no turn is printed");
        assert_eq!(
            critique_closes(root, SPEC_HASH),
            [(); 2].map(|()| (0, "fault".to_string(), Some(class.to_string()))),
            "{name}: the one close of each session; stderr:\n{err}"
        );
        let ids = [0, 1].map(|attempt| turn_spawn_id(SPEC_HASH, "critic", attempt));
        let whys = ids.map(|id| {
            let failure = no_result_failure(&id, class, case.tail);
            strip_failure_marker(&rigger::conductor::Error(failure))
        });
        let last = format!(
            "{}no turn of critic was recorded - {}",
            verb_head(SPEC_HASH),
            whys[1]
        );
        assert_eq!(
            failure_line(ok, &err),
            Some(refusal_line(&last)),
            "{name}: the error the verb leaves with"
        );
        assert_eq!(losses_told(&err, "critic"), whys, "{name}:\n{err}");
        assert_eq!(
            spawn_events(&critique_events(root)),
            turn_events(SPEC_HASH, &[("critic", 0), ("critic", 1)]),
            "{name}: one result a turn"
        );
        assert_eq!(came_to(root, "critic"), whys.map(Some), "{name}");
        assert_eq!(
            run_payloads(root, rigger::run::TYPE_RUN_HELD).len(),
            usize::from(case.run_held),
            "{name}: no hold lands on the project's run"
        );
    }
}

#[test]
fn the_verb_takes_the_store_flags_rigger_run_takes_and_refuses_malformed_arguments() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let (stub, path) = stub(&[NOTHING]);
    let scratch = root.join("scratch");
    let envs = [
        ("PATH", path.as_str()),
        ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
    ];
    for (args, refusal) in [
        (
            vec!["critique"],
            "critique: expected a spec path: rigger critique <spec>",
        ),
        (
            vec!["critique", SPEC_REL, "specs/other.md"],
            "critique: unexpected second positional argument \"specs/other.md\"",
        ),
        (
            vec!["critique", "--frob", SPEC_REL],
            "critique: unknown flag \"--frob\"",
        ),
        (
            vec!["critique", SPEC_REL, "--eventstore", "postgres"],
            "critique: --eventstore expects sqlite|kurrentdb, got Some(\"postgres\")",
        ),
        (
            vec!["critique", SPEC_REL, "--conn"],
            "critique: --conn expects a connection url",
        ),
    ] {
        let (_out, err, ok) = run_rigger_envs(root, &args, &envs);
        assert!(!ok, "{args:?} is refused");
        assert!(err.contains(refusal), "{args:?} says {refusal:?}:\n{err}");
    }
    assert_eq!(
        critique_stub_spawns(stub.path()),
        0,
        "a malformed call spawns nothing"
    );
    assert!(
        !rigger_file(root, "events.db").exists(),
        "a malformed call opens no store"
    );

    let (out, err, ok) = run_rigger_envs(
        root,
        &["critique", "--eventstore", "sqlite", SPEC_REL],
        &envs,
    );
    assert!(
        ok,
        "--eventstore sqlite selects the local store; stderr:\n{err}"
    );
    assert_settled_by_the_critic(&out);
    assert_eq!(critique_stub_spawns(stub.path()), 1, "one turn");
}

// ---------------------------------------------------------------------------------------------
// The verb's boundary corners: the persisted record's own form, the reverted, crash-resume and
// existing-data corners the store decides, the critic lookup's fallback, and every refusal in its
// order.
// ---------------------------------------------------------------------------------------------

/// [`CRITIC_WORKFLOW`] with a per-spawn wall-clock bound every persona inherits.
const BOUNDED_CRITIC_WORKFLOW: &str =
    "defaults:\n  grounder: nop\n  max_wall_clock: 900\nstages:\n  \
     plan:\n    agent: planner\n    produces: dag\n  plan-critique:\n    needs: [plan]\n    \
     adversary: critic\n    adjudicator: judge\n";

/// A workflow with no plan-critique gate whose `defaults.review.adversary` is the critic.
const DEFAULT_ADVERSARY_WORKFLOW: &str = "defaults:\n  grounder: nop\n  review:\n    adversary: \
     critic\nstages:\n  a:\n    agent: planner\n    on_pass: none\n";

/// A workflow whose plan-critique gate names `judge` while `defaults.review.adversary` names
/// `critic`: the gate's adversary is the critic.
const GATE_AND_DEFAULT_WORKFLOW: &str = "defaults:\n  grounder: nop\n  review:\n    adversary: \
     critic\nstages:\n  plan:\n    agent: planner\n    produces: dag\n  plan-critique:\n    \
     needs: [plan]\n    adversary: judge\n    adjudicator: judge\n";

/// A workflow with no plan-critique gate whose `defaults.review` lists the adversary steps
/// `critic` then `judge`: the first is the critic.
const LISTED_CRITIC_WORKFLOW: &str = "defaults:\n  grounder: nop\n  review:\n    steps: \
     [{ adversary: critic }, { adversary: judge }, { adjudicator: judge }]\nstages:\n  a:\n    \
     agent: planner\n    on_pass: none\n";

/// [`LISTED_CRITIC_WORKFLOW`] with its two adversary steps swapped.
const LISTED_JUDGE_WORKFLOW: &str = "defaults:\n  grounder: nop\n  review:\n    steps: \
     [{ adversary: judge }, { adversary: critic }, { adjudicator: judge }]\nstages:\n  a:\n    \
     agent: planner\n    on_pass: none\n";

/// The `(type, payload)` of each critique-stream event.
fn critique_payloads(root: &Path) -> Vec<(String, Value)> {
    critique_events(root)
        .iter()
        .map(|e| (e.type_.clone(), serde_json::from_slice(&e.data).unwrap()))
        .collect()
}

/// THE RECORD (spec 229): given a spec named by another spelling of its path, when its meeting is
/// held, then each turn is persisted on the critique's own stream in its wire form under the literal
/// hash of the text and the seat's name, its request holding the spec's repo-relative path, the seats,
/// the read-only tools and the persona's model and bound, its result the seat's whole words; nothing
/// else is recorded, and nothing the session wrote under the scratch root is left.
#[test]
fn a_turn_persists_under_the_literal_content_hash_with_its_seats_request_and_words() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, BOUNDED_CRITIC_WORKFLOW);
    let words = "What is a turn?\n\nI read the code: nothing says.\n";
    let (_work, path) = stub(&[words, NOTHING]);
    let scratch = root.join("scratch");
    let (out, err, ok) = critique(root, "./specs/9-demo.md", &path, &scratch);
    assert!(ok, "the meeting is held; stderr:\n{err}");
    assert_eq!(
        after_turns(
            &out,
            SPEC_HASH,
            &[("critic", words.trim()), ("critic", NOTHING)]
        ),
        Standing::settled(),
        "{out}"
    );

    let repo = std::fs::canonicalize(root).unwrap();
    let recorded = critique_payloads(root);
    let id = "critique-ff026c95e7c7af01/seat:critic#0";
    let let_go = "critique-ff026c95e7c7af01/seat:critic#1";
    let ids: Vec<_> = recorded
        .iter()
        .map(|(t, d)| (t.as_str(), &d["id"]))
        .collect();
    assert_eq!(
        ids,
        [
            (TYPE_SPAWN_REQUESTED, &json!(id)),
            (TYPE_SPAWN_RESULT, &json!(id)),
            (TYPE_SPAWN_REQUESTED, &json!(let_go)),
            (TYPE_SPAWN_RESULT, &json!(let_go))
        ]
    );
    assert_eq!(
        critique_events(root)[0]
            .meta
            .get(rigger::run::META_RUN_ID)
            .map(String::as_str),
        Some("critique-ff026c95e7c7af01"),
        "the request is parked in the critique run"
    );
    let request = &recorded[0].1;
    assert_eq!(
        (
            &request["unit"],
            &request["stage"],
            &request["title"],
            &request["reviews"],
            &request["dir"],
            &request["model"],
            &request["tools"],
            &request["max_wall_clock"],
        ),
        (
            &json!("critique-ff026c95e7c7af01"),
            &json!("critique"),
            &json!(SPEC_REL),
            &json!(["critic"]),
            &json!(repo.to_str().unwrap()),
            &json!("sonnet"),
            &json!([
                "Read",
                "Glob",
                "mcp__rigger__rigger_graph",
                "mcp__rigger__rigger_ground",
                "mcp__rigger__rigger_peers"
            ]),
            &json!(900),
        ),
        "the seat runs in the repository root on the persona's attempt-0 rung and wall-clock \
         bound with its tools replaced: {request}"
    );
    let result = &recorded[1].1;
    assert_eq!(
        (&result["output"], result.get("error")),
        (&json!(words), None),
        "the result keeps the seat's whole words and no error: {result}"
    );
    for sub in ["agent-live", "agent-stream", "agent-scratch"] {
        assert_eq!(
            sorted_dir_names(&scratch.join(sub)),
            Vec::<String>::new(),
            "nothing the critique's session wrote is left under {sub}"
        );
    }
    assert_eq!(every_event(root), 4, "each turn's two events, nothing else");
}

/// Given a settled text and an edit of it settled too, when the text is reverted to the first bytes,
/// then the first meeting's standing answers it, with no session and nothing appended.
#[test]
fn a_text_reverted_to_a_settled_one_is_settled_with_no_session() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let scratch = root.join("scratch");
    let (work, path) = stub(&[NOTHING]);
    let edited = SPEC.replace("The widget renders.", "The widget renders twice.");
    for text in [SPEC, &edited] {
        std::fs::write(root.join(SPEC_REL), text).unwrap();
        let (out, err, ok) = critique(root, SPEC_REL, &path, &scratch);
        assert!(ok, "each text is settled; stderr:\n{err}");
        let stands = after_turns(&out, &critique_hash(text), &[("critic", NOTHING)]);
        assert_eq!(stands, Standing::settled(), "{out}");
    }

    std::fs::write(root.join(SPEC_REL), SPEC).unwrap();
    let (out, err, ok) = critique(root, SPEC_REL, &path, &scratch);
    assert!(ok, "a call on a settled text exits 0; stderr:\n{err}");
    assert_eq!(
        after_turns(&out, SPEC_HASH, &[]),
        Standing::settled(),
        "{out}"
    );
    assert_eq!(
        critique_stub_spawns(work.path()),
        2,
        "one turn on each text"
    );
    assert_eq!(
        critique_events(root).len(),
        4,
        "nothing further is recorded"
    );
}

/// NO TURN RECORDED (specs 229 and 232): given a seat whose every session the host stops before it
/// records a result, when its meeting is held, then the seat is started once more and the call fails
/// with that error, printing nothing; and its two turns, each on record as failed with the reason the call
/// printed, do not hold the next call, which starts that seat again at the next attempt.
#[test]
fn a_launch_that_records_no_result_says_why_and_the_next_call_starts_that_seat_again() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let scratch = root.join("scratch");
    let failed = tempfile::tempdir().unwrap();
    let failed_path = write_critique_stub_reporting(failed.path(), &[NOTHING], "failed");
    let (out, err, ok) = critique(root, SPEC_REL, &failed_path, &scratch);

    assert!(!ok, "a launch with no recorded result is no turn");
    assert!(
        err.contains(&format!(
            "{}no turn of critic was recorded - ",
            verb_head(SPEC_HASH)
        )) && err.contains("MCP server reported status \"failed\" at init"),
        "the why is the launch fault:\n{err}"
    );
    assert_eq!(out, "", "nothing is printed on stdout");
    assert_eq!(critique_stub_spawns(failed.path()), 2);
    let turns = turn_events(SPEC_HASH, &[("critic", 0), ("critic", 1), ("critic", 2)]);
    assert_eq!(
        spawn_events(&critique_events(root)),
        turns[..4],
        "each turn lost has its one result"
    );
    let whys = losses_told(&err, "critic");
    assert_eq!(whys.len(), 2, "{err}");
    let lost: Vec<Option<String>> = whys.into_iter().map(Some).collect();
    assert_eq!(came_to(root, "critic"), lost);

    let (work, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &scratch);
    assert!(ok, "the next call starts the seat again; stderr:\n{err}");
    assert_settled_by_the_critic(&out);
    assert_eq!(critique_stub_spawns(work.path()), 1);
    assert_eq!(spawn_events(&critique_events(root)), turns);
}

/// A CALL ENDED FROM OUTSIDE (specs 229 and 232): given a call three of whose four seats have had their
/// turns while the fourth is at work, when that call is ended from outside and another is made, then the
/// turn left under way, its liveness marker as fresh as a live one's, holds nobody: the next call keeps
/// the three turns, starts the fourth seat alone and settles the text.
#[test]
fn a_call_after_one_ended_from_outside_keeps_every_turn_and_asks_only_who_owes_one() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    let scratch = root.join("scratch");
    let (work, path) = stub(&[NOTHING]);
    let hold = hold_critique_turns(work.path(), Some("tester"));
    let call = live_critique(root, &path, &scratch);
    hold.await_held();
    let others_spoke = wait_until_for(2400, || said_turns(root).len() == 3);
    assert!(others_spoke, "the three other seats have their turns");
    drop(call);
    let kept = said_turns(root);

    let (work, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &scratch);

    assert!(ok, "the next call exits 0; stderr:\n{err}");
    let last = ("tester", NOTHING);
    assert_eq!(after_turns(&out, SPEC_HASH, &[last]), Standing::settled());
    assert_eq!(session_seats(work.path()), ["tester"]);
    assert_eq!(said_turns(root), [kept, as_said(&[last])].concat());
}

/// A SECOND CALL (spec 232): given a call that holds a spec's meeting open, its seat at work, when the
/// spec is critiqued again, by whichever spelling of its path, then that call is refused, starting no
/// session and recording nothing, while a call on another spec holds its own meeting; and the first call
/// goes on to its end, after which the spec may be critiqued again.
#[test]
fn a_second_call_on_an_open_meeting_is_refused_and_the_first_goes_on_to_its_end() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let other = "specs/10-other.md";
    std::fs::write(root.join(other), format!("{SPEC}\nAnother.\n")).unwrap();
    let scratch = root.join("scratch");
    let (work, path) = stub(&[NOTHING]);
    let hold = hold_critique_turns(work.path(), None);
    let first = live_critique(root, &path, &scratch);
    hold.await_held();

    let (again, again_path) = stub(&[NOTHING]);
    let before = every_event(root);
    for spelled in [SPEC_REL, "./specs/../specs/9-demo.md"] {
        let (out, err, ok) = critique(root, spelled, &again_path, &scratch);
        assert_eq!(out, "", "{spelled}: nothing is said of a meeting");
        let refused = failure_line(ok, &err).expect("the second call is refused");
        let refusing = format!("rigger critique: refusing to critique {SPEC_REL}: ");
        assert!(refused.starts_with(&refusal_line(&refusing)), "{err}");
        assert_eq!(critique_stub_spawns(again.path()), 0, "{spelled}");
        assert_eq!(every_event(root), before, "{spelled}: nothing is recorded");
    }
    let (_, err, ok) = critique(root, other, &again_path, &scratch);
    assert!(ok, "another spec's meeting is held; stderr:\n{err}");
    assert_eq!(critique_stub_spawns(again.path()), 1);

    hold.release();
    let (out, err, ok) = first.ended();
    assert!(ok, "the first call exits 0; stderr:\n{err}");
    assert_settled_by_the_critic(&out);
    assert_eq!(critique_stub_spawns(work.path()), 1);
    let (out, err, ok) = critique(root, SPEC_REL, &again_path, &scratch);
    assert!(ok, "the meeting is nobody's now; stderr:\n{err}");
    assert_eq!(after_turns(&out, SPEC_HASH, &[]), Standing::settled());
}

/// TWO CLONES (spec 232): given two clones of a project on one record, the seat of the one's open
/// meeting at work, when the other critiques the same spec, then it is not refused: it starts that seat
/// for itself and settles the text, and the first call, reading so on the record they share, however long
/// after the other's request its words land, ends with the text settled, its own seat's turn left with
/// no words.
#[test]
fn a_clone_holds_the_meeting_another_clone_on_its_record_has_open_and_both_calls_end_settled() {
    let (one, two) = (temp_project(), temp_project());
    for clone in [&one, &two] {
        scaffold(clone.path(), CRITIC_WORKFLOW);
        pin_identity(clone.path(), "one-project");
    }
    let record = rigger_file(one.path(), "events.db");
    write_store_conn(two.path(), &format!("sqlite:{}", record.display()));
    let (work, path) = stub(&[NOTHING]);
    let hold = hold_critique_turns(work.path(), None);
    let first = live_critique(one.path(), &path, &one.path().join("scratch"));
    hold.await_held();

    let (others, others_path) = stub(&[NOTHING]);
    // Longer than the second between two looks at the record, so the first call reads the other's request
    // and is then to hear its words by themselves.
    let held = hold_critique_stub(others.path(), || {
        std::thread::sleep(std::time::Duration::from_secs(2));
    });
    let scratch = two.path().join("scratch");
    let (out, err, ok) = critique(two.path(), SPEC_REL, &others_path, &scratch);
    held.join().expect("the other's turn was held and released");

    assert!(ok, "the other clone's call exits 0; stderr:\n{err}");
    assert_settled_by_the_critic(&out);
    assert_eq!(critique_stub_spawns(others.path()), 1);
    let (out, err, ok) = first.ended();
    assert!(ok, "the first call exits 0; stderr:\n{err}");
    assert_eq!(after_turns(&out, SPEC_HASH, &[]), Standing::settled());
    let [left, spoken] = [0, 1].map(|attempt| turn_events(SPEC_HASH, &[("critic", attempt)]));
    let recorded = [&left[..1], &spoken].concat();
    assert_eq!(spawn_events(&critique_events(one.path())), recorded);
}

/// Every file the sessions of critiques hold under `scratch`: their markers, spawn scratch and
/// transcripts.
fn session_files(scratch: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for area in ["agent-live", "agent-scratch", "agent-stream"] {
        collect_files(&scratch.join(area), &mut files);
    }
    files
}

/// NOTHING REAPS AN OPEN MEETING (spec 232): given a call whose seats are idle, each turn of theirs
/// recorded, when `rigger reset --build-cache` runs, and when another spec's settled text is critiqued,
/// which clears what ended critiques left, then every file the idle seats use stays; so it does once the
/// author has changed the text, the builder's session filed still under the text it was started on; and
/// the same sessions settle the text.
#[test]
fn a_reset_during_a_meeting_leaves_what_its_idle_seats_use_after_a_changed_text_too() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, PAIR_WORKFLOW);
    let other = "specs/10-other.md";
    std::fs::write(root.join(other), format!("{SPEC}\nAnother.\n")).unwrap();
    let scratch = root.join("scratch");
    let (others, others_path) = stub(&[NOTHING]);
    let (_, err, ok) = critique(root, other, &others_path, &scratch);
    assert!(ok, "the other spec is settled; stderr:\n{err}");
    assert_eq!(session_files(&scratch).len(), 0, "and leaves nothing");
    let started = critique_stub_spawns(others.path());

    let (work, path) = seats_stub(&[("builder", &[ASKS_THE_AUTHOR, ASKS_THE_AUTHOR, NOTHING])]);
    let mut call = live_critique(root, &path, &scratch);
    let builders = |hash: &str| {
        let (unit, spawn) = (critique_unit(hash), turn_spawn_id(hash, "builder", 0));
        marker_path(scratch.to_str().unwrap(), &unit, &spawn).unwrap()
    };
    let kept_through = |text: &str| {
        let used = session_files(&scratch);
        assert!(used.contains(&builders(SPEC_HASH)), "{text}: {used:?}");
        let env = [("RIGGER_TMPDIR", scratch.to_str().unwrap())];
        run_rigger_envs_ok(root, &["reset", "--build-cache"], &env);
        assert_eq!(session_files(&scratch), used, "{text}: after a reset");
        let (_, err, ok) = critique(root, other, &others_path, &scratch);
        assert!(ok, "{text}: the settled text's call; stderr:\n{err}");
        assert_eq!(session_files(&scratch), used, "{text}: after that call");
        assert_eq!(critique_stub_spawns(others.path()), started, "{text}");
    };
    let waiting = call.waiting("");
    kept_through("the first text");
    let changed = format!("{SPEC}\nChanged.\n");
    let hash = edit_spec(root, &changed);
    emit_decision(root, &deciding("answer-1", "the text says so now"));
    call.waiting(&waiting);
    // The first critic's session ended for the new one's cold read, and its host removes its scratch then.
    let (unit, spawn) = (
        critique_unit(SPEC_HASH),
        turn_spawn_id(SPEC_HASH, "critic", 0),
    );
    let ended = spawn_scratch_path(scratch.to_str().unwrap(), &unit, &spawn).unwrap();
    let reclaimed = wait_until_for(2400, || !ended.exists());
    assert!(reclaimed, "the ended critic's scratch goes: {ended:?}");
    kept_through("the changed text");
    emit_decision(root, &deciding("answer-2", "it is so"));
    let (_, err, ok) = call.ended();

    assert!(ok, "the call exits 0; stderr:\n{err}");
    let said = [
        ("builder", ASKS_THE_AUTHOR),
        ("builder", NOTHING),
        ("critic", NOTHING),
        ("critic", NOTHING),
    ];
    assert_eq!(said_on(root, &hash), as_said(&said));
    assert_eq!(session_seats(work.path()), ["builder", "critic", "critic"]);
    assert_eq!(
        session_files(&scratch).len(),
        0,
        "the ended call reaps them"
    );
}

/// A LOST SEAT (spec 232): given a seat whose session dies in mid turn, its first turn or a later one,
/// when the meeting goes on, then the seat is started again in a new session handed the record, the
/// critic's cold read with no seat's words still, and the text is settled in that call; a loss after the
/// seat has had a turn since is a first one again; and a seat that dies twice running with no turn
/// between ends the call with that error, every turn said kept, each loss said and on record as the failed
/// result of the turn it was, with the reason said, and nothing left of any session.
#[test]
fn a_seat_that_dies_in_mid_turn_is_started_again_once_and_twice_running_ends_the_call() {
    const AGAIN: &str = "And what of the border?";
    let known = [REMARK, AGAIN];
    let nothing: &[&str] = &[];
    struct Row<'a> {
        name: &'a str,
        /// The seat that dies, held at its first turn until the other has spoken, and the turns it dies at.
        lost: &'a str,
        dies: &'a [usize],
        critic: &'a [&'a str],
        builder: &'a [&'a str],
        /// The turn whose message the last session started for the seat was handed, and which of the
        /// known words that holds.
        handed: (usize, &'a [&'a str]),
        said: &'a [(&'a str, &'a str)],
        sessions: &'a [&'a str],
        settles: bool,
    }
    let rows = [
        Row {
            name: "its first turn",
            lost: "builder",
            dies: &[0],
            critic: &[REMARK, NOTHING],
            builder: &[NOTHING],
            handed: (0, &known[..1]),
            said: &[
                ("critic", REMARK),
                ("builder", NOTHING),
                ("critic", NOTHING),
            ],
            sessions: &["builder", "builder", "critic"],
            settles: true,
        },
        Row {
            name: "a later turn",
            lost: "builder",
            dies: &[1],
            critic: &[REMARK, NOTHING],
            builder: &[NOTHING],
            handed: (1, &known[..1]),
            said: &[
                ("critic", REMARK),
                ("builder", NOTHING),
                ("builder", NOTHING),
                ("critic", NOTHING),
            ],
            sessions: &["builder", "builder", "critic"],
            settles: true,
        },
        Row {
            name: "the critic's cold read",
            lost: "critic",
            dies: &[0],
            critic: &[NOTHING],
            builder: &[REMARK, NOTHING],
            handed: (0, nothing),
            said: &[
                ("builder", REMARK),
                ("critic", NOTHING),
                ("critic", NOTHING),
                ("builder", NOTHING),
            ],
            sessions: &["builder", "critic", "critic"],
            settles: true,
        },
        Row {
            name: "two turns with one it answered between",
            lost: "builder",
            dies: &[0, 1],
            critic: &[REMARK, AGAIN, NOTHING],
            builder: &[NOTHING],
            handed: (1, &known),
            said: &[
                ("critic", REMARK),
                ("builder", NOTHING),
                ("critic", AGAIN),
                ("builder", NOTHING),
                ("critic", NOTHING),
            ],
            sessions: &["builder", "builder", "builder", "critic"],
            settles: true,
        },
        Row {
            name: "its first turn, twice running",
            lost: "builder",
            dies: &[0, 0],
            critic: &[REMARK, NOTHING],
            builder: &[NOTHING],
            handed: (0, &known[..1]),
            said: &[("critic", REMARK)],
            sessions: &["builder", "builder", "critic"],
            settles: false,
        },
        Row {
            name: "a later turn, twice running",
            lost: "builder",
            dies: &[1, 1],
            critic: &[REMARK, NOTHING],
            builder: &[NOTHING],
            handed: (1, &known[..1]),
            said: &[("critic", REMARK), ("builder", NOTHING)],
            sessions: &["builder", "builder", "critic"],
            settles: false,
        },
    ];
    for row in rows {
        let Row { name, lost, .. } = row;
        let dir = temp_project();
        let root = dir.path().to_path_buf();
        scaffold(&root, PAIR_WORKFLOW);
        let scratch = root.join("scratch");
        let (work, path) = seats_stub(&[("critic", row.critic), ("builder", row.builder)]);
        critique_stub_dies(work.path(), lost, row.dies);
        let at = root.clone();
        let held = hold_critique_seat(work.path(), lost, move || {
            let other_spoke = wait_until_for(2400, || said_turns(&at).len() == 1);
            assert!(other_spoke, "the other seat has had its turn");
        });
        let (out, err, ok) = critique(&root, SPEC_REL, &path, &scratch);
        held.join().expect("the turn was held and released");

        assert_eq!(said_turns(&root), as_said(row.said), "{name}: in order");
        assert_eq!(session_seats(work.path()), row.sessions, "{name}");
        let (turn, words) = row.handed;
        let given = critique_stub_given(work.path(), lost, turn);
        let ahead = given.split_once(SPEC).map(|(ahead, _)| ahead);
        let ahead = ahead.expect("a new session is handed the text whole");
        assert_eq!(words_in(ahead, &known), words, "{name}: a new session");
        let losses = losses_told(&err, lost);
        assert_eq!(losses.len(), row.dies.len(), "{name}:\n{err}");
        // The k-th loss comes after the k before it and the turns the seat had answered by then.
        let mut came = vec![None; row.said.iter().filter(|(seat, _)| *seat == lost).count()];
        for (k, (turn, why)) in row.dies.iter().zip(&losses).enumerate() {
            came.insert(turn + k, Some(why.clone()));
        }
        assert_eq!(came_to(&root, lost), came, "{name}: on record");
        if row.settles {
            assert!(ok, "{name}: the call exits 0; stderr:\n{err}");
            let stands = after_turns(&out, SPEC_HASH, row.said);
            assert_eq!(stands, Standing::settled(), "{name}");
        } else {
            let failed = failure_line(ok, &err).expect("the call fails");
            let last = losses.last().unwrap();
            let loss = format!(
                "{}no turn of {lost} was recorded - {last}",
                verb_head(SPEC_HASH)
            );
            assert_eq!(failed, refusal_line(&loss), "{name}:\n{err}");
            let said = row
                .said
                .iter()
                .map(|(seat, words)| format!("{seat}: {words}"));
            assert_eq!(out.lines().collect::<Vec<_>>(), said.collect::<Vec<_>>());
        }
        assert_eq!(session_files(&scratch).len(), 0, "{name}: nothing is left");
    }
}

/// Wait until the host of a call under `root` says `words` in its progress.
fn await_progress(root: &Path, words: &str) {
    let is_said = || {
        let said = progress_events(root);
        let mut said = said.iter().map(|e| String::from_utf8_lossy(&e.data));
        said.any(|said| said.contains(words))
    };
    assert!(wait_until_for(2400, is_said), "the host says {words:?}");
}

/// What the host says as it stops a session silent for 3 s, before it waits for that session to wind down,
/// which one held by the stub does once it is released.
const STOPPED_FOR_SILENCE: &str = "its agent stream stayed silent for 3s";

/// A SEAT SILENT IN A LATER TURN (spec 238): given a session that has answered once and then stays silent past
/// its seat's bound, when the host stops it, then that later turn is on record as failed with the reason the
/// call printed, beside the words of the first, and the seat is started again and the text settled.
#[test]
fn a_session_stopped_for_silence_in_a_later_turn_leaves_that_turn_failed_on_the_record() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, PAIR_WORKFLOW);
    bound_seat(root, ("critic", CRITIC), 3);
    let (work, path) = seats_stub(&[("builder", &[REMARK, NOTHING])]);
    let builder = hold_critique_turns(work.path(), Some("builder"));
    let call = live_critique(root, &path, &root.join("scratch"));
    builder.await_held();
    let has_spoken = || said_turns(root) == as_said(&[("critic", NOTHING)]);
    assert!(wait_until_for(2400, has_spoken), "the critic's first turn");
    let critic = hold_critique_turns(work.path(), Some("critic"));
    builder.release();
    await_progress(root, STOPPED_FOR_SILENCE);
    critic.release();
    let (out, err, ok) = call.ended();

    assert!(ok, "the seat is started again; stderr:\n{err}");
    let said = [
        ("critic", NOTHING),
        ("builder", REMARK),
        ("critic", NOTHING),
        ("builder", NOTHING),
    ];
    assert_eq!(said_turns(root), as_said(&said));
    assert_eq!(after_turns(&out, SPEC_HASH, &said), Standing::settled());
    assert_eq!(session_seats(work.path()), ["builder", "critic", "critic"]);
    let losses = losses_told(&err, "critic");
    let [why] = &losses[..] else {
        panic!("one turn is lost:\n{err}");
    };
    assert!(why.contains("stayed silent for 3s"), "{why}");
    let came = [None, Some(why.clone()), None];
    assert_eq!(came_to(root, "critic"), came);
}

/// A SEAT THAT HAD FAILED AS ANOTHER'S SECOND LOSS ENDS THE CALL (spec 238): given one seat's session being
/// stopped for silence in a later turn and a third seat at work, when another seat's session dies twice
/// running, then the call ends with that second loss as its error, and the stopped session, which is over only
/// past that end, still leaves its turn failed on the record with the reason the call printed, while the seat
/// the call itself ended leaves its request with no result and is told of by nothing.
#[test]
fn a_seat_stopped_as_another_is_lost_twice_is_on_the_record_and_one_still_at_work_is_not() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    bound_seat(root, ("critic", CRITIC), 3);
    let scratch = root.join("scratch");
    let (work, path) = seats_stub(&[("lens", &[REMARK])]);
    critique_stub_dies(work.path(), "builder", &[0, 0]);
    let [builder, tester, lens] =
        ["builder", "tester", "lens"].map(|seat| hold_critique_turns(work.path(), Some(seat)));
    let call = live_critique(root, &path, &scratch);
    [&builder, &tester, &lens]
        .into_iter()
        .for_each(StubHold::await_held);
    let has_spoken = || said_turns(root) == as_said(&[("critic", NOTHING)]);
    assert!(wait_until_for(2400, has_spoken), "the critic's first turn");
    let critic = hold_critique_turns(work.path(), Some("critic"));
    lens.release();
    await_progress(root, STOPPED_FOR_SILENCE);
    builder.release();
    // The call ends its sessions, the one at work among them.
    await_progress(root, "its room ended the session with a turn under way");
    critic.release();
    let (out, err, ok) = call.ended();

    let of_the_builder = losses_told(&err, "builder");
    assert_eq!(of_the_builder.len(), 2, "{err}");
    let second = format!(
        "{}no turn of builder was recorded - {}",
        verb_head(SPEC_HASH),
        of_the_builder[1]
    );
    assert_eq!(failure_line(ok, &err), Some(refusal_line(&second)), "{err}");
    let of_the_critic = losses_told(&err, "critic");
    let [why] = &of_the_critic[..] else {
        panic!("the critic is lost once:\n{err}");
    };
    assert!(why.contains("stayed silent for 3s"), "{why}");
    assert_eq!(losses_told(&err, "tester"), [""; 0], "{err}");

    let builders: Vec<_> = of_the_builder.iter().cloned().map(Some).collect();
    assert_eq!(came_to(root, "builder"), builders);
    assert_eq!(came_to(root, "critic"), [None, Some(why.clone())]);
    assert_eq!(came_to(root, "lens"), [None]);
    let of_the_tester = came_to(root, "tester");
    assert!(of_the_tester.is_empty(), "{of_the_tester:?}");
    let recorded = spawn_events(&critique_events(root));
    let (of, id) = recorded.last().unwrap();
    assert_eq!(of, TYPE_SPAWN_RESULT);
    assert!(id.contains("/seat:critic#"), "it is over past the end");
    let said = [("critic", NOTHING), ("lens", REMARK)];
    assert_eq!(said_turns(root), as_said(&said));
    let printed = said.map(|(seat, words)| format!("{seat}: {words}"));
    assert_eq!(out.lines().collect::<Vec<_>>(), printed);
    assert_eq!(
        session_seats(work.path()),
        ["builder", "builder", "critic", "lens", "tester"]
    );
    assert_eq!(session_files(&scratch).len(), 0, "nothing is left");
}

/// Why the turn of `spawn`, a session the API refused with `rate_limit`, is lost.
fn refused(spawn: &str) -> String {
    let failure = no_result_failure(spawn, "rate_limit", "");
    strip_failure_marker(&rigger::conductor::Error(failure))
}

/// A START THE API REFUSES ONCE (spec 238): given a seat whose first session the API refuses, when its meeting
/// is held, then that turn is on record as failed with the reason the call printed, the seat is started again,
/// and the text is settled with its turn.
#[test]
fn a_seat_the_api_refuses_once_is_on_the_record_and_the_meeting_goes_on() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let (work, path) = stub(&[NOTHING]);
    critique_stub_refused(work.path(), "critic", &[0]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));

    assert!(ok, "the seat is started again; stderr:\n{err}");
    assert_settled_by_the_critic(&out);
    assert_eq!(critique_stub_spawns(work.path()), 2);
    let why = refused(&turn_spawn_id(SPEC_HASH, "critic", 0));
    assert_eq!(losses_told(&err, "critic"), [why.clone()], "{err}");
    assert_eq!(came_to(root, "critic"), [Some(why), None]);
}

/// A SEAT THE API HAD REFUSED AS ANOTHER'S SECOND LOSS ENDS THE CALL (spec 238): given a session that has
/// printed its error result and does not exit, when another seat's session dies twice running, then the call
/// ends, that session with it, and its turn is on record as failed once, with the API's own reason, which the
/// call printed, its launch closed under that class.
#[test]
fn a_seat_refused_but_not_yet_over_as_another_is_lost_twice_is_on_the_record() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, PAIR_WORKFLOW);
    let scratch = root.join("scratch");
    let (work, path) = stub(&[NOTHING]);
    critique_stub_dies(work.path(), "builder", &[0, 0]);
    critique_stub_refused(work.path(), "critic", &[0]);
    let refusal = hold_critique_refusal(work.path(), "critic");
    let builder = hold_critique_turns(work.path(), Some("builder"));
    let call = live_critique(root, &path, &scratch);
    refusal.await_held();
    builder.await_held();
    builder.release();
    let (_, err, ok) = call.ended();

    let of_the_builder = losses_told(&err, "builder");
    assert_eq!(of_the_builder.len(), 2, "{err}");
    let second = format!(
        "{}no turn of builder was recorded - {}",
        verb_head(SPEC_HASH),
        of_the_builder[1]
    );
    assert_eq!(failure_line(ok, &err), Some(refusal_line(&second)), "{err}");
    let why = refused(&turn_spawn_id(SPEC_HASH, "critic", 0));
    assert_eq!(losses_told(&err, "critic"), [why.clone()], "{err}");
    // On a slow machine the refused seat may be started again before the builder is lost twice.
    let came = came_to(root, "critic").into_iter().flatten();
    assert_eq!(came.collect::<Vec<_>>(), [why]);
    let fault = (0, "fault".to_string(), Some("rate_limit".to_string()));
    let closes = critique_closes(root, SPEC_HASH);
    assert!(closes.contains(&fault), "{closes:?}");
    assert_eq!(session_files(&scratch).len(), 0, "nothing is left");
}

/// THE AUTHOR ANSWERS BY A DECISION (spec 229): given a meeting an ended call left with one seat's
/// remark open, the others given it with nothing to add, when the author records a decision that
/// governs the spec, then the next call asks every seat again, those that had nothing to add included,
/// and the text is settled; and a decision recorded after that calls no seat back, the text settled
/// still.
#[test]
fn the_authors_decision_calls_every_seat_back_until_the_text_is_settled_and_none_after() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    init_event_log(root);
    let scratch = root.join("scratch");
    for (seat, words) in SEATS.iter().zip([REMARK, NOTHING, NOTHING, NOTHING]) {
        let turn = SeatTurn {
            spec: SPEC_REL,
            hash: SPEC_HASH,
            seats: &SEATS,
            seat,
            attempt: 0,
        };
        seed_turn(root, turn, words);
    }
    let everyone = SEATS.map(|seat| (seat, NOTHING));
    // The turns of each call, held after a decision of the author's.
    for (call, turns) in [&everyone[..], &[]].into_iter().enumerate() {
        let id = format!("answer-{call}");
        let ruling = json!({"id": id, "summary": "it is so", "governs": [SPEC_REL]});
        emit_decision(root, &ruling);
        let (work, path) = stub(&[NOTHING]);
        let (out, err, ok) = critique(root, SPEC_REL, &path, &scratch);
        assert!(ok, "call {call} exits 0; stderr:\n{err}");
        assert_eq!(
            after_turns(&out, SPEC_HASH, turns),
            Standing::settled(),
            "call {call}"
        );
        assert_eq!(
            critique_stub_spawns(work.path()),
            turns.len(),
            "call {call}"
        );
    }
}

#[test]
fn the_critic_is_the_plan_critique_gates_adversary_else_the_default_review_adversary() {
    for (workflow, critic, persona) in [
        (
            DEFAULT_ADVERSARY_WORKFLOW,
            "critic",
            "You are the CRITIC-PERSONA adversary.",
        ),
        (GATE_AND_DEFAULT_WORKFLOW, "judge", "Judge."),
        (
            LISTED_CRITIC_WORKFLOW,
            "critic",
            "You are the CRITIC-PERSONA adversary.",
        ),
        (LISTED_JUDGE_WORKFLOW, "judge", "Judge."),
    ] {
        let dir = temp_project();
        let root = dir.path();
        scaffold(root, workflow);
        let (work, path) = stub(&[NOTHING]);
        let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));
        assert!(ok, "a workflow naming a critic critiques; stderr:\n{err}");
        let stands = after_turns(&out, SPEC_HASH, &[(critic, NOTHING)]);
        assert_eq!(stands, Standing::settled(), "{out}");
        let system = critique_stub_record(work.path(), CRITIQUE_SYSTEM_PROMPT);
        assert!(
            system.starts_with(persona),
            "the critic opens with {persona:?}:\n{system}"
        );
    }
}

#[test]
fn a_workflow_with_no_critic_is_refused_first_and_no_store_or_graph_is_created() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, NO_CRITIC_WORKFLOW);
    let (work, path) = stub(&[NOTHING]);
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().join("9-demo.md");
    std::fs::write(&outside, "# no criteria\n").unwrap();
    let outside = outside.to_str().unwrap();

    // When a spec outside the repository, with no criteria, is critiqued under no critic ...
    let (out, err, ok) = critique(root, outside, &path, &root.join("scratch"));

    // ... the critic lookup refuses before the spec path or the loop-ready check is reached.
    assert!(!ok, "a workflow with no critic refuses");
    assert!(
        err.contains(&format!(
            "rigger critique: refusing to critique {outside}: the workflow names neither the \
             plan-critique gate's adversary nor an adversary step in defaults.review"
        )),
        "the no-critic refusal names the spec as given and both places a critic is named:\n{err}"
    );
    assert!(
        !err.contains("outside the repository") && !err.contains("loop-ready"),
        "only the first refusal reached is printed:\n{err}"
    );
    assert_eq!(out, "");
    assert_eq!(critique_stub_spawns(work.path()), 0);
    for file in ["events.db", "graph.db", "progress.db"] {
        assert!(
            !rigger_file(root, file).exists(),
            "no {file} is opened or created before the critic lookup passes"
        );
    }
}

/// A list naming no adversary step has no critic, whichever steps it does name.
#[test]
fn a_default_review_listing_no_adversary_step_has_no_critic() {
    for review in [
        "{ steps: [{ lenses: [judge] }, { adjudicator: judge }] }",
        "{ steps: [{ adjudicator: judge }] }",
    ] {
        let dir = temp_project();
        let root = dir.path();
        let workflow = format!(
            "defaults:\n  grounder: nop\n  review: {review}\nstages:\n  a:\n    agent: planner\n    \
             on_pass: none\n"
        );
        scaffold(root, &workflow);
        let (work, path) = stub(&[NOTHING]);
        let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));
        assert!(!ok, "{review} is refused");
        assert_eq!(out, "", "{review}");
        assert_eq!(
            err,
            format!(
                "rigger: rigger critique: refusing to critique {SPEC_REL}: {NO_CRITIC_CLAUSE}\n"
            ),
            "{review}"
        );
        assert_eq!(critique_stub_spawns(work.path()), 0, "{review}");
    }
}

#[test]
fn a_spec_path_that_climbs_above_the_root_is_outside_and_refused_before_the_loop_ready_check() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let (work, path) = stub(&[NOTHING]);
    let climbing = "specs/../../elsewhere.md";
    let (_out, err, ok) = critique(root, climbing, &path, &root.join("scratch"));
    assert!(!ok, "a path climbing above the root is outside it");
    assert!(
        err.contains(&format!(
            "rigger critique: refusing to critique {climbing}: it is outside the repository"
        )),
        "the outside refusal, ahead of reading a spec that does not exist:\n{err}"
    );
    assert!(!err.contains("read spec"), "the spec is never read:\n{err}");
    assert_eq!(critique_stub_spawns(work.path()), 0);
    assert!(!rigger_file(root, "events.db").exists());
}

#[test]
fn a_linked_worktree_is_refused_before_the_critic_lookup() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    let parent = tempfile::tempdir().unwrap();
    let linked = parent.path().join("linked");
    git_ok(
        root,
        &[
            "worktree",
            "add",
            linked.to_str().unwrap(),
            "-b",
            "linked-critique",
        ],
    );
    scaffold(&linked, NO_CRITIC_WORKFLOW);
    let (work, path) = stub(&[NOTHING]);
    let (_out, err, ok) = critique(&linked, SPEC_REL, &path, &linked.join("scratch"));
    assert!(!ok, "a linked worktree is refused");
    let main = std::fs::canonicalize(root).unwrap();
    let linked_canon = std::fs::canonicalize(&linked).unwrap();
    assert!(
        err.contains(&format!(
            "rigger critique: refusing to run from inside a linked worktree ({}) - the main \
             worktree is {}.",
            linked_canon.display(),
            main.display()
        )),
        "the linked-worktree refusal names the verb and both trees:\n{err}"
    );
    assert!(
        !err.contains("names neither"),
        "only the first refusal reached is printed:\n{err}"
    );
    assert_eq!(critique_stub_spawns(work.path()), 0);
    assert!(!rigger_file(&linked, "events.db").exists());
}

#[test]
fn a_project_nested_in_another_repository_is_refused_after_the_critic_lookup() {
    let dir = temp_project();
    let enclosing = dir.path();
    let scratch = enclosing.join("scratchroot");
    let nested = scratch.join("nested-fixture");
    let (work, path) = stub(&[NOTHING]);

    // Under a workflow with no critic, the critic lookup refuses first ...
    scaffold(&nested, NO_CRITIC_WORKFLOW);
    let (_out, err, ok) = critique(&nested, SPEC_REL, &path, &scratch);
    assert!(!ok);
    assert!(
        err.contains("names neither") && !err.contains("disagree on their root"),
        "the critic lookup comes before the one-root check:\n{err}"
    );

    // ... and under a workflow with a critic, the one-root check refuses, naming the verb.
    scaffold(&nested, CRITIC_WORKFLOW);
    let (_out, err, ok) = critique(&nested, SPEC_REL, &path, &scratch);
    assert!(
        !ok,
        "a store and a repository on different roots are refused"
    );
    assert!(
        err.contains(
            "rigger critique: refusing - the store this command would open and the repository \
             git resolved for this directory disagree on their root"
        ),
        "the one-root refusal leads with the verb:\n{err}"
    );
    assert_eq!(critique_stub_spawns(work.path()), 0);
    assert!(!rigger_file(&nested, "events.db").exists());
    assert!(!scratch.join("agent-live").exists() && !scratch.join("agent-stream").exists());
}

#[test]
fn a_scratch_root_inside_another_repository_is_refused_naming_the_verb() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let other = temp_project();
    let (work, path) = stub(&[NOTHING]);
    let (_out, err, ok) = critique(
        root,
        SPEC_REL,
        &path,
        &other.path().join("scratch-elsewhere"),
    );
    assert!(!ok, "a scratch root in another repository is refused");
    assert!(
        err.contains(
            "rigger critique: refusing - the scratch root this command would use belongs to a \
             DIFFERENT repository than the one this command resolved"
        ),
        "the scratch-root refusal leads with the verb:\n{err}"
    );
    assert_eq!(critique_stub_spawns(work.path()), 0);
    assert!(!rigger_file(root, "events.db").exists());
    let elsewhere = other.path().join("scratch-elsewhere");
    assert!(
        !elsewhere.join("agent-live").exists() && !elsewhere.join("agent-stream").exists(),
        "nothing is written into the other repository's scratch tree"
    );
}

#[test]
fn a_graph_that_owes_its_rebuild_refuses_every_call_naming_rigger_setup() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    init_event_log(root);
    emit_decision(root, &json!({"id": "d-1", "summary": "in the graph"}));
    let scratch = root.join("scratch");
    let (_first, first_path) = stub(&[NOTHING]);
    let (_out, err, ok) = critique(root, SPEC_REL, &first_path, &scratch);
    assert!(ok, "the text is settled; stderr:\n{err}");
    common::fixtures::stamp_user_version(
        &rigger_file(root, "graph.db"),
        rigger::contextgraph::sqlite::PROJECTION_VERSION - 1,
    );
    let refusal = rigger::contextgraph::rebuild_owed_refusal("critique");

    // When the graph owes its rebuild, a call on the settled text is refused ...
    let (later, later_path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(root, SPEC_REL, &later_path, &scratch);
    assert!(!ok, "a call on a settled text is refused");
    assert!(err.contains(&refusal), "it names `rigger setup`:\n{err}");
    assert_eq!(out, "", "nothing is said");

    // ... and so is a call on new text, which parks no request and spawns nothing.
    std::fs::write(
        root.join(SPEC_REL),
        SPEC.replace("renders.", "renders now."),
    )
    .unwrap();
    let (out, err, ok) = critique(root, SPEC_REL, &later_path, &scratch);
    assert!(!ok, "a call on new text is refused");
    assert!(err.contains(&refusal), "it names `rigger setup`:\n{err}");
    assert_eq!(out, "");
    assert_eq!(critique_stub_spawns(later.path()), 0);
    assert_eq!(
        critique_events(root).len(),
        2,
        "no request is parked past the first call's one turn"
    );
}

#[test]
fn the_kurrentdb_flag_selects_the_server_backend_and_fabricates_no_local_store() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let (work, path) = stub(&[NOTHING]);
    let scratch = root.join("scratch");
    let state = tempfile::tempdir().unwrap();
    let out = common::cli::rigger_command(
        root,
        &[
            "critique",
            SPEC_REL,
            "--eventstore",
            "kurrentdb",
            "--conn",
            "kurrentdb://127.0.0.1:1/?tls=false",
        ],
        &[
            ("PATH", &path),
            ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
        ],
        state.path(),
    )
    .output()
    .unwrap();
    assert_selected_server(&out, root, "rigger critique --eventstore kurrentdb");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("connect to kurrentdb://127.0.0.1:1/?tls=false"),
        "only a selected server addressed by --conn is dialled - never a refused flag or a \
         missing connection:\n{stderr}"
    );
    assert_eq!(critique_stub_spawns(work.path()), 0, "no seat is started");
}

/// Given a project whose configuration selects no server, when a meeting is held on a KurrentDB
/// server selected by the flags alone, then the seat is handed that selection as `KURRENTDB_CONN`,
/// and the seat's own bound rigger server, started under it, reads what the project's record on that
/// server says of the spec through `rigger_peers`.
#[test]
fn a_server_selected_by_flags_alone_is_handed_to_a_seat_whose_bound_server_reads_it() {
    common::fixtures::with_kurrentdb(|conn| {
        let dir = temp_project();
        let root = dir.path();
        scaffold(root, CRITIC_WORKFLOW);
        let (work, path) = stub(&[NOTHING]);
        let scratch = root.join("scratch");
        let (out, err, ok) = run_rigger_envs(
            root,
            &[
                "critique",
                SPEC_REL,
                "--eventstore",
                "kurrentdb",
                "--conn",
                conn,
            ],
            &[
                ("PATH", &path),
                ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
            ],
        );
        assert!(ok, "the meeting is held on the server; stderr:\n{err}");
        assert_settled_by_the_critic(&out);
        assert!(
            !rigger_file(root, "events.db").exists(),
            "the critique lives on the server, never a local store"
        );
        let handed = critique_stub_record(work.path(), CRITIQUE_CONN);
        assert_eq!(handed, conn, "the seat is handed the flag-selected server");
        let on_the_server = [("KURRENTDB_CONN", conn)];
        let ruled = r#"{"id":"d-server","summary":"s","governs":["specs/9-demo.md"]}"#;
        run_rigger_envs_ok(root, &["emit", "DecisionMade", ruled], &on_the_server);

        // The seat's bound server, under the environment the seat was handed, answers
        // `rigger_peers` from that server.
        let state = tempfile::tempdir().unwrap();
        let spawn = turn_spawn_id(SPEC_HASH, "critic", 0);
        let mut mcp = common::cli::rigger_command(
            root,
            &["mcp", "--spawn", &spawn],
            &[("KURRENTDB_CONN", &handed)],
            state.path(),
        )
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
        let call = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "rigger_peers", "arguments": {"files": [SPEC_REL]}},
        });
        {
            use std::io::Write;
            let mut stdin = mcp.stdin.take().unwrap();
            writeln!(stdin, "{call}").unwrap();
        }
        let answered = mcp.wait_with_output().unwrap();
        let reply = String::from_utf8_lossy(&answered.stdout);
        assert!(
            answered.status.success(),
            "the seat's bound server starts under the handed selection; stderr:\n{}",
            String::from_utf8_lossy(&answered.stderr)
        );
        assert!(
            reply.contains("d-server"),
            "rigger_peers reads the decision from the server:\n{reply}"
        );
    });
}

#[test]
fn a_store_from_before_the_minted_identity_is_migrated_before_the_verbs_first_append() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    seed_store(root);
    // Given history recorded under the legacy basename namespace, then a minted identity ...
    emit(
        root,
        "DecisionMade",
        r#"{"id":"legacy-decision","summary":"pre-mint history","governs":["specs/9-demo.md"]}"#,
    );
    pin_identity(root, "durablemint");
    let (_work, path) = stub(&[NOTHING]);

    // ... when the spec is critiqued ...
    let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));
    assert!(ok, "the meeting is held; stderr:\n{err}");
    assert_settled_by_the_critic(&out);

    // ... the history moved to the minted identity first, so the seat was handed the decision, and
    // the turn is recorded there.
    assert!(
        err.contains("migrated project identity") && err.contains("durablemint"),
        "the verb migrates the identity:\n{err}"
    );
    assert_eq!(run_stream_identity(root), "durablemint");
    assert_eq!(
        run_payloads(root, "DecisionMade").len(),
        2,
        "the legacy decision and the migration's own"
    );
    assert_eq!(
        critique_events(root).len(),
        2,
        "the turn is under durablemint-critique"
    );
    let prompt = requests(root)[0]["prompt"].as_str().unwrap().to_string();
    let legacy = "legacy-decision";
    assert_eq!(handed(&prompt, SPEC, &[legacy]), [legacy]);
}

#[test]
fn critique_is_a_known_command() {
    let dir = temp_project();
    let (_out, err, ok) = run_rigger(dir.path(), &["no-such-command"]);
    assert!(!ok);
    let known = err
        .lines()
        .find_map(|line| line.strip_prefix("known commands: "))
        .unwrap_or_else(|| panic!("an unknown command lists the known ones:\n{err}"));
    assert!(
        known.split(", ").any(|command| command == "critique"),
        "critique is a known command: {known}"
    );
}

// ---------------------------------------------------------------------------------------------
// The spec-positional rule every spec-taking verb shares, the words a concurrent call recorded
// first, an unreadable request on the critique stream, the removal a repo-less project never runs,
// and the store selection handed to a seat from a configured rung and over an ambient one.
// ---------------------------------------------------------------------------------------------

/// Given a project, when the operator hands `rigger run` or `rigger critique` a
/// second spec path or an unknown flag - before or after the spec - then each verb refuses through
/// the one spec-positional rule they share: exactly one stderr line naming the verb and the
/// argument, a non-zero exit, nothing on stdout and nothing written into the project.
#[test]
fn every_spec_taking_verb_refuses_a_second_spec_and_an_unknown_flag_through_the_one_rule() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let (work, path) = stub(&[NOTHING]);
    let scratch = root.join("scratch");
    let envs = [
        ("PATH", path.as_str()),
        ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
    ];
    let rigger_dir = root.join(rigger::config::RIGGER_DIR);
    let before = sorted_dir_names(&rigger_dir);
    for (args, refusal) in [
        (
            ["run", SPEC_REL, "specs/other.md"],
            "run: unexpected second positional argument \"specs/other.md\"",
        ),
        (["run", "--frob", SPEC_REL], "run: unknown flag \"--frob\""),
        (["run", SPEC_REL, "--frob"], "run: unknown flag \"--frob\""),
        (
            ["critique", SPEC_REL, "--frob"],
            "critique: unknown flag \"--frob\"",
        ),
    ] {
        let (out, err, ok) = run_rigger_envs(root, &args, &envs);
        assert_eq!(
            (out.as_str(), err.as_str(), ok),
            (
                "",
                (common::cli::refusal_line(refusal) + "\n").as_str(),
                false
            ),
            "{args:?} refuses through the shared rule, naming its verb"
        );
    }
    assert_eq!(
        sorted_dir_names(&rigger_dir),
        before,
        "a refused argument list writes nothing into the project"
    );
    assert!(!scratch.exists(), "nor anything under the scratch root");
    assert_eq!(critique_stub_spawns(work.path()), 0, "no critic is spawned");
}

/// THE WORDS OF A TURN ARE THE RECORD'S: given two calls that started one seat's turn under one
/// spawn id, when the other call's session records its words while this call's session is still
/// speaking, then this call prints the recorded words, never its own session's, which are recorded
/// beside nothing.
#[test]
fn words_recorded_first_for_a_turn_are_read_back_never_the_sessions_own() {
    let dir = temp_project();
    let root = dir.path().to_path_buf();
    scaffold(&root, CRITIC_WORKFLOW);
    let (work, path) = stub(&[NOTHING]);
    let other = root.clone();
    let held = hold_critique_stub(work.path(), move || {
        let turn = SeatTurn {
            spec: SPEC_REL,
            hash: SPEC_HASH,
            seats: &["critic"],
            seat: "critic",
            attempt: 0,
        };
        seed_turn_words(&other, turn, REMARK);
    });
    let (out, err, ok) = critique(&root, SPEC_REL, &path, &root.join("scratch"));
    held.join().expect("the turn was held and released");
    assert!(ok, "the meeting is held; stderr:\n{err}");
    assert_eq!(
        after_turns(&out, SPEC_HASH, &[("critic", REMARK), ("critic", NOTHING)]),
        Standing::settled(),
        "the recorded remark is the turn, and the seat lets it go when the room is quiet:\n{out}"
    );
    assert_eq!(
        spawn_events(&critique_events(&root)),
        turn_events(SPEC_HASH, &[("critic", 0), ("critic", 1)])
    );
}

/// Given the critique stream holds a spawn request that cannot be read - its attempt cannot be
/// told apart - when a text that owes a turn is critiqued, then the attempt count fails rather than
/// reuse an attempt id: the verb exits non-zero naming the unreadable request, parks no request and
/// starts no session.
#[test]
fn an_unreadable_request_on_the_critique_stream_fails_the_attempt_count_and_starts_nothing() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    seed_critique(
        root,
        &[(TYPE_SPAWN_REQUESTED, json!("not a spawn request"))],
    );
    let (work, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));
    assert!(!ok, "an unreadable request fails the count");
    assert!(
        err.contains(&refusal_line(common::cli::UNREADABLE_CRITIQUE_REQUEST)),
        "the verb names the unreadable request:\n{err}"
    );
    assert_eq!(out, "");
    assert_eq!(critique_stub_spawns(work.path()), 0, "no seat is started");
    assert_eq!(
        critique_events(root).len(),
        1,
        "no request is parked beside the unreadable one"
    );
}

/// Given two calls that raced on one text and minted one spawn id, so the critique stream holds two
/// attempt-0 requests of one seat and no result, when the unchanged text is critiqued again, then
/// neither holds the call, and the seat's next attempt is the number of requests recorded for it, 2,
/// never the number of distinct ids; another seat's attempts are counted apart.
#[test]
fn two_requests_parked_under_one_spawn_id_make_that_seats_next_attempt_two() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    let left = SeatTurn {
        spec: SPEC_REL,
        hash: SPEC_HASH,
        seats: &SEATS,
        seat: "critic",
        attempt: 0,
    };
    seed_turn_start(root, left);
    seed_turn_start(root, left);
    let (_work, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));
    assert!(ok, "the meeting is held; stderr:\n{err}");
    let all = SEATS.map(|seat| (seat, NOTHING));
    assert_eq!(
        after_turns(&out, SPEC_HASH, &all),
        Standing::settled(),
        "{out}"
    );
    let held = [("critic", 2), ("builder", 0), ("tester", 0), ("lens", 0)];
    let mut recorded = spawn_events(&critique_events(root))[2..].to_vec();
    recorded.sort();
    let mut expected = turn_events(SPEC_HASH, &held);
    expected.sort();
    assert_eq!(
        recorded, expected,
        "each seat's one turn, the critic's at attempt 2"
    );
}

/// Given a critic launched and held before its session prints its first line, when `rigger reset
/// --build-cache` runs during that silence, then the critic's liveness marker already stands and
/// its spawn scratch, the persona file the launch wrote, is kept: a hosted spawn is live from its
/// launch, not from its first line.
#[test]
fn a_critic_silent_before_its_first_line_is_live_from_its_launch() {
    let dir = temp_project();
    let root = dir.path().to_path_buf();
    scaffold(&root, CRITIC_WORKFLOW);
    let scratch = root.join("scratch");
    let base = scratch.to_str().unwrap().to_string();
    let unit = critique_unit(SPEC_HASH);
    let spawn = turn_spawn_id(SPEC_HASH, "critic", 0);
    let marker = marker_path(&base, &unit, &spawn).unwrap();
    let container = spawn_scratch_path(&base, &unit, &spawn).unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (work, path) = stub(&[NOTHING]);
    let during = {
        let (root, base, seen) = (root.clone(), base.clone(), seen.clone());
        let (marker, container) = (marker.clone(), container.clone());
        move || {
            let marked = marker.exists();
            let (out, err, ok) = run_rigger_envs(
                &root,
                &["reset", "--build-cache"],
                &[("RIGGER_TMPDIR", base.as_str())],
            );
            *seen.lock().unwrap() = Some((marked, container.exists(), out, err, ok));
        }
    };
    let held = hold_critique_stub(work.path(), during);
    let (_, err, ok) = critique(&root, SPEC_REL, &path, &scratch);
    held.join().expect("the turn was held and released");
    assert!(ok, "the meeting is held; stderr:\n{err}");
    let (marked, kept, out, err, reset_ok) = seen.lock().unwrap().take().unwrap();
    assert!(
        reset_ok,
        "reset --build-cache succeeds; stdout {out:?} stderr {err:?}"
    );
    assert!(
        marked,
        "the critic's marker stands from its launch: {marker:?}"
    );
    assert!(
        kept,
        "a launched critic's scratch is kept before its first line: {container:?}; stdout {out:?}"
    );
}

/// Given a settled text while turns on it and on another text are live, when the text is critiqued
/// again, then the call, which starts nothing, removes the scratch of the ended and
/// the crashed critiques and keeps every live seat's marker and scratch: the reap spares a live
/// critique by the one liveness rule.
#[test]
fn a_call_that_starts_nothing_keeps_every_live_seats_scratch() {
    /// What the critique's stream holds of the row's spawn.
    enum Recorded {
        /// Its request alone: a turn still under way.
        Requested,
        /// Its request and its result: an ended critique.
        Answered,
        /// Nothing: a crashed critique's leftovers.
        Nothing,
    }
    struct Row {
        what: &'static str,
        hash: &'static str,
        attempt: u32,
        recorded: Recorded,
        kept: bool,
    }
    let rows = [
        Row {
            what: "a live turn on the same text",
            hash: SPEC_HASH,
            attempt: 2,
            recorded: Recorded::Requested,
            kept: true,
        },
        Row {
            what: "a live turn on another text",
            hash: "aaaaaaaaaaaaaaaa",
            attempt: 0,
            recorded: Recorded::Requested,
            kept: true,
        },
        Row {
            what: "an ended critique of another text",
            hash: "bbbbbbbbbbbbbbbb",
            attempt: 0,
            recorded: Recorded::Answered,
            kept: false,
        },
        Row {
            what: "a crashed critique with no request",
            hash: "cccccccccccccccc",
            attempt: 0,
            recorded: Recorded::Nothing,
            kept: false,
        },
    ];
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let turn = |hash, attempt| SeatTurn {
        spec: SPEC_REL,
        hash,
        seats: &["critic"],
        seat: "critic",
        attempt,
    };
    seed_turn(root, turn(SPEC_HASH, 0), REMARK);
    seed_turn(root, turn(SPEC_HASH, 1), NOTHING);
    let scratch = root.join("scratch");
    let base = scratch.to_str().unwrap();
    for row in &rows {
        match row.recorded {
            Recorded::Requested => seed_turn_start(root, turn(row.hash, row.attempt)),
            Recorded::Answered => seed_turn(root, turn(row.hash, row.attempt), NOTHING),
            Recorded::Nothing => {}
        }
        let (unit, spawn) = (critique_unit(row.hash), turn(row.hash, row.attempt).id());
        for file in [
            marker_path(base, &unit, &spawn).unwrap(),
            spawn_scratch_path(base, &unit, &spawn).unwrap().join("f"),
        ] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
    }

    let (work, path) = stub(&[NOTHING]);
    let (_, err, ok) = critique(root, SPEC_REL, &path, &scratch);
    assert!(ok, "a call on a settled text exits 0; stderr:\n{err}");
    assert_eq!(critique_stub_spawns(work.path()), 0, "zero spawns");
    for row in &rows {
        let unit = critique_unit(row.hash);
        for area in ["agent-live", "agent-scratch"] {
            assert_eq!(
                scratch.join(area).join(&unit).exists(),
                row.kept,
                "{}: its {area} directory is kept exactly while its turn is live",
                row.what
            );
        }
    }
}

/// Given a project with no git repository holding critique-named liveness and transcript
/// directories under its root and under `RIGGER_TMPDIR`, when its spec is critiqued, then the
/// meeting is held with an empty scratch root and its directory removal is a no-op: every planted
/// directory stays, and nothing new is written under either base.
#[test]
fn a_project_with_no_git_repository_removes_no_critique_directory_under_its_root_or_tmpdir() {
    let dir = temp_repoless_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let tmpdir = root.join("scratch");
    let mut planted = Vec::new();
    for base in [root.to_path_buf(), tmpdir.clone()] {
        for sub in ["agent-live", "agent-stream"] {
            let run = base.join(sub).join(format!("critique-{SPEC_HASH}"));
            std::fs::create_dir_all(&run).unwrap();
            std::fs::write(run.join("left"), "").unwrap();
            planted.push(run);
        }
    }
    let (work, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &tmpdir);
    assert!(ok, "a repo-less project critiques; stderr:\n{err}");
    assert_settled_by_the_critic(&out);
    assert_eq!(critique_stub_spawns(work.path()), 1, "one turn");
    for run in &planted {
        let entries: Vec<std::ffi::OsString> = std::fs::read_dir(run)
            .unwrap_or_else(|e| panic!("{} stays: {e}", run.display()))
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(
            entries,
            [std::ffi::OsString::from("left")],
            "{} is never a repo-less critique's to remove or write into",
            run.display()
        );
    }
}

/// Given a project whose `.rigger/store.conn` selects a KurrentDB server, with no flag and no
/// `KURRENTDB_CONN`, when its spec is critiqued, then each seat is handed that configured server
/// as `KURRENTDB_CONN`; and given an ambient `KURRENTDB_CONN` naming another address, when a spec
/// is critiqued on a server the `--conn` flag selects, then each seat is handed the flagged
/// server over the ambient one - whichever rung selected the server, a seat resolves the store
/// the critique is recorded to.
#[test]
fn a_configured_server_and_a_flagged_one_over_the_ambient_are_both_handed_to_a_seat() {
    common::fixtures::with_kurrentdb(|conn| {
        // A server the per-machine secret file selects.
        let configured = temp_project();
        let root = configured.path();
        scaffold(root, CRITIC_WORKFLOW);
        let secret = rigger_file(root, "store.conn");
        std::fs::write(&secret, conn).unwrap();
        // Unix only: Windows has no mode bits.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let (work, path) = stub(&[NOTHING]);
        let scratch = root.join("scratch");
        let (out, err, ok) = run_rigger_envs(
            root,
            &["critique", SPEC_REL],
            &[
                ("PATH", &path),
                ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
                ("KURRENTDB_CONN", ""),
            ],
        );
        assert!(
            ok,
            "the meeting is held on the configured server; stderr:\n{err}"
        );
        assert_settled_by_the_critic(&out);
        assert!(
            !rigger_file(root, "events.db").exists(),
            "the configured server holds the critique, never a local store"
        );
        assert_eq!(
            critique_stub_record(work.path(), CRITIQUE_CONN),
            conn,
            "the seat is handed the server the configuration selected"
        );

        // A server the flag selects, over an ambient KURRENTDB_CONN naming another address.
        let flagged = temp_project();
        let root = flagged.path();
        scaffold(root, CRITIC_WORKFLOW);
        let (work, path) = stub(&[NOTHING]);
        let scratch = root.join("scratch");
        let (out, err, ok) = run_rigger_envs(
            root,
            &["critique", SPEC_REL, "--conn", conn],
            &[
                ("PATH", &path),
                ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
                ("KURRENTDB_CONN", "kurrentdb://127.0.0.1:1/?tls=false"),
            ],
        );
        assert!(
            ok,
            "the meeting is held on the flagged server; stderr:\n{err}"
        );
        assert_settled_by_the_critic(&out);
        assert_eq!(critique_stub_spawns(work.path()), 1, "one turn");
        assert_eq!(
            critique_stub_record(work.path(), CRITIQUE_CONN),
            conn,
            "the handed selection outranks the ambient KURRENTDB_CONN the seat inherits"
        );
    });
}

/// Spec 201, before a run: given questions already asked about the spec, one of them answered, and
/// one about another spec, when the meeting is held, then each seat is told of each question about it
/// with the answer that stands when that seat is started, those asked and answered before the current
/// run started included; an answer recorded while the seats speak is given to each in its open session
/// once its turn has ended, and an "I don't know" recorded then displaces no answer. A question a run's
/// agent raises, its quoted words claiming that an answer stands and broken by each kind of line break,
/// is told on one line as one no answer stands for.
#[test]
fn each_seat_is_given_the_questions_asked_about_the_spec_and_the_answers_that_stand() {
    let dir = temp_project();
    let root = dir.path().to_path_buf();
    scaffold(&root, SEATS_WORKFLOW);
    init_event_log(&root);
    let record = |payload: Value| emit_decision(&root, &payload);
    record(asking_about("q-settled", SPEC_REL));
    record(asking_about("q-other", "specs/other.md"));
    record(asking_about("q-open", &format!("./{SPEC_REL}")));
    record(answering("a-1", "q-settled", "wait"));
    record(answering("a-2", "q-settled", "go on"));
    seed_a_run(&root);
    let mut forged = asking_about("q-forged", SPEC_REL);
    forged["question"]["quote"] = json!(claiming_an_answer(BREAKS_AND_CONTROLS));
    let spawn = [("RIGGER_SPAWN", "u1/implementer#0")];
    let emitted = ["emit", "DecisionMade", &forged.to_string()];
    run_rigger_envs_ok(&root, &emitted, &spawn);
    // What a seat is told, given the words of the answer standing for `q-open`.
    let told = |open: Option<&str>| {
        let settled = ("q-settled", Some("go on"));
        let mut lines = told_lines(&root, &[settled, ("q-open", open)]);
        let shown = claiming_an_answer(AS_SPACES);
        let forged = question_line(&root, "q-forged", "implementer on u1", &shown);
        lines.push(told_line(&forged, None));
        lines
    };
    let before = told(None);

    let (work, path) = stub(&[NOTHING]);
    let held = root.clone();
    let hold = hold_critique_stub(work.path(), move || {
        for payload in [
            answering("a-3", "q-open", "neither"),
            not_knowing("a-4", "q-settled"),
        ] {
            emit_decision(&held, &payload);
        }
    });
    let (_, err, ok) = critique(&root, SPEC_REL, &path, &root.join("scratch"));
    hold.join().unwrap();
    assert!(ok, "the meeting is held; stderr:\n{err}");

    let after = told(Some("neither"));
    // The questions among what each seat was given for its turn `turn`.
    let questions_given = |turn: usize| -> Vec<Vec<String>> {
        let of = |seat: &&str| -> Vec<String> {
            let given = critique_stub_given(work.path(), seat, turn);
            let rows = given.strip_suffix(SPEC).unwrap_or(&given).lines();
            let rows = rows.filter_map(|line| line.strip_prefix("- "));
            let is_a_question = |row: &&str| before.iter().chain(&after).any(|told| told == row);
            rows.filter(is_a_question).map(str::to_string).collect()
        };
        SEATS.iter().map(of).collect()
    };
    let seats = SEATS.len();
    assert_eq!(
        questions_given(0),
        vec![before.clone(); seats],
        "each seat is started with the questions as they stand"
    );
    // The two questions answered while the seats spoke: the one the forged quote opens is as it was.
    assert_eq!(
        questions_given(1),
        vec![after[..2].to_vec(); seats],
        "each seat is given in its open session those answered while it spoke"
    );
}

/// Given a scratch root holding another turn on the same text, whose transcript's name opens with
/// the critic's attempt 1's sanitized leaf, and a live marker of another text, when the meeting is held
/// on the text, the critic's session started at its attempt 1, then each session's marker, transcripts
/// and spawn scratch go once the meeting has ended, and every other entry stays, with the hash's
/// directories that still hold them.
#[test]
fn a_call_reaps_only_the_sessions_it_held() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, SEATS_WORKFLOW);
    let scratch = root.join("scratch");
    let base = scratch.to_str().unwrap();
    let unit = critique_unit(SPEC_HASH);
    let other = turn_spawn_id(SPEC_HASH, "critic", 10);
    let elsewhere = "fedcba9876543210";
    let transcript = scratch_subpath(base, AGENT_STREAM_SUBDIR, &unit, &other).unwrap();
    let mut planted = vec![
        marker_path(base, &unit, &other).unwrap(),
        std::path::PathBuf::from(format!("{}.0.jsonl", transcript.to_str().unwrap())),
        spawn_scratch_path(base, &unit, &other)
            .unwrap()
            .join("left"),
        marker_path(
            base,
            &critique_unit(elsewhere),
            &turn_spawn_id(elsewhere, "critic", 0),
        )
        .unwrap(),
    ];
    for file in &planted {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "").unwrap();
    }

    let left_by_an_ended_call = SeatTurn {
        spec: SPEC_REL,
        hash: SPEC_HASH,
        seats: &SEATS,
        seat: "critic",
        attempt: 0,
    };
    seed_turn_start(root, left_by_an_ended_call);
    let (work, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &scratch);
    assert!(ok, "the meeting is held; stderr:\n{err}");
    let all = SEATS.map(|seat| (seat, NOTHING));
    assert_eq!(
        after_turns(&out, SPEC_HASH, &all),
        Standing::settled(),
        "{out}"
    );
    assert_eq!(
        critique_stub_spawns(work.path()),
        4,
        "one session of each seat"
    );
    let mut left = Vec::new();
    for area in ["agent-live", "agent-scratch", "agent-stream"] {
        collect_files(&scratch.join(area), &mut left);
    }
    planted.sort();
    assert_eq!(
        left, planted,
        "only the call's own entries go; another turn's and another text's stay"
    );
}

/// A CRITIQUE UNDER ANOTHER CLONE'S SCRATCH ROOT (spec 215): given a clone that critiqued a spec under a
/// scratch root, when another clone critiques under that root, then it is refused, naming both, its
/// seats never started and no store made; and the first clone critiques there again.
#[test]
fn a_critique_under_a_scratch_root_another_clone_works_under_is_refused_naming_both() {
    let [first, second] = [(); 2].map(|()| {
        let clone = temp_git_project_with_commit();
        scaffold(clone.path(), CRITIC_WORKFLOW);
        clone
    });
    let scratch = tempfile::tempdir().unwrap();
    let (work, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(first.path(), SPEC_REL, &path, scratch.path());
    assert!(ok, "{err}");
    assert_settled_by_the_critic(&out);
    assert_eq!(critique_stub_spawns(work.path()), 1);

    let (_, err, ok) = critique(second.path(), SPEC_REL, &path, scratch.path());

    let there = clone_at(first.path()).0;
    let refusal =
        scratch_of_another_clone("rigger critique", second.path(), &there, scratch.path());
    assert_eq!(failure_line(ok, &err), Some(refusal), "{err}");
    assert_eq!(critique_stub_spawns(work.path()), 1, "no seat is started");
    assert!(!rigger_file(second.path(), "events.db").exists());

    let (out, err, ok) = critique(first.path(), SPEC_REL, &path, scratch.path());
    assert!(ok, "{err}");
    assert_eq!(
        after_turns(&out, SPEC_HASH, &[]),
        Standing::settled(),
        "{out}"
    );
}

/// Given a project's `.rigger/workflow.yml` naming a critic, an implementer, a test author and two
/// lenses, when it is read by the reader the product uses, then the meeting seats those personas
/// in that order, whatever order the file spells its stages and panel keys in.
#[test]
fn the_seats_are_read_from_the_projects_workflow_file() {
    let (project, dir) = rigger_dir();
    write_workflow(
        &dir,
        "stages:\n  plan-critique:\n    adjudicator: judge\n    adversary: critic\n    \
         needs: [plan]\n  plan:\n    agent: planner\n    produces: dag\n  implement:\n    \
         agent: worker\n    strategy: fan-out\n    needs: [plan]\ndefaults:\n  review:\n    \
         adjudicator: chair\n    adversary: other\n    lenses: [b, a, worker]\n  \
         test_author: author\n",
    );
    let workflow = rigger::config_store::load_project_workflow(project.path())
        .expect("the workflow file parses")
        .expect("the project has a workflow file");

    assert_eq!(
        rigger::wave::meeting_seats(&workflow),
        ["critic", "worker", "author", "b", "a"]
    );
}
