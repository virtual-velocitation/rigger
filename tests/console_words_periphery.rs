//! Periphery tests for spec 303: words typed into the console's palette list the parts
//! `rigger graph --lookup` names of them. The built binary's dash is asked over a real project, and
//! what it answers is held equal to what the built command prints there; and the served page's own
//! script is run under node, over a stand-in browser built from the served markup, for what a
//! person reads under the words, what choosing a part does, and when the page asks.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::{
    build_head, from_lookup_heading, open_graph, rigger_file, run_rigger_ok, temp_project,
};
use common::fixtures::{git_out, owe_a_rebuild, write_files, QUALIFIED};
use common::served::{body_of, get_raw_reading_words, http_probe, split_response};
use rigger::code_view::tests_hidden_line;
use rigger::lookup::{nearest_line, Parts};
use serde_json::{json, Value};
use std::path::Path;

/// The route the palette asks, with the typed text to follow.
const WORDS: &str = "/api/console/words?text=";

/// `rigger graph --lookup <words>` at `root`: the graph section of what it prints.
fn command_section(root: &Path, words: &[&str]) -> String {
    let args = [&["graph", "--lookup"], words].concat();
    let printed = run_rigger_ok(root, &args);
    let (_, graph) = printed.split_once("\n## graph\n").expect(&printed);
    graph.split_once("\n## text\n").expect(&printed).0.into()
}

/// What `section` says of `word` that the palette also says: how many parts it reached, each part it
/// names, or that there is none and what is nearest, and how many tests fit.
fn command_lines(section: &str, word: &str) -> Vec<String> {
    from_lookup_heading(section, word)
        .skip(1)
        .take_while(|line| !line.starts_with("### "))
        .filter(|line| {
            !line.is_empty() && !line.starts_with("  ") && !line.starts_with("truncated: ")
        })
        .map(|line| line.split_once(" match: ").map_or(line, |(_, n)| n).into())
        .collect()
}

/// `found`, what the dash answers of one word, in the words of [`command_lines`].
fn as_the_command_prints(found: &Value) -> Vec<String> {
    let text = |value: &Value| value.as_str().unwrap().to_string();
    let parts = found["parts"].as_array().unwrap();
    let mut lines = match found["reached"].as_u64().unwrap() {
        0 => {
            let nearest: Vec<String> = serde_json::from_value(found["nearest"].clone()).unwrap();
            let word = text(&found["word"]);
            vec![format!(
                "no entity named {word}; {}",
                nearest_line(&nearest)
            )]
        }
        1 => vec!["1 entity".to_string()],
        n => vec![format!("{n} entities")],
    };
    lines.extend(parts.iter().map(|part| {
        let (id, kind) = (text(&part["id"]), text(&part["kind"]));
        // The command names a file once, as itself.
        match text(&part["at"]) {
            at if at == id => format!("- {id} ({kind})"),
            at => format!("- {at} {id} ({kind})"),
        }
    }));
    lines.extend(tests_hidden_line(
        found["tests_hidden"].as_u64().unwrap() as usize
    ));
    lines
}

/// A file of `n` functions named `name`, each in a module of its own.
fn namesakes(name: &str, n: usize) -> String {
    (0..n)
        .map(|i| format!("pub mod m{i} {{ pub fn {name}() {{}} }}\n"))
        .collect()
}

/// A built project holding [`QUALIFIED`], two functions `parse_*`, a word eight parts share, one
/// ten share, a test no part shares its name with, and a design document.
fn a_built_project() -> tempfile::TempDir {
    let project = temp_project();
    let root = project.path();
    write_files(root, QUALIFIED);
    write_files(
        root,
        &[
            (
                "src/parse.rs",
                "pub fn parse_config() {}\n\npub fn parse_args() {}\n",
            ),
            ("src/eight.rs", &namesakes("octet", 8)),
            ("src/ten.rs", &namesakes("decade", 10)),
            ("tests/only.rs", "#[test]\nfn quux_holds() {}\n"),
            (
                "docs/design/intent.md",
                "# Intent\n\nIt reads its options.\n",
            ),
        ],
    );
    build_head(root);
    project
}

