//! Periphery tests for spec 304: a part's page lists the records of the project's memory that concern
//! the part. The built binary's dash is asked for them over a real project whose graph was built, not
//! built, and cannot be compared, over a reset of the runs, whose answers the page draws, and over a
//! store that cannot be read; the route is proven to read the memory alone; and the served page's own script is run under node, over a stand-in
//! browser built from the served markup, for what a person reads of them, how they ask for more, and
//! what stands when there is none or they cannot be read.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::{
    clone_at, emit, emit_decision, init_event_log, rigger_file, run_rigger_envs_ok, run_rigger_ok,
    seed_on_the_run, temp_project, this_host,
};
use common::fixtures::{
    decision, ev_value, git_commit_all, stamped, started, write_files, NOT_A_DATABASE,
    NOT_A_DATABASE_BYTES,
};
use common::served::{
    body_of, get_raw_reading_memory, header_value, http_probe, memory_of, split_response,
};
use rigger::contextgraph::{TYPE_LESSON_LEARNED, TYPE_REVIEW_FINDING};
use rigger::eventstore::Event;
use serde_json::{json, Value};

/// The route the page asks for the records of one part.
const RECORDS: &str = "/api/console/part/records";

/// The decision `id`, summarized `<id> is so`, governing `places`.
fn ruling(id: &str, places: &[&str]) -> Event {
    decision(json!({"id": id, "summary": format!("{id} is so"), "governs": places}))
}

/// What the dash at `served` answers for the records of the part `id`, `shown` of them standing.
fn records_at(served: &str, id: &str, shown: usize) -> Value {
    json_at(served, &format!("{RECORDS}?id={id}&shown={shown}"))
}

/// The records `answer` lists, in order: the id of each, and whether it says it names the part.
fn listed(answer: &Value) -> Vec<(&str, bool)> {
    (answer["shown"].as_array().unwrap().iter())
        .map(|row| {
            let named = row["names_part"].as_bool().unwrap();
            (row["id"].as_str().unwrap(), named)
        })
        .collect()
}

/// The ids of the records the dash at `served` keeps of the memory narrowed as `asks` says, in order.
fn remembered(served: &str, asks: &str) -> Vec<String> {
    let answer = json_at(served, &format!("/api/console/memory?{asks}"));
    (answer["records"].as_array().unwrap().iter())
        .map(|row| row["id"].as_str().unwrap().to_string())
        .collect()
}

