//! Periphery tests for the feed of an open run (spec 301): everything the run recorded, in order,
//! one line each. The built binary's dash is asked for the feed over a real project, before and
//! after `rigger reset --runs` moved the earlier run's checks and plan to the episode archive, with
//! that archive gone or unreadable, and over a run it drove itself; the two routes are proven to
//! read that run alone; and the served page's own script is run under node, over the stand-in
//! browser of `console_page`, for what a person reads, how the feed goes on as they go down, how it
//! narrows and how it follows the record.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::{
    current_run_id_of, read_run_events, recorded_progress, rigger_file, run_on_arms,
    run_rigger_envs, run_rigger_ok, seed_run_events, temp_project, write_scaffold, ISOLATED_WORKER,
};
use common::fixtures::{
    at, commit_definitions, ev, ev_at, temp_git_project_with_commit, unreadable_archive,
    NOT_A_DATABASE, NOT_A_DATABASE_BYTES,
};
use common::product_binary::rigger_bin;
use common::served::{body_of, get_raw_reading_run, http_probe, split_response};
use rigger::dash::FeedView;
use rigger::eventstore::{Event, Position};
use rigger::progress::AgentProgress;
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::list::Archive;
use rigger::run::opened::feed::{whole, LINES, SAID};
use rigger::run::opened::OpenedRun;
use serde_json::{json, Value};

/// The route the page asks for a part of the feed, and the one it asks for a record's whole words.
const FEED: &str = "/api/console/run/feed";
const WORDS: &str = "/api/console/run/feed/words";

