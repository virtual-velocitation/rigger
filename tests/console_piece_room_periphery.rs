//! Periphery tests for spec 239: the Conference room lists and shows the meetings in which a run's pieces are
//! reviewed beside those on specs. The meetings are held by runs of the built `rigger` over the stand-in seats
//! of `piece_meeting`, or put on the record in the shapes such a run leaves where a corner needs one; the built
//! binary's dash is asked for them, and the served page's own script is run under node over its answers, as
//! `console_room_periphery` runs it for a spec's: for the order a meeting is told in, the attempts and the
//! runs told apart, the number each attempt reads as, what an open room shows of what is recorded meanwhile
//! and of an earlier moment, what moves a run up the list, what an address opens, and what is told once
//! another record stands in the place of the one read.

use crate::common;
use crate::console_page::{
    dash_over, drive_page, escaped, json_at, over_the_room, room_of, told, turn as said, ROOM,
};

use common::cli::{
    clone_at, copy_record, init_event_log, read_run_events, run_payloads, run_rigger_ok, say_with,
    seed_on_the_run, seed_turn, temp_project, this_host, SeatTurn, ORCHESTRATOR,
};
use common::fixtures::{ev_value, stamped, NOTHING, OF_B, REJECT_FEATURE, REMARK};
use common::piece_meeting::{
    meet, set_up, turn, Met, Play, ANSWER, APPROVES, BROKEN, BUILDER, HELD, POINT, REVIEWERS,
};
use common::repo::hold_critique_turn;
use common::served::http_probe;

use rigger::conductor::strip_failure_marker;
use rigger::eventstore::{Event, META_REPLAY_KEY};
use rigger::ledger::{STATUS_ANSWERED, TYPE_UNIT_FAILED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS};
use rigger::run::TYPE_RUN_STARTED;
use rigger::spawn::{
    attempt_of, spawn_role, spawn_turn_id, turn_of, SpawnEvent, SpawnResult, TYPE_SPAWN_REQUESTED,
    TYPE_SPAWN_RESULT,
};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// What is asked for the meeting on the piece `solo` of the run `run` at `attempt`.
fn asked_for(run: &str, attempt: u32) -> String {
    format!("{ROOM}?run={run}&piece=solo&attempt={attempt}")
}

/// What `room` lists, in order: a spec's meeting as its spec and how it stands, and a run as its id and then
/// each meeting of its as the piece, the attempt and how it stands.
fn listed(room: &Value) -> Vec<Value> {
    let line = |one: &Value| json!([one["piece"], one["attempt"], one["stands"]]);
    let entry = |row: &Value| match row["meetings"].as_array() {
        Some(meetings) => {
            let of_it = meetings.iter().map(line);
            [row["run"].clone()].into_iter().chain(of_it).collect()
        }
        None => json!([row["spec"], row["stands"]]),
    };
    let rows = room["meetings"].as_array().unwrap();
    rows.iter().map(entry).collect()
}

/// The mark of where a meeting ended.
fn ended() -> Value {
    json!({"by": null, "kind": "ended", "owed": null})
}

/// A seat asked and not heard yet.
fn asked(seat: &str) -> Value {
    json!({"by": seat, "kind": "asked"})
}

