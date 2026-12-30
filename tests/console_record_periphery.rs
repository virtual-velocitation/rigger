//! Periphery tests for spec 304: a record of the project's memory opens on a page of its own, at
//! `#/map/memory/record/<its id>`. The built binary's dash is asked for records over a real project,
//! before and after its graph is built, once its runs are reset and while its code is withheld, and
//! what it says of each is held against what `rigger peers` prints; the route is proven to read the
//! memory and where places stand alone; and the served page's own script is run under node, over a
//! stand-in browser built from the served markup, for how a person comes to a record and back, and
//! what is read of it.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::{
    clone_at, init_event_log, read_run_events, rigger_file, run_rigger_envs, run_rigger_ok,
    seed_on_the_run, temp_project, this_host,
};
use common::fixtures::{
    decision, ev_value, git_commit_all, git_out, lens_finding, stamped, started, write_files,
    NOT_A_DATABASE, NOT_A_DATABASE_BYTES,
};
use common::served::{
    body_of, get_raw_reading_record, header_value, http_probe, memory_of, split_response,
};
use rigger::contextgraph::part::Standing;
use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_LESSON_LEARNED, TYPE_REVIEW_FINDING};
use rigger::eventstore::Event;
use rigger::run::stamp::META_CLONE;
use rigger::spawn::META_SPAWN;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// The route the page asks for the records of one id.
const RECORD: &str = "/api/console/memory/record";

/// The address, on the dash, of the records whose id is `id`: every character that is no letter or
/// digit escaped.
fn about(id: &str) -> String {
    let escaped: String = (id.bytes())
        .map(|b| match b.is_ascii_alphanumeric() {
            true => char::from(b).to_string(),
            false => format!("%{b:02X}"),
        })
        .collect();
    format!("{RECORD}?id={escaped}")
}

/// What the dash at `served` answers of the records whose id is `id`.
fn records_at(served: &str, id: &str) -> Vec<Value> {
    let answer = json_at(served, &about(id));
    assert_eq!(answer["id"], id);
    answer["records"].as_array().unwrap().clone()
}

/// The decision of `body`, summarized `<its id> is so`.
fn ruling(mut body: Value) -> Event {
    body["summary"] = json!(format!("{} is so", body["id"].as_str().unwrap()));
    decision(body)
}

/// When the latest of `root`'s records of `kind` whose id is `id` was recorded, in Unix seconds.
fn recorded(root: &Path, kind: &str, id: &str) -> u64 {
    let type_ = match kind {
        "decision" => TYPE_DECISION_MADE,
        "lesson" => TYPE_LESSON_LEARNED,
        "finding" => TYPE_REVIEW_FINDING,
        other => panic!("no kind of record: {other}"),
    };
    let named =
        |e: &&Event| e.type_ == type_ && e.decode::<Value>().is_some_and(|body| body["id"] == id);
    let log = read_run_events(root);
    rigger::console::unix_seconds(log.iter().rfind(named).unwrap().recorded_at)
}

/// The mark of a record superseded by `id`, a record of the memory where `listed`.
fn superseded_by(id: &str, listed: bool) -> Value {
    json!({"reason": format!("superseded by {id}"), "by": {"id": id, "listed": listed}})
}

