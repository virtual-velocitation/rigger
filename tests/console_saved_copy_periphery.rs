//! Periphery tests for a run saved as one file (spec 305). The built binary's dash is asked for the
//! file of a run of a real project; the route is proven to read that run alone, to refuse what it
//! cannot save whole and to hold up no other request while it makes the file; and the file's own
//! script is run under node, over the stand-in browser of `console_page` with nothing there to
//! answer it, for what a person who opens it reads.

use crate::common;
use crate::console_page::{dash_over, drive_this_page, json_at, run_of, WHEN};

use common::cli::{seed_run_events, temp_project};
use common::fixtures::{ev, ev_at, init_repo, subdirectory_of};
use common::git::relocated_worktree;
use common::served::{
    get_raw_reading_run, header_value, http_probe, raw_answer, served_console_body, serving_run,
    split_response, PROJECT,
};
use rigger::eventstore::Event;
use rigger::run::list::Archive;
use rigger::run::opened::feed::{LINES, SAID};
use rigger::run::opened::OpenedRun;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The route that makes the file of the run its `id` names.
const FILE: &str = "/api/console/run/file";

/// The routes whose answers about the run the file holds.
const ANSWERS: [&str; 4] = [
    "/api/console/run",
    "/api/console/run/account",
    "/api/console/run/story",
    "/api/console/run/feed",
];

/// A run's id that must be encoded to stand in a request, and as one names it there.
const ID: &str = "r 2/é&id=r1";
const ID_ASKED: &str = "r%202%2F%C3%A9%26id%3Dr1";

/// What the page `page` holds of a saved run: `null` for the served one.
fn copy_in(page: &str) -> Value {
    let (_, held) = page.split_once("var COPY = ").expect("the page says it");
    // The value ends where the script goes on.
    Value::deserialize(&mut serde_json::Deserializer::from_str(held)).unwrap()
}

/// The page the raw answer `raw` hands over, as an HTML page whose length its headers say.
fn file_in(raw: &[u8]) -> &str {
    let (headers, body) = split_response(raw);
    let length = body.len().to_string();
    let said = ["Content-Type", "Content-Length"].map(|name| header_value(headers, name));
    assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"));
    assert_eq!(said, [Some("text/html; charset=utf-8"), Some(&length[..])]);
    std::str::from_utf8(body).unwrap()
}

/// The file the dash makes of `run`, asked for as the run [`ID`].
fn file_of(run: OpenedRun) -> String {
    let raw = get_raw_reading_run(&format!("{FILE}?id={ID_ASKED}"), move |id| {
        assert_eq!(id, ID);
        Ok(Some(run.clone()))
    });
    file_in(&raw).to_string()
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_secs()
}

