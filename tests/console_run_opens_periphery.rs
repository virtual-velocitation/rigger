//! Periphery tests for spec 301: a run is opened by its address, `#/brief/<run id>`. The built
//! binary's dash is asked for one run by its id over a real project, before and after `rigger reset
//! --runs` moved the earlier runs' plans to the episode archive, with that archive gone or
//! unreadable, and for ids no run of the project has; the route is proven to read that run alone;
//! and the served page's own script is run under node, over the stand-in browser of
//! `console_page`, for what a person reads in the place of the Briefing's two lists, how they come
//! back, and when the page asks.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::{
    append_run_events, rigger_file, run_rigger_envs, seed_run_events, start_run, temp_project,
    temp_rigger_project,
};
use common::fixtures::{
    at, ev_at, positions_of, run_started, unreadable_archive, ReadCountingStore, NOT_A_DATABASE,
    NOT_A_DATABASE_BYTES,
};
use common::served::{body_of, get_raw_reading_run, header_value, http_probe, split_response};
use rigger::conductor::STREAM;
use rigger::dash::OpenedRunView;
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Direction, EventStore};
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::list::{Archive, RUN_LIST_TYPES};
use rigger::run::opened::{find_run, OpenedRun};
use rigger::run::TYPE_RUN_STARTED;
use serde_json::{json, Value};

/// The route the page asks for the heading of a run, the run named by `id`.
const RUN: &str = "/api/console/run";

