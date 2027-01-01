//! Periphery tests for spec 321's messages: what agents and orchestrators say to each other, as the
//! built binary's dash answers it. The record is made by the built `rigger say` in two clones on one
//! record, and by `messages::sent` where a corner needs what the command line cannot make alone, or more
//! messages than a test should start processes for. Each row of an answer is held to the record's own
//! message at the place it names.

use crate::common;
use crate::console_page::{dash_over, json_at};

use common::cli::{
    clone_at, copy_record, emit_decision, handed, init_event_log, pin_identity, read_run_events,
    record_files, rigger_file, run_rigger_ok, say_with, seed_on_the_run, seed_turn,
    temp_rigger_project, this_host, with_run_store, write_store_conn, SeatTurn, ORCHESTRATOR,
};
use common::fixtures::{sorted_dir_names, stamped, started, NOTHING, REMARK};
use common::served::http_probe;
use rigger::conductor::STREAM;
use rigger::eventstore::{Event, ExpectedRevision};
use rigger::messages::{self, Act, Agent, Named, Passed, Saying};
use rigger::run::live::Piece;
use rigger::run::stamp::Stamp;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

/// The route the page asks for the messages.
const MESSAGES: &str = "/api/console/messages";

/// The route it asks for the specs' meetings, read from what the messages are read from.
const ROOM: &str = "/api/console/room";

/// What the dash at `served` answers of the messages of `root`'s record, asked `query`. Each of its rows is
/// first held to be the record's message at the place it names, as `messages::view` gives it, and then
/// stands as its words, who it is from, what closed it and the meetings it stands in.
fn asked(root: &Path, served: &str, query: &str) -> Value {
    let recorded: BTreeMap<u64, Value> = (read_run_events(root).iter())
        .filter_map(|event| Some((event.position, messages::view(&messages::message(event)?))))
        .collect();
    let mut answer = json_at(served, &format!("{MESSAGES}{query}"));
    for list in ["messages", "changed"] {
        for row in answer[list].as_array_mut().expect("a list of rows") {
            let beside = row.as_object_mut().unwrap();
            let mut take = |key: &str| beside.remove(key).unwrap_or_else(|| panic!("no {key}"));
            let [place, from, closed, meetings] =
                ["place", "from", "closed", "meetings"].map(&mut take);
            assert_eq!(
                Some(&*row),
                recorded.get(&place.as_u64().unwrap()),
                "at {place}"
            );
            *row = json!([row["text"], from, closed, meetings]);
        }
    }
    answer
}

/// The place on `root`'s record of the message whose words are `text`.
fn place_of(root: &Path, text: &str) -> u64 {
    let events = read_run_events(root);
    let said =
        |event: &&Event| messages::message(event).is_some_and(|message| message.text == text);
    events.iter().find(said).expect("a message").position
}

/// An answer with nothing older, nothing newer, nothing missing and nothing changed: these `rows`.
fn all_of(rows: Value) -> Value {
    json!({"held": rows.as_array().unwrap().len(), "older": 0, "newer": 0, "missing": null,
        "messages": rows, "changed": []})
}

/// The event by which the clone at `root`'s orchestrator docs, or `agent` of a run of its, says `text`.
fn sent(root: &Path, act: Act, agent: Option<&Agent>, about: &[&str], text: &str) -> Event {
    let (clone, host) = (clone_at(root).0, this_host());
    let saying = Saying {
        text: text.to_string(),
        about: about.iter().map(|label| label.parse().unwrap()).collect(),
        act,
    };
    let by = Stamp::of_clone(&clone, &host, Some("docs".to_string()));
    let (_, event) = messages::sent(&saying, &by, agent, None, &Named::new(), &BTreeMap::new());
    let run = agent.map_or("", |agent| &agent.run);
    stamped(event, [run, &clone, &host, "docs"])
}

/// The decision `id`, no message, that supersedes `closes`.
fn closing(id: &str, closes: &str) -> Value {
    json!({"id": id, "summary": "decided", "supersedes": closes})
}