/// Two runs, the earlier with records of each kind `rigger reset --runs` moves and keeps, and one
/// that does not decode.
const SEED: [(&str, &str); 9] = [
    ("RunStarted", r#"{"run":"r1","spec":"specs/1-a.md"}"#),
    ("DagRecorded", r#"{"units":["u1"]}"#),
    ("UnitStarted", r#"{"id":"u1"}"#),
    ("GateVerdict", r#"{"gate":"fmt","evidence":"FAIL"}"#),
    (
        "DecisionMade",
        r#"{"summary":"Keep é & <b>both</b>","by":"Mia"}"#,
    ),
    ("LessonLearned", "{"),
    ("RunHeld", r#"{"cause":"operator","by":"operator"}"#),
    ("RunStarted", r#"{"run":"r2","spec":"specs/2-b.md"}"#),
    ("DagRecorded", r#"{"units":["u2"]}"#),
];

/// What a line of a served feed says, its position and its time aside.
fn said(feed: &Value) -> Vec<Value> {
    let line = |line: &Value| {
        assert!(line["position"].as_u64().is_some_and(|p| p > 0), "{line}");
        assert!(
            line["at"].as_u64().is_some_and(|t| t > 1_700_000_000),
            "{line}"
        );
        json!([
            line["kind"],
            line["piece"],
            line["by"],
            line["said"],
            line["cut"]
        ])
    };
    feed["lines"].as_array().unwrap().iter().map(line).collect()
}

/// GIVEN a project of two runs, WHEN its dash is asked for the feed of each before `rigger reset
/// --runs`, after it, with the archive it wrote gone, and with that file no database, THEN the
/// earlier run's feed is every record of it in order while the log or its archive holds them, and
/// what the log holds beside the state of the archive otherwise; and the latest run's is the same
/// throughout.
#[test]
fn the_built_dash_answers_the_feed_of_a_run_from_its_log_and_its_archive() {
    let project = temp_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    seed_run_events(root, &SEED);
    let archive = rigger_file(root, EPISODE_ARCHIVE);
    let whole = [
        json!([
            "RunStarted",
            "the run",
            "rigger",
            "specs/1-a.md run: r1",
            true
        ]),
        json!(["DagRecorded", "the run", "rigger", "u1", false]),
        json!(["UnitStarted", "u1", "rigger", "id: u1", false]),
        json!(["GateVerdict", "not recorded", "rigger", "fmt FAIL", true]),
        json!([
            "DecisionMade",
            "the run",
            "Mia",
            "Keep é & <b>both</b> by: Mia",
            true
        ]),
        json!([
            "LessonLearned",
            "not recorded",
            "not recorded",
            "this record could not be read",
            false
        ]),
        json!([
            "RunHeld",
            "the run",
            "operator",
            "operator by: operator",
            true
        ]),
    ];
    let kept = [0, 2, 4, 5].map(|at: usize| whole[at].clone());
    let latest = [
        json!([
            "RunStarted",
            "the run",
            "rigger",
            "specs/2-b.md run: r2",
            true
        ]),
        json!(["DagRecorded", "the run", "rigger", "u2", false]),
    ];
    let reads = |state_of: Value, earlier: &[Value], when: &str| {
        let (_dash, served) = dash_over(root, state.path());
        for (id, last, lines) in [("r1", false, earlier), ("r2", true, &latest[..])] {
            let feed = json_at(&served, &format!("{FEED}?id={id}"));
            assert_eq!(said(&feed), lines, "{when}: {id}");
            assert_eq!(
                json!([feed["latest"], feed["archive"], feed["more"]]),
                json!([last, state_of, false]),
                "{when}: {id}"
            );
        }
    };

    let absent = json!({"state": "absent"});
    reads(absent.clone(), &whole, "before the move");
    let envs = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
    let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &envs);
    assert!(ok && archive.is_file(), "the reset moves: {out}\n{err}");
    reads(json!({"state": "read"}), &whole, "after the move");

    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(rigger_file(root, &format!("{EPISODE_ARCHIVE}{suffix}")));
    }
    reads(absent, &kept, "gone");
    std::fs::write(&archive, NOT_A_DATABASE_BYTES).unwrap();
    let reason = unreadable_archive(archive.canonicalize().unwrap().display(), NOT_A_DATABASE);
    reads(
        json!({"state": "unreadable", "reason": reason}),
        &kept,
        "unreadable",
    );
}

/// GIVEN a run of more records than one answer holds, WHEN the built dash is asked for its feed part
/// after part, THEN each answer goes on from the last line of the one before; and narrowed, the
/// first answer holds a line far past the first part. A record's whole words are answered by its
/// position, and none by a position the run has no record at.
#[test]
fn the_built_dash_answers_a_long_feed_in_parts_and_narrows_the_whole_of_it() {
    let project = temp_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let started = [("RunStarted", r#"{"run":"r1"}"#)];
    let statuses = vec![("UnitStatus", r#"{"id":"u1","status":"green"}"#); LINES];
    let last = [("DecisionMade", r#"{"summary":"Só & <i>one</i>\nmore"}"#)];
    seed_run_events(root, &[&started[..], &statuses, &last].concat());
    let (_dash, served) = dash_over(root, state.path());

    let first = json_at(&served, &format!("{FEED}?id=r1"));
    let lines = first["lines"].as_array().unwrap();
    assert_eq!((lines.len(), &first["more"]), (LINES, &json!(true)));
    let after = &lines[LINES - 1]["position"];
    let next = json_at(&served, &format!("{FEED}?id=r1&after={after}"));
    let end = json!([
        "DecisionMade",
        "the run",
        "not recorded",
        "Só & <i>one</i> more",
        true
    ]);
    let green = json!(["UnitStatus", "u1", "rigger", "green id: u1", true]);
    assert_eq!(said(&next), [green, end.clone()]);
    assert_eq!(next["more"], json!(false));

    let narrowed = json_at(&served, &format!("{FEED}?id=r1&text=S%C3%93%20%26"));
    assert_eq!(
        (said(&narrowed), &narrowed["more"]),
        (vec![end], &json!(false))
    );
    let position = &narrowed["lines"][0]["position"];
    let words = json_at(&served, &format!("{WORDS}?id=r1&at={position}"));
    assert_eq!(words, json!("Só & <i>one</i>\nmore"));
    for at in ["&at=999999", "&at=x", ""] {
        let none = json_at(&served, &format!("{WORDS}?id=r1{at}"));
        assert_eq!(none, Value::Null, "{at:?}");
    }
}

/// One piece whose agent, once reviewed by `judge`, lands it past the check `ok`, and whose check
/// `late` fails once no piece is left to work on.
const REVIEWED_WORKFLOW: &str = r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
  late: { run: "false", kind: deferred }
stages:
  solo:
    agent: worker
    gates: [ok, late]
    on_pass: merge
    review:
      adjudicator: judge
"#;

/// THE FEED READS WHAT A RUN ITSELF RECORDS: GIVEN a run the built binary drove over a git project,
/// whose agent recorded a decision and a progress line, whose piece landed and whose last check
/// failed, and which an operator then held and released, WHEN the built dash is asked for its feed,
/// THEN each record on the log is a line of it, in order, naming the piece or the run and the agent,
/// the operator or rigger; a lesson told outside any session names nobody; and it narrows to words of
/// those records, a prompt's included, and holds no progress line.
#[test]
fn the_feed_of_a_run_rigger_drove_names_who_recorded_each_line() {
    let project = temp_git_project_with_commit();
    let root = project.path();
    let judge = "---\nid: judge\nmodel: sonnet\ntools: [Read]\n---\nAdjudicate it.\n";
    let agents = [("worker", ISOLATED_WORKER), ("judge", judge)];
    write_scaffold(root, &agents, REVIEWED_WORKFLOW);
    commit_definitions(root);
    let rigger = rigger_bin();
    let rigger = rigger.display();
    let arms = format!(
        r#"  *"Do the unit."*)
    echo "pub fn work() {{}}" >> work.rs
    "{rigger}" emit DecisionMade '{{"id":"d1","summary":"Work alone"}}' >&2 || exit 1
    "{rigger}" progress "$RIGGER_SPAWN" "reading the plan" >&2 || exit 1
    ;;
  *"Adjudicate it."*)
    echo '{{"verdict":"approve"}}'
    ;;
"#
    );
    let scratch = common::default_scratch_root(root);
    // What the run exits with is its failed last check's to say, and not the feed's.
    let (out, err, _, _fake) = run_on_arms(root, &["run"], &scratch, &arms);
    run_rigger_ok(root, &["hold", "--reason", "lunch"]);
    run_rigger_ok(root, &["release"]);
    run_rigger_ok(
        root,
        &[
            "emit",
            "LessonLearned",
            r#"{"id":"l1","summary":"Eat","about":["work.rs"]}"#,
        ],
    );

    let run = current_run_id_of(root).expect("the run has an id");
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let narrowed = |text: &str| {
        let feed = json_at(&served, &format!("{FEED}?id={run}&text={text}"));
        assert_eq!(feed["more"], json!(false), "{text}");
        let line = |line: Value| json!([line[0], line[1], line[2]]);
        said(&feed).into_iter().map(line).collect::<Vec<_>>()
    };

    let lines = narrowed("");
    let kinds: Vec<&str> = lines.iter().map(|l| l[0].as_str().unwrap()).collect();
    let log = read_run_events(root);
    let recorded: Vec<&str> = log.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(kinds, recorded, "a line for each record: {out}\n{err}");
    let mut named: Vec<Value> = Vec::new();
    for line in lines {
        if !named.contains(&line) {
            named.push(line);
        }
    }
    let expected = [
        json!(["RunStarted", "the run", "rigger"]),
        json!(["DagRecorded", "the run", "rigger"]),
        json!(["UnitStarted", "solo", "rigger"]),
        json!(["SpawnRequested", "solo", "rigger"]),
        json!(["DecisionMade", "solo", "implementer"]),
        json!(["SpawnResult", "solo", "implementer"]),
        json!(["UnitStatus", "solo", "rigger"]),
        json!(["GateVerdict", "solo", "rigger"]),
        json!(["SpawnResult", "solo", "adjudicator"]),
        json!(["FileTouched", "not recorded", "rigger"]),
        json!(["UnitIntegrated", "solo", "rigger"]),
        json!(["GateVerdict", "the run", "rigger"]),
        json!(["GateDemoted", "the run", "rigger"]),
        json!(["LessonLearned", "the run", "rigger"]),
        json!(["DeferredGateFailed", "the run", "rigger"]),
        json!(["RunHeld", "the run", "operator"]),
        json!(["RunReleased", "the run", "operator"]),
        json!(["LessonLearned", "the run", "not recorded"]),
    ];
    assert_eq!(named, expected, "each named as its writer left it");

    let progress = recorded_progress::<AgentProgress>(root);
    assert!(
        progress.iter().any(|p| p.activity == "reading the plan"),
        "the agent's progress is on record: {progress:?}"
    );
    // (the text typed, the lines that hold it)
    let texts = [
        ("reading%20the%20plan", vec![]),
        ("do%20the%20unit.", vec![expected[3].clone()]),
        ("LUNCH", vec![expected[15].clone()]),
        ("eat%20about", vec![expected[17].clone()]),
    ];
    for (text, held) in texts {
        assert_eq!(narrowed(text), held, "{text}");
    }
}

/// THE FEED IS ASKED FOR BY ITSELF: each of its two routes answers from the opened run's provider
/// alone, handed the decoded id. No run is a 404 and a read that fails a 500 carrying its reason.
#[test]
fn the_feeds_routes_read_that_run_alone() {
    let run = || a_run(3, Archive::Absent, false);
    let part = |after, text| json!(FeedView::of(&run(), after, text));
    // (the target, what it answers)
    let answers = [
        (format!("{FEED}?id=r%201"), part(None, "")),
        (format!("{FEED}?id=r%201&after=10"), part(Some(10), "")),
        (format!("{FEED}?id=r%201&after=x"), part(None, "")),
        (format!("{FEED}?id=r%201&text=n%202"), part(None, "n 2")),
        (format!("{WORDS}?id=r%201&at=20"), json!(whole(&run(), 20))),
    ];
    for (target, answer) in answers {
        let raw = get_raw_reading_run(&target, move |id| {
            assert_eq!(id, "r 1");
            Ok(Some(run()))
        });
        let (headers, body) = split_response(&raw);
        assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"), "{target}");
        let body: Value = serde_json::from_slice(body).unwrap();
        assert_eq!(body, answer, "{target}");
    }
    let lengths = [part(None, ""), part(Some(10), ""), part(None, "n 2")]
        .map(|part| part["lines"].as_array().unwrap().len());
    assert_eq!(lengths, [3, 2, 1], "the parts asked for differ");

    let refusals = [
        (
            Ok(None),
            "HTTP/1.1 404 Not Found",
            "dash: no run of this project has that id",
        ),
        (
            Err("the log is no log".to_string()),
            "HTTP/1.1 500 Internal Server Error",
            "dash: reading the store failed: the log is no log",
        ),
    ];
    for (read, status, said) in refusals {
        for route in [FEED, WORDS] {
            let read = read.clone();
            let raw = get_raw_reading_run(&format!("{route}?id=r"), move |_| read.clone());
            let (headers, body) = split_response(&raw);
            assert_eq!(
                (headers.lines().next(), std::str::from_utf8(body).unwrap()),
                (Some(status), said),
                "{route}"
            );
        }
    }
}

/// 23:30 on 1 January 2026 UTC in Unix seconds, the next day in Tokyo: the time of every record of
/// these tests' runs.
const WHEN: u64 = 1_767_310_200;

/// `events` as a run, at positions 10, 20, ... and at [`WHEN`].
fn run_of(events: Vec<Event>, archive: Archive, latest: bool) -> OpenedRun {
    let place = |(i, mut e): (usize, Event)| {
        e.position = 10 * (i as Position + 1);
        e.valid_from = at(WHEN);
        e
    };
    OpenedRun {
        events: events.into_iter().enumerate().map(place).collect(),
        archive,
        latest,
    }
}

/// A run of `records` decisions, the nth summed up as `n <n>`.
fn a_run(records: usize, archive: Archive, latest: bool) -> OpenedRun {
    let decision = |n| ev_at(0, "DecisionMade", json!({"summary": format!("n {n}")}));
    run_of((1..=records).map(decision).collect(), archive, latest)
}

/// The answer the page is handed for the feed of the latest run of `records` decisions, past `after`
/// and narrowed to `text`.
fn part_of(records: usize, after: Option<Position>, text: &str) -> Value {
    json!(FeedView::of(
        &a_run(records, Archive::Read, true),
        after,
        text
    ))
}

/// `drive` with what these tests read and do of the page: `asks`, what each request for the feed
/// adds to the run's id; `answer`, which answers the last of them; `ns`, the words of the lines
/// shown, `null` while the feed is not; `type`, which types in its box; and `down`, which scrolls the
/// Briefing until `left` pixels are below a view of 500.
fn over_a_feed(drive: &str) -> String {
    format!(
        r#"
        const feeds = function(){{ return askedRun.filter(function(a){{ return a.url.split("?")[0] === "{FEED}"; }}); }};
        const asks = function(){{ return feeds().map(function(a){{ return a.url.slice("{FEED}?id=".length); }}); }};
        const answer = async function(ok, body, status){{ const a = feeds(); a[a.length - 1](ok, body, status); await settle(); }};
        const ns = function(){{ return el("openFeed").hidden ? null : rows("feedLines").map(function(r){{ return r[4][0]; }}); }};
        const count = function(from, to){{ const all = []; for (let n = from; n <= to; n++) all.push("n " + n); return all; }};
        const type = async function(text){{ el("feedText").value = text; el("feedText").fire("input"); await settle(); }};
        const down = async function(left){{
          const view = document.querySelector('section.view[data-view="brief"]');
          view.scrollTop = 2000; view.clientHeight = 500; view.scrollHeight = 2500 + left;
          view.fire("scroll"); await settle(); }};
        {drive}
        "#
    )
}

/// WHAT A PERSON READS IN A FEED, opened from its address alone in two zones: a line for each record
/// with its time in the reader's own zone, its kind, its piece, who recorded it and its words, as
/// text; and what the feed leaves out, in words.
#[test]
fn an_open_run_shows_its_feed_line_by_line() {
    let run = run_of(
        vec![
            ev("RunStarted", "{}"),
            ev_at(0, "UnitStarted", json!({"id": "<i>u</i>"})),
            ev_at(
                0,
                "DecisionMade",
                json!({"summary": "a <b>\nb", "by": "Mia"}),
            ),
        ],
        Archive::Read,
        true,
    );
    let drive = over_a_feed(&format!(
        r#"
        const when = new Date({WHEN} * 1000).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ }});
        await settle();
        same([asks(), ns()], [["r1"], null], "asked for by the run's id, and nothing shown yet");
        await answer(true, {});
        same(rows("feedLines"), [
          [[when], ["RunStarted"], ["the run"], ["rigger"], [""]],
          [[when], ["UnitStarted"], ["<i>u</i>"], ["rigger"], ["id: <i>u</i>"]],
          [[when], ["DecisionMade"], ["the run"], ["Mia"], ["a <b> b by: Mia", "show it whole"]],
        ], "the lines");
        same([el("feedTable").hidden, el("feedMore").hidden, note("feedNone")], [false, true, null], "nothing more");
        same(el("feedOut").textContent, "Everything the run recorded, in order. Left out: the agents' progress lines and the code index entries rigger derives.", "what is left out");
        "#,
        json!(FeedView::of(&run, None, ""))
    ));
    for tz in ["Asia/Tokyo", "America/New_York"] {
        drive_page(
            "#/brief/r1",
            tz,
            true,
            &drive,
            &format!("the feed as {tz} reads it"),
        );
    }
}

/// GOING DOWN A LONG FEED: the page asks for the next part once less than a view of it is left
/// below, and not before; each part joins at the end with the lines above it untouched; the button at
/// the end asks too; and at the end of the feed nothing more is asked for.
#[test]
fn the_feed_goes_on_as_the_reader_goes_down() {
    let (one, two) = (10 * LINES, 20 * LINES);
    let after = |after: usize| part_of(2 * LINES + 1, Some(after as Position), "");
    let drive = over_a_feed(&format!(
        r#"
        await settle(); await answer(true, {first});
        same([ns(), asks(), el("feedMore").hidden], [count(1, {LINES}), ["r1"], false], "a bounded part");
        push("UnitStarted"); await down(501);
        same(asks(), ["r1"], "with more than a view below, neither a scroll nor a record asks");
        const above = el("feedLines").kids.slice();
        await down(500); await down(500);
        same(asks(), ["r1", "r1&after={one}"], "with a view below the next part is asked for, once");
        await down(501);
        await answer(true, {second});
        same(ns(), count(1, 2 * {LINES}), "it joins at the end");
        same(above.every(function(row, n){{ return el("feedLines").kids[n] === row; }}), true, "and what stood above stands");
        same(asks().length, 2, "no part is asked for that the reader has not come to");
        await down(10); await answer(false, "why");
        same([ns().length, note("feedNone"), el("feedTable").hidden], [2 * {LINES}, "The feed could not be read: why", false], "a part that fails says so below the lines");
        el("feedMore").click(); await settle();
        same(asks().slice(2), ["r1&after={two}", "r1&after={two}"], "the button asks again");
        await answer(true, {third});
        same([ns().length, el("feedMore").hidden, note("feedNone")], [2 * {LINES} + 1, true, null], "the end");
        await down(0);
        same(asks().length, 4, "past which nothing is asked for");
        "#,
        first = part_of(2 * LINES + 1, None, ""),
        second = after(one),
        third = after(two),
    ));
    drive_page(
        "#/brief/r1",
        "UTC",
        true,
        &drive,
        "the feed goes on as the reader goes down",
    );
}

/// NARROWING asks for the lines that hold what is typed over the whole feed, one request at a time;
/// an answer for what is typed no longer is dropped; the next part is asked for narrowed too; no line
/// that holds it is said in words; and the box emptied, the whole feed is back.
#[test]
fn typing_narrows_the_whole_feed() {
    let drive = over_a_feed(&format!(
        r#"
        await settle(); await answer(true, {all});
        await type("n"); await type("n 1&"); await type("n 1");
        same(asks().slice(1), ["r1&text=n"], "one request under way");
        await answer(true, {all});
        same(ns(), count(1, {LINES}), "the answer for what was typed first changes nothing");
        same(asks().slice(2), ["r1&text=n%201"], "what is typed now is asked for, once");
        await answer(true, {ones});
        same([ns().slice(0, 3), el("feedMore").hidden], [["n 1", "n 10", "n 11"], false], "only the lines that hold it");
        await down(0);
        same(asks().slice(3), ["r1&after={last}&text=n%201"], "and the next part of them");
        await answer(true, {rest});
        same([ns().length, ns().slice(-1), el("feedMore").hidden], [{total}, ["n 199"], true], "to the last");

        await down(501); await type("<b>");
        await answer(true, {none});
        same([ns(), el("feedTable").hidden, note("feedNone")], [[], true, 'No line holds "<b>" in its kind, its piece, who recorded it or its words.'], "none holds it");
        await type("");
        same(asks().slice(-1), ["r1"], "the box emptied"); await answer(true, {all});
        same([ns(), el("feedTable").hidden, note("feedNone")], [count(1, {LINES}), false, null], "the whole feed is back");

        await type("n 2"); await type("n 3"); await answer(false, "why");
        same([ns().length, note("feedNone"), asks().slice(-1)], [{LINES}, null, ["r1&text=n%203"]], "nor does a failure for what was typed first");
        await answer(false, "why");
        same([ns(), note("feedNone")], [[], "The feed could not be read: why"], "no line stands under a text it was not narrowed to");
        "#,
        all = part_of(199, None, ""),
        ones = part_of(199, None, "n 1"),
        last = 10 * ones_at(LINES),
        rest = part_of(199, Some(10 * ones_at(LINES) as Position), "n 1"),
        total = ones_among(199),
        none = part_of(199, None, "<b>"),
    ));
    drive_page("#/brief/r1", "UTC", true, &drive, "typing narrows the feed");
}

/// How many of the numbers 1 to `n` begin with 1.
fn ones_among(n: usize) -> usize {
    (1..=n).filter(|n| n.to_string().starts_with('1')).count()
}

/// The `nth` number that begins with 1.
fn ones_at(nth: usize) -> usize {
    (1..)
        .filter(|n: &usize| n.to_string().starts_with('1'))
        .nth(nth - 1)
        .unwrap()
}

/// THE FEED FOLLOWS THE RECORD: with its end shown, an event of any type the page is told of asks for
/// what is past the last line, which joins there, narrowed as the reader has it, while what is shown,
/// a line read whole too, stays as it is; and behind another view nothing is asked for.
#[test]
fn a_feed_shown_to_its_end_gains_what_is_recorded() {
    let drive = over_a_feed(&format!(
        r##"
        await settle(); await answer(true, {two});
        same(asks(), ["r1", "r1&after=20"], "asked for once more when the stream is open"); await answer(true, {none_yet});
        const above = el("feedLines").kids.slice();
        above[0].kids[4].kids[0].textContent = "read whole";
        let n = 2;
        for (const type of ["UnitStatus", "RunHeld", "a type of its own"]) {{
          push(type); await settle(); n += 1;
          same(asks().slice(n - 1), ["r1&after=20"], type + " asks for what follows"); await answer(true, {none_yet});
        }}
        push("DecisionMade"); await settle(); await answer(true, {third});
        same(ns(), ["read whole", "n 2", "n 3"], "a new line joins at the end");
        same([el("feedLines").kids[0] === above[0], el("feedLines").kids[1] === above[1]], [true, true], "and nothing moves");
        push("DecisionMade"); await settle(); same(asks().slice(-1), ["r1&after=30"], "the next is past it"); await answer(true, {none_yet});

        await type("n 3"); await answer(true, {narrowed});
        push("UnitStatus"); await settle();
        same(asks().slice(-1), ["r1&after=30&text=n%203"], "narrowed as it is"); await answer(true, {none_yet});
        n = asks().length;
        tab("plan"); push("DecisionMade"); await settle(); same(asks().length, n, "nothing behind another view");
        location.hash = "#/brief/r1"; await settle();
        same([asks().slice(n), ns()], [["r1&after=30&text=n%203"], ["n 3"]], "shown again it goes on where it stood");
        "##,
        two = part_of(2, None, ""),
        none_yet = part_of(2, Some(20), ""),
        third = part_of(3, Some(20), ""),
        narrowed = part_of(3, None, "n 3"),
    ));
    drive_page(
        "#/brief/r1",
        "UTC",
        true,
        &drive,
        "the feed follows the record",
    );
}

/// A RECORD'S WHOLE WORDS are read in their place: asked for by its position when the reader asks,
/// shown as text, and put away again; and why they could not be read stands there too.
#[test]
fn a_line_cut_to_fit_is_read_whole_in_its_place() {
    let words = format!("{}\n<b>end</b>", "a".repeat(SAID));
    let run = run_of(
        vec![
            ev("RunStarted", "{}"),
            ev_at(0, "DecisionMade", json!({"summary": words})),
        ],
        Archive::Read,
        true,
    );
    let drive = over_a_feed(&format!(
        r#"
        const CUT = "a".repeat({SAID}) + "\u2026", WORDS = {words};
        const cell = function(){{ return el("feedLines").kids[1].kids[4]; }};
        const reads = function(){{ return askedRun.filter(function(a){{ return a.url.split("?")[0] === "{WORDS}"; }}); }};
        const says = function(){{ return texts(cell()).concat(cell().kids[1].getAttribute("aria-expanded")); }};
        const click = async function(){{ cell().kids[1].click(); await settle(); }};
        await settle(); await answer(true, {feed});
        same([says(), reads().length], [[CUT, "show it whole", "false"], 0], "cut, and not asked for");
        const steps = [
          [[true, WORDS], WORDS],
          [[false, "<i>why</i>"], "It could not be read whole: <i>why</i>"],
          [[false, "gone", 404], "It could not be read whole: gone"],
          [[true, null], "It is no longer on record."],
        ];
        for (const [given, whole] of steps) {{
          await click();
          same(says(), [CUT, "show it whole", "false"], "it stands while it is asked for");
          const asked = reads(); same(asked[asked.length - 1].url, "{WORDS}?id=r1&at=20", "by its position");
          asked[asked.length - 1].apply(null, given); await settle();
          same(says(), [whole, "show less", "true"], "answered " + JSON.stringify(given));
          await click(); same(says(), [CUT, "show it whole", "false"], "and put away");
        }}
        same(reads().length, steps.length, "asked for only when it is opened");
        "#,
        words = json!(words),
        feed = json!(FeedView::of(&run, None, "")),
    ));
    drive_page(
        "#/brief/r1",
        "UTC",
        true,
        &drive,
        "a line is read whole in its place",
    );
}

/// IN THE PLACE OF THE FEED: one that could not be read says so there with why, while the heading
/// shows; and a run the project does not have shows no feed and says nothing of one. The next answer
/// takes its place.
#[test]
fn a_feed_that_cannot_be_read_says_so_in_its_own_place() {
    let drive = over_a_feed(&format!(
        r#"
        const place = function(){{ return [ns(), note("feedNone")]; }};
        const heading = askedRun.find(function(a){{ return a.url === "/api/console/run?id=r1"; }});
        await settle();
        const steps = [
          [[false, "dash: <b>why</b>"], [[], "The feed could not be read: dash: <b>why</b>"]],
          [[true, {two}], [["n 1", "n 2"], null]],
          [[false, "no run", 404], [null, null]],
          [[true, {two}], [["n 1", "n 2"], null]],
        ];
        for (const [given, says] of steps) {{
          await answer.apply(null, given); same(place(), says, "answered " + JSON.stringify(given));
          push("UnitStarted"); await settle();
        }}
        same(failures("brief"), [], "and the view itself did not fail");
        heading(false, "no heading"); await settle();
        same([el("openHeading").kids[0].textContent, ns()], ["The run could not be read: no heading", ["n 1", "n 2"]], "the feed shows while the heading fails");
        "#,
        two = part_of(2, None, ""),
    ));
    drive_page(
        "#/brief/r1",
        "UTC",
        true,
        &drive,
        "the feed says why it is not shown",
    );
}

/// ANOTHER RUN OPENED takes the feed's place at once: nothing of the first run or of what was typed
/// stands, an answer about it that comes late is dropped, and the second run's is asked for from its
/// start. Going back to the lists asks for no feed.
#[test]
fn a_feed_gives_way_to_that_of_another_run() {
    let drive = over_a_feed(&format!(
        r##"
        await settle(); await answer(true, {two});
        await type("n 1");
        location.hash = "#/brief/r%252F2"; await settle();
        same([ns(), el("feedText").value], [null, ""], "nothing of the first run stands");
        const n = asks().length;
        await answer(true, {two});
        same([ns(), asks().slice(n)], [null, ["r%252F2"]], "its late answer is dropped and the second run asked for");
        await answer(true, {three}); same(ns(), count(1, 3), "whose feed it is");
        el("openBack").click(); await settle();
        same([ns(), asks().length], [null, n + 1], "back at the lists there is none");
        "##,
        two = part_of(2, None, ""),
        three = part_of(3, None, ""),
    ));
    drive_page(
        "#/brief/r1",
        "UTC",
        false,
        &drive,
        "a feed gives way to another run's",
    );
}

/// THE SAME RUN LEFT AND OPENED AGAIN while more of its feed is asked for: what that request brings,
/// a part or a failure, is dropped, and the feed is read from its start.
#[test]
fn a_run_opened_again_shows_its_feed_from_the_start() {
    // (what is under way, how it comes to be, what it asks for, its answer, the first part, its last line)
    let rows = [
        (
            "a later part",
            "await down(500);",
            10 * LINES,
            part_of(2 * LINES + 1, Some(10 * LINES as Position), ""),
            part_of(2 * LINES + 1, None, ""),
            LINES,
        ),
        (
            "a check past the shown end",
            r#"push("UnitStarted"); await settle();"#,
            20,
            part_of(3, Some(20), ""),
            part_of(2, None, ""),
            2,
        ),
    ];
    for (under_way, comes, after, part, first, last) in rows {
        for late in [format!("true, {part}"), r#"false, "why""#.to_string()] {
            let drive = over_a_feed(&format!(
                r##"
                await settle(); await answer(true, {first});
                {comes}
                same(asks(), ["r1", "r1&after={after}"], "it is under way");
                el("openBack").click(); await settle();
                location.hash = "#/brief/r1"; await settle();
                await answer({late});
                same([ns(), asks().slice(2)], [null, ["r1"]], "its answer is dropped and the feed asked for from its start");
                await answer(true, {first});
                same([ns(), note("feedNone")], [count(1, {last}), null], "which is what is shown");
                "##,
            ));
            drive_page("#/brief/r1", "UTC", true, &drive, under_way);
        }
    }
}

/// WHAT STANDS OF THE ARCHIVE is said beside an earlier run's feed, whose checks, holds and plan are
/// kept there, and never beside the latest run's.
#[test]
fn an_earlier_runs_feed_says_what_stands_of_the_archive() {
    let gone = format!("The archive of earlier runs' checks, holds and plans ({EPISODE_ARCHIVE}, beside the event log) is not there, so this shows what the log holds.");
    let broken =
        "The archive of earlier runs' checks, holds and plans could not be read: <b>why</b>";
    let unreadable = || Archive::Unreadable {
        reason: "<b>why</b>".to_string(),
    };
    // (the archive, whether the run is the latest, what is said beside its feed)
    let cases = [
        (Archive::Read, false, Value::Null),
        (Archive::Absent, false, json!(gone)),
        (unreadable(), false, json!(broken)),
        (Archive::Absent, true, Value::Null),
        (unreadable(), true, Value::Null),
    ];
    for (archive, latest, said) in cases {
        let claim = format!("latest {latest}, archive {archive:?}");
        let feed = json!(FeedView::of(&a_run(1, archive, latest), None, ""));
        let drive = over_a_feed(&format!(
            r#"await settle(); await answer(true, {feed}); same([ns(), note("feedArchive")], [["n 1"], {said}], "the feed");"#
        ));
        drive_page("#/brief/r1", "UTC", true, &drive, &claim);
    }
}

/// WHAT A PERSON READS OF THE BUILT DASH'S OWN ANSWERS: the feed of a run of the project, whole and
/// narrowed to text its words hold.
#[test]
fn the_briefing_reads_the_built_dashs_own_feed() {
    let project = temp_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    seed_run_events(root, &SEED);
    let (_dash, served) = dash_over(root, state.path());
    let body = |query: &str| {
        let answer =
            http_probe(&served, &format!("{FEED}?id=r1{query}")).expect("the dash answers");
        body_of(&answer).to_string()
    };
    let drive = over_a_feed(&format!(
        r#"
        const read = function(){{ return rows("feedLines").map(function(r){{ return r.slice(1).map(function(c){{ return c[0]; }}); }}); }};
        await settle(); await answer(true, {whole});
        same(read().length, 7, "every record of the run");
        await type("É & <B>"); same(asks().slice(-1), ["r1{narrow}"], "narrowed");
        await answer(true, {narrowed});
        same(read(), [["DecisionMade", "the run", "Mia", "Keep é & <b>both</b> by: Mia"]], "to the one line that holds it");
        "#,
        whole = body(""),
        narrow = "&text=%C3%89%20%26%20%3CB%3E",
        narrowed = body("&text=%C3%89%20%26%20%3CB%3E"),
    ));
    drive_page(
        "#/brief/r1",
        "UTC",
        false,
        &drive,
        "the page reads the built dash's feed",
    );
}
