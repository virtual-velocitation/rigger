//! Periphery tests for a project's understanding saved as one file (spec 306). The dash is asked for
//! the file over a real project and over parts a test hands it: it holds what each part's own route
//! answers, from one read of each, it is refused where a part cannot be read, and no other request
//! waits while it is made. The file's own script is run under node, over the stand-in browser of
//! `console_page` with nothing there to answer it, for what a person who opens it reads, where an
//! address inside it leads and what it says needs the dashboard. How large the file is over a large
//! memory is held here too (spec 309).

use crate::common;
use crate::console_page::{
    all_text_of, assert_held_compressed, assert_whole_in_itself, copy_in, drive_page,
    drive_this_page, escaped, file_in, now, over_its_own_core, over_the_palette, read_label,
    run_of, with_a_script_in, MARKED_WORDS, WHEN,
};

use common::fixtures::{
    at, decision, ev_at, ev_value, kinded_def_node, lens_finding, node_with_attrs,
    one_community_graph, open_obligation, stamped, started, HandBuiltLog, ONE_COMMUNITY,
};
use common::served::{
    memory_in, memory_of, raw_answer, served_console_body, serving_understanding, split_response,
    PROJECT,
};
use rigger::code_view::{Compared, Tests};
use rigger::contextgraph::part::Standing;
use rigger::contextgraph::{Graph, KIND_FILE, TYPE_LESSON_LEARNED};
use rigger::dash::{GraphLabel, GraphRead, OwedView, RunsView};
use rigger::eventstore::Event;
use rigger::run::list::Archive;
use rigger::spawn::META_SPAWN;
use rigger_domain::code_graph::LANG_ATTR;
use rigger_domain::composed::Label;
use serde_json::{json, Map, Value};
use std::net::SocketAddr;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// The route that makes the file.
const FILE: &str = "/api/console/understanding/file";

/// The routes whose answers the file holds; a record's takes its id after it.
const SYSTEM: &str = "/api/console/system";
const GROUPS: &str = "/api/console/groups?lens=code&tests=exclude";
const MEMORY: &str = "/api/console/memory";
const HISTORICAL: &str = "/api/console/memory?historical=yes";
const RUNS: &str = "/api/console/runs";
const OWED: &str = "/api/console/owed";
const RECORD: &str = "/api/console/memory/record?id=";

/// A record's id that must be escaped to stand in a request and in an address.
const ODD: &str = "d/1 %2F?<b>&at=2#x";

/// What a copy says of a place its record names that the code no longer held.
const GONE: &str = "not in the code when this was saved";

/// How many records the memory of these tests holds in force: one more than its list first shows.
const IN_FORCE: usize = 101;

/// The memory of these tests, the oldest first: one decision that [`ODD`] replaced, the rest in force,
/// and one lesson of no id.
fn records() -> Vec<Event> {
    let ruling = |n: usize| {
        let id = format!("d-{n}");
        let governs: &[&str] = if n == 1 { &["src/a.rs"] } else { &[] };
        decision(json!({"id": id, "summary": format!("{id} is so"), "governs": governs}))
    };
    let mut records: Vec<Event> = (0..=IN_FORCE - 2).map(ruling).collect();
    records.push(ev_value(
        TYPE_LESSON_LEARNED,
        json!({"id": "", "summary": "of no id"}),
    ));
    records.push(decision(
        json!({"id": ODD, "summary": MARKED_WORDS, "supersedes": "d-0",
        "governs": ["src/a.rs:3", "d-1", "src/gone.rs"]}),
    ));
    records
}

/// Each of [`records`] by its id and its summary, the newest first.
fn told_newest_first() -> Vec<(String, String)> {
    let rulings = (0..=IN_FORCE - 2)
        .rev()
        .map(|n| (format!("d-{n}"), format!("d-{n} is so")));
    [(ODD, MARKED_WORDS), ("", "of no id")]
        .map(|(id, summary)| (id.to_string(), summary.to_string()))
        .into_iter()
        .chain(rulings)
        .collect()
}

/// What the dash of these tests reads of each part, or why it cannot.
#[derive(Clone)]
struct Reads {
    graph: GraphLabel,
    runs: Result<Archive, String>,
    owed: Result<(), String>,
    memory: Result<(), String>,
    places: Result<(), String>,
}

/// Every part read.
fn whole() -> Reads {
    Reads {
        graph: read_label(Compared::Overlaid(0), 0),
        runs: Ok(Archive::Read),
        owed: Ok(()),
        memory: Ok(()),
        places: Ok(()),
    }
}

/// The address of a dash over `reads` and the memory of [`records`], and each read made of a part so
/// far.
fn serving(reads: Reads) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    serving_memory(reads, records())
}

/// [`serving`] over the memory of `records`, the oldest first, each recorded a minute after the one
/// before it.
fn serving_memory(reads: Reads, records: Vec<Event>) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let made = Arc::new(Mutex::new(Vec::new()));
    let note = |part: &'static str| {
        let made = Arc::clone(&made);
        move |of: &str| made.lock().unwrap().push(format!("{part}{of}"))
    };
    let (graph, runs, owed) = (note("graph"), note("runs"), note("owed"));
    let (memory, places) = (note("memory"), note("places "));
    let Reads {
        graph: label,
        runs: archive,
        owed: due,
        memory: kept,
        places: stand,
    } = reads;
    // Why no place can be told, while the code is withheld.
    let untold = match &label {
        GraphLabel::Read(label) if label.compared.withholds_code() => Some(label.to_string()),
        _ => None,
    };
    let recorded = |(minute, mut record): (u64, Event)| {
        record.recorded_at = at(WHEN + 60 * minute);
        record
    };
    let records = (0..).zip(records).map(recorded).collect();
    let log = HandBuiltLog::new("run", records);
    let addr = serving_understanding(
        move |instance, tests, resolution| {
            assert_eq!((instance, tests, resolution), (None, Tests::Exclude, 1.0));
            graph("");
            let of = |name: &str| node_with_attrs(name, KIND_FILE, &[(LANG_ATTR, "rust")]);
            let parts = ["src/a.rs::f", "src/b.rs::g"].map(|id| kinded_def_node(id, "function"));
            let mut read = one_community_graph(ONE_COMMUNITY, parts.to_vec());
            read.nodes.extend([of("src/a.rs"), of("src/b.rs")]);
            GraphRead {
                graph: read,
                tests_hidden: 4,
                withheld: Graph::default(),
                label: Some(label.clone()),
            }
        },
        move || {
            runs("");
            let events = vec![
                ev_at(
                    0,
                    "RunStarted",
                    json!({"run": "r/1", "spec": "specs/1-a.md"}),
                ),
                ev_at(0, "DagRecorded", json!({"units": ["u1"]})),
                ev_at(0, "UnitStarted", json!({"id": "u1"})),
                ev_at(0, "UnitIntegrated", json!({"id": "u1"})),
            ];
            let events = run_of(events, Archive::Read, true).events;
            archive
                .clone()
                .map(|archive| RunsView::of(&events, archive))
        },
        move || {
            owed("");
            let open = || vec![open_obligation("o-1", "due", "lead", 3661)];
            (due.clone()).map(|()| OwedView::of(open(), 0, at(WHEN), None, "the bound".to_string()))
        },
        move || {
            memory("");
            kept.clone().map(|()| memory_in(&log))
        },
        move |ids| {
            places(&ids.join(" "));
            let standing = |id: &String| match (&untold, id.as_str()) {
                (Some(why), _) => Standing::Untold { why: why.clone() },
                (None, "src/gone.rs") => Standing::Gone,
                (None, _) => Standing::Part,
            };
            stand.clone().map(|()| ids.iter().map(standing).collect())
        },
    );
    (addr, made)
}

