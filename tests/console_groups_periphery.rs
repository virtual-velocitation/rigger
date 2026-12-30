//! Periphery tests for spec 303: the console's Knowledge view draws the open project's code as
//! groups. Its route is asked over a real socket, of a graph a test hands it and of a project's own
//! graph through the built binary's dash; and the served page's own script is run under node, over
//! the stand-in browser of `console_page`, for what a person reads of each answer, what each control
//! asks for, and what stands when there is no graph or no answer.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::temp_rigger_project;
use common::fixtures::{kinded_def_node, plain};
use common::served::{
    body_of, fetch_with_retry, header_value, http_probe, split_response, try_fetch_over,
};
use rigger::code_view::{Compared, Tests};
use rigger::composed::Label;
use rigger::contextgraph::{Graph, KIND_CODE_ENTITY};
use rigger::dash::{GraphLabel, GraphRead};
use serde_json::{json, Value};

/// The route the page asks for the code as groups.
const GROUPS: &str = "/api/console/groups";

/// The label of a read of `worktree` that `compared` says.
fn label(compared: Compared, withheld: usize) -> GraphLabel {
    GraphLabel::Read(Label {
        describes: "abc".to_string(),
        worktree: "the worktree".to_string(),
        compared,
        behind: None,
        withheld,
    })
}

/// THE ROUTE READS THE GRAPH ALONE, that of the dash's own project whatever instance the request
/// names, at the reading and with the tests the request names, and says how many tests that read
/// left out. Where the worktree cannot be compared it says that the code is withheld, in the words
/// of the read's own label. A graph that was not read, or a word that is no filter of tests, is
/// refused with its reason and holds no groups.
#[test]
fn the_groups_route_answers_from_the_graph_read_or_says_why_it_cannot() {
    let read = |label: Option<GraphLabel>| {
        move |instance: Option<&str>, tests: Tests, resolution: f64| {
            assert_eq!((instance, resolution), (None, 1.0));
            GraphRead {
                graph: Graph {
                    nodes: vec![
                        kinded_def_node("src/a.rs::f", "function"),
                        plain("src/a.rs::%g", KIND_CODE_ENTITY),
                    ],
                    edges: Vec::new(),
                },
                tests_hidden: if tests == Tests::Exclude { 4 } else { 0 },
                label: label.clone(),
                ..GraphRead::default()
            }
        }
    };
    let whole = |tests_hidden: usize, code_withheld: Value| {
        json!({
            "groups": {"total": 1, "rows": [{"key": "src/a.rs", "name": "src/a.rs", "parts": 1, "tests": 0}]},
            "links": {"total": 0, "rows": []},
            "no_group": {"parts": 0, "tests": 0},
            "tests_hidden": tests_hidden,
            "code_withheld": code_withheld,
        })
    };
    let opened = json!({
        "name": "src/a.rs",
        "parts": {"total": 1, "rows": [{"id": "src/a.rs::f", "name": "f", "kind": "function", "also_in": []}]},
        "tests": {"total": 0, "rows": []},
        "tests_hidden": 4,
        "code_withheld": null,
    });
    let compared = || Some(label(Compared::Overlaid(0), 0));
    // (the request, what the read describes, the answer or its status and why there is none)
    type Case = (
        &'static str,
        Option<GraphLabel>,
        Result<Value, (&'static str, &'static str)>,
    );
    let cases: [Case; 8] = [
        ("?lens=files", compared(), Ok(whole(4, Value::Null))),
        (
            "?lens=files&instance=another",
            compared(),
            Ok(whole(4, Value::Null)),
        ),
        ("?lens=files&tests=exclude", None, Ok(whole(4, Value::Null))),
        (
            "?lens=files&tests=include",
            compared(),
            Ok(whole(0, Value::Null)),
        ),
        ("?lens=files&group=src%2Fa.rs", compared(), Ok(opened)),
        (
            "?lens=files",
            Some(label(Compared::Uncomparable, 3)),
            Ok(whole(
                4,
                json!("describes abc; the worktree cannot be compared; 3 withheld"),
            )),
        ),
        (
            "?lens=files",
            Some(GraphLabel::Unread(
                "no graph has been built at x".to_string(),
            )),
            Err(("500 Internal Server Error", "no graph has been built at x")),
        ),
        (
            "?lens=files&tests=some",
            compared(),
            Err((
                "400 Bad Request",
                "dash: `tests` is one of exclude, include or only, not \"some\"",
            )),
        ),
    ];
    for (query, described, want) in cases {
        let target = format!("{GROUPS}{query}");
        let answer = fetch_with_retry(&target, || {
            try_fetch_over(&target, read(described.clone()), Graph::default())
        });
        let (headers, body) = split_response(answer.as_bytes());
        let status = headers.lines().next().unwrap();
        match want {
            Ok(want) => {
                assert_eq!(status, "HTTP/1.1 200 OK", "{target}");
                assert_eq!(
                    header_value(headers, "Content-Type"),
                    Some("application/json"),
                    "{target}"
                );
                assert_eq!(
                    serde_json::from_slice::<Value>(body).unwrap(),
                    want,
                    "{target}"
                );
            }
            Err((refused, why)) => assert_eq!(
                (status, std::str::from_utf8(body).unwrap()),
                (format!("HTTP/1.1 {refused}").as_str(), why),
                "{target}"
            ),
        }
    }
}

