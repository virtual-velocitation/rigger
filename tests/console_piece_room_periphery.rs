//! Periphery tests for spec 239: the Conference room lists and shows the meetings in which a run's pieces are
//! reviewed beside those on specs. The meetings are held by runs of the built `rigger` over the stand-in seats
//! of `piece_meeting`, or put on the record in the shapes such a run leaves where a corner needs one; the built
//! binary's dash is asked for them, and the served page's own script is run under node over its answers, as
//! `console_room_periphery` runs it for a spec's: for the order a meeting is told in, the attempts and the
//! runs told apart, the number each attempt reads as, each change with the checks that ran on it, the decider
//! and its ruling, what a seat decided, asked and told, each leading to the turn that made it, the orchestrators'
//! messages to the piece, why a meeting failed, what an open room shows of what is recorded meanwhile and of an
//! earlier moment, what moves a run up the list, what an address opens, what is told once another record stands in
//! the place of the one read, and the meetings of a run its clone has begun another after, whatever a reset moved to
//! the archive and whether that can be read, and of a clone that is gone or there again; and for the list, in its
//! one order, with what it folds and the one line a piece has in it.

use crate::common;
use crate::console_page::{
    dash_over, drive_page, escaped, json_at, over_the_room, room_of, told, turn as said, ROOM,
};

use common::cli::{
    clone_at, copy_record, emit_decision, handed, init_event_log, read_run_events, rigger_file,
    run_payloads, run_rigger_ok, say_with, seed_on_the_run, seed_turn, temp_project, this_host,
    SeatTurn, ORCHESTRATOR,
};
use common::episodes::{move_the_archive_aside, EpisodeArchive};
use common::fixtures::{
    a_harm, answering, asking_about, claiming, ev_value, not_knowing, piece_account, stamped,
    NOTHING, OF_B, REJECT_FEATURE, REMARK,
};
use common::piece_meeting::{
    meet, set_up, turn, Met, Play, ANSWER, APPROVES, BLAMES, BROKEN, BUILDER, HELD, IS_BROKEN,
    MENDED, POINT, REVIEWERS,
};
use common::repo::{critique_stub_records, hold_critique_turn, hold_critique_turns};
use common::served::http_probe;

use rigger::conductor::{strip_failure_marker, META_WORKTREE_SHA};
use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_GATE_VERDICT};
use rigger::eventstore::{Event, META_REPLAY_KEY};
use rigger::ledger::{
    STATUS_ANSWERED, STATUS_CHECKS_START, STATUS_REVIEW_ROUND_START, STATUS_SPECULATION_UNJUDGED,
    TYPE_DAG_RECORDED, TYPE_UNIT_FAILED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use rigger::messages::{self, Act, Named, Passed, Saying};
use rigger::metrics::TYPE_BLAST_RADIUS_COMPUTED;
use rigger::retention::EPISODE_ARCHIVE;
use rigger::review;
use rigger::run::live::LiveRun;
use rigger::run::stamp::Stamp;
use rigger::run::TYPE_RUN_STARTED;
use rigger::spawn::{
    attempt_of, spawn_role, spawn_turn_id, turn_of, SpawnEvent, SpawnResult, META_SPAWN,
    TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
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

/// What `room` lists, in order, each by its name alone: a run's id, and a spec's meeting its spec.
fn names(room: &Value) -> Vec<Value> {
    let rows = room["meetings"].as_array().unwrap().iter();
    let name = |row: &Value| match &row["run"] {
        Value::Null => row["spec"].clone(),
        run => run.clone(),
    };
    rows.map(name).collect()
}

/// The turn of the one seat asked on the spec `spec`, whose text is `hash`.
fn on_a_spec<'a>(spec: &'a str, hash: &'a str) -> SeatTurn<'a> {
    SeatTurn {
        spec,
        hash,
        seats: &["critic"],
        seat: "critic",
        attempt: 0,
    }
}

/// The mark of where a meeting ended.
fn ended() -> Value {
    json!({"by": null, "kind": "ended", "owed": null})
}

/// A seat asked and not heard yet.
fn asked(seat: &str) -> Value {
    json!({"by": seat, "kind": "asked"})
}

/// The builder's change `commit`, `gates` each gate that ran on it beside what it said where it is red, and
/// whether they are `running` still.
fn change(commit: &str, gates: &[(&str, Option<&str>)], running: bool) -> Value {
    let gates: Vec<Value> = (gates.iter())
        .map(|(gate, red)| json!({"gate": gate, "red": red}))
        .collect();
    json!({"by": BUILDER, "kind": "change", "commit": commit, "gates": gates, "running": running})
}

/// The ruling of the decider, which `approves`, its `words` those beside its verdict line.
fn ruled(approves: bool, words: &str) -> Value {
    json!({"by": DECIDER, "kind": "ruling", "approves": approves, "words": words})
}

/// The seat of the piece's decider.
const DECIDER: &str = "adjudicator";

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
        const when = function(entry){{ return timeSaid(entry.when); }};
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
        [
            &said("adversary", "nothing", NOTHING),
            &ruled(true, ""),
            &ended()
        ],
        "the seat is heard, and the ruling ends the meeting"
    );
}