/// The file a dash over `reads` makes.
fn file_of(reads: Reads) -> String {
    file_in(&raw_answer(serving(reads).0, FILE)).to_string()
}

/// The JSON the dash at `addr` answers `target` with.
fn answer(addr: SocketAddr, target: &str) -> Value {
    let raw = raw_answer(addr, target);
    let (headers, body) = split_response(&raw);
    assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"), "{target}");
    serde_json::from_slice(body).unwrap()
}

/// What `ask` answers of every part the file holds, each under the address the file holds it by: the
/// two lists of the memory whole, and every record the longer one lists.
fn every_answer(ask: impl Fn(&str) -> Value) -> Map<String, Value> {
    let mut held = Map::new();
    for (address, target) in [
        (SYSTEM, SYSTEM.to_string()),
        (GROUPS, GROUPS.to_string()),
        (MEMORY, format!("{MEMORY}?shown=1000")),
        (HISTORICAL, format!("{HISTORICAL}&shown=1000")),
        (RUNS, RUNS.to_string()),
        (OWED, OWED.to_string()),
    ] {
        held.insert(address.to_string(), ask(&target));
    }
    for row in held[HISTORICAL]["records"].as_array().unwrap().clone() {
        let id = row["id"].as_str().unwrap();
        held.insert(
            format!("{RECORD}{id}"),
            ask(&format!("{RECORD}{}", escaped(id))),
        );
    }
    held
}

/// What `drive` hands `keep` as it is driven against `page`, opened at the map, the dash behind it
/// answering when `boots`; `claim` is what it proves. None where there is no node to run it.
fn kept_by(page: &str, boots: bool, drive: &str, claim: &str) -> Option<Value> {
    let place = tempfile::tempdir().unwrap();
    let place = place.path().join("kept.json");
    let drive = format!(
        r##"
        const keep = function(kept){{ process.mainModule.require("fs").writeFileSync({place:?}, JSON.stringify(kept)); }};
        {drive}"##
    );
    drive_this_page(page, "#/map", "UTC", boots, &drive, claim);
    let kept = std::fs::read_to_string(place).ok()?;
    Some(serde_json::from_str(&kept).unwrap())
}

/// What the file `file` gives a view that asks for each of `addresses`, as [`every_answer`] names them,
/// under that address. None where there is no node to run it.
fn answers_in<'a>(file: &str, addresses: impl IntoIterator<Item = &'a String>) -> Option<Value> {
    let asked = |address: &'a String| match address.strip_prefix(RECORD) {
        Some(id) => (address, format!("{RECORD}{}", escaped(id))),
        None => (address, address.clone()),
    };
    let asked: Vec<(&String, String)> = addresses.into_iter().map(asked).collect();
    let drive = format!(
        r##"
        await settle();
        const answers = {{}};
        for (const [address, url] of {asked}) answers[address] = await window.page.askJson(url);
        same([fetched, source], [[], null], "nothing is asked of a server");
        keep(answers);"##,
        asked = json!(asked),
    );
    let page = with_a_script_in(file, &["map"], "window.page = page;");
    kept_by(&page, false, &drive, "a view is given what the file holds")
}

/// `held`, what a dash answers, as the file it makes holds it: the system's account names the project's
/// folder, at `path`, by its `name` alone.
fn named_by_folder(mut held: Map<String, Value>, path: &str, name: &str) -> Map<String, Value> {
    let worktree = &mut held[SYSTEM]["label"]["worktree"];
    assert_eq!(worktree, path);
    *worktree = json!(name);
    held
}

/// GIVEN a memory longer than its list first shows, WHEN the dash is asked for the project's
/// understanding, THEN the answer is one page whose length is said, of the project and of this moment
/// and of no run, that gives a view just what each part's own route answers, its folder by name, each
/// list of the memory whole and the page of every record of it; and each part was read once for it, the
/// places of all its records together.
#[test]
fn the_file_holds_what_each_parts_route_answers_from_one_read_of_each() {
    let (addr, made) = serving(whole());
    let before = now();
    let raw = raw_answer(addr, FILE);
    let file = file_in(&raw);
    let copy = copy_in(file);
    let mut made = made.lock().unwrap().clone();
    made.sort();
    let once = [
        "graph",
        "memory",
        "owed",
        "places src/a.rs src/gone.rs",
        "runs",
    ];
    assert_eq!(made, once, "each part is read once");
    let saved = copy["saved"].as_u64().unwrap();
    assert!((before..=now()).contains(&saved), "{saved}");
    assert_eq!(
        json!([copy["project"], copy["run"]]),
        json!([PROJECT, null])
    );

    let held = every_answer(|target| answer(addr, target));
    assert_eq!(held.len(), 6 + IN_FORCE + 1);
    let listed = |of: &str| held[of]["records"].as_array().unwrap().len();
    assert_eq!(
        [listed(MEMORY), listed(HISTORICAL)],
        [IN_FORCE, IN_FORCE + 1]
    );
    let held = named_by_folder(held, "the worktree", PROJECT);
    if let Some(given) = answers_in(file, held.keys()) {
        assert_eq!(given, Value::Object(held));
    }
}

/// EACH RECORD IS HELD ONCE, and told apart by its place in the memory, never by its id or its words:
/// the file holds the words of each record as often as records of the memory say them, and gives a view
/// whole what the dash answers for both lists and every record's page, the records in the same order,
/// though two say other words under one id, two the same words under one id at different times, and one
/// is of no id; though an id is the name of what every object of the page has; and though words are
/// outside ASCII or would end the script that holds them. What no record carries the id of is refused
/// as not in the copy.
#[test]
fn the_file_holds_the_words_of_each_record_once_and_gives_every_answer_whole() {
    let ruling = |id: &str, summary: &str, supersedes: Option<&str>| {
        let places = ["src/a.rs", "src/gone.rs", "twin"];
        let mut body = json!({"id": id, "summary": summary, "governs": places, "by": "mia"});
        if let Some(old) = supersedes {
            body["supersedes"] = json!(old);
        }
        decision(body)
    };
    let odd = vec![
        ruling("twin", "the first of two under one id", None),
        ruling("old", "replaced twice over", None),
        ruling("twin", "the second of two under one id", None),
        ruling("again", "said twice alike", None),
        ruling("__proto__", "as an object\u{2028}inherits", Some("old")),
        ruling("again", "said twice alike", None),
        stamped(lens_finding("f-1"), ["run-1", "/work/a", "host", "console"]),
        ruling("toString", "é → 日本 🦀 \"said\" \\", Some("old")),
        ev_value(
            TYPE_LESSON_LEARNED,
            json!({"id": "", "summary": "a lesson of no id"}),
        ),
        ruling(ODD, MARKED_WORDS, Some("__proto__")),
    ];
    // (the memory, how many of its records are in force, how many pages they have)
    for (memory, in_force, pages) in [
        (records(), IN_FORCE, IN_FORCE + 1),
        (odd, 6, 8),
        (vec![], 0, 0),
    ] {
        let every = memory.len();
        let (addr, _) = serving_memory(whole(), memory);
        let raw = raw_answer(addr, FILE);
        let file = file_in(&raw);
        let held = every_answer(|target| answer(addr, target));
        let listed = |of: &str| held[of]["records"].as_array().unwrap();
        assert_eq!(
            [listed(MEMORY).len(), listed(HISTORICAL).len(), held.len()],
            [in_force, every, 6 + pages],
            "premise"
        );

        let kept = copy_in(file)["answers"].to_string();
        for row in listed(HISTORICAL) {
            let saying = listed(HISTORICAL)
                .iter()
                .filter(|r| r["summary"] == row["summary"]);
            let words = row["summary"].to_string();
            assert_eq!(kept.matches(&words).count(), saying.count(), "{words}");
        }

        let held = named_by_folder(held, "the worktree", PROJECT);
        if let Some(given) = answers_in(file, held.keys()) {
            assert_eq!(given, Value::Object(held));
        }
        let drive = r##"
            await settle();
            for (const id of ["constructor", "hasOwnProperty", "no/one"]) {
              const refused = await window.page.askJson(window.page.recordAsked(id)).then(function(){ return null; }, function(e){ return e.status; });
              same(refused, 404, "a record of the id " + id);
            }"##;
        let page = with_a_script_in(file, &["map"], "window.page = page;");
        let claim = "an id no record of the memory carries is not in the copy";
        drive_this_page(&page, "#/map", "UTC", false, drive, claim);
    }
}

