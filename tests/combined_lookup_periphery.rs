//! Periphery tests for the combined lookup through the shipped binary: `rigger graph --lookup`
//! and `rigger_graph`'s `lookup` over `rigger mcp`, each answering from a graph `rigger graph
//! build` folded and from the caller's own working tree as it stands.

use std::path::Path;

use crate::common;
use common::cli::run_rigger;
use common::fixtures::{skip_line, utf16le_with_bom, READERS};
use common::git::{commit_files, linked_worktree};
use common::mcp::McpSession;

/// The host's limit on one tool result's text, in characters.
const HOST_LIMIT: usize = 50_000;

/// A git repository at `root` holding `files`, committed, and its graph built from them. Its
/// excludes file is its own, absent in its git dir, so the developer's global one ignores no
/// untracked file a test plants.
fn built(root: &Path, files: &[(&str, &str)]) {
    let _ = common::git::run_git(root, &["init", "-q"]);
    let excludes = root.join(".git").join("excludes");
    for args in [
        ["config", "user.email", "t@t"],
        ["config", "user.name", "t"],
        ["config", "core.excludesFile", excludes.to_str().unwrap()],
    ] {
        let _ = common::git::run_git(root, &args);
    }
    std::fs::create_dir_all(root.join(".rigger")).unwrap();
    commit_files(root, files, "fixture");
    let (out, err, ok) = run_rigger(root, &["graph", "build"]);
    assert!(ok, "graph build: {err}\n{out}");
}

/// `rigger graph --lookup <terms>...` in `cwd`, with `--tests <tests>` when `tests` is given: its
/// stdout, the command required to succeed.
fn cli_lookup(cwd: &Path, terms: &[&str], tests: Option<&str>) -> String {
    let mut args: Vec<&str> = ["graph", "--lookup"].iter().chain(terms).copied().collect();
    if let Some(tests) = tests {
        args.extend(["--tests", tests]);
    }
    let (out, err, ok) = run_rigger(cwd, &args);
    assert!(ok, "graph --lookup {terms:?} {tests:?}: {err}\n{out}");
    out
}

/// The text of `rigger_graph`'s `lookup` of `terms` over `mcp`, with the `tests` argument when
/// `tests` is given.
fn mcp_lookup(mcp: &mut McpSession, terms: &[&str], tests: Option<&str>) -> String {
    let mut arguments = serde_json::json!({ "lookup": terms });
    if let Some(tests) = tests {
        arguments["tests"] = tests.into();
    }
    let reply = mcp.tool_call("rigger_graph", arguments);
    reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("a text reply: {reply}"))
        .to_string()
}

/// The body of the `## <name>` section of `reply`, up to the next section.
fn section<'a>(reply: &'a str, name: &str) -> &'a str {
    let head = format!("## {name}\n");
    let start = reply
        .find(&head)
        .unwrap_or_else(|| panic!("a {name} section:\n{reply}"))
        + head.len();
    let rest = &reply[start..];
    &rest[..rest.find("\n## ").unwrap_or(rest.len())]
}

const KEPT: &str = "pub fn widget_kept() {}\npub fn kept_caller() { widget_kept(); }\n";
const CHANGED: &str = "pub fn widget_changed() {}\n";
const GONE: &str = "pub fn widget_gone() {}\n";
const BODY: &str = "pub fn widget_body() {}\n";

/// A repository whose graph was built, then whose tree moved: one file changed so the graph would
/// record it differently, one changed in a way the graph records nothing of, one deleted and one
/// added since.
fn diverged() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    built(
        root,
        &[
            ("src/kept.rs", KEPT),
            ("src/changed.rs", CHANGED),
            ("src/gone.rs", GONE),
            ("src/body.rs", BODY),
            ("docs/widgets.md", "# Widgets\n\nThe widget_kept rule.\n"),
        ],
    );
    std::fs::write(
        root.join("src/changed.rs"),
        "// moved\npub fn widget_changed() {}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/body.rs"),
        "pub fn widget_body() { let now = 1; }\n",
    )
    .unwrap();
    std::fs::remove_file(root.join("src/gone.rs")).unwrap();
    std::fs::write(root.join("src/added.rs"), "pub fn widget_added() {}\n").unwrap();
    dir
}