/// What a change holds that git is never given: the marks of a merge left unresolved.
const CONFLICTED: &str = "<<<<<<< HEAD\nseven\n=======\neight\n>>>>>>> other\n";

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
/// lanes of a group, the first left red or its change refused by git, each told by its own turns alone, by how it
/// ended, with the cause the record gives, and by when it began. One attempt rerun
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
    let rows: [(&str, Play, &[Stands]); 4] = [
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
            &[
                ("failed", json!("gate:mended"), 1),
                ("settled", Value::Null, 1),
            ],
        ),
        (
            "two lanes, git refusing the change of the first",
            Play {
                says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
                leaves: &[(BUILDER, 0, "change.rs", CONFLICTED)],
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
            const attempts = function(){{ const line = pieces(list("roomList")[0]), all = links(line[0]);
              same([line.length, all[0].textContent], [1, "solo"], "the piece is one line");
              return all.slice(1).map(function(a){{ return a.textContent; }}).concat(texts(line[0])[2]); }};
            for (const [n, room] of {shown}.entries()) {{
              location.hash = "#/room/piece/{run}/solo/" + n; await settle();
              askedRoom[askedRoom.length - 1](true, room); await settle();
              same(attempts().map(numbered), {numbers:?}, "in the list");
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

/// A CHANGE THE BUILDER MADE STANDS WHERE ITS CHECKS BEGAN, in a run of the built `rigger` whose builder breaks a
/// gate and then mends it: two entries between the turns they came between, each with its commit and the
/// verdict of each gate that ran on it, the red one with what the gate said. Read while a gate is at work on the
/// first, that says so and holds the verdict there is. The gates that ran on the piece before its meeting and on
/// the merged tree are on the same record and not drawn. The page draws of each its commit and every gate, tells
/// red from green and a change whose gates run from one they are done with.
#[test]
fn each_change_stands_between_the_turns_it_came_between_with_its_gates_verdicts() {
    let mut met = set_up(Play {
        max_retries: 1,
        says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
        leaves: &[
            (BUILDER, 0, "change.rs", BROKEN),
            (BUILDER, 1, "change.rs", MENDED),
        ],
        ..Play::default()
    });
    let root = met.project.path().to_path_buf();
    let hold = hold_critique_turns(met.seats.path(), Some("mended"));
    let call = met.drive_until(&hold, &[turn(BUILDER, 0, 1)]);
    let running = room_of(&root, None);
    hold.release();
    let (out, err, _) = call.ended();
    met.ended(out, &err);
    assert!(met.landed(), "{}", met.output);

    let events = read_run_events(&root);
    let body = |event: &Event| event.decode::<Value>().unwrap();
    let commits: Vec<String> = (events.iter())
        .filter(|event| event.type_ == TYPE_UNIT_STATUS)
        .filter(|event| body(event)["status"] == STATUS_CHECKS_START)
        .filter(|event| body(event)["attempt"].is_number())
        .map(|event| event.meta[META_WORKTREE_SHA].clone())
        .collect();
    let [broken, mended] = &commits[..] else {
        panic!("two changes are made: {commits:?}");
    };
    let verdicts = events.iter().filter(|e| e.type_ == TYPE_GATE_VERDICT);
    let of_it = verdicts
        .map(body)
        .filter(|verdict| verdict["gate"] == "mended");
    let of_it: Vec<Value> = of_it.collect();
    let passed: Vec<bool> = of_it
        .iter()
        .map(|verdict| verdict["pass"] == true)
        .collect();
    assert_eq!(
        passed[..4],
        [true, false, true, true],
        "before the meeting, on each change, and on the merged tree"
    );
    let why = of_it[1]["evidence"].as_str().unwrap();
    assert!(why.contains(IS_BROKEN), "what the gate said: {why}");

    let answered = said(BUILDER, "answer", ANSWER);
    let begun = told(&root, &running);
    let first = change(broken, &[("ok", None)], true);
    let account = accounted(BUILDER, Some("turn"));
    let expected = [account.clone(), answered.clone(), first];
    assert_eq!(begun[3..], expected, "a gate at work");
    let room = room_of(&root, None);
    let whole = told(&root, &room);
    let expected = [
        account.clone(),
        answered.clone(),
        change(broken, &[("ok", None), ("mended", Some(why))], false),
        account,
        answered,
        change(mended, &[("ok", None), ("mended", None)], false),
    ];
    assert_eq!(whole[3..9], expected);
    let after = whole[9..12].iter().map(|entry| &entry["kind"]);
    assert!(after.eq(["turn"; 3]), "{whole:?}");
    assert_eq!(whole[12..], [ended()]);

    let drive = over_the_room(&format!(
        r##"
        askedRoom[askedRoom.length - 1](true, {running}); await settle();
        const begun = drawn()[5];
        same(elapse(), [3000], "asked again by itself"); await settle();
        askedRoom[askedRoom.length - 1](true, {room}); await settle();
        const red = drawn()[5], green = drawn()[8];
        same([begun, red, green].map(function(texts){{ return texts[0]; }}), Array(3).fill("{BUILDER}"), "the builder's");
        const holds = function(texts, words){{ return texts.some(function(said){{ return said.includes(words); }}); }};
        same([begun, red, green].map(function(texts){{ return [holds(texts, "{broken}"), holds(texts, "{mended}")]; }}),
          [[true, false], [true, false], [false, true]], "each by its commit");
        const why = {why};
        same([begun, red, green].map(function(texts){{ return holds(texts, why); }}), [false, true, false], "what the red one said");
        const lines = function(texts, gate){{ return texts.filter(function(said){{ return said.startsWith(gate + " "); }}); }};
        same([begun, red, green].map(function(texts){{ return lines(texts, "ok").length; }}), [1, 1, 1], "each gate that ran");
        same([lines(begun, "mended"), lines(red, "mended").length, lines(green, "mended").length], [[], 1, 1], "and none that has not");
        const verdict = function(texts, gate){{ return lines(texts, gate)[0].slice(gate.length).replace(why, "").trim(); }};
        same(verdict(green, "mended"), verdict(red, "ok"), "green is told one way");
        same(verdict(red, "mended") === verdict(green, "mended"), false, "and red another");
        const told = function(texts){{ return texts.filter(function(said){{ return lines([said], "ok").length + lines([said], "mended").length === 0; }}); }};
        const ofNow = told(begun).filter(function(said){{ return !holds(told(red), said); }});
        same(ofNow.length > 0, true, "its gates run, and then do not");
        same(list("roomDecisions").length, 0, "a change decides nothing");
        "##,
        why = json!(why),
    ));
    let address = format!("#/room/piece/{}/solo/0", the_run(&root).1);
    drive_page(&address, "UTC", true, &drive, "each change with its checks");
}

/// A CHANGE, ITS CHECKS AND THE RULING APPEAR IN THE OPEN ROOM AS THEY ARE RECORDED, by a dash up all along and
/// with no reload of the page, and the room asked for an earlier moment shows each as it stood then: a change
/// whose gates run still, one that is red, a decider asked and not heard. What gates say after the end, at the
/// door and on the merged tree, is on the record and changes nothing of it.
#[test]
fn a_change_its_checks_and_the_ruling_appear_as_recorded_and_stand_as_they_were_at_a_moment() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let (arch, builds) = (turn("lens:arch", 0, 1), turn(BUILDER, 0, 1));
    let again = turn(BUILDER, 0, 2);
    let judge = format!("solo/{DECIDER}#0");
    record(
        root,
        ours,
        [
            asks(&arch),
            says(&arch, HELD),
            asks(&builds),
            says(&builds, ANSWER),
        ],
    );
    let begins = |commit: &str| status(STATUS_CHECKS_START, 0).with_meta(META_WORKTREE_SHA, commit);
    // As the driver keys a gate's run on each change of a meeting, at the door and on the merged tree.
    let [on_first, on_next, at_door] = [1, 2, 3].map(|nth| format!("solo/gate:ok~reverify{nth}#0"));
    let merged = "solo/postmerge-gate:ok#0";
    let ran = |key: &str, red: Option<&str>| {
        let pass = red.is_none();
        let verdict = json!({"gate": "ok", "pass": pass, "evidence": red.unwrap_or("fine")});
        ev_value(TYPE_GATE_VERDICT, verdict).with_meta(META_REPLAY_KEY, key)
    };
    let red = [("ok", Some("it is red"))];
    let first = |gates, running| change("c-1", gates, running);
    let mended = |gates, running| change("c-2", gates, running);
    let answered = || said(BUILDER, "answer", ANSWER);
    let (broken, green) = (first(&red, false), mended(&[("ok", None)], false));
    let whole = [broken.clone(), answered(), green.clone()].into_iter();
    let whole: Vec<Value> = whole.chain([ruled(true, ""), ended()]).collect();
    // (the case, what is recorded, what stands after the builder's first answer)
    type Step<'a> = (&'a str, Event, Vec<Value>);
    let steps: [Step; 11] = [
        ("its checks begin", begins("c-1"), vec![first(&[], true)]),
        (
            "one is red",
            ran(&on_first, Some("it is red")),
            vec![first(&red, true)],
        ),
        (
            "the builder is asked",
            asks(&again),
            vec![broken.clone(), asked(BUILDER)],
        ),
        (
            "it answers",
            says(&again, ANSWER),
            vec![broken.clone(), answered()],
        ),
        (
            "the next one's begin",
            begins("c-2"),
            vec![broken.clone(), answered(), mended(&[], true)],
        ),
        (
            "it is green",
            ran(&on_next, None),
            vec![broken.clone(), answered(), mended(&[("ok", None)], true)],
        ),
        (
            "every gate is",
            status(STATUS_REVIEW_ROUND_START, 0),
            vec![broken.clone(), answered(), green.clone()],
        ),
        (
            "the decider is asked",
            asks(&judge),
            vec![broken.clone(), answered(), green.clone(), asked(DECIDER)],
        ),
        ("it rules", says(&judge, APPROVES), whole.clone()),
        (
            "a gate is red at the door",
            ran(&at_door, Some("it is red there")),
            whole.clone(),
        ),
        (
            "and on the merged tree",
            ran(merged, Some("it is red there")),
            whole,
        ),
    ];
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let url = asked_for("r-1", 0);
    let mut stood = Vec::new();
    for (case, recorded, stands_there) in steps {
        record(root, ours, [recorded]);
        let room = json_at(&served, &url);
        assert_eq!(told(root, &room)[2..], stands_there, "{case}");
        let at = read_run_events(root).last().unwrap().position;
        stood.push((case, at, room));
    }
    for (case, at, room) in &stood {
        let then = json_at(&served, &format!("{url}&at={at}"));
        assert_eq!(then, *room, "{case}: as it stood then");
    }

    let rooms: Vec<&Value> = stood.iter().map(|(.., room)| room).collect();
    let drive = over_the_room(&format!(
        r##"
        const ROOMS = {rooms}, URL = "{url}";
        const last = async function(answer){{ askedRoom[askedRoom.length - 1](true, answer); await settle(); }};
        const live = [];
        for (const room of ROOMS) {{
          if (live.length) {{ same(elapse(), [3000], "asked again by itself"); await settle(); }}
          await last(room);
          live.push(drawn());
        }}
        const B = "{BUILDER}", D = "{DECIDER}";
        same(live.slice(0, 8).map(function(texts){{ return texts.slice(2).map(function(said){{ return said[0]; }}); }}),
          [[B], [B], [B, B], [B, B], [B, B, B], [B, B, B], [B, B, B], [B, B, B, D]], "by whom");
        same(list("roomDecisions").length, 1, "and the ruling is what was decided");
        for (const [nth, at] of [[1, 2], [0, 1]]) {{
          slide(at); await settle();
          same(askedRoom[askedRoom.length - 1].url, URL + "&at=" + at, "the moment is asked for");
          await last(ROOMS[nth]);
          same(drawn(), live[nth], "drawn as it was then");
          same(list("roomDecisions").length, 0, "with nothing decided");
        }}
        "##,
        rooms = json!(rooms),
    ));
    drive_page(
        "#/room/piece/r-1/solo/0",
        "UTC",
        true,
        &drive,
        "a change, its checks and the ruling appear",
    );
}

/// THE DECIDER READS AS ASKED UNTIL IT HAS RULED, by a dash up all along: where it was last asked, whatever its
/// spawn came to that rules on nothing, and then as its ruling, its words without its verdict line and whether it approved,
/// which is what was decided. In a run of the built `rigger` a decider that blamed the infrastructure and was asked again
/// leaves that one ruling, and the page's list of decisions leads to it.
#[test]
fn a_decider_asked_reads_as_asked_and_then_as_its_one_ruling() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let met_on = turn("lens:arch", 0, 1);
    record(root, ours, [asks(&met_on), says(&met_on, HELD)]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let ids = ["#0", "#0~retry1", "#0~retry3"].map(|nth| format!("solo/{DECIDER}{nth}"));
    let waits = || vec![asked(DECIDER)];
    const WHY: &str = "The read is unscoped.";
    let sent_back = || vec![ruled(false, WHY), ended()];
    // (the case, what is recorded, what stands after the reviewer's turn, and how the meeting stands)
    type Step<'a> = (&'a str, Event, Vec<Value>, &'a str);
    let steps: [Step; 7] = [
        ("asked", asks(&ids[0]), waits(), "open"),
        ("its session lost", loses(&ids[0]), waits(), "open"),
        ("asked again", asks(&ids[1]), waits(), "open"),
        (
            "it blames the outage",
            says(&ids[1], BLAMES),
            waits(),
            "open",
        ),
        ("asked once more", asks(&ids[2]), waits(), "open"),
        (
            "it rules",
            says(&ids[2], &format!("{WHY}\n\n{REJECT_FEATURE}")),
            sent_back(),
            "sent_back",
        ),
        ("its attempt fails", fails(0), sent_back(), "sent_back"),
    ];
    for (case, recorded, stands_there, stands) in steps {
        let is_asked = recorded.type_ == TYPE_SPAWN_REQUESTED;
        record(root, ours, [recorded]);
        let room = json_at(&served, ROOM);
        let held = told(root, &room);
        assert_eq!(
            held[0],
            said("lens:arch", "for_the_decider", HELD),
            "{case}"
        );
        assert_eq!(held[1..], stands_there, "{case}");
        assert_eq!(room["meeting"]["stands"], stands, "{case}");
        if is_asked {
            let newest = read_run_events(root).last().unwrap().position;
            let at = &room["meeting"]["entries"][1]["at"];
            assert_eq!(*at, newest, "{case}: where it was asked last");
        }
    }

    let met = meet(Play {
        max_retries: 1,
        says: &[("lens:arch", &[HELD])],
        verdict: APPROVES,
        first_verdict: Some(BLAMES),
        ..Play::default()
    });
    assert!(met.landed(), "{}", met.output);
    let judged = met.asked();
    let judged = judged.iter().filter(|id| spawn_role(id) == DECIDER);
    assert_eq!(judged.count(), 2, "it was asked again: {}", met.output);
    let room = room_of(met.project.path(), None);
    let whole = told(met.project.path(), &room);
    assert_eq!(whole[3..], [ruled(true, ""), ended()]);

    let run = the_run(met.project.path()).1;
    let at = room["meeting"]["entries"][3]["at"].as_u64().unwrap();
    let back = json_at(&served, ROOM);
    let drive = over_the_room(&format!(
        r##"
        const ROOM = {room}, BACK = {back};
        askedRoom[1](true, ROOM); await settle();
        const decided = list("roomDecisions");
        same(decided.length, 1, "the ruling alone is a decision");
        const ruling = drawn()[3], line = texts(decided[0]);
        same(ruling[0], "{DECIDER}", "whose it is");
        same(line[0], ruling[1], "named the same");
        links(decided[0])[0].click(); await settle();
        same(location.hash, "#/room/piece/{run}/solo/0/{at}", "its line leads to it");
        askedRoom[askedRoom.length - 1](true, ROOM); await settle();
        const marked = list("roomTranscript").map(function(li){{ return li.getAttribute("aria-current"); }});
        same(marked, [null, null, null, "true", null], "which the address names");
        location.hash = "#/room/piece/r-1/solo/0"; await settle();
        askedRoom[askedRoom.length - 1](true, BACK); await settle();
        same([drawn()[1][0], drawn()[1][1] === ruling[1]], ["{DECIDER}", false], "one that sent it back reads otherwise");
        same([drawn()[1], texts(list("roomDecisions")[0])].map(function(said){{ return said.includes("{WHY}"); }}), [true, true], "with its words, in both");
        "##
    ));
    drive_page("#/room", "UTC", true, &drive, "the decider's ruling");
}

/// The decision `id` of `seat`, made in the turn `made_in` names by its kind, or in none of its.
fn decided(seat: &str, id: &str, made_in: Option<&str>) -> Value {
    let decision = json!({"by": seat, "kind": "decision", "id": id, "summary": IT_IS_SO,
        "request": null, "answers": null, "closes": false, "open": []});
    led(decision, seat, made_in)
}

/// The question `id` that `seat` raised, as [`asking_about`] words it about [`SPEC`], the orchestrator's where it
/// `is_open`.
fn questioned(seat: &str, id: &str, made_in: Option<&str>, is_open: bool) -> Value {
    let data = asking_about(id, SPEC);
    let of = &data["question"];
    let question = json!({"by": seat, "kind": "question", "id": id, "summary": data["summary"],
        "quote": of["quote"], "choices": of["choices"], "recommends": of["recommends"],
        "is_open": is_open, "the_owners_since": null});
    led(question, seat, made_in)
}

/// The account of `solo` that `seat` told again.
fn accounted(seat: &str, made_in: Option<&str>) -> Value {
    let account = json!({"by": seat, "kind": "account", "id": "account-solo", "summary": BEHAVES});
    led(account, seat, made_in)
}

/// The answer `id` of `by` to the question `q-1`.
fn answered(by: &str, id: &str, says: Option<&str>) -> Value {
    json!({"by": by, "kind": "answer", "id": id, "answers": {"question": "q-1", "says": says}, "open": []})
}

/// `entry`, which leads to the turn of `seat` that reads as `made_in`, and to itself with none.
fn led(mut entry: Value, seat: &str, made_in: Option<&str>) -> Value {
    if let Some(kind) = made_in {
        entry["made_in"] = json!([seat, kind]);
    }
    entry
}

/// What a decision here says, and what an account does.
const IT_IS_SO: &str = "The bound <i>is</i> seven.";
const BEHAVES: &str = "The system behaves as before.";

/// WHAT A SEAT DECIDES AND ASKS LEADS TO THE TURN THAT MADE IT, in a run of the built `rigger`: a reviewer does both in the
/// second turn of a session kept open since its first, which every record of that session names. Read while that
/// turn has no words yet, both lead to its request, and the answer given meanwhile at a terminal is there; once
/// its words are recorded, all lead to those, and never to the first turn. The account its builder told again leads to the
/// builder's turn. The page's list of decisions holds the decision and the answer, neither the question nor the
/// account, and its line for the decision opens the second turn, as the decision itself does.
#[test]
fn what_a_seat_decides_and_asks_in_a_later_turn_of_its_session_leads_to_that_turn() {
    let mut met = set_up(Play {
        max_retries: 1,
        says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
        leaves: &[(BUILDER, 0, "change.rs", MENDED)],
        ..Play::default()
    });
    let root = met.project.path().to_path_buf();
    let emits = |data: Value| format!("\"$RIGGER_TEST_BIN\" emit DecisionMade '{data}' >&2; ");
    let held =
        r#"echo $$ > "$here/held-decided"; while [ -e "$here/hold-decided" ]; do sleep 0.05; done"#;
    let records = [
        emits(json!({"id": "d-1", "summary": IT_IS_SO})),
        emits(asking_about("q-1", SPEC)),
        held.to_string(),
    ];
    critique_stub_records(met.seats.path(), "lens:arch", 1, &records.concat());
    let hold = hold_critique_turns(met.seats.path(), Some("decided"));
    let others = ["lens:sdet", "adversary"].map(|seat| turn(seat, 0, 2));
    let call = met.drive_until(&hold, &others);
    emit_decision(&root, &answering("a-1", "q-1", "go on"));
    let begun = room_of(&root, None);
    hold.release();
    let (out, err, _) = call.ended();
    met.ended(out, &err);
    assert!(met.landed(), "{}", met.output);

    let of_the_seat = |event: &&Event| {
        let id = event.decode::<Value>().unwrap()["id"].clone();
        event.type_ == TYPE_DECISION_MADE && (id == "d-1" || id == "q-1")
    };
    let events = read_run_events(&root);
    let stamps = events.iter().filter(of_the_seat);
    let stamps: Vec<&str> = stamps.map(|event| &*event.meta[META_SPAWN]).collect();
    let first = turn("lens:arch", 0, 1);
    assert_eq!(stamps, [&*first, &*first], "its session's first turn");

    let orchestrator = clone_at(&root).1;
    let recorded = |made_in| {
        vec![
            decided("lens:arch", "d-1", Some(made_in)),
            questioned("lens:arch", "q-1", Some(made_in), false),
            answered(&orchestrator, "a-1", Some("go on")),
        ]
    };
    let is_a_record = |entry: &Value| {
        ["decision", "question", "answer", "account"].contains(&entry["kind"].as_str().unwrap())
    };
    let room = room_of(&root, None);
    for (case, room, made_in) in [("no words yet", &begun, "asked"), ("heard", &room, "turn")] {
        let mut told = told(&root, room);
        told.retain(is_a_record);
        let mut expected = vec![accounted(BUILDER, Some("turn"))];
        expected.extend(recorded(made_in));
        assert_eq!(told, expected, "{case}");
    }
    let entries = room["meeting"]["entries"].as_array().unwrap();
    let arch = entries
        .iter()
        .filter(|e| e["by"] == "lens:arch" && e["kind"] == "turn");
    let arch: Vec<u64> = arch.map(|entry| entry["at"].as_u64().unwrap()).collect();
    let made = entries
        .iter()
        .position(|entry| entry["id"] == "d-1")
        .unwrap();
    assert_eq!(entries[made]["made_in"], arch[1], "the second of its turns");

    let run = the_run(&root).1;
    let drive = over_the_room(&format!(
        r##"
        const ROOM = {room}, TURN = "#/room/piece/{run}/solo/0/{second}";
        const last = async function(){{ askedRoom[askedRoom.length - 1](true, ROOM); await settle(); }};
        const marked = function(){{ return list("roomTranscript").findIndex(function(li){{ return li.getAttribute("aria-current") === "true"; }}); }};
        await last();
        const entries = ROOM.meeting.entries, made = {made};
        const second = entries.findIndex(function(entry){{ return entry.at === {second}; }});
        same(list("roomDecisions").map(function(li){{ return texts(li).some(function(said){{ return said === {it_is_so}; }}); }}),
          [true, false], "the decision and the answer, and no question or account");
        same(drawn()[made].includes({it_is_so}), true, "its words as text");
        links(list("roomDecisions")[0])[0].click(); await settle(); await last();
        same([location.hash, marked()], [TURN, second], "its line leads to the turn");
        location.hash = "#/room/piece/{run}/solo/0"; await settle(); await last();
        const own = links(list("roomTranscript")[made]);
        own[own.length - 1].click(); await settle(); await last();
        same([location.hash, marked()], [TURN, second], "and so does the decision");
        const account = entries.findIndex(function(entry){{ return entry.kind === "account"; }});
        const is = drawn().map(function(texts){{ return texts[1]; }});
        same(is[account] === is[made] || is[account].includes("account-solo") || !/account/.test(is[account]), false, "an account is named as that");
        "##,
        second = arch[1],
        it_is_so = json!(IT_IS_SO),
    ));
    drive_page(
        "#/room",
        "UTC",
        true,
        &drive,
        "a decision leads to its turn",
    );
}

/// WHERE EACH RECORD OF A SEAT LEADS as the record grows, by a dash up all along, and as it stood at each earlier
/// moment: to the turn its seat had under way then, by its request until the words or the loss of that session
/// stand, whichever turn its session began with; to itself where its seat had none under way; and the decider's to
/// its request, the one it was last asked by, and to its ruling from then on, beside which it is listed. An
/// answer that settles nothing is told, and not listed. What is told of no meeting of this attempt is not:
/// another attempt's, another run's, the builder's while it built, what a session was told and a claim; nor is
/// what is recorded once the meeting has ended.
#[test]
fn each_record_of_a_seat_leads_to_the_turn_that_was_under_way_as_it_was_made() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let arch = |n| turn("lens:arch", 0, n);
    let builds = |n| turn(BUILDER, 0, n);
    let judges = ["#0", "#0~retry1"].map(|nth| format!("solo/{DECIDER}{nth}"));
    let by =
        |spawn: &str, data: Value| ev_value(TYPE_DECISION_MADE, data).with_meta(META_SPAWN, spawn);
    let decides = |spawn: &str, id: &str| by(spawn, json!({"id": id, "summary": IT_IS_SO}));
    let at_a_terminal = |data: Value| ev_value(TYPE_DECISION_MADE, data);
    record(root, OF_B, [starts("run-b", ANOTHER)]);
    record(root, ours, [decides("solo/implementer#0", "d-0")]);
    record(root, ours, [asks(&arch(1)), says(&arch(1), HELD)]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    let (reviewer, judge) = ("lens:arch", DECIDER);
    let held = || said(reviewer, "for_the_decider", HELD);
    let lost = || json!({"by": reviewer, "kind": "lost", "why": "it ended"});
    let first = |made_in| decided(reviewer, "d-1", made_in);
    let second = |made_in| decided(reviewer, "d-2", made_in);
    let told_again = || accounted(BUILDER, Some("turn"));
    let replied = || said(BUILDER, "answer", ANSWER);
    let asks_of = || questioned(reviewer, "q-1", None, true);
    let settled = || questioned(reviewer, "q-1", None, false);
    let unknown = || answered(&name, "a-1", None);
    let settles = || answered(&name, "a-2", Some("go on"));
    // What stands once the builder has replied, and after the answers.
    let upto = move || vec![held(), first(Some("lost")), lost(), second(None)];
    let of_the_judge = |made_in| decided(judge, "d-3", made_in);
    let before = || {
        let more = [told_again(), replied(), settled(), unknown(), settles()];
        upto().into_iter().chain(more).collect::<Vec<_>>()
    };
    let with = |more: Vec<Value>| before().into_iter().chain(more).collect::<Vec<_>>();
    let ruled_on = || {
        let judged = [of_the_judge(Some("ruling")), ruled(true, ""), ended()];
        with(judged.to_vec())
    };
    // The question tells the answer given once its meeting is over, which is no entry of it.
    let answered_since = || {
        let mut told = ruled_on();
        let question = told.iter_mut().find(|entry| entry["kind"] == "question");
        question.unwrap()["answered"] = json!({"question": "q-1", "says": "wait"});
        told
    };
    // (the case, what is recorded and whose, all that is told then)
    type Step<'a> = (&'a str, Event, Vec<Value>);
    let steps: [Step; 23] = [
        ("asked again", asks(&arch(2)), vec![held(), asked(reviewer)]),
        (
            "it decides, and its session began as its first turn",
            decides(&arch(1), "d-1"),
            vec![held(), asked(reviewer), first(Some("asked"))],
        ),
        (
            "another attempt's seat does",
            decides(&turn(reviewer, 1, 1), "d-x"),
            vec![held(), asked(reviewer), first(Some("asked"))],
        ),
        (
            "its session is lost",
            loses(&arch(2)),
            vec![held(), first(Some("lost")), lost()],
        ),
        ("it decides with no turn", decides(&arch(2), "d-2"), upto()),
        (
            "the builder is asked",
            asks(&builds(1)),
            [upto(), vec![asked(BUILDER)]].concat(),
        ),
        (
            "it tells its account again",
            by(&builds(1), piece_account("solo", BEHAVES, "")),
            [
                upto(),
                vec![asked(BUILDER), accounted(BUILDER, Some("asked"))],
            ]
            .concat(),
        ),
        (
            "it answers",
            says(&builds(1), ANSWER),
            [upto(), vec![told_again(), replied()]].concat(),
        ),
        (
            "the reviewer asks",
            by(&arch(2), asking_about("q-1", SPEC)),
            [upto(), vec![told_again(), replied(), asks_of()]].concat(),
        ),
        (
            "nobody knows",
            at_a_terminal(not_knowing("a-1", "q-1")),
            [upto(), vec![told_again(), replied(), asks_of(), unknown()]].concat(),
        ),
        (
            "it is answered",
            at_a_terminal(answering("a-2", "q-1", "go on")),
            before(),
        ),
        (
            "another question is",
            at_a_terminal(answering("a-3", "q-9", "go on")),
            before(),
        ),
        (
            "a decision at a terminal",
            at_a_terminal(json!({"id": "d-8", "summary": IT_IS_SO, "governs": [SPEC]})),
            before(),
        ),
        (
            "a claim",
            by(&arch(2), claiming("c-1", "q-1", a_harm())),
            before(),
        ),
        (
            "what its session was told",
            by(
                &arch(2),
                json!({"id": "t-1", "summary": IT_IS_SO, "told":
                    {"session": "s", "records": [{"id": "d-8", "position": 1}]}}),
            ),
            before(),
        ),
        (
            "the decider is asked",
            asks(&judges[0]),
            with(vec![asked(judge)]),
        ),
        (
            "it decides",
            decides(&judges[0], "d-3"),
            with(vec![asked(judge), of_the_judge(Some("asked"))]),
        ),
        (
            "it blames the outage",
            says(&judges[0], BLAMES),
            with(vec![asked(judge), of_the_judge(Some("asked"))]),
        ),
        (
            "it is asked again",
            asks(&judges[1]),
            with(vec![of_the_judge(Some("asked")), asked(judge)]),
        ),
        ("it rules", says(&judges[1], APPROVES), ruled_on()),
        (
            "it decides once it is over",
            decides(&judges[1], "d-4"),
            ruled_on(),
        ),
        ("and so does a seat", decides(&arch(1), "d-5"), ruled_on()),
        (
            "an answer after it",
            at_a_terminal(answering("a-4", "q-1", "wait")),
            answered_since(),
        ),
    ];
    let url = asked_for("r-1", 0);
    let mut stood = Vec::new();
    for (case, recorded, holds) in steps {
        if case == "another attempt's seat does" {
            record(root, OF_B, [decides(&arch(2), "d-y")]);
        }
        record(root, ours, [recorded]);
        let room = json_at(&served, &url);
        assert_eq!(told(root, &room), holds, "{case}");
        let at = read_run_events(root).last().unwrap().position;
        stood.push((case, at, room));
    }
    for (case, at, room) in &stood {
        let then = json_at(&served, &format!("{url}&at={at}"));
        assert_eq!(then, *room, "{case}: as it stood then");
    }

    let nth = |case: &str| stood.iter().find(|(of, ..)| *of == case).unwrap();
    let place = |room: &Value, kind: &str| {
        let entries = room["meeting"]["entries"].as_array().unwrap().iter();
        let mut of_it = entries.filter(|e| e["by"] == DECIDER && e["kind"] == kind);
        of_it.next_back().unwrap()["at"].as_u64().unwrap()
    };
    let (waits, over) = (&nth("it is asked again").2, &nth("it rules").2);
    let (request, ruling) = (place(waits, "asked"), place(over, "ruling"));
    let drive = over_the_room(&format!(
        r##"
        const last = async function(answer){{ askedRoom[askedRoom.length - 1](true, answer); await settle(); }};
        const ids = function(){{ return list("roomDecisions").map(function(li){{
          return ["d-1", "d-2", "a-1", "a-2", "answer", "q-1", "d-3", "account"].filter(function(id){{ return texts(li)[0].includes(id); }})[0] || "other"; }}); }};
        const leadsTo = async function(at, answer){{
          links(list("roomDecisions")[3])[0].click(); await settle();
          same(location.hash, "#/room/piece/r-1/solo/0/" + at, "where the decider's decision leads"); await last(answer);
          same(saidBy(["roomSaid"]), [null], "a message of the meeting"); }};
        await last({waits});
        same(ids(), ["d-1", "d-2", "answer", "d-3"], "what was decided");
        await leadsTo({request}, {waits});
        location.hash = "#/room/piece/r-1/solo/0"; await settle(); await last({over});
        same(ids(), ["d-1", "d-2", "answer", "d-3", "other"], "and the ruling beside it");
        await leadsTo({ruling}, {over});
        "##
    ));
    let address = "#/room/piece/r-1/solo/0";
    drive_page(address, "UTC", true, &drive, "what the decider decided");
}

/// WHAT THE DECIDER RECORDS LEADS TO ITS RULING, in a run of the built `rigger`: one whose first session decides
/// something and then blames the infrastructure, and which rules when asked again.
#[test]
fn what_the_decider_of_a_run_decides_itself_leads_to_its_ruling() {
    let decision = json!({"id": "d-1", "summary": IT_IS_SO}).to_string();
    let met = meet(Play {
        max_retries: 1,
        says: &[("lens:arch", &[HELD])],
        verdict: APPROVES,
        first_verdict: Some(BLAMES),
        first_records: Some(&decision),
        ..Play::default()
    });
    assert!(met.landed(), "{}", met.output);
    let root = met.project.path();
    let whole = told(root, &room_of(root, None));
    let judged = [
        decided(DECIDER, "d-1", Some("ruling")),
        ruled(true, ""),
        ended(),
    ];
    assert_eq!(whole[3..], judged);
}

/// WITH THE PAGE OPEN, by a dash up all along: a decision made while its turn has no words appears and leads to
/// the request, in the transcript and in the list, an orchestrator's message and the answer to it appear after
/// it, and once the turn's words are recorded the decision drawn there already leads to those, all with no reload. A
/// slider moved back to before the words has it lead to the request again.
#[test]
fn a_decision_in_the_open_room_leads_to_its_turns_words_once_those_are_recorded() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let arch = turn("lens:arch", 0, 1);
    record(root, ours, begun("solo", "src/solo.rs"));
    record(root, ours, [asks(&arch)]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let url = asked_for("r-1", 0);

    let decision = json!({"id": "d-1", "summary": IT_IS_SO});
    let decision = ev_value(TYPE_DECISION_MADE, decision).with_meta(META_SPAWN, &arch);
    record(root, ours, [decision]);
    let waits = json_at(&served, &url);
    let says_as = |who: &str, flags: &[&str], labels: &[&str]| {
        say_with(root, &[(ORCHESTRATOR, who)], flags, labels, "is it seven?")
    };
    let ask = says_as("docs", &["--ask"], &["file:src/solo.rs"]);
    says_as("engine", &["--answers", &ask], &[]);
    let spoken_to = json_at(&served, &url);
    record(root, ours, [says(&arch, REMARK)]);
    let heard = json_at(&served, &url);
    let place = |room: &Value, kind: &str| {
        let entries = room["meeting"]["entries"].as_array().unwrap();
        let of_it = entries.iter().find(|entry| entry["kind"] == kind);
        of_it.expect(kind)["at"].as_u64().unwrap()
    };
    let (request, words) = (place(&waits, "asked"), place(&heard, "turn"));

    let drive = over_the_room(&format!(
        r##"
        const WAITS = {waits}, SPOKEN = {spoken_to}, HEARD = {heard};
        const last = async function(answer){{ askedRoom[askedRoom.length - 1](true, answer); await settle(); }};
        const next = async function(answer){{ same(elapse(), [3000], "asked again by itself"); await settle(); await last(answer); }};
        const by = function(){{ return drawn().map(function(texts){{ return texts[0]; }}); }};
        const leads = function(li){{ const to = links(li); return to[to.length - 1].getAttribute("href").split("?")[0]; }};
        const both = function(nth){{ return [leads(list("roomTranscript")[nth]), leads(list("roomDecisions")[0])]; }};
        const to = function(at){{ return Array(2).fill("#/room/piece/r-1/solo/0/" + at); }};
        await last(WAITS);
        same([by(), both(1)], [["lens:arch", "lens:arch"], to({request})], "it leads to the request");
        await next(SPOKEN);
        same([by(), both(1)], [["lens:arch", "lens:arch", "docs", "engine"], to({request})], "the messages appear");
        await next(HEARD);
        same([by(), both(0)], [["lens:arch", "docs", "engine", "lens:arch"], to({words})], "and then to the words");
        same(list("roomDecisions").length, 1, "listed once");
        slide(1); await settle(); await last(SPOKEN);
        same([by(), both(1)], [["lens:arch", "lens:arch", "docs", "engine"], to({request})], "as it stood before them");
        "##
    ));
    let claim = "a decision leads to the words once they are recorded";
    drive_page("#/room/piece/r-1/solo/0", "UTC", true, &drive, claim);
}

/// THE ORCHESTRATORS' MESSAGES TO A PIECE, sent by the built `rigger say` in mid meeting: one labelled with a file
/// the piece's criterion names is drawn with the answer to it, whatever that is about, and the page says of none
/// that the seats were not given it. Not drawn: one sent before the first turn was asked for, one after the end,
/// one on a file the piece only might touch or another names, and, with that label, an agent's, rigger's own and the
/// owner's word. None moves where the meeting was last spoken in.
#[test]
fn an_orchestrators_message_on_a_file_the_piece_names_is_drawn_with_the_answer_to_it() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    record(root, ours, begun("solo", "src/solo.rs"));
    record(root, ours, begun("other", "src/other.rs"));
    let says_of = |who: &str, flags: &[&str], labels: &[&str], text: &str| {
        say_with(root, &[(ORCHESTRATOR, who)], flags, labels, text)
    };
    const ITS_OWN: &[&str] = &["file:src/solo.rs"];
    let early = says_of("docs", &["--ask"], ITS_OWN, "before the first turn");
    let arch = turn("lens:arch", 0, 1);
    record(root, ours, [asks(&arch), says(&arch, HELD)]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let last = json_at(&served, ROOM)["meetings"][0]["last"].clone();

    let ask = says_of("docs", &["--ask"], ITS_OWN, "does it <b>hide</b>?");
    says_of("docs", &[], &["file:src/other.rs"], "on another's file");
    says_of("docs", &[], &["file:wide.rs"], "on one it might touch");
    says_of("docs", &[], &["run:r-1"], "on its run");
    says_of("docs", &[], &[], "on nothing");
    says_of("docs", &["--answers", &early], &[], "to one not drawn");
    let reply = says_of("engine", &["--answers", &ask], &["tag:x"], "it does");
    let agent = handed(ours, &arch);
    say_with(root, &agent, &[], ITS_OWN, "an agent's");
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
            about: ITS_OWN.iter().map(|label| label.parse().unwrap()).collect(),
            act,
        };
        let by = Stamp::of_clone(&clone, &host, Some("docs".to_string()));
        let (_, event) = messages::sent(
            text,
            &saying,
            &by,
            None,
            None,
            &Named::new(),
            &BTreeMap::new(),
        );
        record(root, ours, [event]);
    }
    let room = json_at(&served, ROOM);
    assert_eq!(
        room["meetings"][0]["last"], last,
        "no message is its last word"
    );
    let message = |by: &str, id: &str, text: &str, reply_to: Value| json!({"by": by, "kind": "message", "id": id, "text": text, "reply_to": reply_to});
    let drawn = [
        said("lens:arch", "for_the_decider", HELD),
        message("docs", &ask, "does it <b>hide</b>?", Value::Null),
        message("engine", &reply, "it does", json!(ask)),
    ];
    assert_eq!(told(root, &room), drawn);
    record(root, ours, [status("meeting-settled", 0)]);
    says_of("docs", &[], ITS_OWN, "after the end");
    let over = json_at(&served, ROOM);
    let whole: Vec<Value> = drawn.into_iter().chain([ended()]).collect();
    assert_eq!(told(root, &over), whole);
    assert_eq!(over, room_of(root, None), "a dash started now");

    seed_turn(
        root,
        SeatTurn {
            spec: ANOTHER,
            hash: "0123456789abcdef",
            seats: &["critic"],
            seat: "critic",
            attempt: 0,
        },
        REMARK,
    );
    let on_a_spec = says_of("docs", &[], &["spec:10"], "does it <b>hide</b>?");
    let asked = format!("{ROOM}?spec={}", escaped(ANOTHER));
    let of_the_spec = json_at(&served, &asked);
    let entries = of_the_spec["meeting"]["entries"].as_array().unwrap();
    assert_eq!(entries[1]["id"], on_a_spec);
    let drive = over_the_room(&format!(
        r##"
        askedRoom[1](true, {of_the_spec}); await settle();
        const inASpecs = drawn()[1];
        location.hash = "#/room/piece/r-1/solo/0"; await settle();
        askedRoom[askedRoom.length - 1](true, {over}); await settle();
        const inAPieces = drawn()[1];
        same([inAPieces[0], inAPieces.includes("does it <b>hide</b>?")], ["docs", true], "who, and the words as text");
        same([inASpecs.length, inAPieces.length], [5, 4], "only a spec's meeting says that the seats were not given it");
        same(list("roomDecisions").length, 0, "a message decides nothing");
        "##
    ));
    let address = format!("#/room/meeting/{ANOTHER}");
    drive_page(&address, "UTC", true, &drive, "the messages to a piece");
}