/// GIVEN a project whose code was built into a graph and whose log holds records naming its parts, WHEN
/// the built dash is asked for the records of a part, THEN it lists those naming the part, then those
/// naming a place inside it or the file it is defined in, each group the newest first: for a function,
/// for a type of which only a method and a field are named, for a file, a folder, a concept and a
/// decision, and for a file since removed, which the graph holds no part for. A path written from the
/// project's folder, `./` before it, is the same path. A record that names only a section of a document
/// or a rationale line is among its file's records, a file's without an extension too, and the memory's
/// list narrowed to the file's path or to a folder above it keeps it. A historical record is
/// marked as `rigger peers` marks it. Where the part's code is withheld, or the project has no graph,
/// it lists the same records.
#[cfg(feature = "symbols")]
#[test]
fn the_built_dash_lists_the_records_of_a_part() {
    let project = temp_project();
    let root = project.path();
    let files = [
        (
            "docs/run-design.md",
            "# How it runs\n\nThe code is `src/a.rs`, and `src/a.rs::run` starts it.\n",
        ),
        (
            "src/a.rs",
            "pub struct Kind {\n    pub name: u8,\n}\n\nimpl Kind {\n    pub fn draw(&self) {}\n}\n\npub fn run() {}\n",
        ),
        ("src/b.rs", "pub fn help() {}\n"),
    ];
    write_files(root, &files);
    git_commit_all(root, "source");
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let ours = |run: &'static str| [run, clone.as_str(), host.as_str(), "engine"];
    let finding = json!({"id": "f-line", "by": "lens", "summary": "slow", "about": ["src/a.rs:3"]});
    let lesson = json!({"id": "l-both", "summary": "<b>both</b>", "about": ["src/a.rs::run"],
                        "file": "src/a.rs"});
    for event in [
        started(ours("run-1")),
        ruling("d-file", &["src/a.rs"]),
        stamped(ev_value(TYPE_REVIEW_FINDING, finding), ours("run-1")),
        started(ours("run-2")),
        ruling("d-old", &["src/a.rs::run"]),
        ruling("d-draw", &["src/a.rs::Kind::draw"]),
        ev_value(TYPE_LESSON_LEARNED, lesson),
        ruling("d-name", &["src/a.rs::Kind.name"]),
        ruling("d-concept", &["concept/1/0"]),
        ruling("d-src", &["src"]),
        ruling("d-gone", &["src/gone.rs::old"]),
        ruling("d-placeless", &[]),
        ruling("d-of-d", &["d-file"]),
        ruling("d-dot", &["./notes/a.rs"]),
        ruling("d-section", &["docs/run-design.md#how-it-runs"]),
        ruling("d-line", &["src/a.rs#L2"]),
        ruling("d-make", &["Makefile#L2"]),
        decision(
            json!({"id": "d-new", "summary": "again", "governs": ["src/a.rs::run"],
                        "supersedes": "d-old"}),
        ),
    ] {
        seed_on_the_run(root, event);
    }
    run_rigger_ok(root, &["graph", "build"]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    // (the part, the records naming it, the rest)
    let cases: [(&str, &[&str], &[&str]); 17] = [
        (
            "src/a.rs::run",
            &["d-new", "l-both", "d-old"],
            &["d-line", "f-line", "d-file"],
        ),
        (
            "src/a.rs::Kind",
            &[],
            &["d-line", "d-name", "l-both", "d-draw", "f-line", "d-file"],
        ),
        (
            "src/a.rs",
            &["l-both", "f-line", "d-file"],
            &["d-new", "d-line", "d-name", "d-draw", "d-old"],
        ),
        (
            "src",
            &["d-src"],
            &[
                "d-new", "d-line", "d-gone", "d-name", "l-both", "d-draw", "d-old", "f-line",
                "d-file",
            ],
        ),
        ("docs/run-design.md", &[], &["d-section"]),
        ("docs/run-design.md#how-it-runs", &["d-section"], &[]),
        ("docs/run-design.md#another", &[], &["d-section"]),
        ("docs/run-design", &[], &[]),
        ("Makefile", &[], &["d-make"]),
        ("concept/1/0", &["d-concept"], &[]),
        ("d-file", &["d-of-d"], &[]),
        ("src/gone.rs", &[], &["d-gone"]),
        ("src/gone.rs::old", &["d-gone"], &[]),
        ("src/b.rs::help", &[], &[]),
        ("notes/a.rs", &["d-dot"], &[]),
        ("notes/a.rs::f", &[], &["d-dot"]),
        ("./notes/", &[], &["d-dot"]),
    ];
    for (id, naming, rest) in cases {
        let answer = records_at(&served, id, 0);
        let want: Vec<(&str, bool)> = (naming.iter().map(|id| (*id, true)))
            .chain(rest.iter().map(|id| (*id, false)))
            .collect();
        assert_eq!(listed(&answer), want, "{id}");
        assert_eq!(answer["total"], want.len(), "{id}");
    }

    // (the path the memory's list is narrowed to, the records it keeps)
    let narrowed: [(&str, &[&str]); 4] = [
        ("docs%2Frun-design.md", &["d-section"]),
        ("docs", &["d-section"]),
        (
            "src%2Fa.rs",
            &["d-new", "d-line", "d-name", "l-both", "d-draw", "d-file"],
        ),
        ("docs%2Frun-design", &[]),
    ];
    for (path, kept) in narrowed {
        assert_eq!(remembered(&served, &format!("part={path}")), kept, "{path}");
    }

    let answer = records_at(&served, "src/a.rs::run", 0);
    let row = |nth: usize| {
        let mut row = answer["shown"][nth].clone();
        assert!(row["at"].take().as_u64().unwrap() > 0, "{row}");
        row
    };
    let unsaid = json!({"kind": "not-recorded"});
    assert_eq!(
        row(1),
        json!({"kind": "lesson", "id": "l-both", "summary": "<b>both</b>", "at": null, "run": unsaid,
               "mark": null, "names_part": true})
    );
    let by = json!({"id": "d-new", "listed": true});
    assert_eq!(
        row(2),
        json!({"kind": "decision", "id": "d-old", "summary": "d-old is so", "at": null, "run": unsaid,
               "mark": {"reason": "superseded by d-new", "by": by}, "names_part": true})
    );
    assert_eq!(
        row(4),
        json!({"kind": "finding", "id": "f-line", "summary": "slow", "at": null,
               "run": {"kind": "run", "id": "run-1"},
               "mark": {"reason": "recorded before this run", "by": null}, "names_part": false})
    );
    let printed = run_rigger_ok(root, &["peers"]);
    for (record, reason) in [
        ("decision d-old", "superseded by d-new"),
        ("finding f-line", "recorded before this run"),
    ] {
        let line = format!("{record} | HISTORICAL: {reason} | ");
        assert!(printed.contains(&line), "{line}: {printed}");
    }

    std::fs::write(root.join(".git").join("index"), "unreadable").unwrap();
    assert_eq!(records_at(&served, "src/a.rs::run", 0), answer, "withheld");
    let graph = root.canonicalize().unwrap().join(".rigger/graph.db");
    std::fs::remove_file(graph).unwrap();
    assert_eq!(records_at(&served, "src/a.rs::run", 0), answer, "no graph");
}

/// GIVEN records that each name only a section of a document or a rationale line, one of them replaced,
/// beside records whose place only begins as that file's name does, or has its `#` after a folder or a
/// definition, WHEN the built dash is asked for the memory narrowed to a file or a folder above it, and
/// for the records on that part's page, THEN both hold the file's sections and lines and none of the
/// others, the replaced one in the narrowed memory only with the historical records.
#[test]
fn a_section_or_a_rationale_line_counts_for_its_own_file_alone() {
    let project = temp_project();
    let root = project.path();
    init_event_log(root);
    for event in [
        ruling("d-old", &["docs/guide/d.md#how"]),
        ruling("d-section", &["docs/guide/d.md#why"]),
        ruling("d-near-section", &["docs/guide/d.md2#why"]),
        ruling("d-of-a-folder", &["docs#why"]),
        ruling("d-line", &["src/a.rs#L2"]),
        ruling("d-near-line", &["src/a.rs2#L2"]),
        ruling("d-of-a-definition", &["src/a.rs::T#why"]),
        decision(json!({"id": "d-new", "summary": "again", "supersedes": "d-old"})),
    ] {
        seed_on_the_run(root, event);
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    // (the part, the records in force the memory narrowed to it keeps, those with the historical ones,
    // those on the part's page)
    type Ids = &'static [&'static str];
    let cases: [(&str, Ids, Ids, Ids); 8] = [
        (
            "docs/guide/d.md",
            &["d-section"],
            &["d-section", "d-old"],
            &["d-section", "d-old"],
        ),
        (
            "docs/guide",
            &["d-near-section", "d-section"],
            &["d-near-section", "d-section", "d-old"],
            &["d-near-section", "d-section", "d-old"],
        ),
        (
            "docs",
            &["d-near-section", "d-section"],
            &["d-near-section", "d-section", "d-old"],
            &["d-near-section", "d-section", "d-old"],
        ),
        (
            "docs/guide/d.md2",
            &["d-near-section"],
            &["d-near-section"],
            &["d-near-section"],
        ),
        ("docs/guide/d", &[], &[], &[]),
        (
            "src/a.rs",
            &["d-of-a-definition", "d-line"],
            &["d-of-a-definition", "d-line"],
            &["d-of-a-definition", "d-line"],
        ),
        (
            "src",
            &["d-of-a-definition", "d-near-line", "d-line"],
            &["d-of-a-definition", "d-near-line", "d-line"],
            &["d-of-a-definition", "d-near-line", "d-line"],
        ),
        // A definition's page lists its file's records too, as it does those naming the file.
        ("src/a.rs::T", &[], &[], &["d-line"]),
    ];
    for (part, in_force, whole, on_its_page) in cases {
        assert_eq!(
            remembered(&served, &format!("part={part}")),
            in_force,
            "{part}"
        );
        let asks = format!("historical=yes&part={part}");
        assert_eq!(remembered(&served, &asks), whole, "{asks}");
        let page: Vec<(&str, bool)> = on_its_page.iter().map(|id| (*id, false)).collect();
        assert_eq!(
            listed(&records_at(&served, part, 0)),
            page,
            "the page of {part}"
        );
    }
}

/// GIVEN a function that a decision and a finding of an ended run name, beside an obligation naming it
/// that `rigger peers` does not list, WHEN `rigger reset --runs` takes the ended run's records out of
/// the graph, THEN the built dash lists the function's two records as before, and never the obligation.
/// A lesson recorded at a terminal while the dash serves is listed by its next answer, with no graph
/// built anew, and the page draws each of the dash's own answers.
#[cfg(feature = "symbols")]
#[test]
fn a_parts_records_outlive_a_reset_of_the_runs_and_the_page_draws_them() {
    const RUN: &str = "src/a.rs::run";
    let project = temp_project();
    let root = project.path();
    write_files(root, &[("src/a.rs", "pub fn run() {}\n")]);
    git_commit_all(root, "source");
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let of = |run: &'static str| [run, clone.as_str(), host.as_str(), "engine"];
    let owed = json!({"owner": "op", "reason": "r", "closes": "c"});
    seed_on_the_run(root, started(of("run-1")));
    emit_decision(
        root,
        &json!({"id": "d-1", "summary": "<b>one</b>", "governs": [RUN]}),
    );
    let finding = json!({"id": "f-1", "by": "lens", "summary": "slow", "about": ["src/a.rs"]});
    emit(root, TYPE_REVIEW_FINDING, &finding.to_string());
    seed_on_the_run(root, started(of("run-2")));
    seed_on_the_run(
        root,
        decision(json!({"id": "o-1", "summary": "due", "governs": [RUN], "owed": owed})),
    );
    run_rigger_ok(root, &["graph", "build"]);
    let state = tempfile::tempdir().unwrap();
    let before = {
        let (_dash, served) = dash_over(root, state.path());
        records_at(&served, RUN, 0)
    };
    assert_eq!(listed(&before), [("d-1", true), ("f-1", false)]);
    assert_eq!(before["total"], 2);

    let envs = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
    let out = run_rigger_envs_ok(root, &["reset", "--runs"], &envs);
    assert!(out.contains("pruned 2 "), "{out}");
    let (_dash, served) = dash_over(root, state.path());
    assert_eq!(records_at(&served, RUN, 0), before, "after the reset");

    let lesson = json!({"id": "l-1", "summary": "learned", "about": [RUN]});
    emit(root, TYPE_LESSON_LEARNED, &lesson.to_string());
    let after = records_at(&served, RUN, 0);
    let drive = over_the_records(&format!(
        r#"
        // A record's own texts, without when it was recorded.
        const read = function(){{ return shown()[1].slice(2).map(function(row){{ return [row[0], row[1], row[3]]; }}); }};
        const IT = "Names this part itself";
        const D = [["decision"], ["d-1", "<b>one</b>", IT], ["run-1"]];
        const F = [["finding"], ["f-1", "slow", "Historical: ", "recorded before this run"], ["run-1"]];
        await settle(); await answer(true, {before});
        same([shown()[0], read()], ["2 records.", [D, F]], "the ended run's");
        await again(); await answer(true, {after});
        same([shown()[0], read()], ["3 records.", [[["lesson"], ["l-1", "learned", IT], ["run-2"]], D, F]], "and the lesson");
        "#
    ));
    let claim = "the page draws the built dash's own answers of a part's records";
    drive_page("#/map/src/a.rs::run", "UTC", true, &drive, claim);
}

/// GIVEN a project with no log, WHEN the dash is asked for the records of a part, THEN it lists none and
/// makes no log; GIVEN a store that cannot be read, THEN the answer is a 500 that says why, never an
/// empty list. GIVEN more records of the part than one answer lists, WHEN it is asked again with how
/// many the page shows, THEN it lists those and more, until all are listed.
#[test]
fn the_records_of_a_part_are_listed_until_all_are_and_a_broken_store_says_why() {
    let project = temp_project();
    let root = project.path();
    std::fs::create_dir_all(rigger_file(root, "")).unwrap();
    let state = tempfile::tempdir().unwrap();
    let log = rigger_file(root, "events.db");
    let (_dash, served) = dash_over(root, state.path());
    let answer = records_at(&served, "src/a.rs", 0);
    assert_eq!((&answer["total"], listed(&answer)), (&json!(0), vec![]));
    assert!(!log.exists(), "the read makes no log");

    std::fs::write(&log, NOT_A_DATABASE_BYTES).unwrap();
    let answer = http_probe(&served, &format!("{RECORDS}?id=src")).expect("the dash answers");
    let why = format!("dash: reading the store failed: event store: {NOT_A_DATABASE}");
    assert_eq!(
        (answer.lines().next(), body_of(&answer)),
        (Some("HTTP/1.1 500 Internal Server Error"), why.as_str())
    );
    std::fs::remove_file(&log).unwrap();

    init_event_log(root);
    let ids: Vec<String> = (0..120).map(|nth| format!("d-{nth}")).collect();
    for id in &ids {
        seed_on_the_run(root, ruling(id, &["src/a.rs"]));
    }
    // (how many the page shows, how many are listed then)
    for (shown, count) in [(0, 50), (50, 100), (100, 120)] {
        let answer = records_at(&served, "src/a.rs", shown);
        let newest: Vec<(&str, bool)> = (ids.iter().rev().take(count))
            .map(|id| (id.as_str(), true))
            .collect();
        assert_eq!(listed(&answer), newest, "{shown} shown");
        assert_eq!(answer["total"], 120, "{shown} shown");
    }
}

/// THE RECORDS OF A PART ARE ASKED FOR BY THEMSELVES: their route answers from the memory's provider
/// alone, for the whole id the address escapes, every other refusing to be asked, the part's among them.
#[test]
fn the_route_of_a_parts_records_reads_the_memory_alone() {
    let target = format!("{RECORDS}?id=%2Fa%20b%3Fe%3D%2541%26f&shown=0");
    let memory = || Ok(memory_of(&[ruling("d-1", &["/a b?e=%41&f"])]));
    let raw = get_raw_reading_memory(&target, memory);
    let (headers, body) = split_response(&raw);
    assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"));
    let type_ = header_value(headers, "Content-Type");
    assert_eq!(type_, Some("application/json"));
    let mut answer: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(listed(&answer), [("d-1", true)]);
    answer["shown"].take();
    assert_eq!(
        answer,
        json!({"total": 1, "shown": null}),
        "and nothing else"
    );

    let raw = get_raw_reading_memory(&target, || Err("why".to_string()));
    let (headers, body) = split_response(&raw);
    assert_eq!(
        (headers.lines().next(), body),
        (
            Some("HTTP/1.1 500 Internal Server Error"),
            b"dash: reading the store failed: why".as_slice()
        )
    );
}

/// `drive` over the place of a part's records: `at`, an element of the Knowledge view by its id;
/// `shown`, what stands there, each paragraph as its words and each table as its label and its rows of
/// cells, each cell as its own texts; `links`, each link there as its words and address; `urls`, what
/// each request so far asks for; `record`, one record with what `given` says of it; `records`, the
/// answer that lists `shown` of `total`; `answer`, which answers the latest request; and `again`, which has the open part shown anew, as when a closed stream is recovered.
fn over_the_records(drive: &str) -> String {
    format!(
        r##"
        const at = function(id){{ const e = document.getElementById(id);
          if (!e || e.within !== "map") throw new Error("the Knowledge view holds no element " + id); return e; }};
        const within = function(e){{ return [e].concat(e.kids.flatMap(within)); }};
        const lines = function(table){{ return table.kids.flatMap(function(part){{ return part.kids.map(function(tr){{ return tr.kids.map(texts); }}); }}); }};
        const shown = function(){{ return at("partRecordsRead").kids.map(function(kid){{
          return kid.tagName === "TABLE" ? [kid.getAttribute("aria-label")].concat(lines(kid)) : kid.textContent; }}); }};
        const anchors = function(){{ return within(at("partRecordsRead")).filter(function(e){{ return e.tagName === "A"; }}); }};
        const links = function(){{ return anchors().map(function(a){{ return [a.textContent, a.getAttribute("href")]; }}); }};
        const urls = function(){{ return askedPartRecords.map(function(a){{ return a.url; }}); }};
        const record = function(given){{ return Object.assign({{ kind: "decision", id: "d-1", summary: "one", at: 1000000000,
          run: {{ kind: "outside" }}, mark: null, names_part: false }}, given); }};
        const records = function(shown, total){{
          return {{ total: total === undefined ? shown.length : total, shown: shown }}; }};
        const answer = async function(ok, body){{ askedPartRecords[askedPartRecords.length - 1](ok, body); await settle(); }};
        const again = async function(){{ source.readyState = EventSource.CLOSED; source.onerror(); await settle(); }};
        const NONE = "no record names this part", READING = "Reading the records of this part.";
        const HEAD = [["Kind"], ["Record"], ["Recorded"], ["Run"]];
        const T = new Date(1e12).toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }});
        const ONE = ["The records of this part", HEAD, [["decision"], ["d-1", "one"], [T], ["recorded outside a run"]]];
        {drive}"##
    )
}