/// `at` in Unix seconds.
fn secs(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// The start of the run on record in the project at `root`, and its id.
fn the_run(root: &Path) -> (Event, String) {
    let events = read_run_events(root);
    let start = events.into_iter().find(|e| e.type_ == TYPE_RUN_STARTED);
    let start = start.expect("a run is started");
    let run = start.decode::<Value>().unwrap()["run"].clone();
    (start, run.as_str().unwrap().to_string())
}

/// THE WHOLE MEETING OF A PIECE, held by a run of the built `rigger` and read while it is under way: a remark
/// beside a seat with nothing to add, a session that dies and is asked again, the builder's answer, a point
/// held for the decider and a seat asked and not heard yet. The dash tells each in the log's order with who and
/// when; the page draws just that by what draws a spec's, each word as text, and names the meeting in its
/// address. Once the decider has approved, the meeting reads as that and says where it ended.
#[test]
fn a_pieces_whole_meeting_is_told_in_order_and_drawn_as_a_specs_is() {
    let marked = "Is <i>this</i> bound right?\n\nI doubt it.";
    let mut met = set_up(Play {
        max_retries: 1,
        says: &[("lens:arch", &[marked, HELD]), (BUILDER, &[ANSWER])],
        verdict: APPROVES,
        dies: &[("lens:sdet", &[0])],
        ..Play::default()
    });
    let hold = hold_critique_turn(met.seats.path(), "adversary", 1);
    let others = [turn("lens:arch", 0, 2), turn("lens:sdet", 0, 3)];
    let call = met.drive_until(&hold, &others);
    let root = met.project.path().to_path_buf();
    let room = room_of(&root, None);

    let results = run_payloads(&root, TYPE_SPAWN_RESULT);
    let lost = results
        .iter()
        .find(|of| of["id"] == turn("lens:sdet", 0, 1));
    let error = lost.unwrap()["error"].as_str().unwrap().to_string();
    let why = strip_failure_marker(&rigger::conductor::Error(error));
    let lost = json!({"by": "lens:sdet", "kind": "lost", "why": why});
    let mut whole = told(&root, &room);
    // The seats asked together answer in whichever order.
    let who = |entry: &Value| format!("{} {}", entry["by"], entry["kind"]);
    whole[..4].sort_by_key(who);
    whole[6..].sort_by_key(who);
    let expected = [
        said("adversary", "nothing", NOTHING),
        said("lens:arch", "remark", marked),
        lost,
        said("lens:sdet", "nothing", NOTHING),
        said(BUILDER, "answer", ANSWER),
        asked("adversary"),
        said("lens:arch", "for_the_decider", HELD),
        said("lens:sdet", "nothing", NOTHING),
    ];
    assert_eq!(whole, expected);
    let (start, run) = the_run(&root);
    assert_eq!(listed(&room), [json!([run, ["solo", 0, "open"]])]);
    let row = &room["meetings"][0];
    let named = json!([row["spec"], row["started"], row["clone"]]);
    let clone = clone_at(&root).0;
    let spec = start.decode::<Value>().unwrap()["spec"].clone();
    assert_eq!(
        named,
        json!([spec, secs(start.valid_from), clone]),
        "how it is named"
    );

    let drive = over_the_room(&format!(
        r##"
        const ROOM = {room}, entries = ROOM.meeting.entries;
        askedRoom[1](true, ROOM); await settle();
        const when = function(entry){{ return new Date(entry.when * 1000)
          .toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }}); }};
        same(drawn().map(function(texts){{ return [texts[0]].concat(texts.slice(2)); }}), entries.map(function(entry){{
          return [entry.by, when(entry)].concat(entry.words || entry.why || []); }}), "who, when and in what words");
        const is = entries.map(function(entry){{ return entry.says || entry.kind; }});
        const reads = new Map(drawn().map(function(texts, n){{ return [texts[1], is[n]]; }}));
        same([reads.size, drawn().map(function(texts){{ return reads.get(texts[1]); }})], [6, is], "what each is");
        same([saidBy(["roomName", "roomSaid"]), location.hash], [["solo", null], "#/room/piece/{run}/solo/0"], "its name");
        const of = saidBy(["roomOf"])[0], row = ROOM.meetings[0];
        same([row.clone, when({{ when: row.started }})].map(function(said){{ return of.includes(said); }}), [true, true], "and its run's");
        "##
    ));
    drive_page(
        "#/room",
        "Asia/Tokyo",
        true,
        &drive,
        "a piece's whole meeting is drawn",
    );

    hold.release();
    let (out, err, _) = call.ended();
    met.ended(out, &err);
    assert!(met.landed(), "{}", met.output);
    let room = room_of(&root, None);
    assert_eq!(listed(&room), [json!([run, ["solo", 0, "approved"]])]);
    let after = told(&root, &room);
    assert_eq!(
        after[7..].iter().collect::<Vec<_>>(),
        [&said("adversary", "nothing", NOTHING), &ended()],
        "the seat is heard, and the ruling ends the meeting"
    );
}

/// What `met`'s meeting at `attempt` holds by its run's record: each turn as its seat and its words, in the
/// order those were recorded, and when its first turn was asked for.
fn heard_at(met: &Met, attempt: u32) -> (Vec<(String, String)>, u64) {
    let events = read_run_events(met.project.path());
    let of_it = |event: &&Event| {
        let id = event.decode::<Value>().unwrap()["id"].clone();
        let id = id.as_str().unwrap_or_default();
        turn_of(id).is_some() && attempt_of(id) == attempt
    };
    let heard = events.iter().filter(|e| e.type_ == TYPE_SPAWN_RESULT);
    let heard = heard.filter(of_it).filter_map(|event| {
        let result = SpawnResult::from_event(event).unwrap();
        let by = spawn_role(&result.id).to_string();
        (!result.is_error()).then_some((by, result.output))
    });
    let mut asked = events.iter().filter(|e| e.type_ == TYPE_SPAWN_REQUESTED);
    let first = asked.find(of_it).expect("a turn is asked for");
    (heard.collect(), secs(first.recorded_at))
}

