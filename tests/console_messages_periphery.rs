//! Periphery tests for spec 321's messages: what agents and orchestrators say to each other, as the
//! built binary's dash answers it. The record is made by the built `rigger say` in two clones on one
//! record, and by `messages::sent` where a corner needs what the command line cannot make alone, or more
//! messages than a test should start processes for. Each row of an answer is held to the record's own
//! message at the place it names. And the served page's own script is run under node, over the stand-in
//! browser of `console_page`, for what the Messages view draws of the dash's answers: a row is found by its
//! message's id, which its address ends with, and held to the values the record gives. So is each question and
//! each answer to one, raised and given by the built `rigger emit`, which stand among the messages.

use crate::common;
use crate::console_page::{
    dash_over, drive_page, json_at, over_the_palette, over_the_served_core, WHEN,
};

use common::cli::{
    clone_at, copy_record, emit_decision, handed, init_event_log, pin_identity, read_run_events,
    record_files, recorded_at, rigger_file, run_rigger_envs_ok, run_rigger_ok, say_with,
    seed_on_the_run, seed_turn, temp_rigger_project, this_host, typed_now, with_run_store,
    write_store_conn, HostsRecord, SeatTurn, ORCHESTRATOR,
};
use common::fixtures::{
    a_question, answering, asking_about, decision, handing_over, named, not_knowing, raising,
    sorted_dir_names, stamped, started, NOTHING, REMARK,
};
use common::served::{body_of, http_probe};
use rigger::conductor::STREAM;
use rigger::eventstore::{utc, Event, ExpectedRevision};
use rigger::messages::{self, Act, Agent, Named, Passed, Saying};
use rigger::run::live::LiveRun;
use rigger::run::stamp::Stamp;
use rigger::spawn::META_SPAWN;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The route the page asks for the messages.
const MESSAGES: &str = "/api/console/messages";

/// The route it asks for the specs' meetings, read from what the messages are read from.
const ROOM: &str = "/api/console/room";