/// WHAT A PERSON READS OF A PART'S RECORDS, opened from its address alone and whether or not the
/// console's core loads: how many there are, then each in the order the answer has them, with its kind,
/// its id leading to its own page, its summary, when it was recorded and its run, one that names the
/// part marked so and a historical one marked with its reason. Text that holds markup shows as text.
/// With none, that no record names the part.
#[test]
fn a_person_reads_the_records_of_a_part() {
    let drive = over_the_records(
        r##"
        same([at("partRecords").hidden, shown()], [false, [READING]], "before an answer");
        await settle();
        same(urls().slice(-1), ["/api/console/part/records?id=src%2Fa.rs%3A%3Arun&shown=0"], "asked for");
        await answer(true, records([
          record({ kind: "lesson", id: "l/1", summary: "<i>it</i>", names_part: true, run: { kind: "run", id: "r-1" } }),
          record({ names_part: true, mark: { reason: "superseded by d-2", by: { id: "d-2", listed: true } } }),
          record({ kind: "finding", id: "f-1", mark: { reason: "recorded before this run", by: null }, run: { kind: "not-recorded" } }),
        ]));
        const IT = "Names this part itself";
        same(shown(), ["3 records.", ["The records of this part", HEAD,
          [["lesson"], ["l/1", "<i>it</i>", IT], [T], ["r-1"]],
          [["decision"], ["d-1", "one", IT, "Historical: ", "superseded by d-2"], [T], ["recorded outside a run"]],
          [["finding"], ["f-1", "one", "Historical: ", "recorded before this run"], [T], ["run not recorded"]]]], "the records");
        same(links(), [["l/1", "#/map/memory/record/l/1"], ["d-1", "#/map/memory/record/d-1"],
          ["superseded by d-2", "#/map/memory/record/d-2"], ["f-1", "#/map/memory/record/f-1"]], "each leads to its page");
        // (what is answered, what stands)
        for (const [given, stands] of [
          [records([record({})]), ["1 record.", ONE]],
          [records([]), [NONE]],
        ]) {
          location.hash = "#/map"; await settle(); location.hash = "#/map/src/a.rs::run"; await settle();
          await answer(true, given); same([shown(), at("partRecordsMore").hidden], [stands, true], JSON.stringify(stands));
        }
        "##,
    );
    for boots in [true, false] {
        let claim = format!("a person reads the records of a part, the core loading: {boots}");
        drive_page("#/map/src/a.rs::run", "UTC", boots, &drive, &claim);
    }
}