/// `drive` with `shown`, what the place of the groups holds: the text of each paragraph, heading and
/// button and the rows of each table, each cell as its own texts; `said`, the words about the tests
/// and the button beside them; `pressed`, the reading that is marked as chosen; `press`, which
/// clicks a control by its id; `opener`, the button or link that reads `text`; and `last`, the
/// latest request, whose address is `asks`.
fn over_the_groups(drive: &str) -> String {
    format!(
        r#"
        const at = function(id){{ const e = document.getElementById(id);
          if (!e || e.within !== "map") throw new Error("the Knowledge view holds no element " + id); return e; }};
        const shown = function(){{ return at("groupsRead").kids.map(function(kid){{ return kid.tagName !== "TABLE" ? kid.textContent :
          kid.kids.map(function(part){{ return part.kids.map(function(tr){{ return tr.kids.map(texts); }}); }}); }}); }};
        const said = function(){{ return [at("groupsTests").textContent, at("groupsShowTests").textContent]; }};
        const pressed = function(){{ return ["groupsByCode", "groupsByFiles", "groupsByConcepts"]
          .filter(function(id){{ return at(id).getAttribute("aria-pressed") === "true"; }}); }};
        const press = function(id){{ at(id).click(); }};
        const within = function(e){{ return [e].concat(e.kids.flatMap(within)); }};
        const opener = function(text){{ const found = within(at("groupsRead"))
          .filter(function(e){{ return (e.tagName === "BUTTON" || e.tagName === "A") && e.textContent === text; }});
          if (!found.length) throw new Error("nothing opens " + text); return found[0]; }};
        const last = function(){{ return askedGroups[askedGroups.length - 1]; }};
        const asks = function(query, when){{ same(last().url, "/api/console/groups?" + query, when); }};
        const list = function(rows, total){{ return {{ total: total === undefined ? rows.length : total, rows: rows }}; }};
        const EMPTY = {{ groups: list([]), links: list([]), no_group: {{ parts: 0, tests: 0 }}, tests_hidden: 0, code_withheld: null }};
        const READING = ["Reading the code."];
        {drive}"#
    )
}

/// The built binary's dash over a git project that holds `files`, its graph built by `rigger graph
/// build`; the project, the dash, its state directory and the `host:port` it serves at.
#[cfg(feature = "symbols")]
fn built_dash(
    files: &[(&str, &str)],
) -> (
    tempfile::TempDir,
    rigger::dash::ReapedChild,
    tempfile::TempDir,
    String,
) {
    let project = common::cli::identified_git_project();
    common::fixtures::write_files(project.path(), files);
    common::cli::build_head(project.path());
    let state = tempfile::tempdir().unwrap();
    let (dash, served) = dash_over(project.path(), state.path());
    (project, dash, state, served)
}

