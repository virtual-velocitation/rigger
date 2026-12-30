//! Periphery tests for spec 303's line about the whole system, at the top of the Knowledge view:
//! the built binary's dash is asked for it over a built graph, as the worktree and the code store
//! move under it; and the served page's own script is run under node, over the stand-in browser of
//! `console_page`, for the words a person reads of each answer, what stands after a read that
//! failed, what is said while the slider is stepped back, and that the line stays above a part.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use serde_json::json;

/// The route the page asks for the line about the whole system.
const SYSTEM: &str = "/api/console/system";

/// The driver's `line`, the line's words or null while there is none; `today`, what is said of the
/// moment the slider shows, or null; `ask`, which shows the Knowledge view and answers its latest
/// request with `answer`; and `answered`, an answer over a worktree that matches its graph, with
/// what `label` changes of what the read says of itself.
const DRIVER: &str = r##"
const shown = function(id){ const e = document.getElementById(id); return e.hidden ? null : e.textContent; };
const line = function(){ return shown("systemLine"); };
const today = function(){ return shown("systemNow"); };
const ask = async function(ok, answer){ tab("map"); askedSystem[askedSystem.length - 1](ok, answer); await settle(); };
const answered = function(languages, label){ return { languages: languages, unread: null,
  label: Object.assign({ describes: "abc123", worktree: "/w", overlaid: 0, behind: null, withheld: 0 }, label) }; };
const UNDESCRIBED = "nobody has described this yet: not recorded. ";
"##;

/// WHAT A PERSON READS: the files of each language, or why their number cannot be told and never
/// none; then the state of the code the graph describes, why it is behind, and how many parts it
/// withheld. Text from the graph is shown as text.
#[test]
fn the_line_says_how_many_files_in_which_languages_and_what_the_read_says_of_itself() {
    let drive = format!(
        r##"{DRIVER}
        await settle();
        same(document.getElementById("systemLine").within, "map", "the Knowledge view holds it");
        same(line(), null, "nothing is said before an answer");
        const M = "<img src=x onerror=alert(1)>";
        const AT = "It describes abc123. 0 parts withheld.";
        const HELD = "The graph holds ";
        const UNTOLD = "The number of files cannot be told: ";
        for (const [what, answer, want] of [
          ["several languages", answered({{ python: 2, rust: 10, ts: 1 }}),
            HELD + "13 files, test files left out: python 2, rust 10, ts 1. " + AT],
          ["one file, markup its language", answered({{ [M]: 1 }}),
            HELD + "1 file, test files left out: " + M + " 1. " + AT],
          ["no code file", answered({{}}), HELD + "0 files, test files left out. " + AT],
          ["one file overlaid, one part withheld", answered({{ go: 2 }}, {{ overlaid: 1, withheld: 1 }}),
            HELD + "2 files, test files left out: go 2. It describes /w (abc123 + 1 file). 1 part withheld."],
          ["overlaid and behind", answered({{ go: 2 }}, {{ overlaid: 3, behind: M }}),
            HELD + "2 files, test files left out: go 2. It describes /w (abc123 + 3 files). It is behind: " + M + ". 0 parts withheld."],
          ["code withheld", answered(null, {{ worktree: M, overlaid: null, withheld: 7 }}),
            UNTOLD + "the graph withholds its code, since " + M + " cannot be compared with the state it describes. It describes abc123; " + M + " cannot be compared with it. 7 parts withheld."],
          ["code withheld and behind", answered(null, {{ describes: "nothing", overlaid: null, behind: "the store is locked" }}),
            UNTOLD + "the graph withholds its code, since /w cannot be compared with the state it describes. It describes nothing; /w cannot be compared with it. It is behind: the store is locked. 0 parts withheld."],
          ["no graph", {{ languages: null, unread: "no graph has been built at " + M, label: null }},
            UNTOLD + "no graph has been built at " + M + "."],
          ["a read that says nothing of itself", {{ languages: {{ rust: 1 }}, unread: null, label: null }},
            HELD + "1 file, test files left out: rust 1."],
        ]) {{
          await ask(true, answer); same(line(), UNDESCRIBED + want, what);
        }}
        same(failures("map"), [], "nothing failed");
        "##
    );
    let claim = "the line says the files by language and what the read says of itself";
    drive_page("#/map", "UTC", true, &drive, claim);
}