/// EACH ATTEMPT IS A MEETING OF ITS OWN, in runs of the built `rigger`: one sent back and the next, and the two
/// lanes of a group, each told by its own turns alone, by how it ended and by when it began. One attempt rerun
/// after an outage, a seat's session lost twice running, is one meeting. Each reads, in the list and where it is
/// shown, as the number `rigger status` printed while it was being built, which both lanes share, and the first
/// read so too before the next meeting began.
#[test]
fn each_attempt_of_a_piece_is_one_meeting_however_often_it_is_rerun() {
    let once = Play {
        max_retries: 1,
        asks_status: true,
        ..Play::default()
    };
    // (the case, the run, how each attempt's meeting stands with its cause, and the number it reads as)
    type Stands<'a> = (&'a str, Value, u32);
    let rows: [(&str, Play, &[Stands]); 3] = [
        (
            "sent back, then settled",
            Play {
                max_retries: 3,
                says: &[("lens:arch", &[HELD, NOTHING])],
                verdict: REJECT_FEATURE,
                ..once
            },
            &[("sent_back", Value::Null, 1), ("settled", Value::Null, 2)],
        ),
        (
            "an attempt rerun after an outage",
            Play {
                dies: &[("lens:sdet", &[0, 0])],
                ..once
            },
            &[("settled", Value::Null, 1)],
        ),
        (
            "two lanes, the first left red through every ask",
            Play {
                says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
                leaves: &[(BUILDER, 0, "change.rs", BROKEN)],
                is_raced: true,
                ..once
            },
            &[("failed", Value::Null, 1), ("settled", Value::Null, 1)],
        ),
    ];
    for (case, play, stands) in rows {
        let met = meet(play);
        let root = met.project.path();
        let run = the_run(root).1;
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        let room = json_at(&served, ROOM);
        let attempts = (0u32..).zip(stands);
        let lines = attempts
            .clone()
            .map(|(n, (stands, ..))| json!(["solo", n, stands]));
        let entry: Value = [json!(run)].into_iter().chain(lines).collect();
        assert_eq!(listed(&room), [entry], "{case}: {}", met.output);
        let numbers: Vec<u32> = stands.iter().map(|(.., number)| *number).collect();
        let mut shown = Vec::new();
        for (n, (stands, cause, number)) in attempts {
            let building = format!("solo: building (attempt {number})");
            let printed = met.status_at(n);
            assert!(printed.contains(&building), "{case}: {n}: {printed}");
            let of_it = json_at(&served, &asked_for(&run, n));
            shown.push(of_it.clone());
            let meeting = &of_it["meeting"];
            let (heard, began) = heard_at(&met, n);
            let row = &room["meetings"][0]["meetings"][n as usize];
            assert_eq!(row["began"], began, "{case}: when {n} began");
            assert_eq!(row["reads_as"], *number, "{case}: the number of {n}");
            let named = ["run", "piece", "attempt", "stands", "cause"];
            let named = named.map(|key| meeting[key].clone());
            let expected = json!([run, "solo", n, stands, cause]);
            assert_eq!(json!(named), expected, "{case}: the meeting of {n}");
            let mut told = told(root, &of_it);
            assert_eq!(told.pop(), Some(ended()), "{case}: {n} ended");
            let turns = told.iter().filter(|entry| entry["kind"] == "turn");
            let word = |value: &Value| value.as_str().unwrap().to_string();
            let turns = turns.map(|turn| (word(&turn["by"]), word(&turn["words"])));
            assert_eq!(turns.collect::<Vec<_>>(), heard, "{case}: the turns of {n}");
        }
        let end = shown[0]["meeting"]["entries"].as_array().unwrap().last();
        let end = end.unwrap()["at"].as_u64().unwrap();
        let then = json_at(&served, &format!("{}&at={end}", asked_for(&run, 0)));
        let first = &then["meetings"][0]["meetings"][0];
        assert_eq!(first["reads_as"], numbers[0], "{case}: as the first ended");

        let drive = over_the_room(&format!(
            r##"
            const numbered = function(said){{ return Number(/attempt (\d+)\b/.exec(said)[1]); }};
            const lines = function(){{ return list("roomList")[0].kids.find(function(e){{ return e.tagName === "UL"; }}).kids; }};
            for (const [n, room] of {shown}.entries()) {{
              location.hash = "#/room/piece/{run}/solo/" + n; await settle();
              askedRoom[askedRoom.length - 1](true, room); await settle();
              same(lines().map(function(li){{ return numbered(li.textContent); }}), {numbers:?}, "in the list");
              same(numbered(saidBy(["roomOf"])[0]), {numbers:?}[n], "and where it is shown");
            }}
            "##,
            shown = json!(shown),
        ));
        drive_page("#/room", "UTC", true, &drive, case);
    }
}

/// THE NUMBER AN ATTEMPT READS AS STAYS, by a dash up all along: as each attempt is built its meeting reads as the
/// number the built `rigger status` prints then, and the meetings before it read as they did, once their own
/// attempt has failed and once another has begun. An attempt an answer set aside is not counted, so the next
/// reads as it did. What failed of another run's piece of that name moves none.
#[test]
fn an_attempts_meeting_keeps_the_number_rigger_status_printed_as_it_was_built() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let asks_at = |attempt| asks(&turn("lens:arch", attempt, 1));
    let of_b = [starts("run-b", ANOTHER), fails(0), fails(1), asks_at(2)];
    record(root, OF_B, of_b);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    let begun = ev_value(TYPE_UNIT_STARTED, json!({"id": "solo"}));
    // (the case, what is recorded, the number status prints where the piece is being built, and the number each
    // attempt's meeting reads as once its first turn is asked for)
    type Step<'a> = (&'a str, Event, Option<u32>, &'a [(u32, u32)]);
    let steps: [Step; 4] = [
        ("the first", begun, Some(1), &[(0, 1)]),
        ("the first failed", fails(0), None, &[(0, 1)]),
        ("the second", status("green", 1), Some(2), &[(0, 1), (1, 2)]),
        (
            "the one after an answer",
            status(STATUS_ANSWERED, 2),
            Some(2),
            &[(0, 1), (1, 2), (2, 2)],
        ),
    ];
    for (case, recorded, building, numbers) in steps {
        record(root, ours, [recorded]);
        let printed = run_rigger_ok(root, &["status"]);
        let said = |number: &u32| printed.contains(&format!("solo: building (attempt {number})"));
        let said: Vec<u32> = (1..=4).filter(said).collect();
        assert_eq!(said, Vec::from_iter(building), "{case}: {printed}");
        if building.is_some() {
            record(root, ours, [asks_at(numbers.last().unwrap().0)]);
        }
        let room = json_at(&served, ROOM);
        let rows = room["meetings"].as_array().unwrap();
        let read = |run: &str| -> Vec<Value> {
            let row = rows.iter().find(|row| row["run"] == run).expect(run);
            let each = row["meetings"].as_array().unwrap().iter();
            each.map(|met| json!([met["attempt"], met["reads_as"]]))
                .collect()
        };
        let expected: Vec<Value> = numbers.iter().map(|one| json!(one)).collect();
        assert_eq!(read("r-1"), expected, "{case}");
        assert_eq!(read("run-b"), [json!([2, 3])], "{case}: the other run");
    }
}