/// GIVEN a project of two runs, WHEN its dash is asked to save each, THEN the answer is one page
/// that holds what the dash answers of that run, that it is of the project's folder by name and of
/// this moment, and nowhere where that folder is on disk; an id no run has is a 404; and the page the
/// dash serves holds no run, before and after.
#[test]
fn the_built_dash_makes_each_run_into_one_file() {
    let project = temp_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    seed_run_events(
        root,
        &[
            ("RunStarted", r#"{"run":"r1","spec":"specs/1-a.md"}"#),
            ("DagRecorded", r#"{"units":["u1"]}"#),
            ("RunStarted", r#"{"run":"r2","spec":"specs/2-b.md"}"#),
        ],
    );
    let (_dash, served) = dash_over(root, state.path());
    let page = http_probe(&served, "/console").unwrap();
    assert_eq!(copy_in(&page), json!(null));

    let folder = root.file_name().unwrap().to_str().unwrap();
    for id in ["r1", "r2"] {
        let before = now();
        let raw = http_probe(&served, &format!("{FILE}?id={id}")).unwrap();
        let file = file_in(raw.as_bytes());
        let mut copy = copy_in(file);
        let saved = copy["saved"].as_u64().unwrap();
        assert!((before..=now()).contains(&saved), "{saved}");
        assert_eq!(json!([copy["project"], copy["run"]]), json!([folder, id]));
        assert!(!file.contains(root.to_str().unwrap()), "where it is");
        for line in copy["answers"][ANSWERS[3]]["lines"].as_array_mut().unwrap() {
            line.as_object_mut().unwrap().remove("words");
        }
        let answers = ANSWERS.map(|route| (route, json_at(&served, &format!("{route}?id={id}"))));
        assert_eq!(
            copy["answers"],
            json!(std::collections::BTreeMap::from(answers))
        );
    }
    let raw = http_probe(&served, &format!("{FILE}?id=r3")).unwrap();
    assert_eq!(raw.lines().next(), Some("HTTP/1.1 404 Not Found"));
    let after = http_probe(&served, "/console").unwrap();
    assert!(after == page, "the served page is as it was");
}

/// GIVEN a project whose folder's name holds a space and markup, WHEN its dash is started below that
/// folder or in a worktree of it elsewhere, THEN the file it makes names the project's own folder,
/// never the place the dash was started in, and opens on the run; and the one path to that folder in
/// it is the one a record's words hold.
#[test]
fn a_copy_names_the_projects_folder_from_wherever_its_dash_is_started() {
    const FOLDER: &str = "it's &amp; mine";
    let above = tempfile::tempdir().unwrap();
    let above = above.path().canonicalize().unwrap();
    let root = above.join(FOLDER);
    std::fs::create_dir(&root).unwrap();
    init_repo(&root);
    let words = format!("see {}", root.join("a.rs").display());
    let decision = json!({ "summary": words }).to_string();
    seed_run_events(
        &root,
        &[
            ("RunStarted", r#"{"run":"r1","spec":"specs/1-a.md"}"#),
            ("DecisionMade", &decision),
        ],
    );
    for place in [
        subdirectory_of(&root),
        relocated_worktree(&root, "rigger-wt-copy"),
    ] {
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(&place, state.path());
        let raw = http_probe(&served, &format!("{FILE}?id=r1")).unwrap();
        let file = file_in(raw.as_bytes());
        assert_eq!(copy_in(file)["project"], FOLDER, "{}", place.display());
        assert_eq!(file.matches(above.to_str().unwrap()).count(), 1, "one path");
        let drive = format!(
            r##"
            await settle();
            const over = document.getElementById("copyLine");
            same([over.hidden, over.textContent.split(", saved ")[0]],
              [false, "A saved copy of a run of " + {FOLDER:?}], "of which project");
            same(texts(el("openHeading"))[0], "specs/1-a.md", "the run is open");
            same(rows("feedLines").map(function(row){{ return row[4]; }}).slice(1), [[{words:?}]], "its path stands");
            same([fetched, source], [[], null], "nothing is asked");
            "##
        );
        let claim = "a file the built dash makes opens and names its project's folder";
        drive_this_page(file, "", "UTC", false, &drive, claim);
    }
}

/// What a saved record says: more than a line of the feed shows, on two lines, with markup that
/// would end the script that holds it, a path and a credential.
fn long_words() -> String {
    let start =
        "a </script><b>bold</b> & /home/mia/work postgres://mia:hunter2@db/x\n__CONSOLE_VIEWS__ ";
    format!("{start}{}", "w".repeat(SAID))
}

/// A run with one piece landed, a record of [`long_words`] and as many decisions as fill a part of
/// the feed, so the feed goes past one.
fn a_run(archive: Archive, latest: bool) -> OpenedRun {
    let id = |type_, id| ev_at(0, type_, json!({ "id": id }));
    let mut events: Vec<Event> = vec![
        ev_at(0, "RunStarted", json!({"run": ID, "spec": "specs/1-a.md"})),
        ev_at(0, "DagRecorded", json!({"units": ["u1"]})),
        id("UnitStarted", "u1"),
        id("UnitIntegrated", "u1"),
        ev_at(0, "DecisionMade", json!({ "summary": long_words() })),
        ev("LessonLearned", "{"),
    ];
    let decision = |n| ev_at(0, "DecisionMade", json!({"summary": format!("n {n}")}));
    events.extend((1..=LINES).map(decision));
    run_of(events, archive, latest)
}

/// OPENED WITH NOTHING THERE TO ANSWER IT, whatever zone it is read in and however much later, a
/// saved run shows as its page did: its heading, its account, its story and every line of its feed
/// with its whole words, as text; over every view stands what the copy is, when it was saved, what
/// it holds and that nobody checked it; and nothing is asked of a server.
#[test]
fn a_saved_run_opens_with_nothing_to_ask() {
    let file = file_of(a_run(Archive::Absent, false));
    let lines: Vec<Value> = (1..=LINES)
        .map(|n| json!(["DecisionMade", "the run", "not recorded", format!("n {n}")]))
        .collect();
    let drive = format!(
        r##"
        await settle();
        const told = function(seconds){{ return new Date(seconds * 1000).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ }}); }};
        const when = told({WHEN}), said = document.getElementById("copyLine");
        const absent = "The archive of earlier runs' checks, holds and plans (episodes.db, beside the event log) is not there, so this shows what the log holds.";
        same([el("open").hidden, el("lists").hidden], [false, true], "the run is open");
        same(texts(el("openHeading")), ["specs/1-a.md", "Started " + when, "1 of 1 landed", absent], "its heading");
        same(texts(el("openAccount")), ["From the facts on record: no closing account was written.", absent,
          "What was asked", "specs/1-a.md", "What came of it", "Piece", "Where it stood last", "When",
          "u1", "landed", when], "its account");
        same(texts(el("openStory")), ["The story", absent, when, "The plan: u1", when, "u1 started",
          when, "u1 landed"], "its story");
        const row = function(line){{ return [[when]].concat(line.map(function(cell){{ return [cell]; }})); }};
        same(rows("feedLines"), {rows}.map(row), "every line of its feed, whole");
        same(el("feedLines").kids[4].kids[4].kids[0].className, "whole", "a record's lines stay apart");
        same([note("feedArchive"), note("feedNarrow"), el("feedText").hidden, el("feedMore").hidden, note("feedNone")],
          [absent, "Narrowing the feed needs the dashboard.", true, true, null], "around the feed");
        same([el("openBack").hidden, el("openToday").hidden], [true, true], "no way to a list it does not hold");
        const over = "A saved copy of a run of {PROJECT}, saved " + told({saved}) + ". It holds the run's account, its story and its feed with the whole words of every line. Nobody has checked this for secrets.";
        for (const view of ["fleet", "theater", "agents", "court", "map", "plan", "brief"]) {{
          tab(view); await settle();
          same([said.hidden, said.textContent], [false, over], "over " + view);
        }}
        same([said.within, document.getElementById("projsel").hidden, document.getElementById("runid").hidden],
          [null, true, true], "nothing over it names another project or no run");
        location.hash = "#/brief/r9"; await settle();
        same([texts(el("openHeading")), rows("feedLines")], [["The run could not be read: it is not in this copy"], []], "another run is not shown as this one");
        location.hash = "#/brief/" + {ID:?}; await settle();
        key("ArrowLeft"); key("End"); await settle();
        same([el("open").hidden, el("openToday").hidden, rows("feedLines").length], [false, true, {count}], "opened again, and at no moment");
        same([fetched, source], [[], null], "nothing is asked");
        "##,
        rows = json!([
            vec![
                json!([
                    "RunStarted",
                    "the run",
                    "rigger",
                    format!("specs/1-a.md\nrun: {ID}")
                ]),
                json!(["DagRecorded", "the run", "rigger", "u1"]),
                json!(["UnitStarted", "u1", "rigger", "id: u1"]),
                json!(["UnitIntegrated", "u1", "rigger", "id: u1"]),
                json!(["DecisionMade", "the run", "not recorded", long_words()]),
                json!([
                    "LessonLearned",
                    "not recorded",
                    "not recorded",
                    "this record could not be read"
                ]),
            ],
            lines
        ]
        .concat()),
        saved = copy_in(&file)["saved"],
        count = LINES + 6,
    );
    // A clock long past the day of saving.
    let later = file.replacen(
        "<script>",
        "<script>Date.now = function () { return 4102444800000; };",
        1,
    );
    for (page, hash, tz) in [
        (&file, "", "Asia/Tokyo"),
        (&later, "", "America/New_York"),
        (&later, "#/brief/r 2/é&id=r1?at=10", "UTC"),
    ] {
        let claim = "a saved run opens whole with no server and no network";
        drive_this_page(page, hash, tz, false, &drive, claim);
    }
}

/// THE FILE IS WHOLE IN ITSELF: each of the page's faces and its core stand inside it, and it names
/// nothing outside it to load, while the served page still asks the dash for them.
#[test]
fn a_saved_run_names_nothing_outside_its_file() {
    let run = run_of(vec![ev("RunStarted", "{}")], Archive::Read, true);
    let file = file_of(run);
    let faces = |page: &str, from: &str| page.matches(&format!("src:url(\"{from}")).count();
    let counts = |page: &str| {
        [
            faces(page, ""),
            faces(page, "data:font/woff2;base64,d09GMg"),
        ]
    };
    assert_eq!(counts(&served_console_body()), [8, 0]);
    assert_eq!(counts(&file), [8, 8], "every face opens as a woff2 does");
    let core = copy_in(&file)["core"].as_str().unwrap().to_string();
    assert_eq!(
        &core[..10],
        "AGFzbQEAAA",
        "the core opens as a wasm module does"
    );
    for outside in ["http://", "https://", "@import", "<link", " src="] {
        assert!(!file.contains(outside), "{outside}");
    }
}

/// WHAT CANNOT BE SAVED WHOLE IS NOT SAVED: a run not on record, a read that fails and an earlier
/// run whose archive cannot be read each answer why and hand over no page. The latest run lacks
/// nothing for want of the archive, so it is saved, and its file does not say where the archive is.
#[test]
fn a_run_that_cannot_be_read_whole_makes_no_file() {
    let unreadable = || Archive::Unreadable {
        reason: "/home/mia/work/episodes.db is no database".to_string(),
    };
    let start = |latest| run_of(vec![ev("RunStarted", "{}")], unreadable(), latest);
    let failed = "HTTP/1.1 500 Internal Server Error";
    // (what the read answers, the status line, the body)
    let cases = [
        (
            Ok(None),
            "HTTP/1.1 404 Not Found",
            "dash: no run of this project has that id",
        ),
        (
            Err("the log is no log".to_string()),
            failed,
            "dash: reading the store failed: the log is no log",
        ),
        (
            Ok(Some(start(false))),
            failed,
            "dash: reading the store failed: /home/mia/work/episodes.db is no database",
        ),
    ];
    for (read, status, said) in cases {
        let raw = get_raw_reading_run(&format!("{FILE}?id=r"), move |_| read.clone());
        let (headers, body) = split_response(&raw);
        assert_eq!(
            (headers.lines().next(), std::str::from_utf8(body).unwrap()),
            (Some(status), said)
        );
    }
    let file = file_of(start(true));
    assert!(!file.contains("episodes.db is no database"));
    let archive = &copy_in(&file)["answers"][ANSWERS[1]]["archive"];
    assert_eq!(archive, &json!({"state": "read"}));
}

/// THE DASHBOARD GOES ON ANSWERING WHILE A FILE IS MADE: with the read behind one file held up, a
/// request made after it is answered, and the file is handed over once its read is done.
#[test]
fn the_dash_answers_others_while_it_makes_a_file() {
    let (reading, begun) = mpsc::channel();
    let (go_on, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let addr = serving_run(move |id| {
        if id == "slow" {
            reading.send(()).unwrap();
            held.lock().unwrap().recv().unwrap();
        }
        Ok(Some(run_of(
            vec![ev("RunStarted", "{}")],
            Archive::Read,
            true,
        )))
    });
    let file = std::thread::spawn(move || raw_answer(addr, &format!("{FILE}?id=slow")));
    begun
        .recv_timeout(Duration::from_secs(10))
        .expect("the file's run is read");
    let other = raw_answer(addr, "/api/console/run?id=other");
    assert!(other.starts_with(b"HTTP/1.1 200 OK"));
    go_on.send(()).unwrap();
    assert_eq!(copy_in(file_in(&file.join().unwrap()))["run"], "slow");
}