/// AN ASK IS OPEN UNTIL THE FIRST RECORD THAT CLOSES IT: of five asks made in one of two clones, when the
/// other answers one, its asker withdraws one, `rigger emit` closes one by a decision, and one it has
/// answered is then withdrawn and closed by a decision too, then each row says what closed it first, the
/// one nobody answered says nothing, and what `rigger owed` lists in both clones is that one alone. Asked
/// what came after the last ask, the dash answers each message sent since and beside them each ask that
/// was closed since, as it now reads, the one a decision closed among them though no message was recorded;
/// and by the moment of the last ask each still reads as open.
#[test]
fn an_ask_reads_as_the_first_record_that_closed_it_left_it_and_as_rigger_owed_lists_it() {
    let (one, two) = (temp_rigger_project(), temp_rigger_project());
    let (first, second) = (one.path(), two.path());
    init_event_log(first);
    let record = rigger_file(first, "events.db");
    write_store_conn(second, &format!("sqlite:{}", record.display()));
    for clone in [first, second] {
        pin_identity(clone, "one-project");
    }
    let docs =
        |flags: &[&str], text: &str| say_with(first, &[(ORCHESTRATOR, "docs")], flags, &[], text);
    let engine = |flags: &[&str], text: &str| {
        say_with(second, &[(ORCHESTRATOR, "engine")], flags, &["tag:x"], text)
    };
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(first, state.path());

    let texts = [
        "open?",
        "answered?",
        "withdrawn?",
        "decided?",
        "answered first?",
    ];
    let [open, answered, withdrawn, decided, first_of_three] =
        texts.map(|text| docs(&["--ask"], text));
    let last_ask = place_of(first, "answered first?");
    let ask = |text: &str, closed: Value| json!([text, "orchestrator", closed, []]);
    let said = |text: &str| json!([text, "orchestrator", null, []]);
    let all_open: Vec<Value> = texts.iter().map(|text| ask(text, Value::Null)).collect();
    assert_eq!(asked(first, &served, ""), all_of(json!(all_open)));

    let answer = engine(&["--answers", &answered], "yes");
    let withdrawal = docs(&["--answers", &withdrawn], "never mind");
    let earliest = engine(&["--answers", &first_of_three], "the first");
    docs(&["--answers", &first_of_three], "too late");
    emit_decision(first, &closing("d-9", &first_of_three));
    let after_the_messages = place_of(first, "too late");
    emit_decision(second, &closing("d-1", &decided));

    let closed = [
        ask("answered?", json!({"by": "answer", "id": answer})),
        ask("withdrawn?", json!({"by": "withdrawal", "id": withdrawal})),
        ask("decided?", json!({"by": "decision", "id": "d-1"})),
        ask("answered first?", json!({"by": "answer", "id": earliest})),
    ];
    let answers = ["yes", "never mind", "the first", "too late"].map(said);
    let now = [&[ask("open?", Value::Null)][..], &closed, &answers].concat();
    assert_eq!(asked(first, &served, ""), all_of(json!(now)));
    let since = asked(first, &served, &format!("?after={last_ask}"));
    assert_eq!(
        since,
        json!({"held": 9, "older": 5, "newer": 0, "missing": null, "messages": answers,
            "changed": closed})
    );
    let since = asked(first, &served, &format!("?after={after_the_messages}"));
    assert_eq!(
        since,
        json!({"held": 9, "older": 9, "newer": 0, "missing": null, "messages": [],
            "changed": [closed[2]]}),
        "no message was recorded"
    );
    let by_then = asked(first, &served, &format!("?at={last_ask}"));
    assert_eq!(by_then, all_of(json!(all_open)), "by the last ask");

    for clone in [first, second] {
        let owed = run_rigger_ok(clone, &["owed"]);
        let is_listed = [&open, &answered, &withdrawn, &decided, &first_of_three];
        let is_listed = is_listed.map(|id| owed.contains(id.as_str()));
        assert_eq!(is_listed, [true, false, false, false, false], "{owed}");
    }
}

