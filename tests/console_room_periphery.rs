//! Periphery tests for spec 236's Conference room: every spec's meeting, read whole. Meetings are held
//! by the built `rigger critique` over the stand-in seats of its own suite, one that crashes among them, or
//! put on the record in the shapes it leaves where a corner needs one; the built binary's dash is asked
//! for them; and the served page's own script is run under node, over the stand-in browser of `console_page`, for what a person
//! reads of a meeting, what the address opens and what stands in its place with none; for the decisions
//! beside it, each leading to its message and that to the words it was made over; for the
//! orchestrators' messages about the spec, sent by the built `rigger say`; and for what an open room shows
//! of what is recorded meanwhile, whose each question is then among it, of a read that fails and of an
//! earlier moment.

use crate::common;
use crate::console_page::{
    dash_over, drive_page, escaped, json_at, over_the_palette, over_the_room, room_of, told, turn,
    ROOM, WHEN,
};

use common::cli::spec_meeting::{
    critique, deciding, edit_spec, live_critique, scaffold, seats_stub, stub, CRITIC_WORKFLOW,
    PAIR_WORKFLOW, SPEC, SPEC_HASH, SPEC_REL,
};
use common::cli::{
    clone_at, close_as_printed, emit_decision, handed, init_event_log, pin_identity,
    read_run_events, recorded_at, rigger_db, rigger_file, run_rigger_envs_ok, say_with,
    seed_aged_decision, seed_critique, seed_old_pass, seed_on_the_run, seed_turn, seed_turn_start,
    seed_turn_words, temp_project, this_host, typed_now, write_store_conn, HostsRecord, LiveCall,
    SeatTurn, ORCHESTRATOR,
};
use common::fixtures::{
    answering, asking_about, ev_value, handing_over, named, not_knowing, sorted_dir_names, stamped,
    started, wait_until_for, ASKS_THE_AUTHOR, NOTHING, REMARK,
};
use common::repo::{
    critique_stub_dies, end_critique_stub_after_each_turn, hold_critique_turns, StubEnds,
};
use common::served::{body_of, http_probe};
use common::workflow_probe::write_workflow;
use rigger::messages::{self, Act, Named, Passed, Saying};
use rigger::review::{close_decision, turn_spawn_id};
use rigger::run::live::LiveRun;
use rigger::run::stamp::Stamp;
use rigger::spawn::{SpawnResult, TYPE_SPAWN_RESULT};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

/// A seat's turn that adds nothing.
fn nothing(seat: &str) -> Value {
    turn(seat, "nothing", NOTHING)
}

/// The mark of an end by settlement.
fn settled() -> Value {
    json!({"by": null, "kind": "ended", "owed": null})
}

/// `(spec, how it stands)` of each meeting `room` lists, in order.
fn listed(room: &Value) -> Vec<(String, String)> {
    let word = |value: &Value| value.as_str().unwrap().to_string();
    let meetings = room["meetings"].as_array().unwrap().iter();
    meetings
        .map(|m| (word(&m["spec"]), word(&m["stands"])))
        .collect()
}

/// [`listed`]'s pairs, spelled short.
fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
    let pairs = of.iter();
    pairs
        .map(|(spec, stands)| (spec.to_string(), stands.to_string()))
        .collect()
}

/// THE WHOLE MEETING, held by the built verb: a request the seat was started with, a remark, a
/// question, words for the author, its answer, another remark, an edited text with the decision that
/// carried it, and a settlement. The dash tells each in the log's order with who and when, and nothing
/// that was decided after the end; and the page draws just that, each message's words as text.
#[test]
fn a_whole_meeting_is_drawn_in_order_each_message_with_who_and_when() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    init_event_log(root);
    let mut request = deciding("r-1", "what the author asked");
    request["request"] = json!("Make it <b>render</b>.");
    emit_decision(root, &request);

    let marked = "Is <i>this</i> a turn?\n\nI doubt it.";
    let (_work, path) = stub(&[
        marked,
        ASKS_THE_AUTHOR,
        ASKS_THE_AUTHOR,
        REMARK,
        ASKS_THE_AUTHOR,
        NOTHING,
    ]);
    let mut call = live_critique(root, &path, &root.join("scratch"));
    let mut printed = call.waiting("");
    for record in [
        asking_about("q-1", SPEC_REL),
        answering("a-1", "q-1", "go on"),
    ] {
        emit_decision(root, &record);
        printed = call.waiting(&printed);
    }
    let edited = SPEC.replace("The widget renders.", "The widget renders twice.");
    let hash = edit_spec(root, &edited);
    emit_decision(root, &deciding("d-1", "it renders twice"));
    let (out, err, ok) = call.ended();
    assert!(ok, "the call settles the text: {out}\n{err}");
    emit_decision(root, &deciding("d-2", "it landed"));

    let author = clone_at(root).1;
    let over = json!([["critic", ASKS_THE_AUTHOR]]);
    let decision = |id: &str, summary: &str, request: Value, open: Value| {
        json!({"by": author, "kind": "decision", "id": id, "summary": summary, "request": request,
            "answers": null, "closes": false, "open": open})
    };
    let room = room_of(root, None);
    assert_eq!(listed(&room), pairs(&[(SPEC_REL, "settled")]));
    assert_eq!(room["meeting"]["spec"], SPEC_REL);
    assert_eq!(room["meeting"]["stands"], "settled");
    assert_eq!(
        told(root, &room),
        [
            decision(
                "r-1",
                "what the author asked",
                json!("Make it <b>render</b>."),
                json!([])
            ),
            turn("critic", "remark", marked),
            turn("critic", "for_the_author", ASKS_THE_AUTHOR),
            json!({"by": author, "kind": "question", "id": "q-1", "summary": "wait?",
                "quote": "holds\nno work", "recommends": "go on", "choices": [
                    {"choice": "wait", "leads_to": "the piece stops"},
                    {"choice": "go on", "leads_to": "the piece lands"}],
                "is_open": false, "the_owners_since": null}),
            turn("critic", "for_the_author", ASKS_THE_AUTHOR),
            json!({"by": author, "kind": "answer", "id": "a-1",
                "answers": {"question": "q-1", "says": "go on"}, "open": over}),
            turn("critic", "remark", REMARK),
            turn("critic", "for_the_author", ASKS_THE_AUTHOR),
            decision("d-1", "it renders twice", Value::Null, over),
            json!({"by": null, "kind": "text_changed", "from": SPEC_HASH, "to": hash}),
            nothing("critic"),
            settled(),
        ]
    );
    let last = room["meeting"]["entries"].as_array().unwrap().last();
    assert_eq!(room["meetings"][0]["last"], last.unwrap()["when"]);

    let drive = over_the_room(&format!(
        r##"
        const ROOM = {room}, AUTHOR = {author}, MARKED = {marked}, HASH = {hash};
        const OPEN = "Their last words were open then:";
        askedRoom[1](true, ROOM); await settle();
        const when = function(at){{ return new Date(ROOM.meeting.entries[at].when * 1000)
          .toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }}); }};
        same(drawn(), [
          [AUTHOR, "request r-1", when(0), "what the author asked", "Make it <b>render</b>."],
          ["critic", "remark", when(1), MARKED],
          ["critic", "for the author", when(2), {ASKS_THE_AUTHOR:?}],
          [AUTHOR, "question q-1", when(3), "wait?", "About the words: holds\nno work",
            "wait, leading to: the piece stops", "go on, leading to: the piece lands", "Recommends: go on"],
          ["critic", "for the author", when(4), {ASKS_THE_AUTHOR:?}],
          [AUTHOR, "answer to q-1", when(5), "go on", OPEN, "critic"],
          ["critic", "remark", when(6), {REMARK:?}],
          ["critic", "for the author", when(7), {ASKS_THE_AUTHOR:?}],
          [AUTHOR, "decision d-1", when(8), "it renders twice", OPEN, "critic"],
          ["The text changed here, from {SPEC_HASH} to " + HASH + ".", when(9)],
          ["critic", "nothing to add", when(10), {NOTHING:?}],
          ["The meeting ended here: its text was settled.", when(11)],
        ], "the transcript");
        same(saidBy(["roomName", "roomStands"]), ["{SPEC_REL}", "Settled"], "its head");
        "##,
        author = json!(author),
        marked = json!(marked),
        hash = json!(hash),
    ));
    let claim = "a whole meeting is drawn in order";
    drive_page("#/room", "Asia/Tokyo", true, &drive, claim);
}

/// A LOST SEAT, in the built verb's own meeting: given a seat whose session goes silent in mid turn, when
/// the call stops it and starts the seat again, then the room is told of the error the lost session left
/// and then of the turn.
#[test]
fn a_seat_lost_in_mid_turn_shows_the_error_and_then_its_turn() {
    let dir = temp_project();
    let root = dir.path();
    let bounded = CRITIC_WORKFLOW.replacen("defaults:\n", "defaults:\n  max_wall_clock: 3\n", 1);
    scaffold(root, &bounded);
    init_event_log(root);
    let (work, path) = stub(&[NOTHING]);
    let hold = hold_critique_turns(work.path(), Some("critic"));
    let call = live_critique(root, &path, &root.join("scratch"));
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let is_lost = || {
        let room = json_at(&served, ROOM);
        room["meeting"]["entries"][0]["kind"] == "lost"
    };
    assert!(
        wait_until_for(2400, is_lost),
        "the silent session is stopped"
    );
    hold.release();
    let (out, err, ok) = call.ended();
    assert!(ok, "the seat is started again: {out}\n{err}");

    let spawn = turn_spawn_id(SPEC_HASH, "critic", 0);
    let why = format!(
        "spawn {spawn:?} stopped: its agent stream stayed silent for 3s (its max_wall_clock bound) \
         with no result"
    );
    let mut told = told(root, &json_at(&served, ROOM));
    let said = told[0]["why"].take();
    let said = said.as_str().unwrap().split_once(" - no remediation");
    assert_eq!(said.map(|(said, _)| said), Some(&*why));
    let lost = json!({"by": "critic", "kind": "lost", "why": null});
    assert_eq!(told, [lost, nothing("critic"), settled()]);
}

/// A CRASHED SEAT, in the built verb's own meeting (spec 238): given a seat whose session dies in mid turn,
/// when the call starts it again, then the room is told of the loss, with the reason the call printed, and then
/// of the turn.
#[test]
fn a_seat_whose_session_crashes_shows_why_and_then_its_turn() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let (work, path) = stub(&[NOTHING]);
    critique_stub_dies(work.path(), "critic", &[0]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));
    assert!(ok, "the seat is started again: {out}\n{err}");

    let printed = |line: &str| {
        Some(
            line.split_once("no turn of critic was recorded - ")?
                .1
                .to_string(),
        )
    };
    let why = err.lines().find_map(printed).expect("the call says why");
    let lost = json!({"by": "critic", "kind": "lost", "why": why});
    let told = told(root, &room_of(root, Some(SPEC_REL)));
    assert_eq!(told, [lost, nothing("critic"), settled()]);
}

/// The seats of [`PAIR_WORKFLOW`]'s meeting, in order.
const PAIR: [&str; 2] = ["critic", "builder"];

/// The turn `attempt` of `seat` on [`SPEC`]'s text, in a meeting of [`PAIR`].
fn of_the_pair(seat: &str, attempt: u32) -> SeatTurn<'_> {
    SeatTurn {
        spec: SPEC_REL,
        hash: SPEC_HASH,
        seats: &PAIR,
        seat,
        attempt,
    }
}

