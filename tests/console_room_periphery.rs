//! Periphery tests for spec 236's Conference room: every spec's meeting, read whole. Meetings are held
//! by the built `rigger critique` over the stand-in seats of its own suite, or put on the record in the
//! shapes it leaves where a corner needs one; the built binary's dash is asked for them; and the served
//! page's own script is run under node, over the stand-in browser of `console_page`, for what a person
//! reads of a meeting, what the address opens and what stands in its place with none.

use crate::common;
use crate::console_page::{dash_over, drive_page, escaped, json_at, over_the_palette, WHEN};

use common::cli::spec_meeting::{
    critique, deciding, edit_spec, live_critique, scaffold, seats_stub, stub, CRITIC_WORKFLOW,
    PAIR_WORKFLOW, SPEC, SPEC_HASH, SPEC_REL,
};
use common::cli::{
    clone_at, close_as_printed, emit_decision, init_event_log, pin_identity, rigger_file,
    seed_critique, seed_old_pass, seed_turn, seed_turn_start, temp_project, write_store_conn,
    LiveCall, SeatTurn,
};
use common::fixtures::{
    answering, asking_about, sorted_dir_names, wait_until_for, ASKS_THE_AUTHOR, NOTHING, REMARK,
};
use common::repo::{end_critique_stub_after_each_turn, hold_critique_turns, StubEnds};
use common::workflow_probe::write_workflow;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Direction, EventStore, Filter};
use rigger::review::{close_decision, turn_spawn_id};
use rigger::spawn::{SpawnResult, TYPE_SPAWN_RESULT};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// The route the page asks for the specs' meetings.
const ROOM: &str = "/api/console/room";

/// What the built dash over `root` answers of the meetings, and of the one on `spec` where one is named.
fn room_of(root: &Path, spec: Option<&str>) -> Value {
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asked = spec.map(|spec| format!("{ROOM}?spec={}", escaped(spec)));
    json_at(&served, asked.as_deref().unwrap_or(ROOM))
}

/// The messages and marks of the meeting `room` holds, each without its place and its time, which are
/// first held to be those of the record at that place in the log of `root`, in the log's order.
fn told(root: &Path, room: &Value) -> Vec<Value> {
    let log = Store::open(rigger_file(root, "events.db").to_str().unwrap()).unwrap();
    let all = log.read_all(0, Direction::Forward, &Filter::default());
    let secs = |at: SystemTime| at.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let recorded: BTreeMap<u64, u64> = (all.unwrap().iter())
        .map(|e| (e.position, secs(e.recorded_at)))
        .collect();
    let entries = room["meeting"]["entries"].as_array().unwrap();
    let places: Vec<u64> = entries.iter().map(|e| e["at"].as_u64().unwrap()).collect();
    assert!(places.is_sorted(), "in the order of the log: {places:?}");
    (entries.iter())
        .map(|entry| {
            let mut entry = entry.clone();
            let row = entry.as_object_mut().unwrap();
            let at = row.remove("at").unwrap().as_u64().unwrap();
            let when = row.remove("when").unwrap().as_u64().unwrap();
            assert_eq!(when, recorded[&at], "when the record at {at} was made");
            entry
        })
        .collect()
}

/// A seat's turn that says `words`, which make it `says`, as the room is told it.
fn turn(seat: &str, says: &str, words: &str) -> Value {
    json!({"by": seat, "kind": "turn", "says": says, "words": words, "earlier_text": null,
        "after_the_end": false})
}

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
    let decision = |id: &str, summary: &str, request: Value| {
        json!({"by": author, "kind": "decision", "id": id, "summary": summary, "request": request,
            "answers": null})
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
                json!("Make it <b>render</b>.")
            ),
            turn("critic", "remark", marked),
            turn("critic", "for_the_author", ASKS_THE_AUTHOR),
            json!({"by": author, "kind": "question", "id": "q-1", "summary": "wait?",
                "quote": "holds\nno work", "recommends": "go on", "choices": [
                    {"choice": "wait", "leads_to": "the piece stops"},
                    {"choice": "go on", "leads_to": "the piece lands"}]}),
            turn("critic", "for_the_author", ASKS_THE_AUTHOR),
            json!({"by": author, "kind": "answer", "id": "a-1",
                "answers": {"question": "q-1", "says": "go on"}}),
            turn("critic", "remark", REMARK),
            turn("critic", "for_the_author", ASKS_THE_AUTHOR),
            decision("d-1", "it renders twice", Value::Null),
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
          [AUTHOR, "answer to q-1", when(5), "go on"],
          ["critic", "remark", when(6), {REMARK:?}],
          ["critic", "for the author", when(7), {ASKS_THE_AUTHOR:?}],
          [AUTHOR, "decision d-1", when(8), "it renders twice"],
          ["The text changed here, from {SPEC_HASH} to " + HASH + ".", when(9)],
          ["critic", "nothing to add", when(10), {NOTHING:?}],
          ["The meeting ended here: its text was settled.", when(11)],
        ], "the transcript");
        same(saidBy(["roomSpec", "roomStands"]), ["{SPEC_REL}", "Settled"], "its head");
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
/// turn asked for before the close and recorded after it standing after the mark.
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
    let close = close_decision(SPEC_REL, SPEC_HASH);
    let mut late = nothing("builder");
    late["after_the_end"] = json!(true);
    // (the case, its record, how it stands, what is told; `by` of the close is filled in below)
    let cases: [(&str, Seed, &str, Vec<Value>); 3] = [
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
            "closed by its author",
            closed,
            "closed",
            vec![
                nothing("builder"),
                turn("critic", "remark", REMARK),
                json!({"by": "the author", "kind": "decision", "id": close["id"],
                    "summary": close["summary"], "request": null, "answers": null}),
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
    const OTHER: &str = "specs/10-other.md";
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
        same(saidBy(["roomNone", "roomWhole"]), ["No meeting is on record. " +
          "Hold one with rigger critique <spec>. A meeting held before turns were recorded is not listed.", null], "none");
        same([location.hash, replaced], ["#/room", []], "the address names none");
        "##
    ));
    drive_page("#/room", "UTC", true, &drive, "a room with no meeting");
}