/// WHO EACH IS FROM AND WHICH MEETINGS IT STANDS IN: with meetings on two specs under way, a message about
/// both names both, one about one names it, and its answer too; an agent's by the built `rigger say`,
/// rigger's own and the owner's word say whose they are and stand in none, the owner's with who passed it on
/// and when he typed it, as does one sent once its meeting has ended.
#[test]
fn a_message_says_whose_it_is_and_each_meeting_it_stands_in() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let whose = ["r-1", &*clone, &*host, "docs"];
    seed_on_the_run(root, started(whose));
    let turn = |spec, hash, attempt| SeatTurn {
        spec,
        hash,
        seats: &["critic"],
        seat: "critic",
        attempt,
    };
    let (nine, ten) = ("specs/9-a.md", "specs/10-b.md");
    let say = |flags: &[&str], labels: &[&str], text: &str| {
        say_with(root, &[(ORCHESTRATOR, "docs")], flags, labels, text)
    };
    say(&[], &["spec:9"], "before");
    seed_turn(root, turn(nine, "00000000000000aa", 0), REMARK);
    seed_turn(root, turn(ten, "00000000000000bb", 0), REMARK);
    let ask = say(&["--ask"], &["spec:9", "spec:10"], "on both?");
    let answer = say(&["--answers", &ask], &["spec:9"], "no");
    say(&[], &["file:specs/10-b.md"], "on ten");
    say(&[], &[], "on none");
    let agent = handed(whose, "u1/implementer#0");
    say_with(root, &agent, &[], &["spec:9"], "an agent's");
    let piece = |unit: &str| Piece {
        run: "r-1".to_string(),
        unit: unit.to_string(),
        orchestrator: "docs".to_string(),
    };
    let passed = Passed {
        line: "row-1".to_string(),
        at: UNIX_EPOCH + Duration::from_secs(60),
    };
    let meets = Act::Meets([piece("u1"), piece("u2")]);
    seed_on_the_run(root, sent(root, meets, None, &["spec:9"], "rigger's own"));
    let passes = Act::Passes(passed);
    seed_on_the_run(root, sent(root, passes, None, &["spec:9"], "the owner's"));
    seed_turn(root, turn(nine, "00000000000000aa", 1), NOTHING);
    say(&[], &["spec:9", "spec:10"], "after nine");

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let told = |text: &str, from: &str, meetings: &[&str]| json!([text, from, null, meetings]);
    let withdrawn = json!({"by": "withdrawal", "id": answer});
    let rows = json!([
        told("before", "orchestrator", &[]),
        ["on both?", "orchestrator", withdrawn, [ten, nine]],
        // It answers one that stands in both.
        told("no", "orchestrator", &[ten, nine]),
        told("on ten", "orchestrator", &[ten]),
        told("on none", "orchestrator", &[]),
        told("an agent's", "agent", &[]),
        told("rigger's own", "rigger", &[]),
        told("the owner's", "owner", &[]),
        told("after nine", "orchestrator", &[ten]),
    ]);
    assert_eq!(asked(root, &served, ""), all_of(rows));
    let answer = json_at(&served, MESSAGES);
    let said = |at: usize| &answer["messages"][at];
    let agent = json!({"run": "r-1", "role": "implementer", "piece": null});
    assert_eq!(said(5)["agent"], agent, "the agent's run and role");
    let passed_on = ["orchestrator", "typed"].map(|key| &said(7)[key]);
    assert_eq!(passed_on, ["docs", "1970-01-01T00:01:00Z"]);
}