/// HOW A MEETING STANDS, over the shapes calls leave on the record. A request a later one of its seat's
/// replaced shows nothing; what a dead call asked for reads as asked, with no answer yet, and the
/// meeting as open; and one its author closed reads as closed, over the seat that owed a turn, with a
/// turn asked for before the close and recorded after it standing after the mark. A result that stands
/// ahead of its request is told once, at the request, as its words or as its loss.
#[test]
fn a_meeting_reads_as_the_record_holds_it_whatever_a_call_left() {
    type Seed = fn(&Path);
    let asked = |seat: &str| json!({"by": seat, "kind": "asked"});
    let replaced: Seed = |root| {
        seed_turn_start(root, of_the_pair("critic", 0));
        seed_turn(root, of_the_pair("critic", 1), NOTHING);
        seed_turn(root, of_the_pair("builder", 0), NOTHING);
    };
    let left_open: Seed = |root| {
        seed_turn(root, of_the_pair("critic", 0), NOTHING);
        seed_turn_start(root, of_the_pair("builder", 0));
    };
    let closed: Seed = |root| {
        seed_turn(root, of_the_pair("builder", 0), NOTHING);
        seed_turn(root, of_the_pair("critic", 0), REMARK);
        seed_turn_start(root, of_the_pair("builder", 1));
        emit_decision(root, &close_decision(SPEC_REL, SPEC_HASH));
        let late = SpawnResult::ok(turn_spawn_id(SPEC_HASH, "builder", 1), NOTHING);
        let late = serde_json::to_value(&late).unwrap();
        seed_critique(root, &[(TYPE_SPAWN_RESULT, late)]);
        emit_decision(root, &deciding("d-9", "it landed"));
    };
    let ahead: Seed = |root| {
        seed_turn_words(root, of_the_pair("critic", 0), REMARK);
        let lost = SpawnResult::failed(turn_spawn_id(SPEC_HASH, "builder", 0), "it ended");
        let lost = serde_json::to_value(&lost).unwrap();
        seed_critique(root, &[(TYPE_SPAWN_RESULT, lost)]);
        seed_turn_start(root, of_the_pair("critic", 0));
        seed_turn_start(root, of_the_pair("builder", 0));
    };
    let close = close_decision(SPEC_REL, SPEC_HASH);
    let mut late = nothing("builder");
    late["after_the_end"] = json!(true);
    // (the case, its record, how it stands, what is told; `by` of the close is filled in below)
    let cases: [(&str, Seed, &str, Vec<Value>); 4] = [
        (
            "a request replaced",
            replaced,
            "settled",
            vec![nothing("critic"), nothing("builder"), settled()],
        ),
        (
            "a call that died",
            left_open,
            "open",
            vec![nothing("critic"), asked("builder")],
        ),
        (
            "results ahead of their requests",
            ahead,
            "open",
            vec![
                turn("critic", "remark", REMARK),
                json!({"by": "builder", "kind": "lost", "why": "it ended"}),
            ],
        ),
        (
            "closed by its author",
            closed,
            "closed",
            vec![
                nothing("builder"),
                turn("critic", "remark", REMARK),
                json!({"by": "the author", "kind": "decision", "id": close["id"],
                    "summary": close["summary"], "request": null, "answers": null,
                    "closes": true, "open": [["critic", REMARK]]}),
                json!({"by": null, "kind": "ended", "owed": ["critic", "builder"]}),
                late,
            ],
        ),
    ];
    for (case, seed, stands, mut want) in cases {
        let dir = temp_project();
        let root = dir.path();
        scaffold(root, PAIR_WORKFLOW);
        init_event_log(root);
        seed(root);
        let author = clone_at(root).1;
        for row in want.iter_mut().filter(|row| row["by"] == "the author") {
            row["by"] = json!(author);
        }
        let room = room_of(root, None);
        assert_eq!(listed(&room), pairs(&[(SPEC_REL, stands)]), "{case}");
        assert_eq!(told(root, &room), want, "{case}");
    }
}

/// A CLOSE THE VERB PRINTS ends the meeting it was printed for, and the room says so.
#[test]
fn a_meeting_closed_as_the_call_says_reads_as_closed() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let (_work, path) = stub(&[ASKS_THE_AUTHOR]);
    let mut call = live_critique(root, &path, &root.join("scratch"));
    let waiting = call.waiting("");
    close_as_printed(root, &waiting);
    let (out, err, ok) = call.ended();
    assert!(ok, "the close ends the call: {out}\n{err}");
    let room = room_of(root, None);
    assert_eq!(listed(&room), pairs(&[(SPEC_REL, "closed")]));
    let kinds: Vec<Value> = told(root, &room)
        .iter()
        .map(|e| e["kind"].clone())
        .collect();
    assert_eq!(kinds, ["turn", "decision", "ended"]);
}

/// TWO CLONES ON ONE RECORD: two specs they meet on at once are two meetings, each its own words and
/// none of the other's, and a spec both met on is one. The open one stands first, then the one last
/// spoken in; with none named the room is told of the one last spoken in, open or not.
#[test]
fn two_specs_met_at_once_in_two_clones_are_two_meetings_and_one_met_in_both_is_one() {
    let (one, two) = (temp_project(), temp_project());
    for clone in [&one, &two] {
        scaffold(clone.path(), CRITIC_WORKFLOW);
        pin_identity(clone.path(), "one-project");
    }
    let (first, second) = (one.path(), two.path());
    let record = rigger_file(first, "events.db");
    write_store_conn(second, &format!("sqlite:{}", record.display()));
    const OTHER: &str = ANOTHER;
    std::fs::write(
        second.join(OTHER),
        "# 10 - Another\n\n## Done when\n\n- [ ] it is another\n",
    )
    .unwrap();

    let (work, path) = stub(&[NOTHING]);
    let hold = hold_critique_turns(work.path(), None);
    let call = live_critique(first, &path, &first.join("scratch"));
    hold.await_held();
    let (_others, others_path) = stub(&[ASKS_THE_AUTHOR]);
    let scratch = second.join("scratch");
    // The other clone's meeting begins while the first's turn is under way, and is left waiting.
    let envs = [
        ("PATH", &*others_path),
        ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
    ];
    let mut other = LiveCall::start(second, &["critique", OTHER], &envs);
    other.waiting("");
    hold.release();
    let (out, err, ok) = call.ended();
    assert!(ok, "the first is settled: {out}\n{err}");

    let room = room_of(first, None);
    let both = pairs(&[(OTHER, "open"), (SPEC_REL, "settled")]);
    assert_eq!(listed(&room), both, "the open one first");
    assert_eq!(room["meeting"]["spec"], SPEC_REL, "the last spoken in");
    assert_eq!(told(first, &room), [nothing("critic"), settled()]);
    let room = room_of(second, Some(OTHER));
    assert_eq!(listed(&room), both, "from the other clone");
    let only = turn("critic", "for_the_author", ASKS_THE_AUTHOR);
    assert_eq!(told(first, &room), [only]);
    drop(other);

    // The second clone meets on the first's spec, whose text it holds edited.
    let edited = edit_spec(second, "# 9 - Again\n\n## Done when\n\n- [ ] it is again\n");
    let (_again, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(second, SPEC_REL, &path, &scratch);
    assert!(ok, "the other clone settles its text: {out}\n{err}");
    let room = room_of(first, None);
    assert_eq!(listed(&room), both, "one meeting on the spec both met on");
    let changed = json!({"by": null, "kind": "text_changed", "from": SPEC_HASH, "to": edited});
    let whole = [
        nothing("critic"),
        settled(),
        changed,
        nothing("critic"),
        settled(),
    ];
    assert_eq!(told(first, &room), whole);
}

/// A SEAT ADDED TO THE WORKFLOW LATER leaves a settled meeting settled: the meeting was held with the
/// seats its last request names.
#[test]
fn a_seat_added_to_the_workflow_later_leaves_a_settled_meeting_settled() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let (_work, path) = stub(&[NOTHING]);
    let (out, err, ok) = critique(root, SPEC_REL, &path, &root.join("scratch"));
    assert!(ok, "the text is settled: {out}\n{err}");
    let before = room_of(root, None);
    write_workflow(root, PAIR_WORKFLOW);
    let after = room_of(root, None);
    assert_eq!(listed(&after), pairs(&[(SPEC_REL, "settled")]));
    assert_eq!(after, before);
}

/// ONE SESSION A TURN OR ONE FOR THE WHOLE MEETING, the room is told the same.
#[test]
fn a_meeting_whose_every_turn_had_a_session_of_its_own_is_told_the_same() {
    let held = |ends_each_turn: bool| {
        let dir = temp_project();
        let root = dir.path();
        scaffold(root, PAIR_WORKFLOW);
        // The builder's one remark is all the critic is called back for, so the order is one.
        let (work, path) = seats_stub(&[("builder", &[REMARK, NOTHING])]);
        if ends_each_turn {
            end_critique_stub_after_each_turn(work.path(), StubEnds::Answered);
        }
        let hold = hold_critique_turns(work.path(), Some("builder"));
        let call = live_critique(root, &path, &root.join("scratch"));
        hold.await_held();
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        let spoken = wait_until_for(2400, || {
            told(root, &json_at(&served, ROOM)).contains(&nothing("critic"))
        });
        assert!(spoken, "the critic speaks first");
        hold.release();
        let (out, err, ok) = call.ended();
        assert!(ok, "the text is settled: {out}\n{err}");
        let mut told = told(root, &json_at(&served, ROOM));
        // The two are asked together after the remark, and answer in whichever order.
        let last = told.len() - 1;
        told[2..last].sort_by_key(|entry| entry["by"].to_string());
        told
    };
    let whole = held(false);
    let remark = turn("builder", "remark", REMARK);
    let one_more = [nothing("builder"), nothing("critic"), settled()];
    let expected = [&[nothing("critic"), remark][..], &one_more].concat();
    assert_eq!(whole, expected);
    assert_eq!(held(true), whole);
}

/// WITH NO LOG AND WITH NO MEETING the dash answers none, makes no file by it, and the page says so and
/// names the command that holds one.
#[test]
fn with_no_log_and_with_no_meeting_the_room_says_so_and_makes_no_file() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let none = json!({"meetings": [], "meeting": null});
    let files = || sorted_dir_names(&root.join(".rigger"));
    let before = files();
    assert_eq!(room_of(root, None), none, "no log");
    assert_eq!(files(), before, "the read makes no file");
    init_event_log(root);
    emit_decision(root, &deciding("d-1", "decided, and never met on"));
    assert_eq!(room_of(root, None), none, "a log with no meeting");

    let drive = over_the_room(&format!(
        r##"
        askedRoom[1](true, {none}); await settle();
        const unlisted = document.getElementById("roomUnlisted").textContent;
        same(saidBy(["roomNone", "roomWhole"]), ["No meeting is on record. " +
          "Hold one with rigger critique <spec>. " + unlisted, null], "none");
        same([location.hash, replaced], ["#/room", []], "the address names none");
        "##
    ));
    drive_page("#/room", "UTC", true, &drive, "a room with no meeting");
}