/// A LIST CUT SHORT SAYS HOW MANY OF HOW MANY AND LETS A PERSON ASK FOR MORE until all are shown: the
/// request says how many stand, what stands stays until the answer, and the part shown again lists as
/// many as it did. Another part begins at its first records.
#[test]
fn a_person_asks_for_more_of_a_parts_records_until_all_are_shown() {
    let drive = over_the_records(
        r##"
        const many = function(n){ return Array.from({ length: n }, function(_, nth){ return record({ id: "d-" + nth }); }); };
        const more = at("partRecordsMore");
        const said = function(){ return [shown()[0], anchors().length, more.hidden]; };
        const asks = function(want, when){ same(urls().slice(-1), ["/api/console/part/records?id=" + want], when); };
        await settle(); same(more.hidden, true, "before an answer");
        await answer(true, records(many(2), 5));
        same([said(), more.textContent], [["5 records. The first 2 of 5 are listed.", 2, false], "Show more records"], "cut short");
        more.click(); await settle(); asks("one&shown=2", "asked for more");
        same(said(), ["5 records. The first 2 of 5 are listed.", 2, false], "what stands stays");
        await answer(true, records(many(4), 5));
        same(said(), ["5 records. The first 4 of 5 are listed.", 4, false], "more");
        more.click(); await settle(); asks("one&shown=4", "asked for the rest");
        await answer(true, records(many(5))); same(said(), ["5 records.", 5, true], "all");
        const count = askedPartRecords.length;
        await again(); asks("one&shown=4", "shown again it asks for as many"); await answer(true, records(many(5)));
        same([askedPartRecords.length, said()], [count + 1, ["5 records.", 5, true]], "once, and as many stand");
        location.hash = "#/map/two"; await settle(); asks("two&shown=0", "another part");
        same([shown(), more.hidden], [[READING], true], "of which nothing stands yet");
        "##,
    );
    let claim = "a person asks for more of a part's records";
    drive_page("#/map/one", "UTC", true, &drive, claim);
}

