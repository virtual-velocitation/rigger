//! Periphery tests for a run saved as one file (spec 305). The built binary's dash is asked for the
//! file of a run of a real project; the route is proven to read that run alone, to refuse what it
//! cannot save whole and to hold up no other request while it makes the file; and the file's own
//! script is run under node, over the stand-in browser of `console_page` with nothing there to
//! answer it, for what a person who opens it reads, and what one reads of it or of a saved
//! understanding in a browser that cannot decompress what it holds. The served page is run there too, for how its
//! owner asks for that file or for the one of the project's understanding (spec 306), what they are
//! told of it first and what they are given. The project the page's header names, served or saved
//! (spec 308), is held here too.

use crate::common;
use crate::console_page::{
    all_text_of, assert_held_compressed, assert_whole_in_itself, copy_in, dash_over, drive_page,
    drive_this_page, file_in, json_at, now, over_its_own_core, over_the_palette, read_label,
    run_of, MARKED_WORDS, WHEN,
};

use common::cli::{run_rigger_ok, seed_run_events, temp_project};
use common::episodes::EpisodeArchive;
use common::fixtures::{at, ev, ev_at, init_repo, subdirectory_of};
use common::git::relocated_worktree;
use common::served::{
    body_of, get_raw_reading_run, header_value, http_probe, http_send, memory_of, places_unread,
    raw_answer, served_console_body, serving_run, serving_understanding, split_response, PROJECT,
};
use rigger::code_view::Compared;
use rigger::dash::{GraphRead, OwedView, RunsView};
use rigger::eventstore::Event;
use rigger::run::list::Archive;
use rigger::run::opened::feed::{LINES, SAID};
use rigger::run::opened::OpenedRun;
use serde_json::{json, Value};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

/// The route that makes the file of the run its `id` names.
const FILE: &str = "/api/console/run/file";

/// The route that makes the file of the project's understanding.
const UNDERSTANDING: &str = "/api/console/understanding/file";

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