/// A LOG THAT IS GONE takes its meetings with it: a dash that has read one tells of none once its file is
/// removed, and then of what a new one holds and nothing of the old.
#[test]
fn a_log_that_is_gone_leaves_nothing_of_it_in_the_room() {
    let dir = a_meeting_under_way();
    let root = dir.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let list = || listed(&json_at(&served, ROOM));
    assert_eq!(list(), pairs(&[(SPEC_REL, "open")]));
    for file in ["events.db", "events.db-wal", "events.db-shm"] {
        let path = rigger_file(root, file);
        if path.exists() {
            std::fs::remove_file(path).unwrap();
        }
    }
    assert_eq!(list(), pairs(&[]), "its file is removed");
    seed_turn(root, on_another(0), NOTHING);
    assert_eq!(list(), pairs(&[(ANOTHER, "settled")]), "a new log");
}

/// A SPEC IS ASKED FOR BY ITS PATH, whatever that path holds, and the page asks as the dash reads: the
/// meeting on it is the one told, one never met on is told of as none beside the whole list, and a
/// critique recorded before turns were is no meeting. After the open meetings the list holds the one last
/// spoken in first, whatever their paths.
#[test]
fn a_meeting_is_asked_for_by_its_path_and_a_spec_never_met_on_has_none() {
    const ODD: &str = "specs/50% of a+b & c?.md";
    const EARLIER: &str = "specs/1-earlier.md";
    const BEFORE: &str = "specs/2-before.md";
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    let of = |spec, hash| SeatTurn {
        spec,
        hash,
        seats: &["critic"],
        seat: "critic",
        attempt: 0,
    };
    seed_old_pass(root, EARLIER, "0123456789abcdef");
    seed_turn(root, of(ODD, "fedcba9876543210"), REMARK);
    seed_turn(root, of(BEFORE, "00000000000000aa"), NOTHING);
    seed_turn(root, of(SPEC_REL, SPEC_HASH), NOTHING);
    let list = pairs(&[(ODD, "open"), (SPEC_REL, "settled"), (BEFORE, "settled")]);

    for never_met in [EARLIER, "specs/none.md", "specs/50"] {
        let room = room_of(root, Some(never_met));
        assert_eq!(room["meeting"], Value::Null, "{never_met}");
        assert_eq!(listed(&room), list, "beside {never_met}");
    }

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asked = format!("{ROOM}?spec=specs%2F50%25%20of%20a%2Bb%20%26%20c%3F.md");
    let room = json_at(&served, &asked);
    assert_eq!(listed(&room), list);
    assert_eq!(room["meeting"]["spec"], ODD);
    assert_eq!(told(root, &room), [turn("critic", "remark", REMARK)]);

    // The page, led to that meeting from the list, asks with the very request the dash just answered.
    let drive = over_the_room(&format!(
        r##"
        askedRoom[1](true, {room}); await settle();
        askedRoom.length = 0; location.hash = "#/room/meeting/{SPEC_REL}"; await settle();
        askedRoom[0](true, {room}); await settle();
        askedRoom.length = 0; list("roomList")[0].kids[0].click(); await settle();
        same(askedRoom.map(function(asked){{ return asked.url; }}), ["{asked}"], "what the page asks");
        "##
    ));
    let claim = "a meeting is asked for by its path";
    drive_page("#/room", "UTC", true, &drive, claim);
}

/// THE PALETTE OPENS THE ROOM on the dashboard's page, which asks for the meetings and draws the one
/// last spoken in; and the address the Courtroom had names no view.
#[test]
fn the_palette_opens_the_room_and_the_courtrooms_address_is_none() {
    let room = a_room(json!([{"at": 3, "when": WHEN, "by": "lens", "kind": "asked"}]));
    let drive = over_the_palette(&format!(
        r##"
        CORE.palette_commands = function(){{ return {{ commands: [{{ kind: "view", id: "room", label: "Conference room" }}] }}; }};
        same(askedRoom.length, 0, "a view that is not shown asks nothing");
        open(); type("confer"); same(shown()[0], picked(["Conference room", "view"]), "the room is offered");
        press("Enter"); await settle();
        same([overlay.hidden, shownViews(), location.hash], [true, ["room"], "#/room"], "the room is open");
        same(askedRoom.map(function(asked){{ return asked.url; }}), ["{ROOM}"], "and asks for the meetings");
        askedRoom[0](true, {room}); await settle();
        same(document.getElementById("roomTranscript").kids.map(texts),
          [["lens", "asked for a turn, no answer yet", "Jan 1, 2026, 11:30 PM"]], "and draws the last spoken in");
        location.hash = "#/court/u1/2"; await settle();
        same([saidBy(["addressView"]), shownViews()], [["No view of this page is named court."], ["room"]], "the old address");
        "##
    ));
    let claim = "the palette opens the room";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// TWO SEATS ADDRESS THE AUTHOR, A THIRD HAS NOTHING TO ADD, AND THE AUTHOR DECIDES, held by the built
/// verb. The decision names those two and their words, the request made before the first turn stands first
/// and names nobody, and one that the spec landed is not drawn. On the page the decisions stand in a list
/// of their own; a click on one brings its message into view, and one on a seat it names that seat's words,
/// as does a second click, once the reader has scrolled away, though the address stands as it was.
#[test]
fn a_decision_leads_to_its_message_and_that_to_the_words_it_was_made_over() {
    let dir = temp_project();
    let root = dir.path();
    let trio = PAIR_WORKFLOW.replacen("defaults:\n", "defaults:\n  test_author: tester\n", 1);
    scaffold(root, &trio);
    init_event_log(root);
    let mut request = deciding("r-1", "what the author asked");
    request["request"] = json!("Make it render.");
    emit_decision(root, &request);
    let other = "For the author: which <b>widget</b>?";
    let (_work, path) = seats_stub(&[
        ("critic", &[ASKS_THE_AUTHOR, NOTHING]),
        ("builder", &[other, NOTHING]),
    ]);
    let mut call = live_critique(root, &path, &root.join("scratch"));
    call.waiting("");
    emit_decision(root, &deciding("d-1", "the <i>first</i> widget"));
    let (out, err, ok) = call.ended();
    assert!(ok, "the call settles the text: {out}\n{err}");
    emit_decision(root, &deciding("d-2", "it landed"));

    let author = clone_at(root).1;
    let room = room_of(root, None);
    let mut told = told(root, &room);
    // The three are asked together each time, and answer in whichever order.
    told[1..4].sort_by_key(|entry| entry["by"].to_string());
    told[5..8].sort_by_key(|entry| entry["by"].to_string());
    let expected = [
        json!({"by": author, "kind": "decision", "id": "r-1", "summary": "what the author asked",
            "request": "Make it render.", "answers": null, "closes": false, "open": []}),
        turn("builder", "for_the_author", other),
        turn("critic", "for_the_author", ASKS_THE_AUTHOR),
        nothing("tester"),
        json!({"by": author, "kind": "decision", "id": "d-1", "summary": "the <i>first</i> widget",
            "request": null, "answers": null, "closes": false,
            "open": [["critic", ASKS_THE_AUTHOR], ["builder", other]]}),
        nothing("builder"),
        nothing("critic"),
        nothing("tester"),
        settled(),
    ];
    assert_eq!(told, expected);

    let drive = over_the_room(&format!(
        r##"
        const ROOM = {room}, AUTHOR = {author};
        const at = function(entry){{ return new Date(entry.when * 1000)
          .toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }}); }};
        const decided = [ROOM.meeting.entries[0], ROOM.meeting.entries[4]];
        const answer = async function(){{ await settle(); askedRoom[askedRoom.length - 1](true, ROOM); await settle(); }};
        const marked = function(){{ const li = list("roomTranscript").filter(function(li){{
          return li.getAttribute("aria-current") === "true"; }}); same(li.length, 1, "one is marked"); return li[0]; }};
        await answer();
        same(list("roomDecisions").map(texts), [
          ["request r-1", "what the author asked", AUTHOR + ", " + at(decided[0])],
          ["decision d-1", "the <i>first</i> widget", AUTHOR + ", " + at(decided[1])],
        ], "the decisions");
        const isInView = function(li, what){{ same(broughtIntoView === li, true, what + " is in view"); broughtIntoView = null; }};
        // Click what link finds, twice: the click itself goes to the message at the place n, and so does
        // the drawing its address asks for; the second changes no address and asks for nothing.
        const goes = async function(link, n, what){{
          broughtIntoView = null;
          link().click(); isInView(list("roomTranscript")[n], what + ", at the click"); await answer();
          same(marked() === list("roomTranscript")[n], true, what + " is marked"); isInView(marked(), what + ", drawn anew");
          const requests = askedRoom.length;
          link().click(); await settle();
          same(askedRoom.length, requests, "a second click asks for nothing"); isInView(marked(), what + ", at a second click"); }};
        const decision = function(){{ return links(list("roomDecisions")[1])[0]; }};
        await goes(decision, 4, "the decision's message");
        same(location.hash, "#/room/message/" + decided[1].at + "/{SPEC_REL}", "the decision's address");
        same(texts(marked()), [AUTHOR, "decision d-1", at(decided[1]), "the <i>first</i> widget",
          "Their last words were open then:", "critic", "builder"], "its message");
        for (const [seat, words] of [["critic", {ASKS_THE_AUTHOR:?}], ["builder", {other:?}]]) {{
          const turn = ROOM.meeting.entries.findIndex(function(entry){{ return entry.by === seat && entry.words === words; }});
          const named = function(){{ return links(list("roomTranscript")[4]).find(function(a){{ return a.textContent === seat; }}); }};
          await goes(named, turn, "what the " + seat + " said");
          const said = texts(marked());
          same([said[0], said[3]], [seat, words], "the words of the " + seat);
          broughtIntoView = null;
          links(marked())[0].click(); await settle(); isInView(marked(), "by the time of the " + seat + "'s message");
        }}
        "##,
        author = json!(author),
    ));
    let claim = "a decision leads to its message and that to the words it was made over";
    drive_page("#/room", "Asia/Tokyo", true, &drive, claim);
}

/// WHAT THE LIST OF DECISIONS HOLDS: each record that decides something, named for what it is, a decision, a
/// request, a close or an answer, one that is a decision and an answer once; and neither an answer that is
/// not known, a question, a turn nor an orchestrator's message. With none the room says so, and with no
/// meeting drawn there is no list.
#[test]
fn the_list_holds_each_record_that_decides_something_named_for_what_it_is() {
    let entry = |at: u64, of: Value| {
        let mut entry = json!({"at": at, "when": WHEN, "by": "mia"});
        let row = entry.as_object_mut().unwrap();
        row.extend(of.as_object().unwrap().clone());
        entry
    };
    let decision = |id: &str, request: Value, answers: Value, closes: bool| {
        json!({"kind": "decision", "decides": true, "id": id, "summary": format!("{id} says"),
            "request": request, "answers": answers, "closes": closes, "open": []})
    };
    let answer = |says: Value| json!({"kind": "answer", "decides": says.is_string(), "id": "a", "answers": {"question": "q-1", "says": says}, "open": []});
    let turn = json!({"kind": "turn", "says": "remark", "words": REMARK, "earlier_text": null,
        "after_the_end": false});
    let said = json!({"kind": "message", "id": "message-1", "text": "hi", "reply_to": null});
    let question = json!({"kind": "question", "id": "q-1", "summary": "wait?", "quote": "holds",
        "choices": [], "recommends": "go on", "answered": {"question": "q-1", "says": "after it"}});
    let none = a_room(json!([entry(1, turn.clone()), entry(2, said.clone())]));
    let of_all = a_room(json!([
        entry(1, decision("r-1", json!("make it"), Value::Null, false)),
        entry(2, turn),
        entry(3, question),
        entry(4, answer(Value::Null)),
        entry(5, answer(json!("go on"))),
        entry(6, said),
        entry(
            7,
            decision(
                "d-1",
                Value::Null,
                json!({"question": "q-1", "says": "stop"}),
                false
            )
        ),
        entry(8, decision("d-2", Value::Null, Value::Null, true)),
        entry(9, json!({"kind": "ended", "owed": []})),
    ]));
    let mut absent = none.clone();
    absent["meeting"] = Value::Null;
    let drive = over_the_room(&format!(
        r##"
        const last = async function(answer){{ await settle(); askedRoom[askedRoom.length - 1](true, answer); await settle(); }};
        await last({of_all});
        const BY = "mia, Jan 1, 2026, 11:30 PM";
        same(list("roomDecisions").map(texts), [
          ["request r-1", "r-1 says", BY], ["answer to q-1", "go on", BY],
          ["decision d-1, and answer to q-1", "d-1 says", BY], ["close d-2", "d-2 says", BY],
        ], "the list");
        same(drawn()[2].some(function(said){{ return said.includes("after it"); }}), true, "the answer a question alone tells");
        same(saidBy(["roomUndecided"]), [null], "with some");
        tab("room"); await last({none});
        same([list("roomDecisions").length, saidBy(["roomUndecided"])], [0, ["Nothing was decided yet."]], "with none");
        same(document.getElementById("roomDecided").hidden, false, "the list stands");
        location.hash = "#/room/meeting/specs/none.md"; await last({absent});
        same(document.getElementById("roomDecided").hidden, true, "with no meeting drawn");
        "##
    ));
    let claim = "the list holds each record that decides something";
    drive_page("#/room", "UTC", true, &drive, claim);
}