/// A file changed, deleted or added since the graph was built is answered by both halves from the
/// tree as it stands: the graph half describes the worktree, whose label heads it counting the
/// files it took from the worktree (6.1), and a deleted file's entity is gone from both.
#[test]
fn a_file_changed_deleted_or_added_is_answered_by_both_halves_from_the_worktree() {
    let dir = diverged();
    let head = common::fixtures::git_out(dir.path(), &["rev-parse", "HEAD"]);
    let worktree = dir.path().canonicalize().unwrap().display().to_string();
    let label = format!("describes {worktree} ({head} + 4 files); groupings describe {head}");
    let cases: [(&str, &str, &str); 5] = [
        (
            "widget_kept",
            "src/kept.rs:1 src/kept.rs::widget_kept",
            "src/kept.rs:1: pub fn widget_kept() {}",
        ),
        (
            "widget_changed",
            "src/changed.rs:2 src/changed.rs::widget_changed",
            "src/changed.rs:2: pub fn widget_changed() {}",
        ),
        (
            "widget_body",
            "src/body.rs:1 src/body.rs::widget_body",
            "src/body.rs:1: pub fn widget_body() { let now = 1; }",
        ),
        (
            "widget_gone",
            "no entity named widget_gone",
            "no line of your tree holds widget_gone",
        ),
        (
            "widget_added",
            "src/added.rs:1 src/added.rs::widget_added",
            "src/added.rs:1: pub fn widget_added() {}",
        ),
    ];
    for (term, graph_says, text_says) in cases {
        let reply = cli_lookup(dir.path(), &[term], None);
        let graph = section(&reply, "graph");
        assert!(
            graph.starts_with(&label),
            "{term}: the graph section opens with the label {label:?}:\n{reply}"
        );
        assert!(
            graph.contains(graph_says),
            "{term}: the graph section says {graph_says:?}:\n{reply}"
        );
        assert!(
            !graph.contains("src/gone.rs"),
            "{term}: the graph section names no hit in the deleted file:\n{reply}"
        );
        assert!(
            section(&reply, "text").contains(text_says),
            "{term}: the text section says {text_says:?}:\n{reply}"
        );
    }
}

/// `rigger_graph`'s `lookup` and `rigger graph --lookup` answer the same body for the same terms
/// over the same tree.
#[test]
fn the_mcp_lookup_and_the_cli_lookup_answer_the_same_body() {
    let dir = diverged();
    let terms = ["widget_kept", "widget_added", "widgets"];
    let mut mcp = McpSession::start(dir.path());
    let served = mcp_lookup(&mut mcp, &terms, None);
    let _ = mcp.finish();
    let printed = cli_lookup(dir.path(), &terms, None);
    assert_eq!(served, printed);
    assert!(
        section(&printed, "prose").contains("- prose:doc docs/widgets.md:1 \"Widgets\""),
        "{printed}"
    );
}

/// GIVEN a built project holding [`READERS`], WHEN `rigger_graph`'s `lookup` over `rigger mcp`
/// reads its constant with no `tests` argument and under each `tests` setting, THEN each reply is
/// the body `rigger graph --lookup` prints with no `--tests` option and under the same setting:
/// the constant's test referrers listed under include and only, and hidden otherwise.
#[test]
fn the_mcp_lookup_lists_test_referrers_under_the_tests_setting_the_cli_does() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    built(root, &[("src/lib.rs", READERS)]);
    // (the tests setting both lookups are given, none for no argument)
    let rows = [None, Some("exclude"), Some("include"), Some("only")];
    let mut mcp = McpSession::start(root);
    let served: Vec<String> = (rows.iter())
        .map(|tests| mcp_lookup(&mut mcp, &["LIMIT"], *tests))
        .collect();
    let _ = mcp.finish();
    for (tests, served) in rows.into_iter().zip(served) {
        assert_eq!(served, cli_lookup(root, &["LIMIT"], tests), "{tests:?}");
    }
}

/// GIVEN a built project holding `QUALIFIED`, WHEN `rigger graph --lookup` and `rigger_graph`'s
/// `lookup` over `rigger mcp` read `R::new` and `new`, THEN each prints under the term's heading
/// in its graph section the count of the entities it names: `R::new` the two product `new`s its
/// qualifier keeps, located as the term's own (spec 161), and `new` every product `new` by name.
#[test]
fn a_qualified_lookup_names_what_its_qualifier_keeps() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    built(root, common::fixtures::QUALIFIED);
    // (the term, the line under its heading)
    let rows = [
        ("R::new", "exact match: 2 entities"),
        ("new", "exact match: 3 entities"),
    ];
    let terms: Vec<&str> = rows.iter().map(|(term, _)| *term).collect();
    let mut mcp = McpSession::start(root);
    let replies = [
        ("cli", cli_lookup(root, &terms, None)),
        ("mcp", mcp_lookup(&mut mcp, &terms, None)),
    ];
    let _ = mcp.finish();
    let under = |reply: &str, term: &str| {
        let heading = format!("### {term}");
        (section(reply, "graph").lines())
            .skip_while(|l| *l != heading)
            .nth(1)
            .map(str::to_string)
    };
    let got: Vec<_> = (replies.iter())
        .flat_map(|(surface, reply)| rows.map(|(term, _)| (*surface, term, under(reply, term))))
        .collect();
    let want: Vec<_> = (replies.iter())
        .flat_map(|(surface, _)| rows.map(|(term, line)| (*surface, term, Some(line.to_string()))))
        .collect();
    assert_eq!(got, want, "{replies:#?}");
}