/// WHAT CANNOT BE READ IS NOT SAVED: with any one part unread, or no telling where the places its
/// records name stand, the answer says why, in the words that part's own route has for it, and hands
/// over no page.
#[test]
fn an_understanding_with_a_part_that_cannot_be_read_makes_no_file() {
    let why = || Err("no <b>way</b>".to_string());
    let store = "dash: reading the store failed: no <b>way</b>";
    let unread = GraphLabel::Unread("no graph has been built at x".to_string());
    // (what is read, why it is refused)
    let cases = [
        (
            Reads {
                graph: unread,
                ..whole()
            },
            "no graph has been built at x",
        ),
        (
            Reads {
                runs: why().map(|()| Archive::Read),
                ..whole()
            },
            store,
        ),
        (
            Reads {
                owed: why(),
                ..whole()
            },
            store,
        ),
        (
            Reads {
                memory: why(),
                ..whole()
            },
            store,
        ),
        (
            Reads {
                places: why(),
                ..whole()
            },
            "no <b>way</b>",
        ),
    ];
    for (reads, said) in cases {
        let raw = raw_answer(serving(reads).0, FILE);
        let (headers, body) = split_response(&raw);
        let status = "HTTP/1.1 500 Internal Server Error";
        assert_eq!(
            (headers.lines().next(), std::str::from_utf8(body).unwrap()),
            (Some(status), said)
        );
    }
}

/// NO PATH ON THIS MACHINE STANDS IN THE FILE OUTSIDE THE WORDS OF A RECORD: wherever an answer gives the
/// path of the project's folder, the file has that folder's name in its place and all else as answered:
/// in the system's account, in why the code is withheld and in why it cannot be told where a record's
/// place stands. The answers themselves go on giving it. A read that names no folder leaves every other
/// word as it is.
#[test]
fn the_file_names_the_projects_folder_where_an_answer_gives_its_path() {
    const PATH: &str = "/home/mia/kept/a project";
    let behind = format!("cannot write the code store: {PATH}/.rigger/store is read-only");
    let reads = |worktree: &str| {
        let GraphLabel::Read(label) = read_label(Compared::Uncomparable, 3) else {
            unreachable!("a read's label");
        };
        Reads {
            graph: GraphLabel::Read(Label {
                worktree: worktree.to_string(),
                behind: Some(behind.clone()),
                ..label
            }),
            ..whole()
        }
    };
    let (addr, _) = serving(reads(PATH));
    let file = file_in(&raw_answer(addr, FILE)).to_string();
    assert!(
        !all_text_of(&file).contains("/home/mia/kept"),
        "where it is"
    );
    let held = &copy_in(&file)["answers"];
    let odd = [ODD.to_string(), escaped(ODD)].map(|id| format!("{RECORD}{id}"));
    let parts = [(SYSTEM, SYSTEM), (GROUPS, GROUPS), (&odd[0], &odd[1])];
    let given = answers_in(&file, &parts.map(|(part, _)| part.to_string()));
    for (part, target) in parts {
        let told = answer(addr, target).to_string();
        assert!(told.contains(PATH), "{part}");
        if let Some(given) = &given {
            assert_eq!(given[part].to_string(), told.replace(PATH, PROJECT));
        }
    }
    let store = format!("cannot write the code store: {PROJECT}/.rigger/store is read-only");
    let withheld = format!("describes abc; {PROJECT} cannot be compared; 3 withheld; {store}");
    assert_eq!(held[GROUPS]["code_withheld"], withheld);

    let label = &copy_in(&file_of(reads("")))["answers"][SYSTEM]["label"];
    assert_eq!(
        json!([label["worktree"], label["behind"]]),
        json!([PROJECT, behind])
    );
}

/// NOR DOES THE LIST OF RUNS GIVE ONE: a run started from a spec typed by its whole path is on record by
/// that path, and the file has the project's folder by its name there too, and a spec elsewhere on this
/// machine by its file's name alone, while a run started from a spec by its place in the project reads as
/// answered. The list itself goes on giving each path as recorded.
#[test]
fn the_file_gives_no_path_of_the_spec_a_run_was_started_from() {
    const PATH: &str = "/home/mia/kept/a project";
    let within = format!("{PATH}/specs/2-b.md");
    let specs = ["specs/1-a.md", &within, "/home/mia/other/3-c.md"].map(str::to_string);
    let starts = [0, 1, 2].map(|n| {
        let run = json!({"run": format!("r{n}"), "spec": specs[n]});
        ev_at(n as u64, "RunStarted", run)
    });
    let GraphLabel::Read(label) = read_label(Compared::Overlaid(0), 0) else {
        unreachable!("a read's label");
    };
    let label = Label {
        worktree: PATH.to_string(),
        ..label
    };
    let addr = serving_understanding(
        move |_, _, _| GraphRead {
            label: Some(GraphLabel::Read(label.clone())),
            ..GraphRead::default()
        },
        move || Ok(RunsView::of(&starts, Archive::Read)),
        || Ok(OwedView::of(Vec::new(), 0, at(WHEN), None, String::new())),
        || Ok(memory_of(&[])),
        common::served::places_unread,
    );
    let listed = |runs: &Value| -> Vec<Value> {
        let rows = runs["runs"].as_array().unwrap();
        rows.iter()
            .map(|row| row["set_out"]["spec"].clone())
            .collect()
    };
    let [first, second, third] = &specs;
    let answered = [third, second, first].map(|spec| json!(spec));
    assert_eq!(listed(&answer(addr, RUNS)), answered);
    let file = file_in(&raw_answer(addr, FILE)).to_string();
    let saved = listed(&copy_in(&file)["answers"][RUNS]);
    let inside = format!("{PROJECT}/specs/2-b.md");
    assert_eq!(saved, ["3-c.md", &inside, first].map(|spec| json!(spec)));
    assert!(!all_text_of(&file).contains("/home/mia"), "where a spec is");
}