/// A MESSAGE LEADS TO ITS PLACE IN THE CONFERENCE ROOM: one dash asked for the meetings and the messages in
/// turn, whichever first, as meetings begin and messages are sent between, misses none of either. Each message
/// stands in the meetings that the room shows it in, at the place the room shows it at, and in no other, by
/// an earlier place too; and an answer names its ask.
#[test]
fn a_message_stands_where_the_room_shows_it_whichever_is_asked_for_first() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let (nine, ten) = ("specs/9-a.md", "specs/10-b.md");
    let begin = |spec, hash| {
        let (seats, seat) = (&["critic"][..], "critic");
        let turn = SeatTurn {
            spec,
            hash,
            seats,
            seat,
            attempt: 0,
        };
        seed_turn(root, turn, REMARK);
    };
    let say = |flags: &[&str], labels: &[&str], text: &str| {
        say_with(root, &[(ORCHESTRATOR, "docs")], flags, labels, text)
    };
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    // Each message the room shows in a meeting, by its place, its id and the meeting's spec.
    let in_the_room = |at: &str| -> Vec<Value> {
        let mut shown = Vec::new();
        for spec in [ten, nine] {
            let room = json_at(&served, &format!("{ROOM}?spec={spec}{at}"));
            let entries = room["meeting"]["entries"].as_array().into_iter().flatten();
            let said = entries.filter(|entry| entry["kind"] == "message");
            shown.extend(said.map(|entry| json!([entry["at"], entry["id"], spec])));
        }
        shown
    };
    // The same of the messages, in the room's order.
    let in_the_messages = |at: &str| -> Vec<Value> {
        let answer = json_at(&served, &format!("{MESSAGES}?{at}"));
        let rows = answer["messages"].as_array().unwrap();
        let of = |spec: &'static str| {
            let stands = move |row: &&Value| {
                let meetings = row["meetings"].as_array().unwrap();
                meetings.iter().any(|meeting| meeting == spec)
            };
            let rows = rows.iter().filter(stands);
            rows.map(move |row| json!([row["place"], row["id"], spec]))
        };
        of(ten).chain(of(nine)).collect()
    };
    let standing = |of: &[(&str, &String, &str)]| -> Vec<Value> {
        let of = of.iter();
        of.map(|(text, id, spec)| json!([place_of(root, text), id, spec]))
            .collect()
    };

    begin(nine, "00000000000000aa");
    let ask = say(&["--ask"], &["spec:9", "spec:10"], "may I?");
    let first = standing(&[("may I?", &ask, nine)]);
    assert_eq!(in_the_messages(""), first, "the messages first");
    assert_eq!(in_the_room(""), first, "and then the room");

    begin(ten, "00000000000000bb");
    let both = say(&[], &["spec:9", "spec:10"], "on both");
    let answer = say(&["--answers", &ask], &[], "never mind");
    say(&[], &["spec:11"], "on neither");
    let then = standing(&[
        ("on both", &both, ten),
        ("may I?", &ask, nine),
        ("on both", &both, nine),
        ("never mind", &answer, nine),
    ]);
    assert_eq!(in_the_room(""), then, "the room first");
    assert_eq!(in_the_messages(""), then, "and then the messages");

    let by_then = format!("&at={}", place_of(root, "may I?"));
    assert_eq!(in_the_messages(&by_then), first, "by the ask");
    assert_eq!(in_the_room(&by_then), first, "by the ask, in the room");

    let rows = json_at(&served, MESSAGES);
    let answers = [0, 1, 2, 3].map(|n| rows["messages"][n]["answers"].clone());
    assert_eq!(
        answers,
        [Value::Null, Value::Null, json!(ask), Value::Null],
        "an answer names its ask"
    );
}

/// A PAGE AT A TIME: of 450 messages the newest 200 are answered, oldest first, with how many the record
/// holds and how many are older; the page before a place and the one after it, each at most 200, with what is
/// left on either side; and the page that ends with the message of an id. By a place all of that is counted
/// of what was recorded by then, and an id no message has by then is said to be missing. A place that is no
/// number is refused.
#[test]
fn messages_are_answered_a_page_at_a_time_from_either_side_of_a_place() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let text = |n: usize| format!("message {n}");
    let many: Vec<Event> = (1..=450)
        .map(|n| sent(root, Act::Tells, None, &[], &text(n)))
        .collect();
    let ids: Vec<Value> = many
        .iter()
        .map(|e| e.decode::<Value>().unwrap()["id"].clone())
        .collect();
    with_run_store(root, |store| {
        store.append(STREAM, ExpectedRevision::Any, &many).unwrap();
    });
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let place = |n: usize| place_of(root, &text(n));
    let id = |n: usize| ids[n - 1].as_str().unwrap().to_string();

    // (what is asked, the messages held, the first and the last answered)
    let pages = [
        (String::new(), 450, (251, 450)),
        (format!("?before={}", place(251)), 450, (51, 250)),
        (format!("?before={}", place(51)), 450, (1, 50)),
        (format!("?after={}", place(50)), 450, (51, 250)),
        (format!("?after={}", place(250)), 450, (251, 450)),
        (format!("?after={}", place(449)), 450, (450, 450)),
        (format!("?id={}", id(300)), 450, (101, 300)),
        (format!("?id={}", id(7)), 450, (1, 7)),
        (format!("?at={}", place(210)), 210, (11, 210)),
        (
            format!("?after={}&at={}", place(5), place(210)),
            210,
            (6, 205),
        ),
        (
            format!("?before={}&at={}", place(5), place(210)),
            210,
            (1, 4),
        ),
        (format!("?id={}&at={}", id(9), place(9)), 9, (1, 9)),
    ];
    for (query, held, (first, last)) in pages {
        let rows: Vec<Value> = (first..=last)
            .map(|n| json!([text(n), "orchestrator", null, []]))
            .collect();
        assert_eq!(
            asked(root, &served, &query),
            json!({"held": held, "older": first - 1, "newer": held - last, "missing": null,
                "messages": rows, "changed": []}),
            "{query}"
        );
    }
    let at = place(9);
    for (query, held, missing) in [
        (
            "?id=message-none".to_string(),
            450,
            "message-none".to_string(),
        ),
        (format!("?id={}&at={at}", id(10)), 9, id(10)),
    ] {
        assert_eq!(
            asked(root, &served, &query),
            json!({"held": held, "older": 0, "newer": 0, "missing": missing, "messages": [],
                "changed": []}),
            "{query}"
        );
    }
    for query in [
        "before=x",
        "after=",
        "at=-1",
        "after=1&at=1.5",
        "id=message-1&before=x",
    ] {
        let answer = http_probe(&served, &format!("{MESSAGES}?{query}")).expect("the dash answers");
        assert!(answer.starts_with("HTTP/1.1 400 "), "{query}: {answer}");
    }
}