/// A MEETING THAT FAILED NAMES THE GATE IT FAILED ON, in a run of the built `rigger` whose builder leaves that
/// gate red through every ask, and the page says it of the meeting shown.
#[test]
fn a_meeting_that_failed_with_no_ruling_names_its_cause() {
    let met = meet(Play {
        max_retries: 1,
        says: &[("lens:arch", &[POINT]), (BUILDER, &[ANSWER])],
        leaves: &[(BUILDER, 0, "change.rs", BROKEN)],
        ..Play::default()
    });
    let room = room_of(met.project.path(), None);
    let run = the_run(met.project.path()).1;
    assert_eq!(listed(&room), [json!([run, ["solo", 0, "failed"]])]);
    assert_eq!(room["meeting"]["cause"], "gate:mended", "{}", met.output);
    let drive = over_the_room(&format!(
        r##"
        askedRoom[1](true, {room}); await settle();
        same(saidBy(["roomStands"])[0].includes("gate:mended"), true, "the cause is said");
        "##
    ));
    drive_page(
        "#/room",
        "UTC",
        true,
        &drive,
        "a failed meeting names its cause",
    );
}

/// Append `events` to the record of `root` as the run `whose` names made them.
fn record(root: &Path, whose: [&str; 4], events: impl IntoIterator<Item = Event>) {
    for event in events {
        seed_on_the_run(root, stamped(event, whose));
    }
}

/// The start of the run `run` on `spec`.
fn starts(run: &str, spec: &str) -> Event {
    ev_value(TYPE_RUN_STARTED, json!({"run": run, "spec": spec}))
}

/// The request of the spawn `id` of the piece `solo`.
fn asks(id: &str) -> Event {
    let request = json!({"id": id, "unit": "solo", "stage": "solo", "prompt": "p"});
    ev_value(TYPE_SPAWN_REQUESTED, request)
}

/// The result of the spawn `id`, which said `words`.
fn says(id: &str, words: &str) -> Event {
    SpawnResult::ok(id, words).to_event().unwrap()
}

/// The result of the spawn `id`, whose session ended in an error.
fn loses(id: &str) -> Event {
    SpawnResult::failed(id, "it ended").to_event().unwrap()
}

/// The record that the piece `solo` is at `status`, which names `attempt`.
fn status(status: &str, attempt: u32) -> Event {
    let status = json!({"id": "solo", "status": status, "attempt": attempt});
    ev_value(TYPE_UNIT_STATUS, status)
}

/// The failure of the attempt `attempt` of the piece `solo`, counted as each before it was.
fn fails(attempt: u32) -> Event {
    let failed =
        json!({"id": "solo", "attempt": attempt, "attempts": attempt + 1, "cause": "gate:ok"});
    ev_value(TYPE_UNIT_FAILED, failed)
}

/// A project with a record on which its clone's run `r-1`, on [`SPEC`], has started, and the clone and its
/// name.
fn a_run_under_way() -> (tempfile::TempDir, String, String) {
    let dir = temp_project();
    init_event_log(dir.path());
    let (clone, name) = clone_at(dir.path());
    record(
        dir.path(),
        ["r-1", &clone, &this_host(), &name],
        [starts("r-1", SPEC)],
    );
    (dir, clone, name)
}

/// The specs the runs here are on, and the one a spec's meeting is held on beside them.
const SPEC: &str = "specs/9-solo.md";
const ANOTHER: &str = "specs/10-other.md";

/// A RESULT RECORDED AHEAD OF ITS REQUEST, as each is where a run is driven again over its recorded results,
/// is told once, at the request: words as the seat's turn and an error as the loss of its session, and neither
/// seat reads as asked. A session its host only found silent ended no turn, so its seat does.
#[test]
fn a_turn_whose_result_stands_ahead_of_its_request_is_told_once_at_the_request() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let ids = REVIEWERS.map(|seat| turn(seat, 0, 1));
    let silent = SpawnResult::liveness_fault(&*ids[2], "it went silent", "hang");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let ahead = [
        says(&ids[0], REMARK),
        loses(&ids[1]),
        silent.to_event().unwrap(),
    ];
    record(root, ours, ahead);
    let none = json!({"meetings": [], "meeting": null});
    assert_eq!(json_at(&served, ROOM), none, "no turn is asked for yet");
    record(root, ours, ids.iter().map(|id| asks(id)));
    let room = json_at(&served, ROOM);
    let whole = [
        said("lens:arch", "remark", REMARK),
        json!({"by": "lens:sdet", "kind": "lost", "why": "it ended"}),
        asked("adversary"),
    ];
    assert_eq!(told(root, &room), whole);
    assert_eq!(room, room_of(root, None), "a dash started now");
}