/// THE ORCHESTRATORS' MESSAGES, sent by the built `rigger say` around and during a meeting the built verb
/// holds: one about the spec by its number, one by its file and the answer to the first are told where they
/// were sent, each with who sent it. One sent before the first turn, one after the settlement of a text that
/// had changed, one about another spec and one with no label are not.
#[test]
fn a_message_about_the_spec_in_mid_meeting_is_told_with_its_answer_and_no_other_is() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, CRITIC_WORKFLOW);
    init_event_log(root);
    let say = |who: &str, flags: &[&str], labels: &[&str], text: &str| {
        say_with(root, &[(ORCHESTRATOR, who)], flags, labels, text)
    };
    say("docs", &[], &["spec:9"], "before the meeting");
    let (_work, path) = stub(&[ASKS_THE_AUTHOR, NOTHING]);
    let mut call = live_critique(root, &path, &root.join("scratch"));
    call.waiting("");
    let ask = say("docs", &["--ask"], &["spec:9"], "does it <b>hide</b>?");
    let by_file = format!("file:{SPEC_REL}");
    let told_of = say("docs", &[], &[&by_file], "it is read here too");
    let answer = say("engine", &["--answers", &ask], &[], "it does");
    say(
        "docs",
        &[],
        &["spec:90", "file:specs/90-other.md"],
        "another",
    );
    say("docs", &[], &[], "about nothing");
    let hash = edit_spec(
        root,
        &SPEC.replace("The widget renders.", "The widget hides."),
    );
    emit_decision(root, &deciding("d-1", "it hides"));
    let (out, err, ok) = call.ended();
    assert!(ok, "the call settles the text: {out}\n{err}");
    say("docs", &[], &["spec:9", &by_file], "after the settlement");

    let message = |by: &str, id: &str, text: &str, reply_to: Value| json!({"by": by, "kind": "message", "id": id, "text": text, "reply_to": reply_to});
    let author = clone_at(root).1;
    assert_eq!(
        told(root, &room_of(root, None)),
        [
            turn("critic", "for_the_author", ASKS_THE_AUTHOR),
            message("docs", &ask, "does it <b>hide</b>?", Value::Null),
            message("docs", &told_of, "it is read here too", Value::Null),
            message("engine", &answer, "it does", json!(ask)),
            json!({"by": author, "kind": "decision", "id": "d-1", "summary": "it hides",
                "request": null, "answers": null, "closes": false,
                "open": [["critic", ASKS_THE_AUTHOR]]}),
            json!({"by": null, "kind": "text_changed", "from": SPEC_HASH, "to": hash}),
            nothing("critic"),
            settled(),
        ]
    );
}

/// NO ORCHESTRATOR'S OWN WORDS: given a meeting under way, when an agent of a run says something about the
/// spec by the built `rigger say`, and rigger itself and the owner's word are on the record about it too, then
/// none is told, though each stands beside an orchestrator's message with the same label, which is.
#[test]
fn what_an_agent_rigger_itself_or_the_owner_says_about_the_spec_is_not_told() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, PAIR_WORKFLOW);
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let whose = ["r-1", &*clone, &*host, "docs"];
    seed_on_the_run(root, started(whose));
    seed_turn(root, of_the_pair("critic", 0), REMARK);

    let by_file = format!("file:{SPEC_REL}");
    let labels = ["spec:9", &by_file];
    let agent = handed(whose, "u1/implementer#0");
    say_with(root, &agent, &[], &labels, "an agent's");
    let live = |run: &str| LiveRun {
        run: run.to_string(),
        orchestrator: "docs".to_string(),
    };
    let passed = Passed {
        line: "row-1".to_string(),
        at: UNIX_EPOCH,
        answers: None,
    };
    for (act, text) in [
        (Act::Meets([live("r-1"), live("r-2")]), "rigger's own"),
        (Act::Passes(passed), "the owner's word"),
    ] {
        let saying = Saying {
            text: text.to_string(),
            about: labels.iter().map(|label| label.parse().unwrap()).collect(),
            act,
        };
        let by = Stamp::of_clone(&clone, &host, Some("docs".to_string()));
        let (_, event) = messages::sent(
            &uuid::Uuid::new_v4().to_string(),
            &saying,
            &by,
            None,
            None,
            &Named::new(),
            &BTreeMap::new(),
        );
        seed_on_the_run(root, stamped(event, whose));
    }
    let docs = [(ORCHESTRATOR, "docs")];
    let own = say_with(root, &docs, &[], &labels, "an orchestrator's");

    let on_record = read_run_events(root);
    let sent: Vec<String> = (on_record.iter().filter_map(messages::message))
        .map(|message| message.text)
        .collect();
    let all = [
        "an agent's",
        "rigger's own",
        "the owner's word",
        "an orchestrator's",
    ];
    assert_eq!(sent, all, "each is on the record as a message");
    assert_eq!(
        told(root, &room_of(root, None)),
        [
            turn("critic", "remark", REMARK),
            json!({"by": "docs", "kind": "message", "id": own, "text": "an orchestrator's",
                "reply_to": null}),
        ]
    );
}

/// ONE RECORD THAT IS A DECISION AND AN ANSWER, a shape `rigger emit` refuses and a log may hold, is told
/// once: as the decision it is, with what it answers and the words that were open when it was made.
#[test]
fn a_record_that_is_a_decision_and_an_answer_is_told_once() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, PAIR_WORKFLOW);
    init_event_log(root);
    seed_turn(root, of_the_pair("critic", 0), ASKS_THE_AUTHOR);
    seed_turn(root, of_the_pair("builder", 0), NOTHING);
    emit_decision(root, &asking_about("q-1", SPEC_REL));
    let mut both = deciding("d-1", "it goes on");
    both["answer"] = answering("d-1", "q-1", "go on")["answer"].take();
    let (clone, name) = clone_at(root);
    let whose = ["", &*clone, &*this_host(), &*name];
    seed_on_the_run(root, stamped(ev_value("DecisionMade", both), whose));

    let told = told(root, &room_of(root, None));
    let kinds: Vec<&Value> = told.iter().map(|entry| &entry["kind"]).collect();
    assert_eq!(kinds, ["turn", "turn", "question", "decision"]);
    assert_eq!(
        told[3],
        json!({"by": name, "kind": "decision", "id": "d-1", "summary": "it goes on",
            "request": null, "answers": {"question": "q-1", "says": "go on"}, "closes": false,
            "open": [["critic", ASKS_THE_AUTHOR]]})
    );
}

/// A room of three meetings and one of them whole, `entries` its messages, at [`WHEN`].
fn a_room(entries: Value) -> Value {
    json!({
        "meetings": [
            {"spec": "specs/2 b?.md", "stands": "open", "last": WHEN - 60},
            {"spec": "specs/1-a.md", "stands": "closed", "last": WHEN},
            {"spec": "specs/3-c.md", "stands": "settled", "last": WHEN - 86400},
        ],
        "meeting": {"spec": "specs/1-a.md", "stands": "closed", "entries": entries},
    })
}

/// WHAT A MESSAGE SAYS OF ITSELF beyond who, what and when: that nobody is recorded for it, the earlier
/// text a late turn was made on, that it came after the end, why a session was lost, that no answer is
/// here yet, an answer that is not known, one record that decides and answers, and over whom an author
/// closed. The time is the reader's own.
#[test]
fn each_message_says_what_is_recorded_of_it_and_what_is_not() {
    let at = |at: u64, by: Value, of: Value| {
        let mut entry = json!({"at": at, "when": WHEN, "by": by});
        let row = entry.as_object_mut().unwrap();
        row.extend(of.as_object().unwrap().clone());
        entry
    };
    let turn = |earlier: Value, late: bool| {
        json!({"kind": "turn", "says": "remark", "words": REMARK, "earlier_text": earlier,
            "after_the_end": late})
    };
    let decision = |answers: Value| {
        json!({"kind": "decision", "id": "d-1", "summary": "it stays", "request": null,
            "answers": answers, "closes": false, "open": []})
    };
    // (an entry, the texts drawn of it after who, what and when)
    let when = "Jan 2, 2026, 8:30 AM";
    let cases = [
        (
            at(1, Value::Null, decision(Value::Null)),
            json!(["not recorded who", "decision d-1", when, "it stays"]),
        ),
        (
            at(
                2,
                json!("mia"),
                decision(json!({"question": "q-1", "says": "go on"})),
            ),
            json!([
                "mia",
                "decision d-1, and answer to q-1",
                when,
                "it stays",
                "go on"
            ]),
        ),
        (
            at(
                3,
                json!("mia"),
                json!({"kind": "answer", "id": "a-1", "answers": {"question": "q-1", "says": null},
                    "open": []}),
            ),
            json!(["mia", "answer to q-1", when, "The answer is not known."]),
        ),
        (
            at(4, json!("lens"), turn(json!("abc"), false)),
            json!([
                "lens",
                "remark",
                when,
                "Made on an earlier text, abc.",
                REMARK
            ]),
        ),
        (
            at(
                5,
                json!("lens"),
                json!({"kind": "lost", "why": "it ran <b>out</b>"}),
            ),
            json!([
                "lens",
                "session ended in an error",
                when,
                "it ran <b>out</b>"
            ]),
        ),
        (
            at(6, json!("lens"), json!({"kind": "asked"})),
            json!(["lens", "asked for a turn, no answer yet", when]),
        ),
        (
            at(
                7,
                Value::Null,
                json!({"kind": "ended", "owed": ["critic", "lens"]}),
            ),
            json!([
                "The author closed the meeting here. Owing a turn: critic, lens.",
                when
            ]),
        ),
        (
            at(8, Value::Null, json!({"kind": "ended", "owed": []})),
            json!(["The author closed the meeting here.", when]),
        ),
        (
            at(9, json!("lens"), turn(Value::Null, true)),
            json!([
                "lens",
                "remark",
                when,
                "Asked for before the meeting ended and recorded after.",
                REMARK
            ]),
        ),
        (
            at(
                10,
                json!("docs"),
                json!({"kind": "message", "id": "message-7", "text": "it <b>lands</b>\ntoday",
                    "reply_to": null}),
            ),
            json!([
                "docs",
                "orchestrator's message-7",
                when,
                "The seats were not given this.",
                "it <b>lands</b>\ntoday"
            ]),
        ),
        (
            at(
                11,
                json!("docs"),
                json!({"kind": "message", "id": "message-8", "text": "yes",
                    "reply_to": "message-7"}),
            ),
            json!([
                "docs",
                "orchestrator's message-8, answering message-7",
                when,
                "The seats were not given this.",
                "yes"
            ]),
        ),
    ];
    let (entries, texts): (Vec<Value>, Vec<Value>) = cases.into_iter().unzip();
    let room = a_room(json!(entries));
    let drive = over_the_room(&format!(
        r##"
        askedRoom[1](true, {room}); await settle();
        same(drawn(), {texts}, "each message");
        "##,
        texts = json!(texts),
    ));
    let claim = "each message says what is recorded of it";
    drive_page("#/room", "Asia/Tokyo", true, &drive, claim);
}