/// A SPEC IS ASKED FOR BY ITS PATH, whatever that path holds, and the page asks as the dash reads: the
/// meeting on it is the one told, one never met on is told of as none beside the whole list, and a
/// critique recorded before turns were is no meeting.
#[test]
fn a_meeting_is_asked_for_by_its_path_and_a_spec_never_met_on_has_none() {
    const ODD: &str = "specs/50% of a+b & c?.md";
    const EARLIER: &str = "specs/1-earlier.md";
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
    seed_turn(root, of(SPEC_REL, SPEC_HASH), NOTHING);
    let list = pairs(&[(ODD, "open"), (SPEC_REL, "settled")]);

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

/// `drive` over the open page, with `drawn`, the transcript as each entry's own texts, and `meetings`,
/// the list beside it as each one's texts, the one shown after a `>`.
fn over_the_room(drive: &str) -> String {
    format!(
        r##"
        const list = function(id){{ return document.getElementById(id).kids; }};
        const drawn = function(){{ return list("roomTranscript").map(texts); }};
        const meetings = function(){{ return list("roomList").map(function(li){{
          const shown = li.kids[0].getAttribute("aria-current") === "true";
          return (shown ? [">"] : []).concat(texts(li)); }}); }};
        await settle();
        same(askedRoom.length, 2, "asked at its showing and once the stream is open");
        {drive}"##
    )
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
            "answers": answers})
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
                json!({"kind": "answer", "id": "a-1", "answers": {"question": "q-1", "says": null}}),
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
/// not to be. The moment the slider is at stays in each address, and the room says it does not move it.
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
        same(askedRoom[1].url, "/api/console/room", "none is named");
        same(saidBy(["roomToday"]), ["As of today: the time slider does not move the room."], "back in time");
        askedRoom[1](true, ROOM); await settle();
        same([location.hash, replaced], ["#/room/meeting/specs/1-a.md?at=1", ["#/room/meeting/specs/1-a.md?at=1"]], "it is named");
        same(saidBy(["roomSpec", "roomStands", "roomSaid"]), ["specs/1-a.md", "Closed by its author", null], "and drawn");
        same(meetings(), [["specs/2 b?.md", "Open", "last word " + JAN + "11:29 PM"],
          [">", "specs/1-a.md", "Closed by its author", "last word " + JAN + "11:30 PM"],
          ["specs/3-c.md", "Settled", "last word Dec 31, 2025, 11:30 PM"]], "the list");
        await last("/api/console/room?spec=specs%2F1-a.md", ROOM);
        same(replaced.length, 1, "a named one stays");

        list("roomList")[0].kids[0].click();
        await last("/api/console/room?spec=specs%2F2%20b%3F.md", OTHER);
        same([location.hash, drawn()], ["#/room/meeting/specs/2 b%3F.md?at=1", [["lens", "remark", JAN + "11:30 PM", "words 5"]]], "the list leads there");
        const link = function(e){{ return e.tagName === "A" ? e : e.kids.map(link).find(Boolean); }};
        link(list("roomTranscript")[0]).click();
        await last("/api/console/room?spec=specs%2F2%20b%3F.md", OTHER);
        same([location.hash, marked()], ["#/room/message/5/specs/2 b%3F.md?at=1", ["true"]], "a message leads to itself");

        location.hash = "#/room/message/4/specs/1-a.md";
        await last("/api/console/room?spec=specs%2F1-a.md", ROOM);
        same([marked(), saidBy(["roomSaid", "roomToday"])], [[null, null],
          ["This meeting holds no message at the address given.", null]], "one it does not hold");
        location.hash = "#/room/meeting/specs/none.md";
        await last("/api/console/room?spec=specs%2Fnone.md", ABSENT);
        same([saidBy(["roomSpec", "roomStands", "roomSaid"]), drawn()],
          [[null, null, "No meeting on specs/none.md is on record."], []], "a spec never met on");
        same(meetings().length, 3, "the list stands");
        location.hash = "#/room/elsewhere";
        await last("/api/console/room", ROOM);
        same([location.hash, saidBy(["roomSaid", "roomSpec"])], ["#/room/elsewhere",
          ["This address names no meeting and no message.", null]], "an address of neither");
        askedRoom.length = 0; tab("room"); await settle();
        askedRoom[askedRoom.length - 1](false, "the store is <down>"); await settle();
        same(saidBy(["roomNone", "roomWhole"]), ["The meetings could not be read: the store is <down>", null], "a failure");
        "##
    ));
    let claim = "a meeting and a message each have an address";
    drive_page("#/room?at=1", "UTC", true, &drive, claim);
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