/// What the dash at `served` answers of the messages of `root`'s record, asked `query`. Each of its rows is
/// first held to be the record's message at the place it names, as `messages::view` gives it, and then
/// stands as its words, who it is from, what closed it and the meetings it stands in; a question's or an
/// answer's stands as [`of_a_question`] gives it.
fn asked(root: &Path, served: &str, query: &str) -> Value {
    let events = read_run_events(root);
    let recorded: BTreeMap<u64, Value> = (events.iter())
        .filter_map(|event| Some((event.position, messages::view(&messages::message(event)?))))
        .collect();
    let mut answer = json_at(served, &format!("{MESSAGES}{query}"));
    for list in ["messages", "changed"] {
        for row in answer[list].as_array_mut().expect("a list of rows") {
            if row.get("question").or(row.get("answer")).is_some() {
                *row = of_a_question(&events, row);
                continue;
            }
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

/// The `row` of a question or of an answer to one, first held to stand at the first of `events` under its id,
/// at that record's time and as an agent's only where it names one: its id, who asked or answered, the agent,
/// and what it asks or answers. A question is held to be handed over by nobody, and to be the owner's since it
/// was asked where that was at a terminal and no answer stands.
fn of_a_question(events: &[Event], row: &Value) -> Value {
    let first = &events[places_in(events, row["id"].as_str().unwrap())[0].0];
    assert_eq!(row["place"], first.position, "{row}");
    assert_eq!(row["at"], utc(first.recorded_at), "{row}");
    let from = match row["agent"].is_null() {
        true => "terminal",
        false => "agent",
    };
    assert_eq!(row["from"], from, "{row}");
    let mut of = row.get("question").or(row.get("answer")).cloned().unwrap();
    if row.get("question").is_some() {
        let asks = of.as_object_mut().unwrap();
        let is_his = from == "terminal" && asks["stands"].is_null();
        let since = is_his.then(|| utc(first.recorded_at));
        let whose = ["the_owners_since", "handed_over"].map(|key| asks.remove(key));
        assert_eq!(whose, [Some(json!(since)), Some(json!([]))], "{row}");
    }
    json!([row["id"], row["by"], row["agent"], of])
}

/// Which of `events` are under `id`, each by its index and its place, in order.
fn places_in(events: &[Event], id: &str) -> Vec<(usize, u64)> {
    let is_its = |event: &Event| {
        let data: Option<Value> = event.decode();
        data.is_some_and(|data| data["id"] == id)
    };
    let under = events.iter().enumerate().filter(|(_, event)| is_its(event));
    under.map(|(n, event)| (n, event.position)).collect()
}

/// The places on `root`'s record of each record under `id`, in order.
fn places_of(root: &Path, id: &str) -> Vec<u64> {
    let places = places_in(&read_run_events(root), id).into_iter();
    places.map(|(_, place)| place).collect()
}

/// What [`asked`] gives of the question `asks` raised, asked by `by`, an `agent` or null, to which `answers` were
/// given, the one that `stands` among them, and which stands in `meetings`, each spec's with its place there.
fn question(
    asks: &Value,
    (by, agent): (&str, Value),
    (answers, stands): (&[&str], Option<&str>),
    meetings: Value,
) -> Value {
    let mut of = asks["question"].clone();
    of["summary"] = asks["summary"].clone();
    of["answers"] = json!(answers);
    of["stands"] = json!(stands);
    of["meetings"] = meetings;
    json!([asks["id"], by, agent, of])
}

/// What [`asked`] gives of the answer `id` of `by` to `question`, which says `says`, null for an "I don't know".
fn answer(id: &str, by: &str, question: &str, says: Value) -> Value {
    json!([id, by, null, {"question": question, "says": says}])
}

/// `rigger emit` of the decision `payload` in `root`, `envs` in its environment.
fn emit_as(root: &Path, envs: &[(&str, &str)], payload: &Value) {
    let args = ["emit", "DecisionMade", &payload.to_string()];
    run_rigger_envs_ok(root, &args, envs);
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
pub fn sent(root: &Path, act: Act, agent: Option<&Agent>, about: &[&str], text: &str) -> Event {
    let (clone, host) = (clone_at(root).0, this_host());
    let saying = Saying {
        text: text.to_string(),
        about: about.iter().map(|label| label.parse().unwrap()).collect(),
        act,
    };
    let by = Stamp::of_clone(&clone, &host, Some("docs".to_string()));
    let (_, event) = messages::sent(
        &uuid::Uuid::new_v4().to_string(),
        &saying,
        &by,
        agent,
        None,
        &Named::new(),
        &BTreeMap::new(),
    );
    let run = agent.map_or("", |agent| &agent.run);
    stamped(event, [run, &clone, &host, "docs"])
}

/// What rigger itself says in `root`'s project about `about`, in the words `text`.
fn riggers_own(root: &Path, about: &[&str], text: &str) -> Event {
    let live = |run: &str| LiveRun {
        run: run.to_string(),
        orchestrator: "docs".to_string(),
    };
    let meets = Act::Meets([live("r-1"), live("r-2")]);
    sent(root, meets, None, about, text)
}

/// Put `message 1` to `message <count>` on `root`'s record, each told by an orchestrator: their ids, in order.
fn said_in_turn(root: &Path, count: usize) -> Vec<Value> {
    let many: Vec<Event> = (1..=count)
        .map(|n| sent(root, Act::Tells, None, &[], &format!("message {n}")))
        .collect();
    with_run_store(root, |store| {
        store.append(STREAM, ExpectedRevision::Any, &many).unwrap();
    });
    (many.iter())
        .map(|event| event.decode::<Value>().unwrap()["id"].clone())
        .collect()
}

/// The critic's turn `attempt` on the text of `hash` of `spec`, in a meeting it holds alone.
fn critics<'a>(spec: &'a str, hash: &'a str, attempt: u32) -> SeatTurn<'a> {
    SeatTurn {
        spec,
        hash,
        seats: &["critic"],
        seat: "critic",
        attempt,
    }
}

/// The decision `id`, no message, that supersedes `closes`.
fn closing(id: &str, closes: &str) -> Value {
    json!({"id": id, "summary": "decided", "supersedes": closes})
}

/// Two clones on one record, which the first of them holds.
fn two_clones() -> [tempfile::TempDir; 2] {
    let clones = [temp_rigger_project(), temp_rigger_project()];
    let [first, second] = [0, 1].map(|n| clones[n].path());
    init_event_log(first);
    let record = rigger_file(first, "events.db");
    write_store_conn(second, &format!("sqlite:{}", record.display()));
    for clone in [first, second] {
        pin_identity(clone, "one-project");
    }
    clones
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
    let [one, two] = two_clones();
    let (first, second) = (one.path(), two.path());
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

/// The specs met on in [`said_by_each`].
const NINE: &str = "specs/9-a.md";
const TEN: &str = "specs/10-b.md";

/// Put on `root`'s record, with meetings on [`NINE`] and [`TEN`] under way, what each who can send a message
/// says, of both, of one and of none, and one sent before either meeting and one once the first has ended: the
/// id of the answer to the one ask among them.
fn said_by_each(root: &Path) -> String {
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let whose = ["r-1", &*clone, &*host, "docs"];
    seed_on_the_run(root, started(whose));
    let say = |flags: &[&str], labels: &[&str], text: &str| {
        say_with(root, &[(ORCHESTRATOR, "docs")], flags, labels, text)
    };
    say(&[], &["spec:9"], "before");
    seed_turn(root, critics(NINE, "00000000000000aa", 0), REMARK);
    seed_turn(root, critics(TEN, "00000000000000bb", 0), REMARK);
    let ask = say(&["--ask"], &["spec:9", "spec:10"], "on both?");
    let answer = say(&["--answers", &ask], &["spec:9"], "no");
    say(&[], &["file:specs/10-b.md"], "on ten");
    say(&[], &[], "on none");
    let agent = handed(whose, "u1/implementer#0");
    say_with(root, &agent, &[], &["spec:9"], "an agent's");
    let passed = Passed {
        line: "row-1".to_string(),
        at: UNIX_EPOCH + Duration::from_secs(60),
        answers: None,
    };
    seed_on_the_run(root, riggers_own(root, &["spec:9"], "rigger's own"));
    let passes = Act::Passes(passed);
    seed_on_the_run(root, sent(root, passes, None, &["spec:9"], "the owner's"));
    seed_turn(root, critics(NINE, "00000000000000aa", 1), NOTHING);
    say(&[], &["spec:9", "spec:10"], "after nine");
    answer
}

/// WHO EACH IS FROM AND WHICH MEETINGS IT STANDS IN: with meetings on two specs under way, a message about
/// both names both, one about one names it, and its answer too; an agent's by the built `rigger say`,
/// rigger's own and the owner's word say whose they are and stand in none, the owner's with who passed it on
/// and when he typed it, as does one sent once its meeting has ended.
#[test]
fn a_message_says_whose_it_is_and_each_meeting_it_stands_in() {
    let dir = temp_rigger_project();
    let root = dir.path();
    let answer = said_by_each(root);
    let (nine, ten) = (NINE, TEN);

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
    let ids = said_in_turn(root, 450);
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

/// What the dash at `served` answers each of `queries` with, under the address the page asks it at.
fn answers_at(served: &str, queries: &[&str]) -> Value {
    let asked = queries.iter().map(|query| format!("{MESSAGES}{query}"));
    let answered = asked.map(|url| (url.clone(), json_at(served, &url)));
    Value::Object(answered.collect())
}

/// `drive` over the Messages view, which the dash's `answers` ([`answers_at`]) are for: `answered`, which
/// answers each request that waits with the dash's own and gives back their addresses, `rows`, each message
/// drawn, those folded among them, `items`, what stands in the list, a fold as one, `folded`, the fold an item
/// is, `idOf` and `rowOf`, between a row and its message's id, `own`, the link to a row's own address, `leads`,
/// where its other links go, `marked`, the ids of the rows the address names, `reached`, which fails unless the
/// reader was just led to a message and that alone is marked, `numbers`, those an element says, `counted`,
/// those said of how many are shown, or null while that is not said, `when`, a record's time as the page
/// tells it, `words`, those of each message drawn, `again`, which lets the pause after an answer pass and
/// answers what is then asked as the dash does since, `further`, which stands for a reader who has scrolled up
/// from the last, `told`, whether the reader is told of more below, and `live`, which makes the last moment one
/// past every message's place, so a move to any of these is one back.
fn over_the_messages(answers: &Value, drive: &str) -> String {
    format!(
        r##"
        const ANSWERS = {answers}, URL = "{MESSAGES}";
        const by = function(id){{ return document.getElementById(id); }};
        const items = function(){{ return by("messagesList").kids; }};
        const folded = function(li){{ return li.kids[0].tagName === "DETAILS" ? li.kids[0] : null; }};
        const rows = function(){{ return items().flatMap(function(li){{ return folded(li) ? folded(li).kids[1].kids : [li]; }}); }};
        const links = function(e){{ return e.tagName === "A" ? [e] : e.kids.flatMap(links); }};
        const own = function(li){{ return links(li)[0]; }};
        const idOf = function(li){{ return own(li).getAttribute("href").slice("#/messages/".length).split("?")[0]; }};
        const rowOf = function(id){{ return rows().find(function(li){{ return idOf(li) === id; }}); }};
        const leads = function(li){{ return links(li).slice(1).map(function(a){{ return a.getAttribute("href"); }}); }};
        const marked = function(){{ return rows().filter(function(li){{ return li.getAttribute("aria-current") === "true"; }}).map(idOf); }};
        const reached = function(id, what){{ same([marked(), broughtIntoView === rowOf(id)], [[id], true], what); broughtIntoView = null; }};
        const numbers = function(id){{ return (by(id).textContent.match(/\d+/g) || []).map(Number); }};
        const counted = function(){{ return by("messagesCount").hidden ? null : numbers("messagesCount"); }};
        const when = function(at){{ return new Date(at).toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }}); }};
        const answered = async function(){{ await settle(); const asks = askedMessages.splice(0);
          asks.forEach(function(ask){{ if (!(ask.url in ANSWERS)) throw new Error("no such answer: " + ask.url); ask(true, ANSWERS[ask.url]); }});
          await settle(); return asks.map(function(ask){{ return ask.url; }}); }};
        const words = function(){{ return rows().map(function(li){{ return li.kids[1].textContent; }}); }};
        const again = function(since){{ Object.assign(ANSWERS, since); same(elapse(), [3000], "the pause after an answer"); return answered(); }};
        const further = function(){{ by("messages").bottom = 500; items()[items().length - 1].bottom = 900; broughtIntoView = null; }};
        const told = function(){{ return !by("messagesMore").hidden; }};
        const live = async function(){{ await settle(); source.on.event({{ data: JSON.stringify({{ type: "DecisionMade", position: 100000 }}) }}); }};
        {drive}"##
    )
}

/// ONE ROW A MESSAGE, in the record's order: who sent it, its labels and when, over its words whole and as
/// text. An agent's says its role, its run and its piece, or that it works on none, the owner's who passed it
/// on and when he typed it, and each kind of sender reads as no other does, also where an orchestrator goes by
/// the name rigger's own are under. Each that stands in a meeting leads to its place there, one that stands in
/// two to each, and no other leads to any.
#[test]
fn each_message_is_one_row_that_says_whose_it_is_and_leads_to_its_meetings() {
    let dir = temp_rigger_project();
    let root = dir.path();
    said_by_each(root);
    let on_a_piece = Agent {
        run: "r-1".to_string(),
        spawn: "u1/implementer#0".to_string(),
        piece: Some("u1".to_string()),
    };
    let words = "Is <b>this</b> drawn?\n\nWhole & as text.";
    let about = ["tag:x", "topic:console/messages"];
    seed_on_the_run(
        root,
        sent(root, Act::Tells, Some(&on_a_piece), &about, words),
    );
    let named = [(ORCHESTRATOR, "rigger itself")];
    say_with(root, &named, &[], &[], "a peer's");

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let drive = over_the_messages(
        &answers_at(&served, &[""]),
        r##"
        same(await answered(), [URL], "it is asked for once");
        const TOLD = ANSWERS[URL].messages;
        same([items().length, rows().map(idOf)], [TOLD.length, TOLD.map(function(told){ return told.id; })], "a row each, in the record's order");
        const heads = rows().map(function(li){ return li.kids[0].kids.map(function(k){ return k.textContent; }); });
        rows().forEach(function(li, n){
          const told = TOLD[n], head = heads[n];
          same([head.slice(2), li.kids[1].textContent], [told.about.concat(when(told.at)), told.text], "its labels, its time and its words");
          const whose = { orchestrator: [told.orchestrator], rigger: [told.orchestrator], owner: [told.orchestrator, when(told.typed)],
            agent: told.agent && [told.agent.role, told.agent.run].concat(told.agent.piece || []) }[told.from];
          same(whose.filter(function(says){ return !head.slice(0, 2).join(" ").includes(says); }), [], "what is not said of who sent " + told.text);
        });
        const kinds = TOLD.map(function(told){ return told.from + (told.agent ? told.agent.piece : ""); });
        const read = heads.map(function(head){ return head[1]; });
        same([new Set(kinds).size, new Set(read).size], [5, 5], "each kind of sender reads as itself alone");
        same(rows().map(function(li){ return li.className; }), TOLD.map(function(told){ return told.from; }), "and is drawn so");

        const inMeetings = function(hrefs){ return hrefs.filter(function(href){ return href.startsWith("#/room/"); }); };
        same(rows().map(function(li){ return inMeetings(leads(li)); }), TOLD.map(function(told){
          return told.meetings.map(function(spec){ return "#/room/message/" + told.place + "/" + spec; }); }), "its places in the meetings");
        same(TOLD.map(function(told){ return told.meetings.length; }).sort().slice(-3), [1, 2, 2], "premise: one and two");
        const two = rows()[1], second = inMeetings(leads(two))[1];
        links(two).find(function(a){ return a.getAttribute("href") === second; }).click(); await settle();
        same([shownViews(), location.hash], [["room"], second], "where a click leads");
        "##,
    );
    let claim = "each message is one row";
    drive_page("#/messages", "Asia/Tokyo", true, &drive, claim);
}

/// AN ASK AND WHAT CLOSED IT LEAD TO EACH OTHER: of four asks, one answered by the other clone, one withdrawn
/// by its asker, one closed by a decision and one open, each reads as no other does; the first two lead to the
/// message that closed them and that back, the third names the decision, and the open one leads nowhere. A
/// click goes to the row it leads to, as does a second once the reader has scrolled away, though the address
/// stands as it was, and nothing is asked for that is drawn.
#[test]
fn an_ask_leads_to_what_closed_it_and_an_open_one_says_it_has_no_answer() {
    let [one, two] = two_clones();
    let docs = |flags: &[&str], text: &str| {
        say_with(one.path(), &[(ORCHESTRATOR, "docs")], flags, &[], text)
    };
    let [answered, withdrawn, decided, open] =
        ["answered?", "withdrawn?", "decided?", "open?"].map(|text| docs(&["--ask"], text));
    let engine = [(ORCHESTRATOR, "engine")];
    let answer = say_with(two.path(), &engine, &["--answers", &answered], &[], "yes");
    let withdrawal = docs(&["--answers", &withdrawn], "never mind");
    emit_decision(two.path(), &closing("d-1", &decided));

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(one.path(), state.path());
    let ids = json!([answered, withdrawn, decided, open, answer, withdrawal]);
    let drive = format!(
        r##"
        await answered();
        const [ANSWERED, WITHDRAWN, DECIDED, OPEN, ANSWER, WITHDRAWAL] = {ids};
        for (const [ask, closer] of [[ANSWERED, ANSWER], [WITHDRAWN, WITHDRAWAL]]) {{
          same([leads(rowOf(ask)), leads(rowOf(closer))], [["#/messages/" + closer], ["#/messages/" + ask]], "each leads to the other");
          for (const [from, to] of [[ask, closer], [closer, ask]]) {{
            links(rowOf(from))[1].click(); await settle(); reached(to, "a click");
            links(rowOf(from))[1].click(); await settle(); reached(to, "and a second");
          }}
        }}
        same([leads(rowOf(DECIDED)), leads(rowOf(OPEN))], [[], []], "a decision is no message, and an open ask has no answer");
        const states = [ANSWERED, WITHDRAWN, DECIDED, OPEN].map(function(id){{ return rowOf(id).kids[2].textContent
          .replace(ANSWER, "").replace(WITHDRAWAL, ""); }});
        same([states.every(Boolean), new Set(states).size], [true, 4], "each state reads as no other");
        same(rowOf(DECIDED).kids[2].textContent.includes("d-1"), true, "the decision is named");
        same(askedMessages.length, 0, "nothing more is asked");
        "##
    );
    let drive = over_the_messages(&answers_at(&served, &[""]), &drive);
    let claim = "an ask and its answer lead to each other";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// A MEETING'S LINK ENDS AT THE MESSAGE: given one that stands in the meetings on two specs, when the reader
/// follows each of its links, then the Conference room asks for that spec's meeting, and in what the dash
/// answers of it that message alone is marked and brought into view.
#[test]
fn each_meeting_a_message_leads_to_opens_in_the_room_with_the_reader_on_it() {
    let dir = temp_rigger_project();
    let root = dir.path();
    said_by_each(root);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let rooms = [TEN, NINE].map(|spec| {
        let url = format!("{ROOM}?spec={}", spec.replace('/', "%2F"));
        let room = json_at(&served, &url);
        json!([url, room])
    });
    let drive = format!(
        r##"
        const ROOMS = {rooms};
        for (let n = 0; n < 2; n++) {{
          await answered();
          const both = rows().find(function(li){{ return li.kids[1].textContent === "on both?"; }});
          const toRooms = links(both).filter(function(a){{ return a.getAttribute("href").startsWith("#/room/"); }});
          same(toRooms.length, 2, "it leads to two");
          broughtIntoView = null; toRooms[n].click(); await settle();
          const ask = askedRoom[askedRoom.length - 1];
          same(ask.url, ROOMS[n][0], "the meeting asked for");
          ask(true, ROOMS[n][1]); await settle();
          const marked = by("roomTranscript").kids.filter(function(li){{ return li.getAttribute("aria-current") === "true"; }});
          same(marked.map(function(li){{ return li.kids[li.kids.length - 1].textContent; }}), ["on both?"], "it alone is marked");
          same([broughtIntoView === marked[0], by("roomSaid").hidden], [true, true], "and the reader is on it");
          tab("messages");
        }}
        "##,
        rooms = json!(rooms),
    );
    let drive = over_the_messages(&answers_at(&served, &[""]), &drive);
    let claim = "a meeting's link ends at the message";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// RIGGER'S OWN, ONE AFTER ANOTHER, ARE ONE ROW: of one alone and then three in a row, the first is a row as
/// any is, and the three are one that says three, closed, and opens to each in order with its words. The
/// address of one of them opens it with the reader there; and once the newer ones after it are drawn too, they
/// stand in that one row, still open.
#[test]
fn consecutive_messages_of_riggers_own_are_one_row_that_opens_to_each() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let mut ids = Vec::new();
    for (text, is_riggers) in [
        ("alone", true),
        ("between", false),
        ("first", true),
        ("second", true),
        ("third", true),
        ("after", false),
    ] {
        let event = match is_riggers {
            true => riggers_own(root, &[], text),
            false => sent(root, Act::Tells, None, &[], text),
        };
        ids.push(event.decode::<Value>().unwrap()["id"].clone());
        seed_on_the_run(root, event);
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let second = ids[3].as_str().unwrap();
    let at_second = format!("?id={second}");
    let after_second = format!("?after={}", place_of(root, "second"));
    let answers = answers_at(&served, &["", &at_second, &after_second]);
    let whole = r##"
        await answered();
        const folds = items().map(folded);
        same(folds.map(Boolean), [false, false, true, false], "one alone, one between, the three, one after");
        same([folds[2].open, folds[2].kids[0].tagName, folds[2].kids[0].textContent.match(/\d+/g)], [false, "SUMMARY", ["3"]], "it says how many");
        same(rows().map(idOf), IDS, "each is there, in order");
        same(folds[2].kids[1].kids.map(function(li){ return li.kids[1].textContent; }), ["first", "second", "third"], "with its words");
        const kept = []; document.activeElement = folds[2].kids[0];
        key(" ", { preventDefault: function(){ kept.push("Space"); } });
        same([__tick, kept], [null, []], "Space is left to open the one it is pressed on");
        "##;
    let at_one = r##"
        same(await answered(), [URL + "?id=" + IDS[3]], "its page is asked for");
        reached(IDS[3], "the reader is on it");
        const fold = function(){ return folded(items()[2]); };
        same([fold().open, fold().kids[1].kids.map(idOf)], [true, IDS.slice(2, 4)], "where it stands is open");
        by("messagesNewer").click(); await answered();
        same([fold().open, fold().kids[1].kids.map(idOf), rows().length], [true, IDS.slice(2, 5), 6], "those after it join it");
        same(marked(), [IDS[3]], "which the address still names");
        "##;
    for (address, drive) in [
        ("#/messages".to_string(), whole),
        (format!("#/messages/{second}"), at_one),
    ] {
        let drive = format!("const IDS = {}; {drive}", json!(ids));
        let drive = over_the_messages(&answers, &drive);
        let claim = format!("rigger's own are one row at {address}");
        drive_page(&address, "UTC", true, &drive, &claim);
    }
}

/// A PAGE AT A TIME, of 450 messages. The view opens with the reader at the newest of 200 and says how many of
/// how many it shows, how many are older and how many newer; the older are reached from there, each page above
/// the last with the reader where they were, until all are shown and nothing is said of more. At an address the
/// reader is on its message, with both sides to reach. A link to a message that is not drawn draws the page
/// that ends with it; and the tab goes back to the newest.
#[test]
fn the_rest_of_the_messages_are_reached_a_page_at_a_time_from_either_side() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let id_in = |event: &Event| event.decode::<Value>().unwrap()["id"].clone();
    let mut many = vec![sent(root, Act::Asks, None, &[], "message 1")];
    let ask = id_in(&many[0]).as_str().unwrap().to_string();
    many.extend((2..450).map(|n| sent(root, Act::Tells, None, &[], &format!("message {n}"))));
    many.push(sent(root, Act::Answers(ask), None, &[], "message 450"));
    let ids: Vec<Value> = many.iter().map(id_in).collect();
    with_run_store(root, |store| {
        store.append(STREAM, ExpectedRevision::Any, &many).unwrap();
    });
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let place = |n: usize| place_of(root, &format!("message {n}"));
    let id = |n: usize| ids[n - 1].as_str().unwrap();
    let before = |n: usize| format!("?before={}", place(n));
    let after = |n: usize| format!("?after={}", place(n));
    let ending = |n: usize| format!("?id={}", id(n));

    // (the address, what is asked there, what the driver does)
    let cases = [
        (
            "#/messages".to_string(),
            vec![String::new(), before(251), before(51)],
            r##"
            await answered();
            same([from(), counted()], [[251, 450], [200, 450, 250, 0]], "the newest page");
            same([broughtIntoView === rowOf(IDS[449]), sides()], [true, [[250], null]], "the reader is at the newest");
            by("messagesOlder").click(); by("messagesOlder").click();
            same(await answered(), [ASKS[1]], "the page before it, asked for once");
            same([from(), counted(), sides()], [[51, 450], [400, 450, 50, 0], [[50], null]], "stands above it");
            same(broughtIntoView === rowOf(IDS[250]), true, "and the reader is where they were");
            by("messagesOlder").click(); await answered();
            same([from(), counted(), sides()], [[1, 450], null, [null, null]], "all of them");
            "##,
        ),
        (
            format!("#/messages/{}", id(300)),
            vec![ending(300), after(300), before(101)],
            r##"
            await answered(); reached(IDS[299], "the reader is on the one the address names");
            same([from(), counted(), sides()], [[101, 300], [200, 450, 100, 150], [[100], [150]]], "with both sides to reach");
            by("messagesNewer").click(); await answered();
            same([from(), counted(), sides()], [[101, 450], [350, 450, 100, 0], [[100], null]], "the newer stand below");
            same([broughtIntoView, marked()], [null, [IDS[299]]], "and the reader is not moved");
            by("messagesOlder").click(); await answered();
            same([from(), counted(), marked()], [[1, 450], null, [IDS[299]]], "all of them");
            "##,
        ),
        (
            "#/messages".to_string(),
            vec![String::new(), ending(1), after(1), ending(450)],
            r##"
            await answered();
            links(rowOf(IDS[449]))[1].click(); same(await answered(), [ASKS[1]], "an ask that is not drawn is asked for");
            reached(IDS[0], "and reached");
            same([from(), counted(), sides()], [[1, 1], [1, 450, 0, 449], [null, [449]]], "with all the others newer");
            by("messagesNewer").click(); await answered();
            same([from(), counted()], [[1, 201], [201, 450, 0, 249]], "a page of them at a time");
            links(rowOf(IDS[0]))[1].click(); same(await answered(), [ASKS[3]], "what closed it is asked for too");
            reached(IDS[449], "and reached"); same(from(), [251, 450], "in its own page");
            tab("messages"); const asked = await answered();
            same([asked[asked.length - 1], location.hash, marked(), broughtIntoView === rowOf(IDS[449])],
              [URL, "#/messages", [], true], "the tab goes to the newest");
            "##,
        ),
    ];
    for (address, queries, drive) in cases {
        let queries: Vec<&str> = queries.iter().map(String::as_str).collect();
        let asks: Vec<String> = queries.iter().map(|q| format!("{MESSAGES}{q}")).collect();
        let drive = format!(
            r##"
            const IDS = {ids}, ASKS = {asks};
            // The first and the last drawn of the 450, which fails unless all between them are.
            const from = function(){{ const drawn = rows().map(idOf), first = IDS.indexOf(drawn[0]);
              same(drawn, IDS.slice(first, first + drawn.length), "no message is missing"); return [first + 1, first + drawn.length]; }};
            const sides = function(){{ return ["messagesOlder", "messagesNewer"].map(function(id){{ return by(id).hidden ? null : numbers(id); }}); }};
            {drive}"##,
            ids = json!(ids),
            asks = json!(asks),
        );
        let drive = over_the_messages(&answers_at(&served, &queries), &drive);
        let claim = format!("the messages at {address} are reached a page at a time");
        drive_page(&address, "UTC", true, &drive, &claim);
    }
}

/// WHAT IS DRAWN AGREES WITH WHAT IS DRAWN AFTER IT: given the page of an ask nobody has answered, when it is
/// closed and the reader goes on to the newer messages, the one that closed it among them, then the ask leads
/// to that.
#[test]
fn an_ask_closed_since_it_was_drawn_leads_to_what_closed_it_once_that_is_drawn() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let docs = [(ORCHESTRATOR, "docs")];
    let ask = say_with(root, &docs, &["--ask"], &[], "may I?");
    say_with(root, &docs, &[], &[], "between");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let ending = format!("?id={ask}");
    let after = format!("?after={}", place_of(root, "may I?"));
    let mut answers = answers_at(&served, &[&ending]);
    let withdrawal = say_with(root, &docs, &["--answers", &ask], &[], "never mind");
    answers[format!("{MESSAGES}{after}")] = json_at(&served, &format!("{MESSAGES}{after}"));
    let drive = format!(
        r##"
        await answered();
        same([leads(rowOf("{ask}")), counted()], [[], [1, 2, 0, 1]], "it has no answer");
        by("messagesNewer").click(); await answered();
        same([rows().length, leads(rowOf("{ask}")), counted()], [3, ["#/messages/{withdrawal}"], null], "it has one");
        "##
    );
    let address = format!("#/messages/{ask}");
    let claim = "an ask agrees with what closed it";
    let drive = over_the_messages(&answers, &drive);
    drive_page(&address, "UTC", true, &drive, claim);
}

/// A PAGE ASKED FOR THAT DOES NOT COME leaves what is drawn, and the address decides over it. Given the newest
/// of 250 messages, when the read of the older ones fails, then the rows and their counts stand as they were
/// beside why it failed, and the older are still a click away; and when the reader follows the address of a
/// message before those come, then they are at that message in its own page, whatever comes of the older late.
#[test]
fn an_address_followed_while_a_page_is_awaited_is_where_the_reader_ends() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let ids = said_in_turn(root, 250);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let older = format!("?before={}", place_of(root, "message 51"));
    let tenth = format!("?id={}", ids[9].as_str().unwrap());
    let drive = format!(
        r##"
        const IDS = {ids}, OLDER = URL + "{older}", TENTH = URL + "{tenth}";
        const drawnIds = function(){{ return rows().map(idOf); }};
        await answered(); same(drawnIds(), IDS.slice(50), "the newest page");
        by("messagesOlder").click(); await settle();
        askedMessages.splice(0)[0](false, "no such store"); await settle();
        same([drawnIds(), counted()], [IDS.slice(50), [200, 250, 50, 0]], "what was drawn stands");
        same(by("messagesFailed").textContent.includes("no such store"), true, "and it says why");

        by("messagesOlder").click(); await settle();
        const late = askedMessages.splice(0);
        same(late.map(function(ask){{ return ask.url; }}), [OLDER], "they are asked for again");
        location.hash = "#/messages/" + IDS[9];
        same(await answered(), [TENTH], "the message of the address is asked for");
        const isThere = function(what){{ same([drawnIds(), counted(), marked()], [IDS.slice(0, 10), [10, 250, 0, 240], [IDS[9]]], what); }};
        reached(IDS[9], "the reader is on it"); isThere("in its own page");
        same(by("messagesFailed").hidden, true, "and no failure is said");
        late[0](true, ANSWERS[OLDER]); await settle();
        isThere("the older that come late join nothing");
        same(broughtIntoView, null, "and move nobody");
        "##,
        ids = json!(ids),
    );
    let drive = over_the_messages(&answers_at(&served, &["", &older, &tenth]), &drive);
    let claim = "an address followed decides over a page awaited";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// AN ID IS NAMED AS IT WAS WRITTEN, whatever it holds: at an address whose id holds a slash, a space, a mark
/// of a query and markup, the page asks the dash for just that id, which the dash says is missing, and the
/// view names it as text.
#[test]
fn an_address_of_any_id_is_asked_for_and_named_as_that_id() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    say_with(root, &[(ORCHESTRATOR, "docs")], &[], &[], "one");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let id = "a/b c&at=1 <b>100%</b>";
    let query = "?id=a%2Fb%20c%26at%3D1%20%3Cb%3E100%25%3C%2Fb%3E";
    let answers = answers_at(&served, &[query]);
    assert_eq!(answers[format!("{MESSAGES}{query}")]["missing"], id);
    let drive = format!(
        r##"
        same(await answered(), [URL + "{query}"], "that id is asked for");
        same([by("messagesMissing").hidden, by("messagesMissing").textContent.includes({id})], [false, true], "and named");
        "##,
        id = json!(id),
    );
    let drive = over_the_messages(&answers, &drive);
    let address = "#/messages/a/b%20c%26at%3D1%20%3Cb%3E100%25%3C%2Fb%3E";
    let claim = "an id is named as it was written";
    drive_page(address, "UTC", true, &drive, claim);
}

/// WHAT STANDS WHERE NO MESSAGE DOES: with no log and with no message on it the view says so; at an address
/// whose message is not on record it names the id, and from there leads to the newest where there is any; and
/// where the record could not be read it says why, until an answer comes. Each says what no other does.
#[test]
fn with_no_message_to_show_the_view_says_why() {
    let dir = temp_rigger_project();
    let root = dir.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asked = ["", "?id=message-none"];
    let no_log = answers_at(&served, &asked);
    init_event_log(root);
    let no_message = answers_at(&served, &asked);
    say_with(root, &[(ORCHESTRATOR, "docs")], &[], &[], "one");
    let one = answers_at(&served, &asked);

    let empty = r##"
        same(says().map(Boolean), [true, false, false], "it says that it is reading");
        const reading = says()[0];
        await answered();
        same(says().map(Boolean), [true, false, false], "it says so");
        same([items().length, counted(), says()[0] === reading], [0, null, false], "and shows none");
        location.hash = "#/messages/message-none"; await answered();
        same([says()[1].includes("message-none"), links(by("messagesMissing")).length], [true, 0], "one it does not hold, with none to lead to");
        "##;
    let absent = r##"
        same(await answered(), [URL + "?id=message-none"], "it is asked for");
        same([says().map(Boolean), says()[1].includes("message-none")], [[false, true, false], true], "its id is named");
        same([items().length, counted()], [0, null], "and nothing is drawn in its place");
        links(by("messagesMissing"))[0].click(); same(await answered(), [URL], "the newest are a click away");
        same([says(), items().length, location.hash], [[null, null, null], 1, "#/messages"], "and are drawn");
        "##;
    let unread = r##"
        await settle(); askedMessages.splice(0)[0](false, "no such store"); await settle();
        same([says().map(Boolean), says()[2].includes("no such store")], [[false, false, true], true], "why it was not read");
        tab("messages"); await answered();
        same([says(), items().length], [[null, null, null], 1], "and then it was");
        "##;
    for (what, answers, address, drive) in [
        ("no log", &no_log, "#/messages", empty),
        ("no message", &no_message, "#/messages", empty),
        ("an id of none", &one, "#/messages/message-none", absent),
        ("a failed read", &one, "#/messages", unread),
    ] {
        let drive = format!(
            r##"
            // Whether it has nothing to show, lacks the one named, or failed to read.
            const says = function(){{ return saidBy(["messagesNone", "messagesMissing", "messagesFailed"]); }};
            {drive}"##
        );
        let drive = over_the_messages(answers, &drive);
        let claim = format!("with {what} the view says why it shows nothing");
        drive_page(address, "UTC", true, &drive, &claim);
    }
}

/// The query by which the page asks for what came after the message `text` of `root`'s record.
fn after(root: &Path, text: &str) -> String {
    format!("?after={}", place_of(root, text))
}

/// WHAT ANOTHER PROCESS SAYS APPEARS WITH NO RELOAD while the view shows the newest message, opened with none
/// named or at that message's own address. Nothing is drawn anew where nothing was said. A reader at the last
/// message is kept at the last; one further up is not moved and is told that there is more, until they have
/// reached it or a click takes them there; and what stood keeps its element.
#[test]
fn what_others_say_joins_the_newest_and_moves_no_reader_further_up() {
    let [one, two] = two_clones();
    let (first, second) = (one.path(), two.path());
    let id = say_with(first, &[(ORCHESTRATOR, "docs")], &[], &[], "one");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(first, state.path());
    let at_it = format!("?id={id}");
    let opens = answers_at(&served, &["", &at_it]);
    let mut since = vec![answers_at(&served, &[&after(first, "one")])];
    for [last, next] in [["one", "two"], ["two", "three"], ["three", "four"]] {
        say_with(second, &[(ORCHESTRATOR, "engine")], &[], &[], next);
        since.push(answers_at(&served, &[&after(first, last)]));
    }
    for address in ["#/messages".to_string(), format!("#/messages/{id}")] {
        let drive = format!(
            r##"
            const [NONE, TWO, THREE, FOUR] = {since};
            await answered(); const opening = rows()[0]; broughtIntoView = null;
            same(await again(NONE), Object.keys(NONE), "what came after the last is asked for");
            same([words(), broughtIntoView, told()], [["one"], null, false], "nothing was said");

            await again(TWO);
            same([words(), told()], [["one", "two"], false], "it appears");
            same(broughtIntoView === rows()[1], true, "a reader at the last is kept at the last");

            further(); rows()[1].bottom = 501.5;
            await again(THREE);
            same([words(), broughtIntoView, told()], [["one", "two", "three"], null, true], "a reader further up is told and not moved");
            rows()[2].bottom = 501; by("messages").fire("scroll");
            same(told(), false, "until they have reached it");

            further(); await again(FOUR);
            same([words().length, broughtIntoView, told()], [4, null, true], "told of the next");
            same([rows()[0] === opening, counted()], [true, null], "what stood keeps its element, and all are shown");
            by("messagesMore").click();
            same(broughtIntoView === rows()[3], true, "a click goes to the last");
            "##,
            since = json!(since),
        );
        let claim = format!("what others say appears at {address}");
        let drive = over_the_messages(&opens, &drive);
        drive_page(&address, "UTC", true, &drive, &claim);
    }
}

/// A READER AT THE LAST STAYS THERE WHEN THE PAGE ITSELF MOVES IT, as its fonts come, which change the height of
/// what is drawn, and as the view is made smaller: given the newest of two messages gone to, when it is then out
/// of sight, it is brought back. A reader who has scrolled up from it, by however little, is not moved, nor one
/// who has left the view since.
#[test]
fn what_moves_the_last_message_with_nobody_scrolling_takes_no_reader_from_it() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    said_in_turn(root, 2);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let answers = answers_at(&served, &[""]);
    for moves in [r#"document.fonts.fire("loadingdone")"#, "view.resized()"] {
        let drive = format!(
            r##"
            const view = by("messages"), moved = function(){{ {moves}; }};
            await answered(); view.scrollTop = 100; by("messagesMore").click();
            further(); view.fire("scroll"); moved();
            same(broughtIntoView === rows()[1], true, "a reader at the last is brought back to it");
            further(); view.scrollTop = 99; view.fire("scroll"); moved();
            same(broughtIntoView, null, "one who scrolled up is not moved");
            rows()[1].bottom = 500; view.scrollTop = 100; view.fire("scroll"); further(); moved();
            same(broughtIntoView === rows()[1], true, "and is at the last once they have gone there again");
            tab("plan"); moved(); tab("messages"); broughtIntoView = null; moved();
            same(broughtIntoView, null, "one who left the view is taken nowhere");
            "##
        );
        let drive = over_the_messages(&answers, &drive);
        let claim = format!("{moves} takes no reader from the last");
        drive_page("#/messages", "UTC", true, &drive, &claim);
    }
}

/// ROWS THAT JOIN BELOW A READER LEAVE THEM NO LONGER AT THE LAST: given a reader at the last message shown at an
/// older one's address, when the newer are asked for and join, as rows of their own or in the row of rigger's own
/// that is the last already, and the view is then made smaller or the page's fonts come, then nobody is moved:
/// not where nothing else was done, not where they read on short of the last, and not where they followed a link
/// to a message further up. Once they have reached the last they are brought back to it, as is one whose last
/// message itself grew, when the ask it holds was closed.
#[test]
fn newer_messages_that_join_below_a_reader_leave_them_where_they_are_when_the_page_moves_the_last()
{
    for is_riggers in [false, true] {
        let dir = temp_rigger_project();
        let root = dir.path();
        init_event_log(root);
        let ids = ["one", "two", "three", "four"].map(|text| {
            let event = match (is_riggers, text) {
                (true, _) => riggers_own(root, &[], text),
                (false, "four") => sent(root, Act::Asks, None, &[], text),
                (false, _) => sent(root, Act::Tells, None, &[], text),
            };
            let id = event.decode::<Value>().unwrap()["id"].clone();
            seed_on_the_run(root, event);
            id
        });
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        let second = ids[1].as_str().unwrap();
        let opens = answers_at(&served, &[&format!("?id={second}"), &after(root, "two")]);
        emit_decision(root, &closing("d-1", ids[3].as_str().unwrap()));
        let closed = answers_at(&served, &[&after(root, "four")]);
        for moves in [r#"document.fonts.fire("loadingdone")"#, "view.resized()"] {
            for reads_on in [
                "",
                r#"view.scrollTop = 140; view.fire("scroll");"#,
                r##"location.hash = "#/messages/" + IDS[0]; await settle(); reached(IDS[0], "the link is followed"); view.scrollTop = 101; view.fire("scroll");"##,
            ] {
                let drive = format!(
                    r##"
                    const IDS = {ids}, view = by("messages"), moved = function(){{ {moves}; }};
                    await answered(); view.scrollTop = 100; view.fire("scroll"); moved();
                    same(broughtIntoView === items()[items().length - 1], true, "premise: the reader is at the last");
                    // From here on what has no edge of its own ends below what is in sight.
                    El.prototype.bottom = 900; view.bottom = 500; broughtIntoView = null;
                    by("messagesNewer").click(); await answered();
                    same([words(), broughtIntoView], [["one", "two", "three", "four"], null], "the newer join");
                    {reads_on}
                    broughtIntoView = null; moved();
                    same(broughtIntoView === null, true, "nobody is moved");

                    const last = items()[items().length - 1];
                    last.bottom = 500; view.scrollTop = 300; view.fire("scroll");
                    last.bottom = 900; moved();
                    same(broughtIntoView === last, true, "a reader really at the last is brought back");
                    last.bottom = 500; broughtIntoView = null; await again({closed});
                    same(broughtIntoView === ({is_riggers} ? null : items()[3]), true, "and kept there as the last is closed");

                    items().forEach(function(li){{ li.bottom = 900; }});
                    location.hash = "#/messages/" + IDS[2]; await settle(); reached(IDS[2], "a link is followed from there");
                    moved(); same(broughtIntoView === null, true, "and the reader stays where it leads");
                    "##,
                    ids = json!(ids),
                );
                let drive = over_the_messages(&opens, &drive);
                let claim =
                    format!("nobody is moved, rigger's own {is_riggers}: {moves} {reads_on}");
                let address = format!("#/messages/{second}");
                drive_page(&address, "UTC", true, &drive, &claim);
            }
        }
    }
}

/// THE LAST MESSAGE SHOWN BECOMES ANOTHER, OR READS OTHERWISE: as the ask it holds is closed by a decision, as the
/// slider goes back to before it was said, and as that goes live again, a reader at the last is taken to what is
/// the last then, and one further up is not moved, and is told of more only as it goes live, where there is more.
/// So it is too when the view is made smaller after each.
#[test]
fn a_reader_is_kept_at_the_last_or_left_further_up_as_the_last_message_changes() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    said_in_turn(root, 2);
    let docs = [(ORCHESTRATOR, "docs")];
    let ask = say_with(root, &docs, &["--ask"], &[], "may I?");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let opens = answers_at(&served, &[""]);
    emit_decision(root, &closing("d-1", &ask));
    let at = place_of(root, "message 2");
    let then = format!("?at={at}");
    let since = answers_at(&served, &["", &after(root, "may I?"), &then]);
    for is_at_the_last in [true, false] {
        let drive = format!(
            r##"
            const view = by("messages"), last = function(){{ return items()[items().length - 1]; }};
            // The reader's place: the end of the last is in sight, or they scroll up from it.
            const stand = function(){{ El.prototype.bottom = 900; view.bottom = 500; items().forEach(function(li){{ li.bottom = 900; }});
              if ({is_at_the_last}) last().bottom = 500; else view.scrollTop -= 1;
              view.fire("scroll"); last().bottom = {is_at_the_last} ? 500 : 900; broughtIntoView = null; }};
            const stays = function(shown, tells, what){{
              const isRight = function(){{ return broughtIntoView === ({is_at_the_last} ? last() : null); }};
              same([words(), isRight(), told()], [shown, true, tells], what);
              last().bottom = 900; broughtIntoView = null; view.resized(); same(isRight(), true, what + ", and the view is made smaller"); }};
            const ALL = ["message 1", "message 2", "may I?"];
            view.scrollTop = 100; await live(); await answered();
            stand(); await again({since}); same(rows()[2].kids[2].textContent.includes("d-1"), true, "premise: it is closed");
            stays(ALL, false, "the last is closed");
            stand(); slide({at}); await answered(); stays(ALL.slice(0, 2), false, "back to before it");
            stand(); key("End"); await answered(); stays(ALL, {tells}, "live again");
            "##,
            tells = !is_at_the_last,
        );
        let drive = over_the_messages(&opens, &drive);
        let claim = format!("the last changes under a reader at it: {is_at_the_last}");
        drive_page("#/messages", "UTC", true, &drive, &claim);
    }
}