/// THE ADDRESS OPENS THE MEETING AND THE MESSAGE. With none named, the meeting the dash answers with is
/// drawn and takes the address's place, so the room does not leave it; the list leads to each; a message
/// leads to its own address, which marks it; and a meeting or a message that is not on record is said
/// not to be. The moment the slider is at stays in each address, and each is asked for at it.
#[test]
fn a_meeting_and_a_message_each_have_an_address() {
    let message = |at: u64| {
        json!({"at": at, "when": WHEN, "by": "lens", "kind": "turn", "says": "remark",
            "words": format!("words {at}"), "earlier_text": null, "after_the_end": false})
    };
    let room = a_room(json!([message(3), message(9)]));
    let mut other = room.clone();
    other["meeting"] = json!({"spec": "specs/2 b?.md", "stands": "open", "entries": [message(5)]});
    let mut absent = room.clone();
    absent["meeting"] = Value::Null;
    let drive = over_the_room(&format!(
        r##"
        const ROOM = {room}, OTHER = {other}, ABSENT = {absent};
        const marked = function(){{ return list("roomTranscript").map(function(li){{ return li.getAttribute("aria-current"); }}); }};
        const last = async function(url, answer){{ await settle(); const asked = askedRoom[askedRoom.length - 1];
          same(asked.url, url, "what is asked"); asked(true, answer); await settle(); }};
        const JAN = "Jan 1, 2026, ";
        same(askedRoom.map(function(asked){{ return asked.url; }}), ["{ROOM}?at=1", "{ROOM}?at=1"], "none is named");
        askedRoom[1](true, ROOM); await settle();
        same([location.hash, replaced], ["#/room/meeting/specs/1-a.md?at=1", ["#/room/meeting/specs/1-a.md?at=1"]], "it is named");
        same(saidBy(["roomName", "roomStands", "roomSaid"]), ["specs/1-a.md", "Closed by its author", null], "and drawn");
        same(meetings(), [["specs/2 b?.md", "Open", "last word " + JAN + "11:29 PM"],
          [">", "specs/1-a.md", "Closed by its author", "last word " + JAN + "11:30 PM"],
          ["specs/3-c.md", "Settled", "last word Dec 31, 2025, 11:30 PM"]], "the list");
        await last("{ROOM}?spec=specs%2F1-a.md&at=1", ROOM);
        same(replaced.length, 1, "a named one stays");

        list("roomList")[0].kids[0].click();
        await last("{ROOM}?spec=specs%2F2%20b%3F.md&at=1", OTHER);
        same([location.hash, drawn()], ["#/room/meeting/specs/2 b%3F.md?at=1", [["lens", "remark", JAN + "11:30 PM", "words 5"]]], "the list leads there");
        const link = function(e){{ return e.tagName === "A" ? e : e.kids.map(link).find(Boolean); }};
        link(list("roomTranscript")[0]).click();
        await last("{ROOM}?spec=specs%2F2%20b%3F.md&at=1", OTHER);
        same([location.hash, marked()], ["#/room/message/5/specs/2 b%3F.md?at=1", ["true"]], "a message leads to itself");

        location.hash = "#/room/message/4/specs/1-a.md?at=1";
        await last("{ROOM}?spec=specs%2F1-a.md&at=1", ROOM);
        same([marked(), saidBy(["roomSaid"])], [[null, null],
          ["This meeting holds no message at the address given."]], "one it does not hold");
        location.hash = "#/room/meeting/specs/none.md?at=1";
        await last("{ROOM}?spec=specs%2Fnone.md&at=1", ABSENT);
        same(saidBy(["roomSaid"]), ["No meeting on specs/none.md had begun by this moment."], "one not met on by then");
        location.hash = "#/room/meeting/specs/none.md";
        await last("{ROOM}?spec=specs%2Fnone.md", ABSENT);
        same([saidBy(["roomName", "roomStands", "roomSaid"]), drawn()],
          [[null, null, "No meeting on specs/none.md is on record."], []], "a spec never met on");
        same(meetings().length, 3, "the list stands");
        location.hash = "#/room/elsewhere";
        await last("{ROOM}", ROOM);
        same([location.hash, saidBy(["roomSaid", "roomName"])], ["#/room/elsewhere",
          ["This address names no meeting and no message.", null]], "an address of neither");
        "##
    ));
    let claim = "a meeting and a message each have an address";
    drive_page("#/room?at=1", "UTC", true, &drive, claim);
}

/// The spec a second meeting is held on.
const ANOTHER: &str = "specs/10-other.md";

/// The critic's turn `attempt` in a meeting on [`ANOTHER`], which it holds alone.
fn on_another(attempt: u32) -> SeatTurn<'static> {
    SeatTurn {
        spec: ANOTHER,
        hash: "fedcba9876543210",
        seats: &["critic"],
        seat: "critic",
        attempt,
    }
}

/// A project on whose record [`SPEC_REL`] was met on by [`PAIR`], its critic having said [`REMARK`].
fn a_meeting_under_way() -> tempfile::TempDir {
    let dir = temp_project();
    scaffold(dir.path(), PAIR_WORKFLOW);
    init_event_log(dir.path());
    seed_turn(dir.path(), of_the_pair("critic", 0), REMARK);
    dir
}

/// `drive` over the room opened at the meeting on [`SPEC_REL`], with `URL`, what the page asks of it,
/// `FIRST`, the answer it has drawn, `last`, which answers the last request with a room, `again`, which lets
/// the pause after an answer pass and answers what is then asked, and `more`, what the room says of messages
/// further down.
fn over_the_meeting(first: &Value, drive: &str) -> String {
    over_the_room(&format!(
        r##"
        const URL = "{ROOM}?spec=" + encodeURIComponent("{SPEC_REL}"), FIRST = {first};
        const last = async function(answer){{ askedRoom[askedRoom.length - 1](true, answer); await settle(); }};
        const again = async function(answer, what){{ const before = askedRoom.length;
          same(elapse(), [3000], "how long after an answer, " + what); await settle();
          same(askedRoom.slice(before).map(function(asked){{ return asked.url; }}), [URL], "what is asked, " + what);
          await last(answer); }};
        const more = function(){{ return saidBy(["roomMore"])[0]; }};
        await last(FIRST);
        {drive}"##
    ))
}

/// WITH THE PAGE OPEN, what other processes record appears with no reload: given the room shown, when a turn,
/// a decision, a new meeting and last an orchestrator's message about the spec are recorded, each is in the
/// next answer of the dash that was up before them, which the page asks for by itself. The meeting shown
/// stays the one shown and what stood keeps its elements. A reader at the last message is kept at the last;
/// one further up is not moved and is told that there is more, until they reach it.
#[test]
fn what_others_record_appears_in_the_open_room_and_moves_no_reader_further_up() {
    let dir = a_meeting_under_way();
    let root = dir.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asked = format!("{ROOM}?spec={}", escaped(SPEC_REL));
    let read = || json_at(&served, &asked);

    let first = read();
    seed_turn(root, of_the_pair("builder", 0), ASKS_THE_AUTHOR);
    let turned = read();
    emit_decision(root, &deciding("d-1", "it renders once"));
    let decided = read();
    seed_turn(root, on_another(0), REMARK);
    let begun = read();
    let docs = [(ORCHESTRATOR, "docs")];
    let sent = say_with(root, &docs, &[], &["spec:9"], "it is read here too");
    let told_of = read();

    let author = clone_at(root).1;
    let whole = [
        turn("critic", "remark", REMARK),
        turn("builder", "for_the_author", ASKS_THE_AUTHOR),
        json!({"by": author, "kind": "decision", "id": "d-1", "summary": "it renders once",
            "request": null, "answers": null, "closes": false,
            "open": [["critic", REMARK], ["builder", ASKS_THE_AUTHOR]]}),
        json!({"by": "docs", "kind": "message", "id": sent, "text": "it is read here too",
            "reply_to": null}),
    ];
    for (room, holds) in [
        (&first, 1),
        (&turned, 2),
        (&decided, 3),
        (&begun, 3),
        (&told_of, 4),
    ] {
        assert_eq!(told(root, room), whole[..holds]);
    }
    let alone = pairs(&[(SPEC_REL, "open")]);
    let both = pairs(&[(ANOTHER, "open"), (SPEC_REL, "open")]);
    assert_eq!([listed(&decided), listed(&begun)], [alone, both]);

    let drive = over_the_meeting(
        &first,
        &format!(
            r##"
            const MORE = "More was said below";
            const room = document.getElementById("room"), transcript = function(){{ return list("roomTranscript"); }};
            const end = function(){{ return transcript()[transcript().length - 1]; }};
            const opening = transcript()[0];
            const words = function(){{ return drawn().map(function(texts){{ return texts[3]; }}); }};
            broughtIntoView = null;
            await again(FIRST, "nothing recorded");
            same([words(), broughtIntoView, more()], [[{REMARK:?}], null, null], "nothing recorded");

            await again({turned}, "a turn");
            same(words(), [{REMARK:?}, {ASKS_THE_AUTHOR:?}], "a turn appears");
            same([broughtIntoView === end(), more()], [true, null], "a reader at the last is kept at the last");

            room.bottom = 500; end().bottom = 501.5; broughtIntoView = null;
            await again({decided}, "a decision");
            same(words(), [{REMARK:?}, {ASKS_THE_AUTHOR:?}, "it renders once"], "a decision appears");
            same(list("roomDecisions").length, 1, "and stands in the list");
            same([broughtIntoView, more()], [null, MORE], "a reader further up is not moved and is told");

            end().bottom = 900;
            await again({begun}, "a new meeting");
            same(meetings().map(function(one){{ return one.slice(0, 2); }}),
              [["{ANOTHER}", "Open"], [">", "{SPEC_REL}"]], "a new meeting appears and the one shown stays");
            same([location.hash, words().length, broughtIntoView, more()], ["#/room/meeting/{SPEC_REL}", 3, null, MORE], "where the page is");

            end().bottom = 501; room.fire("scroll");
            same(more(), null, "the reader has reached the last");
            end().bottom = 900;
            await again({told_of}, "a message");
            same(words()[3], "The seats were not given this.", "a message appears");
            same([broughtIntoView, more()], [null, MORE], "and the reader is told of it");
            same(transcript()[0] === opening, true, "what stood is not drawn anew");
            document.getElementById("roomMore").click();
            same(broughtIntoView === end(), true, "a click goes to the last");

            end().bottom = 900; list("roomList")[1].kids[0].click(); await settle();
            same(askedRoom[askedRoom.length - 1].url, "{ROOM}?spec=specs%2F10-other.md", "another meeting is opened");
            const other = {told_of}; other.meeting.spec = "{ANOTHER}"; other.meeting.entries[3].at += 9;
            await last(other);
            same([more(), transcript()[0] === opening], [null, false], "and is drawn from its start, with nothing missed");
            "##,
        ),
    );
    let claim = "what others record appears in the open room";
    drive_page(
        &format!("#/room/meeting/{SPEC_REL}"),
        "UTC",
        true,
        &drive,
        claim,
    );
}