/// THE PARTS ARE THE COMMAND'S: for words that fit exactly, in another case, by their start, by a
/// misspelling, by a path, by a file and by a document, for one eight parts share and one ten do,
/// for words that fit nothing with and without a near name, and for one that only a test fits, the
/// dash answers each word's parts in the command's order, each with its kind and where it is
/// defined, how many fit in all, the nearest names, and how many tests fit. A word typed twice is
/// answered once. These are as many words as one answer looks up: one more is counted alone.
#[test]
fn the_built_dash_answers_the_parts_the_command_names_under_each_word() {
    let project = a_built_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    // (the word, how many parts are listed, how many fit)
    let cases = [
        ("parse_config", 1, 1),
        ("parseConfig", 1, 1),
        ("parse", 2, 2),
        ("parze_config", 1, 1),
        ("R::new", 2, 2),
        ("src/parse.rs", 1, 1),
        ("octet", 8, 8),
        ("decade", 8, 10),
        ("parse_zzzz", 0, 0),
        ("zzzz", 0, 0),
        ("quux_holds", 0, 0),
        ("docs/design/intent.md", 1, 1),
    ];
    let words = cases.map(|(word, ..)| word);
    let typed = format!("%20{}%20%20parse%20", words.join("%20").replace(':', "%3A"));
    let answer = json_at(&served, &format!("{WORDS}{typed}"));
    assert_eq!(answer["withheld"], Value::Null);
    assert_eq!(answer["asked"], cases.len());
    let answered = answer["words"].as_array().unwrap();
    let section = command_section(root, &words);
    assert_eq!(answered.len(), cases.len(), "{answer}");
    for ((word, listed, reached), found) in cases.into_iter().zip(answered) {
        assert_eq!(found["word"], word);
        assert_eq!(
            (found["parts"].as_array().unwrap().len(), &found["reached"]),
            (listed, &json!(reached)),
            "{word}"
        );
        assert_eq!(
            as_the_command_prints(found),
            command_lines(&section, word),
            "{word}: the dash answers what the command prints:\n{section}"
        );
    }

    assert_eq!(
        answered[2],
        json!({
            "word": "parse",
            "parts": [
                {"id": "src/parse.rs::parse_args", "name": "parse_args", "kind": "function",
                 "at": "src/parse.rs:3"},
                {"id": "src/parse.rs::parse_config", "name": "parse_config", "kind": "function",
                 "at": "src/parse.rs:1"},
            ],
            "reached": 2, "nearest": [], "tests_hidden": 0,
        })
    );
    assert_eq!(
        answered[8]["nearest"],
        json!(["parse_args", "parse_config"])
    );
    assert_eq!(answered[9]["nearest"], json!([]));
    assert_eq!(answered[10]["tests_hidden"], 1);

    let more = json_at(&served, &format!("{WORDS}{typed}octets"));
    assert_eq!(
        (&more["words"], &more["asked"]),
        (&answer["words"], &json!(cases.len() + 1)),
        "one word more is counted and not looked up"
    );
}

/// THE PARTS ARE THE TREE'S AS IT STANDS: a definition renamed in the worktree after the graph was
/// built, uncommitted and while the dash serves, is answered under its new name and no longer under
/// its old one, as the command names it.
#[test]
fn the_built_dash_names_the_parts_of_the_worktree_as_it_is_edited() {
    let project = a_built_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let words = ["parse_config", "parse_toml"];
    // Each word with the ids of its parts, the same from the dash as from the command.
    let named = || {
        let answer = json_at(&served, &format!("{WORDS}{}", words.join("%20")));
        assert_eq!(answer["withheld"], Value::Null);
        let answered = answer["words"].as_array().unwrap();
        let section = command_section(root, &words);
        assert_eq!(answered.len(), words.len(), "{answer}");
        for (word, found) in words.into_iter().zip(answered) {
            assert_eq!(
                as_the_command_prints(found),
                command_lines(&section, word),
                "{word}:\n{section}"
            );
        }
        answered
            .iter()
            .map(|found| (found["parts"].as_array().unwrap().iter()).map(|part| part["id"].clone()))
            .map(Iterator::collect::<Vec<_>>)
            .collect::<Vec<_>>()
    };
    let id = |name: &str| json!(format!("src/parse.rs::{name}"));
    assert_eq!(named(), [vec![id("parse_config")], vec![]], "as built");

    write_files(
        root,
        &[(
            "src/parse.rs",
            "pub fn parse_toml() {}\n\npub fn parse_args() {}\n",
        )],
    );
    assert_eq!(named(), [vec![], vec![id("parse_toml")]], "as edited");
}