/// The file the dash makes of `run`, asked for as the run [`ID`].
fn file_of(run: OpenedRun) -> String {
    let raw = get_raw_reading_run(&format!("{FILE}?id={ID_ASKED}"), move |id| {
        assert_eq!(id, ID);
        Ok(Some(run.clone()))
    });
    file_in(&raw).to_string()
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
        let said = all_text_of(file);
        assert!(!said.contains(root.to_str().unwrap()), "where it is");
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

/// What the header's project selector of the page `page` offers, as its markup says it.
fn offered(page: &str) -> &str {
    let (_, from) = (page.split_once(r#"aria-label="Project">"#)).expect("the header's selector");
    from.split_once("</select>").expect("it ends").0
}

/// GIVEN a project in a folder, its name plain or holding a space, markup and a token the page is
/// made from, WHEN its dash is started in that folder, below it or in a worktree of it elsewhere,
/// THEN the page it serves offers that one project in the header, by the folder's name as text, and
/// the file it makes names the same, never the place the dash was started in, and opens on the run;
/// and the one path to that folder in it is the one a record's words hold.
#[test]
fn a_copy_names_the_projects_folder_from_wherever_its_dash_is_started() {
    // (the folder's name, as the selector's markup says it)
    let folders = [
        ("rigger2", "rigger2"),
        (
            r#"it's "<b>" &amp; __CONSOLE_COPY__"#,
            "it&apos;s &quot;&lt;b&gt;&quot; &amp;amp; __CONSOLE_COPY__",
        ),
    ];
    for (folder, written) in folders {
        let above = tempfile::tempdir().unwrap();
        let above = above.path().canonicalize().unwrap();
        let root = above.join(folder);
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
        let option = format!("<option>{written}</option>");
        for place in [
            root.clone(),
            subdirectory_of(&root),
            relocated_worktree(&root, "rigger-wt-copy"),
        ] {
            let state = tempfile::tempdir().unwrap();
            let (_dash, served) = dash_over(&place, state.path());
            let page = http_probe(&served, "/console").unwrap();
            assert_eq!(offered(&page), option, "{}", place.display());
            assert!(!page.contains(above.to_str().unwrap()), "where it is");
            assert_eq!(copy_in(&page), json!(null));
            let raw = http_probe(&served, &format!("{FILE}?id=r1")).unwrap();
            let file = file_in(raw.as_bytes());
            assert_eq!(copy_in(file)["project"], folder, "{}", place.display());
            assert_eq!(offered(file), option, "{}", place.display());
            let said = all_text_of(file);
            assert_eq!(said.matches(above.to_str().unwrap()).count(), 1, "one path");
            let drive = format!(
                r##"
                await settle();
                const over = document.getElementById("copyLine");
                same([over.hidden, over.textContent.split(", saved ")[0]],
                  [false, "A saved copy of a run of " + {folder:?}], "of which project");
                same(texts(el("openHeading"))[0], "specs/1-a.md", "the run is open");
                same(rows("feedLines").map(function(row){{ return row[4]; }}).slice(1), [[{words:?}]], "its path stands");
                same([fetched, source], [[], null], "nothing is asked");
                "##
            );
            let claim = "a file the built dash makes opens and names its project's folder";
            drive_this_page(file, "", "UTC", false, &drive, claim);
        }
    }
}

/// GIVEN a project that has no record yet, WHEN its dash's console page is asked for with a query
/// after its path, THEN the header still names the project; and WHEN that address is written to, THEN
/// the write is refused and no page answers it.
#[test]
fn the_console_address_names_the_project_under_a_query_and_refuses_a_write() {
    let above = tempfile::tempdir().unwrap();
    let root = above.path().join("rigger2");
    std::fs::create_dir(&root).unwrap();
    init_repo(&root);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(&root, state.path());
    let page = http_probe(&served, "/console?instance=").unwrap();
    assert_eq!(offered(&page), "<option>rigger2</option>");
    let refused = http_send(&served, "POST", "/console").unwrap();
    assert_eq!(
        refused.lines().next(),
        Some("HTTP/1.1 405 Method Not Allowed")
    );
    assert!(!refused.contains("projsel"), "{refused}");
}

/// GIVEN a clone in a folder whose name is not UTF-8, which shares the record of another clone, WHEN
/// its dash is asked for its page and to save a run, THEN the page's header and the file name that
/// folder, with what cannot be read of its name marked.
#[cfg(unix)]
#[test]
fn a_copy_names_a_projects_folder_whose_name_is_not_utf8() {
    let other = temp_project();
    let (_parent, root) = common::cli::store_at_a_non_utf8_root();
    let [ours, theirs] = [&root, other.path()].map(|clone| clone.join(".rigger"));
    std::fs::create_dir_all(&theirs).unwrap();
    for kept in [&ours, &theirs] {
        std::fs::write(kept.join("project.id"), "p").unwrap();
    }
    seed_run_events(
        other.path(),
        &[("RunStarted", r#"{"run":"r1","spec":"specs/1-a.md"}"#)],
    );
    // A folder with no UTF-8 path holds no record rigger can open, so its clone names one elsewhere.
    std::fs::remove_file(ours.join("events.db")).unwrap();
    let record = format!("sqlite:{}", theirs.join("events.db").display());
    std::fs::write(ours.join("store.conn"), record).unwrap();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(&root, state.path());
    let page = http_probe(&served, "/console").unwrap();
    assert_eq!(offered(&page), "<option>owning-\u{fffd}-root</option>");
    let raw = http_probe(&served, &format!("{FILE}?id=r1")).unwrap();
    let copy = copy_in(file_in(raw.as_bytes()));
    assert_eq!(copy["project"], "owning-\u{fffd}-root");
}

/// What a saved record says: [`MARKED_WORDS`], and more than a line of the feed shows.
fn long_words() -> String {
    format!("{MARKED_WORDS} {}", "w".repeat(SAID))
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
    assert_held_compressed(&file, &"w".repeat(SAID));
    let lines: Vec<Value> = (1..=LINES)
        .map(|n| json!(["DecisionMade", "the run", "not recorded", format!("n {n}")]))
        .collect();
    let drive = format!(
        r##"
        same([shownViews(), saidBy(["copyLine"])[0] === null], [[], false], "what it is stands before any view is open");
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
        for (const view of ["fleet", "theater", "agents", "room", "messages", "map", "plan", "brief"]) {{
          tab(view); await settle();
          same([said.hidden, said.textContent], [false, over], "over " + view);
        }}
        same([said.within, document.getElementById("projsel").hidden, document.getElementById("runid").hidden],
          [null, true, true], "nothing over it names another project or no run");
        key("ArrowLeft"); key("End"); await settle();
        same([el("open").hidden, el("openToday").hidden, rows("feedLines").length], [false, true, {count}], "its tab opens it again, and at no moment");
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

/// WHERE AN ADDRESS INSIDE A COPY LEADS, opened at or followed in the file, open or still opening: the
/// saved run's address, one of the Briefing alone, none at all and one of a view the page does not have show the
/// run; every other view says that it needs the dashboard; and what an address names that the copy
/// does not hold, another run, a part of the code, a record, the memory or a moment, is named as not
/// in it. No request is made, no list is drawn and nothing is said not to have been read.
#[test]
fn an_address_in_a_copy_opens_there_or_says_what_the_copy_lacks() {
    let file = file_of(a_run(Archive::Read, true));
    let lacks = |what: &str| format!("{what} is not in this copy.");
    let moment = |at: u32| {
        format!(
            "Moment {at} is not in this copy, which holds its run as it stood when it was saved."
        )
    };
    let memory = lacks("The project's memory");
    let nothing = || json!([null, null, null]);
    // (the address, the view it shows, none where it leaves the one that shows, whether that shows
    // the run, and what is said of its view, of what it names and of its moment)
    let run = format!("#/brief/{ID}");
    let run_at = format!("{run}?at=0");
    let run_escaped = format!("#/brief/{ID_ASKED}");
    let (brief, map) = (Some("brief"), Some("map"));
    let no_view = "No view of this page is named nowhere.";
    let cases = [
        ("", brief, true, nothing()),
        ("#/?at=7", brief, true, json!([null, null, moment(7)])),
        ("#/brief", brief, true, nothing()),
        (&run, brief, true, nothing()),
        (&run_at, brief, true, json!([null, null, moment(0)])),
        // As a browser gives an address back, wholly escaped, and with an escape that is none.
        ("#/brief/r%202/%C3%A9&id=r1", brief, true, nothing()),
        (&run_escaped, brief, true, nothing()),
        (
            "#/brief/100%",
            brief,
            false,
            json!([null, lacks("The run 100%"), null]),
        ),
        (
            "#/map/a%20b.rs%3A%3A%3Cc%3E",
            map,
            false,
            json!([null, lacks("The part of the code a b.rs::<c>"), null]),
        ),
        (
            "#/brief/r9",
            brief,
            false,
            json!([null, lacks("The run r9"), null]),
        ),
        (
            "#/brief/a/b?at=10",
            brief,
            false,
            json!([null, lacks("The run a/b"), moment(10)]),
        ),
        ("#/map", map, false, nothing()),
        (
            "#/map/a.rs::<b>",
            map,
            false,
            json!([null, lacks("The part of the code a.rs::<b>"), null]),
        ),
        (
            "#/map/memory/record/d/1?at=3",
            map,
            false,
            json!([null, lacks("The record d/1"), moment(3)]),
        ),
        ("#/map/memory", map, false, json!([null, memory, null])),
        (
            "#/map/memory/record",
            map,
            false,
            json!([null, memory, null]),
        ),
        (
            "#/map/memory/lesson/part/src",
            map,
            false,
            json!([null, memory, null]),
        ),
        ("#/fleet", Some("fleet"), false, nothing()),
        ("#/theater", Some("theater"), false, nothing()),
        ("#/plan", Some("plan"), false, nothing()),
        (
            "#/room/meeting/specs/1-a.md",
            Some("room"),
            false,
            nothing(),
        ),
        ("#/messages/message-1", Some("messages"), false, nothing()),
        ("#/agents/a", Some("agents"), false, nothing()),
        ("#/nowhere/r9", None, true, json!([no_view, null, null])),
    ];
    for (address, view, shows_run, said) in cases {
        for (how, opened, standing) in [
            ("opened at", address, "brief"),
            ("sent to", "#/theater", "theater"),
            ("sent to, from what is lacking,", "#/brief/r8?at=1", "brief"),
            ("sent to, while it still opens,", "#/theater", "brief"),
        ] {
            let sent = format!("location.hash = {};", json!(address));
            let follow = match how {
                "opened at" => String::new(),
                "sent to, while it still opens," => {
                    format!(r#"same(shownViews(), [], "it still opens"); {sent}"#)
                }
                _ => format!("await settle(); {sent}"),
            };
            let view = view.unwrap_or(standing);
            let drive = format!(
                r##"
                {follow} await settle();
                same(shownViews(), [{view:?}], "the view");
                same(saidBy(["addressView", "addressHeld", "addressMoment"]), {said}, "what is said");
                const NAMES = {{ fleet: "Fleet", theater: "Theater", agents: "Agents", room: "Conference room", messages: "Messages", map: "Knowledge", plan: "Plan" }};
                for (const view in NAMES) same(failures(view), ["The " + NAMES[view] + " view needs the dashboard."], "in " + view);
                if ({view:?} === "brief") {{
                  same([el("lists").hidden, el("open").hidden], [true, false], "no list is drawn");
                  same([texts(el("openHeading"))[0], el("openFeed").hidden, rows("feedLines").length],
                    {shows_run} ? ["specs/1-a.md", false, {count}] : ["", true, 0], "the run, or nothing of it");
                }}
                same([saidBy(["runsNone", "owedNone"]), failures("brief")], [[null, null], []], "nothing is said not to be read");
                same([fetched, source], [[], null], "nothing is asked");
                "##,
                count = LINES + 6,
            );
            let claim = format!("a copy {how} {address:?} opens there or says what it lacks");
            drive_this_page(&file, opened, "UTC", false, &drive, &claim);
        }
    }
}

/// GIVEN a browser that has nothing to decompress what a copy holds with, that knows no such format or
/// that fails at it, WHEN a saved run or a saved understanding is opened there, at whatever address, THEN
/// what the copy is stands over every view as in any browser, one sentence says that it cannot in the
/// place of each view the copy holds, and every other view goes on needing the dashboard; nothing is said
/// not to have been read or not to be in the copy but the moment, which no copy holds; its tabs and its
/// palette lead to its views; and nothing is asked of a server.
#[test]
fn a_browser_that_cannot_decompress_a_copy_says_so_in_place_of_its_views() {
    let understanding = serving_understanding(
        |_, _, _| GraphRead {
            label: Some(read_label(Compared::Overlaid(0), 0)),
            ..GraphRead::default()
        },
        || Ok(RunsView::of(&[], Archive::Read)),
        || Ok(OwedView::of(Vec::new(), 0, at(WHEN), None, String::new())),
        || Ok(memory_of(&[])),
        places_unread,
    );
    let run = file_of(a_run(Archive::Read, true));
    let understanding = file_in(&raw_answer(understanding, UNDERSTANDING)).to_string();
    let browsers = [
        "delete globalThis.DecompressionStream;",
        r#"DecompressionStream = function (format) { throw new TypeError("no " + format); };"#,
        r#"const Own = DecompressionStream; DecompressionStream = function () { return new Own("gzip"); };"#,
    ];
    let moment = |of: &str| {
        json!(format!(
            "Moment 7 is not in this copy, which holds {of} as it stood when it was saved."
        ))
    };
    let nowhere = json!("No view of this page is named nowhere.");
    let (none, brief, map) = (Value::Null, &["brief"][..], &["map", "brief"][..]);
    let (of_run, of_all) = (moment("its run"), moment("the understanding"));
    // (the file, what it says it is of and holds, the views it holds, the address, the view that shows,
    // what is said of the address's view and of its moment)
    let run_says = [
        "a run",
        "It holds the run's account, its story and its feed with the whole words of every line.",
    ];
    let all_says = [
        "the understanding",
        "It holds the account of the system, the map of the code, every record of the memory, the list of runs and what is owed.",
    ];
    let cases = [
        (&run, run_says, brief, "", "brief", &none, &none),
        (
            &run,
            run_says,
            brief,
            "#/brief/r9?at=7",
            "brief",
            &none,
            &of_run,
        ),
        (&run, run_says, brief, "#/map/a.rs::f", "map", &none, &none),
        (&run, run_says, brief, "#/nowhere", "brief", &nowhere, &none),
        (&understanding, all_says, map, "", "map", &none, &none),
        (
            &understanding,
            all_says,
            map,
            "#/map/memory/record/d?at=7",
            "map",
            &none,
            &of_all,
        ),
        (
            &understanding,
            all_says,
            map,
            "#/brief/r9",
            "brief",
            &none,
            &none,
        ),
    ];
    for browser in browsers {
        for (file, [of, holds], held, address, shows, of_view, of_moment) in cases {
            let drive = over_the_palette(&format!(
                r##"
                const told = new Date({saved} * 1000).toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }});
                const over = "A saved copy of {of} of {PROJECT}, saved " + told + ". {holds} Nobody has checked this for secrets.";
                const quiet = function(when){{
                  same(saidBy(["copyLine", "addressHeld", "statusline"]), [over, null, null], "what is said, " + when);
                  same(["runsNone", "owedNone", "groupsNeeds", "memoryNeeds", "systemLine"].map(function(id){{ return document.getElementById(id).textContent; }}),
                    ["", "", "", "", ""], "no view says a word of its own, " + when); }};
                same([shownViews(), saidBy(["addressView", "addressMoment"])], [[{shows:?}], [{of_view}, {of_moment}]], "where it opens");
                quiet("as it opens");
                const NAMES = {{ fleet: "Fleet", theater: "Theater", agents: "Agents", room: "Conference room", messages: "Messages", map: "Knowledge", plan: "Plan", brief: "Briefing" }};
                for (const view in NAMES) {{
                  tab(view); await settle();
                  same([shownViews(), failures(view)], [[view], [{held}.includes(view)
                    ? "This browser cannot decompress what this copy holds; open it in a newer one."
                    : "The " + NAMES[view] + " view needs the dashboard."]], "in " + view);
                  quiet("in " + view);
                }}
                open(); type("plan"); press("Enter"); await settle();
                same(shownViews(), ["plan"], "its palette");
                same([fetched, source], [[], null], "nothing is asked");
                "##,
                saved = copy_in(file)["saved"],
                held = json!(held),
            ));
            let page = file.replacen("<script>", &format!("<script>{browser}"), 1);
            let claim = format!("a copy of {of} at {address:?} says it cannot be decompressed");
            drive_this_page(&page, address, "UTC", false, &drive, &claim);
        }
    }
}

/// A COMMAND THAT NEEDS THE DASHBOARD SAYS SO, and none in a copy's palette leads to a moment: it
/// offers its views and to save, which says that it needs the dashboard, whether or not the address
/// names the copy's run, and typed words are not looked up in the code.
#[test]
fn the_palette_of_a_copy_offers_its_views_and_says_what_needs_the_dashboard() {
    let file = file_of(a_run(Archive::Read, true));
    let drive = over_the_asking(
        r##"
        const offered = CORE.palette_commands().commands.slice(0, 1).concat([
          { kind: "view", id: "brief", label: "Briefing" },
          { kind: "live", id: "live", label: "Jump to live" }, { kind: "replay", id: "replay", label: "Replay from start" }]);
        CORE.palette_commands = function(){ return { commands: offered }; };
        const NEEDS = "Looking up the parts of the code needs the dashboard.";
        open();
        same([shown(), input.placeholder], [[picked(PLAN), ["Briefing", "view"], SAVE], "Jump to a view"], "as it opens");
        type("live");
        same(shown(), [NONE, NEEDS], "words that name no view");
        type("brief");
        same([shown(), elapse()], [[picked(["Briefing", "view"]), NEEDS], []], "words that name one, and no wait to ask");
        press("Enter"); await settle();
        same([overlay.hidden, shownViews(), rows("feedLines").length], [true, ["brief"], 106], "a view is opened");
        for (const address of ["#/plan", "#/brief/r 2/é&id=r1"]) {
          location.hash = address; await settle();
          open(); type("save"); press("Enter"); await settle();
          same([dialog.open, said(), accept.hidden, cancel.textContent],
            [true, ["Saving a run needs the dashboard."], true, "Close"], "saving, at " + address);
          cancel.click(); same(dialog.open, false, "and it is put away");
        }
        same([fetched, source], [[], null], "nothing is asked");
        "##,
    );
    let claim = "a saved copy's palette offers nothing it cannot do";
    drive_this_page(&file, "#/plan", "UTC", false, &drive, claim);
}

/// GIVEN a file the built dash made of a run with a piece and an agent on record, WHEN it is opened
/// with the core it holds and no stand-in for it, THEN that core loads from the file's own bytes, its
/// palette offers the eight views and to save, and no command that leads to a moment, and each view's
/// entry opens it: the run in the Briefing, a sentence in every other.
#[test]
fn the_core_a_copy_holds_offers_its_views_and_no_moment() {
    let project = temp_project();
    let state = tempfile::tempdir().unwrap();
    let spawned = json!({"id": "u1/implementer#0", "role": "implementer"}).to_string();
    seed_run_events(
        project.path(),
        &[
            ("RunStarted", r#"{"run":"r1","spec":"specs/1-a.md"}"#),
            ("DagRecorded", r#"{"units":["u1"]}"#),
            ("UnitStarted", r#"{"id":"u1"}"#),
            ("SpawnRequested", &spawned),
        ],
    );
    let (_dash, served) = dash_over(project.path(), state.path());
    let raw = http_probe(&served, &format!("{FILE}?id=r1")).unwrap();
    let drive = over_the_palette(
        r##"
        same([saidBy(["statusline"]), location.hash], [[null], "#/brief"], "the core loaded");
        const VIEWS = [["fleet", "Fleet"], ["theater", "Theater"], ["agents", "Agents"], ["room", "Conference room"], ["messages", "Messages"],
          ["map", "Knowledge"], ["plan", "Plan"], ["brief", "Briefing"]];
        const entries = VIEWS.map(function(view){ return [view[1], "view"]; });
        open();
        same(shown(), [picked(entries[0])].concat(entries.slice(1), [SAVE]), "what it offers");
        press("Escape");
        for (const [i, [id, label]] of VIEWS.entries()) {
          open();
          for (let down = 0; down < i; down++) press("ArrowDown");
          press("Enter"); await settle();
          same([overlay.hidden, shownViews()], [true, [id]], label);
          if (id === "brief") same([texts(el("openHeading"))[0], rows("feedLines").length], ["specs/1-a.md", 4], "the run");
          else same(failures(id), ["The " + label + " view needs the dashboard."], "in " + id);
        }
        same([fetched, source], [[], null], "nothing is asked");
        "##,
    );
    let claim = "a saved copy's own core offers its views and nothing that acts";
    let drive = over_its_own_core(&drive);
    drive_this_page(file_in(raw.as_bytes()), "", "UTC", false, &drive, claim);
}

/// NOTHING IN A COPY READS AS HAPPENING NOW: the list of what needs a person, the health lights, the
/// slider with its play button and the status line stand on the served page and not in a copy, whose
/// status line shows only to say that the core did not load.
#[test]
fn a_copy_draws_no_place_the_page_fills_from_the_live_record() {
    let file = file_of(a_run(Archive::Read, true));
    let hidden = |want: bool, before: &str| {
        format!(
            r##"
            {before}
            await settle(); key(" "); key("ArrowLeft"); key("End"); await settle();
            same(["dock", "health", "scrub"].map(function(id){{ return document.getElementById(id).hidden; }}),
              [{want}, {want}, {want}], "the places");
            "##
        )
    };
    let status = r##"same([document.getElementById("statusline").hidden, __tick], [true, null], "the status line");"##;
    let copy = hidden(true, "") + status;
    drive_this_page(&file, "", "UTC", false, &copy, "a copy draws no live place");
    let page = hidden(false, "")
        + r##"same(document.getElementById("statusline").hidden, false, "the status line");"##;
    drive_page("#/brief", "UTC", true, &page, "the served page draws them");
    let broken = hidden(
        true,
        r##"WebAssembly.instantiate = function(){ return Promise.reject(new Error("no core")); };"##,
    ) + r##"same(saidBy(["statusline"]), ["console core failed to load: Error: no core"], "why");
        same(rows("feedLines").length, 106, "the run shows without it");"##;
    drive_this_page(
        &file,
        "",
        "UTC",
        false,
        &broken,
        "a copy says its core failed",
    );
}

/// THE FILE IS WHOLE IN ITSELF: each of the page's faces and its core stand inside it, and it names
/// nothing outside it to load, while the served page still asks the dash for them.
#[test]
fn a_saved_run_names_nothing_outside_its_file() {
    let run = run_of(vec![ev("RunStarted", "{}")], Archive::Read, true);
    let file = file_of(run);
    assert_whole_in_itself(&file);
}

/// WHAT A COPY SAYS OF ITSELF IS SAID IN ONE WAY: each of these sentences is spelled once in the page,
/// whatever it is said of and wherever it is drawn.
#[test]
fn each_sentence_of_a_copy_is_spelled_once_in_the_page() {
    let page = served_console_body();
    for sentence in [
        "needs the dashboard.",
        "is not in this copy",
        "obody has checked this for secrets",
        "cannot decompress",
    ] {
        assert_eq!(page.matches(sentence).count(), 1, "{sentence}");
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
    assert!(!all_text_of(&file).contains("episodes.db is no database"));
    let archive = &copy_in(&file)["answers"][ANSWERS[1]]["archive"];
    assert_eq!(archive, &json!({"state": "read"}));
}

/// GIVEN a project of two runs beside an archive that cannot be read or is another log's, WHEN its dash is
/// asked to save each, THEN the earlier run is not saved and the answer says why, in the words of the
/// page of that run; the latest is saved, and its file names no place of the archive; and a run only that
/// archive holds is on no record.
#[test]
fn the_built_dash_saves_no_earlier_run_beside_an_archive_it_does_not_join() {
    for kind in EpisodeArchive::EACH {
        let project = temp_project();
        let root = project.path();
        let state = tempfile::tempdir().unwrap();
        seed_run_events(
            root,
            &[
                ("RunStarted", r#"{"run":"r1","spec":"specs/1-a.md"}"#),
                ("RunStarted", r#"{"run":"r2","spec":"specs/2-b.md"}"#),
            ],
        );
        let archive = kind.stands_beside(root).canonicalize().unwrap();
        let why = kind.words(&archive);
        let (_dash, served) = dash_over(root, state.path());
        let page = json_at(&served, &format!("{}?id=r1", ANSWERS[0]));
        let state_of = json!({"state": "unreadable", "reason": why});
        assert_eq!(page["archive"], state_of, "{kind:?}: the run's page");

        let asked = |id: &str| http_probe(&served, &format!("{FILE}?id={id}")).unwrap();
        for (id, status, said) in [
            (
                "r1",
                "HTTP/1.1 500 Internal Server Error",
                format!("dash: reading the store failed: {why}"),
            ),
            (
                "foreign",
                "HTTP/1.1 404 Not Found",
                "dash: no run of this project has that id".to_string(),
            ),
        ] {
            let raw = asked(id);
            assert_eq!(
                (raw.lines().next(), body_of(&raw)),
                (Some(status), said.as_str()),
                "{kind:?}: {id}"
            );
        }
        let latest = asked("r2");
        let file = file_in(latest.as_bytes());
        assert_eq!(copy_in(file)["run"], "r2", "{kind:?}");
        let said = all_text_of(file);
        assert!(
            !said.contains(root.to_str().unwrap()),
            "{kind:?}: where it is"
        );
    }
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

/// [`over_the_palette`] with the asking to save: `dialog`, its `title`, `accept` and `cancel`, `said`,
/// what it says line by line, `files`, the requests for a run's file, `save`, which picks the command
/// that asks for one, and `saveWhole`, which picks the one that asks for the project's understanding,
/// whose requests are `askedUnderstanding`.
fn over_the_asking(drive: &str) -> String {
    over_the_palette(&format!(
        r##"
        const dialog = document.getElementById("saveDialog"), accept = document.getElementById("saveAccept");
        const cancel = document.getElementById("saveCancel"), title = document.getElementById("saveTitle");
        const saveWhole = async function(){{ open(); type("understanding"); press("Enter"); await settle(); }};
        const said = function(){{ return texts(document.getElementById("saveSaid")); }};
        const files = function(){{ return askedRun.filter(function(a){{ return a.url.startsWith("{FILE}?"); }}); }};
        const save = async function(){{ open(); type("save"); press("Enter"); await settle(); }};
        {drive}"##
    ))
}

/// What the owner is told of the file of `of`, `size` large, that `holds`, before it is handed over.
fn told_of(of: &str, size: &str, holds: &str) -> Value {
    json!([
        format!("The file of {of} is {size}."),
        holds,
        "Know that nobody has checked this for secrets, and that the words of every record are saved as recorded, with nothing masked. Those words can hold paths on this machine.",
    ])
}

/// [`told_of`] the file of the run `id`.
fn told(id: &str, size: &str) -> Value {
    told_of(
        &format!("the run {id}"),
        size,
        "It holds the run's account, its story and its feed with the whole words of every line.",
    )
}

/// [`told_of`] the file of the project's understanding.
fn told_whole(size: &str) -> Value {
    told_of(
        "the project's understanding",
        size,
        "It holds the account of the system, the map of the code, every record of the memory, the list of runs and what is owed.",
    )
}

/// GIVEN the served page, with a run open or none, WHEN its owner looks for a way to save the run or
/// the project's understanding, THEN nothing of saving is drawn until the palette offers both; WHEN they
/// ask for one, THEN its file alone is asked for, once, the page says it is being made, and then how
/// large it is, what it holds and what nobody checked, with nothing handed over; WHEN they accept,
/// THEN those same bytes are handed over once, named for the run, or for the project as the dash
/// names it, and the day it is where they are, and let go of later.
#[test]
fn the_owner_is_told_of_the_file_and_accepting_hands_it_over() {
    // Late on 1 January 2026 UTC, and just before the day after.
    let (late, midnight) = (WHEN, 1_767_312_000);
    let day_one = "2026-01-01";
    let run = |id, bytes, size, now, tz, day| {
        let named = if id == ID { "r 2-é&id=r1" } else { id };
        let asked = if id == ID { ID_ASKED } else { id };
        (
            format!("#/brief/{id}"),
            None,
            format!("{FILE}?id={asked}"),
            (bytes, told(id, size), now, tz),
            format!("rigger-run-{named}-{day}.html"),
        )
    };
    // `project` is the name as the dash states it, in a header's escapes.
    let whole = |address: &str, project: &str, bytes, size, named: &str| {
        (
            address.to_string(),
            Some(project.to_string()),
            UNDERSTANDING.to_string(),
            (bytes, told_whole(size), late, "UTC"),
            format!("rigger-understanding-{named}-{day_one}.html"),
        )
    };
    // (the address, the project of an understanding, what is asked for, then the file's bytes, what
    // is told, the moment and the zone, and the file's name)
    let cases = [
        run("r1", 1_449_999, "1.4 MB", late, "UTC", day_one),
        run("r1", 1_460_000, "1.5 MB", late, "Asia/Tokyo", "2026-01-02"),
        run("r1", 1_000_000, "1.0 MB", midnight - 1, "UTC", day_one),
        run("r1", 23_000_000, "23.0 MB", midnight, "UTC", "2026-01-02"),
        run(ID, 2_000_000, "2.0 MB", 1_792_000_000, "UTC", "2026-10-14"),
        whole("", "rigger", 240_478_789, "240.5 MB", "rigger"),
        whole("#/brief/r1", "a project", 1_460_000, "1.5 MB", "a project"),
        whole(
            "#/plan",
            "caf%C3%A9: 100%25",
            1_000_000,
            "1.0 MB",
            "café- 100%",
        ),
    ];
    for (address, project, asked, (bytes, told, now, tz), name) in cases {
        let (label, title) = match project {
            None => ("save the open", "Save the open run as one file"),
            Some(_) => (
                "understanding",
                "Save the project's understanding as one file",
            ),
        };
        let headers = json!({"x-rigger-project": project});
        let drive = over_the_asking(&format!(
            r##"
            Date.now = function(){{ return {now} * 1000; }};
            const FILE = {{ size: {bytes} }};
            const asks = function(){{ return files().concat(askedUnderstanding); }};
            same([dialog.open, said(), asks().length], [false, [""], 0], "nothing of saving is drawn");
            open(); same(shown(), [picked(PLAN), AGENT, SAVE, SAVE_WHOLE], "the palette offers both");
            type({label:?}); press("Enter"); await settle();
            same([overlay.hidden, dialog.open, title.textContent, said(), accept.hidden, cancel.textContent],
              [true, true, {title:?}, ["The file is being made."], true, "Cancel"], "while it is made");
            same(asks().map(function(a){{ return a.url; }}), [{asked}], "it is asked for once");
            asks()[0].headers = {headers};
            asks()[0](true, FILE); await settle();
            same([dialog.open, said(), accept.hidden, cancel.textContent], [true, {told}, false, "Cancel"], "what is told");
            same(downloads, [], "nothing is handed over yet");
            Date.now = function(){{ return ({now} + 86400) * 1000; }};
            accept.click(); await settle();
            same([dialog.open, downloads, asks().length], [false, [[{name}, FILE]], 1], "accepting");
            same(downloads[0][1] === FILE, true, "the very bytes told of");
            same([__files.size, elapse(), __files.size], [1, [60000], 0], "they are let go of once read");
            "##,
            asked = json!(asked),
            name = json!(name),
        ));
        let claim = format!("at {address:?} accepting {asked} gives {name}");
        drive_page(&address, tz, true, &drive, &claim);
    }
}

/// The page's own requests answered by the built dash at `served`: `dash` answers one and gives the
/// bytes it answered.
fn through_the_dash(served: &str) -> String {
    format!(
        r##"
        const http = process.mainModule.require("http"), {{ Blob, Buffer }} = process.mainModule.require("buffer");
        const dash = function(answer){{ return new Promise(function(done, failed){{
          http.get("http://{served}" + answer.url, function(r){{
            const parts = [];
            r.on("data", function(part){{ parts.push(part); }});
            r.on("end", function(){{
              const body = Buffer.concat(parts), ok = r.statusCode === 200;
              answer.headers = r.headers;
              answer(ok, ok ? new Blob([body]) : body.toString(), r.statusCode); done(body); }});
          }}).on("error", failed); }}); }};
        "##
    )
}

/// GIVEN a run of a project whose built dash serves the page, WHEN its owner asks to save it and the
/// page's own request is answered by that dash, THEN the size told is that file's, accepting hands
/// over every byte the dash made and what was handed over opens on the run with nothing to ask; WHEN
/// the run the address names is not on record, THEN the dash's own words say why and nothing is handed
/// over.
#[test]
fn what_the_owner_is_handed_is_the_file_the_built_dash_made() {
    let project = temp_project();
    let state = tempfile::tempdir().unwrap();
    let started = json!({"run": ID, "spec": "specs/1-a.md"}).to_string();
    let decision = json!({ "summary": long_words() }).to_string();
    seed_run_events(
        project.path(),
        &[("RunStarted", &started), ("DecisionMade", &decision)],
    );
    let (_dash, served) = dash_over(project.path(), state.path());
    let made = http_probe(&served, &format!("{FILE}?id={ID_ASKED}")).unwrap();
    let bytes = file_in(made.as_bytes()).len();
    let kept = state.path().join("kept.html");
    let drive = over_the_asking(&format!(
        r##"
        {dash}
        Date.now = function(){{ return {WHEN} * 1000; }};
        await save();
        const body = await dash(files()[0]); await settle();
        same([body.length, said()], [{bytes}, {told}], "the size told is the file's");
        accept.click();
        same(downloads.map(function(d){{ return d[0]; }}), ["rigger-run-r 2-é&id=r1-2026-01-01.html"], "it is handed over once");
        const kept = Buffer.from(await downloads[0][1].arrayBuffer());
        same(kept.equals(body), true, "every byte of it");
        process.mainModule.require("fs").writeFileSync({kept:?}, kept);
        location.hash = "#/brief/r9"; await settle(); await save();
        await dash(files()[1]); await settle();
        same([said(), accept.hidden, cancel.textContent, downloads.length],
          [["The file could not be made: dash: no run of this project has that id"], true, "Close", 1], "a run not on record");
        "##,
        dash = through_the_dash(&served),
        told = told(ID, &format!("{:.1} MB", bytes as f64 / 1e6)),
    ));
    let page = http_probe(&served, "/console").unwrap();
    let (_, page) = split_response(page.as_bytes());
    let page = std::str::from_utf8(page).unwrap();
    let claim = "the owner is handed the file the built dash made";
    drive_this_page(page, &format!("#/brief/{ID}"), "UTC", true, &drive, claim);
    // Without node nothing was driven, so nothing was kept.
    let Ok(file) = std::fs::read_to_string(kept) else {
        return;
    };
    let opened = format!(
        r##"
        await settle();
        same(texts(el("openHeading"))[0], "specs/1-a.md", "the run is open");
        same(rows("feedLines").map(function(row){{ return row[4]; }})[1], [{words}], "its words are whole");
        same([fetched, source], [[], null], "nothing is asked");
        "##,
        words = json!(long_words()),
    );
    let claim = "the file handed over opens on its run";
    drive_this_page(&file, "", "UTC", false, &opened, claim);
}

/// GIVEN a project in a folder whose name holds what a header and a file name cannot, served by the
/// built dash, WHEN its owner asks to save the project's understanding and accepts, THEN they are
/// told the size of what that dash made, compressed as it is and not as large as what it holds, and
/// handed every byte of it, named for that folder.
#[test]
fn what_the_owner_is_handed_of_the_understanding_is_what_the_built_dash_made() {
    let holder = tempfile::tempdir().unwrap();
    let root = holder.path().join("café: 100%");
    std::fs::create_dir(&root).unwrap();
    init_repo(&root);
    // Words that take a megabyte as written and next to nothing compressed.
    let words = "so ".repeat(400_000);
    let decision = json!({"id": "d", "summary": words}).to_string();
    seed_run_events(&root, &[("DecisionMade", &decision)]);
    run_rigger_ok(&root, &["graph", "build"]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(&root, state.path());
    let kept = state.path().join("kept.html");
    let drive = over_the_asking(&format!(
        r##"
        {dash}
        Date.now = function(){{ return {WHEN} * 1000; }};
        await saveWhole();
        const body = await dash(askedUnderstanding[0]); await settle();
        same(said(), {told}.map(function(line){{ return line.replace("SIZE", (body.length / 1e6).toFixed(1) + " MB"); }}), "the size told is the file's");
        accept.click();
        same(downloads.map(function(d){{ return d[0]; }}), ["rigger-understanding-café- 100%-2026-01-01.html"], "it is handed over once");
        const kept = Buffer.from(await downloads[0][1].arrayBuffer());
        same(kept.equals(body), true, "every byte of it");
        process.mainModule.require("fs").writeFileSync({kept:?}, kept);
        "##,
        dash = through_the_dash(&served),
        told = told_whole("SIZE"),
    ));
    let page = http_probe(&served, "/console").unwrap();
    let (_, page) = split_response(page.as_bytes());
    let page = std::str::from_utf8(page).unwrap();
    let claim = "the owner is handed the understanding the built dash made";
    drive_this_page(page, "", "UTC", true, &drive, claim);
    // Without node nothing was driven, so nothing was kept.
    let Ok(file) = std::fs::read_to_string(kept) else {
        return;
    };
    let copy = copy_in(&file);
    assert_eq!(
        (&copy["project"], &copy["run"]),
        (&json!("café: 100%"), &json!(null))
    );
    assert_held_compressed(&file, &words);
}

/// GIVEN a project whose folder's name holds what a header cannot, WHEN its dash is started below that
/// folder or in a worktree of it elsewhere and asked for the understanding, THEN the answer's header
/// names the project's own folder alone, as the file itself does; and an answer that hands over no
/// understanding, for want of a graph or as a run's file, names no project.
#[test]
fn the_answer_with_the_understanding_names_its_project_from_wherever_its_dash_is_started() {
    let holder = tempfile::tempdir().unwrap();
    let root = holder.path().join("café: 100%");
    std::fs::create_dir(&root).unwrap();
    init_repo(&root);
    seed_run_events(
        &root,
        &[("RunStarted", r#"{"run":"r1","spec":"specs/1-a.md"}"#)],
    );
    let places = [
        subdirectory_of(&root),
        relocated_worktree(&root, "rigger-wt-whole"),
    ];
    let of_run = format!("{FILE}?id=r1");
    let (ok, failed) = ("HTTP/1.1 200 OK", "HTTP/1.1 500 Internal Server Error");
    // (whether the graph is built, what is asked for, the status line, the project named)
    let cases = [
        (false, UNDERSTANDING, failed, None),
        (true, UNDERSTANDING, ok, Some("caf%C3%A9: 100%25")),
        (true, &of_run, ok, None),
    ];
    let mut built = false;
    for (graph, asked, status, project) in cases {
        if graph && !built {
            run_rigger_ok(&root, &["graph", "build"]);
            built = true;
        }
        for place in &places {
            let state = tempfile::tempdir().unwrap();
            let (_dash, served) = dash_over(place, state.path());
            let raw = http_probe(&served, asked).unwrap();
            let (headers, _) = split_response(raw.as_bytes());
            assert_eq!(
                (
                    headers.lines().next(),
                    header_value(headers, "X-Rigger-Project")
                ),
                (Some(status), project),
                "{asked} at {}",
                place.display()
            );
            if project.is_some() {
                assert_eq!(copy_in(file_in(raw.as_bytes()))["project"], "café: 100%");
            }
        }
    }
}

/// A run's id that holds what no file name can: each run of such characters is one hyphen.
#[test]
fn a_files_name_holds_nothing_a_file_name_cannot() {
    let drive = over_the_asking(
        r##"
        Date.now = function(){ return 1767310200000; };
        for (const [id, named] of [["a\\b", "a-b"], ["a/b:c*d", "a-b-c-d"], ['<a>"b"|c', "-a-b-c"], ["a//b\u0001\u001f\u007fc", "a-b-c"], ["a%3Fb", "a-b"], ["../é ü.x", "..-é ü.x"]]) {
          location.hash = "#/brief/" + id; await settle(); await save();
          files().pop()(true, { size: 1 }); await settle(); accept.click();
          same(downloads.pop()[0], "rigger-run-" + named + "-2026-01-01.html", id);
        }
        "##,
    );
    let claim = "a file's name holds nothing a file name cannot";
    drive_page("#/brief/r1", "UTC", true, &drive, claim);
}

/// WHAT HANDS OVER NOTHING: cancelling, by its button or by Escape, before the file is made and after;
/// for a run's file, another run or none being opened meanwhile, which ends no asking about the
/// project's understanding; and a file that could not be made, whose reason is said as text with
/// nothing to accept. An answer to an asking that is over never speaks in a later one.
#[test]
fn a_file_is_not_handed_over_unless_its_own_asking_is_accepted() {
    let drive = over_the_asking(&format!(
        r##"
        const FILE = {{ size: 2000000 }}, MAKING = ["The file is being made."], TOLD = {told}, WHOLE = {whole};
        const last = function(){{ return files().pop(); }};
        const opens = [], show = dialog.showModal;
        dialog.showModal = function(){{ opens.push(accept.hidden); show.call(dialog); }};
        const leave = function(address){{ return function(){{ location.hash = address; }}; }};
        const ends = [["its button", function(){{ cancel.click(); }}], ["Escape", function(){{ dialog.close(); }}],
          ["another run", leave("#/brief/r2")], ["no run", leave("#/brief")], ["another view", leave("#/plan")]];
        for (const [what, end] of ends) for (const made of [false, true]) {{
          location.hash = "#/brief/r1"; await settle(); await save();
          const answer = last();
          if (made) answer(true, FILE);
          await settle(); same(said(), made ? TOLD : MAKING, what + " finds it");
          end(); await settle(); same(dialog.open, false, what + " ends it");
          if (!made) answer(true, FILE);
          await settle(); same([dialog.open, downloads], [false, []], what + " hands over nothing");
        }}
        location.hash = "#/brief/r1"; await settle(); await save();
        location.hash = "#/brief/r1?at=1"; await settle();
        same([dialog.open, said()], [true, MAKING], "another moment of the same run ends nothing");
        const old = last(); cancel.click(); await save(); const own = last();
        old(false, "why"); await settle(); same([said(), accept.hidden], [MAKING, true], "an older failure is dropped");
        own(true, FILE); await settle(); same(said(), TOLD, "and its own answer is told"); cancel.click();
        await save(); const older = last(); cancel.click(); await save(); older(true, {{ size: 5000000 }}); await settle();
        same([said(), accept.hidden], [MAKING, true], "an older file is dropped"); cancel.click();
        const failures = [["the store could not be read: <b>why</b>", function(answer, why){{ answer(false, why); }}],
          ["Failed to fetch", function(answer, why){{ answer.lost(why); }}]];
        for (const [why, fail] of failures) {{
          await save(); fail(last(), why); await settle();
          same([dialog.open, said(), accept.hidden, cancel.textContent],
            [true, ["The file could not be made: " + why], true, "Close"], "a failure is said");
          cancel.click();
        }}
        const lastWhole = function(){{ return askedUnderstanding[askedUnderstanding.length - 1]; }};
        for (const [what, end] of ends.slice(0, 2)) for (const made of [false, true]) {{
          await saveWhole();
          const answer = lastWhole(); answer.headers = {{ "x-rigger-project": "p" }};
          if (made) answer(true, FILE);
          await settle(); same(said(), made ? WHOLE : MAKING, what + " finds the understanding's");
          end(); await settle(); same(dialog.open, false, what + " ends it");
          if (!made) answer(true, FILE);
          await settle(); same([dialog.open, downloads], [false, []], what + " hands over nothing of it");
        }}
        location.hash = "#/brief/r1"; await settle(); await save(); cancel.click(); await saveWhole();
        for (const [what, end] of ends.slice(2)) {{
          end(); await settle(); same([dialog.open, said()], [true, MAKING], what + " leaves the understanding's asking");
        }}
        cancel.click(); await save(); const ofRun = last(); cancel.click(); await saveWhole();
        ofRun(true, FILE); await settle(); same([said(), accept.hidden], [MAKING, true], "a run's file is not the understanding's");
        lastWhole()(false, "dash: reading the store failed: why"); await settle();
        same([dialog.open, said(), accept.hidden, cancel.textContent],
          [true, ["The file could not be made: dash: reading the store failed: why"], true, "Close"], "its failure is said");
        cancel.click();
        same(downloads, [], "nothing was handed over");
        same(opens, Array(24).fill(true), "each asking opens with nothing to accept, though the last had a file");
        "##,
        told = told("r1", "2.0 MB"),
        whole = told_whole("2.0 MB"),
    ));
    let claim = "only an accepted asking hands over its file";
    drive_page("#/brief/r1", "UTC", true, &drive, claim);
}

/// WITH NO RUN OPEN, wherever the address leads, the current run the page is of included, choosing to
/// save says a run must be open and asks the dashboard for no file.
#[test]
fn saving_with_no_run_open_says_a_run_must_be_open() {
    for address in [
        "",
        "#/brief",
        "#/theater",
        "#/room/meeting/specs/1-a.md",
        "#/nowhere/r1",
    ] {
        let drive = over_the_asking(
            r##"
            await save();
            same([dialog.open, said(), accept.hidden, cancel.textContent],
              [true, ["A run must be open to be saved. The Briefing lists the runs to open."], true, "Close"], "what is said");
            same([files().length, downloads], [0, []], "nothing is asked for");
            "##,
        );
        let claim = format!("at {address:?} no run is open to be saved");
        drive_page(address, "UTC", true, &drive, &claim);
    }
}

/// THE PAGE BEHIND THE ASKING STANDS STILL: its keys move no view and no moment and open no palette
/// while it is asked, and do again once it is over.
#[test]
fn the_pages_own_keys_do_nothing_while_the_owner_is_asked() {
    let drive = over_the_asking(
        r##"
        const press_all = function(){ key("1"); key("ArrowLeft"); open(); return [shownViews(), location.hash, overlay.hidden]; };
        await save();
        same(press_all(), [["brief"], "#/brief/r1", true], "while it is asked");
        cancel.click();
        same(press_all(), [["theater"], "#/theater?at=1", false], "once it is over");
        "##,
    );
    let claim = "the page's keys wait while the owner is asked";
    drive_page("#/brief/r1", "UTC", true, &drive, claim);
}
