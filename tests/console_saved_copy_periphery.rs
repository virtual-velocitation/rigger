//! Periphery tests for a run saved as one file (spec 305). The built binary's dash is asked for the
//! file of a run of a real project; the route is proven to read that run alone, to refuse what it
//! cannot save whole and to hold up no other request while it makes the file; and the file's own
//! script is run under node, over the stand-in browser of `console_page` with nothing there to
//! answer it, for what a person who opens it reads. The served page is run there too, for how its
//! owner asks for the file, what they are told of it first and what they are given.

use crate::common;
use crate::console_page::{
    dash_over, drive_page, drive_this_page, json_at, over_the_palette, run_of, WHEN,
};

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

/// GIVEN a clone in a folder whose name is not UTF-8, which shares the record of another clone, WHEN
/// its dash is asked to save a run, THEN the file names that folder, with what cannot be read of its
/// name marked.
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
    let raw = http_probe(&served, &format!("{FILE}?id=r1")).unwrap();
    let copy = copy_in(file_in(raw.as_bytes()));
    assert_eq!(copy["project"], "owning-\u{fffd}-root");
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

/// WHERE AN ADDRESS INSIDE A COPY LEADS, opened at or followed in the open file: the saved run's
/// address, one of the Briefing alone, none at all and one of a view the page does not have show the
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
        ("#/court/u1/2", Some("court"), false, nothing()),
        ("#/agents/a", Some("agents"), false, nothing()),
        ("#/nowhere/r9", None, true, json!([no_view, null, null])),
    ];
    for (address, view, shows_run, said) in cases {
        for (how, opened, standing) in [
            ("opened at", address, "brief"),
            ("sent to", "#/theater", "theater"),
            ("sent to, from what is lacking,", "#/brief/r8?at=1", "brief"),
        ] {
            let follow = if how == "opened at" {
                String::new()
            } else {
                format!("location.hash = {};", json!(address))
            };
            let view = view.unwrap_or(standing);
            let drive = format!(
                r##"
                await settle(); {follow} await settle();
                same(shownViews(), [{view:?}], "the view");
                same(saidBy(["addressView", "addressHeld", "addressMoment"]), {said}, "what is said");
                const NAMES = {{ fleet: "Fleet", theater: "Theater", agents: "Agents", court: "Courtroom", map: "Knowledge", plan: "Plan" }};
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
/// palette offers the seven views and to save, and no command that leads to a moment, and each view's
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
        const VIEWS = [["fleet", "Fleet"], ["theater", "Theater"], ["agents", "Agents"], ["court", "Courtroom"],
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
    // The stand-in core steps aside for node's own, which takes turns of the event loop to answer.
    let real = format!(
        r##"
        WebAssembly.instantiate = globalThis.WebAssembly.instantiate;
        const turn = process.mainModule.require("timers").setImmediate;
        for (let i = 0; i < 10000 && location.hash === ""; i++) await new Promise(function(done){{ turn(done); }});
        {drive}"##
    );
    let claim = "a saved copy's own core offers its views and nothing that acts";
    drive_this_page(file_in(raw.as_bytes()), "", "UTC", false, &real, claim);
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

/// WHAT A COPY SAYS OF ITSELF IS SAID IN ONE WAY: each of these sentences is spelled once in the page,
/// whatever it is said of and wherever it is drawn.
#[test]
fn each_sentence_of_a_copy_is_spelled_once_in_the_page() {
    let page = served_console_body();
    for sentence in [
        "needs the dashboard.",
        "is not in this copy",
        "obody has checked this for secrets",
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

/// [`over_the_palette`] with the asking to save: `dialog`, its `accept` and `cancel`, `said`, what it
/// says line by line, `files`, the requests for a run's file, and `save`, which picks the command that
/// asks.
fn over_the_asking(drive: &str) -> String {
    over_the_palette(&format!(
        r##"
        const dialog = document.getElementById("saveDialog"), accept = document.getElementById("saveAccept");
        const cancel = document.getElementById("saveCancel");
        const said = function(){{ return texts(document.getElementById("saveSaid")); }};
        const files = function(){{ return askedRun.filter(function(a){{ return a.url.startsWith("{FILE}?"); }}); }};
        const save = async function(){{ open(); type("save"); press("Enter"); await settle(); }};
        {drive}"##
    ))
}

/// What the owner is told of the file of the run `id`, `size` large, before it is handed over.
fn told(id: &str, size: &str) -> Value {
    json!([
        format!("The file of the run {id} is {size}."),
        "It holds the run's account, its story and its feed with the whole words of every line.",
        "Know that nobody has checked this for secrets, and that the words of every record are saved as recorded, with nothing masked. Those words can hold paths on this machine.",
    ])
}

/// GIVEN an open run, WHEN its owner looks for a way to save it, THEN nothing of saving is drawn until
/// the palette offers it; WHEN they ask, THEN the file is asked for once, the page says it is being
/// made, and then how large it is, what it holds and what nobody checked, with nothing handed over;
/// WHEN they accept, THEN those same bytes are handed over once, named for the run and the day it is
/// where they are, and let go of later.
#[test]
fn the_owner_of_an_open_run_is_told_of_its_file_and_accepting_hands_it_over() {
    // Late on 1 January 2026 UTC, and just before the day after.
    let (late, midnight) = (WHEN, 1_767_312_000);
    // (the run, the file's bytes, the size told, the moment, the zone, the file's name)
    let cases = [
        ("r1", 1_449_999, "1.4 MB", late, "UTC", "2026-01-01"),
        ("r1", 1_460_000, "1.5 MB", late, "Asia/Tokyo", "2026-01-02"),
        ("r1", 1_000_000, "1.0 MB", midnight - 1, "UTC", "2026-01-01"),
        ("r1", 23_000_000, "23.0 MB", midnight, "UTC", "2026-01-02"),
        (ID, 2_000_000, "2.0 MB", 1_792_000_000, "UTC", "2026-10-14"),
    ];
    for (id, bytes, size, now, tz, day) in cases {
        let named = if id == ID { "r 2-é&id=r1" } else { id };
        let asked = if id == ID { ID_ASKED } else { id };
        let drive = over_the_asking(&format!(
            r##"
            Date.now = function(){{ return {now} * 1000; }};
            const FILE = {{ size: {bytes} }};
            same([dialog.open, said(), files().length], [false, [""], 0], "nothing of saving is drawn");
            open(); same(shown(), [picked(PLAN), AGENT, SAVE], "the palette offers it");
            press("ArrowUp"); press("Enter"); await settle();
            same([overlay.hidden, dialog.open, said(), accept.hidden, cancel.textContent],
              [true, true, ["The file is being made."], true, "Cancel"], "while it is made");
            same(files().map(function(a){{ return a.url; }}), ["{FILE}?id={asked}"], "it is asked for once");
            files()[0](true, FILE); await settle();
            same([dialog.open, said(), accept.hidden, cancel.textContent], [true, {told}, false, "Cancel"], "what is told");
            same(downloads, [], "nothing is handed over yet");
            Date.now = function(){{ return ({now} + 86400) * 1000; }};
            accept.click(); await settle();
            same([dialog.open, downloads, files().length], [false, [["rigger-run-{named}-{day}.html", FILE]], 1], "accepting");
            same(downloads[0][1] === FILE, true, "the very bytes told of");
            same([__files.size, elapse(), __files.size], [1, [60000], 0], "they are let go of once read");
            "##,
            told = told(id, size),
        ));
        let claim =
            format!("the owner is told of the file of {id:?} and accepting gives {named}-{day}");
        drive_page(&format!("#/brief/{id}"), tz, true, &drive, &claim);
    }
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
        const http = process.mainModule.require("http"), {{ Blob, Buffer }} = process.mainModule.require("buffer");
        const dash = function(answer){{ return new Promise(function(done, failed){{
          http.get("http://{served}" + answer.url, function(r){{
            const parts = [];
            r.on("data", function(part){{ parts.push(part); }});
            r.on("end", function(){{
              const body = Buffer.concat(parts), ok = r.statusCode === 200;
              answer(ok, ok ? new Blob([body]) : body.toString(), r.statusCode); done(body); }});
          }}).on("error", failed); }}); }};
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
/// another run or none being opened meanwhile; and a file that could not be made, whose reason is said
/// as text with nothing to accept. An answer to an asking that is over never speaks in a later one.
#[test]
fn a_file_is_not_handed_over_unless_its_own_asking_is_accepted() {
    let drive = over_the_asking(&format!(
        r##"
        const FILE = {{ size: 2000000 }}, MAKING = ["The file is being made."], TOLD = {told};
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
        same(downloads, [], "nothing was handed over");
        same(opens, Array(16).fill(true), "each asking opens with nothing to accept, though the last had a file");
        "##,
        told = told("r1", "2.0 MB"),
    ));
    let claim = "only an accepted asking hands over its file";
    drive_page("#/brief/r1", "UTC", true, &drive, claim);
}

/// WITH NO RUN OPEN, wherever the address leads, the current run the page is of included, choosing to
/// save says a run must be open and asks the dashboard for no file.
#[test]
fn saving_with_no_run_open_says_a_run_must_be_open() {
    for address in ["", "#/brief", "#/theater", "#/court/u1/2", "#/nowhere/r1"] {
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