/// THE RECORDS STAND ON THEIR OWN beside the part: with the part unread, or at an address that names no
/// part, they are listed beneath what is said of that; with the records unread, that and why stands in
/// their place alone, while the part stays, until they are read again. They show wherever a part does
/// and nowhere else: not with the groups, and not at the memory's addresses. An older answer never takes
/// a newer one's place.
#[test]
fn a_parts_records_and_the_part_fail_apart() {
    let drive = over_the_records(
        r##"
        const part = function(){ return at("partRead").textContent; };
        const answerPart = async function(ok, body){ askedPart[askedPart.length - 1](ok, body); await settle(); };
        await settle();
        for (const [ok, body, words] of [
          [false, "no graph", "This part could not be read: no graph"],
          [true, { found: "nothing" }, "This address names no part: the graph holds none with the id src/gone.rs."],
        ]) {
          await again(); await answerPart(ok, body); await answer(true, records([record({})]));
          same([part(), shown()], [words, ["1 record.", ONE]], words);
        }
        const stood = part();
        for (const [end, why] of [
          [function(asked){ asked(false, "dash: <b>why</b>"); }, "dash: <b>why</b>"],
          [function(asked){ asked.lost("Failed to fetch"); }, "Failed to fetch"],
        ]) {
          await again(); await answer(true, records([record({})], 2));
          await again(); end(askedPartRecords[askedPartRecords.length - 1]); await settle();
          same([shown(), at("partRecordsMore").hidden, part()], [["The records of this part could not be read: " + why], true, stood], why);
          same(failures("map").filter(function(said){ return /failed:/.test(said); }), [], "said once");
        }
        await again(); await answer(true, records([])); same(shown(), [NONE], "read again");
        const last = askedPartRecords.length;
        await again(); await again(); await answer(true, records([record({})]));
        askedPartRecords[last](true, records([])); await settle(); same(shown(), ["1 record.", ONE], "an older answer comes last");
        const count = askedPartRecords.length;
        for (const hash of ["#/map", "#/map/memory", "#/map/memory/record/d-1", "#/map/memory/src/a.rs"]) {
          location.hash = hash; await settle(); same([at("partRecords").hidden, askedPartRecords.length], [true, count], hash);
        }
        for (const id of ["src/memory", "memory.rs"]) {
          location.hash = "#/map/" + id; await settle();
          same([at("partRecords").hidden, urls().slice(-1)], [false, ["/api/console/part/records?id=" + encodeURIComponent(id) + "&shown=0"]], id);
        }
        "##,
    );
    let claim = "a part's records and the part fail apart";
    drive_page("#/map/src/gone.rs", "UTC", true, &drive, claim);
}

