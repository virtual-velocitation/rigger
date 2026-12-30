//! Periphery tests for spec 303: a part of the project's code opens at the address of its id, in the
//! console's Knowledge view. The built binary's dash is asked for parts over a real project whose
//! graph was built, not built, and cannot be compared or read; a part's users, its hub mark and the
//! tests that refer to it are held against what `rigger graph --lookup` prints; the route is proven
//! to read the part alone; and the served page's own script is run under node, over a stand-in
//! browser built from the served markup, for what a person reads of a part, which address leads to
//! it, and when the page asks.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::{emit, init_event_log, run_rigger_ok, temp_project};
use common::fixtures::{git_commit_all, git_out, write_files};
use common::served::{body_of, get_raw_reading_part, header_value, http_probe, split_response};
use rigger::contextgraph::part::{
    Comment, Found, Listed, Part, PartRef, Records, TestRef, UsedBy, Uses,
};
use rigger::contextgraph::query::ConceptRef;
use rigger::contextgraph::REFERRER_LABELS;
use serde_json::{json, Value};
use std::path::Path;

/// The route the page asks for one part.
const PART: &str = "/api/console/part";

/// The address, on the dash, of the part `id`: every character that is no letter or digit escaped.
fn about(id: &str) -> String {
    let escaped: String = (id.bytes())
        .map(|b| match b.is_ascii_alphanumeric() {
            true => char::from(b).to_string(),
            false => format!("%{b:02X}"),
        })
        .collect();
    format!("{PART}?id={escaped}")
}

/// A crate whose documented `draw_all` calls `helper` twice, `shared`, which `src/a.rs` and
/// `src/b.rs` both define, `vanish`, which nothing does, and `Canvas::made`; whose `helper` six
/// product functions and one test call; whose `Display` for `Canvas<'_>` is written in an id
/// that holds spaces and angle brackets; and whose test file holds a documented helper, one that is
/// not and a documented test.
const CRATE: [(&str, &str); 5] = [
    (
        "src/lib.rs",
        "//! The drawing.\n\
         \n\
         /// Draws a canvas.\n\
         ///\n\
         /// It uses <b>every</b> helper.\n\
         pub fn draw_all(canvas: &Canvas<'_>) -> usize {\n\
         \x20   helper();\n\
         \x20   shared();\n\
         \x20   vanish(helper());\n\
         \x20   Canvas::made()\n\
         }\n\
         \n\
         pub fn helper() -> usize {\n\
         \x20   1\n\
         }\n\
         \n\
         pub struct Canvas<'a> {\n\
         \x20   pub name: &'a str,\n\
         }\n\
         \n\
         impl<'a> Canvas<'a> {\n\
         \x20   pub fn made() -> usize {\n\
         \x20       helper()\n\
         \x20   }\n\
         }\n\
         \n\
         impl std::fmt::Display for Canvas<'_> {\n\
         \x20   fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {\n\
         \x20       helper();\n\
         \x20   }\n\
         }\n\
         \n\
         #[cfg(test)]\n\
         mod tests {\n\
         \x20   use super::*;\n\
         \n\
         \x20   #[test]\n\
         \x20   fn it_helps() {\n\
         \x20       helper();\n\
         \x20   }\n\
         }\n",
    ),
    ("src/a.rs", "pub fn shared() {}\n"),
    ("src/b.rs", "pub fn shared() {}\n"),
    (
        "src/many.rs",
        "pub fn one() {\n    crate::helper();\n}\n\
         pub fn two() {\n    crate::helper();\n}\n\
         pub fn three() {\n    crate::helper();\n}\n",
    ),
    (
        "tests/it.rs",
        "/// Draws once.\nfn drawn() {}\n\n\
         fn blank() {}\n\n\
         /// Checks.\n#[test]\nfn whole() {}\n",
    ),
];

/// The id of the `fmt` of [`CRATE`]'s `Display`.
const FMT: &str = "src/lib.rs::<Canvas<'_> as std::fmt::Display>::fmt";

/// A project holding [`CRATE`], committed.
fn a_crate() -> tempfile::TempDir {
    let project = temp_project();
    write_files(project.path(), &CRATE);
    git_commit_all(project.path(), "source");
    project
}

/// What the dash at `served` answers for the part `id`.
fn part_at(served: &str, id: &str) -> Value {
    json_at(served, &about(id))
}