/// WHAT IS AN ANSWER IS SAVED THOUGH IT TELLS OF SOMETHING UNREAD: an archive of earlier runs that could
/// not be read is held as that, without the reason, which says where the project is on this machine, and
/// reads well without it.
#[test]
fn an_unreadable_archive_is_held_as_such() {
    let reason = "/home/mia/other/episodes.db is no database".to_string();
    let file = file_of(Reads {
        runs: Ok(Archive::Unreadable { reason }),
        ..whole()
    });
    assert_eq!(
        copy_in(&file)["answers"][RUNS]["archive"]["state"],
        "unreadable"
    );
    assert!(
        !all_text_of(&file).contains("/home/mia/other"),
        "where it is"
    );
    let drive = r##"
        await settle();
        same([note("runsArchive"), rows("runs").length],
          ["The archive of earlier runs' plans could not be read.", 1], "what stands of it");
        "##;
    let claim = "a copy says an archive could not be read and not why";
    drive_this_page(&file, "#/brief", "UTC", false, drive, claim);
}

/// THE DASHBOARD GOES ON ANSWERING WHILE THE FILE IS MADE: with the read of the memory behind it held
/// up, a request made after it is answered, and the file is handed over once its read is done.
#[test]
fn the_dash_answers_others_while_it_makes_the_file() {
    let (reading, begun) = mpsc::channel();
    let (go_on, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let addr = serving_understanding(
        |_, _, _| GraphRead::default(),
        || Ok(RunsView::of(&[], Archive::Read)),
        || Ok(OwedView::of(Vec::new(), 0, at(WHEN), None, String::new())),
        move || {
            reading.send(()).unwrap();
            held.lock().unwrap().recv().unwrap();
            Ok(memory_of(&[]))
        },
        common::served::places_unread,
    );
    let file = std::thread::spawn(move || raw_answer(addr, FILE));
    (begun.recv_timeout(Duration::from_secs(10))).expect("the memory is read");
    assert_eq!(answer(addr, RUNS)["runs"], json!([]));
    go_on.send(()).unwrap();
    assert_eq!(copy_in(file_in(&file.join().unwrap()))["project"], PROJECT);
}

/// GIVEN a project with code, runs, a memory and an obligation, WHEN its built dash is asked for its
/// understanding before its graph is built, THEN it says why there is no file; WHEN the graph is built,
/// THEN the file holds what that dash answers of each part, is of the project's folder by name, and
/// opens on it with nothing to ask; WHEN a file of the project then differs from what its graph describes,
/// THEN the file made anew says so of that folder by its name and has its path nowhere; and the page the
/// dash serves holds no copy, before and after.
#[test]
fn the_built_dash_makes_the_projects_understanding_into_one_file() {
    use crate::console_page::{dash_over, json_at};
    use common::cli::{
        build_head, identified_git_project, rigger_file, seed_on_the_run, start_run,
    };
    use common::fixtures::{obligation, write_files};
    use common::served::{body_of, http_probe};

    let project = identified_git_project();
    let root = project.path();
    write_files(
        root,
        &[
            ("src/a.rs", "pub fn f() {}\n"),
            ("tests/t.rs", "#[test]\nfn t() {}\n"),
        ],
    );
    start_run(root, "r1", "specs/1-a.md");
    start_run(root, "r2", "specs/2-b.md");
    let rules = json!({"id": ODD, "summary": MARKED_WORDS, "governs": ["src/a.rs::f", "notes"]});
    let new = json!({"id": "new", "summary": "new", "supersedes": ODD});
    for event in [
        decision(rules),
        lens_finding("f-1"),
        decision(new),
        decision(obligation("o-1", "due")),
    ] {
        seed_on_the_run(root, event);
    }
    if let Ok(graph) = rigger_file(root, "graph.db").canonicalize() {
        std::fs::remove_file(graph).unwrap();
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let page = http_probe(&served, "/console").unwrap();
    assert_eq!(copy_in(&page), json!(null));
    let refused = http_probe(&served, FILE).unwrap();
    assert_eq!(
        refused.lines().next(),
        Some("HTTP/1.1 500 Internal Server Error")
    );
    assert!(
        body_of(&refused).starts_with("no graph has been built at "),
        "{refused}"
    );

    build_head(root);
    let raw = http_probe(&served, FILE).unwrap();
    let file = file_in(raw.as_bytes());
    let copy = copy_in(file);
    let mut held = every_answer(|target| json_at(&served, target));
    let mut given = answers_in(file, held.keys());
    // What is owed ages between the two reads of it.
    let given_owed = given.as_mut().map(|given| &mut given[OWED]);
    for owed in given_owed.into_iter().chain([&mut held[OWED]]) {
        assert_eq!(owed["obligations"][0]["id"], "o-1");
        owed["obligations"][0]["age"].take();
        owed["as_of"].take();
    }
    let folder = root.file_name().unwrap().to_str().unwrap();
    let at = root.canonicalize().unwrap();
    let held = named_by_folder(held, at.to_str().unwrap(), folder);
    if let Some(given) = given {
        assert_eq!(given, Value::Object(held));
    }
    assert_eq!(json!([copy["project"], copy["run"]]), json!([folder, null]));
    let drive = format!(
        r##"
        await settle();
        const over = document.getElementById("copyLine"), read = function(id){{ return texts(document.getElementById(id)); }};
        same([over.hidden, over.textContent.split(", saved ")[0]],
          [false, "A saved copy of the understanding of " + {folder:?}], "of which project");
        same(read("systemLine")[0].split(". ")[1], "The graph holds 1 file, test files left out: rust 1", "the system");
        location.hash = "#/map/memory/historical"; await settle();
        same(read("memoryCount"), ["Records that fit, in force or historical: 3 of 3."], "the memory");
        tab("brief"); await settle();
        same([rows("runs").map(function(row){{ return row[0]; }}), rows("owed")[0][0]], [[["specs/2-b.md"], ["specs/1-a.md"]], ["due", "o-1"]], "the runs and what is owed");
        same([fetched, source], [[], null], "nothing is asked");
        "##
    );
    let claim = "a file the built dash made opens on its project's understanding";
    drive_this_page(file, "", "UTC", false, &drive, claim);

    write_files(root, &[("src/a.rs", "pub fn f() {}\npub fn g() {}\n")]);
    let raw = http_probe(&served, FILE).unwrap();
    let file = file_in(raw.as_bytes());
    let label = &copy_in(file)["answers"][SYSTEM]["label"];
    assert_eq!(
        json!([label["worktree"], label["overlaid"]]),
        json!([folder, 1])
    );
    assert!(
        !all_text_of(file).contains(at.to_str().unwrap()),
        "where it is"
    );
    let after = http_probe(&served, "/console").unwrap();
    assert!(after == page, "the served page is as it was");
}

/// GIVEN a project whose code store cannot be written and whose graph is behind its last commit, WHEN its
/// dash, started in its folder or in a worktree of it elsewhere, is asked for its understanding, THEN the
/// file says why the graph is behind with the project's folder by its name, as it does where the worktree
/// cannot be compared and the code is withheld, and names no place on this machine but the one a record's
/// words hold.
#[test]
fn the_built_dash_names_no_place_on_this_machine_where_its_code_store_cannot_be_written() {
    use crate::console_page::{dash_over, json_at};
    use common::cli::{build_head, identified_git_project, seed_on_the_run, start_run};
    use common::fixtures::{commit_tree, write_files};
    use common::git::relocated_worktree;
    use common::served::http_probe;

    let project = identified_git_project();
    let root = project.path().canonicalize().unwrap();
    let path = root.to_str().unwrap();
    let folder = root.file_name().unwrap().to_str().unwrap();
    write_files(&root, &[("src/a.rs", "pub fn f() {}\n")]);
    start_run(&root, "r1", "specs/1-a.md");
    let words = format!("see {path}/a.rs");
    let told = json!({"id": "d-1", "summary": words, "governs": ["src/a.rs"]});
    seed_on_the_run(&root, decision(told));
    build_head(&root);
    let elsewhere = relocated_worktree(&root, "rigger-wt-understanding");

    // A directory where the lock of the store stands, so that no commit after this is written there.
    let lock = rigger_store::code::Store::new(&root).lock_path();
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    write_files(&root, &[("src/b.rs", "pub fn g() {}\n")]);
    commit_tree(&root);

    let made = |at: &std::path::Path| {
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(at, state.path());
        let raw = http_probe(&served, FILE).unwrap();
        let file = file_in(raw.as_bytes());
        (json_at(&served, SYSTEM), copy_in(file), all_text_of(file))
    };
    for comparable in [true, false] {
        if !comparable {
            std::fs::write(root.join(".git/index"), "not an index").unwrap();
        }
        for at in [&root, &elsewhere] {
            let (system, copy, file) = made(at);
            let case = format!("comparable: {comparable}, started at {}", at.display());
            let behind = system["label"]["behind"].as_str().expect(&case);
            assert!(behind.contains(path), "premise, {case}: {behind}");
            let label = &copy["answers"][SYSTEM]["label"];
            assert_eq!(
                json!([label["worktree"], label["behind"]]),
                json!([folder, behind.replace(path, folder)]),
                "{case}"
            );
            let withheld = copy["answers"][GROUPS]["code_withheld"].as_str();
            assert_eq!(withheld.is_some(), !comparable, "{case}: {withheld:?}");
            // The words stand once, for both lists of the memory and the record's own page.
            let places = file.matches(path).count();
            assert_eq!(places, file.matches(&words).count(), "{case}");
            assert_eq!(places, 1, "{case}");
            assert!(!file.contains(elsewhere.to_str().unwrap()), "{case}");
        }
    }
}

/// The words of the record `n`: 1,000 characters of common English words in sentences, drawn by a
/// pseudo-random walk of its own (xorshift), so that no two records say the same.
fn prose(n: u64) -> String {
    const WORDS: &str = "a about after again against all also an and another any are around as \
        ask at back be because been before being below best better between both build but by call \
        came can case change check close code come could count day did different do does done down \
        each early end enough even every fact far few file find first follow for form found from \
        full gave get give go good great had hand has have he held help here high him his hold how \
        however if in into is it its just keep kind know large last later leave left less let life \
        like line list little long look made make man many may mean might more most move much must \
        name near need never new next no not nothing now number of off often old on once one only \
        open or order other our out over own page part pass people place plan point put question \
        rather read reason record right run said same say second see seem sent set shall she short \
        should show side since small so some something state still such sure take tell test than \
        that the their them then there these they thing think this those though three through time \
        to together told too took turn two under until up upon us use very want was way we well \
        went were what when where whether which while who whole why will with within without word \
        work would write year yet you your";
    let words: Vec<&str> = WORDS.split_whitespace().collect();
    let mut state = (n + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut said = String::new();
    while said.len() < 1000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        said.push_str(words[state as usize % words.len()]);
        said.push_str(if (state >> 32).is_multiple_of(12) {
            ". "
        } else {
            " "
        });
    }
    said.truncate(1000);
    said
}

/// GIVEN a memory of 2,000 records of 1,000 characters of ordinary prose each, WHEN the dash is asked
/// for the project's understanding, THEN the file, which holds the words of every one of them, is
/// smaller than the one the same project makes with an empty memory plus the bytes of those words.
#[test]
fn the_file_of_a_large_memory_grows_by_less_than_the_words_it_holds() {
    let words: Vec<String> = (0..2000).map(prose).collect();
    let records = (words.iter().enumerate())
        .map(|(n, said)| decision(json!({"id": format!("d-{n}"), "summary": said})))
        .collect();
    let [empty, full] = [Vec::new(), records]
        .map(|records| file_in(&raw_answer(serving_memory(whole(), records).0, FILE)).to_string());

    let copy = copy_in(&full);
    let held: Vec<&str> = (copy["answers"][RECORD.trim_end_matches("?id=")].as_array())
        .expect("the file holds the records")
        .iter()
        .map(|record| record["row"]["summary"].as_str().unwrap())
        .collect();
    let newest_first: Vec<&str> = words.iter().rev().map(String::as_str).collect();
    assert_eq!(held, newest_first, "every word of every record");
    let of_words: usize = words.iter().map(String::len).sum();
    assert_eq!(of_words, 2_000_000);
    assert!(
        full.len() < empty.len() + of_words,
        "{} bytes, {} with an empty memory",
        full.len(),
        empty.len()
    );
}

/// OPENED WITH NOTHING THERE TO ANSWER IT, whatever zone it is read in and however much later, the file
/// shows the account of the system and the map as the Knowledge view first draws it, the memory with its
/// records in force and then its historical ones too, every one of them listed, the page of each, the
/// list of the runs and what is owed at the age it had; the other views say that they need the
/// dashboard; over every view stands what the copy is, when it was saved, what kinds of content it holds
/// and that nobody checked it; and nothing is asked of a server.
#[test]
fn a_saved_understanding_opens_with_nothing_to_ask() {
    let file = file_of(whole());
    assert_whole_in_itself(&file);
    assert_held_compressed(&file, "d-7 is so");
    let copy = copy_in(&file);
    let times = (0..=IN_FORCE as u64).rev().map(|minute| WHEN + 60 * minute);
    let told: Vec<Value> = (told_newest_first().iter().zip(times))
        .map(|((id, summary), at)| {
            let kind = if id.is_empty() { "lesson" } else { "decision" };
            json!({"kind": kind, "id": id, "summary": summary, "at": at})
        })
        .collect();
    let drive = format!(
        r##"
        same([shownViews(), saidBy(["copyLine"])[0] === null], [[], false], "what it is stands before any view is open");
        await settle();
        const told = function(seconds){{ return new Date(seconds * 1000).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ }}); }};
        const by = function(id){{ return document.getElementById(id); }}, read = function(id){{ return texts(by(id)); }};
        const T = told({WHEN}), ODD = {odd}, TOLD = {told};
        same([shownViews(), by("groups").hidden, by("groupsNow").hidden], [["map"], false, true], "it opens at the map, which is of no moment");
        same(read("systemLine"), ["nobody has described this yet: not recorded. The graph holds 2 files, test files left out: rust 2. It describes abc. 0 parts withheld."], "the system");
        same(read("groupsRead"), ["Each group is code that is closely linked together. It has the name of a part or a file with many links in it. The group is not that part or file, and the name does not say what the group is for.",
          "1 group.", "Group", "Parts", "{ONE_COMMUNITY}", "2", "In no group: 0 parts.", "Links between groups", "No two groups are linked."], "the map");
        same(read("groupsTests"), ["4 tests are left out."], "its tests");

        const row = function(r){{ return [[r.kind], [r.id || "id: not recorded", r.summary].concat(r.id === "d-0" ? ["Historical: ", "superseded by " + ODD] : []),
          [told(r.at)], ["run not recorded"]]; }};
        const listed = function(){{ const table = by("memoryRead").kids[0]; return table.kids[1].kids.map(function(tr){{ return tr.kids.map(texts); }}); }};
        by("groupsMemory").click(); await settle();
        same([location.hash, read("memoryCount"), by("memoryMore").hidden], ["#/map/memory", ["Records in force that fit: {IN_FORCE} of {IN_FORCE}."], true], "the memory");
        same(listed(), TOLD.slice(0, -1).map(row), "every record in force");
        by("memoryHistorical").click(); await settle();
        same([location.hash, read("memoryCount"), by("memoryMore").hidden],
          ["#/map/memory/historical", ["Records that fit, in force or historical: {all} of {all}."], true], "with the historical ones");
        same(listed(), TOLD.map(row), "every record");

        for (const r of TOLD) {{
          location.hash = "#/map/memory/record/" + r.id.replace(/[%?]/g, encodeURIComponent); await settle();
          same([by("record").hidden, read("recordRead").slice(0, 6)],
            [false, [r.id || "id: not recorded", r.summary, "Kind", r.kind, "Recorded", told(r.at)]], "the page of " + r.id);
        }}
        location.hash = "#/map/memory/record/" + ODD.replace(/[%?]/g, encodeURIComponent); await settle();
        same(read("recordRead").slice(6), ["Run", "run not recorded", "Standing", "in force", "Replaces", "d-0", "Places it names", "src/a.rs:3", "d-1",
          "src/gone.rs", ": {GONE}", "who recorded it: not recorded", "which agents were given this: not recorded",
          "whether this is about the system or a note of its run: not recorded"], "all of one");

        tab("brief"); await settle();
        same([el("lists").hidden, el("open").hidden], [false, true], "no run is open");
        same(rows("runs"), [[["specs/1-a.md"], [T], ["1 of 1 landed"]]], "the runs");
        same(rows("owed"), [[["due", "o-1"], ["lead"], ["r"], ["c"], ["1 hour 1 minute"]]], "what is owed");
        same(["owedBound", "owedNone", "runsToday", "runsArchive", "runsNone"].map(note), ["As of " + T + ": the bound", null, null, null, null], "around them");

        const NAMES = {{ fleet: "Fleet", theater: "Theater", agents: "Agents", room: "Conference room", plan: "Plan" }};
        for (const view in NAMES) same(failures(view), ["The " + NAMES[view] + " view needs the dashboard."], "in " + view);
        const over = "A saved copy of the understanding of {PROJECT}, saved " + told({saved}) + ". It holds the account of the system, the map of the code, every record of the memory, the list of runs and what is owed. Nobody has checked this for secrets.";
        for (const view of Object.keys(NAMES).concat(["map", "brief"])) {{
          tab(view); await settle();
          same([shownViews(), saidBy(["copyLine"])], [[view], [over]], "over " + view);
        }}
        same(saidBy(["projsel", "runid", "dock", "health", "scrub"]), [null, null, null, null, null], "nothing over it is of another project or of now");
        same([fetched, source], [[], null], "nothing is asked");
        "##,
        odd = json!(ODD),
        told = json!(told),
        all = IN_FORCE + 1,
        saved = copy["saved"],
    );
    // A clock long past the day of saving.
    let later = file.replacen(
        "<script>",
        "<script>Date.now = function () { return 4102444800000; };",
        1,
    );
    for (page, tz) in [(&file, "Asia/Tokyo"), (&later, "America/New_York")] {
        let claim = "a saved understanding opens whole with no server and no network";
        drive_this_page(page, "", tz, false, &drive, claim);
    }
}