/// WHY A LANE FAILED THAT ENDED WITH NOBODY RULING is said of its meeting: the gates red on its last change, and
/// of one whose change git refused, with no gate red on record, that the record gives none, though a gate was red
/// on a change before its last. The list says of both the same, that they failed.
#[test]
fn a_lane_that_ended_with_nobody_ruling_names_the_gates_red_on_its_last_change() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let changes =
        |commit: &str, lane| status(STATUS_CHECKS_START, lane).with_meta(META_WORKTREE_SHA, commit);
    let verdict = |gate: &str, pass: bool, lane: u32| {
        let verdict = json!({"gate": gate, "pass": pass, "evidence": "it is red"});
        let key = format!("solo/gate:{gate}#{lane}");
        ev_value(TYPE_GATE_VERDICT, verdict).with_meta(META_REPLAY_KEY, key)
    };
    for lane in [0, 1] {
        let id = turn("lens:arch", lane, 1);
        record(root, ours, [asks(&id), says(&id, POINT)]);
    }
    let red = [changes("c0", 0), verdict("ok", true, 0)].into_iter();
    let red = red.chain(["fmt", "test"].map(|gate| verdict(gate, false, 0)));
    record(root, ours, red);
    let refused = [changes("c1", 1), verdict("fmt", false, 1)].into_iter();
    let refused = refused.chain([changes("c2", 1), verdict("fmt", true, 1)]);
    record(root, ours, refused);
    let ends = [0, 1].map(|lane| status(STATUS_SPECULATION_UNJUDGED, lane));
    record(root, ours, ends);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let rooms = [0, 1].map(|lane| json_at(&served, &asked_for("r-1", lane)));
    let stands = rooms.each_ref().map(|room| {
        let meeting = &room["meeting"];
        json!([meeting["stands"], meeting["cause"]])
    });
    let expected = [
        json!(["failed", "gate:fmt, gate:test"]),
        json!(["failed", null]),
    ];
    assert_eq!(stands, expected);

    let drive = over_the_room(&format!(
        r##"
        const why = [];
        for (const [lane, room] of {rooms}.entries()) {{
          location.hash = "#/room/piece/r-1/solo/" + lane; await settle();
          askedRoom[askedRoom.length - 1](true, room); await settle();
          why.push(saidBy(["roomStands"])[0]);
        }}
        const failed = texts(pieces(list("roomList")[0])[0])[1];
        const more = why.map(function(said){{ return said.startsWith(failed) ? said.slice(failed.length) : said; }});
        same(more[0].includes("gate:fmt, gate:test"), true, "the gates are named");
        same([more[1] === "", more[1].includes("gate:")], [false, false], "and that none is on record is said");
        "##,
        rooms = json!(rooms),
    ));
    drive_page("#/room", "UTC", true, &drive, "why a lane failed");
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