/// A ROW OPENED BY ITS READER IS READ FROM ITS START: given a reader at the last, a closed row of rigger's own, when
/// they open it, so that its end is out of sight, and the view is then made smaller, they are not taken to its end.
#[test]
fn a_reader_who_opens_the_last_row_is_not_taken_to_its_end_as_the_view_is_made_smaller() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    for text in ["one", "two"] {
        seed_on_the_run(root, riggers_own(root, &[], text));
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let drive = r##"
        await answered(); const fold = folded(items()[0]), view = by("messages");
        broughtIntoView = null; view.resized();
        same(broughtIntoView === items()[0], true, "premise: the reader is at the last");
        fold.open = true; further(); fold.fire("toggle"); view.resized();
        same(broughtIntoView === null, true, "the reader stays at its start");
        "##;
    let drive = over_the_messages(&answers_at(&served, &[""]), drive);
    let claim = "a row opened is read from its start";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// A VIEW AT AN OLDER MESSAGE STAYS THERE: opened at the address of one that is not the newest, it appends
/// nothing that is said then, moves nobody and tells of nothing below, while its count of the newer follows the
/// record. Once the reader has gone on to the newest, what is said next appears as it does there.
#[test]
fn an_older_messages_address_appends_nothing_until_the_reader_has_reached_the_newest() {
    let [one, two] = two_clones();
    let root = one.path();
    let id = say_with(root, &[(ORCHESTRATOR, "docs")], &[], &[], "one");
    let engine = |text: &str| say_with(two.path(), &[(ORCHESTRATOR, "engine")], &[], &[], text);
    engine("two");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let opens = answers_at(&served, &[&format!("?id={id}")]);
    engine("three");
    let three = answers_at(&served, &[&after(root, "one")]);
    engine("four");
    let four = answers_at(&served, &[&after(root, "three")]);
    let drive = format!(
        r##"
        const THREE = {three}, FOUR = {four};
        await answered(); reached("{id}", "the reader is on it"); const opening = rows()[0];
        same(counted(), [1, 2, 0, 1], "one is newer");
        await again(THREE);
        same([words(), counted()], [["one"], [1, 3, 0, 2]], "nothing is appended and the count follows");
        same([rows()[0] === opening, broughtIntoView, marked(), told()], [true, null, ["{id}"], false], "the reader is left there");

        by("messagesNewer").click(); await answered();
        same([words(), broughtIntoView, told()], [["one", "two", "three"], null, false], "the reader goes on to the newest");
        await again(FOUR);
        same([words(), broughtIntoView === rows()[3]], [["one", "two", "three", "four"], true], "and then it is live");
        "##
    );
    let claim = "an older message's address appends nothing";
    let drive = over_the_messages(&opens, &drive);
    drive_page(&format!("#/messages/{id}"), "UTC", true, &drive, claim);
}

/// AN ASK CHANGES ITS ROW WHEN IT IS CLOSED elsewhere: by another clone's answer, by its asker's withdrawal, or
/// by `rigger emit` with no message recorded; at the newest, where the message that closed it appears too, and
/// at an older message's address, where it does not. After each, the asks that read as open are those the built
/// `rigger owed` lists.
#[test]
fn an_ask_changes_its_row_as_it_is_closed_and_agrees_with_rigger_owed() {
    let [one, two] = two_clones();
    let root = one.path();
    let docs =
        |flags: &[&str], text: &str| say_with(root, &[(ORCHESTRATOR, "docs")], flags, &[], text);
    let asks = ["answered?", "withdrawn?", "decided?"].map(|text| docs(&["--ask"], text));
    docs(&[], "between");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let owed = || {
        let owed = run_rigger_ok(two.path(), &["owed"]);
        let listed = asks.iter().filter(|id| owed.contains(id.as_str()));
        listed.cloned().collect::<Vec<String>>()
    };
    let opens = answers_at(&served, &["", &format!("?id={}", asks[2])]);
    // What is asked at the newest and at the older address, what was said, and what is owed then.
    let mut steps = Vec::new();
    let mut step = |last: &str, closer: Value| {
        let since = answers_at(&served, &[&after(root, last), &after(root, "decided?")]);
        steps.push(json!([since, closer, owed()]));
    };
    let engine = [(ORCHESTRATOR, "engine")];
    let answer = say_with(two.path(), &engine, &["--answers", &asks[0]], &[], "yes");
    step("between", json!(answer));
    let withdrawal = docs(&["--answers", &asks[1]], "never mind");
    step("yes", json!(withdrawal));
    emit_decision(two.path(), &closing("d-1", &asks[2]));
    step("never mind", Value::Null);

    let older = format!("#/messages/{}", asks[2]);
    for (address, drawn) in [("#/messages", [5, 6, 6]), (&older, [3, 3, 3])] {
        let drive = format!(
            r##"
            const ASKS = {asks}, STEPS = {steps}, DRAWN = {drawn};
            await answered();
            const says = function(id){{ return rowOf(id).kids[2].textContent; }}, OPEN = says(ASKS[0]);
            const open = function(){{ return ASKS.filter(function(id){{ return says(id) === OPEN; }}); }};
            same(open(), ASKS, "each is open");
            for (let n = 0; n < 3; n++) {{
              const [since, closer, owed] = STEPS[n], others = rows().filter(function(li){{ return idOf(li) !== ASKS[n]; }});
              await again(since);
              same([open(), leads(rowOf(ASKS[n]))], [owed, closer ? ["#/messages/" + closer] : []], "what is open is what is owed");
              same([open(), rows().length], [ASKS.slice(n + 1), DRAWN[n]], "that one is closed");
              same(others.every(function(li){{ return rows().includes(li); }}), true, "and no other row is drawn anew");
            }}
            same(says(ASKS[2]).includes("d-1"), true, "the decision is named");
            "##,
            asks = json!(asks),
            steps = json!(steps),
            drawn = json!(drawn),
        );
        let claim = format!("an ask changes its row at {address}");
        let drive = over_the_messages(&opens, &drive);
        drive_page(address, "UTC", true, &drive, &claim);
    }
}

/// A READ THAT FAILS keeps the list and says why and since when: given a message recorded and then a record
/// that cannot be read, the dash says why, and the page says that beside the rows, since the first of the reads
/// that failed. The next that succeeds clears it and shows the message; a failure after that is a new one. A
/// reader at the last is brought there again from under those words, once, and one further up is not moved.
#[test]
fn a_read_that_fails_keeps_the_messages_and_the_next_one_shows_what_was_said() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let docs = [(ORCHESTRATOR, "docs")];
    say_with(root, &docs, &[], &[], "one");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let opens = answers_at(&served, &[""]);
    let since = after(root, "one");
    say_with(root, &docs, &[], &[], "two");
    write_store_conn(root, "no such store");
    let failed = http_probe(&served, &format!("{MESSAGES}{since}")).expect("the dash answers");
    assert!(failed.starts_with("HTTP/1.1 500 "), "{failed}");
    std::fs::remove_file(rigger_file(root, "store.conn")).unwrap();
    let next = answers_at(&served, &[&since]);
    let drive = format!(
        r##"
        const WHY = {why}, NEXT = {next}, HOUR = 3600000;
        const said = function(){{ return saidBy(["messagesFailed"])[0]; }};
        const fails = async function(at){{ Date.now = function(){{ return at; }};
          same(elapse(), [3000], "asked again"); await settle(); askedMessages.splice(0)[0](false, WHY); await settle(); }};
        await answered(); const opening = rows()[0], first = {WHEN} * 1000, view = by("messages");
        Object.assign(view, {{ bottom: 500, scrollTop: 100 }}); items()[0].bottom = 500; by("messagesFoot").top = 440;
        for (const at of [first, first + HOUR]) {{
          await fails(at);
          same(view.scrollTop, 160, "the last is brought above the words that stand over the end, once");
          same([words(), rows()[0] === opening], [["one"], true], "the list is kept");
          same([said().includes(WHY), said().includes(when(first))], [true, true], "why, and since the first that failed");
        }}
        await again(NEXT);
        same([words(), said()], [["one", "two"], null], "the message shows and nothing is said");
        further(); view.scrollTop = 50;
        await fails(first + 2 * HOUR);
        same([view.scrollTop, broughtIntoView], [50, null], "one further up is not moved");
        same([said().includes(when(first)), said().includes(when(first + 2 * HOUR))], [false, true], "a later failure is a new one");
        "##,
        why = json!(body_of(&failed)),
    );
    let drive = over_the_messages(&opens, &drive);
    let claim = "a read that fails keeps the messages";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// A READ THAT FAILS BEHIND ANOTHER VIEW says why and moves nobody: given a reader further up who opens another
/// view while the messages are awaited, where a browser gives each part of the hidden one no size, the list is
/// neither scrolled as that read fails nor taken to its last as the view is in sight again.
#[test]
fn a_read_that_fails_while_another_view_is_open_moves_no_reader() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    say_with(root, &[(ORCHESTRATOR, "docs")], &[], &[], "one");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let drive = r##"
        await answered(); const view = by("messages"), opening = items()[0];
        further(); view.scrollTop = 50; view.fire("scroll"); view.scrollTop = 40; view.fire("scroll");
        same(elapse(), [3000], "asked again"); await settle(); const awaited = askedMessages.splice(0);
        location.hash = "#/room"; await settle(); same([awaited.length, view.hidden], [1, true], "premise: it is awaited as the view is left");
        view.bottom = opening.bottom = 0; view.resized(); broughtIntoView = null;
        awaited[0](false, "no such store"); await settle();
        same([saidBy(["messagesFailed"])[0].includes("no such store"), view.scrollTop, broughtIntoView === null], [true, 40, true], "why, and nothing is scrolled");
        view.hidden = false; further(); view.resized();
        same([view.scrollTop, broughtIntoView === null], [40, true], "in sight again the reader is where they were");
        "##;
    let drive = over_the_messages(&answers_at(&served, &[""]), drive);
    let claim = "a read that fails behind another view";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// STEPPED BACK between two messages, the view holds the first and not the second, and an ask answered later
/// reads as open; what is said then asks for nothing and changes nothing shown. So it does where the address
/// names the answer, which is not said yet, and where it names the ask, the last that view shows, which back at
/// the last moment appends nothing again. At an address opened at that moment whose message came later, the
/// view says so, naming it, over what had been said, and is at that message once live.
#[test]
fn stepped_back_the_view_holds_what_was_said_by_then_and_nothing_said_then_changes_it() {
    let [one, two] = two_clones();
    let root = one.path();
    let docs =
        |flags: &[&str], text: &str| say_with(root, &[(ORCHESTRATOR, "docs")], flags, &[], text);
    let engine = |flags: &[&str], text: &str| {
        say_with(two.path(), &[(ORCHESTRATOR, "engine")], flags, &[], text)
    };
    let ask = docs(&["--ask"], "may I?");
    docs(&[], "second");
    let answer = engine(&["--answers", &ask], "yes");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let at = place_of(root, "may I?");
    let [by_ask, by_answer] = [&ask, &answer].map(|id| format!("?id={id}"));
    let then = [
        format!("?at={at}"),
        format!("{by_ask}&at={at}"),
        format!("{by_answer}&at={at}"),
    ];
    let before = format!("?at={}", at - 1);
    let asked = [
        &*by_ask, &by_answer, "", &then[0], &then[1], &then[2], &before,
    ];
    let opens = answers_at(&served, &asked);
    engine(&[], "last");
    let since = answers_at(&served, &asked);
    let still = |query: &String| {
        let url = format!("{MESSAGES}{query}");
        assert_eq!(opens[&url], since[&url], "{query}: what was said since");
    };
    then.iter().for_each(still);

    let stepped = r##"
        await live(); await answered();
        const open = function(){ return leads(rowOf(ASK)).length === 0; };
        same([words(), open()], [LIVE[0], false], "live, it is answered");
        slide(AT); same(await answered(), [URL + THEN], "the moment is asked for");
        const first = rows()[0];
        same([words(), open()], [["may I?"], true], "the first and not the second, and the ask is open");
        Object.assign(ANSWERS, SINCE); broughtIntoView = null;
        push("DecisionMade"); elapse(); await settle();
        same([askedMessages.length, rows()[0] === first, words(), open(), broughtIntoView, told()], [0, true, ["may I?"], true, null, false], "what is said then changes nothing");
        slide(AT - 1); await answered(); await answered();
        same([items().length, by("messagesNone").hidden && by("messagesMissing").hidden], [0, false], "before any message it says so");
        key("End"); await answered();
        same([words(), open()], [LIVE[1], false], "and live again, all of it");
        same(elapse(), [3000], "and it asks again by itself");
        "##;
    let opened = r##"
        same(await answered(), [URL + THEN], "the one named is asked for at that moment");
        same(await answered(), [URL + "?at=" + AT], "and then what was said by then");
        same([words(), by("messagesMissing").textContent.includes(ANSWER)], [["may I?"], true], "it is named as not said yet");
        await live(); elapse(); await settle(); same(askedMessages.length, 0, "which stands");
        key("End"); await answered();
        same([words(), marked(), by("messagesMissing").hidden], [["may I?", "second", "yes"], [ANSWER], true], "live, it is there");
        "##;
    let all = ["may I?", "second", "yes", "last"];
    // (the address, what it asks at the moment, the messages it shows live at first and at last, what is done)
    let cases = [
        (
            "#/messages".to_string(),
            &then[0],
            [&all[..3], &all],
            stepped,
        ),
        (
            format!("#/messages/{answer}"),
            &then[0],
            [&all[..3], &all],
            stepped,
        ),
        (
            format!("#/messages/{ask}"),
            &then[1],
            [&all[..1], &all[..1]],
            stepped,
        ),
        (
            format!("#/messages/{answer}?at={at}"),
            &then[2],
            [&all[..0], &all[..0]],
            opened,
        ),
    ];
    for (address, asks, live, drive) in cases {
        let mut opens = opens.clone();
        if live[0].len() == 1 {
            // Before its message was said that address finds none, and then what had been said is asked for.
            let none = format!("{by_ask}&at={}", at - 1);
            let none = answers_at(&served, &[&none]);
            (opens.as_object_mut().unwrap()).extend(none.as_object().unwrap().clone());
        }
        let drive = format!(
            "const ASK = {ask:?}, ANSWER = {answer:?}, AT = {at}, THEN = {asks:?}, SINCE = {since}, LIVE = {live}; {drive}",
            live = json!(live),
        );
        let drive = over_the_messages(&opens, &drive);
        let claim = format!("stepped back at {address}");
        drive_page(&address, "UTC", true, &drive, &claim);
    }
}

/// MORE THAN A PAGE SAID AT ONCE ALL APPEARS: of 250 messages said between one asking and the next, the page
/// asks on, with no pause, until it has the newest, and only then waits again.
#[test]
fn more_than_a_page_said_between_two_askings_all_appears() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let id = say_with(root, &[(ORCHESTRATOR, "docs")], &[], &[], "opening");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let opens = answers_at(&served, &[""]);
    let mut ids = vec![json!(id)];
    ids.extend(said_in_turn(root, 250));
    let pages = [after(root, "opening"), after(root, "message 200")];
    let since = answers_at(&served, &pages.each_ref().map(String::as_str));
    let drive = format!(
        r##"
        await answered();
        same(await again({since}), [URL + "{first}"], "what came after the last");
        same(await answered(), [URL + "{then}"], "and at once what is left of it");
        same([rows().map(idOf), counted()], [{ids}, null], "all of it is there, in order");
        same([await answered(), elapse()], [[], [3000]], "and no more is asked until the pause is over");
        "##,
        since = since,
        first = pages[0],
        then = pages[1],
        ids = json!(ids),
    );
    let drive = over_the_messages(&opens, &drive);
    let claim = "more than a page appears whole";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// WHAT THE READER DOES DECIDES OVER THE PAGE'S OWN ASKING. Given the newest of 250 messages and an asking
/// under way by itself, when the reader asks for the older, then these are asked for and come, and its own
/// late answer does nothing; when they follow the address of a message that is drawn, then they are at it with
/// nothing more asked, and stay there as that answer comes. Stepped back, the older are those of that moment. An
/// older page whose read failed is asked for again with the next asking. And a view that is left asks nothing,
/// draws nothing, and is read anew when opened again.
#[test]
fn what_the_reader_does_decides_over_what_the_page_asks_by_itself() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let ids = said_in_turn(root, 250);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let place = |n: usize| place_of(root, &format!("message {n}"));
    let asked = [
        String::new(),
        after(root, "message 250"),
        format!("?before={}", place(51)),
        format!("?at={}", place(230)),
        format!("?before={}&at={}", place(31), place(230)),
    ];
    let answers = answers_at(&served, &asked.each_ref().map(String::as_str));
    let drive = format!(
        r##"
        const IDS = {ids}, [NEWEST, SINCE, OLDER, THEN, OLDER_THEN] = {asked}.map(function(query){{ return URL + query; }});
        const drawn = function(){{ return rows().map(idOf); }};
        const asks = async function(){{ elapse(); await settle(); return askedMessages.splice(0); }};
        await live(); await answered();
        const late = await asks(); same(late.map(function(ask){{ return ask.url; }}), [SINCE], "it asks by itself");
        by("messagesOlder").click(); same(await answered(), [OLDER], "the older are asked for all the same");
        late[0](true, ANSWERS[SINCE]); await settle();
        same(drawn(), IDS, "and come");

        const awaited = (await asks())[0]; further(); location.hash = "#/messages/" + IDS[99]; await settle();
        same(askedMessages.length, 0, "a message that is drawn is not asked for"); reached(IDS[99], "and is reached");
        awaited(true, ANSWERS[SINCE]); await settle();
        same([drawn(), marked(), broughtIntoView], [IDS, [IDS[99]], null], "the late answer moves nobody");

        slide({at}); same(await answered(), [THEN], "stepped back");
        same(drawn(), IDS.slice(30, 230), "the newest page of then");
        by("messagesOlder").click(); same(await answered(), [OLDER_THEN], "and the older of then");
        same([drawn(), (await asks()).length], [IDS.slice(0, 230), 0], "stand above them, and nothing is asked again");

        tab("messages"); await answered(); key("End"); await answered();
        by("messagesOlder").click(); await settle(); askedMessages.splice(0)[0](false, "down"); await settle();
        same((await again({{}})), [OLDER], "the older that failed are asked for again");
        same([drawn(), by("messagesFailed").hidden], [IDS, true], "and come");

        const left = (await asks())[0]; tab("plan"); await settle();
        const stood = rows()[0]; left(true, Object.assign({{}}, ANSWERS[SINCE], {{ held: 999 }})); await settle();
        same([counted(), rows()[0] === stood, (await asks()).length], [null, true, 0], "a view that is left draws and asks nothing");
        tab("messages"); same(await answered(), [NEWEST], "and is read anew");
        same(drawn(), IDS.slice(50), "as it opens");
        "##,
        ids = json!(ids),
        asked = json!(asked),
        at = place(230),
    );
    let drive = over_the_messages(&answers, &drive);
    let claim = "what the reader does decides";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// MORE THAN A PAGE NEWER THAN AN OLDER MESSAGE: given the address of the tenth of 250, as more is said, then its
/// count of the newer is of all of them, beyond the page an asking answers, and nothing is appended. Nor is it
/// once the reader has gone on a page and some are newer still, which the count goes on following; once the next
/// page has brought them to the newest, what is said then appears.
#[test]
fn an_older_address_counts_all_that_is_newer_and_is_live_only_from_the_newest() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let ids = said_in_turn(root, 250);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let tenth = ids[9].as_str().unwrap();
    let opens = answers_at(&served, &[&format!("?id={tenth}")]);
    let say = |text: &str| say_with(root, &[(ORCHESTRATOR, "docs")], &[], &[], text);
    let steps = [
        ("251st", "message 10"),
        ("252nd", "message 210"),
        ("253rd", "252nd"),
    ]
    .map(|(next, last)| {
        say(next);
        answers_at(&served, &[&after(root, last)])
    });
    let drive = format!(
        r##"
        const [FIRST, SECOND, THIRD] = {steps}, drawn = function(){{ return [rows().length, counted(), told()]; }};
        await answered(); reached("{tenth}", "the reader is on it");
        same(drawn(), [10, [10, 250, 0, 240], false], "its page");
        await again(FIRST);
        same([drawn(), broughtIntoView], [[10, [10, 251, 0, 241], false], null], "all that is newer is counted");

        by("messagesNewer").click(); await answered();
        same(drawn(), [210, [210, 251, 0, 41], false], "a page further");
        await again(SECOND);
        same([drawn(), broughtIntoView], [[210, [210, 252, 0, 42], false], null], "nothing is appended there either");

        by("messagesNewer").click(); await answered();
        same([drawn(), words().slice(-3)], [[252, null, false], ["message 250", "251st", "252nd"]], "the newest is reached");
        await again(THIRD);
        same([rows().length, words().pop(), marked()], [253, "253rd", ["{tenth}"]], "and what is said then appears");
        "##,
        steps = json!(steps),
    );
    let claim = "an older address counts all that is newer";
    let drive = over_the_messages(&opens, &drive);
    drive_page(&format!("#/messages/{tenth}"), "UTC", true, &drive, claim);
}