/// WHERE AN ADDRESS INSIDE THE FILE LEADS, opened at or followed in the file, open or still opening: the
/// map's, the memory's, that of the memory with its historical records, a listed record's and the Briefing's open
/// there as on the page, with nothing said to be missing; and a run, a part of the code, a record no
/// memory holds and a moment are each named as not in this copy, once, with the way back and nothing
/// else in the place of what is missing.
#[test]
fn an_address_in_a_saved_understanding_opens_there_or_is_named_as_not_in_it() {
    let file = file_of(whole());
    let odd = format!(
        "#/map/memory/record/{}",
        ODD.replace('%', "%25").replace('?', "%3F")
    );
    let lacks = |what: &str| json!(format!("{what} is not in this copy."));
    let moment = |at: u32| {
        json!(format!(
            "Moment {at} is not in this copy, which holds the understanding as it stood when it was saved."
        ))
    };
    // (the address, the view it shows, what stands in that view, what is said of what it names and of
    // its moment)
    let none = || Value::Null;
    let cases = [
        ("", "map", "groups", none(), none()),
        ("#/map", "map", "groups", none(), none()),
        ("#/map?at=7", "map", "groups", none(), moment(7)),
        ("#/map/memory", "map", "memory", none(), none()),
        ("#/map/memory/historical", "map", "memory", none(), none()),
        (&odd, "map", "record", none(), none()),
        ("#/map/memory/record/", "map", "record", none(), none()),
        ("#/brief", "brief", "lists", none(), none()),
        ("#/brief/r/1", "brief", "open", lacks("The run r/1"), none()),
        (
            "#/map/src/a.rs::f?at=0",
            "map",
            "part",
            lacks("The part of the code src/a.rs::f"),
            moment(0),
        ),
        (
            "#/map/docs/d.md#why",
            "map",
            "part",
            lacks("The part of the code docs/d.md#why"),
            none(),
        ),
        (
            "#/map/memory/record/no/one",
            "map",
            "record",
            lacks("The record no/one"),
            none(),
        ),
    ];
    for (address, view, stands, said, of_moment) in cases {
        for (how, opened, first) in [
            ("opened at", address, "await settle();"),
            ("sent to", "#/plan", "await settle();"),
            (
                "sent to, while it still opens,",
                "#/plan",
                r#"same(shownViews(), [], "it still opens");"#,
            ),
        ] {
            let drive = format!(
                r##"
                {first} location.hash = {address:?}; await settle();
                const PLACES = {{ map: ["groups", "part", "memory", "record"], brief: ["lists", "open"] }};
                const by = function(id){{ return document.getElementById(id); }};
                same([shownViews(), PLACES[{view:?}].filter(function(id){{ return !by(id).hidden; }})], [[{view:?}], [{stands:?}]], "what shows");
                same(saidBy(["addressView", "addressHeld", "addressMoment"]), [null, {said}, {of_moment}], "what is said");
                same(["openBack", "partBack", "recordBack"].map(function(id){{ return by(id).hidden; }}), [false, false, false], "the way back");
                same(["openHeading", "openAccount", "openStory", "partRead"].map(function(id){{ return texts(by(id)); }}), [[""], [""], [""], [""]], "nothing of a run or a part");
                same([by("partRecords").hidden, {said} === null || texts(by("recordRead")).join("") === ""], [true, true], "nor of what is recorded of one");
                same([fetched, source], [[], null], "nothing is asked");
                "##
            );
            let claim = format!("an understanding {how} {address:?} opens there or names it");
            drive_this_page(&file, opened, "UTC", false, &drive, &claim);
        }
    }
}