/// WITH NO LOG the dash answers no message and makes no file. What it held of a record is let go once its file
/// is gone, and once the project's record is another store, and what stands there then is answered.
#[test]
fn with_no_log_there_is_no_message_and_none_of_another_record_is_held() {
    let dir = temp_rigger_project();
    let root = dir.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let files = || sorted_dir_names(&root.join(".rigger"));
    let answer = || json_at(&served, MESSAGES);
    let before = files();
    assert_eq!(answer(), all_of(json!([])), "no log");
    assert_eq!(files(), before, "the read makes no file");

    init_event_log(root);
    assert_eq!(answer(), all_of(json!([])), "a log with no message");
    let docs = [(ORCHESTRATOR, "docs")];
    say_with(root, &docs, &[], &[], "on the first");
    let texts = || {
        let answer = answer();
        let rows = answer["messages"].as_array().unwrap().iter();
        rows.map(|row| row["text"].clone()).collect::<Vec<_>>()
    };
    assert_eq!(texts(), ["on the first"]);

    let remove_the_log = || {
        for file in record_files(root) {
            std::fs::remove_file(file).unwrap();
        }
    };
    remove_the_log();
    assert_eq!(texts(), [""; 0], "its file is removed");
    init_event_log(root);
    say_with(root, &docs, &[], &[], "on a new one");
    assert_eq!(texts(), ["on a new one"]);

    // The record is a server's, which cannot be reached, while the file that stood here is made anew.
    write_store_conn(root, "kurrentdb://127.0.0.1:1/?tls=false");
    let unread = http_probe(&served, MESSAGES).expect("the dash answers");
    assert!(unread.starts_with("HTTP/1.1 500 "), "{unread}");
    remove_the_log();
    init_event_log(root);
    let anew = sent(root, Act::Tells, None, &[], "on the last");
    seed_on_the_run(root, anew);
    std::fs::remove_file(rigger_file(root, "store.conn")).unwrap();
    assert_eq!(texts(), ["on the last"]);
}