/// AN ASK FURTHER BACK THAN THE PAGE DRAWN: given two asks older than the newest page, when a decision closes one
/// of them, then nothing is drawn for it there, and once the reader goes back to them that one reads as closed
/// and the other as open. When another clone answers the other, its row changes there too, and each time the one
/// that reads as open is the one the built `rigger owed` lists.
#[test]
fn an_ask_further_back_joins_no_list_as_it_is_closed_and_changes_once_it_is_drawn() {
    let [one, two] = two_clones();
    let root = one.path();
    let asks = ["decided?", "answered?"]
        .map(|text| say_with(root, &[(ORCHESTRATOR, "docs")], &["--ask"], &[], text));
    said_in_turn(root, 250);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let opens = answers_at(&served, &[""]);
    let last = after(root, "message 250");
    let owed = || {
        let owed = run_rigger_ok(two.path(), &["owed"]);
        asks.each_ref().map(|id| owed.contains(id.as_str()))
    };
    emit_decision(two.path(), &closing("d-1", &asks[0]));
    let before = format!("?before={}", place_of(root, "message 51"));
    let decided = answers_at(&served, &[&last, &before]);
    assert_eq!(
        decided[format!("{MESSAGES}{last}")]["changed"][0]["id"],
        json!(asks[0]),
        "premise: the dash answers the ask that is not drawn"
    );
    let owed_first = owed();
    let engine = [(ORCHESTRATOR, "engine")];
    let answer = say_with(two.path(), &engine, &["--answers", &asks[1]], &[], "yes");
    let answered = answers_at(&served, &[&last]);
    let drive = format!(
        r##"
        const ASKS = {asks}, OWED = {owed};
        const says = function(n){{ return rowOf(ASKS[n]).kids[2].textContent; }};
        await answered(); const opening = rows();
        await again({decided});
        same([rows().length, rows().every(function(li, n){{ return li === opening[n]; }}), counted()],
          [200, true, [200, 252, 52, 0]], "one that is not drawn joins nothing");

        by("messagesOlder").click(); await answered();
        const OPEN = says(1), open = function(){{ return [0, 1].map(function(n){{ return says(n) === OPEN; }}); }};
        same([rows().length, open(), says(0).includes("d-1")], [252, OWED[0], true], "further back, one is closed and one open");
        await again({answered});
        same([rows().length, open(), leads(rowOf(ASKS[1]))], [253, OWED[1], ["#/messages/{answer}"]], "and then it is answered");
        same(OWED, [[false, true], [false, false]], "premise: what is owed");
        "##,
        asks = json!(asks),
        owed = json!([owed_first, owed()]),
    );
    let claim = "an ask further back changes once it is drawn";
    let drive = over_the_messages(&opens, &drive);
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// A MOMENT THAT COULD NOT BE READ IS ASKED FOR AGAIN: given the newest of three messages, when the slider is
/// moved back and the read of that moment fails, and then from there to another whose read fails too, then what was
/// shown stands beside why, each time, and the next asking, for that same moment, shows it, and is the last.
#[test]
fn a_moment_whose_read_failed_is_asked_for_until_it_is_shown() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    said_in_turn(root, 3);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let places = [2, 1].map(|n| place_of(root, &format!("message {n}")));
    let then = places.map(|at| format!("?at={at}"));
    let answers = answers_at(&served, &["", &then[0], &then[1]]);
    let drive = format!(
        r##"
        const PLACES = {places}, ALL = ["message 1", "message 2", "message 3"];
        const failed = function(){{ return saidBy(["messagesFailed"])[0]; }};
        await live(); await answered();
        for (const [n, at] of PLACES.entries()) {{
          slide(at); await settle(); const ask = askedMessages.splice(0)[0];
          same(ask.url, URL + "?at=" + at, "the moment is asked for"); ask(false, "no such store"); await settle();
          same([words(), failed().includes("no such store")], [ALL.slice(0, 3 - n), true], "what was shown stands, and why");
          same([elapse(), await answered()], [[3000], [URL + "?at=" + at]], "it is asked for again");
          same([words(), failed()], [ALL.slice(0, 2 - n), null], "and shown");
          elapse(); same(await answered(), [], "and asked for no more");
        }}
        "##,
        places = json!(places),
    );
    let claim = "a moment whose read failed is asked for again";
    let drive = over_the_messages(&answers, &drive);
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// RIGGER'S OWN JOIN ITS ROW AS THEY ARE SAID: given one that stood alone, in sight, when another is said after
/// it, then the two are one row, open, so what was in sight stays so; and once the reader has closed it, it says
/// one more as one is said and stays closed.
#[test]
fn a_message_of_riggers_own_said_while_the_view_is_open_joins_the_row_as_the_reader_left_it() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let say = |text: &str| seed_on_the_run(root, riggers_own(root, &[], text));
    say("first");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let opens = answers_at(&served, &[""]);
    let since = [["first", "second"], ["second", "third"]].map(|[last, next]| {
        say(next);
        answers_at(&served, &[&after(root, last)])
    });
    let drive = format!(
        r##"
        const [SECOND, THIRD] = {since};
        await answered(); const first = rows()[0];
        const fold = function(){{ return folded(items()[0]); }};
        const says = function(){{ return [items().length, fold().open, fold().kids[0].textContent.match(/\d+/g), words()]; }};
        await again(SECOND);
        same([says(), rows()[0] === first], [[1, true, ["2"], ["first", "second"]], true], "the two are one row, open");
        const stood = fold(); stood.open = false;
        await again(THIRD);
        same([says(), fold() === stood], [[1, false, ["3"], ["first", "second", "third"]], true], "closed, it stays closed");
        "##,
        since = json!(since),
    );
    let drive = over_the_messages(&opens, &drive);
    let claim = "rigger's own join their row";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// WHERE THERE WAS NOTHING TO SHOW, WHAT IS SAID APPEARS: with no message on record the first one does, and at
/// the address of a message not on record that message does once it is there, with the reader on it, and
/// another said before it does not take its place.
#[test]
fn a_view_with_nothing_to_show_shows_the_message_it_waits_for() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let awaited = sent(root, Act::Tells, None, &[], "awaited");
    let id = awaited.decode::<Value>().unwrap()["id"].clone();
    let id = id.as_str().unwrap();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asked = ["", &format!("?id={id}")];
    let none = answers_at(&served, &asked);
    say_with(root, &[(ORCHESTRATOR, "docs")], &[], &[], "one");
    let one = answers_at(&served, &asked);
    seed_on_the_run(root, awaited);
    let both = answers_at(&served, &asked);

    let empty = r##"
        await answered(); same(items().length, 0, "none"); await again(ONE);
        same([words(), by("messagesNone").hidden, told()], [["one"], true, false], "the first appears");
        "##;
    let absent = r##"
        await answered(); await again(ONE);
        const missing = by("messagesMissing"), way = links(missing)[0];
        same([items().length, missing.hidden], [0, false], "another is not drawn in its place");
        await again({}); same(links(missing)[0] === way, true, "what is said of it is not said anew");
        await again(BOTH); reached(ID, "the one named, once it is there");
        same([words(), missing.hidden], [["one", "awaited"], true], "in its page");
        "##;
    for (address, drive) in [
        ("#/messages".to_string(), empty),
        (format!("#/messages/{id}"), absent),
    ] {
        let drive = format!("const ID = {id:?}, ONE = {one}, BOTH = {both}; {drive}");
        let drive = over_the_messages(&none, &drive);
        let claim = format!("what is said appears at {address}");
        drive_page(&address, "UTC", true, &drive, &claim);
    }
}