/// GIVEN records of every kind, some replaced once or more, one by an obligation, one restated, one of
/// a run that ended, WHEN the built dash is asked for one by its id, THEN it answers every record that
/// carries the id, the newest first, each with what the list says of it, who recorded it, the steps to
/// its latest replacement, whoever else replaced it and what it replaced; of an id no record of the
/// memory carries, an obligation's among them, it answers none. Each is marked as `rigger peers` marks
/// it. A reset of the runs, which takes the ended run's records out of the graph, changes none of it.
#[test]
fn the_built_dash_answers_every_record_of_an_id() {
    let project = temp_project();
    let root = project.path();
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let of = |run: &'static str| [run, clone.as_str(), host.as_str(), "console"];
    const ODD: &str = "d/1 %2F?<b>&at=2#x";
    let owed = json!({"owner": "op", "reason": "r", "closes": "c"});
    for event in [
        ruling(json!({"id": "a"})),
        started(of("run-1")),
        stamped(lens_finding("f-1"), of("run-1")).with_meta(META_SPAWN, "u1/adversary#0"),
        stamped(ruling(json!({"id": "b", "supersedes": "a"})), of("run-1")),
        started(of("run-2")),
        stamped(ruling(json!({"id": "c", "supersedes": "a"})), of("run-2")),
        ruling(json!({"id": ODD, "supersedes": "b"})).with_meta(META_CLONE, clone.as_str()),
        ruling(json!({"id": "o-1", "supersedes": "c", "owed": owed})),
        ruling(json!({"id": "e", "supersedes": "o-1", "by": "byran"})),
        ev_value(TYPE_LESSON_LEARNED, json!({"id": "e", "summary": "again"})),
    ] {
        seed_on_the_run(root, event);
    }
    let state = tempfile::tempdir().unwrap();
    let run = |id: &str| json!({"kind": "run", "id": id});
    let (outside, none) = (json!({"kind": "outside"}), json!({"kind": "not-recorded"}));
    let to = |id: &str, listed: bool| json!({"id": id, "listed": listed});
    let blank = |kind: &str, id: &str| {
        json!({"kind": kind, "id": id, "summary": format!("{id} is so"), "at": recorded(root, kind, id),
               "run": none, "mark": null, "reviewer": null, "by": null, "steps": [], "others": [],
               "replaces": null, "places": []})
    };
    let with = |mut record: Value, said: Value| {
        for (key, value) in said.as_object().unwrap() {
            record[key] = value.clone();
        }
        vec![record]
    };
    let restated = json!({"reason": "restated later", "by": null});
    let ended = json!({"reason": "recorded before this run", "by": null});
    // (the id, its records)
    let expected: [(&str, Vec<Value>); 8] = [
        (
            "a",
            with(
                blank("decision", "a"),
                json!({"mark": superseded_by("b", true), "steps": [to("b", true), to(ODD, true)],
                       "others": [to("c", true)]}),
            ),
        ),
        (
            "b",
            with(
                blank("decision", "b"),
                json!({"run": run("run-1"), "mark": superseded_by(ODD, true),
                       "steps": [to(ODD, true)], "replaces": to("a", true)}),
            ),
        ),
        (
            "c",
            with(
                blank("decision", "c"),
                json!({"run": run("run-2"), "mark": superseded_by("o-1", false),
                       "steps": [to("o-1", false), to("e", true)], "replaces": to("a", true)}),
            ),
        ),
        (
            ODD,
            with(
                blank("decision", ODD),
                json!({"run": outside, "replaces": to("b", true)}),
            ),
        ),
        (
            "f-1",
            with(
                blank("finding", "f-1"),
                json!({"summary": "s", "run": run("run-1"), "mark": ended, "reviewer": "lens",
                       "by": "adversary"}),
            ),
        ),
        (
            "e",
            [
                with(blank("lesson", "e"), json!({"summary": "again"})),
                with(
                    blank("decision", "e"),
                    json!({"mark": restated, "by": "byran", "replaces": to("o-1", false)}),
                ),
            ]
            .concat(),
        ),
        ("o-1", vec![]),
        ("nobody's", vec![]),
    ];
    let answers = |when: &str| {
        let (_dash, served) = dash_over(root, state.path());
        for (id, records) in &expected {
            assert_eq!(&records_at(&served, id), records, "{when}: {id}");
        }
    };
    answers("as recorded");

    let printed = run_rigger_ok(root, &["peers"]);
    for record in expected.iter().flat_map(|(_, records)| records) {
        let text = |value: &Value| value.as_str().unwrap().to_string();
        let mark = match &record["mark"] {
            Value::Null => "LIVE".to_string(),
            mark => format!("HISTORICAL: {}", text(&mark["reason"])),
        };
        let line = format!(
            "{} {} | {mark} | ",
            text(&record["kind"]),
            text(&record["id"])
        );
        let named = printed.lines().filter(|l| l.starts_with(&line)).count();
        assert_eq!(named, 1, "{line}\n{printed}");
    }

    let envs = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
    let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &envs);
    assert!(ok, "{out}\n{err}");
    answers("after the reset");
}