/// ANOTHER RECORD AT THE SAME PLACE, put there while nobody asks: given a dash that has answered two messages,
/// one of them in a meeting, when the record's file is made anew with fewer, as many or more, or an earlier
/// copy of it is put back, as another file or over it in place, or begun again with none, then the dash answers what
/// one started there just now does, of the messages and of the meetings, and so it does once one more is
/// recorded; also where the copy holds every message and lacks a turn of the meeting alone. Where a later copy of the same record is put there, all it held still stands and the rest is read.
#[test]
fn a_record_replaced_while_nobody_asks_is_answered_as_a_fresh_dash_answers_it() {
    let docs = [(ORCHESTRATOR, "docs")];
    let say = |root: &Path, text: &str| say_with(root, &docs, &[], &["spec:9"], text);
    // A turn of a meeting on a text of `hash`.
    let take_a_turn = |root: &Path, hash: &str, attempt: u32| {
        let (spec, seats, seat) = ("specs/9-a.md", &["critic"][..], "critic");
        let turn = SeatTurn {
            spec,
            hash,
            seats,
            seat,
            attempt,
        };
        seed_turn(root, turn, REMARK);
    };
    // A record of a meeting on a text of `hash` and of `texts` said in it.
    let of_a_meeting = |hash: &str, texts: &[&str]| {
        let dir = temp_rigger_project();
        pin_identity(dir.path(), "one-project");
        init_event_log(dir.path());
        take_a_turn(dir.path(), hash, 0);
        for text in texts {
            say(dir.path(), text);
        }
        dir
    };
    let anew = |texts: &[&str]| of_a_meeting("00000000000000bb", texts);
    let over_it = |from: &Path, root: &Path| {
        let [from, to] = [from, root].map(|root| rigger_file(root, "events.db"));
        std::fs::copy(from, to).unwrap();
    };
    let earlier = |root: &Path| {
        let copy = temp_rigger_project();
        copy_record(root, copy.path());
        copy
    };

    type Put<'a> = &'a dyn Fn(&Path, [&Path; 3]);
    let as_another = |texts: &'static [&'static str]| {
        move |root: &Path, _: [&Path; 3]| copy_record(anew(texts).path(), root)
    };
    let (shorter, as_long, longer) = (
        as_another(&["new one"]),
        as_another(&["new one", "new two"]),
        as_another(&["new one", "new two", "new three"]),
    );
    // (the case, what puts the record there, given the copies of one message, of two and of three, the messages)
    let cases: [(&str, Put, &[&str]); 9] = [
        ("made anew, shorter", &shorter, &["new one"]),
        ("made anew, as long", &as_long, &["new one", "new two"]),
        (
            "made anew, longer",
            &longer,
            &["new one", "new two", "new three"],
        ),
        (
            "made anew, over it in place",
            &|root, _| over_it(anew(&["new one", "new two"]).path(), root),
            &["new one", "new two"],
        ),
        (
            "an earlier copy",
            &|root, [one, _, _]| copy_record(one, root),
            &["old one"],
        ),
        (
            "an earlier copy, over it in place",
            &|root, [one, _, _]| over_it(one, root),
            &["old one"],
        ),
        (
            "an earlier copy that lacks a turn alone",
            &|root, [_, two, _]| copy_record(two, root),
            &["old one", "old two"],
        ),
        (
            "removed and begun again with no message",
            &|root, _| copy_record(anew(&[]).path(), root),
            &[],
        ),
        (
            "a later copy of the same record",
            &|root, [_, _, three]| copy_record(three, root),
            &["old one", "old two", "old three"],
        ),
    ];
    for (case, put, texts) in cases {
        let dir = of_a_meeting("00000000000000aa", &["old one"]);
        let root = dir.path();
        let one = earlier(root);
        say(root, "old two");
        let two = earlier(root);
        take_a_turn(root, "00000000000000aa", 1);
        let read = earlier(root);
        say(root, "old three");
        let three = earlier(root);
        copy_record(read.path(), root);

        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        let both = |served: &str| [MESSAGES, ROOM].map(|route| json_at(served, route));
        let rows = |texts: &[&str]| -> Value {
            let row = |text: &&str| json!([text, "orchestrator", null, ["specs/9-a.md"]]);
            texts.iter().map(row).collect()
        };
        both(&served);
        assert_eq!(
            asked(root, &served, ""),
            all_of(rows(&["old one", "old two"])),
            "{case}"
        );

        put(root, [&one, &two, &three].map(|copy| copy.path()));
        let mut texts = texts.to_vec();
        for more in [None, Some("one more")] {
            if let Some(more) = more {
                say(root, more);
                texts.push(more);
            }
            let held = both(&served);
            assert_eq!(
                asked(root, &served, ""),
                all_of(rows(&texts)),
                "{case}, {more:?}"
            );
            let state = tempfile::tempdir().unwrap();
            let (_fresh, fresh) = dash_over(root, state.path());
            assert_eq!(held, both(&fresh), "{case}, {more:?}: a fresh dash");
        }
    }
}