/// A MOVE OF THE SLIDER WHILE AN ANSWER IS AWAITED is one request after it, for the last moment moved to. An
/// answer of the present, or of a later moment than the slider's, is not drawn; one of a moment it has passed
/// is, until its own comes.
#[test]
fn a_move_while_an_answer_is_awaited_is_one_request_after_it() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let count = 4;
    said_in_turn(root, count);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let places: Vec<u64> = (1..=count)
        .map(|n| place_of(root, &format!("message {n}")))
        .collect();
    let mut asked = vec![String::new(), after(root, "message 4")];
    asked.extend(places.iter().map(|at| format!("?at={at}")));
    let asked: Vec<&str> = asked.iter().map(String::as_str).collect();
    let drive = format!(
        r##"
        const PLACES = {places}, SINCE = URL + "{since}";
        const at = function(n){{ return URL + "?at=" + PLACES[n - 1]; }};
        const urls = function(){{ return askedMessages.map(function(ask){{ return ask.url; }}); }};
        const move = async function(n){{ slide(PLACES[n - 1]); await settle(); }};
        await live(); await answered(); elapse(); await settle();
        await move(2); same(urls(), [SINCE], "the answer of the present is awaited");
        const stood = words(); await answered();
        same([urls(), words()], [[at(2)], stood], "it is not drawn, and the moment is asked for");
        await move(3); await move(4); await move(3);
        same(urls(), [at(2)], "one is under way"); await answered();
        same([urls(), words()], [[at(3)], ["message 1", "message 2"]], "then one for the last move, over what was said by the moment passed");
        await move(1); await answered();
        same([urls(), words()], [[at(1)], ["message 1", "message 2"]], "an answer of a later moment is not drawn");
        await answered(); same([urls(), words()], [[], ["message 1"]], "and that moment's is");
        "##,
        places = json!(places),
        since = asked[1],
    );
    let drive = over_the_messages(&answers_at(&served, &asked), &drive);
    let claim = "a move is one request after the one awaited";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// ANOTHER RECORD PUT AT THE SAME PLACE under an open page is what the page shows with its next asking, and none