/// EACH PLACE A RECORD NAMES (spec 304), once and as it writes it: one that is a record's id is that
/// record's, whether or not the graph holds a part of that id; one the graph holds is a part, test code
/// too, a cited line dropped; one it holds nothing for is unmapped where the project's folder holds it and gone
/// elsewhere, no place outside that folder being looked for; and before the graph is built, or while it
/// withholds its code, where a place stands cannot be told, and why. The record is answered all the while.
#[cfg(feature = "symbols")]
#[test]
fn each_place_a_record_names_is_a_record_a_part_unmapped_or_gone() {
    let project = temp_project();
    let root = project.path();
    write_files(
        root,
        &[
            ("src/a.rs", "pub fn f() {}\n"),
            ("tests/t.rs", "#[test]\nfn checks() {}\n"),
            ("notes/plan.txt", "x\n"),
        ],
    );
    git_commit_all(root, "source");
    init_event_log(root);
    let outside = tempfile::NamedTempFile::new().unwrap();
    let absolute = outside.path().display().to_string();
    let up = format!("..{}", "/..".repeat(40)) + &absolute;
    let about = [
        "src/a.rs",
        "src/a.rs",
        "src/a.rs::f",
        "tests/t.rs::checks",
        "d-1",
        "src/a.rs::gone",
        "src/b.rs",
        "notes",
        "",
        &absolute,
        &up,
    ];
    seed_on_the_run(root, ruling(json!({"id": "d-1"})));
    seed_on_the_run(
        root,
        ev_value(
            TYPE_REVIEW_FINDING,
            json!({"id": "f-1", "by": "lens", "summary": "s", "about": about, "file": "src/a.rs:1"}),
        ),
    );
    let state = tempfile::tempdir().unwrap();
    let places = |served: &str| records_at(served, "f-1")[0]["places"].clone();
    // The places, each `(as written, the id it names, where it stands)`; `null` for a record's.
    let read = |stands: &dyn Fn(&str) -> Value| -> Value {
        let named = [
            ("src/a.rs", "src/a.rs", "part"),
            ("src/a.rs::f", "src/a.rs::f", "part"),
            ("tests/t.rs::checks", "tests/t.rs::checks", "part"),
            ("d-1", "d-1", ""),
            ("src/a.rs::gone", "src/a.rs::gone", "gone"),
            ("src/b.rs", "src/b.rs", "gone"),
            ("notes", "notes", "unmapped"),
            (&absolute, &absolute, "gone"),
            (&up, &up, "gone"),
            ("src/a.rs:1", "src/a.rs", "part"),
        ];
        let place = |(named, id, stand): &(&str, &str, &str)| {
            let code = match *stand {
                "" => Value::Null,
                stand => stands(stand),
            };
            json!({"named": named, "id": id, "code": code})
        };
        named.iter().map(place).collect()
    };
    let untold = |why: String| move |_: &str| json!({"stands": "untold", "why": why});

    let graph = rigger_file(root, "graph.db").canonicalize();
    if let Ok(graph) = &graph {
        std::fs::remove_file(graph).unwrap();
    }
    {
        let (_dash, served) = dash_over(root, state.path());
        let answer = places(&served);
        let why = answer[0]["code"]["why"].as_str().unwrap().to_string();
        assert!(why.starts_with("no graph has been built at "), "{why}");
        assert_eq!(answer, read(&untold(why)), "before the graph is built");
    }
    run_rigger_ok(root, &["graph", "build"]);
    let (_dash, served) = dash_over(root, state.path());
    let told = |stand: &str| json!({"stands": stand});
    assert_eq!(places(&served), read(&told), "over the built graph");

    let head = git_out(root, &["rev-parse", "HEAD"]);
    let worktree = root.canonicalize().unwrap().display().to_string();
    std::fs::write(root.join(".git").join("index"), "unreadable").unwrap();
    let why = format!("describes {head}; {worktree} cannot be compared; 3 withheld");
    assert_eq!(places(&served), read(&untold(why)), "while it is withheld");
}

/// GIVEN a store that cannot be read, WHEN the dash is asked for a record, THEN the answer is a 500 that
/// says why, never that no record carries the id; and a project with no log has none and gains no log.
#[test]
fn a_record_that_cannot_be_read_says_why() {
    let project = temp_project();
    let root = project.path();
    std::fs::create_dir_all(rigger_file(root, "")).unwrap();
    let state = tempfile::tempdir().unwrap();
    let log = rigger_file(root, "events.db");
    let (_dash, served) = dash_over(root, state.path());
    assert_eq!(records_at(&served, "d-1"), Vec::<Value>::new());
    assert!(!log.exists(), "the read makes no log");

    std::fs::write(&log, NOT_A_DATABASE_BYTES).unwrap();
    let answer = http_probe(&served, &about("d-1")).expect("the dash answers");
    let why = format!("dash: reading the store failed: event store: {NOT_A_DATABASE}");
    assert_eq!(
        (answer.lines().next(), body_of(&answer)),
        (Some("HTTP/1.1 500 Internal Server Error"), why.as_str())
    );
}