/// Code whose tests stand in a file of their own and inside a source file, one of them calling
/// nothing, and one design document that names one source file, a function of it and a line of it.
#[cfg(feature = "symbols")]
const PROVED: &[(&str, &str)] = &[
    (
        "docs/run-design.md",
        "# How it runs\n\nThe code is `src/a.rs`, and `src/a.rs::run` starts it, at `src/a.rs:2`.\n",
    ),
    (
        "src/a.rs",
        "pub struct Kind;\npub fn run() {\n    help();\n    nowhere();\n}\n",
    ),
    (
        "src/b.rs",
        "pub fn help() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn inline() {\n        super::help();\n    }\n}\n",
    ),
    (
        "tests/t.rs",
        "fn set_up() {}\n#[test]\nfn checks() {\n    set_up();\n    run();\n}\n#[test]\nfn idle() {}\n",
    ),
];

/// WHAT A PERSON READS OF THE GROUPS, for each answer: each group with its name and how many parts it
/// holds, how many links each two have, what is in no group, how many tests are left out, a list cut
/// short with how many of how many; words where there is no group or no link; and the code withheld,
/// when the page does not say how many tests are left out. Text that holds markup shows as text, and
/// nothing of one answer stands under the next.
#[test]
fn the_knowledge_view_draws_the_groups_and_the_links_between_them() {
    let drive = over_the_groups(
        r#"
        const A = { key: "community/1/0", name: "<b>run</b>" }, B = { key: "community/1/1", name: "help" };
        const group = function(of, parts, tests){ return Object.assign({ parts: parts, tests: tests }, of); };
        const MEANS = "Each group is code that is closely linked together. It has the name of a part or a file with many links in it. The group is not that part or file, and the name does not say what the group is for.";
        const LINKS = "Links between groups", COUNTED = "Every link from a part of one group to a part of the other counts, whatever its kind.";
        const HEAD = [["Group"], ["Parts"]], PAIRS = [[["Group"], ["Group"], ["Links"]]];
        // (what is drawn, the answer, what stands in the place of the groups, what is said of the tests)
        const cases = [
          ["two linked groups",
            Object.assign({}, EMPTY, { groups: list([group(A, 2, 0), group(B, 1, 0)]),
              links: list([{ from: A, to: B, links: 3 }]), no_group: { parts: 4, tests: 0 }, tests_hidden: 16409 }),
            [MEANS, "2 groups.", [[HEAD], [[["<b>run</b>"], ["2"]], [["help"], ["1"]]]], "In no group: 4 parts.",
             LINKS, COUNTED, "1 pair.", [PAIRS, [[["<b>run</b>"], ["help"], ["3"]]]]],
            "16409 tests are left out."],
          ["one group", Object.assign({}, EMPTY, { groups: list([group(B, 1, 0)]), no_group: { parts: 1, tests: 0 }, tests_hidden: 1 }),
            [MEANS, "1 group.", [[HEAD], [[["help"], ["1"]]]], "In no group: 1 part.", LINKS, "No two groups are linked."],
            "1 test is left out."],
          ["lists cut short",
            Object.assign({}, EMPTY, { groups: list([group(A, 2, 0), group(B, 1, 0)], 755), links: list([{ from: A, to: B, links: 3 }], 2116) }),
            [MEANS, "The 2 largest of 755 groups.", [[HEAD], [[["<b>run</b>"], ["2"]], [["help"], ["1"]]]], "In no group: 0 parts.",
             LINKS, COUNTED, "The 1 most linked of 2116 pairs.", [PAIRS, [[["<b>run</b>"], ["help"], ["3"]]]]],
            "0 tests are left out."],
          ["no group", Object.assign({}, EMPTY, { no_group: { parts: 3, tests: 0 } }),
            [MEANS, "There is no group in this reading.", "In no group: 3 parts."], "0 tests are left out."],
          ["the code withheld", Object.assign({}, EMPTY, { code_withheld: "describes abc; <i>w</i> cannot be compared; 3 withheld" }),
            ["The code is withheld: describes abc; <i>w</i> cannot be compared; 3 withheld", MEANS,
             "There is no group in this reading.", "In no group: 0 parts."],
            "Tests are left out. How many cannot be told while the code is withheld."],
        ];
        same([at("groups").hidden, shown(), said()], [false, READING, ["", "Show tests"]], "before an answer");
        same(at("groupsNow").textContent, "The code as it is today: the time slider does not move it.", "above it");
        for (const [what, answer, stands, tests] of cases) {
          tab("map"); asks("lens=code&tests=exclude", what);
          last()(true, answer); await settle();
          same([shown(), said()], [stands, [tests, "Show tests"]], what);
        }
        "#,
    );
    for boots in [true, false] {
        let claim = format!("the Knowledge view draws the groups, its core loading: {boots}");
        drive_page("#/map", "UTC", boots, &drive, &claim);
    }
}