/// The start of the piece `piece` for a criterion that names `file`, which might touch `wide.rs` too.
fn begun(piece: &str, file: &str) -> [Event; 2] {
    let started = json!({"id": piece, "spec_criterion": "it works"});
    let radius = json!({"id": piece, "precise": [file], "safe": ["wide.rs"]});
    [
        ev_value(TYPE_UNIT_STARTED, started),
        ev_value(TYPE_BLAST_RADIUS_COMPUTED, radius),
    ]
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
    seed_turn(root, on_a_spec(ANOTHER, "fedcba9876543210"), REMARK);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    let verdict = || {
        let verdict = json!({"unit": "solo", "gate": "ok", "pass": true, "evidence": ""});
        let verdict = ev_value(TYPE_GATE_VERDICT, verdict);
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
            &|| record(root, OF_B, [status(STATUS_CHECKS_START, 0)]),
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
        assert_eq!(names(&room), order, "{case}");
        let meeting = &room["meeting"];
        let shown = match &meeting["run"] {
            Value::Null => &meeting["spec"],
            run => run,
        };
        assert_eq!(shown, opened, "{case}: the one last spoken in");
    }
}

/// THE LIST IS ONE, in one order: a run whose open meeting spoke last stands above a spec's older open one, and
/// behind every open one stand the ended, of either kind, each by its last word, a run's the newest of any of its
/// meetings.
#[test]
fn runs_and_specs_stand_in_one_list_the_open_first_and_then_by_their_last_word() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let met = |attempt, words| {
        let id = turn("lens:arch", attempt, 1);
        [asks(&id), says(&id, words)]
    };
    let [open, older, newer] = ["specs/1-open.md", "specs/2-older.md", "specs/3-newer.md"];
    seed_turn(root, on_a_spec(open, "1111111111111111"), REMARK);
    record(root, ours, met(0, REMARK).into_iter().chain([fails(0)]));
    seed_turn(root, on_a_spec(older, "2222222222222222"), NOTHING);
    let settles = status("meeting-settled", 1);
    record(root, ours, met(1, NOTHING).into_iter().chain([settles]));
    seed_turn(root, on_a_spec(newer, "3333333333333333"), NOTHING);
    let of_b = [starts("run-b", ANOTHER)].into_iter().chain(met(0, REMARK));
    record(root, OF_B, of_b);

    let room = room_of(root, None);
    assert_eq!(names(&room), ["run-b", open, newer, "r-1", older]);
    let listed = listed(&room);
    let ended = [&listed[2], &listed[3], &listed[4]];
    let run = json!(["r-1", ["solo", 0, "failed"], ["solo", 1, "settled"]]);
    let premise = [json!([newer, "settled"]), run, json!([older, "settled"])];
    assert_eq!(ended, premise.each_ref(), "premise: each has ended");
}