/// A RECORD IS ASKED FOR BY ITSELF: its route answers from the memory and, once for all the places its
/// records name that are no record's id, from where places stand, every other provider refusing to be
/// asked; where no record names such a place that is not asked either, and what it cannot say leaves the
/// record answered.
#[test]
fn a_records_route_reads_the_memory_and_where_its_places_stand_alone() {
    let memory = || {
        Ok(memory_of(&[
            ruling(json!({"id": "d-1", "governs": ["src/a.rs:3", "d-2", "src"]})),
            ruling(json!({"id": "d-2", "governs": ["d-1"]})),
            ruling(json!({"id": "d-1", "governs": ["src/a.rs", "src/b.rs"]})),
        ]))
    };
    let read = |id: &str, stands: Result<Vec<Standing>, String>| {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let ids = Arc::clone(&asked);
        let stands = Mutex::new(Some(stands));
        let raw = get_raw_reading_record(&about(id), memory, move |places| {
            ids.lock().unwrap().push(places.to_vec());
            stands.lock().unwrap().take().unwrap()
        });
        let (headers, body) = split_response(&raw);
        assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"));
        assert_eq!(
            header_value(headers, "Content-Type"),
            Some("application/json")
        );
        let answer: Value = serde_json::from_slice(body).unwrap();
        let codes: Vec<Value> = (answer["records"].as_array().unwrap().iter())
            .flat_map(|record| record["places"].as_array().unwrap())
            .map(|place| json!([place["id"], place["code"]]))
            .collect();
        let asked = asked.lock().unwrap().clone();
        (codes, asked)
    };
    let why = "no <graph>".to_string();
    let untold = json!({"stands": "untold", "why": why});
    let both = vec![vec!["src/a.rs", "src/b.rs", "src"]];
    let told = Ok(vec![Standing::Part, Standing::Gone, Standing::Unmapped]);
    let (codes, asked) = read("d-1", told);
    assert_eq!(asked, both, "once, each place once");
    assert_eq!(
        codes,
        [
            json!(["src/a.rs", {"stands": "part"}]),
            json!(["src/b.rs", {"stands": "gone"}]),
            json!(["src/a.rs", {"stands": "part"}]),
            json!(["d-2", null]),
            json!(["src", {"stands": "unmapped"}]),
        ]
    );
    let (codes, asked) = read("d-1", Err(why));
    assert_eq!(asked, both);
    assert_eq!(
        codes,
        [
            json!(["src/a.rs", untold]),
            json!(["src/b.rs", untold]),
            json!(["src/a.rs", untold]),
            json!(["d-2", null]),
            json!(["src", untold]),
        ]
    );
    let (codes, asked) = read("d-2", Ok(vec![]));
    assert_eq!((codes, asked), (vec![json!(["d-1", null])], vec![]));
}

/// `drive` over a record's place: `at`, an element of the Knowledge view by its id; `shown`, what
/// stands there, each heading and paragraph as its words, each table as its rows of a heading and the
/// texts of its cell, and each record as the list of its own; `links`, each link there as its words and
/// address; `ids`, the id of each request so far; `record`, one record with what `given` says of it;
/// `answer`, which answers the latest request; and `drawn`, which answers it with `records`.
fn over_a_record(drive: &str) -> String {
    format!(
        r##"
        const at = function(id){{ const e = document.getElementById(id);
          if (!e || e.within !== "map") throw new Error("the Knowledge view holds no element " + id); return e; }};
        const stands = function(){{ return ["groups", "part", "memory", "record"].filter(function(id){{ return !at(id).hidden; }}); }};
        const drawing = function(e){{ if (e.tagName === "TABLE") return e.kids.flatMap(function(part){{ return part.kids.map(function(tr){{
            return [tr.kids[0].textContent].concat(texts(tr.kids[1])); }}); }});
          return e.tagName === "DIV" ? e.kids.map(drawing) : e.textContent; }};
        const shown = function(){{ return at("recordRead").kids.map(drawing); }};
        const within = function(e){{ return [e].concat(e.kids.flatMap(within)); }};
        const anchors = function(){{ return within(at("recordRead")).filter(function(e){{ return e.tagName === "A"; }}); }};
        const links = function(){{ return anchors().map(function(a){{ return [a.textContent, a.getAttribute("href")]; }}); }};
        const ids = function(){{ return askedRecord.map(function(a){{ return decodeURIComponent(a.url.slice("{RECORD}?id=".length)); }}); }};
        const record = function(given){{ return Object.assign({{ kind: "decision", id: "d-1", summary: "one", at: 1000000000,
          run: {{ kind: "outside" }}, mark: null, reviewer: null, by: "implementer", steps: [], others: [], replaces: null, places: [] }}, given); }};
        const answer = async function(ok, body){{ askedRecord[askedRecord.length - 1](ok, body); await settle(); }};
        const drawn = async function(records){{ await answer(true, {{ id: ids()[ids().length - 1], records: records }}); }};
        const when = function(seconds){{ return new Date(seconds * 1000).toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }}); }};
        const T = when(1000000000);
        const GIVEN = "which agents were given this: not recorded";
        const ABOUT = "whether this is about the system or a note of its run: not recorded";
        {drive}"##
    )
}