/// WHERE THERE IS NO ANSWER THE DASH SAYS WHY: with no graph built, and with a graph that owes its
/// rebuild, from which the command names nothing either, the request fails with the reason alone;
/// and a worktree that cannot be compared answers with what the command's own label says is
/// withheld.
#[test]
fn the_built_dash_says_why_it_names_no_part() {
    let asked = |root: &Path| {
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        let answer =
            http_probe(&served, &format!("{WORDS}parse_config")).expect("the dash answers");
        let status = answer.lines().next().unwrap().to_string();
        (status, body_of(&answer).to_string())
    };
    const FAILED: &str = "HTTP/1.1 500 Internal Server Error";

    let project = temp_project();
    let root = project.path().canonicalize().unwrap();
    let graph_db = rigger_file(&root, "graph.db");
    let why = format!("no graph has been built at {}", graph_db.display());
    assert_eq!(asked(&root), (FAILED.to_string(), why), "no graph built");

    let project = a_built_project();
    let root = project.path().canonicalize().unwrap();
    owe_a_rebuild(&open_graph(&root), &rigger_file(&root, "graph.db"));
    let why = rigger::contextgraph::REBUILD_OWED;
    assert_eq!(
        command_section(&root, &["parse_config"]),
        format!("not answered: {why}\n")
    );
    assert_eq!(asked(&root), (FAILED.to_string(), why.to_string()), "owed");

    let project = a_built_project();
    let root = project.path().canonicalize().unwrap();
    std::fs::write(root.join(".git").join("index"), "unreadable").unwrap();
    let head = git_out(&root, &["rev-parse", "HEAD"]);
    let withheld = format!(
        "describes {head}; {} cannot be compared; 2 withheld",
        root.display()
    );
    let section = command_section(&root, &["parse_config"]);
    assert_eq!(section.lines().next(), Some(withheld.as_str()));
    let (status, body) = asked(&root);
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"withheld": withheld, "asked": 1, "words": [
            {"word": "parse_config", "parts": [], "reached": 0, "nearest": [], "tests_hidden": 0},
        ]})
    );
}

/// THE WORDS ARE ASKED FOR BY THEMSELVES: the route answers from the provider of the parts words name
/// with every other provider refusing to be asked, and hands it the typed text split where it holds
/// blanks, decoded, none for a request that names no text, whatever instance the request names.
#[test]
fn the_words_route_reads_the_parts_alone() {
    // (the request, the words the provider is handed)
    let cases: [(&str, &[&str]); 4] = [
        ("a%20%20b%3A%3Ac%0Ad+e", &["a", "b::c", "d+e"]),
        ("a&instance=another", &["a"]),
        ("%20", &[]),
        ("", &[]),
    ];
    for (text, words) in cases {
        let words = words.to_vec();
        let raw = get_raw_reading_words(&format!("{WORDS}{text}"), move |asked| {
            assert_eq!(asked, words);
            Ok(Parts {
                words: vec![],
                asked: 0,
                withheld: None,
            })
        });
        let (headers, body) = split_response(&raw);
        assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"), "{text}");
        assert_eq!(
            serde_json::from_slice::<Value>(body).unwrap(),
            json!({"words": [], "asked": 0, "withheld": null}),
            "{text}"
        );
    }
}