/// A RUN OF TWO PIECES WHOSE MEETINGS OVERLAP, over the built dash's answers, beside a spec's meeting that is the one
/// shown: its last word is the newest of any of its meetings, here one begun neither first nor last, as it is open and
/// as it has ended; each piece is one line, whatever began between two meetings of it; and the run stands unfolded
/// while that meeting is open and is one line once it has ended, with nobody touching it.
#[test]
fn a_run_goes_by_the_newest_word_of_any_piece_and_folds_by_itself_once_its_last_meeting_ends() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let met = |id: &str, words| [asks(id), says(id, words)];
    let others = |seat| spawn_turn_id("other", seat, 0, 1);
    let [shown, older] = ["specs/1-open.md", "specs/2-older.md"];
    record(root, ours, met(&turn("lens:arch", 0, 1), REMARK));
    record(root, ours, met(&others("lens:arch"), REMARK));
    record(root, ours, [fails(0)]);
    record(root, ours, met(&turn("lens:arch", 1, 1), NOTHING));
    record(root, ours, [status("meeting-settled", 1)]);
    seed_turn(root, on_a_spec(shown, "1111111111111111"), REMARK);
    record(root, ours, met(&others("lens:sdet"), NOTHING));
    seed_turn(root, on_a_spec(older, "2222222222222222"), NOTHING);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asked = format!("{ROOM}?spec={}", escaped(shown));
    let open = json_at(&served, &asked);
    let settles = json!({"id": "other", "status": "meeting-settled", "attempt": 0});
    record(root, ours, [ev_value(TYPE_UNIT_STATUS, settles)]);
    let over = json_at(&served, &asked);
    for (room, order, stands) in [
        (&open, ["r-1", shown, older], "open"),
        (&over, [shown, "r-1", older], "settled"),
    ] {
        assert_eq!(names(room), order, "{stands}");
        let run = &listed(room)[order.iter().position(|one| *one == "r-1").unwrap()];
        let meetings = json!([
            "r-1",
            ["solo", 0, "failed"],
            ["other", 0, stands],
            ["solo", 1, "settled"]
        ]);
        assert_eq!(*run, meetings);
    }

    let drive = over_the_room(&format!(
        r##"
        const run = function(){{ const folded = list("roomList").filter(fold); same(folded.length, 1, "one run is listed");
          return folded[0]; }};
        const lines = function(){{ return pieces(run()).map(function(li){{ return links(li).map(function(a){{
          return a.getAttribute("href"); }}); }}); }};
        const LINES = [["#/room/piece/r-1/solo/1", "#/room/piece/r-1/solo/0"], ["#/room/piece/r-1/other/0"]];
        askedRoom[1](true, {open}); await settle();
        same([fold(run()).open, lines()], [true, LINES], "unfolded while a meeting of it is open");
        same(elapse(), [3000], "asked again"); await settle();
        askedRoom[askedRoom.length - 1](true, {over}); await settle();
        same([fold(run()).open, lines()], [false, LINES], "and one line once that has ended");
        "##
    ));
    drive_page(
        &format!("#/room/meeting/{shown}"),
        "UTC",
        true,
        &drive,
        "a run of two pieces",
    );
}