/// WHAT A PERSON READS OF A RECORD, opened from its address alone and whether or not the console's core
/// loads: its kind, its whole summary, when it was recorded in the reader's own zone, its run in each of
/// three readings, and who recorded it, a reviewer and another agent each named for what it is, or that
/// it is not recorded; whether it is in force, or why not; the steps to its latest replacement, the
/// others that replaced it and what it replaced, one outside the memory as text; each place it names,
/// leading to a record or a part, or saying that the map holds none, that it is gone or that it cannot be
/// told and why; and what nothing records yet, of a decision alone whether it is about the system.
/// Several records of one id stand each whole, in the order of the answer. A blank id or summary is said
/// not to be recorded, and text that holds markup shows as text.
#[test]
fn a_person_reads_the_whole_of_a_record() {
    let drive = over_a_record(
        r##"
        await settle();
        same(shown(), ["Reading this record."], "before an answer");
        const BASE = [["Kind", "decision"], ["Recorded", T], ["Run", "recorded outside a run"], ["Recorded by", "implementer"]];
        const LIVE = ["Standing", "in force"], NOWHERE = ["Places it names", "none"];
        const facts = function(from, rest){ return from.concat(rest); };
        const to = function(id, listed){ return { id: id, listed: listed }; };
        const place = function(named, id, code){ return { named: named, id: id, code: code }; };
        const OUT = " (outside the memory)";
        const LONG = "<i>two</i>\n\n" + "w".repeat(5000);
        // (what is read, the records, what stands under the id's heading, the links)
        const cases = [
          ["a bare decision", [record({})], [["one", facts(BASE, [LIVE, NOWHERE]), GIVEN, ABOUT]], []],
          ["a finding by a reviewer and another agent",
            [record({ kind: "finding", summary: LONG, at: 1000003600, run: { kind: "run", id: "<b>r/1</b>" }, reviewer: "<b>lens</b>", by: "adversary",
              mark: { reason: "recorded before this run", by: null } })],
            [[LONG, [["Kind", "finding"], ["Recorded", when(1000003600)], ["Run", "<b>r/1</b>"], ["Reviewer", "<b>lens</b>"], ["Recorded by", "adversary"],
              ["Standing", "Historical: ", "recorded before this run"], NOWHERE], GIVEN]], []],
          ["a finding by its reviewer", [record({ kind: "finding", reviewer: "lens", by: null, run: { kind: "not-recorded" } })],
            [["one", [["Kind", "finding"], ["Recorded", T], ["Run", "run not recorded"], ["Reviewer", "lens"], LIVE, NOWHERE], GIVEN]], []],
          ["a lesson of nobody's, saying nothing", [record({ kind: "lesson", summary: "", by: null })],
            [["summary: not recorded", [["Kind", "lesson"], BASE[1], BASE[2], LIVE, NOWHERE], "who recorded it: not recorded", GIVEN]], []],
          ["one replaced in steps, and by others",
            [record({ mark: { reason: "superseded by d/2 %", by: to("d/2 %", true) }, steps: [to("d/2 %", true), to("<b>o</b>", false), to("d-4", true)],
              others: [to("d-5", true), to("o-6", false)], replaces: to("d-0", true) })],
            [["one", facts(BASE, [["Standing", "Historical: ", "superseded by d/2 %"],
              ["Steps to its latest replacement", "d/2 %", "<b>o</b>", OUT, "d-4"], ["Also replaced by", "d-5", "o-6", OUT], ["Replaces", "d-0"], NOWHERE]), GIVEN, ABOUT]],
            [["superseded by d/2 %", "#/map/memory/record/d/2 %25"], ["d/2 %", "#/map/memory/record/d/2 %25"], ["d-4", "#/map/memory/record/d-4"],
              ["d-5", "#/map/memory/record/d-5"], ["d-0", "#/map/memory/record/d-0"]]],
          ["one that replaced what the memory does not hold", [record({ replaces: to("gone", false) })],
            [["one", facts(BASE, [LIVE, ["Replaces", "gone", OUT], NOWHERE]), GIVEN, ABOUT]], []],
          ["the places it names", [record({ places: [place("src/a.rs:3", "src/a.rs", { stands: "part" }), place("d-9", "d-9", null),
              place("Cargo.toml", "Cargo.toml", { stands: "unmapped" }), place("<b>gone</b>", "<b>gone</b>", { stands: "gone" }),
              place("src/b.rs", "src/b.rs", { stands: "untold", why: "no <b>graph</b>" })] })],
            [["one", facts(BASE, [LIVE, ["Places it names", "src/a.rs:3", "d-9", "Cargo.toml", ": the map holds no part for this",
              "<b>gone</b>", ": not in the code today", "src/b.rs", ": whether the code holds this cannot be told: no <b>graph</b>"]]), GIVEN, ABOUT]],
            [["src/a.rs:3", "#/map/src/a.rs"], ["d-9", "#/map/memory/record/d-9"]]],
          ["several records of the id", [record({ kind: "lesson" }), record({ summary: "zero", mark: { reason: "restated later", by: null } })],
            ["2 records carry this id, the newest first.", ["one", [["Kind", "lesson"]].concat(BASE.slice(1), [LIVE, NOWHERE]), GIVEN],
              ["zero", facts(BASE, [["Standing", "Historical: ", "restated later"], NOWHERE]), GIVEN, ABOUT]], []],
        ];
        for (const [what, records, stand, leads] of cases) {
          location.hash = "#/map"; await settle(); location.hash = "#/map/memory/record/<b>d</b>"; await settle();
          await drawn(records); same([shown(), links()], [["<b>d</b>"].concat(stand), leads], what);
        }
        for (const [hash, says] of [
          ["#/map/memory/record/<b>x</b>", "This address names no record: the memory holds none with the id <b>x</b>."],
          ["#/map/memory/record/", "This address names no record: it gives no id."],
        ]) { location.hash = hash; await settle(); await drawn([]); same(shown(), [says], hash); }
        for (const hash of ["#/map", "#/map/memory/record/"]) { location.hash = hash; await settle(); }
        await drawn([record({ id: "" })]); same(shown()[0], "id: not recorded", "a record of no id");
        location.hash = "#/map/memory/record/y"; await settle();
        await answer(false, "no <b>store</b>"); same(shown(), ["This record could not be read: no <b>store</b>"], "refused");
        "##,
    );
    for (boots, tz) in [(true, "Asia/Tokyo"), (false, "America/New_York")] {
        let claim = format!("a person reads a record in {tz}, the core loading: {boots}");
        drive_page("#/map/memory/record/d-1", tz, boots, &drive, &claim);
    }
}