/// A spawn's server, started in the spawn's worktree as its host starts it, answers the text and
/// graph halves from that worktree, and the operator's lookup in the owning checkout from the
/// checkout.
#[test]
fn a_spawn_server_answers_from_its_own_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    built(root, &[("src/kept.rs", KEPT)]);
    let elsewhere = tempfile::tempdir().unwrap();
    let worktree = linked_worktree(root, elsewhere.path().join("wt"));
    std::fs::write(worktree.join("src/only_here.rs"), "fn worktree_only() {}\n").unwrap();

    let mut mcp = McpSession::start_with(&worktree, &["mcp", "--spawn", "u/implementer#0"]);
    let served = mcp_lookup(&mut mcp, &["worktree_only"], None);
    let _ = mcp.finish();
    assert!(
        section(&served, "text").contains("src/only_here.rs:1: fn worktree_only() {}"),
        "{served}"
    );
    assert!(
        section(&served, "graph").contains("src/only_here.rs:1 src/only_here.rs::worktree_only"),
        "{served}"
    );
    let operator = cli_lookup(root, &["worktree_only"], None);
    assert!(
        section(&operator, "text").contains("no line of your tree holds worktree_only"),
        "{operator}"
    );
    assert!(
        section(&operator, "graph").contains("no entity named worktree_only"),
        "{operator}"
    );
}

/// A graph the CLI cannot open is stated in the graph section, and the text and prose halves
/// still answer.
#[test]
fn a_graph_that_cannot_be_opened_still_answers_text_and_prose() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _ = common::git::run_git(root, &["init", "-q"]);
    std::fs::create_dir_all(root.join(".rigger/graph.db")).unwrap();
    std::fs::write(root.join("a.rs"), "fn gizmo() {}\n").unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join("docs/a.md"), "# Gizmo\nthe gizmo\n").unwrap();
    let reply = cli_lookup(root, &["gizmo"], None);
    assert!(
        section(&reply, "graph").starts_with("not answered: the context graph could not be opened"),
        "{reply}"
    );
    assert!(
        section(&reply, "text").contains("a.rs:1: fn gizmo() {}"),
        "{reply}"
    );
    assert!(
        section(&reply, "prose").contains("prose:doc docs/a.md:1"),
        "{reply}"
    );
}

/// The text section's first line: the files it scans are those the tree source lists.
const SCOPE: &str = "A literal, smart-case scan of your working tree's regular files: those git's \
                     index holds, and those git neither holds nor ignores, outside a nested \
                     repository or submodule, whose path has no dot-named part or is \
                     .rigger/workflow.yml (with no git, those its .gitignore files keep by that \
                     path rule). No file is read through a symlink.";