/// What `page`, the page a dash serves or a file it made, shows at each of `at`, an address and the
/// elements read there: the texts of each, null for one that is hidden. The dash at `addr` answers what
/// the page asks. None where there is no node to run it.
fn shown_at(page: &str, addr: SocketAddr, at: &[(&str, &[&str])]) -> Option<Value> {
    let drive = format!(
        r##"
        const http = process.mainModule.require("http");
        const dash = function(answer){{ return new Promise(function(done, failed){{
          http.get("http://{addr}" + answer.url, function(r){{
            let body = "";
            r.setEncoding("utf8");
            r.on("data", function(part){{ body += part; }});
            r.on("end", function(){{ const ok = r.statusCode === 200; answer(ok, ok ? JSON.parse(body) : body, r.statusCode); done(); }});
          }}).on("error", failed); }}); }};
        const QUEUES = [asked, askedOwed, askedGroups, askedSystem, askedMemory, askedRecord];
        const seen = {{}};
        for (const [address, ids] of {at}) {{
          location.hash = address; await settle();
          for (let due; (due = QUEUES.flatMap(function(q){{ return q.splice(0); }})).length;) {{
            await Promise.all(due.map(dash)); await settle();
          }}
          seen[address] = ids.map(function(id){{ const e = document.getElementById(id); return e.hidden ? null : texts(e); }});
        }}
        keep(seen);
        "##,
        at = json!(at),
    );
    let claim = "what a page shows of the project's understanding can be read";
    kept_by(page, true, &drive, claim)
}