/// A RECORD OPENS AT THE ADDRESS OF ITS ID, WHATEVER THE ID HOLDS, from a link on another record's page
/// and from the address the page writes of it and a browser spells, and stands alone in the Knowledge
/// view: no group, no part and no list of the memory shows, and none of them is asked for. The way back
/// leads to the memory. Stepped back, the page shows the present, says so and asks for nothing again,
/// and every link of it keeps the moment.
#[test]
fn a_record_opens_at_the_address_of_its_id_and_leads_back_to_the_memory() {
    let ids = [
        "d-1",
        "memory/record/d 1",
        "/a//b/",
        "100% ?at=2&<b>#x",
        "a%20b",
        "caf\u{e9}",
        "record",
    ];
    let drive = over_a_record(&format!(
        r##"
        const IDS = {ids};
        const spelt = function(hash){{ return Array.from(hash).map(function(c){{
          return c > " " && c < "~" && c !== "<" && c !== ">" ? c : encodeURIComponent(c); }}).join(""); }};
        const back = function(){{ return [at("recordBack").textContent, at("recordBack").getAttribute("href")]; }};
        await settle(); same([stands(), askedRecord.length], [["groups"], 0], "with no record open none is asked for");
        for (const other of ["#/map/memory", "#/map/memory/x", "#/map/memory/x/record/y", "#/map/src/record/a", "#/map/record/a"]) {{
          location.hash = other; await settle(); same([at("record").hidden, askedRecord.length], [true, 0], other);
        }}
        const quiet = function(){{ return [askedPart.length, askedGroups.length, askedMemory.length]; }};
        const LINKED = [record({{ others: IDS.map(function(id){{ return {{ id: id, listed: true }}; }}),
          places: [{{ named: "src/a.rs:3", id: "src/a.rs", code: {{ stands: "part" }} }}] }})];
        for (const moment of ["", "?at=1"]) for (const id of IDS) {{
          const what = JSON.stringify(id) + moment;
          location.hash = "#/map/memory/record/from" + moment; await settle(); await drawn(LINKED);
          const before = quiet(), link = anchors()[IDS.indexOf(id)];
          link.click(); await settle();
          same([link.textContent, ids().slice(-1), stands(), quiet()], [id, [id], ["record"], before], what + " by a link");
          const written = location.hash;
          same(written.endsWith(moment), true, what + " keeps the moment: " + written);
          for (const hash of [written, spelt(written)]) {{
            location.hash = "#/map" + moment; await settle(); location.hash = hash; await settle();
            same(ids().slice(-1), [id], what + " at " + hash);
          }}
        }}
        key("End"); location.hash = "#/map/memory/record/from"; await settle(); await drawn(LINKED);
        same([at("recordToday").hidden, back()], [true, ["Back to the memory", "#/map/memory"]], "live");
        const stood = shown(), leads = links(), n = askedRecord.length;
        same(leads[IDS.length], ["src/a.rs:3", "#/map/src/a.rs"], "a part's own page");
        slide(1);
        same([at("recordToday").hidden, at("recordToday").textContent, back()[1]],
          [false, "As of today: the time slider does not move the memory.", "#/map/memory?at=1"], "stepped back");
        same([shown(), links(), askedRecord.length], [stood, leads.map(function(l){{ return [l[0], l[1] + "?at=1"]; }}), n], "what stands is as it was");
        at("recordBack").click(); await settle();
        same([location.hash, stands()], ["#/map/memory?at=1", ["memory"]], "the way back");
        "##,
        ids = json!(ids),
    ));
    let claim = "a record opens at its address and leads back";
    drive_page("#/map", "UTC", true, &drive, claim);
}