/// of the one it had read.
#[test]
fn a_record_replaced_under_an_open_view_is_shown_in_its_place() {
    let docs = [(ORCHESTRATOR, "docs")];
    let of = |texts: &[&str]| {
        let dir = temp_rigger_project();
        pin_identity(dir.path(), "one-project");
        init_event_log(dir.path());
        for text in texts {
            say_with(dir.path(), &docs, &[], &[], text);
        }
        dir
    };
    let dir = of(&["old one", "old two", "old three"]);
    let root = dir.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let opens = answers_at(&served, &[""]);
    let since = after(root, "old three");
    copy_record(of(&["new one"]).path(), root);
    let anew = answers_at(&served, &["", &since]);
    let drive = format!(
        r##"
        await answered(); await again({anew}); same(await answered(), [URL], "it is read anew");
        same([words(), elapse()], [["new one"], [3000]], "what stands there now is shown");
        "##
    );
    let drive = over_the_messages(&opens, &drive);
    let claim = "another record is shown in the place of the one read";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// THE PALETTE AND THE DIGIT 4 OPEN THE VIEW, by the core the dash serves: the palette offers it, and either
/// way it shows and asks for the newest messages, which it did not while another view was shown.
#[test]
fn the_palette_and_the_digit_4_open_the_messages() {
    let state = tempfile::tempdir().unwrap();
    let drive = over_the_palette(&format!(
        r##"
        const opened = function(how){{ same([shownViews(), location.hash, askedMessages.splice(0).map(function(ask){{ return ask.url; }})],
          [["messages"], "#/messages", ["{MESSAGES}"]], how); }};
        same(askedMessages.length, 0, "a view that is not shown asks nothing");
        open(); type("messages"); same(shown()[0], picked(["Messages", "view"]), "the palette offers it");
        press("Enter"); await settle(); opened("by the palette");
        key("3"); await settle(); same(shownViews(), ["room"], "the digit before it is the room's");
        key("4"); await settle(); opened("by its digit");
        key("7"); await settle(); same(shownViews(), ["brief"], "the last digit is the Briefing's");
        "##
    ));
    let drive = over_the_served_core(state.path(), &drive);
    let claim = "the palette and a digit open the messages";
    drive_page("#/fleet", "UTC", true, &drive, claim);
}

/// EVERY QUESTION AND EACH ANSWER IS A ROW AT ITS PLACE among the messages: of one an agent of a run asked and two
/// asked at a terminal, by a name and by none, each says who asked, the last by the orchestrator whose terminal
/// it was; and each answer who gave it, by the same rule. The agent's, stated again after an "I don't know" and
/// answered twice, is one row where it was first asked, and at each moment holds the words, the answers and the
/// one that stood then. A page counts, pages and names them as messages; and one after a place holds beside its
/// rows the question before it that was stated again or answered since, as it reads by the moment shown.
#[test]
fn every_question_and_each_answer_is_a_row_at_its_place_among_the_messages() {
    let [one, two] = two_clones();
    let (first, second) = (one.path(), two.path());
    let (clone, host) = (clone_at(first).0, this_host());
    let whose = ["r-1", &*clone, &*host, "docs"];
    seed_on_the_run(first, started(whose));
    let (docs, engine) = ([(ORCHESTRATOR, "docs")], [(ORCHESTRATOR, "engine")]);
    let agent = handed(whose, "u1/implementer#0");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(first, state.path());

    let of_the_agent = asking_about("q-agent", NINE);
    let by_a_name = named(asking_about("q-name", TEN), "byran");
    let by_none = asking_about("q-none", TEN);
    let again = raising("q-agent", "wait longer?", &a_question());
    say_with(first, &docs, &[], &[], "before");
    emit_as(first, &agent, &of_the_agent);
    say_with(first, &docs, &[], &[], "between");
    emit_as(second, &engine, &by_a_name);
    emit_as(second, &engine, &by_none);
    emit_as(second, &engine, &not_knowing("a-1", "q-agent"));
    emit_as(
        first,
        &docs,
        &named(answering("a-2", "q-name", "wait"), "byran"),
    );
    emit_as(first, &agent, &again);
    emit_as(first, &docs, &answering("a-3", "q-agent", "go on"));
    emit_as(
        second,
        &engine,
        &named(answering("a-4", "q-agent", "neither"), "byran"),
    );
    say_with(first, &docs, &[], &[], "after");

    let said = |text: &str| json!([text, "orchestrator", null, []]);
    let implementer = || {
        let agent = json!({"run": "r-1", "role": "implementer", "piece": "u1"});
        ("implementer", agent)
    };
    let nobody = |by| (by, Value::Null);
    let agents = |asks: &Value, answers: &[&str], stands| {
        question(asks, implementer(), (answers, stands), json!({}))
    };
    let answered = question(
        &by_a_name,
        nobody("byran"),
        (&["a-2"], Some("a-2")),
        json!({}),
    );
    let unanswered = question(&by_a_name, nobody("byran"), (&[], None), json!({}));
    let open = question(&by_none, nobody("engine"), (&[], None), json!({}));
    let unknown = answer("a-1", "engine", "q-agent", Value::Null);
    let of_a_name = answer("a-2", "byran", "q-name", json!("wait"));
    let earlier = answer("a-3", "docs", "q-agent", json!("go on"));
    let latest = answer("a-4", "byran", "q-agent", json!("neither"));
    let now = agents(&again, &["a-1", "a-3", "a-4"], Some("a-4"));

    let [asked_at, stated_at] = places_of(first, "q-agent")[..] else {
        panic!("the question is stated twice");
    };
    let at = |id: &str| places_of(first, id)[0];
    // (what is asked, the rows held, older, newer, the rows answered, those changed)
    type Page<'a> = (String, [usize; 3], Vec<&'a Value>, Vec<Value>);
    let (before, between, after) = (said("before"), said("between"), said("after"));
    let first_words = agents(&of_the_agent, &[], None);
    let not_known = agents(&of_the_agent, &["a-1"], None);
    let stated_again = agents(&again, &["a-1"], None);
    let goes_on = agents(&again, &["a-1", "a-3"], Some("a-3"));
    let pages: Vec<Page> = vec![
        (
            String::new(),
            [10, 0, 0],
            vec![
                &before, &now, &between, &answered, &open, &unknown, &of_a_name, &earlier, &latest,
                &after,
            ],
            vec![],
        ),
        (
            format!("?at={asked_at}"),
            [2, 0, 0],
            vec![&before, &first_words],
            vec![],
        ),
        (
            format!("?at={}", at("a-1")),
            [6, 0, 0],
            vec![&before, &not_known, &between, &unanswered, &open, &unknown],
            vec![],
        ),
        (
            format!("?before={}&at={stated_at}", at("q-name")),
            [7, 0, 4],
            vec![&before, &stated_again, &between],
            vec![],
        ),
        (
            format!("?id=q-agent&at={}", at("a-3")),
            [8, 0, 6],
            vec![&before, &goes_on],
            vec![],
        ),
        (
            "?id=a-1".to_string(),
            [10, 0, 4],
            vec![&before, &now, &between, &answered, &open, &unknown],
            vec![],
        ),
        (
            format!("?after={}", at("q-none")),
            [10, 5, 0],
            vec![&unknown, &of_a_name, &earlier, &latest, &after],
            vec![now.clone(), answered.clone()],
        ),
        (
            format!("?after={}&at={stated_at}", at("a-2")),
            [7, 7, 0],
            vec![],
            vec![stated_again.clone()],
        ),
        (
            format!("?after={stated_at}&at={stated_at}"),
            [7, 7, 0],
            vec![],
            vec![],
        ),
        (
            format!("?after={}", at("a-3")),
            [10, 8, 0],
            vec![&latest, &after],
            vec![now.clone()],
        ),
        (
            format!("?after={}", at("a-4")),
            [10, 9, 0],
            vec![&after],
            vec![],
        ),
    ];
    for (query, [held, older, newer], rows, changed) in pages {
        assert_eq!(
            asked(first, &served, &query),
            json!({"held": held, "older": older, "newer": newer, "missing": null,
                "messages": rows, "changed": changed}),
            "{query}"
        );
    }
}

/// A QUESTION LEADS TO ITS NEWEST STATEMENT IN EACH MEETING IT STANDS IN: asked about a spec before its meeting, it
/// stands in none; once that begins, a page after the question's place holds it as it now reads, though nothing
/// was said; stated again, it leads there; and stated again about another spec, whose meeting is under way too,
/// it stands where the Conference room shows it in each, now and by each earlier moment.
#[test]
fn a_question_leads_to_its_newest_statement_in_each_meeting_the_room_shows_it_in() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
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
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asks = |spec: &str, summary: &str| {
        let mut asks = asking_about("q-1", spec);
        asks["summary"] = json!(summary);
        emit_as(root, &[(ORCHESTRATOR, "docs")], &asks);
        let places = places_of(root, "q-1");
        (asks, places[places.len() - 1])
    };
    let row = |asks: &Value, meetings: Value| {
        question(asks, ("docs", Value::Null), (&[], None), meetings)
    };
    let (asked_first, first) = asks(NINE, "first?");
    assert_eq!(
        asked(root, &served, ""),
        all_of(json!([row(&asked_first, json!({}))])),
        "no meeting has begun"
    );
    let since = format!("?after={first}");
    let changed = |row: Value| json!({"held": 1, "older": 1, "newer": 0, "missing": null, "messages": [], "changed": [row]});
    begin(NINE, "00000000000000aa");
    let heard = row(&asked_first, json!({NINE: first}));
    assert_eq!(
        asked(root, &served, &since),
        changed(heard),
        "its meeting began"
    );
    let (again, second) = asks(NINE, "second?");
    let heard = row(&again, json!({NINE: second}));
    assert_eq!(
        asked(root, &served, &since),
        changed(heard.clone()),
        "stated again"
    );

    begin(TEN, "00000000000000bb");
    let (_, third) = asks(TEN, "third?");
    // Where the room shows the question last, by the spec of each meeting it does.
    let in_the_room = |at: &str| -> Value {
        let mut shown = json!({});
        for spec in [TEN, NINE] {
            let room = json_at(&served, &format!("{ROOM}?spec={spec}{at}"));
            let mut entries = room["meeting"]["entries"].as_array().into_iter().flatten();
            let of_it = |entry: &&Value| entry["kind"] == "question" && entry["id"] == "q-1";
            if let Some(last) = entries.rfind(of_it) {
                shown[spec] = last["at"].clone();
            }
        }
        shown
    };
    assert_eq!(
        in_the_room("")[TEN],
        third,
        "premise: the second meeting hears it"
    );
    for at in [first, second, third].map(|at| format!("&at={at}")) {
        let answer = json_at(&served, &format!("{MESSAGES}?{at}"));
        let meetings = &answer["messages"][0]["question"]["meetings"];
        assert_eq!(*meetings, in_the_room(&at), "{at}");
    }
    let now = json_at(&served, MESSAGES);
    assert_eq!(now["messages"][0]["question"]["meetings"], in_the_room(""));
    let by_then = asked(root, &served, &format!("?at={second}"));
    assert_eq!(
        by_then,
        all_of(json!([heard])),
        "as it stood once stated again"
    );
}

/// A QUESTION IS DRAWN WITH WHAT IT ASKS AND WHO ASKED, AND LEADS TO ITS ANSWERS, each of which leads back: given an
/// agent's that was answered twice, one only an "I don't know" was given to and one nobody answered, the first
/// two rows name their answers, the one that stands first, and the last two read as open in the same words, which
/// the first does not. A click goes to the row it leads to. One that stands in a meeting leads to its newest
/// statement there, where the Conference room has the reader on it; and the address of a question opens the view
/// with the reader on it.
#[test]
fn a_question_is_drawn_with_what_it_asks_and_leads_to_its_answers_and_its_meeting() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let whose = ["r-1", &*clone, &*host, "docs"];
    seed_on_the_run(root, started(whose));
    let (docs, agent) = ([(ORCHESTRATOR, "docs")], handed(whose, "u1/implementer#0"));
    emit_as(root, &agent, &asking_about("q-1", NINE));
    emit_as(
        root,
        &docs,
        &named(asking_about("q-2", "specs/x.md"), "byran"),
    );
    emit_as(root, &docs, &asking_about("q-3", "specs/x.md"));
    let turn = SeatTurn {
        spec: NINE,
        hash: "00000000000000aa",
        seats: &["critic"],
        seat: "critic",
        attempt: 0,
    };
    seed_turn(root, turn, REMARK);
    let mut again = asking_about("q-1", NINE);
    again["summary"] = json!("Is <b>this</b> asked?");
    emit_as(root, &agent, &again);
    emit_as(root, &docs, &answering("a-1", "q-1", "wait"));
    emit_as(
        root,
        &docs,
        &named(answering("a-2", "q-1", "go <b>on</b>"), "byran"),
    );
    emit_as(root, &docs, &not_knowing("a-3", "q-2"));
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let stated = places_of(root, "q-1")[1];
    let room_url = format!("{ROOM}?spec={}", NINE.replace('/', "%2F"));
    let room = json_at(&served, &room_url);
    let whole = format!(
        r##"
        await answered();
        const IDS = ["q-1", "q-2", "q-3", "a-1", "a-2", "a-3"], TOLD = ANSWERS[URL].messages;
        same(rows().map(idOf), IDS, "a row each, in the record's order");
        const head = function(id){{ return rowOf(id).kids[0].kids.map(function(k){{ return k.textContent; }}); }};
        same(IDS.map(function(id){{ return head(id)[0]; }}), ["implementer", "byran", "docs", "docs", "byran", "docs"], "who asked, and who answered");
        same(["u1", "r-1"].filter(function(says){{ return !head("q-1")[1].includes(says); }}), [], "the agent's piece and its run");
        same(new Set(["q-1", "q-2", "a-1"].map(function(id){{ return head(id)[1]; }})).size, 3, "an agent's, a terminal's and an answer read apart");
        same(IDS.map(function(id, n){{ return head(id).includes(when(TOLD[n].at)); }}), IDS.map(function(){{ return true; }}), "each when it was recorded");

        const said = function(id){{ return rowOf(id).kids.filter(function(k){{ return k.className === "said"; }}).map(function(k){{ return k.textContent; }}); }};
        const asks = TOLD[0].question, all = said("q-1").join("\n");
        same([asks.summary, asks.quote, asks.recommends].concat(asks.choices.flatMap(function(one){{ return [one.choice, one.leads_to]; }}))
          .filter(function(part){{ return !all.includes(part); }}), [], "its words and choices, whole and as text");
        same([asks.summary, head("q-1").includes(asks.spec)], ["Is <b>this</b> asked?", true], "as last stated, and the spec it is about");
        same([said("a-1"), said("a-2")], [["wait"], ["go <b>on</b>"]], "an answer's words");
        same([said("a-3").length, said("a-3")[0] !== ""], [1, true], "one that is not known says so");

        const state = function(id){{ return rowOf(id).kids.find(function(k){{ return k.className === "hint"; }}).textContent; }};
        same([state("q-2") === state("q-3"), state("q-1") === state("q-3")], [true, false], "what is open, and what is answered");
        const answers = function(id){{ return leads(rowOf(id)).filter(function(href){{ return href.startsWith("#/messages/"); }}); }};
        same(["q-1", "q-2", "q-3"].map(answers), [["#/messages/a-2", "#/messages/a-1"], ["#/messages/a-3"], []], "the one that stands first");
        same(["a-1", "a-2", "a-3"].map(answers), [["#/messages/q-1"], ["#/messages/q-1"], ["#/messages/q-2"]], "each leads back");
        for (const [from, to] of [["q-1", "a-2"], ["a-3", "q-2"]]) {{
          links(rowOf(from))[1].click(); await settle(); reached(to, "a click");
        }}
        same(askedMessages.length, 0, "nothing more is asked");

        const toRooms = IDS.map(function(id){{ return leads(rowOf(id)).filter(function(href){{ return href.startsWith("#/room/"); }}); }});
        same(toRooms, [["#/room/message/{stated}/{NINE}"], [], [], [], [], []], "the newest statement in its meeting");
        links(rowOf("q-1")).find(function(a){{ return a.getAttribute("href") === toRooms[0][0]; }}).click(); await settle();
        const ask = askedRoom[askedRoom.length - 1]; same(ask.url, {room_url}, "its meeting is asked for");
        ask(true, {room}); await settle();
        const there = by("roomTranscript").kids.filter(function(li){{ return li.getAttribute("aria-current") === "true"; }});
        same([there.length, broughtIntoView === there[0], texts(there[0]).includes(asks.summary)], [1, true, true], "the reader is on it");
        "##,
        room_url = json!(room_url),
    );
    let at_one = r##"
        same(await answered(), [URL + "?id=q-2"], "its page is asked for");
        reached("q-2", "the reader is on it");
        "##;
    let answers = answers_at(&served, &["", "?id=q-2"]);
    for (address, drive) in [("#/messages", &*whole), ("#/messages/q-2", at_one)] {
        let drive = over_the_messages(&answers, drive);
        let claim = format!("a question is drawn at {address}");
        drive_page(address, "Asia/Tokyo", true, &drive, &claim);
    }
}