/// WHOSE EACH QUESTION IS (spec 241), in the room of a dash that was up before any was asked: given one raised
/// before rigger marked those of a terminal, one an agent raised and one raised at the terminal, the first two
/// are the orchestrator's and the third the owner's since then. An "I don't know" moves none; a handing over by
/// the built `rigger emit` makes the agent's the owner's since that, and is told with its reason; an answer
/// makes its question nobody's; and one handed over once the meeting has ended, which is no message of it, is
/// the owner's too. Each earlier moment holds what was so then, and a dash started now tells the same. The page
/// says each in words of its own, and draws the handing over as no answer that is not known.
#[test]
fn a_question_says_whose_it_is_and_one_handed_to_the_owner_says_why() {
    let dir = a_meeting_under_way();
    let root = dir.path();
    let (clone, host) = (clone_at(root).0, this_host());
    let whose = ["r-1", &*clone, &*host, "docs"];
    seed_on_the_run(root, started(whose));
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asked = format!("{ROOM}?spec={}", escaped(SPEC_REL));
    // Each question of `room`: its id, whether it is open and since when it is the owner's.
    let questions = |room: &Value| -> Vec<Value> {
        let entries = room["meeting"]["entries"].as_array().unwrap().iter();
        let questions = entries.filter(|entry| entry["kind"] == "question");
        let whose = |of: &Value| json!([of["id"], of["is_open"], of["the_owners_since"]]);
        questions.map(whose).collect()
    };
    let mut stood: Vec<(u64, Value)> = Vec::new();
    let mut reads = |case: &str, whose: [Value; 3]| -> Value {
        let room = json_at(&served, &asked);
        assert_eq!(questions(&room), whose, "{case}");
        let last = read_run_events(root).last().unwrap().position;
        stood.push((last, room.clone()));
        room
    };

    let long_ago = Duration::from_secs(7200);
    seed_aged_decision(root, &asking_about("q-old", SPEC_REL), long_ago);
    let of_the_agent = asking_about("q-agent", SPEC_REL).to_string();
    let agent = handed(whose, "u1/implementer#0");
    run_rigger_envs_ok(root, &["emit", "DecisionMade", &of_the_agent], &agent);
    emit_decision(root, &asking_about("q-typed", SPEC_REL));
    emit_decision(root, &named(not_knowing("a-1", "q-agent"), "sam"));
    let open = |id: &str| json!([id, true, null]);
    let his = |id: &str, since: &str| json!([id, true, recorded_at(root, since)]);
    let typed = his("q-typed", "q-typed");
    let raised = reads("raised", [open("q-old"), open("q-agent"), typed.clone()]);

    let because = "only he\n<b>knows</b>";
    let hands = handing_over("h-1", "q-agent", because);
    emit_decision(root, &named(hands, "lead"));
    let agents = his("q-agent", "h-1");
    let now = [open("q-old"), agents.clone(), typed];
    let handed_over = reads("handed over", now);
    emit_decision(root, &answering("a-2", "q-typed", "go on"));
    let settles = json!(["q-typed", false, null]);
    let now = [open("q-old"), agents.clone(), settles.clone()];
    let answered = reads("answered", now.clone());
    let tail = &told(root, &answered)[4..];
    assert_eq!(
        tail[..2],
        [
            json!({"by": "sam", "kind": "answer", "id": "a-1", "open": [],
                "answers": {"question": "q-agent", "says": null}}),
            json!({"by": "lead", "kind": "answer", "id": "h-1", "open": [],
                "answers": {"question": "q-agent", "says": null,
                    "for_the_owner": because}}),
        ],
        "a handing over is told with its reason"
    );

    seed_turn(root, of_the_pair("builder", 0), NOTHING);
    seed_turn(root, of_the_pair("critic", 1), NOTHING);
    let ended = json_at(&served, &asked);
    assert_eq!(ended["meeting"]["stands"], "settled");
    assert_eq!(questions(&ended), now, "the meeting ended");
    emit_decision(root, &handing_over("h-2", "q-old", "it is his"));
    let since = his("q-old", "h-2");
    let late = reads("handed over after the end", [since, agents, settles]);
    let entries = |room: &Value| room["meeting"]["entries"].as_array().unwrap().len();
    assert_eq!(entries(&late), entries(&ended), "which is no message of it");
    for (at, room) in &stood[..3] {
        let then = json_at(&served, &format!("{asked}&at={at}"));
        assert_eq!(then, *room, "as it stood at {at}");
    }
    assert_eq!(room_of(root, None), late, "a dash started now");

    let drive = over_the_meeting(
        &raised,
        &format!(
            r##"
            const LATE = {late};
            const at = function(kind, id){{ const n = LATE.meeting.entries.findIndex(function(entry){{
              return entry.kind === kind && entry.id === id; }}); return list("roomTranscript")[n]; }};
            const since = function(id){{ const of = LATE.meeting.entries.find(function(entry){{ return entry.id === id; }});
              return new Date(of.the_owners_since).toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }}); }};
            const whose = function(id){{ return at("question", id).kids.filter(function(k){{ return k.className === "hint"; }})
              .map(function(k){{ return k.textContent; }}); }};
            const ofNobody = whose("q-old"), his = whose("q-typed");
            same([ofNobody.length, whose("q-agent")], [1, ofNobody], "two are the orchestrator's");
            same([his.length, his[0] === ofNobody[0]], [1, false], "the owner's reads apart");
            await again({handed_over}, "a handing over");
            same([whose("q-old"), whose("q-typed")], [ofNobody, his], "the others stand");
            same([whose("q-agent").length, whose("q-agent")[0].includes(since("q-agent"))], [1, true], "the owner's, since when");
            const [unknown, hands] = ["a-1", "h-1"].map(function(id){{ return texts(at("answer", id)); }});
            same([hands[0], hands.slice(3)], ["lead", [{because}]], "who handed it over, and why");
            same([unknown[1], hands[1]].map(function(says){{ return says.includes("q-agent"); }}), [true, true], "of which question");
            same([hands[1] === unknown[1], hands[3] === unknown[3]], [false, false], "and no answer that is not known");
            same(list("roomDecisions").length, 0, "it decides nothing");
            await again({answered}, "an answer");
            same([whose("q-typed"), list("roomDecisions").length], [[], 1], "a settled one is nobody's");
            await again(LATE, "a handing over after the end");
            same([whose("q-old").length, whose("q-old")[0].includes(since("q-old"))], [1, true], "the owner's too");
            "##,
            because = json!(because),
        ),
    );
    let claim = "a question says whose it is";
    let address = format!("#/room/meeting/{SPEC_REL}");
    drive_page(&address, "UTC", true, &drive, claim);
}