/// STEPPED BACK THE RECORDS ARE STILL TODAY'S, which their own place says, and each of their links keeps
/// the moment the slider shows.
#[test]
fn a_parts_records_show_the_present_at_the_moment_the_slider_shows() {
    let drive = over_the_records(
        r##"
        const today = function(){ return at("partRecordsToday").hidden ? null : at("partRecordsToday").textContent; };
        const TODAY = "As of today: the time slider does not move these records.";
        await settle(); await answer(true, records([record({})]));
        const count = askedPartRecords.length, stood = shown();
        same([today(), links()], [null, [["d-1", "#/map/memory/record/d-1"]]], "live");
        slide(1);
        same([today(), links()], [TODAY, [["d-1", "#/map/memory/record/d-1?at=1"]]], "stepped back");
        same([shown(), askedPartRecords.length], [stood, count], "what stands is as it was");
        key("End"); same([today(), links()], [null, [["d-1", "#/map/memory/record/d-1"]]], "live again");
        slide(1); anchors()[0].click(); await settle();
        same([location.hash, at("partRecords").hidden], ["#/map/memory/record/d-1?at=1", true], "followed");
        location.hash = "#/map/other?at=1"; await settle(); same(today(), TODAY, "opened at a moment");
        "##,
    );
    let claim = "a part's records show the present";
    drive_page("#/map/src/a.rs", "UTC", true, &drive, claim);
}