/// THE FILE SHOWS WHAT THE PAGE SHOWED: at each address of the understanding, the page the dash serves
/// and the file that dash made read the same, of a project with nothing on record yet, which says so of
/// each part, and of one whose memory holds records of every kind, of runs and of agents, replaced in
/// steps and twice over, two of them of one id, which stand on its one page, the newest first. Only of a
/// place that is gone does the file say when, as the page's today is not that of who opens the file.
#[test]
fn the_file_reads_as_the_page_did_at_every_address() {
    let of = |run: &'static str| [run, "/work/a", "host", "console"];
    let ruling = |id: &str, body: Value| {
        let mut body = body;
        body["id"] = json!(id);
        body["summary"] = json!(format!("{id} is so"));
        decision(body)
    };
    let again = json!({"id": "é 100%", "summary": "said again"});
    let records = vec![
        started(of("run-1")),
        ruling("a", json!({"governs": ["src/a.rs", "src/gone.rs"]})),
        stamped(lens_finding("f-1"), of("run-1")).with_meta(META_SPAWN, "u1/adversary#0"),
        stamped(ruling("b", json!({"supersedes": "a"})), of("run-1")),
        ruling("c", json!({"supersedes": "a", "by": "mia"})),
        ruling(
            "é 100%",
            json!({"supersedes": "b", "governs": ["src/a.rs"]}),
        ),
        ev_value(TYPE_LESSON_LEARNED, again),
    ];
    let map: &[&str] = &["systemLine", "groupsRead"];
    let memory: &[&str] = &["memoryCount", "memoryRead"];
    let brief: &[&str] = &[
        "owedBound",
        "owedNone",
        "owed",
        "runsArchive",
        "runsNone",
        "runs",
    ];
    let record: &[&str] = &["recordRead"];
    let views = [
        ("#/map", map),
        ("#/map/memory", memory),
        ("#/map/memory/historical", memory),
        ("#/brief", brief),
    ];
    let both = "#/map/memory/record/é 100%25";
    let pages = ["a", "b", "c", "f-1"].map(|id| format!("#/map/memory/record/{id}"));
    let pages = (pages.iter().map(String::as_str))
        .chain([both])
        .map(|a| (a, record));

    let empty = serving_understanding(
        |_, _, _| GraphRead {
            label: Some(read_label(Compared::Overlaid(0), 0)),
            ..GraphRead::default()
        },
        || Ok(RunsView::of(&[], Archive::Read)),
        || {
            let bound = "the bound".to_string();
            Ok(OwedView::of(Vec::new(), 0, at(WHEN), None, bound))
        },
        || Ok(memory_of(&[])),
        common::served::places_unread,
    );
    let (filled, _) = serving_memory(whole(), records);
    let every: Vec<(&str, &[&str])> = views.into_iter().chain(pages).collect();
    let [nothing, all] = [(empty, &views[..]), (filled, &every[..])].map(|(addr, addresses)| {
        let raw = raw_answer(addr, FILE);
        let page = shown_at(&served_console_body(), addr, addresses);
        let file = shown_at(file_in(&raw), addr, addresses);
        let page = page.map(|page| {
            let told = page.to_string().replace("not in the code today", GONE);
            serde_json::from_str::<Value>(&told).unwrap()
        });
        assert_eq!(file, page);
        file
    });
    let (Some(nothing), Some(all)) = (nothing, all) else {
        return;
    };
    let learned = json!([null, ["nothing learned yet; this fills as work is done"]]);
    assert_eq!(nothing["#/map/memory"], learned);
    assert_eq!(nothing["#/map/memory/historical"], learned);
    let none = json!([
        ["As of Jan 1, 2026, 11:30 PM: the bound"],
        ["nothing owed"],
        [""],
        null,
        ["no runs yet"],
        [""]
    ]);
    assert_eq!(nothing["#/brief"], none);
    let system =
        "nobody has described this yet: not recorded. The graph holds 0 files, test files \
                  left out. It describes abc. 0 parts withheld.";
    assert_eq!(nothing["#/map"][0], json!([system]));
    let groups = nothing["#/map"][1].as_array().unwrap();
    let none = [
        "There is no group in this reading.",
        "In no group: 0 parts.",
    ];
    assert_eq!(groups[1..], none);
    let read = all[both][0].as_array().unwrap();
    assert_eq!(
        read[..5],
        [
            "é 100%",
            "2 records carry this id, the newest first.",
            "said again",
            "Kind",
            "lesson"
        ]
    );
    let second = read.iter().position(|said| said == "é 100% is so").unwrap();
    assert_eq!(read[second + 1..second + 3], ["Kind", "decision"]);
}

/// WHERE THE FILE'S OWN LINKS LEAD, with the core it holds and no stand-in for it: it opens at the map,
/// a record of the memory's list opens on its page, a part of the code that page names is named as not in
/// the copy, and the way back leads to the list, and a run of the list of runs is named as not in the
/// copy, with the way back to that list.
#[test]
fn the_links_of_a_saved_understanding_lead_where_they_did_on_the_page() {
    let drive = over_its_own_core(
        r##"
        const by = function(id){ return document.getElementById(id); };
        const links = function(e){ return (e.tagName === "A" ? [e] : []).concat(e.kids.flatMap(links)); };
        const follow = async function(within, words){
          const link = links(by(within)).find(function(a){ return a.textContent === words; });
          if (!link) throw new Error(within + " holds no link " + words);
          link.click(); await settle(); };
        await settle();
        same([location.hash, saidBy(["statusline"]), by("groups").hidden], ["#/map", [null], false], "the core loaded, at the map");
        await follow("groupsMemory", "The project's memory");
        same([location.hash, by("memory").hidden], ["#/map/memory", false], "the memory");
        await follow("memoryRead", "d-1");
        same([location.hash, texts(by("recordRead")).slice(0, 2), saidBy(["addressHeld"])],
          ["#/map/memory/record/d-1", ["d-1", "d-1 is so"], [null]], "a record");
        await follow("recordRead", "src/a.rs");
        same([location.hash, by("record").hidden, by("part").hidden, saidBy(["addressHeld"])],
          ["#/map/src/a.rs", true, false, ["The part of the code src/a.rs is not in this copy."]], "a part it names");
        location.hash = "#/map/memory/record/d-1"; await settle();
        same([by("part").hidden, saidBy(["addressHeld"])], [true, [null]], "the record again");
        await follow("recordBack", "Back to the memory");
        same([location.hash, by("memory").hidden, by("record").hidden], ["#/map/memory", false, true], "back to the memory");
        tab("brief"); await settle();
        el("runs").kids[0].fire("click", { preventDefault: function(){} }); await settle();
        same([location.hash, el("lists").hidden, saidBy(["addressHeld"])], ["#/brief/r/1", true, ["The run r/1 is not in this copy."]], "a run");
        await follow("openBack", "Back to the runs");
        same([location.hash, el("lists").hidden, rows("runs").length, saidBy(["addressHeld"])], ["#/brief", false, 1, [null]], "back to the runs");
        same([fetched, source], [[], null], "nothing is asked");
        "##,
    );
    let claim = "a saved understanding's own links lead where they did";
    drive_this_page(&file_of(whole()), "", "UTC", false, &drive, claim);
}

