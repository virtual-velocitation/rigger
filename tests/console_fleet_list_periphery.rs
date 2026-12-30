//! Periphery tests for spec 302: the console's Fleet tab lists the projects with a live rigger on
//! this machine. The built binary's dash is asked for them over a sandboxed instance registry, the
//! open project registered by a real courier; and the served page's own script is run under node,
//! over the stand-in browser of `console_page`, for what a person reads of each project, what reads
//! with none listed or no answer, and when the page asks again. The address that names a listed
//! project opens the dash's own console (spec 307).

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::{init_event_log, rigger_command, rigger_file};
use common::fixtures::{git_init_quiet, subdirectory_of, temp_git_project_with_commit};
use common::git::{nested_worktree, relocated_worktree};
use common::served::{http_probe, page_blocks, served_console_body};
use rigger::registry::{self, Instance, StoreIdentity, Writer};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The route the page asks for the list.
const INSTANCES: &str = "/api/instances";

/// A project at `base/at`, its own git repo with a store, the last part of `at` its name.
fn project(base: &Path, at: &str) -> PathBuf {
    let root = base.canonicalize().unwrap().join(at);
    std::fs::create_dir_all(&root).unwrap();
    git_init_quiet(&root);
    init_event_log(&root);
    root
}

/// The path of the embedded log of the project at `root`.
fn store_of(root: &Path) -> String {
    root.join(".rigger/events.db").to_str().unwrap().to_string()
}

/// The registry entry a driver of the project `name` at `root` writes, heard from at `heard_ms`.
fn entry(name: &str, root: &Path, heard_ms: u64) -> Instance {
    Instance {
        project: name.to_string(),
        root: root.to_str().unwrap().to_string(),
        store: StoreIdentity::Local {
            path: store_of(root),
        },
        heartbeat_ms: heard_ms,
        writer: Writer::Driver,
    }
}

/// WHAT THE LIST IS OF: the projects heard from within the window, each with its name, folder,
/// store and age, the open one marked by its folder and store and not by its name, which another
/// project has too. A project past the window is not listed; with the open project past it no row
/// is marked; and with every project past it none is listed.
#[test]
fn the_built_dash_lists_the_live_projects_and_marks_the_open_one() {
    let base = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let registry_dir = registry::instances_dir(state.path());
    let [open, namesake, zeta, gone] =
        ["a/app", "b/app", "zeta", "gone"].map(|at| project(base.path(), at));

    // The open project's entry is the one a courier of its own writes.
    let emitted = rigger_command(
        &open,
        &["emit", "DecisionMade", r#"{"id":"d","summary":"s"}"#],
        &[],
        state.path(),
    )
    .output()
    .expect("run rigger emit");
    assert!(emitted.status.success(), "{emitted:?}");

    let now = registry::now_ms();
    let past = now - registry::DEFAULT_IDLE_MS - 60_000;
    let write = |name: &str, root: &Path, heard_ms: u64| {
        registry::write(&registry_dir, &entry(name, root, heard_ms)).unwrap();
    };
    write("app", &namesake, now - 61_000);
    write("zeta", &zeta, now);
    write("gone", &gone, past);

    let (_dash, served) = dash_over(&open, state.path());
    let row = |name: &str, root: &Path, is_open: bool| {
        json!([name, root.to_str().unwrap(), store_of(root), is_open])
    };
    let listed = || -> (Vec<Value>, Vec<u64>) {
        let answer = json_at(&served, INSTANCES);
        let rows = answer["instances"].as_array().expect("a list").clone();
        rows.iter()
            .map(|r| {
                let age = r["age_secs"].as_u64().expect("an age");
                (json!([r["project"], r["root"], r["store"], r["open"]]), age)
            })
            .unzip()
    };

    let (rows, ages) = listed();
    assert_eq!(
        rows,
        [
            row("app", &open, true),
            row("app", &namesake, false),
            row("zeta", &zeta, false),
        ]
    );
    assert!((61..120).contains(&ages[1]), "heard from: {ages:?}");

    write("app", &open, past);
    assert_eq!(
        listed().0,
        [row("app", &namesake, false), row("zeta", &zeta, false)],
        "the open project not heard from"
    );

    write("app", &namesake, past);
    write("zeta", &zeta, past);
    assert_eq!(json_at(&served, INSTANCES), json!({"instances": []}));
}

/// AN ADDRESS NAMING A LISTED PROJECT (spec 307): given another project live on this machine, when
/// the dash's address names it by the id the list gives, then the console answers as at `/console`,
/// its header naming the dash's own project.
#[test]
fn an_address_naming_a_listed_project_opens_the_console_of_the_dashs_own() {
    let base = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let [own, other] = ["own", "other"].map(|at| project(base.path(), at));
    let listed = entry("other", &other, registry::now_ms());
    registry::write(&registry::instances_dir(state.path()), &listed).unwrap();

    let (_dash, served) = dash_over(&own, state.path());
    let id = json_at(&served, INSTANCES)["instances"][0]["id"].clone();
    assert_eq!(id, json!(listed.id()));

    let at = |target: &str| http_probe(&served, target).expect("the dash answers");
    let named = at(&format!("/?instance={}", listed.id()));
    let (_, header) = (named.split_once(r#"aria-label="Project"><option>"#)).expect("the header");
    assert_eq!(header.split_once("</option>").unwrap().0, "own");
    assert_eq!(named, at("/console"));
}

/// `drive` with the answers it hands the page: `ONE`, one project, and `TWO`, that one and the
/// open project, whose every field carries markup, and `NOW`, 23:30 on 1 January 2026 UTC, which is
/// the clock the page reads. `listed` is each row's cells, and `when` the time `age` seconds ago as
/// the reader's zone says it.
fn over_the_answers(drive: &str) -> String {
    let row = |text: &str, age: u64, open: bool| {
        let of = |field: &str| format!("{field} {text}");
        json!({"id": "x", "project": of("name"), "root": of("folder"), "kind": "local",
               "store": of("store"), "age_secs": age, "open": open})
    };
    let one = row("plain", 45, false);
    let open = row("<img src=x onerror=alert(1)>", 840, true);
    format!(
        r#"const NOW = 1767310200000, ONE = {}, TWO = {};
        Date.now = function(){{ return NOW; }};
        const listed = function(){{ return document.getElementById("fleet").kids
          .map(function(tr){{ return tr.kids.map(texts); }}); }};
        const shows = function(){{ const none = document.getElementById("fleetNone");
          return [none.hidden ? null : none.textContent, document.getElementById("fleetTable").hidden]; }};
        const when = function(age){{ return new Date(NOW - age * 1000).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ }}); }};
        {drive}"#,
        json!({"instances": [one]}),
        json!({"instances": [open, one]}),
    )
}