/// THE OWNER CHOOSES HOW TO READ IT, and whether the tests are shown: each choice is marked, asks for
/// itself and says at once that it is being read, so nothing of another reading stands under it.
/// With the tests shown, each group says how many it has beside its parts.
#[test]
fn the_owner_reads_the_code_by_files_by_code_or_by_concept_and_shows_the_tests() {
    let drive = over_the_groups(
        r#"
        const answered = Object.assign({}, EMPTY, { groups: list([{ key: "k", name: "n", parts: 0, tests: 7 }]), no_group: { parts: 2, tests: 1 } });
        same(pressed(), ["groupsByCode"], "by code at first");
        last()(true, answered); await settle();
        for (const [id, lens, means] of [
          ["groupsByFiles", "files", "Each group is one file."],
          ["groupsByConcepts", "concepts", "Each group is documents that are linked together, with the code they name. It has the name of the document with the most links in it."],
          ["groupsByCode", "code", "Each group is code that is closely linked together. It has the name of a part or a file with many links in it. The group is not that part or file, and the name does not say what the group is for."],
        ]) {
          press(id); await settle();
          same([pressed(), shown(), said()[0]], [[id], READING, ""], id);
          asks("lens=" + lens + "&tests=exclude", id);
          last()(true, answered); await settle();
          same(shown()[0], means, id);
        }

        press("groupsShowTests"); await settle();
        asks("lens=code&tests=include", "the tests asked for");
        same([shown(), said()], [READING, ["", "Leave tests out"]], "while they are read");
        last()(true, answered); await settle();
        same(said(), ["Tests are shown.", "Leave tests out"], "once they are");
        same(shown().slice(2, 4), [[[[["Group"], ["Parts"], ["Tests"]]], [[["n"], ["0"], ["7"]]]], "In no group: 2 parts, 1 test."], "beside the parts");
        press("groupsByFiles"); asks("lens=files&tests=include", "another reading keeps them shown");
        press("groupsShowTests"); asks("lens=files&tests=exclude", "left out again");
        "#,
    );
    let claim = "the owner chooses the reading and shows the tests";
    drive_page("#/map", "UTC", true, &drive, claim);
}