/// A READ THAT FAILS says why in the line's place, with nothing of an earlier answer; the next
/// answer replaces it; and an answer to an older request, come late, is dropped. The page's core
/// and snapshot failing changes none of it.
#[test]
fn a_read_that_fails_says_why_and_a_late_answer_is_dropped() {
    let drive = format!(
        r##"{DRIVER}
        const ONE = answered({{ rust: 1 }}), TWO = answered({{ rust: 2 }});
        const says = function(n){{ return UNDESCRIBED + "The graph holds " + n + ", test files left out: rust "
          + n.split(" ")[0] + ". It describes abc123. 0 parts withheld."; }};
        await settle();
        await ask(true, ONE); same(line(), says("1 file"), "one");
        await ask(false, "dash: <b>why</b>");
        same(line(), "The system could not be read: dash: <b>why</b>", "refused");
        await ask(true, TWO); same(line(), says("2 files"), "answered again");
        tab("map"); askedSystem[askedSystem.length - 1].lost("Failed to fetch"); await settle();
        same(line(), "The system could not be read: Failed to fetch", "lost");
        tab("map"); const older = askedSystem[askedSystem.length - 1];
        tab("map"); const newer = askedSystem[askedSystem.length - 1];
        newer(true, TWO); await settle(); older(true, ONE); await settle();
        same(line(), says("2 files"), "the late answer is dropped");
        same(failures("map"), [], "each is said in the line's place alone");
        "##
    );
    for boots in [true, false] {
        let claim = format!("the line says why it could not be read, the core loading: {boots}");
        drive_page("#/map", "UTC", boots, &drive, &claim);
    }
}

/// TODAY, WHATEVER THE SLIDER SHOWS: stepped back, the line stands as read and the view says that
/// it is today's; live again, it says nothing of it. The slider asks for nothing, and a view that
/// is not shown asks for nothing, but says it as soon as it is opened at a moment stepped back to
/// while it was hidden.
#[test]
fn the_line_shows_today_while_the_slider_is_back_and_says_so() {
    let drive = format!(
        r##"{DRIVER}
        await settle();
        same(askedSystem.length, 0, "a hidden view asks for nothing");
        await ask(true, answered({{ rust: 1 }}));
        const stood = line(), count = askedSystem.length;
        same(today(), null, "live, nothing is said of the moment");
        slide(1); await settle(); cursor("event 1/5 . replay", "stepped back");
        same([today(), line(), askedSystem.length],
          ["The code is described as it stands today, not as at the moment the slider shows.", stood, count],
          "stepped back");
        slide(5); await settle(); cursor("LIVE . event 5/5", "live again");
        same([today(), line(), askedSystem.length], [null, stood, count], "live again");
        const SAID = "The code is described as it stands today, not as at the moment the slider shows.";
        for (const [to, want, what] of [[1, SAID, "opened stepped back"], [5, null, "opened live again"]]) {{
          tab("agents"); slide(to); await settle(); await ask(true, answered({{ rust: 1 }}));
          same([today(), line()], [want, stood], what);
        }}
        "##
    );
    let claim = "the line shows today whatever the slider shows";
    drive_page("#/agents", "UTC", true, &drive, claim);
}

/// ABOVE A PART TOO: at a part's own address the line is asked for and stands, and it stays when
/// the address moves to another part and back to the groups.
#[test]
fn the_line_stays_above_an_open_part() {
    let drive = format!(
        r##"{DRIVER}
        await settle();
        askedSystem[askedSystem.length - 1](true, answered({{ rust: 1 }})); await settle();
        const stood = line();
        same(stood, UNDESCRIBED + "The graph holds 1 file, test files left out: rust 1. It describes abc123. 0 parts withheld.", "at a part");
        for (const hash of ["#/map/src/b.rs", "#/map"]) {{
          location.hash = hash; await settle(); same(line(), stood, hash);
        }}
        "##
    );
    let claim = "the line stays above an open part";
    drive_page("#/map/src/a.rs", "UTC", true, &drive, claim);
}