/// WHAT A ROW READS, in two zones and whether or not the run loads: the name, with the open project
/// said to be it, the folder, the store it is read from and when it was last heard from in the
/// reader's own zone, each as the text it is, in the order answered; and above the list that a
/// project not heard from in the window is not listed.
#[test]
fn the_fleet_lists_each_project_as_text_with_the_open_one_marked() {
    assert_eq!(
        registry::DEFAULT_IDLE_MS,
        15 * 60 * 1000,
        "the window the page words"
    );
    let drive = over_the_answers(
        r#"
        same(document.getElementById("fleetBound").textContent,
          "Projects with a live rigger on this machine. A project not heard from in the last fifteen minutes is not listed.",
          "the window");
        same([askedFleet.length, listed(), shows()], [1, [], [null, true]], "before an answer");
        askedFleet[0](true, TWO); await settle();
        const M = "<img src=x onerror=alert(1)>";
        same(listed(), [
          [["name " + M, "the open project"], ["folder " + M], ["store " + M], [when(840)]],
          [["name plain"], ["folder plain"], ["store plain"], [when(45)]],
        ], "the rows");
        same(shows(), [null, false], "the list shows");
        "#,
    );
    for (tz, boots) in [("Asia/Tokyo", true), ("America/New_York", false)] {
        let claim = format!("the Fleet lists the projects as {tz} reads them");
        drive_page("#/fleet", tz, boots, &drive, &claim);
    }
}

/// A PROJECT'S ROW FITS THE WINDOW: a folder and a store wrap where they are long, in place of the
/// one line the shared list keeps such a cell on, so when the project was last heard from is not
/// pushed out of sight; and the name breaks between its words and never inside one.
#[test]
fn a_long_folder_or_store_wraps_and_the_name_keeps_its_words_whole() {
    let style = page_blocks(&served_console_body(), "style").join("\n");
    let rules: Vec<&str> = style.lines().map(str::trim).collect();
    for rule in [
        "#fleet td:first-child{overflow-wrap:break-word}",
        "#fleet td:nth-child(2),#fleet td:nth-child(3){white-space:normal}",
    ] {
        assert!(rules.contains(&rule), "the page has no style {rule}");
    }
}

/// WHAT STANDS IN THE LIST'S PLACE: that none has a live rigger, or why the list could not be read,
/// which never reads as none; and each gives way to the list once one is answered.
#[test]
fn the_fleet_says_that_none_is_listed_or_why_it_could_not_be_read() {
    let drive = over_the_answers(
        r#"
        await settle();
        const NONE = ["No project has a live rigger on this machine.", true];
        const answers = [
          [function(a){ a(true, { instances: [] }); }, NONE, 0],
          [function(a){ a(true, ONE); }, [null, false], 1],
          [function(a){ a(false, "no registry"); }, ["The projects could not be read: no registry", true], 1],
          [function(a){ a(true, TWO); }, [null, false], 2],
          [function(a){ a.lost("Failed to fetch"); }, ["The projects could not be read: Failed to fetch", true], 2],
          [function(a){ a(true, { instances: [] }); }, NONE, 0],
        ];
        for (let i = 0; i < answers.length; i++) {
          const [answer, shown, rows] = answers[i];
          answer(askedFleet[i]); await settle();
          same([shows(), listed().length], [shown, rows], "answer " + i);
          same(failures("fleet").length, 0, "said in its own words");
          __waits.shift().f();
        }
        "#,
    );
    drive_page(
        "#/fleet",
        "UTC",
        true,
        &drive,
        "the Fleet's words in place of a list",
    );
}