/// A GROUP IS OPENED FROM EITHER LIST, in the place of the groups: its name, each part with its kind,
/// one shared between concepts marked with the others' names, a list cut short with how many of how
/// many, and its tests apart from its parts where they are shown. The way back is above it, and
/// another reading leaves it.
#[test]
fn an_opened_group_lists_its_parts_and_goes_back_to_the_groups() {
    let drive = over_the_groups(
        r##"
        const A = { key: "docs/a b.md#x", name: "one" }, B = { key: "k2", name: "two" };
        const whole = Object.assign({}, EMPTY, { groups: list([Object.assign({ parts: 2, tests: 0 }, A)]), links: list([{ from: A, to: B, links: 1 }]) });
        const part = function(id, name, kind, also){ return { id: id, name: name, kind: kind, also_in: also || [] }; };
        const opened = function(parts, tests){ return { name: "<b>one</b>", parts: parts, tests: tests || list([]), tests_hidden: 5, code_withheld: null }; };
        const HEAD = [[["Part"], ["Kind"]]], BACK = "Back to all groups";
        const RUN = [["run", "src/a.rs::run"], ["function"]], FILE = [["src/a.rs"], ["file"]];

        last()(true, whole); await settle();
        opener("one").click();
        asks("lens=code&tests=exclude&group=docs%2Fa%20b.md%23x", "opened from the groups");
        same(shown(), READING, "while it is read");
        // (what is drawn, the answer, what stands)
        for (const [what, answer, stands] of [
          ["its parts", opened(list([part("src/a.rs::run", "run", "function"), part("src/a.rs", "src/a.rs", "file")])),
            [BACK, "<b>one</b>", "2 parts.", [HEAD, [RUN, FILE]]]],
          ["a shared part", opened(list([part("src/a.rs", "src/a.rs", "file", ["<i>x</i>", "y"])])),
            [BACK, "<b>one</b>", "1 part.", [HEAD, [[["src/a.rs", "Shared: also in <i>x</i>, y"], ["file"]]]]]],
          ["a list cut short", opened(list([part("src/a.rs", "src/a.rs", "file")], 1224)),
            [BACK, "<b>one</b>", "The 1 most linked of 1224 parts.", [HEAD, [FILE]]]],
          ["a group that is gone", opened(list([])), [BACK, "<b>one</b>", "No part is in this group now."]],
        ]) {
          tab("map"); last()(true, answer); await settle();
          same([shown(), said()], [stands, ["5 tests are left out.", "Show tests"]], what);
        }

        press("groupsShowTests");
        asks("lens=code&tests=include&group=docs%2Fa%20b.md%23x", "the tests shown keep it open");
        const CHECKS = part("tests/t.rs::checks", "checks", "function");
        last()(true, opened(list([part("src/a.rs", "src/a.rs", "file")]), list([CHECKS], 2254))); await settle();
        same(shown(), [BACK, "<b>one</b>", "1 part.", [HEAD, [FILE]], "Tests that call its parts",
          "The 1 most linked of 2254 tests.", [HEAD, [[["checks", "tests/t.rs::checks"], ["function"]]]]], "its tests apart");
        tab("map"); last()(true, opened(list([part("src/a.rs", "src/a.rs", "file")]))); await settle();
        same(shown().slice(4), ["Tests that call its parts", "0 tests."], "a group with none");
        tab("map"); last()(true, opened(list([]), list([CHECKS]))); await settle();
        same(shown().slice(2, 4), ["0 parts.", "Tests that call its parts"], "a group of tests alone");

        opener(BACK).click(); asks("lens=code&tests=include", "the way back");
        last()(true, whole); await settle();
        opener("two").click(); asks("lens=code&tests=include&group=k2", "opened from the links");
        press("groupsByFiles"); asks("lens=files&tests=include", "another reading is of all groups");
        last()(true, whole); await settle();
        opener("one").click();
        last()(true, opened(list([]), list([CHECKS]))); await settle();
        same(shown()[3], "Tests in this file", "by files, a file's own");
        "##,
    );
    let claim = "a group opens on its parts and goes back";
    drive_page("#/map", "UTC", true, &drive, claim);
}

/// A PART OPENS AT ITS ADDRESS, at the moment the slider shows, in the place of the groups; and the
/// address with no part brings back the reading, the tests and the opened group the owner left, read
/// again. While a part is open the groups ask for nothing.
#[test]
fn a_part_opens_from_its_group_and_the_way_back_returns_to_the_group() {
    let drive = over_the_groups(
        r##"
        const whole = Object.assign({}, EMPTY, { groups: list([{ key: "src/a.rs", name: "src/a.rs", parts: 1, tests: 0 }]) });
        const opened = { name: "src/a.rs", parts: list([{ id: "src/a.rs::T::new", name: "new", kind: "method", also_in: [] }]),
          tests: list([]), tests_hidden: 0, code_withheld: null };
        same([at("groups").hidden, askedGroups.length], [true, 0], "opened at a part's address, there are no groups");
        await settle(); same(askedGroups.length, 0, "nor once the run is loaded");
        location.hash = "#/map"; await settle();
        same([at("groups").hidden, askedGroups.length], [false, 1], "the way back shows and asks for them");
        last()(true, whole); await settle();
        press("groupsByFiles"); press("groupsShowTests"); last()(true, whole); await settle();
        opener("src/a.rs").click(); last()(true, opened); await settle();
        const count = askedGroups.length, stood = shown();
        const link = opener("new"), leads = function(want, when){ same(link.getAttribute("href"), want, when); };
        leads("#/map/src/a.rs::T::new", "live");
        slide(1); leads("#/map/src/a.rs::T::new?at=1", "stepped back");
        same([shown(), askedGroups.length], [stood, count], "the slider moves nothing else");
        link.click(); await settle();
        same([location.hash, at("groups").hidden], ["#/map/src/a.rs::T::new?at=1", true], "the part opened");
        location.hash = "#/map/src/b.rs?at=1"; await settle();
        same(askedGroups.length, count, "a part asks for no groups");
        location.hash = "#/map?at=1"; await settle();
        same([at("groups").hidden, shown(), pressed()], [false, stood, ["groupsByFiles"]], "the group it was left at");
        same(askedGroups.length, count + 1, "is asked for again");
        asks("lens=files&tests=include&group=src%2Fa.rs", "as it was left");
        "##,
    );
    let claim = "a part opens from its group and leads back to it";
    drive_page("#/map/src/a.rs::run", "UTC", true, &drive, claim);
}