/// WHEN THE PAGE ASKS: each time the view is shown with a record open, and when another is opened, by no
/// timer. The answer drawn is the open record's latest, whichever comes in last; what stands of a record
/// goes as another opens and stays while the same one is read again; and a request that is lost says why
/// in the record's own place, once, while the slider goes on, where the next answer takes the words away.
#[test]
fn a_record_is_asked_for_when_it_opens_and_an_older_answer_is_dropped() {
    let drive = over_a_record(
        r##"
        const says = function(words){ return { id: "one", records: [record({ summary: words })] }; };
        const summary = function(){ return shown()[1][0]; };
        same(ids(), ["one"], "as the page opens");
        await settle(); same(ids(), ["one", "one"], "once the stream is open");
        askedRecord[1](true, says("new")); await settle(); askedRecord[0](true, says("old")); await settle();
        same(summary(), "new", "the older answer comes last");
        elapse(); await settle(); same(ids().length, 2, "by no timer");
        source.readyState = EventSource.CLOSED; source.onerror(); await settle();
        same([ids().length, summary()], [3, "new"], "shown again it is read again, and stands meanwhile");
        location.hash = "#/map/memory/record/two"; await settle();
        same([ids().slice(3), shown()], [["two"], ["Reading this record."]], "another record");
        askedRecord[2](true, says("late")); await settle(); same(shown(), ["Reading this record."], "the first's late answer");
        askedRecord[3].lost("Failed to fetch"); await settle();
        same(shown(), ["This record could not be read: Failed to fetch"], "lost");
        same(failures("map").filter(function(said){ return /failed:/.test(said); }), [], "said once");
        slide(1); cursor("event 1/5 . replay", "the slider goes on");
        location.hash = "#/map/memory/record/one"; await settle(); await answer(true, says("again")); same(summary(), "again", "read again");
        const n = ids().length; tab("plan"); push("UnitStarted"); await settle(); same(ids().length, n, "hidden it asks for nothing");
        "##,
    );
    let claim = "a record is asked for when it opens";
    drive_page("#/map/memory/record/one", "UTC", true, &drive, claim);
}