/// Three runs, oldest first, the second under an id that must be encoded to stand in a request:
/// each with a recorded plan, which `rigger reset --runs` moves for every run but the last.
const SEED: [(&str, &str); 11] = [
    (TYPE_RUN_STARTED, r#"{"run":"r1","spec":"specs/1-a.md"}"#),
    ("DagRecorded", r#"{"units":["u1","u2"]}"#),
    ("UnitStarted", r#"{"id":"u1"}"#),
    ("UnitIntegrated", r#"{"id":"u1"}"#),
    (
        TYPE_RUN_STARTED,
        r#"{"run":"r 2/é&id=r1","criteria":["b","c"]}"#,
    ),
    ("DagRecorded", r#"{"units":["u3"]}"#),
    ("UnitStarted", r#"{"id":"u3"}"#),
    ("UnitIntegrated", r#"{"id":"u3"}"#),
    (TYPE_RUN_STARTED, r#"{"run":"r3","spec":"specs/3-c.md"}"#),
    ("DagRecorded", r#"{"units":["u4","u5","u6"]}"#),
    ("UnitStarted", r#"{"id":"u4"}"#),
];

/// Each run of [`SEED`], latest first, as a request names it.
const IDS: [&str; 3] = ["r3", "r%202%2F%C3%A9%26id%3Dr1", "r1"];

/// The status line and the body the dash at `served` answers `target` with.
fn answered(served: &str, target: &str) -> (String, String) {
    let answer = http_probe(served, target).expect("the dash answers");
    let status = answer.lines().next().unwrap_or_default().to_string();
    (status, body_of(&answer).to_string())
}

/// GIVEN a project of three runs, WHEN its dash is asked for each by its id before `rigger reset
/// --runs`, after it, with the archive it wrote gone, and with that file no database, THEN each
/// answer is that run's own row of the list of runs, with whether the run is the latest and, beside an
/// earlier one, the state of the archive; and no read makes an archive.
#[test]
fn the_built_dash_answers_one_run_by_its_id_as_the_list_reads_it() {
    let project = temp_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    seed_run_events(root, &SEED);
    let archive = rigger_file(root, EPISODE_ARCHIVE);
    let counted =
        |landed, planned| json!({"kind": "counted", "landed": landed, "planned": planned});
    let without = |kind: &str| {
        [
            counted(0, 3),
            json!({"kind": kind, "landed": 1}),
            json!({"kind": kind, "landed": 1}),
        ]
    };
    let whole = [counted(0, 3), counted(1, 1), counted(1, 2)];
    // What the dash says of each run, latest first: its count, once each is its row of the list.
    let opened = |state_of: Value, when: &str| -> [Value; 3] {
        let (_dash, served) = dash_over(root, state.path());
        let list = json_at(&served, "/api/console/runs");
        [0, 1, 2].map(|at| {
            let answer = json_at(&served, &format!("{RUN}?id={}", IDS[at]));
            let row = list["runs"][at].clone();
            let count = row["count"].clone();
            let read = json!({"state": "read"});
            let state_of = if at == 0 { &read } else { &state_of };
            let run = json!({"latest": at == 0, "archive": state_of, "runs": [row]});
            assert_eq!(answer, run, "{when}: {}", IDS[at]);
            count
        })
    };

    let absent = json!({"state": "absent"});
    assert_eq!(opened(absent.clone(), "before the move"), whole);
    assert!(!archive.exists(), "the read makes no archive");

    let envs = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
    let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &envs);
    assert!(ok && archive.is_file(), "the reset moves: {out}\n{err}");
    assert_eq!(opened(json!({"state": "read"}), "after the move"), whole);

    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(rigger_file(root, &format!("{EPISODE_ARCHIVE}{suffix}")));
    }
    assert_eq!(opened(absent, "gone"), without("plan-not-recorded"));
    assert!(!archive.exists(), "the read makes no archive");

    std::fs::write(&archive, NOT_A_DATABASE_BYTES).unwrap();
    let reason = unreadable_archive(archive.canonicalize().unwrap().display(), NOT_A_DATABASE);
    assert_eq!(
        opened(
            json!({"state": "unreadable", "reason": reason}),
            "unreadable"
        ),
        without("plan-unreadable")
    );
}

/// GIVEN a project with no log, then with a run beside another project's, WHEN its dash is asked for
/// an id no run of it has, THEN it answers 404 and makes no log, whatever the id: another project's
/// run, the start of a run's id, an empty one and none. GIVEN the store cannot be read, THEN the
/// answer is a 500 carrying why, never a 404.
#[test]
fn a_running_dash_tells_an_id_no_run_has_from_a_store_it_cannot_read() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let log = rigger_file(root, "events.db");
    let (_dash, served) = dash_over(root, state.path());
    let no_run = (
        "HTTP/1.1 404 Not Found".to_string(),
        "dash: no run of this project has that id".to_string(),
    );
    assert_eq!(answered(&served, &format!("{RUN}?id=r1")), no_run, "no log");
    assert!(!log.exists(), "the read makes no log");

    start_run(root, "r1", "specs/1-a.md");
    let backend = Store::open(log.to_str().unwrap()).unwrap();
    let another = [(
        TYPE_RUN_STARTED,
        r#"{"run":"x1","spec":"specs/another.md"}"#,
    )];
    append_run_events(&Namespaced::new(&backend, "another"), &another);
    drop(backend);
    for query in ["?id=x1", "?id=r", "?id=", ""] {
        assert_eq!(
            answered(&served, &format!("{RUN}{query}")),
            no_run,
            "{query:?}"
        );
    }
    let run = json_at(&served, &format!("{RUN}?id=r1"));
    assert_eq!(
        (&run["latest"], &run["runs"][0]["set_out"]["spec"]),
        (&json!(true), &json!("specs/1-a.md")),
        "another project's later run is none of this one's"
    );

    std::fs::write(rigger_file(root, "store.conn"), "nonsense").unwrap();
    let (status, body) = answered(&served, &format!("{RUN}?id=r1"));
    assert_eq!(status, "HTTP/1.1 500 Internal Server Error");
    let (runs_status, runs_body) = answered(&served, "/api/console/runs");
    assert_eq!(
        (status, body),
        (runs_status, runs_body),
        "the list's own words"
    );
}

/// A RUN STARTED DURING A LOOK is not there yet for that look: the run looked for is as it stood when
/// the look began, the latest still, and the one just started is found by the next look.
#[test]
fn a_run_started_during_a_look_is_found_by_the_next_look_alone() {
    let own = vec![1, 2, 3, 4];
    // (the id looked for as `late` starts, what the look finds, what the next one does)
    let cases = [
        ("r1", Some((own.clone(), true)), Some((own, false))),
        ("late", None, Some((vec![5], true))),
    ];
    for (id, during, next) in cases {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("events.db").to_str().unwrap()).unwrap();
        append_run_events(&store, &SEED[..4]);
        let look = |through: &dyn EventStore| {
            let place = find_run(through, STREAM, id, |_, _| false).unwrap()?;
            let run = place.read(through, STREAM).unwrap();
            Some((positions_of(&run), place.latest))
        };
        let racing = ReadCountingStore::new(&store);
        let racing = racing.interleaving(0, STREAM, vec![run_started("late", &[])]);
        assert_eq!(look(&racing), during, "{id}, as another run starts");
        assert_eq!(look(&store), next, "{id}, once it has");
    }
}

/// A RUN OPENS FROM A LOG ON A SERVER, whose positions leave gaps and which refuses a read from a
/// position no record holds: each run of [`SEED`], the latest too, is read as exactly the records
/// the log holds of it, its start among them. It needs a container runtime, and is skipped with a
/// notice where there is none.
#[test]
fn a_run_opens_from_a_server_log_whose_positions_leave_gaps() {
    common::fixtures::with_kurrentdb(|conn| {
        let backend = rigger::eventstore::kurrentdb::Store::open(conn).unwrap();
        let store = Namespaced::new(&backend, "p");
        append_run_events(&store, &SEED);
        let log = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let positions = positions_of(&log);
        assert!(
            positions.windows(2).all(|pair| pair[1] - pair[0] > 1),
            "the server leaves gaps: {positions:?}"
        );
        // (the id, its records among the log's, whether it is the latest)
        let cases = [
            ("r1", 0..4, false),
            ("r 2/é&id=r1", 4..8, false),
            ("r3", 8..11, true),
        ];
        for (id, own, latest) in cases {
            let place = find_run(&store, STREAM, id, |_, _| false).unwrap().unwrap();
            assert_eq!(place.latest, latest, "{id}");
            assert_eq!(place.read(&store, STREAM).unwrap(), log[own], "{id}");
        }
    });
}

/// AN OPEN RUN IS ASKED FOR BY ITSELF: its route answers from the opened run's provider, handed the
/// decoded id, with every other provider refusing to be asked. No run is a 404 and a read that
/// fails a 500 carrying its reason.
#[test]
fn the_run_route_reads_that_run_alone() {
    let raw = get_raw_reading_run(&format!("{RUN}?id={}", IDS[1]), |id| {
        assert_eq!(id, "r 2/é&id=r1");
        Ok(Some(a_run(SPEC, Archive::Absent, false)))
    });
    let (headers, body) = split_response(&raw);
    assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"));
    assert_eq!(
        header_value(headers, "Content-Type"),
        Some("application/json")
    );
    let answer: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(answer, answer_of(SPEC, Archive::Absent, false));
    let row = &answer["runs"][0];
    assert_eq!(
        json!([
            answer["latest"],
            answer["archive"],
            row["set_out"],
            row["started"],
            row["count"]
        ]),
        json!([
            false,
            {"state": "absent"},
            {"kind": "spec", "spec": "specs/<b>1</b>.md"},
            STARTED,
            {"kind": "counted", "landed": 1, "planned": 2},
        ])
    );

    // (what the read answers, the status line, the body)
    let cases = [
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
    for (read, status, said) in cases {
        let raw = get_raw_reading_run("/api/console/run?id=r", move |_| read.clone());
        let (headers, body) = split_response(&raw);
        assert_eq!(
            (headers.lines().next(), std::str::from_utf8(body).unwrap()),
            (Some(status), said)
        );
    }
}

/// The start of [`a_run`], in Unix seconds: 23:30 on 1 January 2026 UTC, the next day in Tokyo.
const STARTED: u64 = 1_767_310_200;

/// What a run of these tests started from, carrying markup the page shows as the text it is.
const SPEC: &str = r#"{"run":"r1","spec":"specs/<b>1</b>.md"}"#;

/// A run whose start's body is `start`, with one of its two planned pieces landed.
fn a_run(start: &str, archive: Archive, latest: bool) -> OpenedRun {
    let mut start = common::fixtures::ev(TYPE_RUN_STARTED, start);
    start.valid_from = at(STARTED);
    let events = vec![
        start,
        ev_at(0, "DagRecorded", json!({"units": ["a", "b"]})),
        ev_at(0, "UnitStarted", json!({"id": "a"})),
        ev_at(0, "UnitIntegrated", json!({"id": "a"})),
    ];
    OpenedRun {
        events,
        archive,
        latest,
    }
}

/// The answer the page is handed for [`a_run`].
fn answer_of(start: &str, archive: Archive, latest: bool) -> Value {
    json!(OpenedRunView::of(&a_run(start, archive, latest)))
}

/// `drive` with what these tests read of the page: `ONE` and `TWO`, the answers of two runs, and the
/// words of each; `headings`, the requests for a run's heading; `heading`, its texts; and `shows`,
/// which fails unless the Briefing shows its two lists (`null`) or, in their place, just `texts`.
fn over_a_run(drive: &str) -> String {
    let one = answer_of(SPEC, Archive::Read, true);
    let two = answer_of(r#"{"run":"r2","criteria":["x","y"]}"#, Archive::Read, false);
    format!(
        r#"
        const when = "Started " + new Date({STARTED} * 1000).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ }});
        const ONE = {one}, ONE_SAYS = ["specs/<b>1</b>.md", when, "1 of 2 landed"];
        const TWO = {two}, TWO_SAYS = ["spec not recorded", "x", "y", when, "1 of 2 landed"];
        const headings = function(){{ return askedRun.filter(function(a){{ return a.url.split("?")[0] === "{RUN}"; }}); }};
        const heading = function(){{ return el("openHeading").kids.flatMap(texts); }};
        const answer = async function(ok, body, status){{ const a = headings(); a[a.length - 1](ok, body, status); await settle(); }};
        const shows = function(texts, what){{
          same([el("lists").hidden, el("open").hidden, el("open").hidden ? null : heading()],
            [texts !== null, texts === null, texts], what); }};
        {drive}
        "#
    )
}

/// WHAT AN OPEN RUN IS HEADED BY, opened from its address alone in two zones: what it set out to do
/// as text, its start in the reader's own zone and its count, in the place of the two lists; and
/// the address still names it once the page has loaded.
#[test]
fn an_address_that_names_a_run_shows_it_in_the_place_of_the_two_lists() {
    // (the start's body, what the heading says the run set out to do)
    let starts = [
        (SPEC, json!(["specs/<b>1</b>.md"])),
        (
            r#"{"run":"r1","criteria":["the <i>first</i>","the second"]}"#,
            json!(["spec not recorded", "the <i>first</i>", "the second"]),
        ),
        (r#"{"run":"r1"}"#, json!(["not recorded"])),
    ];
    for (start, says) in starts {
        let drive = over_a_run(&format!(
            r##"
            await settle();
            shows([], "before the answer");
            same(headings().map(function(a){{ return a.url; }}), ["{RUN}?id=r1"], "the run is asked for by its id");
            await answer(true, {answer});
            shows({says}.concat([when, "1 of 2 landed"]), "the run");
            same(location.hash, "#/brief/r1", "and the address names it still");
            "##,
            answer = answer_of(start, Archive::Read, true),
        ));
        for tz in ["Asia/Tokyo", "America/New_York"] {
            let claim = format!("the run started by {start} is shown as {tz} reads it");
            drive_page("#/brief/r1", tz, true, &drive, &claim);
        }
    }
    let drive = over_a_run(&format!(
        r#"await settle(); same(headings()[0].url, "{RUN}?id=r%2F2%26", "the whole id, encoded");"#
    ));
    let claim = "an id with a slash in it is one id";
    drive_page("#/brief/r/2&", "UTC", true, &drive, claim);
}

/// THE WAY BACK AND THE WAY BETWEEN RUNS: the link shows the lists again and asks for them, the
/// address of another run shows that run, and the Briefing's tab leads to the lists too. With no
/// run open the page asks about none, and with one open it asks for neither list.
#[test]
fn a_run_gives_way_to_the_lists_and_to_another_run() {
    let drive = over_a_run(
        r##"
        const lists = function(){ return [asked.length, askedOwed.length]; };
        const answerLists = async function(){ asked[asked.length - 1](true, { archive: { state: "read" }, runs: [] });
          askedOwed[askedOwed.length - 1](true, { as_of: 0, bound: "b", questions: 0, obligations: [] }); await settle(); };
        await settle(); shows(null, "no run open");
        await answerLists(); await answerLists();
        same([askedRun.length, lists()], [0, [2, 2]], "and none asked about");
        push("UnitStarted"); await settle(); await answerLists();
        same([askedRun.length, lists()], [0, [3, 2]], "nor as records arrive");

        location.hash = "#/brief/r1"; await settle();
        shows([], "a run is opened"); await answer(true, ONE); shows(ONE_SAYS, "and read");
        ["UnitStarted", "DecisionMade"].forEach(push); await settle(); await answer(true, ONE);
        same(lists(), [3, 2], "the lists it stands in the place of are not asked for");

        location.hash = "#/brief/r2"; await settle();
        shows([], "nothing of the first run stands under the second's address");
        await answer(true, TWO); shows(TWO_SAYS, "the second run");

        el("openBack").click(); await settle();
        same(location.hash, "#/brief", "the way back"); shows(null, "leads to the lists");
        same(lists(), [4, 3], "which are asked for");
        await answerLists();

        location.hash = "#/brief/r2"; await settle(); shows([], "opened again it is read again");
        tab("brief"); await settle(); shows(null, "the tab leads to the lists as well");
        "##,
    );
    let claim = "a run gives way to the lists and to another run";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// AN ANSWER FOR A RUN NO LONGER OPEN is dropped, whether it is the run, that there is none or why
/// it could not be read; the run opened since is asked for once that answer is in, and closing the
/// run asks for nothing more.
#[test]
fn an_answer_about_a_run_that_is_no_longer_open_is_dropped() {
    for late in [
        "(true, ONE)",
        "(false, \"no run\", 404)",
        "(false, \"why\")",
    ] {
        let drive = over_a_run(&format!(
            r##"
            await settle();
            location.hash = "#/brief/r2"; await settle();
            same(headings().length, 1, "one request under way");
            await answer{late};
            shows([], "the first run's answer is dropped");
            same(headings().map(function(a){{ return a.url; }}), ["{RUN}?id=r1", "{RUN}?id=r2"], "and the second run asked for");
            await answer(true, TWO); shows(TWO_SAYS, "whose answer stands");

            push("UnitStarted"); location.hash = "#/brief"; await settle();
            await answer{late};
            shows(null, "the lists stand"); same(heading(), [], "with nothing of a run behind them");
            same(headings().length, 3, "and no run is asked for");
            "##
        ));
        let claim = format!("the late answer {late} is dropped");
        drive_page("#/brief/r1", "UTC", true, &drive, &claim);
    }
}

/// IN THE PLACE OF THE RUN: an address that names no run of the project says so, and a run that could
/// not be read says so with why, each as text, once, beside the way back; and the next answer
/// takes the words' place.
#[test]
fn an_address_that_names_no_run_or_one_that_cannot_be_read_says_so() {
    let drive = over_a_run(
        r##"
        await settle();
        const NONE = ["No run of this project has the id <i>x</i>."];
        const WHY = "dash: reading the store failed: <b>why</b>";
        // (the answer, what stands in the place of the lists)
        const steps = [
          [[false, "no run", 404], NONE],
          [[false, WHY], ["The run could not be read: " + WHY]],
          [[true, ONE], ONE_SAYS],
          [[false, "no run", 404], NONE],
        ];
        for (const [given, says] of steps) {
          await answer.apply(null, given); shows(says, "answered " + JSON.stringify(given));
          same([el("openAccount"), el("openStory"), el("openFeed")].map(function(e){ return e.kids.length; }), [0, 0, 0], "and said nowhere else");
          push("RunStarted"); await settle();
        }
        const a = headings(); a[a.length - 1].lost("Failed to fetch"); await settle();
        shows(["The run could not be read: Failed to fetch"], "the dash is gone");
        same(failures("brief"), [], "and the view itself did not fail");
        el("openBack").click(); await settle(); shows(null, "the way back leads to the lists");
        "##,
    );
    let claim = "the Briefing says why it shows no run";
    drive_page("#/brief/<i>x</i>", "UTC", true, &drive, claim);
}

/// WHAT STANDS OF THE ARCHIVE is said beside a run that may have its plan there, its clone's latest
/// or not.
#[test]
fn a_run_says_what_stands_of_an_archive_that_may_hold_more_of_it() {
    let unreadable = || Archive::Unreadable {
        reason: "why <b>not</b>".to_string(),
    };
    let gone = format!(
        "The archive of earlier runs' checks, holds and plans ({EPISODE_ARCHIVE}, beside the event log) is not there, so this shows what the log holds."
    );
    let broken =
        "The archive of earlier runs' checks, holds and plans could not be read: why <b>not</b>";
    // (the archive, whether the run is the latest, what is said beside it)
    let cases = [
        (Archive::Read, false, json!([])),
        (Archive::Absent, false, json!([gone])),
        (unreadable(), false, json!([broken])),
        (Archive::Read, true, json!([])),
        (Archive::Absent, true, json!([gone])),
        (unreadable(), true, json!([broken])),
    ];
    for (archive, latest, said) in cases {
        let claim = format!("latest {latest}, archive {archive:?}");
        let drive = over_a_run(&format!(
            r#"await settle(); await answer(true, {}); shows(ONE_SAYS.concat({said}), "the run");"#,
            answer_of(SPEC, archive, latest)
        ));
        drive_page("#/brief/r1", "UTC", true, &drive, &claim);
    }
}

/// THE HEADING'S COUNT of a run with no plan in the log says that an archive which could not be read
/// may hold it, and so does what is answered of the archive.
#[test]
fn a_count_waits_on_an_archive_that_cannot_be_read() {
    let unreadable = Archive::Unreadable {
        reason: "why".to_string(),
    };
    for (archive, kind) in [
        (unreadable, "plan-unreadable"),
        (Archive::Read, "plan-not-recorded"),
    ] {
        let mut run = a_run(SPEC, archive.clone(), true);
        run.events.truncate(1);
        let answer = json!(OpenedRunView::of(&run));
        assert_eq!(
            (&answer["runs"][0]["count"], &answer["archive"]),
            (&json!({"kind": kind, "landed": 0}), &json!(archive)),
            "{kind}"
        );
    }
}

/// WHEN THE PAGE ASKS ABOUT THE OPEN RUN: as it is opened, once the stream is open, on each event
/// that can change what it is headed by and on no other, and never behind another view; and the
/// run stands while it is asked for again.
#[test]
fn the_open_run_is_asked_for_again_as_records_that_can_change_it_arrive() {
    let drive = over_a_run(&format!(
        r##"
        same([headings().length, source], [1, null], "asked for before the stream is open");
        await settle(); await answer(true, ONE);
        same(headings().length, 2, "and once more when it is"); await answer(true, ONE);
        let n = 2;
        for (const type of {folds}) {{
          push(type); await settle(); n += 1;
          same(headings().length, n, type + " can change it"); shows(ONE_SAYS, "it stands meanwhile");
          await answer(true, ONE);
        }}
        ["UnitStatus", "GateVerdict", "DecisionMade", "RunHeld"].forEach(push); await settle();
        same(headings().length, n, "no other event asks");
        tab("plan"); {folds}.forEach(push); await settle();
        same(headings().length, n, "nor any behind another view");
        location.hash = "#/brief/r1"; await settle();
        same(headings().length, n + 1, "shown again it is asked for again"); shows(ONE_SAYS, "and stands meanwhile");
        "##,
        folds = json!(RUN_LIST_TYPES),
    ));
    let claim = "the open run follows the record";
    drive_page("#/brief/r1", "UTC", true, &drive, claim);
}

/// THE TIME SLIDER does not move an open run, which says so while the slider is back; and the way
/// back leads to the lists at the moment the slider is at.
#[test]
fn an_open_run_says_it_is_as_of_today_and_its_way_back_keeps_the_moment() {
    let drive = over_a_run(
        r##"
        const TODAY = "As of today: the time slider does not move this run.";
        const at = function(when, said, back){ same([note("openToday"), el("openBack").getAttribute("href")], [said, back], when); };
        await settle(); await answer(true, ONE);
        at("opened at a moment", TODAY, "#/brief?at=1"); shows(ONE_SAYS, "the run as it is now");
        key("End"); at("live", null, "#/brief");
        slide(5); at("at the head", null, "#/brief");
        key("ArrowLeft"); at("stepped back", TODAY, "#/brief?at=1");
        el("openBack").click(); await settle(); shows(null, "the lists");
        same([location.hash, note("runsToday") !== null], ["#/brief?at=1", true], "at that moment");
        cursor("event 1/5 . replay", "where the slider still is");
        "##,
    );
    let claim = "the open run stands apart from the time slider";
    drive_page("#/brief/r1?at=1", "UTC", true, &drive, claim);
}

/// AN OPEN RUN NEEDS NOTHING ELSE OF THE PAGE: with the console's core and snapshot failing to load
/// it is asked for and shown, and the way back works.
#[test]
fn a_run_opens_when_the_rest_of_the_console_fails_to_load() {
    let drive = over_a_run(
        r##"
        await settle(); await answer(true, ONE); shows(ONE_SAYS, "the run");
        el("openBack").click(); await settle(); shows(null, "the lists");
        "##,
    );
    let claim = "a run opens without the core";
    drive_page("#/brief/r1", "UTC", false, &drive, claim);
}

/// WHAT A PERSON READS OF THE BUILT DASH'S OWN ANSWERS: a run's address opens that run of the
/// project, and an address of no run says so.
#[test]
fn the_briefing_reads_the_built_dashs_own_answers_about_a_run() {
    let project = temp_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    seed_run_events(root, &SEED);
    let (_dash, served) = dash_over(root, state.path());
    // (the id, what stands in the place of the lists, its start aside)
    let cases = [
        ("r3", json!(["specs/3-c.md", "0 of 3 landed"])),
        ("r4", json!(["No run of this project has the id r4."])),
    ];
    for (id, says) in cases {
        let answer = http_probe(&served, &format!("{RUN}?id={id}")).expect("the dash answers");
        let (_, status) = answer.split_once(' ').unwrap();
        let (status, body) = (&status[..3], json!(body_of(&answer)));
        let drive = over_a_run(&format!(
            r#"
            const ok = {status} === 200, body = {body};
            await settle(); await answer(ok, ok ? JSON.parse(body) : body, {status});
            same(heading().filter(function(text){{ return !text.startsWith("Started "); }}), {says}, "the run's place");
            "#
        ));
        let claim = format!("the Briefing reads the built dash's answer for {id}");
        drive_page(&format!("#/brief/{id}"), "UTC", true, &drive, &claim);
    }
}