/// WHEN THE PAGE ASKS, AND WHAT STANDS WHEN THE ANSWER IS NONE: each time the view is shown, one
/// request at a time for the same groups, by no timer and at no event; the latest choice's answer is
/// the one drawn, whichever comes in last; and a request that is lost or refused says why in the
/// groups' own place, where the next answer takes the words away.
#[test]
fn the_groups_are_asked_for_when_shown_and_a_failed_read_says_why() {
    let drive = over_the_groups(
        r#"
        const count = function(want, when){ same(askedGroups.length, want, when); };
        const named = function(name){ return Object.assign({}, EMPTY, { groups: list([{ key: name, name: name, parts: 1, tests: 0 }]) }); };
        const drawn = function(){ return shown()[2][1][0][0][0]; };
        await settle(); count(0, "a hidden view asks for nothing");
        tab("map"); tab("map"); count(1, "shown twice, it asks once");
        push("UnitStarted"); slide(1); count(1, "no event and no move of the slider asks");
        last()(true, named("first")); await settle();
        same([drawn(), elapse()], ["first", []], "and no timer");
        tab("map"); count(2, "shown again, it asks again");
        same(drawn(), "first", "and what stood stands until the answer");
        press("groupsByFiles"); count(3, "a choice asks at once");
        askedGroups[2](true, named("newer")); await settle();
        askedGroups[1](true, named("older")); await settle();
        same(drawn(), "newer", "an older answer does not take its place");

        // (how the request ends, what is said)
        for (const [end, why] of [
          [function(){ last()(false, "no graph has been built at /p/<b>x</b>/.rigger/graph.db"); }, "no graph has been built at /p/<b>x</b>/.rigger/graph.db"],
          [function(){ last().lost("Failed to fetch"); }, "Failed to fetch"],
        ]) {
          tab("map"); end(); await settle();
          same([shown(), said()[0]], [["The groups cannot be shown: " + why], ""], why);
          same(failures("map"), [], "said once");
        }
        tab("map"); last()(true, named("read again")); await settle();
        same(drawn(), "read again", "the next answer");
        tab("map"); tab("plan"); last()(true, named("left")); await settle();
        const asked = askedGroups.length; push("UnitStarted"); elapse(); count(asked, "a view that was left asks for nothing");
        "#,
    );
    let claim = "the groups are asked for when shown";
    drive_page("", "UTC", true, &drive, claim);
}

/// GIVEN a project whose graph was never built, WHEN its owner opens the Knowledge view, THEN the
/// page says that none has been built, in the words the built dash answers.
#[test]
fn with_no_graph_built_the_knowledge_view_says_so() {
    let project = temp_rigger_project();
    let root = project.path().canonicalize().unwrap();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(&root, state.path());
    let answer = http_probe(&served, &format!("{GROUPS}?lens=code&tests=exclude")).unwrap();
    let why = body_of(&answer);
    assert_eq!(
        answer.lines().next(),
        Some("HTTP/1.1 500 Internal Server Error")
    );
    assert!(
        why.starts_with("no graph has been built at ") && why.ends_with(".rigger/graph.db"),
        "{why}"
    );
    let drive = over_the_groups(&format!(
        r#"last()(false, {why}); await settle(); same(shown(), ["The groups cannot be shown: " + {why}], "in the groups' place");"#,
        why = json!(why)
    ));
    let claim = "the Knowledge view says that no graph is built";
    drive_page("#/map", "UTC", true, &drive, claim);
}