/// TWO RUNS AT ONCE, of two clones on one record, whose pieces share a name and an attempt's number, are two
/// entries of the list, each named by its spec, its start and its clone, and each meeting opens at its own run.
#[test]
fn two_runs_of_two_clones_whose_pieces_share_a_name_are_told_apart() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let id = turn("lens:arch", 0, 1);
    record(root, OF_B, [starts("run-b", ANOTHER), asks(&id)]);
    record(root, ours, [asks(&id), says(&id, REMARK)]);
    record(root, OF_B, [says(&id, NOTHING)]);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let room = json_at(&served, ROOM);
    let line = json!(["solo", 0, "open"]);
    assert_eq!(
        listed(&room),
        [json!(["run-b", line]), json!(["r-1", line])]
    );
    let starts: Vec<u64> = (read_run_events(root).iter())
        .filter(|event| event.type_ == TYPE_RUN_STARTED)
        .map(|start| secs(start.valid_from))
        .collect();
    let rows = room["meetings"].as_array().unwrap().iter();
    let named = rows.map(|row| json!([row["spec"], row["started"], row["clone"]]));
    let expected = [
        json!([ANOTHER, starts[1], OF_B[1]]),
        json!([SPEC, starts[0], clone]),
    ];
    assert_eq!(named.collect::<Vec<_>>(), expected);
    for (run, words) in [("r-1", ("remark", REMARK)), ("run-b", ("nothing", NOTHING))] {
        let room = json_at(&served, &asked_for(run, 0));
        assert_eq!(room["meeting"]["run"], run);
        assert_eq!(
            told(root, &room),
            [said("lens:arch", words.0, words.1)],
            "{run}"
        );
    }

    let drive = over_the_room(&format!(
        r##"
        askedRoom[1](true, {room}); await settle();
        same(list("roomList").map(function(li){{ return texts(li)[0]; }}), ["{ANOTHER}", "{SPEC}"], "each by its spec");
        same(new Set(list("roomList").map(function(li){{ return texts(li).join("|"); }})).size, 2, "and told apart");
        "##
    ));
    drive_page("#/room", "UTC", true, &drive, "two runs are told apart");
}

/// WITH THE PAGE OPEN at a piece's meeting, a turn another process records is in the next answer of the dash
/// that was up before it, which the page asks for by itself and draws with no reload. A slider moved before it
/// shows the meeting without it, open, and so does the dash at that place, whatever ended it since.
#[test]
fn a_turn_recorded_meanwhile_appears_and_a_slider_moved_before_it_shows_the_meeting_open() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let (arch, sdet) = (turn("lens:arch", 0, 1), turn("lens:sdet", 0, 1));
    record(root, ours, [asks(&arch), asks(&sdet), says(&arch, NOTHING)]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let url = asked_for("r-1", 0);
    let first = json_at(&served, &url);
    record(
        root,
        ours,
        [says(&sdet, NOTHING), status("meeting-settled", 0)],
    );
    let next = json_at(&served, &url);
    let nothing = |seat| said(seat, "nothing", NOTHING);
    let by_then = [asked("lens:sdet"), nothing("lens:arch")];
    assert_eq!(told(root, &first), by_then);
    let whole = [nothing("lens:arch"), nothing("lens:sdet"), ended()];
    assert_eq!(told(root, &next), whole);
    let stands = [&first, &next].map(|room| room["meeting"]["stands"].clone());
    assert_eq!(stands, ["open", "settled"]);
    let last = first["meeting"]["entries"][1]["at"].as_u64().unwrap();
    let then = json_at(&served, &format!("{url}&at={last}"));
    assert_eq!(then, first, "as it stood then");
    let before = json_at(&served, &format!("{url}&at=1"));
    let none = json!({"meetings": [], "meeting": null});
    assert_eq!(before, none, "before its first turn was asked for");

    let drive = over_the_room(&format!(
        r##"
        const URL = "{url}", FIRST = {first}, NEXT = {next};
        const words = function(){{ return drawn().map(function(texts){{ return texts[0]; }}); }};
        const last = async function(answer){{ askedRoom[askedRoom.length - 1](true, answer); await settle(); }};
        same(askedRoom[1].url, URL, "the address names the meeting");
        await last(FIRST); same(words(), ["lens:sdet", "lens:arch"], "at first");
        const stood = list("roomTranscript")[1], open = saidBy(["roomStands"])[0];
        same(elapse(), [3000], "asked again by itself"); await settle();
        same(askedRoom[askedRoom.length - 1].url, URL, "for the same");
        await last(NEXT); same(words().slice(0, 2), ["lens:arch", "lens:sdet"], "the turn appears");
        same(list("roomTranscript")[0] === stood, true, "what stood is not drawn anew");
        const settled = saidBy(["roomStands"])[0]; same(settled === open, false, "it is not open");
        slide(1); await settle();
        same(askedRoom[askedRoom.length - 1].url, URL + "&at=1", "the moment is asked for");
        await last(FIRST);
        same([words(), saidBy(["roomStands"])[0]], [["lens:sdet", "lens:arch"], open], "without the turn, open");
        "##
    ));
    drive_page(
        "#/room/piece/r-1/solo/0",
        "UTC",
        true,
        &drive,
        "a turn appears in the open room",
    );
}