/// `drive` with `open`, which opens the palette, `type`, which types a text into it, `press`, which
/// presses a key there, `ask`, which lets the pause in typing pass, and `shown`, what the palette
/// lists: each entry a person can choose as its own texts, the highlighted one after a `>`, and each
/// other line as its text. The core offers two commands.
fn over_the_palette(drive: &str) -> String {
    format!(
        r##"
        CORE.palette_commands = function(){{ return {{ commands: [
          {{ kind: "view", id: "plan", label: "Plan" }}, {{ kind: "agent", id: "u-1/implementer#0", label: "u-1/implementer#0" }}] }}; }};
        const PLAN = ["Plan", "view"], AGENT = ["u-1/implementer#0", "agent"], NONE = "No matching command";
        const LOOKING = "Looking for the parts of the code these words name";
        const input = document.getElementById("paletteInput"), overlay = document.getElementById("paletteOverlay");
        const open = function(){{ key("k", {{ ctrlKey: true }}); }};
        const type = function(text){{ input.value = text; input.fire("input"); }};
        const press = function(k){{ input.fire("keydown", {{ key: k, preventDefault: function(){{}} }}); }};
        const ask = function(){{ same(elapse(), [250], "the pause in typing"); }};
        const items = function(){{ return document.getElementById("paletteList").kids; }};
        const shown = function(){{ return items().map(function(li){{
          if (li.getAttribute("role") !== "option") return li.textContent;
          return (li.getAttribute("aria-selected") === "true" ? [">"] : []).concat(li.kids.map(function(k){{ return k.textContent; }})); }}); }};
        const picked = function(cells){{ return [">"].concat(cells); }};
        const part = function(id, name, kind, at){{ return {{ id: id, name: name, kind: kind, at: at }}; }};
        const word = function(word, parts, more){{ return Object.assign(
          {{ word: word, parts: parts, reached: parts.length, nearest: [], tests_hidden: 0 }}, more); }};
        const found = function(words, withheld){{ return {{ words: words, asked: words.length, withheld: withheld || null }}; }};
        await settle();
        {drive}"##
    )
}