/// GIVEN a project with code, a design document that names some of it and tests, its graph built by
/// `rigger graph build`, WHEN its owner reads it by code, by files and by concept, shows the tests,
/// opens a file and a part of it, THEN the page draws the built dash's own answers: a call to a
/// function of another file links the two groups as `/api/graph` counts it, a name no definition
/// answers to is no part, and the tests left out are the ones then shown.
#[cfg(feature = "symbols")]
#[test]
fn the_knowledge_view_draws_the_groups_of_a_real_project() {
    let (_project, _dash, _state, served) = built_dash(&[
        (
            "docs/run-design.md",
            "# How it runs\n\nThe code is `src/a.rs`.\n",
        ),
        (
            "src/a.rs",
            "pub struct Kind;\npub fn run() {\n    help();\n    nowhere();\n}\n",
        ),
        ("src/b.rs", "pub fn help() {}\n"),
        (
            "tests/t.rs",
            "#[test]\nfn checks() {\n    help();\n}\n#[test]\nfn idle() {}\n",
        ),
    ]);

    let at = |query: &str| json_at(&served, &format!("{GROUPS}?{query}"));
    let row = |key: &str, parts: usize, tests: usize| json!({"key": key, "name": key, "parts": parts, "tests": tests});
    let files = at("lens=files&tests=exclude");
    assert_eq!(
        [&files["groups"], &files["tests_hidden"]],
        [
            &json!({"total": 2, "rows": [row("src/a.rs", 2, 0), row("src/b.rs", 1, 0)]}),
            &json!(2)
        ]
    );
    for lens in ["files", "code", "concepts"] {
        let ours = at(&format!("lens={lens}&tests=exclude"));
        let graph = json_at(&served, &format!("/api/graph?lens={lens}"));
        let links = |edges: &Value, count: &str| -> Vec<Value> {
            (edges.as_array().unwrap().iter())
                .map(|e| {
                    let end = |end: &str| e[end].get("key").unwrap_or(&e[end]).clone();
                    json!([end("from"), end("to"), e[count]])
                })
                .collect()
        };
        assert_eq!(
            links(&ours["links"]["rows"], "links"),
            links(&graph["edges"], "weight"),
            "{lens}"
        );
        assert_eq!(ours["tests_hidden"], graph["tests_hidden"], "{lens}");
    }
    let by_concept = at("lens=concepts&tests=exclude");
    let concept = &by_concept["groups"]["rows"][0];
    assert_eq!(
        [&concept["name"], &concept["parts"]],
        [&json!("How it runs"), &json!(2)]
    );

    let concept_key = concept["key"].as_str().unwrap().replace('/', "%2F");
    let answers: serde_json::Map<String, Value> = [
        "lens=code&tests=exclude".to_string(),
        "lens=files&tests=exclude".to_string(),
        "lens=files&tests=include".to_string(),
        "lens=files&tests=include&group=src%2Fa.rs".to_string(),
        "lens=files&tests=include&group=tests%2Ft.rs".to_string(),
        "lens=concepts&tests=include".to_string(),
        format!("lens=concepts&tests=include&group={concept_key}"),
    ]
    .into_iter()
    .map(|query| (query.clone(), at(&query)))
    .collect();
    let drive = over_the_groups(&format!(
        r##"
        const ANSWERS = {answers};
        const read = async function(){{ const query = last().url.split("?")[1];
          if (!ANSWERS[query]) throw new Error("the built dash was not asked " + query);
          last()(true, ANSWERS[query]); await settle(); }};
        const tables = function(){{ return shown().filter(Array.isArray).map(function(table){{ return table[1]; }}); }};
        await read(); same(said()[0], "2 tests are left out.", "by code, at first");
        press("groupsByFiles"); await read();
        same(tables(), [[[["src/a.rs"], ["2"]], [["src/b.rs"], ["1"]]], [[["src/a.rs"], ["src/b.rs"], ["1"]]]], "by files");
        press("groupsShowTests"); await read();
        same([tables()[0], said()[0]], [[[["src/a.rs"], ["2"], ["0"]], [["tests/t.rs"], ["0"], ["2"]], [["src/b.rs"], ["1"], ["0"]]],
          "Tests are shown."], "with the tests");
        opener("tests/t.rs").click(); await read();
        same(tables(), [[[["checks", "tests/t.rs::checks"], ["function"]], [["idle", "tests/t.rs::idle"], ["function"]]]], "a file of tests");
        opener("Back to all groups").click(); await read();
        opener("src/a.rs").click(); await read();
        same(tables(), [[[["Kind", "src/a.rs::Kind"], ["type"]], [["run", "src/a.rs::run"], ["function"]]]], "a file");
        opener("run").click(); await settle();
        same([location.hash, at("groups").hidden], ["#/map/src/a.rs::run", true], "a part of it");
        location.hash = "#/map"; await settle(); await read();
        same(shown()[1], "src/a.rs", "the way back");
        press("groupsByConcepts"); await read();
        opener("How it runs").click(); await read();
        same(tables()[0], [[["How it runs", "docs/run-design.md"], ["design-doc"]], [["src/a.rs"], ["file"]]], "a concept");
        "##,
        answers = Value::Object(answers),
    ));
    let claim = "the Knowledge view draws a real project's groups";
    drive_page("#/map", "UTC", true, &drive, claim);
}