/// WHAT MOVES A RUN UP THE LIST, by a dash up all along, over two runs and a spec's open meeting, all open: a
/// turn answered does and so does a session lost. A request, a gate's verdict, a change's mark and a message do
/// not. A run whose meeting has neither goes by when its first turn was asked for. A meeting that ends moves
/// its run behind the open ones, where the end of an attempt counts as its last word, and the meeting that was last spoken
/// in, of either kind, is the one opened with none named.
#[test]
fn a_turn_answered_moves_its_run_up_the_list_and_a_request_a_verdict_and_a_message_do_not() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let (arch, sdet) = (turn("lens:arch", 0, 1), turn("lens:sdet", 0, 1));
    record(root, OF_B, [starts("run-b", ANOTHER), asks(&arch)]);
    record(root, ours, [asks(&arch)]);
    let on_a_spec = SeatTurn {
        spec: ANOTHER,
        hash: "fedcba9876543210",
        seats: &["critic"],
        seat: "critic",
        attempt: 0,
    };
    seed_turn(root, on_a_spec, REMARK);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    let verdict = || {
        let verdict = json!({"unit": "solo", "gate": "ok", "pass": true, "evidence": ""});
        let verdict = ev_value(rigger::contextgraph::TYPE_GATE_VERDICT, verdict);
        verdict.with_meta(META_REPLAY_KEY, "solo/gate:ok#0")
    };
    let message = || {
        let docs = [(ORCHESTRATOR, "docs")];
        say_with(
            root,
            &docs,
            &[],
            &["run:r-1", "file:solo.rs"],
            "it is read here",
        );
    };
    // (what is recorded, the runs and the spec's meeting in order by it, the one opened with none named)
    type Step<'a> = (&'a str, &'a dyn Fn(), [&'a str; 3], &'a str);
    let steps: [Step; 9] = [
        (
            "first turns asked for",
            &|| (),
            [ANOTHER, "r-1", "run-b"],
            ANOTHER,
        ),
        (
            "a turn of the one answered",
            &|| record(root, OF_B, [says(&arch, REMARK)]),
            ["run-b", ANOTHER, "r-1"],
            "run-b",
        ),
        (
            "a session of the other's lost",
            &|| record(root, ours, [loses(&arch)]),
            ["r-1", "run-b", ANOTHER],
            "r-1",
        ),
        (
            "a request",
            &|| record(root, OF_B, [asks(&sdet)]),
            ["r-1", "run-b", ANOTHER],
            "r-1",
        ),
        (
            "a gate's verdict",
            &|| record(root, OF_B, [verdict()]),
            ["r-1", "run-b", ANOTHER],
            "r-1",
        ),
        (
            "a change's checks begun",
            &|| record(root, OF_B, [status("checks-start", 0)]),
            ["r-1", "run-b", ANOTHER],
            "r-1",
        ),
        ("a message", &message, ["r-1", "run-b", ANOTHER], "r-1"),
        (
            "an answer to that request",
            &|| record(root, OF_B, [says(&sdet, NOTHING)]),
            ["run-b", "r-1", ANOTHER],
            "run-b",
        ),
        (
            "the one's attempt failed",
            &|| record(root, OF_B, [fails(0)]),
            ["r-1", ANOTHER, "run-b"],
            "run-b",
        ),
    ];
    for (case, recorded, order, opened) in steps {
        recorded();
        let room = json_at(&served, ROOM);
        let rows = room["meetings"].as_array().unwrap().iter();
        let names = rows.map(|row| match &row["run"] {
            Value::Null => row["spec"].clone(),
            run => run.clone(),
        });
        assert_eq!(names.collect::<Vec<_>>(), order, "{case}");
        let meeting = &room["meeting"];
        let shown = match &meeting["run"] {
            Value::Null => &meeting["spec"],
            run => run,
        };
        assert_eq!(shown, opened, "{case}: the one last spoken in");
    }
}