/// A RECORD THAT DOES NOT SAY WHOSE IT IS IS DRAWN SAYING SO, as those from before each record named its clone: a
/// question an agent asked in no run named, and one asked and one answered by nobody named. Each reads apart from
/// one that names them, and no row says null.
#[test]
fn a_question_whose_record_names_nobody_says_so() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let agents = decision(asking_about("q-1", NINE));
    seed_on_the_run(root, agents.with_meta(META_SPAWN, "u1/implementer#0"));
    seed_on_the_run(root, decision(asking_about("q-2", NINE)));
    seed_on_the_run(root, decision(answering("a-2", "q-2", "wait")));
    let of_r_1 = decision(asking_about("q-3", NINE)).with_meta(META_SPAWN, "u1/implementer#0");
    seed_on_the_run(root, stamped(of_r_1, ["r-1", "/work/a", "host", "docs"]));
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let answer = json_at(&served, MESSAGES);
    let whose = |n: usize| ["from", "by", "agent"].map(|key| answer["messages"][n][key].clone());
    let agent = |run: Value| json!({"run": run, "role": "implementer", "piece": "u1"});
    let nobody = [json!("terminal"), Value::Null, Value::Null];
    assert_eq!(
        whose(0),
        [json!("agent"), json!("implementer"), agent(Value::Null)]
    );
    assert_eq!([whose(1), whose(2)], [nobody.clone(), nobody]);
    assert_eq!(
        whose(3),
        [json!("agent"), json!("implementer"), agent(json!("r-1"))]
    );
    let drive = r##"
        await answered();
        const head = function(n){ return rows()[n].kids[0].kids.slice(0, 2).map(function(k){ return k.textContent; }); };
        const heads = [0, 1, 2, 3].map(head);
        same([heads[0][0], heads[1][0] === heads[2][0], heads[1][0].length > 0], ["implementer", true, true], "who it is, or that nobody is named");
        same([heads[3][1].includes("r-1"), heads[0][1] === heads[3][1]], [true, false], "a run not named reads apart");
        same(rows().flatMap(texts).filter(function(says){ return says.includes("null"); }), [], "nothing says null");
        "##;
    let drive = over_the_messages(&answers_at(&served, &[""]), drive);
    let claim = "a record that names nobody says so";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// A QUESTION CHANGES ITS ROW AS IT IS STATED AGAIN, ANSWERED, ANSWERED ANEW AND HEARD IN A MEETING by another process, with