/// GIVEN a project whose code was built into a graph beside its records, WHEN the built dash is
/// asked for a part by its id, THEN it answers all the graph gives of it, and tells an id the graph
/// holds nothing for from a part whose code it withholds.
#[cfg(feature = "symbols")]
#[test]
fn the_built_dash_answers_a_part_by_its_id() {
    let project = a_crate();
    let root = project.path();
    init_event_log(root);
    for (type_, record) in [
        (
            "DecisionMade",
            r#"{"id":"d1","summary":"draw","governs":["src/lib.rs::draw_all"]}"#,
        ),
        (
            "DecisionMade",
            r#"{"id":"d2","summary":"file","governs":["src/lib.rs"]}"#,
        ),
        (
            "ReviewFinding",
            r#"{"id":"f1","summary":"slow","about":["src/lib.rs"]}"#,
        ),
    ] {
        emit(root, type_, record);
    }
    run_rigger_ok(root, &["graph", "build"]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    let drawn = part_at(&served, "src/lib.rs::draw_all");
    let list = |shown: &[Value]| json!({"total": shown.len(), "shown": shown});
    let part = |id: &str, kind: &str| json!({"id": id, "kind": kind, "test": false});
    let mut want = json!({
        "found": "part",
        "id": "src/lib.rs::draw_all",
        "name": "draw_all",
        "kind": "function",
        "test": false,
        "file": "src/lib.rs",
        "file_opens": true,
        "line": 6,
        "concepts": list(&[]),
        "comment": {
            "read": "carried",
            "text": "Draws a canvas.\n\nIt uses <b>every</b> helper.",
        },
        "records": {"decisions": 1, "findings": 0},
        "file_records": {"decisions": 1, "findings": 1},
        "uses": {
            "sure": list(&[
                part("src/lib.rs::Canvas", "type"),
                part("src/lib.rs::Canvas<'a>::made", "method"),
                part("src/lib.rs::helper", "function"),
            ]),
            "unsure": list(&[json!("shared")]),
            "undefined": list(&[json!("vanish")]),
        },
        "used_by": {"sure": list(&[]), "unsure": list(&[]), "hub_above": null},
        "tests": list(&[]),
        "holds": null,
    });
    // The groups are the community pass's to name.
    assert!(drawn["group"].is_string(), "{drawn}");
    want["group"] = drawn["group"].clone();
    assert_eq!(drawn, want);

    // (the part, what is said of its comment)
    for (id, comment) in [
        (FMT, json!({"read": "none"})),
        ("src/lib.rs::Canvas", json!({"read": "none"})),
        ("src/lib.rs::Canvas.name", json!({"read": "none"})),
        ("src/lib.rs::impl Canvas<'a>", json!({"read": "none"})),
        (
            "tests/it.rs::drawn",
            json!({"read": "carried", "text": "Draws once."}),
        ),
        ("tests/it.rs::blank", json!({"read": "none"})),
        ("tests/it.rs::whole", json!({"read": "unread"})),
        ("src/lib.rs::tests::it_helps", json!({"read": "unread"})),
    ] {
        let read = part_at(&served, id);
        assert_eq!((&read["id"], &read["comment"]), (&json!(id), &comment));
    }
    let tests = part_at(&served, "src/lib.rs::helper")["tests"].clone();
    assert_eq!(
        tests,
        list(&[json!({"test": "src/lib.rs::tests::it_helps", "at": "src/lib.rs:39"})])
    );
    for id in ["src/lib.rs::nope", "src/lib.rs::%shared", ""] {
        assert_eq!(part_at(&served, id), json!({"found": "nothing"}), "{id:?}");
    }

    let head = git_out(root, &["rev-parse", "HEAD"]);
    let worktree = root.canonicalize().unwrap().display().to_string();
    std::fs::write(root.join(".git").join("index"), "unreadable").unwrap();
    let why = format!("describes {head}; {worktree} cannot be compared; 1 withheld");
    assert_eq!(
        part_at(&served, "src/lib.rs::draw_all"),
        json!({"found": "withheld", "why": why})
    );
}

/// One entry `rigger graph --lookup` prints of what refers to a part: the site's id, its
/// `file:line`, whether it is marked as test code and whether it is marked `?`.
struct Entry {
    site: String,
    at: String,
    test: bool,
    unsure: bool,
}

/// The entries `rigger graph --lookup <term>`, asked with `tests` as its tests filter, prints of
/// what refers to `id`.
fn entries(root: &Path, term: &str, tests: &str, id: &str) -> Vec<Entry> {
    let printed = run_rigger_ok(root, &["graph", "--lookup", term, "--tests", tests]);
    let of_id = (printed.lines())
        .skip_while(|line| !(line.starts_with("- ") && line.contains(&format!(" {id} ("))))
        .skip(1)
        .take_while(|line| line.starts_with("  "));
    let mut found = Vec::new();
    for line in of_id {
        let of_label = |(_, label): &(_, &str)| line.strip_prefix(&format!("  {label}: "));
        let Some(listed) = REFERRER_LABELS.iter().find_map(of_label) else {
            continue; // the comment's first line
        };
        for entry in listed.split("; ") {
            // `<file>:<line> <site> (<kind>)[ [test]][ ?]`
            let (at, site) = entry.split_once(' ').unwrap();
            let (site, rest) = site.rsplit_once(" (").unwrap();
            found.push(Entry {
                site: site.to_string(),
                at: at.to_string(),
                test: rest.contains(" [test]"),
                unsure: rest.ends_with(" ?"),
            });
        }
    }
    found
}

/// What `rigger graph --lookup` prints that uses `id`, less the part itself and the tests: each site
/// once, and whether it is marked `?`, which it is only when no entry of it is not.
fn looked_up(root: &Path, term: &str, id: &str) -> Vec<(String, bool)> {
    let mut sites = std::collections::BTreeMap::new();
    for entry in entries(root, term, "exclude", id) {
        *sites.entry(entry.site).or_insert(true) &= entry.unsure;
    }
    sites.remove(id);
    sites.into_iter().collect()
}

/// WHAT USES A PART IS WHAT THE LOOKUP SAYS USES IT: over a built project, a part's sure and unsure
/// users are the referrers `rigger graph --lookup` prints of it, unmarked and marked `?`, whether
/// one definition fits a use by its file, by its name alone or several do; its count is of the sure
/// ones, and it is marked a hub above five. At the other end of each sure use the part is listed as
/// sure to be used, and of no unsure one.
#[cfg(feature = "symbols")]
#[test]
fn a_parts_users_and_its_hub_mark_are_those_the_lookup_prints() {
    let project = a_crate();
    let root = project.path();
    run_rigger_ok(root, &["graph", "build"]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let ids = |list: &Value| -> Vec<String> {
        (list["shown"].as_array().unwrap().iter())
            .map(|part| part["id"].as_str().unwrap().to_string())
            .collect()
    };

    // (the part, the name the lookup is asked for, how many are sure to use it, how many may, the
    // bound a hub is above)
    let rows = [
        ("src/lib.rs::helper", "helper", 6, 0, json!(5)),
        ("src/lib.rs::draw_all", "draw_all", 0, 0, json!(null)),
        ("src/lib.rs::Canvas", "Canvas", 3, 0, json!(null)),
        ("src/a.rs::shared", "shared", 0, 1, json!(null)),
        ("src/b.rs::shared", "shared", 0, 1, json!(null)),
    ];
    for (id, term, sure, unsure, hub_above) in rows {
        let used_by = part_at(&served, id)["used_by"].clone();
        let printed = looked_up(root, term, id);
        let split = |marked: bool| -> Vec<String> {
            (printed.iter().filter(|(_, unsure)| *unsure == marked))
                .map(|(site, _)| site.clone())
                .collect()
        };
        assert_eq!(ids(&used_by["sure"]), split(false), "{id}: sure");
        assert_eq!(ids(&used_by["unsure"]), split(true), "{id}: unsure");
        assert_eq!(
            (&used_by["sure"]["total"], &used_by["unsure"]["total"]),
            (&json!(sure), &json!(unsure)),
            "{id}"
        );
        assert_eq!(used_by["hub_above"], hub_above, "{id}");
        for (user, unsure) in printed {
            let uses = part_at(&served, &user)["uses"].clone();
            assert_eq!(
                ids(&uses["sure"]).contains(&id.to_string()),
                !unsure,
                "{user} uses {id}"
            );
        }
    }
}

/// THE TESTS THAT REFER TO A PART ARE THOSE THE LOOKUP PRINTS OF IT, each with where it does: a test
/// that reads a constant, names a type or reads a field refers to it as one that calls a function
/// does, and so does a test file that imports it. They stand in the order of the files and their
/// lines. One the lookup marks `?`, since several parts fit it, is in no part's list, and what no
/// test refers to lists none.
#[cfg(feature = "symbols")]
#[test]
fn the_tests_that_refer_to_a_part_are_those_the_lookup_prints() {
    let project = temp_project();
    let root = project.path();
    let files = [
        (
            "src/lib.rs",
            "pub const LIMIT: usize = 3;\n\
             pub const SPARE: usize = 4;\n\
             pub struct Canvas {\n\
             \x20   pub width: usize,\n\
             }\n\
             pub fn area() -> usize {\n\
             \x20   LIMIT + SPARE\n\
             }\n\
             #[cfg(test)]\n\
             mod tests {\n\
             \x20   #[test]\n\
             \x20   fn it_reads() {\n\
             \x20       let read = super::LIMIT;\n\
             \x20       super::area();\n\
             \x20   }\n\
             }\n",
        ),
        (
            "tests/it.rs",
            "use made::Canvas;\n\
             #[test]\n\
             fn whole() {\n\
             \x20   let drawn: Canvas = made::blank;\n\
             \x20   let wide = drawn.width;\n\
             \x20   made::area();\n\
             \x20   let either = EITHER;\n\
             }\n",
        ),
        ("src/a.rs", "pub const EITHER: usize = 1;\n"),
        ("src/b.rs", "pub const EITHER: usize = 2;\n"),
    ];
    write_files(root, &files);
    git_commit_all(root, "source");
    run_rigger_ok(root, &["graph", "build"]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    let (reads, whole) = ("src/lib.rs::tests::it_reads", "tests/it.rs::whole");
    let it = "tests/it.rs";
    type Places<'a> = &'a [(&'a str, &'a str)];
    // (the part, the name the lookup is asked for, each test that refers to it and where, each the
    // lookup marks `?` and where)
    let rows: [(&str, &str, Places<'_>, Places<'_>); 6] = [
        (
            "src/lib.rs::area",
            "area",
            &[(reads, "src/lib.rs:14"), (whole, "tests/it.rs:6")],
            &[],
        ),
        (
            "src/lib.rs::LIMIT",
            "LIMIT",
            &[(reads, "src/lib.rs:13")],
            &[],
        ),
        (
            "src/lib.rs::Canvas",
            "Canvas",
            &[(it, "tests/it.rs:1"), (whole, "tests/it.rs:4")],
            &[],
        ),
        (
            "src/lib.rs::Canvas.width",
            "width",
            &[(whole, "tests/it.rs:5")],
            &[],
        ),
        (
            "src/a.rs::EITHER",
            "EITHER",
            &[],
            &[(whole, "tests/it.rs:7")],
        ),
        ("src/lib.rs::SPARE", "SPARE", &[], &[]),
    ];
    for (id, term, sure, unsure) in rows {
        let printed = entries(root, term, "include", id);
        let marked = |unsure: bool| -> Vec<(&str, &str)> {
            let mut places: Vec<_> = (printed.iter())
                .filter(|entry| entry.test && entry.unsure == unsure)
                .map(|entry| (entry.site.as_str(), entry.at.as_str()))
                .collect();
            places.sort_unstable();
            places
        };
        assert_eq!(
            (marked(false), marked(true)),
            (sure.to_vec(), unsure.to_vec()),
            "{id}: the lookup"
        );
        let shown: Vec<Value> = (sure.iter())
            .map(|(test, at)| json!({"test": test, "at": at}))
            .collect();
        assert_eq!(
            part_at(&served, id)["tests"],
            json!({"total": shown.len(), "shown": shown}),
            "{id}: its page"
        );
    }
}

/// ITS GROUP AND ITS CONCEPTS ARE THE BUILT GRAPH'S, and each concept leads on: a definition says the
/// group and the concept it is in by their names, one no document names says no concept, the concept
/// opens on the document and the code that make it up, and a file on what it holds. What the document
/// cites and the graph holds nothing for is no part: the concept does not list it, and its address
/// names none. A part says its file opens where the file's own address names a part, and that it does
/// not for a remark in a file the graph holds nothing else of.
#[cfg(feature = "symbols")]
#[test]
fn a_part_s_group_and_concepts_are_those_the_built_graph_gives_it() {
    let project = temp_project();
    let root = project.path();
    let files = [
        (
            "docs/run-design.md",
            "# How it runs\n\nThe code is `src/a.rs`, and `src/a.rs::run` starts it, as `src/gone.rs:9` did.\n",
        ),
        (
            "src/a.rs",
            "//! The runner.\npub struct Kind;\npub fn run() {\n    help();\n}\n",
        ),
        ("src/b.rs", "pub fn help() {}\n"),
        ("page.html", "<p>\n// NOTE: drawn by hand.\n</p>\n"),
    ];
    write_files(root, &files);
    git_commit_all(root, "source");
    run_rigger_ok(root, &["graph", "build"]);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    let list = |shown: &[Value]| json!({"total": shown.len(), "shown": shown});
    let runs = || list(&[json!({"id": "concept/1/0", "label": "How it runs"})]);
    let part = |id: &str, kind: &str| json!({"id": id, "kind": kind, "test": false});
    // (the part, its name, kind, file, group, concepts and what it holds)
    let rows = [
        (
            "src/a.rs::run",
            json!(["run", "function", "src/a.rs", "run", runs(), null]),
        ),
        (
            "src/b.rs::help",
            json!(["help", "function", "src/b.rs", "run", list(&[]), null]),
        ),
        (
            "concept/1/0",
            json!([
                "How it runs",
                "concept",
                null,
                null,
                list(&[]),
                list(&[
                    part("docs/run-design.md", "design-doc"),
                    part("src/a.rs", "file"),
                    part("src/a.rs::run", "function"),
                ]),
            ]),
        ),
        (
            "src/a.rs",
            json!([
                "src/a.rs",
                "file",
                "src/a.rs",
                "src/a.rs",
                runs(),
                list(&[
                    part("src/a.rs::Kind", "type"),
                    part("src/a.rs::run", "function")
                ]),
            ]),
        ),
    ];
    for (id, want) in rows {
        let read = part_at(&served, id);
        let said = ["name", "kind", "file", "group", "concepts", "holds"].map(|key| &read[key]);
        assert_eq!(json!(said), want, "{id}");
    }
    let cited = "src/gone.rs:9";
    let seen = run_rigger_ok(root, &["graph", "--show", cited]);
    assert!(seen.contains("kind artifact"), "the graph holds it: {seen}");
    assert_eq!(part_at(&served, cited), json!({"found": "nothing"}));

    // (the part, the file it is defined in, whether that opens, what the file's own address finds)
    for (id, file, opens, found) in [
        ("src/a.rs::run", "src/a.rs", true, "part"),
        ("page.html#L2", "page.html", false, "nothing"),
    ] {
        let read = part_at(&served, id);
        assert_eq!(
            (&read["file"], &read["file_opens"]),
            (&json!(file), &json!(opens)),
            "{id}"
        );
        assert_eq!(part_at(&served, file)["found"], found, "{file}");
    }
}

/// A READ THAT FAILS IS A 500 CARRYING ITS REASON ALONE, and stops no other: where no graph was
/// built, and where the file the graph is kept in is none, the dash says which while it goes on
/// answering for the runs.
#[test]
fn a_part_that_cannot_be_read_says_why_and_the_rest_is_answered() {
    let project = a_crate();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let graph = root.canonicalize().unwrap().join(".rigger/graph.db");
    let refused = || {
        let answer = http_probe(&served, &about("src/lib.rs")).expect("the dash answers");
        assert_eq!(
            answer.lines().next(),
            Some("HTTP/1.1 500 Internal Server Error"),
            "{answer}"
        );
        assert_eq!(json_at(&served, "/api/console/runs")["runs"], json!([]));
        body_of(&answer).to_string()
    };
    assert_eq!(
        refused(),
        format!("no graph has been built at {}", graph.display())
    );

    std::fs::create_dir_all(graph.parent().unwrap()).unwrap();
    std::fs::write(&graph, "no database at all, and longer than a header").unwrap();
    let why = refused();
    let opened = format!("the graph at {} cannot be opened: ", graph.display());
    assert!(why.starts_with(&opened), "{why}");
}

/// THE PART IS ASKED FOR BY ITSELF: its route answers from the part provider, handed the whole id
/// the address escapes, or "" where it names none, with every other provider refusing to be asked.
#[test]
fn the_part_route_reads_the_part_alone() {
    let id = "/a b/c#d?e=%41&f <g>";
    for (target, want) in [
        (format!("{}&id=second", about(id)), id),
        (PART.to_string(), ""),
    ] {
        let raw = get_raw_reading_part(&target, move |asked| {
            assert_eq!(asked, want);
            Ok(Found::Nothing)
        });
        let (headers, body) = split_response(&raw);
        assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"), "{target}");
        assert_eq!(
            header_value(headers, "Content-Type"),
            Some("application/json")
        );
        assert_eq!(body, br#"{"found":"nothing"}"#, "{target}");
    }
    let raw = get_raw_reading_part(PART, |_| Err("why".to_string()));
    let (headers, body) = split_response(&raw);
    assert_eq!(
        (headers.lines().next(), body),
        (
            Some("HTTP/1.1 500 Internal Server Error"),
            b"why".as_slice()
        )
    );
}

/// `shown`, of `total`.
fn cut<T>(total: usize, shown: Vec<T>) -> Listed<T> {
    Listed { total, shown }
}

fn list<T>(shown: Vec<T>) -> Listed<T> {
    cut(shown.len(), shown)
}

fn part_ref(id: &str, kind: &str, test: bool) -> PartRef {
    PartRef {
        id: id.to_string(),
        kind: kind.to_string(),
        test,
    }
}

fn records(decisions: usize, findings: usize) -> Records {
    Records {
        decisions,
        findings,
    }
}

/// The function `src/a.rs::run`, of which the graph holds nothing but its place.
fn a_function() -> Part {
    Part {
        id: "src/a.rs::run".to_string(),
        name: "run".to_string(),
        kind: "function".to_string(),
        test: false,
        file: Some("src/a.rs".to_string()),
        file_opens: true,
        line: Some(4),
        group: None,
        concepts: list(vec![]),
        comment: Comment::None,
        records: records(0, 0),
        file_records: Some(records(0, 0)),
        uses: Some(Uses {
            sure: list(vec![]),
            unsure: list(vec![]),
            undefined: list(vec![]),
        }),
        used_by: Some(UsedBy {
            sure: list(vec![]),
            unsure: list(vec![]),
            hub_above: None,
        }),
        tests: Some(list(vec![])),
        holds: None,
    }
}

/// `drive` over a part's place: `shown`, what stands there, each heading and paragraph as its own
/// texts and each table as its rows of cells; `links`, each link there as its words and address;
/// `ids`, the part of each request so far; and `answer`, which answers the latest.
fn over_a_part(drive: &str) -> String {
    format!(
        r##"
        const at = function(id){{ const e = document.getElementById(id);
          if (!e || e.within !== "map") throw new Error("the Knowledge view holds no element " + id); return e; }};
        const shown = function(){{ return at("partRead").kids.map(function(kid){{ return kid.tagName !== "TABLE" ? texts(kid).join("|") :
          kid.kids.flatMap(function(part){{ return part.kids.map(function(tr){{ return tr.kids.map(function(td){{ return td.textContent; }}); }}); }}); }}); }};
        const within = function(e){{ return [e].concat(e.kids.flatMap(within)); }};
        const anchors = function(){{ return within(at("partRead")).filter(function(e){{ return e.tagName === "A"; }}); }};
        const links = function(){{ return anchors().map(function(a){{ return [a.textContent, a.getAttribute("href")]; }}); }};
        const ids = function(){{ return askedPart.map(function(a){{ return decodeURIComponent(a.url.slice("{PART}?id=".length)); }}); }};
        const answer = async function(ok, body){{ askedPart[askedPart.length - 1](ok, body); await settle(); }};
        const NOTHING = {{ found: "nothing" }};
        {drive}"##
    )
}

/// WHAT A PERSON READS OF A PART, for each answer: its name, a hub and test code marked beside it; its
/// kind, place, group and concepts and how many decisions and findings concern it; the code's comment,
/// named as that, or that nobody has said what it is for; what it holds, what it uses and what uses
/// it apart, the unsure of each listed under the name the code gives and marked, and a name leading
/// nowhere; the tests that refer to it with where each does; a list cut short with how many of how many;
/// and, of an address that names no part, of one withheld and of a read that failed, just that. Text
/// that holds markup shows as text.
#[test]
fn a_person_reads_all_the_graph_gives_of_a_part() {
    let concept = |id: &str, label: &str| ConceptRef {
        id: id.to_string(),
        label: label.to_string(),
    };
    let names = |names: &[&str]| list(names.iter().map(|n| n.to_string()).collect());
    let test_ref = |test: &str, at: &str| TestRef {
        test: test.to_string(),
        at: at.to_string(),
    };
    let known = Part {
        name: "<b>run</b>".to_string(),
        group: Some("the <i>runners</i>".to_string()),
        concepts: list(vec![
            concept("concept/1/0", "running"),
            concept("c2", "<i>x</i>"),
        ]),
        comment: Comment::Carried {
            text: "Runs <b>it</b>.\n\nTwice.".to_string(),
        },
        records: records(1, 0),
        file_records: Some(records(2, 3)),
        uses: Some(Uses {
            sure: list(vec![part_ref("src/a.rs::helper", "function", false)]),
            unsure: names(&["draw", "T<'a>::new"]),
            undefined: names(&["println"]),
        }),
        used_by: Some(UsedBy {
            sure: cut(6, vec![part_ref("src/b.rs", "file", false)]),
            unsure: list(vec![part_ref("src/c.rs::<T as U>::go", "method", false)]),
            hub_above: Some(5),
        }),
        tests: Some(list(vec![
            test_ref("src/a.rs::tests::checks", "src/a.rs:23"),
            test_ref("tests/it.rs", "tests/it.rs:9"),
        ])),
        ..a_function()
    };
    let test = Part {
        test: true,
        comment: Comment::Unread,
        used_by: Some(UsedBy {
            sure: list(vec![part_ref("tests/it.rs::one", "function", true)]),
            unsure: list(vec![]),
            hub_above: None,
        }),
        tests: None,
        ..a_function()
    };
    let file = Part {
        id: "src/a.rs::run".to_string(),
        name: "src/a.rs".to_string(),
        kind: "file".to_string(),
        file: Some("src/a.rs::run".to_string()),
        file_opens: false,
        line: None,
        records: records(1, 1),
        file_records: None,
        used_by: None,
        tests: None,
        holds: Some(list(vec![
            part_ref("src/a.rs::run", "function", false),
            part_ref("src/a.rs::tests", "module", true),
        ])),
        ..a_function()
    };
    let concept_page = Part {
        name: "running".to_string(),
        kind: "concept".to_string(),
        file: None,
        file_opens: false,
        line: None,
        file_records: None,
        uses: None,
        used_by: None,
        tests: None,
        holds: Some(list(vec![part_ref("docs/d.md", "design-doc", false)])),
        ..a_function()
    };
    let one = || vec![part_ref("a", "type", false)];
    let long = Part {
        concepts: cut(51, vec![concept("c", "c")]),
        uses: Some(Uses {
            sure: cut(52, one()),
            unsure: cut(53, vec!["u".to_string()]),
            undefined: cut(54, vec!["n".to_string()]),
        }),
        used_by: Some(UsedBy {
            sure: cut(55, one()),
            unsure: cut(56, one()),
            hub_above: Some(5),
        }),
        tests: Some(cut(57, vec![test_ref("t", "t:1")])),
        holds: Some(cut(58, one())),
        ..a_function()
    };
    let part = |part: Part| json!(Found::Part(Box::new(part)));
    let facts = |kind: &str, defined: &str, group: &str, concepts: &str, d: &str, f: &str| {
        json!([
            ["Kind", kind],
            ["Defined in", defined],
            ["Group", group],
            ["Concepts", concepts],
            ["Decisions", d],
            ["Findings", f]
        ])
    };
    let unsaid = "nobody has said what this is for: not recorded";
    let none = "No part for sure.";
    let no_test = "No test for sure.";
    let (kinds, uses) = (["Part", "Kind"], ["Name in the code", "Use"]);
    let plain = |concepts: &str| {
        let both = "0 about it, 0 about its file";
        facts("function", "src/a.rs, line 4", "none", concepts, both, both)
    };
    // (what is read, the answer, what stands in the part's place)
    let cases = [
        (
            "a hub the graph knows all of",
            part(known),
            json!([
                "<b>run</b>|hub",
                facts(
                    "function",
                    "src/a.rs, line 4",
                    "the <i>runners</i>",
                    "running, <i>x</i>",
                    "1 about it, 2 about its file",
                    "0 about it, 3 about its file",
                ),
                "The code's own comment",
                "Runs <b>it</b>.\n\nTwice.",
                "What it uses",
                "1 part.",
                [kinds, ["src/a.rs::helper", "function"]],
                "Unsure: 2 names fitting several parts.",
                [uses, ["draw", "unsure"], ["T<'a>::new", "unsure"]],
                "Unsure: 1 name fitting no part of the project.",
                [uses, ["println", "unsure"]],
                "What uses it",
                "6 parts. A hub: rigger marks a part so when more than 5 use it. The first 1 of 6 are listed.",
                [kinds, ["src/b.rs", "file"]],
                "Unsure: 1 part may use it, by a name fitting several parts: not counted above.",
                [kinds, ["src/c.rs::<T as U>::go", "method, unsure"]],
                "Tests that refer to it",
                "2 places.",
                [
                    ["Test", "Where"],
                    ["src/a.rs::tests::checks", "src/a.rs:23"],
                    ["tests/it.rs", "tests/it.rs:9"]
                ],
            ]),
        ),
        (
            "a part nothing is known of",
            part(a_function()),
            json!([
                "run", plain("none"), unsaid, "What it uses", none, "What uses it", none,
                "Tests that refer to it", no_test,
            ]),
        ),
        (
            "a test",
            part(test),
            json!([
                "run|test code",
                plain("none"),
                "The code marks this part as test only, and the graph reads no comment of such a part, so whether it has one is not known.",
                "What it uses",
                none,
                "What uses it",
                "1 part.",
                [kinds, ["tests/it.rs::one", "function, test code"]],
                "Tests that refer to it",
                "Counted on each definition outside the tests, not here.",
            ]),
        ),
        (
            "a file",
            part(file),
            json!([
                "src/a.rs",
                facts("file", "src/a.rs::run", "none", "none", "1 about it", "1 about it"),
                unsaid,
                "What is defined in it",
                "2 parts.",
                [kinds, ["src/a.rs::run", "function"], ["src/a.rs::tests", "module, test code"]],
                "What it uses",
                none,
                "What uses it",
                "Counted on each definition in the code, not here.",
                "Tests that refer to it",
                "Counted on each definition outside the tests, not here.",
            ]),
        ),
        (
            "a concept",
            part(concept_page),
            json!([
                "running",
                facts("concept", "not recorded", "none", "none", "0 about it", "0 about it"),
                unsaid,
                "What it is made of",
                "1 part.",
                [kinds, ["docs/d.md", "design-doc"]],
                "What uses it",
                "Counted on each definition in the code, not here.",
                "Tests that refer to it",
                "Counted on each definition outside the tests, not here.",
            ]),
        ),
        (
            "every list cut short",
            part(long),
            json!([
                "run|hub",
                plain("c The first 1 of 51 are listed."),
                unsaid,
                "What it is made of",
                "58 parts. The first 1 of 58 are listed.",
                [kinds, ["a", "type"]],
                "What it uses",
                "52 parts. The first 1 of 52 are listed.",
                [kinds, ["a", "type"]],
                "Unsure: 53 names fitting several parts. The first 1 of 53 are listed.",
                [uses, ["u", "unsure"]],
                "Unsure: 54 names fitting no part of the project. The first 1 of 54 are listed.",
                [uses, ["n", "unsure"]],
                "What uses it",
                "55 parts. A hub: rigger marks a part so when more than 5 use it. The first 1 of 55 are listed.",
                [kinds, ["a", "type"]],
                "Unsure: 56 parts may use it, by a name fitting several parts: not counted above. The first 1 of 56 are listed.",
                [kinds, ["a", "type, unsure"]],
                "Tests that refer to it",
                "57 places. The first 1 of 57 are listed.",
                [["Test", "Where"], ["t", "t:1"]],
            ]),
        ),
        (
            "an address that names no part",
            json!(Found::Nothing),
            json!(["This address names no part: the graph holds none with the id src/a.rs::run."]),
        ),
        (
            "a part withheld",
            json!(Found::Withheld {
                why: "<b>w</b> cannot be compared".to_string()
            }),
            json!(["The graph withholds the code of this part: <b>w</b> cannot be compared"]),
        ),
    ];
    let cases: Value = cases
        .into_iter()
        .map(|(what, answer, stands)| json!([what, answer, stands]))
        .collect();
    let drive = over_a_part(&format!(
        r##"
        same([at("part").hidden, shown()], [false, ["Reading this part."]], "before an answer");
        for (const [what, body, stands] of {cases}) {{
          location.hash = "#/map"; await settle();
          location.hash = "#/map/src/a.rs::run"; await settle();
          await answer(true, body); same(shown(), stands, what);
        }}
        location.hash = "#/map/src/b.rs"; await settle();
        await answer(false, "no <b>graph</b>"); same(shown(), ["This part could not be read: no <b>graph</b>"], "refused");
        "##
    ));
    for boots in [true, false] {
        let claim = format!("a person reads a part, the core loading: {boots}");
        drive_page("#/map/src/a.rs::run", "UTC", boots, &drive, &claim);
    }
}

/// A PART OPENS AT THE ADDRESS OF ITS ID, WHATEVER THE ID HOLDS: from a link on another part's page,
/// and from its address as a person writes it, as a browser spells it, and as the page wrote it back,
/// at a moment stepped back to as live, the page asks for that id and no other.
#[test]
fn a_part_opens_at_the_address_of_its_id_whatever_the_id_holds() {
    let ids = [
        "src/a.rs",
        "src/x.rs::impl Lookup for T<'a>",
        "docs/d.md#why not",
        "/api/graph?explain=<id>,<id>&at=2",
        "//a//b/",
        "100%",
        "a%20b",
        "%E9",
        "caf\u{e9}",
    ];
    let to = |id: &str| part_ref(id, "function", false);
    let page = Part {
        used_by: Some(UsedBy {
            sure: list(ids.iter().map(|id| to(id)).collect()),
            unsure: list(vec![]),
            hub_above: None,
        }),
        file: None,
        file_opens: false,
        ..a_function()
    };
    let drive = over_a_part(&format!(
        r##"
        const IDS = {ids}, LINKED = {page};
        // The hash a browser gives back of an address it was sent to.
        const spelt = function(hash){{ return Array.from(hash).map(function(c){{
          return c > " " && c < "~" && c !== "<" && c !== ">" ? c : encodeURIComponent(c); }}).join(""); }};
        const opens = async function(id, when){{ await settle(); same(ids().slice(-1), [id], when); }};
        await settle();
        for (const at of ["", "?at=1"]) for (const id of IDS) {{
          const what = JSON.stringify(id) + at;
          location.hash = "#/map/from" + at; await settle(); await answer(true, LINKED);
          const link = anchors()[IDS.indexOf(id)];
          same(link.textContent, id, "the link");
          link.click(); await opens(id, what + " by a link");
          const written = location.hash;
          same(written.endsWith(at), true, what + " keeps the moment: " + written);
          for (const [how, hash] of [["as the page wrote it", written], ["as a browser spells that", spelt(written)]]) {{
            location.hash = "#/map" + at; await settle();
            location.hash = hash; await opens(id, what + " " + how);
          }}
          cursor(at === "" ? "LIVE . event 5/5" : "event 1/5 . replay", what);
        }}
        "##,
        ids = json!(ids),
        page = json!(Found::Part(Box::new(page))),
    ));
    drive_page("#/map", "UTC", true, &drive, "a part opens at its address");

    // (the address written by hand, the part it names)
    for (hash, id) in [
        (
            "#/map/src/x.rs::impl Lookup for T<'a>",
            "src/x.rs::impl Lookup for T<'a>",
        ),
        ("#/map/src/x.rs::T%3C'a%3E", "src/x.rs::T<'a>"),
        ("#/map/docs/d.md#why?at=1", "docs/d.md#why"),
        ("#/map/100%/a%20b", "100%/a b"),
        ("#/map/%E9/x", "%E9/x"),
        ("#/map/src%2Fa.rs", "src/a.rs"),
        ("#/map//src/a.rs/", "/src/a.rs/"),
    ] {
        let drive = over_a_part(&format!(
            r#"await settle(); same(ids().slice(-1), [{}], "asked for");"#,
            json!(id)
        ));
        drive_page(hash, "UTC", true, &drive, &format!("{hash} opens its part"));
    }
}

/// WHAT IS OPEN, AND HOW TO LEAVE IT: with no part in the address the part's place is hidden and
/// nothing is asked; the way back leads to the groups, at the moment the slider shows; and stepped
/// back, the page says that it shows the present, asks for nothing again, and every link of it keeps
/// the moment.
#[test]
fn a_part_shows_the_present_and_leads_on_and_back_at_the_moment_the_slider_shows() {
    let page = Part {
        concepts: list(vec![ConceptRef {
            id: "concept/1/0".to_string(),
            label: "running".to_string(),
        }]),
        uses: Some(Uses {
            sure: list(vec![part_ref("src/b.rs::T<'a>", "type", false)]),
            unsure: list(vec!["draw".to_string()]),
            undefined: list(vec!["println".to_string()]),
        }),
        tests: Some(list(vec![TestRef {
            test: "tests/it.rs::one".to_string(),
            at: "tests/it.rs:2".to_string(),
        }])),
        ..a_function()
    };
    let drive = over_a_part(&format!(
        r##"
        const back = function(){{ return [at("partBack").textContent, at("partBack").getAttribute("href")]; }};
        const LINKS = [["src/a.rs", "#/map/src/a.rs"], ["running", "#/map/concept/1/0"],
          ["src/b.rs::T<'a>", "#/map/src/b.rs::T<'a>"], ["tests/it.rs::one", "#/map/tests/it.rs::one"]];
        const moved = function(to){{ return LINKS.map(function(l){{ return [l[0], l[1] + to]; }}); }};
        same(askedPart.length, 0, "with no part open none is asked for");
        await settle(); tab("map"); await settle();
        for (const hash of ["#/map/", "#/map?at=1", "#/map"]) {{
          location.hash = hash; await settle();
          same([at("part").hidden, askedPart.length], [true, 0], hash);
        }}
        location.hash = "#/map/src/a.rs::run"; await settle(); await answer(true, {page});
        same([at("part").hidden, at("partToday").hidden, links(), back()], [false, true, LINKS, ["Back to the groups", "#/map"]], "live");
        const stood = shown();
        slide(1);
        same([at("partToday").hidden, at("partToday").textContent], [false, "As of today: the time slider does not move this part."], "stepped back");
        same([links(), back()], [moved("?at=1"), ["Back to the groups", "#/map?at=1"]], "at that moment");
        same([shown(), ids()], [stood, ["src/a.rs::run"]], "what stands is as it was");
        key("End"); same([at("partToday").hidden, links()], [true, LINKS], "live again");
        slide(1); anchors()[2].click(); await settle();
        same([ids().slice(-1), at("partToday").hidden, shown()], [["src/b.rs::T<'a>"], false, ["Reading this part."]], "another part, still the present");
        at("partBack").click(); await settle();
        same([at("part").hidden, location.hash, ids().length], [true, "#/map?at=1", 2], "the way back");
        "##,
        page = json!(Found::Part(Box::new(page))),
    ));
    let claim = "a part shows the present and leads on and back";
    drive_page("#/map", "UTC", true, &drive, claim);
}

/// WHERE A PART IS DEFINED leads to the file's page where the graph holds the file as a part, and is
/// the file's name alone where it does not, so no link leads to an address that names no part.
#[test]
fn a_file_the_graph_holds_no_part_for_leads_nowhere() {
    let defined = |opens: bool| {
        json!(Found::Part(Box::new(Part {
            file_opens: opens,
            ..a_function()
        })))
    };
    let drive = over_a_part(&format!(
        r##"
        // (the part, the links of its page)
        const cases = [[{opens}, [["src/a.rs", "#/map/src/a.rs"]]], [{closed}, []]];
        await settle();
        for (const [part, leads] of cases) {{
          location.hash = "#/map/" + leads.length; await settle(); await answer(true, part);
          same([shown()[1][1], links()], [["Defined in", "src/a.rs, line 4"], leads], "a file that opens: " + leads.length);
        }}
        "##,
        opens = defined(true),
        closed = defined(false),
    ));
    let claim = "a file the graph holds no part for leads nowhere";
    drive_page("#/map", "UTC", true, &drive, claim);
}

/// WHEN THE PAGE ASKS: each time the view is shown with a part open, and when another part is opened;
/// by no timer and at no event. The answer drawn is the open part's latest, whichever comes in last;
/// what stands of a part goes as another opens and stays while the same one is read again; and a
/// request that is lost says why in the part's own place, where the next answer takes the words away.
#[test]
fn a_part_is_asked_for_when_it_opens_and_an_older_answer_is_dropped() {
    let named = |name: &str| {
        json!(Found::Part(Box::new(Part {
            name: name.to_string(),
            ..a_function()
        })))
    };
    let drive = over_a_part(&format!(
        r##"
        const ONE = {one}, TWO = {two};
        same(ids(), ["one"], "as the page opens");
        await settle(); same(ids(), ["one", "one"], "once the stream is open");
        askedPart[1](true, TWO); await settle(); askedPart[0](true, ONE); await settle();
        same(shown()[0], "two", "the older answer comes last");
        push("UnitStarted"); push("DecisionMade"); elapse(); await settle();
        same(ids().length, 2, "by no event and no timer");
        source.readyState = EventSource.CLOSED; source.onerror(); await settle();
        same([ids().length, shown()[0]], [3, "two"], "shown again it is read again, and stands meanwhile");
        location.hash = "#/map/other"; await settle();
        same([ids().slice(3), shown()], [["other"], ["Reading this part."]], "another part");
        await (askedPart[2](true, ONE), settle());
        same(shown(), ["Reading this part."], "the first part's late answer");
        askedPart[3].lost("Failed to fetch"); await settle();
        same(shown(), ["This part could not be read: Failed to fetch"], "lost");
        slide(1); cursor("event 1/5 . replay", "the slider goes on");
        location.hash = "#/map/one"; await settle(); await answer(true, ONE);
        same([shown()[0], failures("map").filter(function(said){{ return /failed/.test(said); }})], ["one", []], "read again");
        tab("brief"); push("UnitStarted"); await settle();
        same(ids().length, 5, "hidden it asks for nothing");
        "##,
        one = named("one"),
        two = named("two"),
    ));
    let claim = "a part is asked for when it opens";
    drive_page("#/map/one", "UTC", true, &drive, claim);
}

/// THE PAGE WRITES ITS ADDRESS ONLY WHEN IT CHANGES, since a browser refuses a page that writes it too
/// often: at an address the browser spells with escapes, events that move no part of it write nothing;
/// and a moment the page wrote before is written again after a person went to another.
#[test]
fn an_address_a_browser_spells_with_escapes_is_not_written_at_each_event() {
    let drive = over_a_part(
        r##"
        let writes = 0;
        history.replaceState = function(a, b, hash){ writes += 1; location.at = hash.replace(/ /g, "%20"); };
        await settle();
        const opened = writes;
        for (let n = 0; n < 9; n++) push("UnitStarted");
        same([writes - opened, location.hash], [0, "#/map/a%20b"], "nine events");
        slide(1); same([writes - opened, location.hash], [1, "#/map/a%20b?at=1"], "another moment");
        key("End"); same([writes - opened, location.hash], [2, "#/map/a%20b"], "and back");
        tab("plan"); slide(1); same(location.hash, "#/plan?at=1", "a moment the page wrote");
        location.hash = "#/plan?at=5"; await settle(); cursor("event 5/6 . replay", "one a person went to");
        key("ArrowLeft"); same(location.hash, "#/plan?at=1", "and the first again");
        "##,
    );
    let claim = "an address is written when it changes";
    drive_page("#/map/a%20b", "UTC", true, &drive, claim);
}