/// THE OWNER'S ANSWER IS TOLD AS AN ANSWER (spec 241), in the room of a dash that was up before it: given three
/// questions asked in mid meeting, when a line he typed is passed on by the built `rigger say` for the first,
/// an "I don't know" for the second and a word that answers nothing, and the third is answered by `rigger emit`
/// under his name, then each answer is told once, as his, whoever passed it on, with the words open then where
/// it settles its question; the second question is the orchestrator's again; and the word is not told. The page
/// draws them so, and lists the two that settle one among the decisions.
#[test]
fn an_answer_of_the_owners_is_told_and_listed_as_his_and_his_other_words_are_not() {
    let dir = a_meeting_under_way();
    let (root, host) = (dir.path(), HostsRecord::new());
    for id in ["q-1", "q-2", "q-3"] {
        emit_decision(root, &asking_about(id, SPEC_REL));
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let read = || json_at(&served, &format!("{ROOM}?spec={}", escaped(SPEC_REL)));
    let first = read();
    let passes_on = |text: &str, answers: &[&str]| -> Value {
        host.writes("s-1", &[typed_now(text, text)]);
        let args = [&["say", "--json", "--owner"], answers].concat();
        let printed = run_rigger_envs_ok(root, &args, &host.hands("s-1"));
        serde_json::from_str::<Value>(&printed).unwrap()["id"].take()
    };
    let says = "go <b>on</b>,\nwithout it";
    let settles = passes_on(says, &["--answers", "q-1"]);
    let unknown = passes_on("I don't know", &["--answers", "q-2"]);
    passes_on("a word to all", &[]);
    emit_decision(root, &named(answering("a-3", "q-3", "stop"), "Owner"));

    let room = read();
    let his = |id: &Value, question: &str, says: Value| {
        let open = says.is_string().then(|| json!(["critic", REMARK]));
        json!({"by": "the owner", "kind": "answer", "id": id, "open": Vec::from_iter(open),
            "answers": {"question": question, "says": says}})
    };
    let answers = [
        his(&settles, "q-1", json!(says)),
        his(&unknown, "q-2", Value::Null),
        his(&json!("a-3"), "q-3", json!("stop")),
    ];
    assert_eq!(told(root, &room)[4..], answers);
    let whose = room["meeting"]["entries"].as_array().unwrap()[1..4].iter();
    let whose = whose.map(|of| json!([of["is_open"], of["the_owners_since"]]));
    let nobodys = json!([false, null]);
    assert_eq!(
        whose.collect::<Vec<_>>(),
        [nobodys.clone(), json!([true, null]), nobodys]
    );
    assert_eq!(room_of(root, None), room, "a dash started now");

    let drive = over_the_meeting(
        &first,
        &format!(
            r##"
            same(list("roomDecisions").length, 0, "premise: nothing is decided");
            await again({room}, "his answers");
            const told = drawn().slice(4);
            same(told.map(function(one){{ return [one[0], one[3]]; }}).filter(function(_, n){{ return n !== 1; }}),
              [["the owner", {says}], ["the owner", "stop"]], "his words, whole and as text");
            same([told.length, told[1][0], told[1].includes("I don't know")], [3, "the owner", false], "and what he does not know");
            same(list("roomDecisions").map(function(li){{ return texts(li).slice(0, 2); }}),
              [["answer to q-1", {says}], ["answer to q-3", "stop"]], "those that settle a question are listed");
            "##,
            says = json!(says),
        ),
    );
    let claim = "the owner's answer is told and listed";
    let address = format!("#/room/meeting/{SPEC_REL}");
    drive_page(&address, "UTC", true, &drive, claim);
}

/// A READ THAT FAILS leaves what was drawn and says since when and why: given a turn recorded and then a
/// record that cannot be read, the dash says why, and its next read that succeeds holds the turn. The page
/// keeps the transcript, names the first of the reads that failed, and with the next answer says nothing of
/// them and shows the turn. With nothing drawn yet it says the same of the meetings alone.
#[test]
fn a_read_that_fails_keeps_the_transcript_and_the_next_one_shows_what_was_recorded() {
    let dir = a_meeting_under_way();
    let root = dir.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let first = json_at(&served, ROOM);
    seed_turn(root, of_the_pair("builder", 0), NOTHING);
    write_store_conn(root, "no such store");
    let failed = http_probe(&served, ROOM).expect("the dash answers");
    assert!(
        failed.starts_with("HTTP/1.1 500 "),
        "the record cannot be read: {failed}"
    );
    std::fs::remove_file(rigger_file(root, "store.conn")).unwrap();
    let next = json_at(&served, ROOM);
    assert_eq!(
        told(root, &next),
        [turn("critic", "remark", REMARK), nothing("builder")]
    );

    let hash = format!("#/room/meeting/{SPEC_REL}");
    let drive = over_the_meeting(
        &first,
        &format!(
            r##"
            const WHY = {why};
            const fails = async function(at){{ Date.now = function(){{ return at * 1000; }};
              same(elapse(), [3000], "asked again"); await settle();
              askedRoom[askedRoom.length - 1](false, WHY); await settle(); }};
            const stood = drawn(), room = document.getElementById("room"), said = document.getElementById("roomTranscript").kids;
            Object.assign(room, {{ bottom: 500, scrollTop: 100 }}); said[said.length - 1].bottom = 500;
            document.getElementById("roomFoot").top = 440;
            for (const at of [{WHEN}, {WHEN} + 3600]) {{
              await fails(at);
              same(room.scrollTop, 160, "the last is brought above the words that stand over the end, once");
              same([drawn(), saidBy(["roomNone", "roomFailed"])], [stood, [null, "The meetings could not be read since " +
                "Jan 1, 2026, 11:30 PM: " + WHY + ". What is shown was read before."]], "what was drawn stands");
              same(document.getElementById("roomWhole").hidden, false, "in sight");
            }}
            await again({next}, "a read that succeeds");
            same([drawn().length, saidBy(["roomFailed"])], [2, [null]], "the turn shows and nothing is said");
            await fails({WHEN} + 7200);
            same(saidBy(["roomFailed"])[0].slice(0, 59), "The meetings could not be read since Jan 2, 2026, 1:30 AM: ", "a later failure is a new one");
            "##,
            why = json!(body_of(&failed)),
        ),
    );
    drive_page(&hash, "UTC", true, &drive, "a read that fails is said");

    let drive = over_the_room(&format!(
        r##"
        Date.now = function(){{ return {WHEN} * 1000; }};
        askedRoom[1](false, "the store is <down>"); await settle();
        same([saidBy(["roomNone", "roomFailed"]), document.getElementById("roomWhole").hidden], [[null,
          "The meetings could not be read since Jan 1, 2026, 11:30 PM: the store is <down>."], true], "nothing was drawn");
        "##
    ));
    drive_page("#/room", "UTC", true, &drive, "a first read that fails");
}

/// ASKED AGAIN, THE DASH READS NO EVENT IT HAS READ. Given a meeting with a decision and a message it has told
/// of, and then every record of the log made one that no read can take in, it answers the room and the
/// project's messages the same when nothing was recorded since and when a decision about something else was; a turn recorded then stands after what it
/// held. A dash started now, which has to read them all, cannot answer.
#[test]
fn asked_again_the_dash_reads_no_event_of_a_meeting_it_has_read() {
    let dir = a_meeting_under_way();
    let root = dir.path();
    emit_decision(root, &deciding("d-1", "it renders once"));
    say_with(root, &[(ORCHESTRATOR, "docs")], &[], &[], "said to all");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let messages = || json_at(&served, "/api/console/messages");
    let first = json_at(&served, ROOM);
    assert_eq!(told(root, &first).len(), 2, "the turn and the decision");
    let said = messages();
    assert_eq!(said["messages"][0]["text"], "said to all");

    let unreadable = "UPDATE events SET meta = X'ff'";
    let log = rigger_db(root, "events.db");
    assert!(log.execute(unreadable, []).unwrap() >= 3, "all of it");
    assert_eq!(json_at(&served, ROOM), first, "nothing was recorded since");
    assert_eq!(messages(), said, "nor of the messages");
    let elsewhere = json!({"id": "d-2", "summary": "of another", "governs": [ANOTHER]});
    seed_on_the_run(root, ev_value("DecisionMade", elsewhere));
    assert_eq!(json_at(&served, ROOM), first, "a decision about another");
    assert_eq!(messages(), said, "which is no message");

    seed_turn(root, of_the_pair("builder", 0), NOTHING);
    let room = json_at(&served, ROOM);
    let entries = |room: &Value| room["meeting"]["entries"].as_array().unwrap().clone();
    let (held, now) = (entries(&first), entries(&room));
    assert_eq!(now[..held.len()], held, "what it held stands");
    assert_eq!(now.len(), held.len() + 1, "and one turn after it");
    assert_eq!([&now[2]["by"], &now[2]["words"]], ["builder", NOTHING]);

    let state = tempfile::tempdir().unwrap();
    let (_other, anew) = dash_over(root, state.path());
    let refused = http_probe(&anew, ROOM).expect("the dash answers");
    assert!(refused.starts_with("HTTP/1.1 500 "), "{refused}");
}

/// WHAT IS RECORDED BEFORE A MEETING BEGINS IS SHOWN ONCE IT DOES, by the dash that was up all along: given
/// one asked after each of a decision about the spec, a question about it and its answer, each with a record
/// no meeting hears after it, when the first turn is taken then the three stand before it, and a dash started
/// then tells the same. Until then there is no meeting.
#[test]
fn an_open_room_shows_a_new_meeting_with_what_was_recorded_before_it_began() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, PAIR_WORKFLOW);
    init_event_log(root);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let none = json!({"meetings": [], "meeting": null});
    for heard in [
        deciding("d-1", "it renders once"),
        asking_about("q-1", SPEC_REL),
        answering("a-1", "q-1", "go on"),
    ] {
        emit_decision(root, &heard);
        emit_decision(root, &json!({"id": "d-0", "summary": "of nothing"}));
        seed_old_pass(root, SPEC_REL, SPEC_HASH);
        assert_eq!(json_at(&served, ROOM), none, "after {heard}");
    }

    seed_turn(root, of_the_pair("critic", 0), REMARK);
    let room = json_at(&served, ROOM);
    let held: Vec<Value> = (told(root, &room).iter())
        .map(|entry| json!([entry["kind"], entry["id"], entry["words"]]))
        .collect();
    assert_eq!(
        held,
        [
            json!(["decision", "d-1", null]),
            json!(["question", "q-1", null]),
            json!(["answer", "a-1", null]),
            json!(["turn", null, REMARK]),
        ]
    );
    assert_eq!(room, room_of(root, None), "a dash started now");
}

/// AT A MOMENT the dash tells what was recorded by then and nothing later. Given a meeting settled by its
/// second turn and another begun after it, then at the first turn the room holds that turn and not the
/// second, the meeting as open, and not the other; at the place before it that turn is still awaited; at the
/// second the meeting is settled; and before the first request there is none. What is recorded after
/// changes no answer. A moment that is no number is refused.
#[test]
fn at_a_moment_the_room_holds_what_was_recorded_by_then() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, PAIR_WORKFLOW);
    init_event_log(root);
    seed_turn(root, of_the_pair("critic", 0), NOTHING);
    seed_turn(root, of_the_pair("builder", 0), NOTHING);
    seed_turn(root, on_another(0), REMARK);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let named =
        |spec: &str, at: u64| json_at(&served, &format!("{ROOM}?spec={}&at={at}", escaped(spec)));
    let live = json_at(&served, &format!("{ROOM}?spec={}", escaped(SPEC_REL)));
    let place = |entry: usize| live["meeting"]["entries"][entry]["at"].as_u64().unwrap();
    let (first, second) = (place(0), place(1));

    let asked = json!({"by": "critic", "kind": "asked"});
    let by_then = [
        (first - 1, "open", vec![asked]),
        (first, "open", vec![nothing("critic")]),
        (
            second,
            "settled",
            vec![nothing("critic"), nothing("builder"), settled()],
        ),
    ];
    for (at, stands, entries) in &by_then {
        let room = named(SPEC_REL, *at);
        assert_eq!(listed(&room), pairs(&[(SPEC_REL, stands)]), "at {at}");
        assert_eq!(room["meeting"]["stands"], *stands, "at {at}");
        assert_eq!(told(root, &room), *entries, "at {at}");
    }
    let last_by_then = json_at(&served, &format!("{ROOM}?at={second}"));
    assert_eq!(
        last_by_then,
        named(SPEC_REL, second),
        "the last spoken in by then"
    );
    assert_eq!(named(ANOTHER, second)["meeting"], Value::Null, "not begun");
    let none = json!({"meetings": [], "meeting": null});
    assert_eq!(named(SPEC_REL, first - 2), none, "before the first request");

    let before = by_then.iter().map(|(at, ..)| named(SPEC_REL, *at));
    let before: Vec<Value> = before.collect();
    seed_turn(root, on_another(1), NOTHING);
    emit_decision(root, &deciding("d-1", "decided later"));
    for ((at, ..), before) in by_then.iter().zip(before) {
        assert_eq!(named(SPEC_REL, *at), before, "at {at}, after a later turn");
    }
    let refused = http_probe(&served, &format!("{ROOM}?at=noon")).unwrap();
    assert!(refused.starts_with("HTTP/1.1 400 "), "{refused}");
}

/// RESULTS THAT STAND AHEAD OF THEIR REQUESTS, told by the dash that was up before them: given a seat's words
/// and a session of the other found silent, both recorded before either was asked for, there is no meeting
/// until the first request, where the words are told; the loss is told at its own request; the seat lost
/// reads as asked only once it is asked again; and a decision then leads to the words at their request. At
/// each of those moments the same is told afterwards, and a dash started then tells the same.
#[test]
fn an_open_room_tells_a_result_ahead_of_its_request_once_it_is_asked_for() {
    let dir = temp_project();
    let root = dir.path();
    scaffold(root, PAIR_WORKFLOW);
    init_event_log(root);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let none = json!({"meetings": [], "meeting": null});
    let (critic, builder) = (of_the_pair("critic", 0), of_the_pair("builder", 0));
    seed_turn_words(root, critic, REMARK);
    assert_eq!(
        json_at(&served, ROOM),
        none,
        "words of a turn not asked for"
    );
    let silent = SpawnResult::liveness_fault(builder.id(), "it went silent", "hang");
    let silent = serde_json::to_value(&silent).unwrap();
    seed_critique(root, &[(TYPE_SPAWN_RESULT, silent)]);
    assert_eq!(json_at(&served, ROOM), none, "a loss of one not asked for");

    let words = turn("critic", "remark", REMARK);
    let lost = json!({"by": "builder", "kind": "lost", "why": "it went silent"});
    let asked = json!({"by": "builder", "kind": "asked"});
    let decision = json!({"by": clone_at(root).1, "kind": "decision", "id": "d-1",
        "summary": "it renders once", "request": null, "answers": null, "closes": false,
        "open": [["critic", REMARK]]});
    let (again, decided) = (
        of_the_pair("builder", 1),
        deciding("d-1", "it renders once"),
    );
    // (what is recorded next, all that is told from then on)
    type Step<'a> = (&'a dyn Fn(), Vec<Value>);
    let steps: [Step; 4] = [
        (&|| seed_turn_start(root, critic), vec![words.clone()]),
        (
            &|| seed_turn_start(root, builder),
            vec![words.clone(), lost.clone()],
        ),
        (
            &|| seed_turn_start(root, again),
            vec![words.clone(), lost.clone(), asked.clone()],
        ),
        (
            &|| emit_decision(root, &decided),
            vec![words, lost, asked, decision],
        ),
    ];
    let mut by_then = Vec::new();
    for (record, tells) in steps {
        record();
        let room = json_at(&served, ROOM);
        assert_eq!(listed(&room), pairs(&[(SPEC_REL, "open")]));
        assert_eq!(told(root, &room), tells);
        let entries = room["meeting"]["entries"].as_array().unwrap();
        by_then.push((entries.last().unwrap()["at"].clone(), room));
    }
    for (at, room) in &by_then {
        let then = json_at(&served, &format!("{ROOM}?at={at}"));
        assert_eq!(then, *room, "as it stood at {at}");
    }
    assert_eq!(room_of(root, None), by_then[3].1, "a dash started now");
}