/// GIVEN a committed, built project holding `.github/workflows/ci.yml`, a force-added
/// `build/keep.txt` its `.gitignore` matches and an untracked `.env`, each with a `runs-on` line,
/// WHEN `rigger graph --lookup` and `rigger_graph`'s `lookup` look up `runs-on`, THEN each text
/// section opens with the scope line and names the two files git's index holds and not `.env`,
/// and the tool's description says the text section scans the files that line names.
#[test]
fn a_lookup_scans_the_files_its_tree_source_lists() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    built(
        root,
        &[
            (".gitignore", "build/\n"),
            (".github/workflows/ci.yml", "runs-on: x\n"),
        ],
    );
    std::fs::create_dir_all(root.join("build")).unwrap();
    std::fs::write(root.join("build/keep.txt"), "runs-on: y\n").unwrap();
    common::fixtures::git_ok(root, &["add", "-f", "build/keep.txt"]);
    common::fixtures::git_ok(root, &["commit", "-q", "-m", "keep"]);
    std::fs::write(root.join(".env"), "runs-on: z\n").unwrap();
    let want = format!(
        "{SCOPE}\n\n### runs-on\n.github/workflows/ci.yml:1: runs-on: x\nbuild/keep.txt:1: runs-on: y\n"
    );

    let printed = cli_lookup(root, &["runs-on"], None);
    let mut mcp = McpSession::start(root);
    let served = mcp_lookup(&mut mcp, &["runs-on"], None);
    let tools = mcp.call("tools/list", serde_json::json!({}));
    let _ = mcp.finish();
    for (surface, reply) in [("cli", &printed), ("mcp", &served)] {
        assert_eq!(section(reply, "text"), want, "{surface}:\n{reply}");
    }
    let texts = common::fixtures::stemmed_texts(&tools["result"]["tools"]);
    let description = texts
        .iter()
        .find(|(stem, _)| stem == "RIGGER_GRAPH")
        .map(|(_, text)| *text)
        .unwrap_or_else(|| panic!("a rigger_graph tool: {tools}"));
    assert!(
        description.contains(
            "`text` (the lines holding the term in the files the section's first line names, \
             scanned live)"
        ),
        "{description}"
    );
}

/// GIVEN a committed, built project holding `a.rs` with an `alpha` line and `b.bin` and `c.bin`,
/// each holding `alpha` then a NUL byte, then untracked `u16.txt` holding `alpha` as UTF-16LE text
/// after its byte-order mark and, on Unix, untracked `locked.rs` stripped of its permission bits,
/// WHEN `rigger graph --lookup` looks up `alpha`, THEN the text section's line after its scope line
/// counts the two `.bin` files binary and `locked.rs` unreadable when its read fails, and the
/// section answers `a.rs`'s and `u16.txt`'s lines and none in either `.bin` file.
#[test]
fn a_lookup_counts_the_listed_files_it_cannot_search_whole() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    built(
        root,
        &[
            ("a.rs", "alpha\n"),
            ("b.bin", "alpha\0"),
            ("c.bin", "alpha\0"),
        ],
    );
    std::fs::write(root.join("u16.txt"), utf16le_with_bom("alpha\n")).unwrap();
    #[cfg(unix)]
    let unreadable = usize::from(common::fixtures::plant_unreadable(&root.join("locked.rs")));
    #[cfg(not(unix))]
    let unreadable = 0;
    let want = format!(
        "{SCOPE}\n{}\n\n### alpha\na.rs:1: alpha\nu16.txt:1: alpha\n",
        skip_line(2, unreadable)
    );

    let reply = cli_lookup(root, &["alpha"], None);
    assert_eq!(section(&reply, "text"), want, "{reply}");
}

/// The terms of the worst case, and a tree where every one of them reaches more entities, lines
/// and prose sections than its reply can hold.
const TERMS: usize = 12;
const FILES: usize = 20;

fn worst_case_tree(root: &Path) -> Vec<String> {
    let terms: Vec<String> = (0..TERMS).map(|t| format!("lookup_term_{t:02}")).collect();
    let all = terms.join(" ");
    let padding = "x".repeat(300);
    let mut files = Vec::new();
    for f in 0..FILES {
        let mut code = String::new();
        for term in &terms {
            code.push_str(&format!(
                "pub fn {term}_in_{f:02}() {{ {term}_in_{next:02}(); }} // {all} {padding}\n",
                next = (f + 1) % FILES
            ));
        }
        let mut prose = String::new();
        for term in &terms {
            prose.push_str(&format!("## {term}\n\n{all} {padding}\n\n"));
        }
        files.push((format!("src/f{f:02}.rs"), code));
        files.push((format!("docs/d{f:02}.md"), prose));
    }
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();
    built(root, &refs);
    terms
}

/// The worst-case multi-term lookup through the real tool path stays under the host's limit on
/// one tool result, every section present and each stating what it cut.
#[test]
fn the_worst_case_multi_term_reply_stays_under_the_hosts_limit() {
    let dir = tempfile::tempdir().unwrap();
    let terms = worst_case_tree(dir.path());
    let refs: Vec<&str> = terms.iter().map(String::as_str).collect();
    let mut mcp = McpSession::start(dir.path());
    let reply = mcp_lookup(&mut mcp, &refs, None);
    let _ = mcp.finish();
    assert!(
        reply.chars().count() < HOST_LIMIT,
        "{} characters",
        reply.chars().count()
    );
    for name in ["graph", "text", "prose"] {
        assert!(
            section(&reply, name).contains("truncated:"),
            "the {name} section states its cut:\n{reply}"
        );
    }
}