/// WHAT A PERSON READS OF THE BUILT DASH: from wherever in the project it is opened, the page's rows
/// over the dash's own answer say the folder and the store of the project itself, and mark the entry
/// of the store the dash reads, though the same folder is listed over another store too. A shared
/// store is told by its address, whatever credentials the project opens it with. Each was heard
/// from a minute inside the window, and is listed.
#[test]
fn the_fleet_reads_the_built_dashs_own_answer_from_wherever_it_is_opened() {
    // (where the dash is opened, the directory that placement makes, the store the project selects,
    // the project marked as open)
    type Placement = (
        &'static str,
        fn(&Path) -> PathBuf,
        Option<&'static str>,
        &'static str,
    );
    const SHARED: &str = "kurrentdb://admin:hunter2@127.0.0.1:9?tls=false";
    let placements: [Placement; 5] = [
        ("the root", Path::to_path_buf, None, "local"),
        ("a subdirectory", subdirectory_of, None, "local"),
        (
            "a nested worktree",
            |root| nested_worktree(root, "rigger-wt-fleet"),
            None,
            "local",
        ),
        (
            "a relocated worktree",
            |root| relocated_worktree(root, "rigger-wt-fleet"),
            None,
            "local",
        ),
        ("a shared store", Path::to_path_buf, Some(SHARED), "shared"),
    ];
    for (placement, place, conn, marked) in placements {
        let repo = temp_git_project_with_commit();
        let root = repo.path().canonicalize().unwrap();
        init_event_log(&root);
        if let Some(conn) = conn {
            std::fs::write(rigger_file(&root, "store.conn"), conn).unwrap();
        }
        let state = tempfile::tempdir().unwrap();
        let registry_dir = registry::instances_dir(state.path());
        let heard_ms = registry::now_ms() - registry::DEFAULT_IDLE_MS + 60_000;
        let local = entry("local", &root, heard_ms);
        let shared = Instance {
            store: StoreIdentity::Shared {
                endpoint: "kurrentdb://127.0.0.1:9".to_string(),
            },
            ..entry("shared", &root, heard_ms)
        };
        for instance in [&local, &shared] {
            registry::write(&registry_dir, instance).unwrap();
        }

        let (_dash, served) = dash_over(&place(&root), state.path());
        let answer = json_at(&served, INSTANCES);
        let row = |name: &str, store: &str, at: usize| {
            let said = if name == marked {
                json!([name, "the open project"])
            } else {
                json!([name])
            };
            let age = &answer["instances"][at]["age_secs"];
            assert!((840..900).contains(&age.as_u64().unwrap()), "{answer}");
            format!(
                "[{said}, [{}], [{}], [when({age})]]",
                json!(root),
                json!(store)
            )
        };
        let drive = over_the_answers(&format!(
            r#"askedFleet[0](true, {answer}); await settle();
            same(listed(), [{}, {}], "the rows");"#,
            row("local", &store_of(&root), 0),
            row("shared", "kurrentdb://127.0.0.1:9", 1),
        ));
        let claim = format!("the Fleet reads the built dash's answer, opened from {placement}");
        drive_page("#/fleet", "UTC", true, &drive, &claim);
    }
}

/// WHEN THE PAGE ASKS: when the tab is shown, and again by itself within fifteen seconds of each
/// answer while it stays shown; not while it is hidden; and with one request and one wait at a
/// time however often it is shown.
#[test]
fn the_fleet_asks_again_by_itself_only_while_it_is_shown() {
    let drive = over_the_answers(
        r#"
        await settle();
        tab("fleet"); tab("fleet");
        same([askedFleet.length, __waits.length], [1, 0], "one request under way");
        same(askedFleet[0].url, "/api/instances", "what is asked");
        askedFleet[0](true, ONE); await settle();
        same(__waits.map(function(w){ return w.ms; }), [10000], "one wait");

        __waits.shift().f();
        same(askedFleet.length, 2, "asked again by itself");
        askedFleet[1](false, "no registry"); await settle();
        same(__waits.length, 1, "and after a failure too");

        tab("fleet");
        same([askedFleet.length, __waits.length], [3, 0], "shown again asks now, in place of the wait");
        askedFleet[2](true, ONE); await settle();
        same(__waits.length, 1, "one wait still");

        tab("brief");
        __waits.shift().f();
        same([askedFleet.length, __waits.length], [3, 0], "hidden, it stops");

        tab("fleet");
        same(askedFleet.length, 4, "shown, it goes on");
        tab("brief");
        askedFleet[3](true, TWO); await settle();
        __waits.shift().f();
        same([askedFleet.length, __waits.length], [4, 0], "hidden while asking");
        "#,
    );
    drive_page(
        "#/fleet",
        "UTC",
        true,
        &drive,
        "the Fleet keeps current while shown",
    );
}