/// AN ADDRESS NAMES A MEETING AND A MESSAGE OF IT: the list leads to each attempt's, a message leads to its own,
/// which marks it; one the record does not hold says so, as an attempt that held no meeting and a message of
/// another place do; and what names neither is said to, and asks for no meeting. The dash refuses a name that
/// is only part of one.
#[test]
fn an_address_names_a_pieces_meeting_and_a_message_of_it() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let (first, second) = (turn("lens:arch", 0, 1), turn("lens:arch", 1, 1));
    record(root, ours, [asks(&first), says(&first, REMARK)]);
    record(root, ours, [asks(&second), says(&second, NOTHING)]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let [zero, one, two] = [0, 1, 2].map(|n| json_at(&served, &asked_for("r-1", n)));
    assert_eq!(two["meeting"], Value::Null, "no meeting was held there");
    assert_eq!(
        two["meetings"], zero["meetings"],
        "the list stands beside it"
    );
    for elsewhere in [
        "run=r-2&piece=solo&attempt=0",
        "run=r-1&piece=other&attempt=0",
    ] {
        let room = json_at(&served, &format!("{ROOM}?{elsewhere}"));
        assert_eq!(room["meeting"], Value::Null, "{elsewhere}");
    }
    for partial in [
        "run=r-1",
        "run=r-1&piece=solo",
        "run=r-1&piece=solo&attempt=x",
        "run=r-1&piece=solo&attempt=-1",
        "piece=solo&attempt=0",
        "attempt=0",
        "spec=specs/9-solo.md&run=r-1&piece=solo&attempt=0",
    ] {
        let refused = http_probe(&served, &format!("{ROOM}?{partial}")).unwrap();
        assert!(refused.starts_with("HTTP/1.1 400 "), "{partial}: {refused}");
    }

    let at = zero["meeting"]["entries"][0]["at"].as_u64().unwrap();
    let [url, next, absent] = [0, 1, 2].map(|n| asked_for("r-1", n));
    let drive = over_the_room(&format!(
        r##"
        const ZERO = {zero}, ONE = {one}, TWO = {two};
        const last = async function(url, answer){{ await settle(); const asked = askedRoom[askedRoom.length - 1];
          same(asked.url, url, "what is asked"); asked(true, answer); await settle(); }};
        const links = function(e){{ return e.tagName === "A" ? [e] : e.kids.flatMap(links); }};
        const shown = function(){{ return links(list("roomList")[0]).map(function(a){{ return a.getAttribute("aria-current"); }}); }};
        const marked = function(){{ return list("roomTranscript").map(function(li){{ return li.getAttribute("aria-current"); }}); }};
        const words = function(){{ return drawn().map(function(texts){{ return texts[3]; }}); }};
        await last("{ROOM}", ONE);
        same([location.hash, shown(), words()], ["#/room/piece/r-1/solo/1", [null, "true"], [{NOTHING:?}]], "none was named");
        links(list("roomList")[0])[0].click(); await last("{url}", ZERO);
        same([location.hash, shown(), words()], ["#/room/piece/r-1/solo/0", ["true", null], [{REMARK:?}]], "the list leads to each");
        links(list("roomTranscript")[0])[0].click(); await last("{url}", ZERO);
        same([location.hash, marked(), saidBy(["roomSaid"])], ["#/room/piece/r-1/solo/0/{at}", ["true"], [null]], "a message leads to itself");
        location.hash = "#/room/piece/r-1/solo/0/1"; await last("{url}", ZERO);
        same([marked(), saidBy(["roomSaid"])[0] !== null], [[null], true], "one it does not hold");
        location.hash = "#/room/piece/r-1/solo/1/{at}"; await last("{next}", ONE);
        same([marked(), saidBy(["roomSaid"])[0] !== null], [[null], true], "nor does the other attempt");
        location.hash = "#/room/piece/r-1/solo/2"; await last("{absent}", TWO);
        const none = saidBy(["roomSaid"])[0];
        same([none !== null, saidBy(["roomName", "roomStands"]), drawn(), shown()], [true, [null, null], [], [null, null]], "no such meeting");
        for (const strays of ["piece", "piece/r-1", "piece/r-1/solo", "piece/r-1/solo/x", "piece/r-1/solo/0/1/2"]) {{
          location.hash = "#/room/" + strays; await last("{ROOM}", ONE);
          same([location.hash, saidBy(["roomSaid"])[0] !== none, drawn()], ["#/room/" + strays, true, []], strays);
        }}
        "##
    ));
    drive_page(
        "#/room",
        "UTC",
        true,
        &drive,
        "an address names a piece's meeting",
    );
}

/// A PIECE IS ASKED FOR BY ITS NAME, whatever that holds: the list's link to its meeting is an address that
/// names it, and the page opened there asks with the very request the dash answers that meeting to.
#[test]
fn a_pieces_meeting_is_addressed_by_its_name_whatever_that_holds() {
    const ODD: &str = "50% of a+b & c? #2~x";
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let (odd, solo) = (
        spawn_turn_id(ODD, "lens:arch", 3, 1),
        turn("lens:arch", 0, 1),
    );
    record(root, ours, [asks(&odd), says(&odd, REMARK)]);
    record(root, ours, [asks(&solo), says(&solo, NOTHING)]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asked = format!("{ROOM}?run=r-1&piece=50%25%20of%20a%2Bb%20%26%20c%3F%20%232~x&attempt=3");
    let room = json_at(&served, &asked);
    let run = json!(["r-1", [ODD, 3, "open"], ["solo", 0, "open"]]);
    assert_eq!(listed(&room), [run]);
    let meeting = &room["meeting"];
    assert_eq!(
        [&meeting["piece"], &meeting["attempt"]],
        [&json!(ODD), &json!(3)]
    );
    assert_eq!(told(root, &room), [said("lens:arch", "remark", REMARK)]);

    let newest = json_at(&served, ROOM);
    let drive = over_the_room(&format!(
        r##"
        askedRoom[1](true, {newest}); await settle(); askedRoom.length = 0;
        const links = function(e){{ return e.tagName === "A" ? [e] : e.kids.flatMap(links); }};
        links(list("roomList")[0])[0].click(); await settle();
        same(askedRoom.map(function(asked){{ return asked.url; }}), ["{asked}"], "what the page asks");
        askedRoom[0](true, {room}); await settle();
        same(saidBy(["roomName", "roomSaid"]), ["{ODD}", null], "and what it shows");
        "##
    ));
    let claim = "a piece's meeting is asked for by its name";
    drive_page("#/room", "UTC", true, &drive, claim);
}

/// ANOTHER RECORD AT THE SAME PLACE, put there while nobody asks: a dash that has told of a run's meeting answers,
/// once an earlier copy of the record is put back, and once that goes on with other words at the very place of
/// those it had read, what a dash started there just now does.
#[test]
fn a_runs_record_replaced_while_nobody_asks_is_told_as_a_fresh_dash_tells_it() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let id = turn("lens:arch", 0, 1);
    record(root, ours, [asks(&id)]);
    let earlier = temp_project();
    init_event_log(earlier.path());
    copy_record(root, earlier.path());
    record(root, ours, [says(&id, REMARK)]);
    let heard = [said("lens:arch", "remark", REMARK)];
    let anew = [said("lens:arch", "nothing", NOTHING)];

    // (the case, what is recorded on the earlier copy, what the meeting then holds)
    let cases = [
        ("the copy alone", None, vec![asked("lens:arch")]),
        ("gone on from", Some(says(&id, NOTHING)), anew.to_vec()),
    ];
    let read = temp_project();
    init_event_log(read.path());
    copy_record(root, read.path());
    for (case, goes_on, holds) in cases {
        copy_record(read.path(), root);
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        assert_eq!(told(root, &json_at(&served, ROOM)), heard, "{case}: first");
        copy_record(earlier.path(), root);
        record(root, ours, goes_on);
        let room = json_at(&served, ROOM);
        assert_eq!(told(root, &room), holds, "{case}");
        assert_eq!(room, room_of(root, None), "{case}: a fresh dash");
    }
}