/// WHAT A PERSON READS OF THE BUILT DASH'S OWN ANSWER: a decision replaced by a later one, whose place is
/// gone, leads to that decision, whose page leads back to it.
#[test]
fn the_page_draws_the_built_dashs_own_records() {
    let project = temp_project();
    let root = project.path();
    init_event_log(root);
    for record in [
        json!({"id": "old", "summary": "<b>was</b>", "governs": ["src/a.rs"]}),
        json!({"id": "new", "summary": "is", "supersedes": "old"}),
    ] {
        run_rigger_ok(root, &["emit", "DecisionMade", &record.to_string()]);
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let answers = ["old", "new"].map(|id| json_at(&served, &about(id)));
    let drive = over_a_record(&format!(
        r##"
        await settle(); await answer(true, {old});
        same([shown()[0], shown()[1][0]], ["old", "<b>was</b>"], "the replaced one");
        same(links(), [["superseded by new", "#/map/memory/record/new"], ["new", "#/map/memory/record/new"]], "leads on");
        anchors()[1].click(); await settle(); await answer(true, {new});
        same([shown()[0], links()], ["new", [["old", "#/map/memory/record/old"]]], "and back");
        "##,
        old = answers[0],
        new = answers[1],
    ));
    let claim = "the page draws the built dash's own records";
    drive_page("#/map/memory/record/old", "UTC", true, &drive, claim);
}

/// THE WAY FROM A RECORD TO THE RECORDS AND THE CODE IT NAMES, over the built dash's own answers to
/// exactly what the page asks: from a decision back to the one it replaced, whose id needs escaping, and
/// from each place that one names which the built graph holds to that part's own page, a cited line
/// dropped; the place that is gone leads nowhere.
#[cfg(feature = "symbols")]
#[test]
fn a_record_leads_to_the_parts_the_built_dash_opens() {
    const ODD: &str = "d/1 %2F?<b>&at=2#x+\u{e9}";
    const ODD_ASKED: &str = "d%2F1%20%252F%3F%3Cb%3E%26at%3D2%23x%2B%C3%A9";
    let project = temp_project();
    let root = project.path();
    write_files(root, &[("src/a.rs", "pub fn f() {}\n")]);
    git_commit_all(root, "source");
    init_event_log(root);
    let governs = ["src/a.rs::f", "src/a.rs:1", "src/gone.rs"];
    for record in [
        json!({"id": ODD, "summary": "was", "governs": governs}),
        json!({"id": "new", "summary": "is", "supersedes": ODD}),
    ] {
        run_rigger_ok(root, &["emit", "DecisionMade", &record.to_string()]);
    }
    run_rigger_ok(root, &["graph", "build"]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    // Each request the page is to send, in order, with what the dash answers it.
    let part = |id: &str| format!("/api/console/part?id={id}");
    let [new, odd, f, file] = [
        format!("{RECORD}?id=new"),
        format!("{RECORD}?id={ODD_ASKED}"),
        part("src%2Fa.rs%3A%3Af"),
        part("src%2Fa.rs"),
    ]
    .map(|url| json!([url, json_at(&served, &url)]));
    let drive = over_a_record(&format!(
        r##"
        const ODD = {id};
        const given = async function(asked, sent){{ await settle(); const last = asked[asked.length - 1];
          same(last.url, sent[0], "what the page asks"); last(true, sent[1]); await settle(); }};
        const opened = function(){{ return [stands(), at("partRead").kids[0].textContent]; }};
        await given(askedRecord, {new});
        same([shown()[0], anchors().map(function(a){{ return a.textContent; }})], ["new", [ODD]], "the replacement");
        anchors()[0].click(); await given(askedRecord, {odd});
        const old = location.hash;
        same([shown()[0], shown()[1][0]], [ODD, "was"], "the replaced one");
        same(shown()[1][1].slice(-1), [["Places it names", "src/a.rs::f", "src/a.rs:1", "src/gone.rs", ": not in the code today"]], "its places");
        same(anchors().slice(-2).map(function(a){{ return a.textContent; }}), ["src/a.rs::f", "src/a.rs:1"], "those that lead");
        anchors().slice(-2)[0].click(); await given(askedPart, {f});
        same(opened(), [["part"], "f"], "the definition's page");
        location.hash = old; await given(askedRecord, {odd});
        anchors().slice(-1)[0].click(); await given(askedPart, {file});
        same(opened(), [["part"], "src/a.rs"], "the file's page");
        "##,
        id = json!(ODD),
    ));
    let claim = "a record leads to the parts the built dash opens";
    drive_page("#/map/memory/record/new", "UTC", true, &drive, claim);
}