/// The built dash over a built graph: the code files of each language, test files and documents
/// left out whatever the request says of tests; a file the worktree adds counted over the commit
/// described; behind while a writer holds the code store past a new commit; no number while the
/// worktree cannot be compared; and, with no graph, why there is none. The page reads that answer.
#[cfg(feature = "symbols")]
#[test]
fn the_built_dash_answers_the_files_by_language_and_what_its_read_says() {
    use common::cli::{head_of, rebuilt_graph, rigger_file, temp_project};
    use common::fixtures::{commit_tree, write_files};
    use common::served::http_probe;

    let project = temp_project();
    let root = &project.path().canonicalize().unwrap();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asked = || json_at(&served, SYSTEM);

    let no_graph = format!(
        "no graph has been built at {}",
        rigger_file(root, "graph.db").display()
    );
    assert_eq!(
        asked(),
        json!({"languages": null, "unread": no_graph, "label": null}),
        "no graph"
    );

    rebuilt_graph(
        root,
        &[
            ("src/a.rs", "pub fn a() {}\n"),
            ("src/b.rs", "pub fn b() {}\n"),
            ("tool.py", "def tool():\n    pass\n"),
            ("web/app.ts", "export function app() {}\n"),
            ("tests/t.rs", "#[test]\nfn t() {}\n"),
            ("README.md", "# Read me\n"),
        ],
    );
    let described = head_of(root);
    let says = |languages: serde_json::Value, overlaid: serde_json::Value, behind, withheld| {
        json!({"languages": languages, "unread": null, "label": {
            "describes": described, "worktree": root, "overlaid": overlaid,
            "behind": behind, "withheld": withheld}})
    };
    let built = says(
        json!({"python": 1, "rust": 2, "ts": 1}),
        json!(0),
        None::<&str>,
        0,
    );
    assert_eq!(asked(), built, "as built");
    assert_eq!(
        json_at(&served, &format!("{SYSTEM}?tests=include")),
        built,
        "test files are left out whatever is asked of tests"
    );

    write_files(root, &[("more.py", "def more():\n    pass\n")]);
    let added = json!({"python": 2, "rust": 2, "ts": 1});
    assert_eq!(
        asked(),
        says(added.clone(), json!(1), None, 0),
        "a file the worktree adds"
    );

    commit_tree(root);
    let lock = std::fs::File::options()
        .write(true)
        .open(rigger_store::code::Store::new(root).lock_path())
        .unwrap();
    lock.lock().unwrap();
    assert_eq!(
        asked(),
        says(added, json!(1), Some("advance in flight"), 0),
        "behind the head"
    );

    std::fs::write(root.join(".git/index"), "not an index").unwrap();
    let uncompared = asked();
    assert_eq!(
        uncompared,
        says(json!(null), json!(null), Some("advance in flight"), 12),
        "the worktree cannot be compared"
    );
    let overview = http_probe(&served, "/api/graph").expect("the dash answers");
    let stated = format!(
        "describes {described}; {} cannot be compared; 12 withheld; advance in flight",
        root.display()
    );
    assert_eq!(
        (overview.lines()).find_map(|line| line.strip_prefix("X-Rigger-Graph-Label: ")),
        Some(stated.as_str()),
        "as the groups' own answer states it"
    );

    let drive = format!(
        r##"{DRIVER}
        await settle(); await ask(true, {uncompared});
        const w = {uncompared}.label.worktree;
        same(line(), UNDESCRIBED + "The number of files cannot be told: the graph withholds its code, since " + w
          + " cannot be compared with the state it describes. It describes {described}; " + w
          + " cannot be compared with it. It is behind: advance in flight. 12 parts withheld.", "the built dash's answer");
        "##
    );
    let claim = "the page reads the built dash's answer";
    drive_page("#/map", "UTC", true, &drive, claim);
}

/// The built dash counts a file of a language the project's workflow declares an extractor for
/// under the declared name, beside a bundled one.
#[cfg(feature = "symbols")]
#[test]
fn the_built_dash_counts_a_declared_language_under_its_declared_name() {
    use common::cli::{rebuilt_graph, temp_project, write_scaffold};
    use common::fixtures::{answer_defining, workflow_declaring_extractors, StubExtractor};

    let project = temp_project();
    let root = &project.path().canonicalize().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let stub = StubExtractor::new(kept.path());
    stub.answers("src/z.zig", &answer_defining("src/z.zig", "z"));
    write_scaffold(
        root,
        &[],
        &workflow_declaring_extractors(&stub.declaring("zig", "[zig]")),
    );
    rebuilt_graph(
        root,
        &[("src/a.rs", "pub fn a() {}\n"), ("src/z.zig", "z\n")],
    );

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    assert_eq!(
        json_at(&served, SYSTEM)["languages"],
        json!({"rust": 1, "zig": 1})
    );
}