/// STEPPING BACK WITH THE SLIDER asks for the room at that moment, once, since nothing recorded later
/// changes it: what lands then asks for nothing and changes nothing shown, and an answer of the present
/// that comes late is not drawn. While one answer is awaited each further move is one request after it.
/// Where no meeting had begun the room says so, and back at the last moment it is live again.
#[test]
fn the_slider_moves_the_room_and_a_turn_that_lands_then_changes_nothing_shown() {
    let message = |at: u64| {
        json!({"at": at, "when": WHEN, "by": "lens", "kind": "turn", "says": "remark",
            "words": format!("words {at}"), "earlier_text": null, "after_the_end": false})
    };
    let room = |entries: Value| {
        let mut room = a_room(entries);
        room["meeting"]["spec"] = json!(SPEC_REL);
        room
    };
    let [then, now, later] =
        [&[1][..], &[1, 4], &[1, 4, 5]].map(|at| room(at.iter().map(|at| message(*at)).collect()));
    let drive = over_the_meeting(
        &now,
        &format!(
            r##"
            const THEN = {then}, NONE = {{ meetings: [], meeting: null }};
            const words = function(){{ return drawn().map(function(texts){{ return texts[3]; }}); }};
            const urls = function(from){{ return askedRoom.slice(from).map(function(asked){{ return asked.url; }}); }};
            push("DecisionMade"); await settle();
            same(urls(2), [], "a record while live asks for nothing at once");
            same(elapse(), [3000], "live"); await settle();
            slide(1); await settle();
            same(urls(2), [URL], "the answer of the present is awaited");
            await last(FIRST);
            same([urls(3), words()], [[URL + "&at=1"], ["words 1", "words 4"]], "then the moment is asked for");
            broughtIntoView = null;
            await last(THEN);
            same(words(), ["words 1"], "what was said by then");

            same(elapse(), [3000], "the pause after an answer"); await settle();
            push("DecisionMade"); await settle();
            same([urls(4), elapse(), words()], [[], [], ["words 1"]], "nothing is asked and nothing changes");

            slide(2); await settle(); slide(3); slide(4); await settle();
            same(urls(4), [URL + "&at=2"], "one is under way");
            await last(THEN);
            same(urls(5), [URL + "&at=4"], "then one for the last move");
            slide(0); await settle();
            askedRoom[5](true, FIRST); await settle();
            same(words(), ["words 1"], "an answer of a later moment is not drawn");
            await last(NONE);
            same([saidBy(["roomNone"]), document.getElementById("roomWhole").hidden],
              [["No meeting had begun by this moment."], true], "before any meeting");
            askedRoom.length = 0; key("End"); await settle();
            same(urls(0), [URL], "live again"); await last(FIRST);
            same([words(), elapse()], [["words 1", "words 4"], [3000]], "and asked again by itself");

            await settle(); document.getElementById("room").bottom = 500;
            const further = function(){{ list("roomTranscript").forEach(function(li){{ li.bottom = 900; }}); }};
            further(); await last({later}); same([more(), words().length], ["More was said below", 3], "a reader further up is told");
            further(); slide(4); await settle(); await last(FIRST);
            same([more(), words().length], [null, 2], "and no more once back before it");
            "##
        ),
    );
    let claim = "the slider moves the room";
    drive_page(
        &format!("#/room/meeting/{SPEC_REL}"),
        "UTC",
        true,
        &drive,
        claim,
    );
}

/// AN ADDRESSED MESSAGE is gone to when its address is opened, by load, or by going back to the room, and not
/// as the room is read again, by itself or once a closed stream is open again, so a reader who has scrolled
/// away stays there. It stays marked, and keeps its element where a seat asked before it has answered since.
#[test]
fn an_addressed_message_is_gone_to_once_and_not_as_the_room_is_read_again() {
    let message = |at: u64| {
        json!({"at": at, "when": WHEN, "by": "lens", "kind": "turn", "says": "remark",
            "words": format!("words {at}"), "earlier_text": null, "after_the_end": false})
    };
    let asked = json!({"at": 2, "when": WHEN, "by": "critic", "kind": "asked"});
    let one = a_room(json!([asked, message(3), message(9)]));
    let two = a_room(json!([message(3), message(9), message(12)]));
    let drive = over_the_room(&format!(
        r##"
        const ONE = {one}, TWO = {two};
        const room = document.getElementById("room"); room.bottom = 500;
        const last = async function(answer){{ await settle(); askedRoom[askedRoom.length - 1](true, answer); await settle();
          list("roomTranscript").forEach(function(li){{ li.bottom = 900; }}); }};
        const marked = function(){{ return list("roomTranscript").filter(function(li){{ return li.getAttribute("aria-current"); }}); }};
        const went = function(want, when){{ same(broughtIntoView && texts(broughtIntoView)[3], want, "gone to, " + when);
          broughtIntoView = null; same(marked().map(texts).map(function(texts){{ return texts[3]; }}), ["words 3"], "marked, " + when); }};
        await last(ONE); went("words 3", "at the load"); const li = marked()[0];
        same(elapse(), [3000], "asked again"); await last(TWO); went(null, "read again");
        same([marked()[0] === li, drawn().length], [true, 3], "what stood keeps its element");
        source.readyState = EventSource.CLOSED; const before = askedRoom.length; source.onerror(); await settle();
        same(askedRoom.length, before + 1, "asked once the stream is open again");
        await last(ONE); went(null, "the stream open again");
        tab("plan"); await settle(); location.hash = "#/room/message/3/specs/1-a.md";
        await last(ONE); went("words 3", "back from another view");
        "##
    ));
    let claim = "an addressed message is gone to once";
    drive_page("#/room/message/3/specs/1-a.md", "UTC", true, &drive, claim);
}

/// A READER TAKEN FURTHER UP IS NO LONGER AT THE LAST: given one at the last message of a meeting, when they open a
/// longer one, a message further up in it, or from its last one further up, and the view is then made smaller, then they stay where
/// that led; at the last they are brought back to it.
#[test]
fn a_reader_who_opens_a_message_further_up_stays_there_as_the_room_is_made_smaller() {
    let message = |at: u64| {
        json!({"at": at, "when": WHEN, "by": "lens", "kind": "turn", "says": "remark",
            "words": format!("words {at}"), "earlier_text": null, "after_the_end": false})
    };
    let short = a_room(json!([message(3)]));
    let mut long = a_room(json!([message(5), message(6), message(7)]));
    long["meeting"]["spec"] = json!("specs/2.md");
    let drive = over_the_room(&format!(
        r##"
        const room = document.getElementById("room"), entries = function(){{ return list("roomTranscript"); }};
        const last = async function(answer){{ await settle(); askedRoom[askedRoom.length - 1](true, answer); await settle(); }};
        room.bottom = 500; await last({short});
        room.scrollTop = 100; room.fire("scroll"); broughtIntoView = null; room.resized();
        same(broughtIntoView === entries()[0], true, "a reader at the last is brought back to it");

        // From here on what has no edge of its own ends below what is in sight.
        El.prototype.bottom = 900;
        location.hash = "#/room/meeting/specs/2.md"; await last({long}); broughtIntoView = null; room.resized();
        same(broughtIntoView === null, true, "a longer meeting is opened and nobody is taken to its end");
        location.hash = "#/room/message/6/specs/2.md"; await last({long});
        same(broughtIntoView === entries()[1], true, "a message further up in a longer one is opened");
        room.scrollTop = 200; room.fire("scroll"); broughtIntoView = null; room.resized();
        same(broughtIntoView === null, true, "the reader stays there");

        entries()[2].bottom = 500; room.fire("scroll"); room.resized();
        same(broughtIntoView === entries()[2], true, "at its last they are brought back");
        entries()[2].bottom = 900; const link = function(e){{ return e.tagName === "A" ? e : e.kids.map(link).find(Boolean); }};
        link(entries()[1]).click(); same(broughtIntoView === entries()[1], true, "its link leads there again");
        broughtIntoView = null; room.resized();
        same(broughtIntoView === null, true, "and they stay there");
        "##
    ));
    let claim = "a reader further up stays there";
    drive_page("#/room/meeting/specs/1-a.md", "UTC", true, &drive, claim);
}

/// AN ANSWER NAMES ITS MEETING IN THE ADDRESS THAT NAMED NONE, and nowhere else: one that comes before
/// the page has loaded keeps the moment written there, and one that comes once another view is open
/// moves nobody.
#[test]
fn an_answer_names_its_meeting_only_where_the_room_was_open_at_none() {
    let room = a_room(json!([]));
    // (what is done before the answer comes, the address then, the view shown)
    let cases = [
        ("", "#/room/meeting/specs/1-a.md?at=1", "room"),
        (r#"tab("plan");"#, "#/plan?at=1", "plan"),
        (r#"tab("plan"); await settle();"#, "#/plan?at=1", "plan"),
    ];
    for (meanwhile, address, view) in cases {
        let drive = format!(
            r##"
            {meanwhile}
            askedRoom[askedRoom.length - 1](true, {room}); await settle();
            same([location.hash, shownViews()], ["{address}", ["{view}"]], "where the page is");
            "##
        );
        let claim = "an answer names its meeting where none was named";
        drive_page("#/room?at=1", "UTC", true, &drive, claim);
    }
}

/// A REPLAY GOES ON WHEN THE ROOM IS OPENED: given one that plays, when the room is opened by its tab and the
/// answer names its meeting in the address, which nobody followed, then it plays on from the moment it was
/// at; an address of another moment, followed, stops it there.
#[test]
fn a_replay_goes_on_when_the_room_names_its_meeting_and_stops_at_an_address_of_another_moment() {
    let room = a_room(json!([]));
    let drive = format!(
        r##"
        await settle();
        const play = document.getElementById("play"), label = function(){{ return play.getAttribute("aria-label"); }};
        play.click(); tab("room"); await settle();
        askedRoom[askedRoom.length - 1](true, {room}); await settle();
        same([location.hash, label(), __tick !== null], ["#/room/meeting/specs/1-a.md?at=1", "Pause", true], "it plays on");
        cursor("event 1/5 . replay", "at the moment it was at");
        location.hash = "#/room/meeting/specs/1-a.md?at=2"; await settle();
        same([location.hash, label(), __tick], ["#/room/meeting/specs/1-a.md?at=2", "Play", null], "another moment stops it");
        cursor("event 2/5 . replay", "there");
        "##
    );
    let claim = "a replay goes on when the room is opened";
    drive_page("#/plan?at=1", "UTC", true, &drive, claim);
}