/// THE LIST STAYS SHORT, over the built dash's answers of three runs, one of a piece met on in twelve attempts: the
/// run of the meeting shown and the one with an open meeting stand unfolded and the third is one line, and that
/// piece is one line whose links lead to each attempt, the last by its name, over how that one stands. What a reader
/// opened or closed stays so as the room reads again, its run told anew or not and another meeting shown, until the
/// reader goes to a meeting in a run they had closed.
#[test]
fn the_list_folds_each_run_but_the_open_and_the_shown_and_gives_a_piece_one_line() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = |run| [run, &*clone, &*host, &*name];
    let met = |attempt, words| {
        let id = turn("lens:arch", attempt, 1);
        [asks(&id), says(&id, words)]
    };
    for attempt in 0..11 {
        record(root, ours("r-1"), met(attempt, REMARK));
        record(root, ours("r-1"), [fails(attempt)]);
    }
    record(root, ours("r-1"), met(11, NOTHING));
    record(root, ours("r-1"), [status("meeting-settled", 11)]);
    record(root, ours("r-2"), [starts("r-2", "specs/2-second.md")]);
    record(root, ours("r-2"), met(0, NOTHING));
    record(root, ours("r-2"), [status("meeting-settled", 0)]);
    record(root, ours("r-3"), [starts("r-3", "specs/3-third.md")]);
    record(root, ours("r-3"), met(0, REMARK));

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let at = |run, attempt| json_at(&served, &asked_for(run, attempt));
    let [last, first, second, third] =
        [("r-1", 11), ("r-1", 0), ("r-2", 0), ("r-3", 0)].map(|(run, n)| at(run, n));
    assert_eq!(names(&last), ["r-3", "r-2", "r-1"]);
    let sdet = turn("lens:sdet", 0, 1);
    record(root, ours("r-3"), [asks(&sdet), says(&sdet, REMARK)]);
    let since = at("r-1", 0);
    assert_eq!(names(&since), ["r-3", "r-2", "r-1"]);
    // The run a reader opened, told anew as well.
    let mut anew = since.clone();
    let word = &mut anew["meetings"][1]["last"];
    *word = json!(word.as_u64().unwrap() + 3600);

    let drive = over_the_room(&format!(
        r##"
        const answered = async function(room){{ askedRoom[askedRoom.length - 1](true, room); await settle(); }};
        const again = async function(room){{ same(elapse(), [3000], "asked again"); await settle(); await answered(room); }};
        const goTo = async function(run, attempt, room){{ location.hash = "#/room/piece/" + run + "/solo/" + attempt;
          await settle(); await answered(room); }};
        const open = function(){{ return list("roomList").map(function(li){{ return fold(li).open; }}); }};
        const click = function(n){{ fold(list("roomList")[n]).kids[0].click(); }};
        await answered({last});
        same(open(), [true, false, true], "the run with an open meeting and the run shown are unfolded");
        same(list("roomList").map(function(li){{ return [li.kids.length, fold(li).kids[0].tagName, texts(fold(li).kids[0])[0]]; }}),
          [[1, "SUMMARY", "specs/3-third.md"], [1, "SUMMARY", "specs/2-second.md"], [1, "SUMMARY", "{SPEC}"]], "and each is one line");
        const lines = pieces(list("roomList")[2]), all = links(lines[0]);
        const places = function(ns){{ return ns.map(function(n){{ return "#/room/piece/r-1/solo/" + n; }}); }};
        same([lines.length, all.map(function(a){{ return a.getAttribute("href"); }})],
          [1, places([11, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10])], "the piece is one line that leads to each attempt");
        same(all.map(function(a){{ return a.textContent; }}),
          ["solo"].concat([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11].map(function(n){{ return "attempt " + n; }})), "each by its number");
        same([texts(lines[0])[1], /attempt (\d+)\b/.exec(texts(lines[0])[2])[1]], [saidBy(["roomStands"])[0], "12"], "over how the last stands");
        const current = function(){{ return links(list("roomList")[2]).map(function(a){{ return a.getAttribute("aria-current"); }}).indexOf("true"); }};
        same(current(), 0, "the last is the one shown");
        all[1].click(); await settle(); await answered({first});
        same([location.hash, current()], [places([0])[0], 1], "and then an earlier one");

        click(1); same(open(), [true, true, true], "a reader opens the third");
        await again({since}); same(open(), [true, true, true], "it stays open as the room reads again");
        await again({anew}); same(open(), [true, true, true], "and told anew");
        click(0); click(2); same(open(), [false, true, false], "a reader closes the others");
        await again({first}); same(open(), [false, true, false], "they stay closed, told anew or not");
        await goTo("r-1", 11, {last}); same(open(), [false, true, true], "but for the run of a meeting gone to");
        click(1); await goTo("r-2", 0, {second}); same(open(), [false, true, false], "as the third, and the one left folds");
        await goTo("r-3", 0, {third}); same(open(), [true, false, false], "nor does the third stay open by itself");
        "##
    ));
    drive_page(
        "#/room/piece/r-1/solo/11",
        "UTC",
        true,
        &drive,
        "the list stays short",
    );
}

/// TWO MEETINGS OF A PIECE THAT READ ONE NUMBER, as the lanes of a group do, are told apart on its line by when each
/// began, over answers of the dash's shape, and one that shares its number with none goes by that alone.
#[test]
fn two_attempts_that_read_one_number_are_told_apart_by_when_each_began() {
    let line = |(attempt, reads_as)| json!({"run": "r-1", "piece": "solo", "attempt": attempt, "stands": "failed", "began": attempt, "reads_as": reads_as});
    let lines: Vec<Value> = (0..).zip([1, 1, 2, 3, 3]).map(line).collect();
    let run = json!({"run": "r-1", "spec": "", "started": 1, "clone": null, "last": 1, "meetings": lines});
    let room = json!({"meetings": [run], "meeting": {"run": "r-1", "piece": "solo", "attempt": 4, "stands": "failed", "entries": []}});
    let drive = over_the_room(&format!(
        r##"
        askedRoom[1](true, {room}); await settle();
        const line = pieces(list("roomList")[0])[0], earlier = links(line).slice(1).map(function(a){{ return a.textContent; }});
        same(earlier[2], "attempt 2", "a number of its own");
        same(earlier.map(function(said){{ return /^attempt (\d+)\b/.exec(said)[1]; }}), ["1", "1", "2", "3"], "the number of each");
        same([earlier[0] === earlier[1], earlier[3] === "attempt 3", earlier[3] === texts(line)[2]], [false, false, false], "told apart");
        "##
    ));
    drive_page(
        "#/room/piece/r-1/solo/4",
        "UTC",
        true,
        &drive,
        "two attempts of one number",
    );
}