/// WHAT A PERSON READS UNDER THE WORDS, over what the built dash itself answers: the commands that
/// match first, then each word with its parts under it, each with its name, where it is defined and
/// its kind; how many of how many where a list is cut; and for a word nothing fits, that, with the
/// nearest names where there are any and the tests that fit it.
#[test]
fn the_palette_lists_the_parts_under_each_word_it_is_typed() {
    let project = a_built_project();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(project.path(), state.path());
    let typed = "parse decade parse_zzzz zzzz quux_holds src/parse.rs";
    let answer = json_at(&served, &format!("{WORDS}{}", typed.replace(' ', "%20")));
    let decades: Value = (answer["words"][1]["parts"].as_array().unwrap().iter())
        .map(|part| json!([part["name"], part["at"], "method"]))
        .collect();
    assert_eq!(decades[0], json!(["m0::decade", "src/ten.rs:1", "method"]));
    assert_eq!(decades[7], json!(["m7::decade", "src/ten.rs:8", "method"]));
    let drive = over_the_palette(&format!(
        r#"
        open();
        same(shown(), [picked(PLAN), AGENT], "as it opens");
        type("{typed}");
        same(shown(), [NONE, LOOKING], "while it is asked");
        ask(); askedWords[0](true, {answer}); await settle();
        same(askedWords[0].url, "{WORDS}" + encodeURIComponent("{typed}"), "the request");
        same(shown(), [NONE,
          "parse", picked(["parse_args", "src/parse.rs:3", "function"]), ["parse_config", "src/parse.rs:1", "function"],
          "decade"].concat({decades}, ["8 of 10 parts shown; type a fuller name to narrow them",
          "parse_zzzz", "Nothing fits parse_zzzz. Nearest names: parse_args, parse_config",
          "zzzz", "Nothing fits zzzz, and no name is near it",
          "quux_holds", "Nothing fits quux_holds, and no name is near it", "1 test that fits is not shown",
          "src/parse.rs", ["src/parse.rs", "src/parse.rs", "file"]]), "the parts");
        "#
    ));
    let claim = "the palette lists the parts the built dash names";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// WHAT STANDS UNDER THE WORDS for each kind of answer: a part whose place is not on record, two
/// tests, what is withheld, how many words of how many were looked up, and a request that failed or never came back, each said in its own place
/// with the commands standing; and text of the graph that holds markup shows as text.
#[test]
fn the_palette_says_what_it_cannot_list_and_why() {
    let drive = over_the_palette(
        r##"
        // (what is answered, how, what stands under the command that matches)
        const cases = [
          ["a part with no place on record", [true, found([word("Plan", [part("concept/1/0", "concept/1/0", "concept", null)])])],
            ["Plan", ["concept/1/0", "where it is defined: not recorded", "concept"]]],
          ["markup in the graph's text", [true, found([word("Plan", [part("a.rs::<b>x</b>", "<b>x</b>", "<i>", "a.rs:1")], { tests_hidden: 2 })])],
            ["Plan", ["<b>x</b>", "a.rs:1", "<i>"], "2 tests that fit are not shown"]],
          ["what is withheld", [true, found([word("Plan", [], { nearest: ["<u>near</u>"] })], "describes c1; /w cannot be compared; 3 withheld")],
            ["Some of the code is withheld and not shown: the graph describes c1; /w cannot be compared; 3 withheld",
             "Plan", "Nothing fits Plan. Nearest names: <u>near</u>"]],
          ["more words than are looked up", [true, Object.assign(found([word("Plan", [])]), { asked: 13 })],
            ["1 of 13 words looked up; type fewer to see the rest", "Plan", "Nothing fits Plan, and no name is near it"]],
          ["a failed read", [false, "no graph has been built at <b>/w</b>"],
            ["The parts of the code cannot be listed: no graph has been built at <b>/w</b>"]],
          ["a dash that is gone", ["lost", "Failed to fetch"], ["The parts of the code cannot be listed: Failed to fetch"]],
        ];
        for (const [what, [ok, body], stands] of cases) {
          open(); type("Plan"); ask();
          const last = askedWords[askedWords.length - 1];
          if (ok === "lost") last.lost(body); else last(ok, body);
          await settle();
          same(shown(), [picked(PLAN)].concat(stands), what);
          same(__waits.length, 0, what + ": nothing is asked again by itself");
        }
        "##,
    );
    let claim = "the palette says what it cannot list and why";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// CHOOSING: Enter runs what it ran before there were parts, the first command that matches; an
/// arrow reaches the parts, past the lines that are no entry, and goes round; with no command
/// matching, Enter chooses the first part; a click chooses the part clicked; and a part chosen opens
/// at its address in the Knowledge view with the palette closed.
#[test]
fn choosing_a_part_goes_to_its_address_and_enter_still_runs_the_command_that_matches() {
    let drive = over_the_palette(
        r##"
        const PARTS = found([word("plan", [part("src/p.rs::Plan", "Plan", "struct", "src/p.rs:1")]), word("x", []),
          word("fn", [part("src/p.rs::impl Plan::<'a>", "impl Plan::<'a>", "impl", "src/p.rs:4"), part("src/p.rs", "src/p.rs", "file", "src/p.rs")])]);
        const FIRST = "#/map/src/p.rs::Plan", SECOND = "#/map/src/p.rs::impl Plan::<'a>", FILE = "#/map/src/p.rs";
        // (what is done, the text typed, what chooses, the address it leads to)
        const cases = [
          ["Enter with a command that matches", "Plan", function(){ press("Enter"); }, "#/plan"],
          ["an arrow, then Enter", "Plan", function(){ press("ArrowDown"); press("Enter"); }, FIRST],
          ["an arrow past the lines between", "Plan", function(){ press("ArrowDown"); press("ArrowDown"); press("Enter"); }, SECOND],
          ["an arrow round the top", "Plan", function(){ press("ArrowUp"); press("Enter"); }, FILE],
          ["an arrow round the end", "Plan", function(){ for (let i = 0; i < 4; i++) press("ArrowDown"); press("Enter"); }, "#/plan"],
          ["Enter with no command that matches", "plan x fn", function(){ press("Enter"); }, FIRST],
          ["a click", "Plan", function(){ items().filter(function(li){ return li.textContent.startsWith("impl"); })[0]
            .fire("mousedown", { preventDefault: function(){} }); }, SECOND],
        ];
        for (const [what, text, choose, leads] of cases) {
          tab("brief"); await settle(); open(); type(text); ask();
          askedWords[askedWords.length - 1](true, PARTS); await settle();
          choose();
          same([location.hash, overlay.hidden], [leads, true], what);
          const view = leads.split("/")[1];
          same(document.querySelector('nav.tabs button[data-view="' + view + '"]').getAttribute("aria-current"), "page", what + ": its view is shown");
        }
        tab("brief"); open(); type("nothing yet"); press("Enter"); press("ArrowDown");
        same([location.hash, overlay.hidden], ["#/brief", false], "Enter with nothing to choose yet");
        "##,
    );
    let claim = "choosing a part goes to its address";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// THE PARTS ARE TODAY'S while the slider is stepped back, and the palette says so; choosing one
/// keeps the moment the slider shows. Live, it says nothing of it, and nothing before a word is
/// typed.
#[test]
fn the_palette_says_its_parts_are_todays_while_the_slider_is_back() {
    let drive = over_the_palette(
        r##"
        const TODAY = "The slider is back in time; these are the parts of the code as it stands today";
        const PART = part("a.rs::f", "f", "function", "a.rs:1");
        slide(1); await settle();
        open(); same(shown(), [picked(PLAN), AGENT], "nothing typed");
        type("f"); same(shown(), [NONE, TODAY, LOOKING], "while it is asked");
        ask(); askedWords[0](true, found([word("f", [PART])])); await settle();
        same(shown(), [NONE, TODAY, "f", picked(["f", "a.rs:1", "function"])], "answered");
        press("Enter"); same(location.hash, "#/map/a.rs::f?at=1", "the moment is kept");
        "##,
    );
    let claim = "the palette's parts are today's";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// WHEN THE PAGE ASKS: once typing pauses and not at each key, never for blank text or for the same
/// words again, one request under way at a time; and an answer to words no longer typed, whether
/// others are typed since or the palette was closed, is dropped, and what is typed now is asked for.
#[test]
fn the_page_asks_when_typing_pauses_and_drops_an_answer_to_words_no_longer_typed() {
    let drive = over_the_palette(
        r#"
        const answer = function(name){ return found([word(name, [part("a.rs::" + name, name, "function", "a.rs:1")])]); };
        const lists = function(name){ return [NONE, name, picked([name, "a.rs:1", "function"])]; };
        const asked = function(){ return askedWords.map(function(a){ return decodeURIComponent(a.url.split("=")[1]); }); };
        open(); type("   "); same(elapse(), [], "blank text is not asked for");
        type("a"); type("ab"); type("ab c&d+e%"); same(asked(), [], "a key asks for nothing");
        ask(); same(asked(), ["ab c&d+e%"], "the pause asks once");
        type("new"); ask(); type("newer"); ask();
        same(asked().length, 1, "one request is under way");
        same(shown(), [NONE, LOOKING], "nothing of other words stands");
        askedWords[0](true, answer("old")); await settle();
        same(shown(), [NONE, LOOKING], "an answer to words no longer typed is dropped");
        ask(); same(asked().slice(1), ["newer"], "what is typed now is asked for");
        askedWords[1](true, answer("newer")); await settle();
        same(shown(), lists("newer"), "and drawn");
        type(" newer "); same(shown(), lists("newer"), "the same words stand"); same(elapse(), [], "and are not asked for again");
        type("back"); ask(); type("other"); type("back"); askedWords[2](true, answer("back")); await settle();
        same(shown(), lists("back"), "words typed again take the answer under way"); ask();
        same(asked().length, 3, "and are not asked for twice");
        type("shut"); ask(); press("Escape"); askedWords[3](false, "why"); await settle();
        same(elapse(), [], "a closed palette asks for nothing");
        type("typed"); press("Escape"); same(elapse(), [], "nor for what was typed as it closed");
        open(); same(shown(), [picked(PLAN), AGENT], "and opens clean");
        "#,
    );
    let claim = "the page asks for the parts when typing pauses";
    drive_page("#/plan", "UTC", true, &drive, claim);
}