/// no reload, and no other row is drawn anew; each answer appears at the last. Stepped back to before it was
/// stated again, the row holds the words it was first asked in, and is open.
#[test]
fn a_question_changes_its_row_as_others_state_and_answer_it() {
    let [one, two] = two_clones();
    let root = one.path();
    let docs = [(ORCHESTRATOR, "docs")];
    let engine = |payload: &Value| emit_as(two.path(), &[(ORCHESTRATOR, "engine")], payload);
    emit_as(root, &docs, &asking_about("q-1", NINE));
    say_with(root, &docs, &[], &[], "last");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let at = place_of(root, "last");
    let then = format!("?at={at}");
    let opens = answers_at(&served, &["", &then]);
    let mut steps = Vec::new();
    let mut since = |last: u64| steps.push(answers_at(&served, &[&format!("?after={last}")]));
    let again = raising(
        "q-1",
        "wait longer?",
        &asking_about("q-1", NINE)["question"],
    );
    engine(&again);
    since(at);
    engine(&answering("a-1", "q-1", "wait"));
    since(at);
    let first = places_of(root, "a-1")[0];
    engine(&answering("a-2", "q-1", "go on"));
    since(first);
    let second = places_of(root, "a-2")[0];
    let turn = SeatTurn {
        spec: NINE,
        hash: "00000000000000aa",
        seats: &["critic"],
        seat: "critic",
        attempt: 0,
    };
    seed_turn(root, turn, REMARK);
    since(second);
    let stated = places_of(root, "q-1")[1];
    let drive = format!(
        r##"
        const STEPS = {steps}, ROOM = "#/room/message/{stated}/{NINE}";
        await live(); await answered();
        const is = function(ids, asks, led, what){{
          same([rows().map(idOf), rowOf("q-1").kids[1].textContent, leads(rowOf("q-1"))], [ids, asks, led], what); }};
        is(["q-1", LAST], "wait?", [], "asked"); const last = rowOf(LAST);
        await again(STEPS[0]); is(["q-1", LAST], "wait longer?", [], "stated again");
        await again(STEPS[1]); is(["q-1", LAST, "a-1"], "wait longer?", ["#/messages/a-1"], "answered");
        await again(STEPS[2]); is(["q-1", LAST, "a-1", "a-2"], "wait longer?", ["#/messages/a-2", "#/messages/a-1"], "answered anew");
        const answer = rowOf("a-1");
        await again(STEPS[3]); is(["q-1", LAST, "a-1", "a-2"], "wait longer?", ["#/messages/a-2", "#/messages/a-1", ROOM], "heard in a meeting");
        same([rowOf(LAST) === last, rowOf("a-1") === answer], [true, true], "no other row is drawn anew");
        slide({at}); same(await answered(), [URL + "{then}"], "the moment is asked for");
        is(["q-1", LAST], "wait?", [], "as it was first asked, and open");
        "##,
        steps = json!(steps),
    );
    let last = json_at(&served, &format!("{MESSAGES}{then}"))["messages"][1]["id"].clone();
    let drive = format!("const LAST = {last}; {drive}");
    let claim = "a question changes its row";
    let drive = over_the_messages(&opens, &drive);
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// WHOSE EACH QUESTION IS (spec 241) IS IN ITS ROW, as others hand it over and answer it: given one an agent asked
/// and one asked at a terminal, the first is the orchestrator's and the second the owner's since then. Handed over
/// by the built `rigger emit`, after an "I don't know" that moves nothing, the first is the owner's since that; the
/// handing over is a row of its own, with its reason, told apart from that "I don't know", and the two rows lead to
/// each other. Answered, the second is nobody's. Each earlier moment reads as it stood then.
#[test]
fn a_question_says_whose_it_is_and_a_handing_over_to_the_owner_is_a_row_with_its_reason() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let whose = ["r-1", &*clone, &*host, "docs"];
    seed_on_the_run(root, started(whose));
    let (docs, agent) = ([(ORCHESTRATOR, "docs")], handed(whose, "u1/implementer#0"));
    emit_as(root, &agent, &asking_about("q-1", NINE));
    emit_as(root, &docs, &asking_about("q-2", NINE));
    emit_as(root, &docs, &not_knowing("a-1", "q-1"));
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let at = |id: &str| places_of(root, id)[0];
    let since = |id: &str| json!(recorded_at(root, id));
    // Each question of `rows`: its id, the answers given to it, its handings over and since when it is the owner's.
    let questions = |rows: &Value| -> Vec<Value> {
        let rows = rows.as_array().unwrap().iter();
        let asks = rows.filter(|row| row.get("question").is_some());
        let keys = ["answers", "handed_over", "the_owners_since"];
        asks.map(|row| json!([row["id"], keys.map(|key| &row["question"][key])]))
            .collect()
    };
    let opens = answers_at(&served, &[""]);
    let first = json!(["q-1", [["a-1"], [], null]]);
    let second = json!(["q-2", [[], [], since("q-2")]]);
    let raised = [first, second];
    assert_eq!(questions(&opens[MESSAGES]["messages"]), raised, "asked");

    let (by_a_1, because) = (at("a-1"), "only he\n<b>knows</b>");
    let hands = named(handing_over("h-1", "q-1", because), "lead");
    emit_as(root, &docs, &hands);
    let after = |place: u64| format!("?after={place}");
    let handed_over = answers_at(&served, &[&after(by_a_1)]);
    let row = &handed_over[format!("{MESSAGES}{}", after(by_a_1))];
    let now = json!(["q-1", [["a-1"], ["h-1"], since("h-1")]]);
    let changed = questions(&row["changed"]);
    assert_eq!(changed, std::slice::from_ref(&now), "handed over");
    let own = &row["messages"][0];
    assert_eq!(
        json!([own["id"], own["from"], own["by"], own["answer"]]),
        json!(["h-1", "terminal", "lead",
            {"question": "q-1", "says": null, "for_the_owner": because}])
    );
    let by_h_1 = at("h-1");
    emit_as(root, &docs, &answering("a-2", "q-2", "go on"));
    let answered = answers_at(&served, &[&after(by_h_1)]);
    let all = json_at(&served, MESSAGES)["messages"].take();
    let settled = json!(["q-2", [["a-2"], [], null]]);
    assert_eq!(questions(&all), [now.clone(), settled], "answered");
    for (place, stood) in [(by_a_1, raised.clone()), (by_h_1, [now, raised[1].clone()])] {
        let then = json_at(&served, &format!("{MESSAGES}?at={place}"));
        assert_eq!(questions(&then["messages"]), stood, "at {place}");
    }

    let drive = format!(
        r##"
        await live(); await answered();
        const hints = function(id){{ return rowOf(id).kids.filter(function(k){{ return k.className === "hint"; }}).map(function(k){{ return k.textContent; }}); }};
        const head = function(id){{ return rowOf(id).kids[0].kids.map(function(k){{ return k.textContent; }}); }};
        const [asked, typed] = [hints("q-1"), hints("q-2")], SINCE = when({since});
        same([asked[0] === typed[0], asked[1] === typed[1], typed.length], [true, false, 2], "both are open, and whose each is reads apart");
        await again({handed_over});
        same([hints("q-1")[0] === asked[0], hints("q-1")[1] === asked[1], hints("q-1")[1].includes(SINCE)], [true, false, true], "the owner's, since when");
        same([hints("q-2"), leads(rowOf("q-1")), leads(rowOf("h-1"))], [typed, ["#/messages/h-1", "#/messages/a-1"], ["#/messages/q-1"]], "each leads to the other");
        same([head("h-1")[0], rowOf("h-1").kids[1].textContent], ["lead", {because}], "who handed it over, and why");
        await again({answered});
        same([head("h-1")[1] === head("a-1")[1], head("a-1")[1] === head("a-2")[1]], [false, true], "it reads as no answer");
        same(hints("h-1")[0] === hints("a-1")[0], false, "nor says that it is one");
        same(hints("q-2").filter(function(says){{ return says === typed[1]; }}), [], "a settled one is nobody's");
        "##,
        since = since("h-1"),
        because = json!(because),
    );
    let drive = over_the_messages(&opens, &drive);
    let claim = "a question says whose it is in its row";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// A WORD OF THE OWNER'S THAT ANSWERS IS ONE ROW (spec 241), with the view open: given two questions an agent
/// asked, when a line he typed is passed on by the built `rigger say` for the first, an "I don't know" for the
/// second and a word that answers nothing, each is counted once and is one row, his, with who passed it on; the
/// first question reads as answered by it and the second as open, his answer among those given. In the view the
/// first two read as answers, as the third does not, and each and its question lead to each other.
#[test]
fn a_word_of_the_owners_that_answers_is_one_row_that_its_question_leads_to() {
    let dir = temp_rigger_project();
    let (root, host) = (dir.path(), HostsRecord::new());
    init_event_log(root);
    let whose = ["r-1", &*clone_at(root).0, &*this_host(), "docs"];
    seed_on_the_run(root, started(whose));
    let asks = ["q-1", "q-2"].map(|id| asking_about(id, NINE));
    for asks in &asks {
        emit_as(root, &handed(whose, "u1/implementer#0"), asks);
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let opens = answers_at(&served, &[""]);
    let last = places_of(root, "q-2")[0];
    let passes_on = |text: &str, answers: &[&str]| -> String {
        host.writes("s-1", &[typed_now(text, text)]);
        let args = [&["say", "--json", "--owner"], answers].concat();
        let printed = run_rigger_envs_ok(root, &args, &host.hands("s-1"));
        let said: Value = serde_json::from_str(&printed).unwrap();
        said["id"].as_str().unwrap().to_string()
    };
    let ids = [
        passes_on("go <b>on</b>", &["--answers", "q-1"]),
        passes_on("I don't know", &["--answers", "q-2"]),
        passes_on("a word to all", &[]),
    ];

    let row = |n: usize, stands: Option<&str>| {
        let agent = json!({"run": "r-1", "role": "implementer", "piece": "u1"});
        question(
            &asks[n],
            ("implementer", agent),
            (&[&ids[n]], stands),
            json!({}),
        )
    };
    let questions = [row(0, Some(&ids[0])), row(1, None)];
    let his = ["go <b>on</b>", "I don't know", "a word to all"]
        .map(|text| json!([text, "owner", null, []]));
    let rows = [&questions[..], &his[..]].concat();
    assert_eq!(asked(root, &served, ""), all_of(json!(rows)));
    let since = format!("?after={last}");
    assert_eq!(
        asked(root, &served, &since),
        json!({"held": 5, "older": 2, "newer": 0, "missing": null, "messages": his,
            "changed": questions})
    );

    let drive = format!(
        r##"
        await live(); await answered();
        const [HIS, UNKNOWN, WORD] = {ids};
        same([rows().map(idOf), leads(rowOf("q-1"))], [["q-1", "q-2"], []], "premise: two open questions");
        await again({since});
        same(rows().map(idOf), ["q-1", "q-2", HIS, UNKNOWN, WORD], "a row each");
        same(["q-1", "q-2", HIS, UNKNOWN, WORD].map(function(id){{ return leads(rowOf(id)); }}),
          [["#/messages/" + HIS], ["#/messages/" + UNKNOWN], ["#/messages/q-1"], ["#/messages/q-2"], []], "each leads to the other");
        const head = function(id){{ return rowOf(id).kids[0].kids.map(function(k){{ return k.textContent; }}); }};
        same([HIS, UNKNOWN, WORD].map(function(id){{ return [head(id)[0], rowOf(id).kids[1].textContent]; }}),
          [["the owner", "go <b>on</b>"], ["the owner", "I don't know"], ["the owner", "a word to all"]], "his words");
        same([HIS, UNKNOWN, WORD].filter(function(id){{ return !head(id)[1].includes("engine"); }}), [], "who passed each on");
        same([HIS, UNKNOWN, WORD].map(function(id){{ return head(id)[1].startsWith("answer"); }}), [true, true, false], "an answer reads apart");
        const state = function(id){{ return rowOf(id).kids.find(function(k){{ return k.className === "hint"; }}).textContent; }};
        same(state("q-1") === state("q-2"), false, "one is answered, and one is open");
        links(rowOf("q-1"))[1].click(); await settle(); reached(HIS, "his answer");
        "##,
        ids = json!(ids),
        since = answers_at(&served, &[&since]),
    );
    let drive = over_the_messages(&opens, &drive);
    let claim = "a word of the owner's that answers is one row";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// ONE LINE OF THE OWNER'S THAT ANSWERS SEVERAL QUESTIONS is told in the room once for each asked there, and is a row
/// of the messages each time it was passed on (spec 241): given three questions, two about the spec of a meeting
/// under way and one about another spec, when the line he typed is passed on plainly, then for each question, the
/// last once the meeting has ended, then the room tells neither the plain word nor the answer about another spec,
/// the first answer, and the last once a turn is asked for again, each at the place, under the id and in the words
/// the messages have it; by each earlier moment it tells what it told then. Each row of an answer told there names
/// that meeting, as a message that stands in one does, and the others name none.
#[test]
fn a_line_of_the_owners_that_answers_several_questions_stands_in_the_room_where_it_answers_its_own()
{
    let dir = temp_rigger_project();
    let (root, host) = (dir.path(), HostsRecord::new());
    init_event_log(root);
    let turn = |attempt: u32, words: &str| {
        seed_turn(root, critics(NINE, "00000000000000aa", attempt), words);
    };
    turn(0, REMARK);
    for (id, spec) in [("q-1", NINE), ("q-2", TEN), ("q-3", NINE)] {
        emit_as(root, &[(ORCHESTRATOR, "docs")], &asking_about(id, spec));
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    host.writes("s-1", &[typed_now("row-1", "go on")]);
    let passes_on = |answers: &[&str]| -> Value {
        let args = [&["say", "--json", "--owner"], answers].concat();
        let printed = run_rigger_envs_ok(root, &args, &host.hands("s-1"));
        serde_json::from_str::<Value>(&printed).unwrap()["id"].take()
    };
    let in_the_room = |at: &str| -> Vec<Value> {
        let room = json_at(&served, &format!("{ROOM}?spec={NINE}{at}"));
        let entries = room["meeting"]["entries"].as_array().unwrap().iter();
        let told = entries.filter(|entry| entry["kind"] == "answer" || entry["kind"] == "message");
        told.map(|entry| {
            let of = &entry["answers"];
            let [question, says] = ["question", "says"].map(|key| &of[key]);
            json!([entry["at"], entry["id"], entry["by"], question, says])
        })
        .collect()
    };

    let plain = passes_on(&[]);
    assert!(in_the_room("").is_empty(), "a plain word is not told");
    let first = passes_on(&["--answers", "q-1"]);
    let other = passes_on(&["--answers", "q-2"]);
    turn(1, NOTHING);
    let ended = json_at(&served, &format!("{ROOM}?spec={NINE}"));
    assert_eq!(ended["meeting"]["stands"], "settled", "premise");
    let late = passes_on(&["--answers", "q-3"]);

    let rows_now = || json_at(&served, MESSAGES)["messages"].take();
    let rows = rows_now();
    let his = rows.as_array().unwrap()[3..].iter();
    let his: Vec<Value> = his
        .map(|row| json!([row["id"], row["from"], row["text"], row["answers"]]))
        .collect();
    let row = |id: &Value, answers: Option<&str>| json!([id, "owner", "go on", answers]);
    let expected = [
        row(&plain, None),
        row(&first, Some("q-1")),
        row(&other, Some("q-2")),
        row(&late, Some("q-3")),
    ];
    assert_eq!(his, expected, "a row each time it was passed on");

    let place = |n: usize| rows[n]["place"].as_u64().unwrap();
    let told = [(4, &first, "q-1"), (6, &late, "q-3")]
        .map(|(n, id, question)| json!([place(n), id, "the owner", question, "go on"]));
    assert_eq!(in_the_room(""), told[..1], "the meeting has ended");
    turn(2, REMARK);
    assert_eq!(in_the_room(""), told, "a turn was asked for again");
    for (n, by_then) in [(3, 0), (4, 1), (5, 1), (6, 1)] {
        let at = format!("&at={}", place(n));
        assert_eq!(in_the_room(&at), told[..by_then], "the room by row {n}");
    }

    let rows = rows_now();
    let meetings = [3, 4, 5, 6].map(|n| rows[n]["meetings"].clone());
    let (its, none) = (json!([NINE]), json!([]));
    assert_eq!(
        meetings,
        [none.clone(), its.clone(), none, its],
        "each leads to the meeting it is told in"
    );
}

/// WHOSE A QUESTION IS READS THE SAME IN THE ROOM AND IN THE MESSAGES (spec 241), whatever is recorded on it: given
/// one an agent asked in a meeting, handed over, stated again at a terminal and handed over again with an "I don't
/// know" between, both read it as the owner's since the first handing over, as `rigger owed` does, on each of its
/// statements, and give both reasons. Answered once the meeting has ended, it is nobody's in either, with each
/// handing over still told apart from the answer; and by each earlier moment both read it as it then stood.
#[test]
fn a_question_handed_over_twice_is_the_owners_since_the_first_in_the_room_and_in_the_messages() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let whose = ["r-1", &*clone_at(root).0, &*this_host(), "docs"];
    seed_on_the_run(root, started(whose));
    let turn = |attempt: u32, words: &str| {
        seed_turn(root, critics(NINE, "00000000000000aa", attempt), words);
    };
    turn(0, REMARK);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let docs = [(ORCHESTRATOR, "docs")];
    let asks = asking_about("q-1", NINE);
    let at_the_terminal = |payload: Value| emit_as(root, &docs, &payload);
    // Whose the question is in the room, on each of its statements, and the reasons it gives for handing it over.
    let in_the_room = |at: &str| -> Value {
        let room = json_at(&served, &format!("{ROOM}?spec={NINE}{at}"));
        let entries = room["meeting"]["entries"].as_array().unwrap();
        let of = |kind: &'static str| entries.iter().filter(move |entry| entry["kind"] == kind);
        let whose =
            of("question").map(|entry| json!([entry["is_open"], entry["the_owners_since"]]));
        let why = of("answer").map(|entry| &entry["answers"]["for_the_owner"]);
        let why = why.filter(|why| !why.is_null());
        json!([whose.collect::<Vec<_>>(), why.collect::<Vec<_>>()])
    };
    // The same in the messages, where its one row stands for its `statements`.
    let in_the_messages = |at: &str, statements: usize| -> Value {
        let answer = json_at(&served, &format!("{MESSAGES}?{at}"));
        let rows = answer["messages"].as_array().unwrap();
        let of = &rows.iter().find(|row| row["id"] == "q-1").unwrap()["question"];
        let whose = json!([of["stands"].is_null(), of["the_owners_since"]]);
        let why = of["handed_over"].as_array().unwrap().iter().map(|id| {
            let row = rows.iter().find(|row| row["id"] == *id).unwrap();
            &row["answer"]["for_the_owner"]
        });
        json!([vec![whose; statements], why.collect::<Vec<_>>()])
    };
    let mut stood: Vec<(String, usize, Value)> = Vec::new();
    let mut reads = |case: &str, statements: usize, whose: Value, why: &[&str]| {
        let expected = json!([vec![whose; statements], why]);
        assert_eq!(in_the_room(""), expected, "{case}, in the room");
        assert_eq!(in_the_messages("", statements), expected, "{case}");
        let last = read_run_events(root).last().unwrap().position;
        stood.push((format!("&at={last}"), statements, expected));
    };

    emit_as(root, &handed(whose, "u1/implementer#0"), &asks);
    reads("asked", 1, json!([true, null]), &[]);
    at_the_terminal(handing_over("h-1", "q-1", "only he knows"));
    let since = recorded_at(root, "h-1");
    let his = json!([true, since]);
    reads("handed over", 1, his.clone(), &["only he knows"]);
    // The next records are each of a later second than the first handing over.
    while utc(SystemTime::now()) <= since {
        std::thread::sleep(Duration::from_millis(50));
    }
    at_the_terminal(asks.clone());
    at_the_terminal(named(not_knowing("a-1", "q-1"), "sam"));
    reads("stated again", 2, his.clone(), &["only he knows"]);
    at_the_terminal(handing_over("h-2", "q-1", "it costs him"));
    assert_ne!(recorded_at(root, "h-2"), since, "premise: a later time");
    let both = ["only he knows", "it costs him"];
    reads("handed over again", 2, his, &both);
    let owed = run_rigger_ok(root, &["owed"]);
    for part in [&*since, both[0], both[1]] {
        assert!(owed.contains(part), "rigger owed says {part}: {owed}");
    }

    turn(1, NOTHING);
    let ended = json_at(&served, &format!("{ROOM}?spec={NINE}"));
    assert_eq!(ended["meeting"]["stands"], "settled", "premise");
    at_the_terminal(answering("a-2", "q-1", "go on"));
    reads("answered after the end", 2, json!([false, null]), &both);
    for (at, statements, expected) in &stood {
        assert_eq!(in_the_room(at), *expected, "the room{at}");
        let messages = in_the_messages(at, *statements);
        assert_eq!(messages, *expected, "the messages{at}");
    }
}

/// A READER AT THE LAST STAYS THERE AS A ROW ABOVE IT GROWS: given a question above the last message, when it is
/// stated again and when a meeting on its spec begins, neither of which adds a row, a reader at the last is
/// brought back to it each time, and one further up is not moved and is told of nothing more.
#[test]
fn a_question_that_grows_above_the_last_message_takes_no_reader_from_it() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let docs = [(ORCHESTRATOR, "docs")];
    emit_as(root, &docs, &asking_about("q-1", NINE));
    say_with(root, &docs, &[], &[], "last");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let opens = answers_at(&served, &[""]);
    let since = || answers_at(&served, &[&after(root, "last")]);
    let asks = &asking_about("q-1", NINE)["question"];
    emit_as(root, &docs, &raising("q-1", "wait longer?", asks));
    let stated_again = since();
    let turn = SeatTurn {
        spec: NINE,
        hash: "00000000000000aa",
        seats: &["critic"],
        seat: "critic",
        attempt: 0,
    };
    seed_turn(root, turn, REMARK);
    let heard = since();
    for is_at_the_last in [true, false] {
        let drive = format!(
            r##"
            await answered();
            for (const step of [{stated_again}, {heard}]) {{
              const stood = JSON.stringify(texts(rowOf("q-1"))), last = rows()[1];
              if (!{is_at_the_last}) further();
              broughtIntoView = null; await again(step);
              same([JSON.stringify(texts(rowOf("q-1"))) !== stood, rows()[1] === last], [true, true], "premise: the question alone is drawn anew");
              same([broughtIntoView === ({is_at_the_last} ? last : null), told()], [true, false], "the reader is where they were");
            }}
            "##
        );
        let drive = over_the_messages(&opens, &drive);
        let claim = format!("a question grows above a reader at the last: {is_at_the_last}");
        drive_page("#/messages", "UTC", true, &drive, &claim);
    }
}

/// A QUESTION AND ITS ANSWER ON TWO PAGES: given a question, 200 messages and an answer to it, each of the two is
/// counted and takes a row of a page of 200 as a message does, from either side; and a page after the question holds
/// it as its answer left it, though that answer is past the page's end. In the view the newest page lacks the
/// question, so another answer to it joins and draws nothing else anew; the answer's link then asks for the
/// question's own page, where its row names both, and the link to the one that stands asks for that one's.
#[test]
fn a_question_and_its_answer_on_two_pages_are_counted_and_lead_to_each_other() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let docs = [(ORCHESTRATOR, "docs")];
    let asks = asking_about("q-1", NINE);
    emit_as(root, &docs, &asks);
    said_in_turn(root, 200);
    emit_as(root, &docs, &answering("a-1", "q-1", "wait"));
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    let [asked_at, answered_at] = ["q-1", "a-1"].map(|id| places_of(root, id)[0]);
    let place = |n: usize| place_of(root, &format!("message {n}"));
    let stood = |answers: &[&str], stands| {
        question(&asks, ("docs", Value::Null), (answers, stands), json!({}))
    };
    let (open, settled) = (stood(&[], None), stood(&["a-1"], Some("a-1")));
    // The rows of the record from the nth to the last of them, the question being the first and its answer the 202nd.
    let rows = |question: &Value, first: usize, last: usize| -> Vec<Value> {
        let row = |n: usize| match n {
            1 => question.clone(),
            202 => answer("a-1", "docs", "q-1", json!("wait")),
            n => json!([format!("message {}", n - 1), "orchestrator", null, []]),
        };
        (first..=last).map(row).collect()
    };
    let at = place(200);
    // (what is asked, the rows held, the first and the last answered, those changed)
    let pages = [
        (String::new(), 202, (3, 202), vec![]),
        (format!("?before={}", place(2)), 202, (1, 2), vec![]),
        (
            format!("?after={asked_at}"),
            202,
            (2, 201),
            vec![settled.clone()],
        ),
        ("?id=q-1".to_string(), 202, (1, 1), vec![]),
        ("?id=a-1".to_string(), 202, (3, 202), vec![]),
        (format!("?at={at}"), 201, (2, 201), vec![]),
        (
            format!("?before={}&at={at}", place(200)),
            201,
            (1, 200),
            vec![],
        ),
    ];
    for (query, held, (first, last), changed) in pages {
        let question = if held == 202 { &settled } else { &open };
        assert_eq!(
            asked(root, &served, &query),
            json!({"held": held, "older": first - 1, "newer": held - last, "missing": null,
                "messages": rows(question, first, last), "changed": changed}),
            "{query}"
        );
    }

    let opens = answers_at(&served, &[""]);
    emit_as(root, &docs, &answering("a-2", "q-1", "go on"));
    let since = answers_at(
        &served,
        &[&format!("?after={answered_at}"), "?id=q-1", "?id=a-2"],
    );
    let drive = format!(
        r##"
        await answered(); const opening = rows();
        same([opening.length, rowOf("q-1"), counted()], [200, undefined, [200, 202, 2, 0]], "the question is further back");
        await again({since});
        same([rows().length, opening.every(function(li, n){{ return li === rows()[n]; }}), idOf(rows()[200]), counted()],
          [201, true, "a-2", [201, 203, 2, 0]], "another answer joins, and nothing else is drawn");
        links(rowOf("a-1"))[1].click(); same(await answered(), [URL + "?id=q-1"], "the question is asked for");
        reached("q-1", "and reached");
        same([rows().length, counted(), leads(rowOf("q-1"))], [1, [1, 203, 0, 202], ["#/messages/a-2", "#/messages/a-1"]], "in its own page");
        links(rowOf("q-1"))[1].click(); same(await answered(), [URL + "?id=a-2"], "the answer that stands is asked for");
        reached("a-2", "and reached");
        "##
    );
    let drive = over_the_messages(&opens, &drive);
    let claim = "a question and its answer on two pages lead to each other";
    drive_page("#/messages", "UTC", true, &drive, claim);
}

/// WHO ASKED AND WHO ANSWERED IS WHO THE CONFERENCE ROOM NAMES: given questions of an agent, of a person named, of
/// nobody named at an orchestrator's terminal and of a record that says nothing of whose it is, asked in a
/// meeting, and an answer of each of the last three, both views name the same one at the same place for each.
#[test]
fn a_question_and_an_answer_name_who_the_room_names() {
    let dir = temp_rigger_project();
    let root = dir.path();
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let whose = ["r-1", &*clone, &*host, "docs"];
    seed_on_the_run(root, started(whose));
    let turn = SeatTurn {
        spec: NINE,
        hash: "00000000000000aa",
        seats: &["critic"],
        seat: "critic",
        attempt: 0,
    };
    seed_turn(root, turn, REMARK);
    let (docs, agent) = ([(ORCHESTRATOR, "docs")], handed(whose, "u1/implementer#0"));
    emit_as(root, &agent, &asking_about("q-1", NINE));
    emit_as(root, &docs, &named(asking_about("q-2", NINE), "byran"));
    emit_as(root, &docs, &asking_about("q-3", NINE));
    seed_on_the_run(root, decision(asking_about("q-4", NINE)));
    emit_as(
        root,
        &docs,
        &named(answering("a-1", "q-1", "wait"), "byran"),
    );
    emit_as(root, &docs, &answering("a-2", "q-2", "wait"));
    seed_on_the_run(root, decision(answering("a-3", "q-3", "wait")));

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let rows = json_at(&served, MESSAGES)["messages"].take();
    let in_the_messages: Vec<Value> = (rows.as_array().unwrap().iter())
        .map(|row| json!([row["place"], row["id"], row["by"]]))
        .collect();
    let room = json_at(&served, &format!("{ROOM}?spec={NINE}"));
    let in_the_room: Vec<Value> = (room["meeting"]["entries"].as_array().unwrap().iter())
        .filter(|entry| entry["kind"] == "question" || entry["kind"] == "answer")
        .map(|entry| json!([entry["at"], entry["id"], entry["by"]]))
        .collect();
    let named = [
        ("q-1", Some("implementer")),
        ("q-2", Some("byran")),
        ("q-3", Some("docs")),
        ("q-4", None),
        ("a-1", Some("byran")),
        ("a-2", Some("docs")),
        ("a-3", None),
    ];
    let named = named.map(|(id, by)| json!([places_of(root, id)[0], id, by]));
    assert_eq!(in_the_messages, named, "the messages");
    assert_eq!(in_the_room, named, "the room");
}