/// WHAT NEEDS THE DASHBOARD SAYS SO: in the place of each control the file cannot answer stands one
/// sentence of it, and no such control: the map's other readings, its tests and the opening of a group,
/// whose name is text; the memory's kind, run and part; the parts typed words name; and to save. The
/// memory with its historical records is the one other reading it holds, and its control stays. Nothing
/// is asked again by itself. The served page draws every one of the controls and none of the sentences.
#[test]
fn what_needs_the_dashboard_says_so_in_place_of_its_control() {
    let read = r##"
        const by = function(id){ return document.getElementById(id); };
        const buttons = function(e){ return (e.tagName === "BUTTON" ? [e.textContent] : []).concat(e.kids.flatMap(buttons)); };
        const drawn = function(){ return ["groupsReadings", "groupsShowTests", "memoryNarrowBy", "memoryHistorical"].map(function(id){ return !by(id).hidden; }); };
        const needs = function(){ return saidBy(["groupsNeeds", "memoryNeeds"]); };
    "##;
    let drive = over_the_palette(&format!(
        r##"{read}
        same(drawn(), [false, false, false, true], "the controls");
        same(needs(), ["Another reading of the map needs the dashboard. Showing its tests needs the dashboard. Opening a group needs the dashboard.",
          "Narrowing the memory needs the dashboard."], "what is said in their place");
        same([buttons(by("groupsRead")), texts(by("groupsRead"))[4]], [[], "{ONE_COMMUNITY}"], "a group's name opens nothing");
        for (const address of ["#/map/memory", "#/map/memory/historical", "#/brief", "#/map"]) {{
          location.hash = address; await settle();
          same(elapse(), [], "nothing is waited for to ask again at " + address);
        }}
        open(); type("f");
        same([shown(), elapse()], [[NONE, "Looking up the parts of the code needs the dashboard."], []], "typed words");
        type("save"); press("Enter"); await settle();
        same([by("saveDialog").open, texts(by("saveSaid"))], [true, ["Saving a run needs the dashboard."]], "saving");
        same([fetched, source], [[], null], "nothing is asked");
        "##
    ));
    let claim = "a saved understanding says what needs the dashboard";
    drive_this_page(&file_of(whole()), "#/map", "UTC", false, &drive, claim);

    let served = format!(
        r##"await settle(); {read}
        same(drawn(), [true, true, true, true], "the controls");
        same(needs(), [null, null], "nothing in their place");
        "##
    );
    let claim = "the served page draws its controls";
    drive_page("#/map", "UTC", true, &served, claim);
}

/// NO COMMAND OF THE COPY ACTS OR LEADS TO A MOMENT: over the core the file holds, its palette offers the
/// seven views, each of which opens, and beside them saving alone, and the page's own keys for the slider
/// move nothing.
#[test]
fn the_palette_of_a_saved_understanding_offers_its_views_and_nothing_that_acts() {
    let drive = over_its_own_core(&over_the_palette(
        r##"
        const VIEWS = [["fleet", "Fleet"], ["theater", "Theater"], ["agents", "Agents"], ["room", "Conference room"],
          ["map", "Knowledge"], ["plan", "Plan"], ["brief", "Briefing"]];
        open();
        const offered = items().map(function(li){ return li.kids.map(function(k){ return k.textContent; }); });
        same(offered.filter(function(entry){ return entry[1] !== "save"; }),
          VIEWS.map(function(view){ return [view[1], "view"]; }), "what it offers beside saving");
        press("Escape");
        for (const [i, [id, label]] of VIEWS.entries()) {
          open();
          for (let down = 0; down < i; down++) press("ArrowDown");
          press("Enter"); await settle();
          for (const pressed of [" ", "ArrowLeft", "End"]) key(pressed);
          await settle();
          same([overlay.hidden, shownViews(), location.hash], [true, [id], "#/" + id], label);
        }
        same([fetched, source], [[], null], "nothing is asked");
        "##,
    ));
    let claim = "a saved understanding's own core offers its views and nothing that acts";
    drive_this_page(&file_of(whole()), "", "UTC", false, &drive, claim);
}

/// WHERE THE ADDRESS OF A NARROWED MEMORY LEADS: to the records in force, every one of them, under the
/// sentence that says narrowing needs the dashboard, whatever it is narrowed by and whether or not it
/// asks for the historical records too; from there the historical ones are shown and left out again.
#[test]
fn a_narrowed_memory_opens_in_a_saved_understanding_at_every_record_in_force() {
    let file = file_of(whole());
    for narrowed in [
        "decision",
        "run/r%252F1",
        "outside-a-run",
        "run-not-recorded",
        "no-part",
        "part/src/a.rs",
        "historical/lesson",
        "historical/finding/run/r9/part/src",
    ] {
        let drive = format!(
            r##"
            await settle();
            const by = function(id){{ return document.getElementById(id); }};
            const list = function(){{ return [texts(by("memoryCount"))[0], by("memoryRead").kids[0].kids[1].kids.length, by("memoryHistorical").textContent]; }};
            const IN_FORCE = ["Records in force that fit: {IN_FORCE} of {IN_FORCE}.", {IN_FORCE}, "Show historical records"];
            same(list(), IN_FORCE, "the list");
            same(saidBy(["memoryNeeds", "addressView", "addressHeld", "addressMoment"]), ["Narrowing the memory needs the dashboard.", null, null, null], "what is said");
            by("memoryHistorical").click(); await settle();
            same([location.hash].concat(list()), ["#/map/memory/historical", "Records that fit, in force or historical: {all} of {all}.", {all}, "Leave historical records out"], "with the historical ones");
            by("memoryHistorical").click(); await settle();
            same([location.hash].concat(list()), ["#/map/memory"].concat(IN_FORCE), "and without");
            same([fetched, source], [[], null], "nothing is asked");
            "##,
            all = IN_FORCE + 1,
        );
        let claim = format!("the memory narrowed by {narrowed:?} opens whole in a copy");
        let address = format!("#/map/memory/{narrowed}");
        drive_this_page(&file, &address, "UTC", false, &drive, &claim);
    }
}

/// GIVEN a saved understanding, WHEN its reader looks for a way to save it again, THEN the palette
/// offers it, and choosing it says it needs the dashboard, with nothing to accept and nothing asked.
#[test]
fn saving_the_understanding_from_a_saved_copy_needs_the_dashboard() {
    let drive = over_the_palette(
        r##"
        open(); type("understanding");
        same(shown(), [picked(SAVE_WHOLE), "Looking up the parts of the code needs the dashboard."], "the palette offers it");
        press("Enter"); await settle();
        same([document.getElementById("saveDialog").open, texts(document.getElementById("saveSaid")),
          document.getElementById("saveAccept").hidden, document.getElementById("saveCancel").textContent],
          [true, ["Saving the project's understanding needs the dashboard."], true, "Close"], "what is said");
        same([fetched, downloads], [[], []], "nothing is asked for or handed over");
        "##,
    );
    let claim = "a saved understanding cannot be saved again without the dashboard";
    drive_this_page(&file_of(whole()), "", "UTC", false, &drive, claim);
}