/// GIVEN a project whose tests call its code, from a file of their own and from inside a source
/// file, one of them calling nothing, and whose document cites a line, which the graph holds
/// nothing for, WHEN its owner has the built dash read it each way, with the
/// tests left out and shown, and opens every group, THEN each group opens on as many parts and tests
/// as it says it holds; showing the tests changes no group's count of parts; the tests then shown,
/// those in no group among them, are as many as were left out; and by code and by concept each group
/// has the tests `/api/graph` counts for it. A citation the graph holds nothing for is no part.
#[cfg(feature = "symbols")]
#[test]
fn every_group_of_a_real_project_opens_on_what_it_says_it_holds() {
    let (_project, _dash, _state, served) = built_dash(PROVED);
    // (the reading, its groups' names with their parts and tests and what is in no group, with the
    // tests left out, then with them shown)
    type Held = (&'static [(&'static str, u64, u64)], [u64; 2]);
    let cases: [(&str, Held, Held); 3] = [
        (
            "files",
            (&[("src/a.rs", 2, 0), ("src/b.rs", 1, 0)], [0, 0]),
            (
                &[("src/b.rs", 1, 2), ("tests/t.rs", 0, 3), ("src/a.rs", 2, 0)],
                [0, 0],
            ),
        ),
        (
            "code",
            (&[("run", 2, 0), ("src/a.rs", 1, 0)], [0, 0]),
            (&[("run", 2, 2), ("src/a.rs", 1, 0)], [0, 3]),
        ),
        (
            "concepts",
            (&[("How it runs", 3, 0)], [2, 0]),
            (&[("How it runs", 3, 1)], [2, 4]),
        ),
    ];
    for (lens, left_out, shown) in cases {
        let graph = json_at(&served, &format!("/api/graph?lens={lens}"));
        for (tests, (groups, [parts_outside, tests_outside]), hidden) in
            [("exclude", left_out, 5), ("include", shown, 0)]
        {
            let asked = format!("{GROUPS}?lens={lens}&tests={tests}");
            let all = json_at(&served, &asked);
            let rows = all["groups"]["rows"].as_array().unwrap();
            let held: Vec<(&str, u64, u64)> = (rows.iter())
                .map(|g| {
                    let count = |of: &str| g[of].as_u64().unwrap();
                    (g["name"].as_str().unwrap(), count("parts"), count("tests"))
                })
                .collect();
            assert_eq!(held, groups, "{asked}");
            assert_eq!(
                [&all["no_group"], &all["tests_hidden"]],
                [
                    &json!({"parts": parts_outside, "tests": tests_outside}),
                    &json!(hidden)
                ],
                "{asked}"
            );
            for group in rows {
                let key = group["key"].as_str().unwrap().replace('/', "%2F");
                let opened = json_at(&served, &format!("{asked}&group={key}"));
                for list in ["parts", "tests"] {
                    assert_eq!(
                        [
                            &opened[list]["total"],
                            &json!(opened[list]["rows"].as_array().unwrap().len())
                        ],
                        [&group[list]; 2],
                        "{asked}: the {list} of {key}"
                    );
                }
                if lens != "files" && tests == "include" {
                    let cluster = (graph["clusters"].as_array().unwrap().iter())
                        .find(|c| c["key"] == group["key"])
                        .unwrap();
                    let counted = cluster["tests"].as_u64().unwrap_or(0);
                    assert_eq!(group["tests"], json!(counted), "{asked}: {key}");
                }
            }
        }
    }
}