/// HOW A MEETING STANDS reads otherwise for each way it can, over answers of the dash's shape: over the meeting
/// shown and, the same, in the list, where each line says when its meeting began, to the second.
#[test]
fn each_way_a_meeting_stands_reads_otherwise() {
    let ways = ["open", "settled", "approved", "sent_back", "failed"];
    let line = |(attempt, stands)| json!({"run": "r-1", "piece": "solo", "attempt": attempt, "stands": stands, "began": attempt, "reads_as": 1});
    let lines: Vec<Value> = (0..).zip(ways).map(line).collect();
    let run = json!({"run": "r-1", "spec": "", "started": 1, "clone": null, "last": 1, "meetings": lines});
    let shown = |(attempt, stands)| {
        json!({"meetings": [run], "meeting":
            {"run": "r-1", "piece": "solo", "attempt": attempt, "stands": stands, "entries": []}})
    };
    let rooms: Vec<Value> = (0..).zip(ways).map(shown).collect();
    let drive = over_the_room(&format!(
        r##"
        const read = new Set();
        for (const room of {rooms}) {{
          askedRoom[askedRoom.length - 1](true, room); await settle();
          read.add(saidBy(["roomStands"])[0]);
          same(elapse(), [3000], "asked again"); await settle();
        }}
        same([read.size, read.has(null)], [{ways}, false], "over the meeting shown");
        const lines = list("roomList")[0].kids.flatMap(function(e){{ return e.tagName === "UL" ? e.kids : []; }}).map(texts);
        same(lines.map(function(line){{ return line[1]; }}), Array.from(read), "and in the list");
        same(new Set(lines.map(function(line){{ return line[2]; }})).size, {ways}, "each with when it began");
        "##,
        rooms = json!(rooms),
        ways = ways.len(),
    ));
    let address = "#/room/piece/r-1/solo/0";
    drive_page(address, "UTC", true, &drive, "each way a meeting stands");
}

/// A PIECE REVIEWED BY A PANEL THAT IS NO MEETING is not listed, and neither is its run, beside a run with a
/// meeting and with none; and the page says so where it says what else it does not list.
#[test]
fn a_piece_reviewed_by_a_panel_that_is_no_meeting_is_not_listed_and_its_run_is_not() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let by_steps = [
        "solo/implementer#0",
        "solo/lens:arch#0",
        "solo/adjudicator#0",
    ];
    for id in by_steps {
        record(root, ours, [asks(id), says(id, APPROVES)]);
    }
    record(root, ours, [status("reviewed", 0)]);
    let none = json!({"meetings": [], "meeting": null});
    assert_eq!(room_of(root, None), none, "reviewed, and never met on");
    let id = turn("lens:arch", 0, 1);
    record(
        root,
        OF_B,
        [starts("run-b", ANOTHER), asks(&id), says(&id, REMARK)],
    );
    let room = room_of(root, None);
    assert_eq!(listed(&room), [json!(["run-b", ["solo", 0, "open"]])]);
    let asked = format!("{ROOM}?spec={}", escaped(ANOTHER));
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let on_its_spec = json_at(&served, &asked);
    assert_eq!(on_its_spec["meeting"], Value::Null, "nor is it its spec's");

    let drive = over_the_room(&format!(
        r##"
        const unlisted = document.getElementById("roomUnlisted").textContent;
        same(/panel/.test(unlisted), true, "what is not listed");
        askedRoom[1](true, {none}); await settle();
        same(saidBy(["roomNone"])[0].endsWith(unlisted), true, "said with no meeting too");
        "##
    ));
    drive_page("#/room", "UTC", true, &drive, "what the room does not list");
}