/// A MEETING SHOWN THAT THE LIST DOES NOT HOLD, as one nobody answered in once its run was followed, over answers of
/// the dash's shape: its run stands unfolded where the list has it for another meeting and is named over the meeting
/// shown, and no line of it reads as the one shown.
#[test]
fn the_run_of_a_meeting_shown_stands_unfolded_though_the_list_does_not_hold_that_meeting() {
    let run = |run, spec| {
        json!({"run": run, "spec": spec, "started": 1, "clone": null, "last": 1, "meetings": [
        {"run": run, "piece": "solo", "attempt": 0, "stands": "settled", "began": 1, "reads_as": 1}]})
    };
    let room = json!({"meetings": [run("r-1", SPEC), run("r-2", ANOTHER)], "meeting":
        {"run": "r-1", "piece": "solo", "attempt": 1, "stands": "left", "entries": []}});
    let drive = over_the_room(&format!(
        r##"
        askedRoom[1](true, {room}); await settle();
        same(list("roomList").map(function(li){{ return fold(li).open; }}), [true, false], "its run alone is unfolded");
        same(links(list("roomList")[0]).map(function(a){{ return a.getAttribute("aria-current"); }}), [null], "no line is the one shown");
        const of = saidBy(["roomOf"])[0];
        same([of.includes("{SPEC}"), /attempt \d/.test(of)], [true, false], "its run is named, and no number it has not");
        "##
    ));
    let address = "#/room/piece/r-1/solo/1";
    drive_page(
        address,
        "UTC",
        true,
        &drive,
        "a meeting the list does not hold",
    );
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
        const shown = function(){{ return links(list("roomList")[0]).map(function(a){{ return a.getAttribute("aria-current"); }}); }};
        const marked = function(){{ return list("roomTranscript").map(function(li){{ return li.getAttribute("aria-current"); }}); }};
        const words = function(){{ return drawn().map(function(texts){{ return texts[3]; }}); }};
        await last("{ROOM}", ONE);
        same([location.hash, shown(), words()], ["#/room/piece/r-1/solo/1", ["true", null], [{NOTHING:?}]], "none was named");
        links(list("roomList")[0])[1].click(); await last("{url}", ZERO);
        same([location.hash, shown(), words()], ["#/room/piece/r-1/solo/0", [null, "true"], [{REMARK:?}]], "the list leads to each");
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
/// once an earlier copy of the record is put back, and once that goes on with other words, or another seat asked,
/// at the very place of what it had read, what a dash started there just now does.
#[test]
fn a_runs_record_replaced_while_nobody_asks_is_told_as_a_fresh_dash_tells_it() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let (id, other) = (turn("lens:arch", 0, 1), turn("lens:sdet", 0, 1));
    let copied = || {
        let copy = temp_project();
        init_event_log(copy.path());
        copy_record(root, copy.path());
        copy
    };
    let begun = copied();
    record(root, ours, [asks(&id)]);
    let asked_once = copied();
    record(root, ours, [says(&id, REMARK)]);
    let heard_once = copied();
    let heard = |says, words| vec![said("lens:arch", says, words)];

    // (the case, the record read and what the meeting then holds, the earlier copy put back, what is recorded on
    // it, what the meeting holds since)
    let cases = [
        (
            "the copy alone",
            (&heard_once, heard("remark", REMARK)),
            &asked_once,
            None,
            vec![asked("lens:arch")],
        ),
        (
            "gone on from",
            (&heard_once, heard("remark", REMARK)),
            &asked_once,
            Some(says(&id, NOTHING)),
            heard("nothing", NOTHING),
        ),
        (
            "gone on from with another seat asked",
            (&asked_once, vec![asked("lens:arch")]),
            &begun,
            Some(asks(&other)),
            vec![asked("lens:sdet")],
        ),
    ];
    for (case, (read, first), earlier, goes_on, holds) in cases {
        copy_record(read.path(), root);
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        assert_eq!(told(root, &json_at(&served, ROOM)), first, "{case}: first");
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
    let ways = ["open", "settled", "approved", "sent_back", "failed", "left"];
    let line = |(attempt, stands)| json!({"run": "r-1", "piece": stands, "attempt": attempt, "stands": stands, "began": attempt, "reads_as": 1});
    let lines: Vec<Value> = (0..).zip(ways).map(line).collect();
    let run = json!({"run": "r-1", "spec": "", "started": 1, "clone": null, "last": 1, "meetings": lines});
    let shown = |(attempt, stands)| {
        json!({"meetings": [run], "meeting":
            {"run": "r-1", "piece": stands, "attempt": attempt, "stands": stands, "entries": []}})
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
        same([read.size, read.has(null), read.has("undefined")], [{ways}, false, false], "over the meeting shown");
        const lines = pieces(list("roomList")[0]).map(texts);
        same(lines.map(function(line){{ return line[1]; }}), Array.from(read), "and in the list");
        same(new Set(lines.map(function(line){{ return line[2]; }})).size, {ways}, "each with when it began");
        same(lines[0][2].endsWith(", 00:00:00 UTC"), true, "to the second, on a 24-hour clock that says its zone: " + lines[0][2]);
        "##,
        rooms = json!(rooms),
        ways = ways.len(),
    ));
    let address = "#/room/piece/r-1/open/0";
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

/// A seat asked in a run that holds no more, which never answered.
fn never_answered(seat: &str) -> Value {
    json!({"by": seat, "kind": "never_answered"})
}

/// What `rooms` answers once a reset has moved the ended runs' agents' starts from the log of `root`.
fn after_a_reset(root: &Path, rooms: impl Fn() -> Vec<Value>) -> Vec<Value> {
    let asks = |root| {
        let events = read_run_events(root);
        let asks = events.iter().filter(|e| e.type_ == TYPE_SPAWN_REQUESTED);
        asks.count()
    };
    let before = asks(root);
    run_rigger_ok(root, &["reset", "--runs"]);
    assert!(asks(root) < before, "premise: agents' starts are moved");
    rooms()
}

/// A MEETING IN A RUN SINCE FOLLOWED, held by a run of the built `rigger` whose builder changed the code twice
/// and whose decider ruled, reads the same before `rigger reset --runs`, after it, and from a dash started after
/// it: in the list, by a dash up since before its clone began another run as by one started then, and opened,
/// each word, change, check and ruling as it read while its run stood.
#[test]
fn a_meeting_in_a_run_since_followed_reads_the_same_whatever_a_reset_moved() {
    let met = meet(Play {
        max_retries: 1,
        says: &[("lens:arch", &[POINT, HELD]), (BUILDER, &[ANSWER, ANSWER])],
        verdict: APPROVES,
        leaves: &[
            (BUILDER, 0, "change.rs", BROKEN),
            (BUILDER, 1, "change.rs", MENDED),
        ],
        ..Play::default()
    });
    assert!(met.landed(), "{}", met.output);
    let root = met.project.path();
    let (_, run) = the_run(root);
    let (clone, name) = clone_at(root);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let url = asked_for(&run, 0);
    let stood = json_at(&served, &url);
    let line = [json!([run, ["solo", 0, "approved"]])];
    assert_eq!(listed(&stood), line);
    let kinds = stood["meeting"]["entries"].as_array().unwrap().iter();
    let kinds: Vec<&str> = kinds.map(|entry| entry["kind"].as_str().unwrap()).collect();
    for kind in ["turn", "change", "ruling", "ended"] {
        assert!(kinds.contains(&kind), "premise: {kind} is told: {kinds:?}");
    }

    let ours = ["r-2", &*clone, &this_host(), &*name];
    record(root, ours, [starts("r-2", ANOTHER)]);
    let answers = || vec![json_at(&served, ROOM), json_at(&served, &url)];
    let followed = answers();
    for room in &followed {
        assert_eq!(room["meeting"], stood["meeting"], "as while its run stood");
        assert_eq!(listed(room), line);
        assert_eq!(room["meetings"], followed[0]["meetings"]);
    }
    let fresh = || {
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        vec![json_at(&served, ROOM), json_at(&served, &url)]
    };
    assert_eq!(fresh(), followed, "a dash started before the reset");
    assert_eq!(after_a_reset(root, answers), followed, "after it");
    assert_eq!(fresh(), followed, "a dash started after it");
    let row = |room: &Value| {
        let (row, line) = (&room["meetings"][0], &room["meetings"][0]["meetings"][0]);
        json!([row["spec"], row["started"], row["clone"], line["reads_as"]])
    };
    assert_eq!(row(&followed[0]), row(&stood), "how it is named");
}

/// A MEETING THAT NEVER ENDED, in a run its clone began another after, reads as left, by a dash up all along as by
/// one started since, before a reset and after it: with what was said, the seat that never answered and a change
/// whose gates no longer run, and no message sent once its run had been followed. As of a place before that it is
/// open. Nobody says it is in progress: it stands behind an open one, whenever that was last spoken in.
#[test]
fn a_meeting_that_never_ended_in_a_run_since_followed_reads_as_left() {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let [arch, sdet, _] = REVIEWERS.map(|seat| turn(seat, 0, 1));
    let says_of = |text| {
        let who = [(ORCHESTRATOR, "docs")];
        say_with(root, &who, &[], &["file:src/solo.rs"], text)
    };
    record(root, OF_B, [starts("run-b", ANOTHER), asks(&arch)]);
    record(root, ours, begun("solo", "src/solo.rs"));
    record(root, ours, [asks(&arch), asks(&sdet), says(&arch, REMARK)]);
    let id = says_of("in mid meeting");
    let changed = status(STATUS_CHECKS_START, 0).with_meta(META_WORKTREE_SHA, "c0ffee");
    record(root, ours, [changed]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let url = asked_for("r-1", 0);
    let stood = json_at(&served, &url);
    let message = json!({"by": "docs", "kind": "message", "id": id, "text": "in mid meeting", "reply_to": null});
    let told_by = |asked: Value, running| {
        vec![
            asked,
            said("lens:arch", "remark", REMARK),
            message.clone(),
            change("c0ffee", &[], running),
        ]
    };
    assert_eq!(told(root, &stood), told_by(asked("lens:sdet"), true));
    let (of_b, line) = (json!(["run-b", ["solo", 0, "open"]]), |stands| {
        json!(["r-1", ["solo", 0, stands]])
    });
    assert_eq!(listed(&stood), [line("open"), of_b.clone()]);

    record(root, ["r-2", &clone, &host, &name], [starts("r-2", SPEC)]);
    says_of("once its run was followed");
    let events = read_run_events(root);
    let change = events.iter().rfind(|e| e.type_ == TYPE_UNIT_STATUS);
    let then = format!("{url}&at={}", change.unwrap().position);
    let answers = || [&url, &then].map(|url| json_at(&served, url)).to_vec();
    let left = answers();
    assert_eq!(listed(&left[0]), [of_b, line("left")]);
    assert_eq!(left[0]["meeting"]["stands"], "left");
    let whole = told_by(never_answered("lens:sdet"), false);
    assert_eq!(told(root, &left[0]), whole);
    assert_eq!(left[1]["meeting"], stood["meeting"], "as it stood then");
    let fresh = || {
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        [&url, &then].map(|url| json_at(&served, url)).to_vec()
    };
    assert_eq!(fresh(), left, "a dash started since");
    assert_eq!(after_a_reset(root, answers), left, "after a reset");
    assert_eq!(fresh(), left, "and a dash started after it");

    let drive = over_the_room(&format!(
        r##"
        askedRoom[1](true, {stood}); await settle();
        const heard = drawn()[0], open = saidBy(["roomStands"])[0];
        same(elapse(), [3000], "asked again"); await settle();
        askedRoom[askedRoom.length - 1](true, {left}); await settle();
        same([heard[0], drawn()[0][0]], ["lens:sdet", "lens:sdet"], "the seat asked");
        same(drawn()[0][1] === heard[1], false, "is no longer waited for");
        same(saidBy(["roomStands"])[0] === open, false, "nor is the meeting open");
        "##,
        left = left[0],
    ));
    let address = "#/room/piece/r-1/solo/0";
    drive_page(address, "UTC", true, &drive, "a meeting that was left");
}

/// A MEETING WHOSE TURNS WERE ALL ASKED AND NONE RECORDED is listed while its run stands. Once its clone began
/// another run no dash lists it, neither the one up since before nor one started later, and its address opens it
/// from both, as left, before a reset as after it.
#[test]
fn a_meeting_in_which_nobody_answered_is_listed_while_its_run_stands_and_opens_by_its_address_since(
) {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let ours = ["r-1", &*clone, &*host, &*name];
    let ids = ["lens:arch", "lens:sdet"].map(|seat| turn(seat, 0, 1));
    record(root, ours, ids.iter().map(|id| asks(id)));
    // That its host found a session silent is no answer.
    let silent = SpawnResult::liveness_fault(&*ids[0], "it went silent", "hang");
    record(root, ours, [silent.to_event().unwrap()]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let url = asked_for("r-1", 0);
    let stood = json_at(&served, &url);
    assert_eq!(listed(&stood), [json!(["r-1", ["solo", 0, "open"]])]);
    assert_eq!(told(root, &stood), ["lens:arch", "lens:sdet"].map(asked));

    record(root, ["r-2", &clone, &host, &name], [starts("r-2", SPEC)]);
    let none = json!({"meetings": [], "meeting": null});
    let answers = || vec![json_at(&served, ROOM), json_at(&served, &url)];
    let since = answers();
    assert_eq!(since[0], none);
    assert_eq!(listed(&since[1]), Vec::<Value>::new());
    assert_eq!(since[1]["meeting"]["stands"], "left");
    let seats = ["lens:arch", "lens:sdet"].map(never_answered);
    assert_eq!(told(root, &since[1]), seats);
    let fresh = || {
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        vec![json_at(&served, ROOM), json_at(&served, &url)]
    };
    assert_eq!(fresh(), since, "a dash started since");
    assert_eq!(after_a_reset(root, answers), since, "after a reset");
    assert_eq!(fresh(), since, "and a dash started after it");
}

/// THE RUN OF A CLONE THAT IS GONE, which no start followed: once the clone's directory is removed, with nothing
/// recorded, its meeting reads as left by a dash up all along as by one started since, before a reset and after
/// it, with the seat that never answered; and one nobody answered in is not listed and opens by its address. Once
/// the clone is there again its meetings read as they did; and where a reset moved its records meanwhile, the
/// meeting somebody spoke in is listed still and each opens whole by its address, by either dash, and so it does as
/// its run goes on. Once the clone is gone again both dashes tell what was recorded while it was back.
#[test]
fn the_meetings_of_a_clone_that_is_gone_read_as_left_until_it_is_there_again() {
    let (dir, ..) = a_run_under_way();
    let root = dir.path();
    let another = tempfile::tempdir().unwrap();
    let theirs = another.path().join("theirs");
    let goes = || std::fs::remove_dir(&theirs).unwrap();
    let is_back = || std::fs::create_dir(&theirs).unwrap();
    is_back();
    let (clone, name) = clone_at(&theirs);
    let ours = ["r-theirs", &*clone, &this_host(), &*name];
    let [arch, sdet, _] = REVIEWERS.map(|seat| turn(seat, 0, 1));
    let unheard = turn("lens:arch", 1, 1);
    record(root, ours, [starts("r-theirs", ANOTHER)]);
    record(root, ours, [asks(&arch), asks(&sdet), says(&arch, REMARK)]);
    record(root, ours, [asks(&unheard)]);
    // A reset moves nothing recorded since the newest start.
    record(root, OF_B, [starts("run-b", SPEC)]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let urls = [0, 1].map(|attempt| asked_for("r-theirs", attempt));
    let answers = || urls.each_ref().map(|url| json_at(&served, url)).to_vec();
    let fresh = || {
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        urls.each_ref().map(|url| json_at(&served, url)).to_vec()
    };
    let stood = answers();
    let both = json!(["r-theirs", ["solo", 0, "open"], ["solo", 1, "open"]]);
    assert_eq!(listed(&stood[0]), [both]);

    goes();
    let left = answers();
    for room in &left {
        assert_eq!(listed(room), [json!(["r-theirs", ["solo", 0, "left"]])]);
        assert_eq!(room["meeting"]["stands"], "left");
    }
    let heard = said("lens:arch", "remark", REMARK);
    assert_eq!(told(root, &left[0]), [never_answered("lens:sdet"), heard]);
    assert_eq!(told(root, &left[1]), [never_answered("lens:arch")]);
    assert_eq!(fresh(), left, "a dash started since");
    is_back();
    assert_eq!(answers(), stood, "there again");
    goes();
    assert_eq!(after_a_reset(root, answers), left, "after a reset");
    assert_eq!(fresh(), left, "and a dash started after it");

    is_back();
    for (case, rooms) in [("up all along", answers()), ("started since", fresh())] {
        let lines = &rooms[0]["meetings"][0]["meetings"];
        let line = lines.as_array().into_iter().flatten().next();
        let stands = line.map(|line| json!([line["attempt"], line["stands"]]));
        assert_eq!(stands, Some(json!([0, "open"])), "{case}: in the list");
        for (room, stood) in rooms.iter().zip(&stood) {
            assert_eq!(room["meeting"], stood["meeting"], "{case}: opened");
        }
    }

    record(root, ours, [says(&sdet, NOTHING), fails(0)]);
    let heard = [
        said("lens:arch", "remark", REMARK),
        said("lens:sdet", "nothing", NOTHING),
        ended(),
    ];
    for (case, rooms) in [("up all along", answers()), ("started since", fresh())] {
        let line = &rooms[0]["meetings"][0]["meetings"][0];
        let stands = [&line["attempt"], &line["stands"]];
        assert_eq!(stands, [&json!(0), &json!("failed")], "{case}: gone on");
        assert_eq!(told(root, &rooms[0]), heard, "{case}: gone on, opened");
    }

    let other = turn("lens:sdet", 1, 1);
    record(root, ours, [asks(&other), says(&other, REMARK)]);
    let back = answers();
    assert_eq!(
        fresh()[1]["meeting"],
        back[1]["meeting"],
        "while it is back"
    );
    goes();
    let rooms = answers();
    let entries = rooms[1]["meeting"]["entries"].as_array().unwrap().iter();
    let seats = entries.map(|entry| json!([entry["by"], entry["kind"]]));
    let seats: Vec<Value> = seats.collect();
    let both = [
        json!(["lens:arch", "never_answered"]),
        json!(["lens:sdet", "turn"]),
    ];
    assert_eq!(seats, both, "gone again");
    assert_eq!(fresh(), rooms, "gone again, by a dash started since");
}

/// A MEETING OF A CLONE THAT IS THERE AGAIN, whose agents' starts a reset moved while it was gone, opens by its
/// address from a dash started since, whether a seat was heard in it, and it is listed, or nobody was, and only the
/// archive speaks of it; and says why it cannot be read where the archive is damaged.
#[test]
fn a_meeting_of_a_clone_that_is_there_again_opens_by_its_address_or_says_why_it_cannot_be_read() {
    for is_heard in [true, false] {
        let (dir, ..) = a_run_under_way();
        let root = dir.path();
        let another = tempfile::tempdir().unwrap();
        let theirs = another.path().join("theirs");
        std::fs::create_dir(&theirs).unwrap();
        let (clone, name) = clone_at(&theirs);
        let ours = ["r-theirs", &*clone, &this_host(), &*name];
        let id = turn("lens:arch", 0, 1);
        record(root, ours, [starts("r-theirs", ANOTHER), asks(&id)]);
        record(root, ours, is_heard.then(|| says(&id, REMARK)));
        record(root, OF_B, [starts("run-b", SPEC)]);
        let fresh = || {
            let state = tempfile::tempdir().unwrap();
            let (_dash, served) = dash_over(root, state.path());
            json_at(&served, &asked_for("r-theirs", 0))
        };
        let stood = fresh();
        assert_eq!(stood["meeting"]["stands"], "open", "premise: it is told");
        std::fs::remove_dir(&theirs).unwrap();
        after_a_reset(root, Vec::new);
        std::fs::create_dir(&theirs).unwrap();

        let line = is_heard.then(|| json!(["r-theirs", ["solo", 0, "open"]]));
        let room = fresh();
        assert_eq!(listed(&room), Vec::from_iter(line.clone()));
        assert_eq!(room["meeting"], stood["meeting"], "heard: {is_heard}");

        drop(move_the_archive_aside(root));
        let kind = EpisodeArchive::NotADatabase;
        let why = kind.words(&kind.stands_beside(root));
        let room = fresh();
        assert_eq!(listed(&room), Vec::from_iter(line));
        let unread = json!({"run": "r-theirs", "piece": "solo", "attempt": 0, "why": why});
        assert_eq!([&room["meeting"], &room["unread"]], [&Value::Null, &unread]);
    }
}

/// THE RUN OF A CLONE THAT IS THERE AGAIN, whose plan a reset moved while it was gone, may have records in the
/// archive though it is its clone's latest: where that cannot be read or is not there, the list of runs, the run's
/// heading, its account, its story and its brief say so, and none says that an unreadable one holds no plan, whether or not an agent of it ended. The latest run of
/// a clone that was there all along lacks nothing.
#[test]
fn a_run_of_a_clone_that_is_there_again_says_what_stands_of_the_archive_that_may_hold_more_of_it() {
    for is_heard in [true, false] {
        let (dir, ..) = a_run_under_way();
        let root = dir.path();
        let another = tempfile::tempdir().unwrap();
        let theirs = another.path().join("theirs");
        std::fs::create_dir(&theirs).unwrap();
        let (clone, name) = clone_at(&theirs);
        let ours = ["r-theirs", &*clone, &this_host(), &*name];
        let id = turn("lens:arch", 0, 1);
        let plan = ev_value(TYPE_DAG_RECORDED, json!({"units": ["solo"]}));
        record(root, ours, [starts("r-theirs", ANOTHER), plan, asks(&id)]);
        record(root, ours, is_heard.then(|| says(&id, REMARK)));
        record(root, OF_B, [starts("run-b", SPEC)]);
        std::fs::remove_dir(&theirs).unwrap();
        after_a_reset(root, Vec::new);
        std::fs::create_dir(&theirs).unwrap();

        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        let of =
            |run: &str, route: &str| json_at(&served, &format!("/api/console/run{route}?id={run}"));
        let count = |list: &Value| {
            let rows = list["runs"].as_array().unwrap().iter();
            let row = rows.clone().find(|row| row["id"] == "r-theirs");
            row.unwrap()["count"]["kind"].clone()
        };
        let says = |case: &str, archive: Value, [counted, plan]: [&str; 2]| {
            for list in [json_at(&served, "/api/console/runs"), of("r-theirs", "")] {
                assert_eq!(
                    [&list["archive"], &count(&list)],
                    [&archive, &json!(counted)],
                    "{case}"
                );
            }
            for route in ["/account", "/brief"] {
                let told = of("r-theirs", route);
                assert_eq!(
                    [&told["archive"], &told["plan"]],
                    [&archive, &json!(plan)],
                    "{case}: {route}"
                );
                assert_eq!(told["latest"], true, "{case}: {route}");
            }
            assert_eq!(of("r-theirs", "/story")["archive"], archive, "{case}");
            for route in ["", "/account", "/brief", "/story"] {
                assert_eq!(
                    of("run-b", route)["archive"],
                    json!({"state": "read"}),
                    "{case}: {route}"
                );
            }
        };
        says("read", json!({"state": "read"}), ["counted", "recorded"]);
        drop(move_the_archive_aside(root));
        let absent = json!({"state": "absent"});
        says("absent", absent, ["plan-not-recorded", "not-recorded"]);
        let kind = EpisodeArchive::NotADatabase;
        let reason = kind.words(&kind.stands_beside(root));
        let unreadable = json!({"state": "unreadable", "reason": reason});
        says("unreadable", unreadable, ["plan-unreadable", "unreadable"]);
    }
}

/// A record on which three runs of one clone followed each other, the first two with a meeting on `solo` in which
/// one reviewer spoke and the third with none, and a spec's meeting, spoken in first.
fn two_runs_since_followed() -> tempfile::TempDir {
    let (dir, clone, name) = a_run_under_way();
    let (root, host) = (dir.path(), this_host());
    let on_a_spec = SeatTurn {
        spec: ANOTHER,
        hash: "fedcba9876543210",
        seats: &["critic"],
        seat: "critic",
        attempt: 0,
    };
    seed_turn(root, on_a_spec, NOTHING);
    let id = turn("lens:arch", 0, 1);
    for (run, words) in [("r-1", REMARK), ("r-2", HELD)] {
        if run != "r-1" {
            record(root, [run, &clone, &host, &name], [starts(run, SPEC)]);
        }
        let meets = [asks(&id), says(&id, words), status("meeting-settled", 0)];
        record(root, [run, &clone, &host, &name], meets);
    }
    record(root, ["r-3", &clone, &host, &name], [starts("r-3", SPEC)]);
    dir
}

/// WITH THE ARCHIVE DAMAGED the list is whole, a spec's meeting opens, and the meeting of a sealed run says why it
/// cannot be read, asked for by its address and where the room opens it as the one last spoken in; the page says
/// so under its name. With the archive gone from beside the log it says that the record holds its turns no more.
#[test]
fn with_the_archive_damaged_the_list_stands_and_a_sealed_runs_meeting_says_why_it_cannot_be_read() {
    let dir = two_runs_since_followed();
    let root = dir.path();
    let asked_on_a_spec = format!("{ROOM}?spec={}", escaped(ANOTHER));
    run_rigger_ok(root, &["reset", "--runs"]);
    let archive = rigger_file(root, EPISODE_ARCHIVE);
    assert!(archive.is_file(), "premise: the runs are sealed");
    let (whole, on_a_spec) = (room_of(root, None), room_of(root, Some(ANOTHER)));
    let lines = [
        json!(["r-2", ["solo", 0, "settled"]]),
        json!(["r-1", ["solo", 0, "settled"]]),
        json!([ANOTHER, "settled"]),
    ];
    assert_eq!(listed(&whole), lines);
    let heard = [said("lens:arch", "for_the_decider", HELD), ended()];
    assert_eq!(
        told(root, &whole),
        heard,
        "the one last spoken in is opened"
    );

    drop(move_the_archive_aside(root));
    let gone = room_of(root, None);
    let kind = EpisodeArchive::NotADatabase;
    let damaged = kind.stands_beside(root);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let unread = json_at(&served, ROOM);
    for (case, room) in [("gone", &gone), ("damaged", &unread)] {
        assert_eq!(room["meetings"], whole["meetings"], "{case}: the list");
        assert_eq!(room["meeting"], Value::Null, "{case}");
    }
    let of = |run: &str, why: &str| json!({"run": run, "piece": "solo", "attempt": 0, "why": why});
    assert_eq!(unread["unread"], of("r-2", &kind.words(&damaged)));
    assert_eq!(gone["unread"], of("r-2", review::NO_LONGER_HELD));
    let first = json_at(&served, &asked_for("r-1", 0));
    assert_eq!(first["unread"], of("r-1", &kind.words(&damaged)));
    assert_eq!(json_at(&served, &asked_on_a_spec), on_a_spec);

    let drive = over_the_room(&format!(
        r##"
        const WHY = {why};
        askedRoom[1](true, {unread}); await settle();
        const said = saidBy(["roomName", "roomSaid"]);
        same([said[0], said[1].includes(WHY)], ["solo", true], "under its name, why");
        same([saidBy(["roomOf"])[0] === null, drawn()], [false, []], "of its run, and nothing of it is drawn");
        same(location.hash, "#/room/piece/r-2/solo/0", "its address, which is asked for next");
        same(list("roomList").filter(fold).map(function(li){{ return fold(li).open; }}), [true, false], "its run alone is unfolded");
        askedRoom[askedRoom.length - 1](true, {whole}); await settle();
        same([drawn().length, saidBy(["roomSaid"])], [2, [null]], "once it can be read, it is drawn");
        "##,
        why = json!(kind.words(&damaged)),
    ));
    drive_page(
        "#/room",
        "UTC",
        true,
        &drive,
        "a meeting that cannot be read",
    );
}

/// A RUN IS READ ONCE AS ITS MEETING IS OPENED and by no later asking, whichever other run another window shows: a
/// dash that opened the meetings of two sealed runs answers both whole, in turn, once the archive they were read
/// from is gone, and as they stood at a place.
#[test]
fn a_run_opened_in_one_window_is_not_read_again_for_another() {
    let dir = two_runs_since_followed();
    let root = dir.path();
    run_rigger_ok(root, &["reset", "--runs"]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let windows = ["r-1", "r-2"].map(|run| asked_for(run, 0));
    let open = || windows.each_ref().map(|url| json_at(&served, url));
    let first = open();
    for (room, words) in first.iter().zip([
        said("lens:arch", "remark", REMARK),
        said("lens:arch", "for_the_decider", HELD),
    ]) {
        assert_eq!(told(root, room), [words, ended()]);
    }
    drop(move_the_archive_aside(root));
    for n in 1..=2 {
        assert_eq!(open(), first, "asked for again, {n}");
    }
    let spoken = first[0]["meeting"]["entries"][0]["at"].as_u64().unwrap();
    let then = json_at(&served, &format!("{}&at={spoken}", windows[0]));
    assert_eq!(then["meeting"]["stands"], "open", "its run stood then");
    assert_eq!(told(root, &then), [said("lens:arch", "remark", REMARK)]);
}
