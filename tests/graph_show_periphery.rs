//! Periphery tests for `rigger graph --show <entity>` (spec 58, criterion 1) - the BOUNDARY
//! faces the happy-path surface test does not exercise. Where `graph_show_surface.rs` proves
//! resolution (by unique name, by id, and the ambiguous listing), this layer drives the COMPILED
//! `rigger` binary against the show surface's honesty and graceful-degrade contract:
//!
//!   - NONE: an unknown query prints a not-found note and NO body, and EXITS SUCCESS (never errors).
//!   - NO STORE: a project with a `.rigger/` but no event log answers both graph verbs with their
//!     not-found note and EXITS SUCCESS, never a "no rigger store found" refusal.
//!   - DEGRADE: inside extent derivation (the `symbols` lane), a file whose EXTENSION has no
//!     registered grammar, and no extractor the project's workflow declares, degrades to a note
//!     with NO body, and the command EXITS SUCCESS.
//!   - EXTENT: a definition's line-numbered body is bounded by the definition's OWN extent, derived
//!     through the shared multi-grammar symbols authority (the grammar's own tree-sitter node
//!     boundary) - so a nested `fn`, a brace inside a string/comment/char, a signature that itself
//!     carries a brace (a destructuring parameter), and a non-Rust grammar (Python, JS) are all
//!     bounded by the parser, never a hand-rolled lexer. These faces are asserted under `symbols`.
//!   - CLAMP: a body longer than the max window is bounded to it AND carries an explicit omitted-line
//!     note, so the surface never dumps an unbounded body and a clamp is never read as the whole.
//!   - ARG EDGE: `graph` with neither `--around` nor `--show` errors and names BOTH selectors.
//!   - MEMBERS (spec 119, THE MEMBER RULE): `--around` a file prints its named code entities one
//!     hop on and `--around` one of them its file, over a store no `CONTAINS` edge reaches.
//!   - ONE SITE (spec 152): `--around` a bare name one definition answers walks from that
//!     definition, on the CLI and the `rigger_graph` tool alike.
//!   - MANY SITES (spec 152): `--around` a bare name several definitions answer walks nothing and
//!     answers the candidates show lists, and the test hits show counts as hidden, on the CLI and
//!     the `rigger_graph` tool alike.
//!   - NO SITE (spec 152): `--around` a term whose walk holds no node answers show's not-found, its
//!     nearest names or its hidden-tests count, on the CLI and the `rigger_graph` tool alike; an
//!     alias counts the tests its canonical id hides and is named, with its nearest, as typed.
//!   - QUALIFIED (spec 161): a path-qualified term no definition's leaf, id suffix or file names
//!     answers, on the `rigger_graph` tool's show and around under every tests filter, the
//!     definitions of its leaf its qualifier keeps, counting the hidden ones.
//!
//! Code entities come from the code store, which only the `symbols` lane keeps, so every face that
//! shows a definition from the tree is gated to it; the none/no-store/arg faces, and a definition a
//! not-yet-rebuilt `graph.db` still holds, run in both lanes. `definition_body`
//! is a private binary fn reachable only through the CLI, so this integration layer is the only place
//! its degrade/extent boundary can be proven.

// The compiled `rigger` binary under test is located at RUNTIME by the shared authority in
// `tests/common`: a path baked in at compile time goes stale the moment the target dir moves,
// and every suite that spawns the product then dies with a bare NotFound.
use crate::common;

#[cfg(feature = "symbols")]
use common::cli::body_line_count;
use common::cli::planted_graph;
use common::cli::run_around;
use common::cli::run_rigger;
use common::cli::seed_rigger_dir;
use common::cli::temp_project;
use common::fixtures::{
    file_half, member_graph, node_with_attrs, BARE_PARENT, FILELESS_MEMBER, FILE_MATE,
    LEAF_PLACEHOLDER, MAKE_TARGET, NESTED_METHOD, RANGE_ARTIFACT,
};
use rigger::contextgraph::{KIND_ARTIFACT, KIND_CODE_ENTITY, KIND_FILE};

/// NONE face: an unknown query is not an error. The show surface prints a not-found note (never
/// guessing, never a stack trace), prints NO body, and EXITS SUCCESS - the same not-found an
/// `--around` whose walk holds no node answers. Guards `cmd_graph_show`'s `Located::None` arm
/// through the real CLI.
/// Lane-independent (resolution is always compiled).
#[test]
fn graph_show_unknown_entity_reports_not_found() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);

    // A committed tree that HAS a definition, so a miss is a genuine no-match and not merely an
    // empty view. Only the `symbols` lane keeps the code store, so only it can show `alpha`.
    std::fs::write(root.join("a.rs"), "fn alpha() {}\n").unwrap();
    common::fixtures::commit_tree(root);
    #[cfg(feature = "symbols")]
    {
        let (out, err, ok) = run_rigger(root, &["graph", "--show", "alpha"]);
        assert!(
            ok && out.contains("fn alpha"),
            "fixture sanity: the view holds `alpha`, so the miss below is genuine; stderr: \
             {err}; got:\n{out}"
        );
    }

    let (out, err, ok) = run_rigger(root, &["graph", "--show", "does_not_exist"]);
    assert!(
        ok,
        "an unknown --show query exits SUCCESS (a not-found note, never an error); stderr: {err}"
    );
    assert!(
        out.contains("no such entity"),
        "prints a not-found note; got:\n{out}"
    );
    assert!(
        out.contains("does_not_exist"),
        "the not-found note names the queried entity; got:\n{out}"
    );
    // No body: nothing that looks like the line-numbered body gutter the site face prints.
    assert!(
        !out.contains(" | "),
        "an unknown entity prints NO line-numbered body; got:\n{out}"
    );
}

/// NONE face, nearest names: GIVEN a built tree holding `alpha`, `alphabet` and `delta`, WHEN
/// `--show` names no entity the graph locates, THEN under the not-found note it names what the
/// term is nearest to the way `--lookup`'s graph section does - the entities a case variant, a
/// prefix or a misspelling reaches by id, else the names sharing the term's longest prefix, else
/// that the graph holds no near name.
#[cfg(feature = "symbols")]
#[test]
fn graph_show_a_miss_names_what_the_term_is_nearest_to() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);
    std::fs::write(
        root.join("a.rs"),
        "fn alpha() {}\nfn alphabet() {}\nfn delta() {}\n",
    )
    .unwrap();
    common::fixtures::commit_tree(root);
    // (the term, the line under the not-found note)
    let cases = [
        ("Delta", "  nearest: a.rs::delta"),
        ("alphab", "  nearest: a.rs::alphabet"),
        ("alpga", "  nearest: a.rs::alpha"),
        ("alphzqlong", "  nearest: alpha, alphabet"),
        ("zzz_nothing", "  the graph holds no near name"),
    ];
    for (term, nearest) in cases {
        let (out, err, ok) = run_rigger(root, &["graph", "--show", term]);
        assert!(ok, "{term}: stderr {err}");
        let lines: Vec<&str> = out.lines().collect();
        let note = (lines.iter())
            .position(|l| l.starts_with(&format!("show {term:?}: no such entity")))
            .unwrap_or_else(|| panic!("{term}: the not-found note:\n{out}"));
        assert_eq!(lines.get(note + 1), Some(&nearest), "{term}:\n{out}");
    }
}

/// The `k.rs` of spec 152's `--around` trees: the struct `K` whose one method is `k.rs::K::keep`.
#[cfg(feature = "symbols")]
const K_RS: &str = "struct K {}\nimpl K { fn keep(&self) {} }\n";

/// A project with an event log whose committed tree holds `files`, each (root-relative path,
/// text): the tree a spec 152 `--around` face walks.
#[cfg(feature = "symbols")]
fn around_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = temp_project();
    common::cli::init_event_log(dir.path());
    common::fixtures::write_files(dir.path(), files);
    common::fixtures::commit_tree(dir.path());
    dir
}

/// The `candidates` a `rigger_graph` answer lists for `cands`, each (id, file), in their order.
#[cfg(feature = "symbols")]
fn candidates_json(cands: &[(&str, &str)]) -> serde_json::Value {
    (cands.iter())
        .map(|(id, file)| serde_json::json!({"id": id, "file": file}))
        .collect()
}

/// The `rigger_graph` tool's `verb` answer of `term` over `mcp`, under the tests filter `tests`
/// when given and walking `depth` hops when given, else the tool's defaults.
#[cfg(feature = "symbols")]
fn graph_verb(
    mcp: &mut common::mcp::McpSession,
    verb: &str,
    term: &str,
    tests: Option<&str>,
    depth: Option<u64>,
) -> serde_json::Value {
    let mut args = serde_json::json!({});
    args[verb] = serde_json::json!(term);
    if let Some(d) = depth {
        args["depth"] = serde_json::json!(d);
    }
    if let Some(t) = tests {
        args["tests"] = serde_json::json!(t);
    }
    mcp.graph_tool(args)
}

/// Spec 152's NO SITE probe over `rows`, each (the term, the lines `rigger graph --around` prints
/// under its label, the `rigger_graph` tool's `around` answer but for its label): in `root` the
/// CLI's around of each term prints those lines under its label, and an MCP client's around of it
/// answers that tool answer under the same label.
#[cfg(feature = "symbols")]
fn assert_around_answers(root: &std::path::Path, rows: Vec<(&str, Vec<&str>, serde_json::Value)>) {
    let mut mcp = common::mcp::McpSession::start(root);
    for (term, under_label, mut tool) in rows {
        let out = common::cli::run_rigger_ok(root, &["graph", "--around", term]);
        let (label, rest) = common::cli::label_and_answer(&out);
        tool["label"] = serde_json::json!(label);
        assert_eq!(
            (
                rest.lines().collect::<Vec<_>>(),
                mcp.graph_tool(serde_json::json!({"around": term}))
            ),
            (under_label, tool),
            "{term}: around answers show's not-found under the label on both surfaces"
        );
    }
    mcp.finish_cleanly();
}

/// ONE face of `--around` (spec 152, A TERM WITH ONE SITE IS WALKED FROM IT): GIVEN a built tree
/// whose one definition named `keep` is the method `k.rs::K::keep`, WHEN the operator runs `rigger
/// graph --around keep --depth 0` and an MCP client calls `rigger_graph` with `around` `keep` at
/// depth 0, THEN both walk from that definition: the CLI's header names `k.rs::K::keep` above that
/// node's line alone, and the tool answers `status` `one`, `seed` `k.rs::K::keep` and that one node.
#[cfg(feature = "symbols")]
#[test]
fn graph_around_a_term_with_one_site_walks_from_it() {
    let dir = around_project(&[("k.rs", K_RS)]);
    let root = dir.path();
    let (out, err, ok) = run_around(root, "keep", 0);
    let mut mcp = common::mcp::McpSession::start(root);
    let answer = mcp.graph_tool(serde_json::json!({"around": "keep", "depth": 0}));
    mcp.finish_cleanly();

    assert!(ok, "stderr: {err}");
    assert_eq!(
        out.lines().collect::<Vec<_>>(),
        [
            "subgraph around \"k.rs::K::keep\" (depth 0):",
            "  node k.rs::K::keep            code-entity",
        ],
        "the CLI walks the one definition `keep` names"
    );
    assert_eq!(
        (
            &answer["status"],
            &answer["seed"],
            common::mcp::node_ids(&answer)
        ),
        (
            &serde_json::json!("one"),
            &serde_json::json!("k.rs::K::keep"),
            vec!["k.rs::K::keep"]
        ),
        "the tool walks the one definition `keep` names; answer: {answer}"
    );
}

/// MANY face of `--around` (spec 152, A TERM WITH MANY SITES ANSWERS SHOW'S CANDIDATES): GIVEN a
/// built tree whose two definitions named `keep` are the function `j.rs::keep` and the method
/// `k.rs::K::keep`, WHEN the operator runs `rigger graph --around keep` and an MCP client calls
/// `rigger_graph` with `around` `keep`, THEN neither walks: the CLI prints under the label the
/// candidates show lists, under `around`, and nothing else, and the tool answers `status` `many`,
/// the candidates its `show` of `keep` answers and empty `nodes` and `edges`.
#[cfg(feature = "symbols")]
#[test]
fn graph_around_a_term_with_many_sites_answers_its_candidates() {
    let dir = around_project(&[("k.rs", K_RS), ("j.rs", "fn keep() {}\n")]);
    let root = dir.path();
    let out = common::cli::graph_ok(root, &["graph", "--around", "keep"]);
    let mut mcp = common::mcp::McpSession::start(root);
    let around = mcp.graph_tool(serde_json::json!({"around": "keep"}));
    let show = mcp.graph_tool(serde_json::json!({"show": "keep"}));
    mcp.finish_cleanly();

    let cands = [("j.rs::keep", "j.rs"), ("k.rs::K::keep", "k.rs")];
    assert_eq!(
        out,
        common::cli::ambiguous_answer("around", "keep", &cands),
        "the CLI lists the two definitions `keep` names and walks nothing"
    );
    assert_eq!(
        show["candidates"],
        candidates_json(&cands),
        "fixture sanity: the tool's show lists both definitions; show: {show}"
    );
    assert_eq!(
        (
            &around["status"],
            &around["candidates"],
            &around["nodes"],
            &around["edges"]
        ),
        (
            &serde_json::json!("many"),
            &show["candidates"],
            &serde_json::json!([]),
            &serde_json::json!([])
        ),
        "the tool answers show's candidates and walks nothing; answer: {around}"
    );
}

/// MANY face of `--around` beside a hidden test (spec 152, A TERM WITH MANY SITES ANSWERS SHOW'S
/// CANDIDATES): GIVEN a built tree whose product definitions named `keep` are `a.rs::keep` and
/// `b.rs::keep` and whose test `tests/t.rs::keep` shares the name, WHEN the operator runs `rigger
/// graph --around keep` and `--show keep`, and an MCP client calls `rigger_graph` with `around` and
/// `show` of `keep`, under the default tests filter and under `include`, THEN around answers what
/// show answers under the same label: by default the line under the label counts the one hidden
/// test above the two product candidates, under `include` nothing is counted and the test is a
/// third candidate, and the tool's around is its show plus empty `nodes` and `edges`.
#[cfg(feature = "symbols")]
#[test]
fn graph_around_a_term_with_many_sites_counts_the_tests_show_hides() {
    let dir = around_project(&[
        ("a.rs", "fn keep() {}\n"),
        ("b.rs", "fn keep() {}\n"),
        ("tests/t.rs", "#[test]\nfn keep() {}\n"),
    ]);
    let root = dir.path();
    let products = [("a.rs::keep", "a.rs"), ("b.rs::keep", "b.rs")];
    let with_test = [products[0], products[1], ("tests/t.rs::keep", "tests/t.rs")];
    // (the tests filter, the test hits it hides, the candidates it lists)
    let cases = [
        (None, 1, &products[..]),
        (Some("include"), 0, &with_test[..]),
    ];
    let mut mcp = common::mcp::McpSession::start(root);
    for (tests, hidden, cands) in cases {
        let filter = tests.map_or(Vec::new(), |t| vec!["--tests", t]);
        let [around_out, show_out] = ["around", "show"].map(|verb| {
            let flag = format!("--{verb}");
            let args = [&["graph", flag.as_str(), "keep"][..], &filter[..]].concat();
            common::cli::run_rigger_ok(root, &args)
        });
        let label = common::cli::label_and_answer(&show_out).0.to_string();
        let counted =
            rigger::code_view::tests_hidden_line(hidden).map_or(String::new(), |l| l + "\n");
        assert_eq!(
            [around_out, show_out],
            ["around", "show"].map(|verb| format!(
                "{label}\n{counted}{}",
                common::cli::ambiguous_answer(verb, "keep", cands)
            )),
            "{tests:?}: around prints show's label, hidden-tests line and candidates, under `around`"
        );
        let [around, show] =
            ["around", "show"].map(|verb| graph_verb(&mut mcp, verb, "keep", tests, None));
        let mut walked_nothing = show.clone();
        walked_nothing["nodes"] = serde_json::json!([]);
        walked_nothing["edges"] = serde_json::json!([]);
        assert_eq!(
            (
                &show["status"],
                &show["candidates"],
                &show["tests_hidden"],
                &around
            ),
            (
                &serde_json::json!("many"),
                &candidates_json(cands),
                &serde_json::json!(hidden),
                &walked_nothing
            ),
            "{tests:?}: the tool's around is its show plus empty nodes and edges; show: {show}"
        );
    }
    mcp.finish_cleanly();
}

/// NONE face of `--around` (spec 152, A TERM WITH NO SITE ANSWERS SHOW'S NOT-FOUND): GIVEN a built
/// tree holding the function `a.rs::alpha` and the test `tests/t.rs::only_tested`, WHEN the
/// operator runs `rigger graph --around` on the misspelling `alpga` and on `only_tested`, and an
/// MCP client calls `rigger_graph` with `around` of each, THEN neither walk holds a node and both
/// surfaces answer show's not-found: under the label the CLI prints the not-found line and the
/// name `alpga` is nearest to, or for the hidden test the hidden-tests line alone, and the tool
/// answers `status` `none` with `nearest` for `alpga` and `tests_hidden` 1 with no `nearest` for
/// `only_tested`, each with empty `nodes` and `edges`.
#[cfg(feature = "symbols")]
#[test]
fn graph_around_a_term_with_no_site_answers_not_found() {
    let dir = around_project(&[
        ("a.rs", "fn alpha() {}\n"),
        ("tests/t.rs", "#[test]\nfn only_tested() {}\n"),
    ]);
    let hidden = rigger::code_view::tests_hidden_line(1).unwrap();
    // (the term, the lines under the label, the tool's answer but for its label)
    let cases = vec![
        (
            "alpga",
            vec![
                "around \"alpga\": no such entity in the graph (has it been built? try `rigger graph build`)",
                "  nearest: a.rs::alpha",
            ],
            serde_json::json!({
                "status": "none",
                "tests_hidden": 0,
                "nearest": ["a.rs::alpha"],
                "nodes": [],
                "edges": [],
            }),
        ),
        (
            "only_tested",
            vec![hidden.as_str()],
            serde_json::json!({"status": "none", "tests_hidden": 1, "nodes": [], "edges": []}),
        ),
    ];
    assert_around_answers(dir.path(), cases);
}

/// NONE face of `--around` an alias (spec 152, AN EMPTY WALK): GIVEN a built tree holding the
/// function `b.rs::beta` and the test `tests/u.rs::proven`, whose graph aliases `betx` to `gone.rs`,
/// an id no node holds, and `was_proven` to the test's id, WHEN the operator runs `rigger graph
/// --around` on each alias and an MCP client calls `rigger_graph` with `around` of each, THEN
/// neither walk holds a node and both surfaces answer show's not-found, counting the hidden tests
/// the alias's id names and naming the alias as typed: `was_proven` answers the hidden-tests line
/// alone and `tests_hidden` 1, and `betx` the not-found line quoting `betx` and the name `betx`,
/// not `gone.rs`, is nearest to.
#[cfg(feature = "symbols")]
#[test]
fn graph_around_an_alias_with_no_site_counts_its_ids_hidden_tests_and_names_the_alias() {
    let dir = around_project(&[
        ("b.rs", "fn beta() {}\n"),
        ("tests/u.rs", "#[test]\nfn proven() {}\n"),
    ]);
    let root = dir.path();
    drop(common::cli::open_graph(root));
    let hidden = rigger::code_view::tests_hidden_line(1).unwrap();
    // (the alias, its canonical id, the lines under the label, the tool's answer but for its label)
    let cases = [
        (
            "betx",
            "gone.rs",
            vec![
                "around \"betx\": no such entity in the graph (has it been built? try `rigger graph build`)",
                "  nearest: b.rs::beta",
            ],
            serde_json::json!({
                "status": "none",
                "tests_hidden": 0,
                "nearest": ["b.rs::beta"],
                "nodes": [],
                "edges": [],
            }),
        ),
        (
            "was_proven",
            "tests/u.rs::proven",
            vec![hidden.as_str()],
            serde_json::json!({"status": "none", "tests_hidden": 1, "nodes": [], "edges": []}),
        ),
    ];
    for (alias, canonical, ..) in &cases {
        common::cli::define_alias(root, alias, canonical);
    }
    let rows = (cases.into_iter())
        .map(|(alias, _, under_label, tool)| (alias, under_label, tool))
        .collect();
    assert_around_answers(root, rows);
}

/// QUALIFIED face (spec 161, A QUALIFIED TERM LOCATES WHAT ITS QUALIFIER KEEPS): GIVEN the built
/// tree `QUALIFIED`, WHEN an MCP client calls `rigger_graph` with `show` of each term below, and
/// with `around` of it at depth 0, under each tests filter, THEN show answers that status, that
/// site id or those candidates and that count of hidden tests, and around answers that status
/// with that seed or those candidates: a term the first three steps answer nothing for answers the
/// definitions its qualifier keeps, one decision over every definition each read filters, and a
/// test implementation (`impl Tr for U`, `impl Tr for V`) keeps no product definition for its
/// qualifier.
#[cfg(feature = "symbols")]
#[test]
fn a_qualified_term_answers_what_its_qualifier_keeps_under_every_filter() {
    let dir = around_project(common::fixtures::QUALIFIED);
    let root = dir.path();
    let (q, r, t) = (
        "q.rs::R<'q>::new",
        "r.rs::R<'r>::new",
        "tests/t.rs::R<'t>::new",
    );
    let (ts, ss, tr) = ("tests/t.rs::S::new", "s.rs::S<'s>::new", "r.rs::Tr::m");
    let um = "tests/t.rs::<U as Tr>::m";
    let (default, include, only) = (None, Some("include"), Some("only"));
    // (the term, the filters, the status, the site or the candidates, the hidden tests)
    type Row<'a> = (&'a str, &'a [Option<&'a str>], &'a str, &'a [&'a str], u64);
    let cases: [Row; 12] = [
        ("R::new", &[default], "many", &[q, r], 1),
        ("R::new", &[include], "many", &[q, r, t], 0),
        ("R::new", &[only], "one", &[t], 0),
        ("S::new", &[default], "none", &[], 1),
        ("S::new", &[include, only], "one", &[ts], 0),
        ("S<'s>::new", &[default, include], "one", &[ss], 0),
        ("S<'s>::new", &[only], "none", &[], 0),
        ("Tr::m", &[default, include], "one", &[tr], 0),
        ("Tr::m", &[only], "none", &[], 0),
        ("U::m", &[default], "none", &[], 1),
        ("U::m", &[include, only], "one", &[um], 0),
        ("V::m", &[default, include, only], "none", &[], 0),
    ];
    let rows = (cases.iter()).flat_map(|(term, filters, status, ids, hidden)| {
        (filters.iter()).map(move |tests| (*term, *tests, *status, *ids, *hidden))
    });
    let mut mcp = common::mcp::McpSession::start(root);
    let (mut got, mut want) = (Vec::new(), Vec::new());
    for (term, tests, status, ids, hidden) in rows {
        let [show, around] = ["show", "around"]
            .map(|verb| graph_verb(&mut mcp, verb, term, tests, (verb == "around").then_some(0)));
        let (site, candidates) = match status {
            "one" => (serde_json::json!(ids[0]), serde_json::Value::Null),
            "many" => {
                let cands: Vec<(&str, &str)> = (ids.iter())
                    .map(|id| (*id, id.split("::").next().expect("a file")))
                    .collect();
                (serde_json::Value::Null, candidates_json(&cands))
            }
            _ => (serde_json::Value::Null, serde_json::Value::Null),
        };
        got.push(serde_json::json!({
            "term": term, "tests": tests,
            "show": {"status": show["status"], "site": show["site"]["id"],
                     "candidates": show["candidates"], "tests_hidden": show["tests_hidden"]},
            "around": {"status": around["status"], "seed": around["seed"],
                       "candidates": around["candidates"]},
        }));
        want.push(serde_json::json!({
            "term": term, "tests": tests,
            "show": {"status": status, "site": site, "candidates": candidates,
                     "tests_hidden": hidden},
            "around": {"status": status, "seed": site, "candidates": candidates},
        }));
    }
    mcp.finish_cleanly();
    assert_eq!(got, want, "each term answers what its qualifier keeps");
}

/// DEGRADE face at a stored definition: GIVEN a `graph.db` whose record half holds a named code
/// entity with a line - as a file folded under a fold rule before the records-only one does until
/// `rigger setup` rebuilds it, and which every graph read serves as it stands - and the committed
/// file it names, WHEN the operator runs `rigger graph --show` on it, THEN a light-lane build, which
/// links no grammar, prints the missing-grammar note and no body, and a `symbols` build prints the
/// definition's body. Lane-independent: the rows are written straight into the store the binary
/// reads.
#[test]
fn graph_show_a_stored_definition_prints_its_body_or_without_a_grammar_the_note_saying_so() {
    let dir = temp_project();
    let root = dir.path();
    std::fs::write(root.join("a.rs"), "fn alpha() {}\n").unwrap();
    common::fixtures::commit_tree(root);
    let stored = node_with_attrs(
        "a.rs::alpha",
        KIND_CODE_ENTITY,
        &[("name", "alpha"), ("kind", "function"), ("line", "1")],
    );
    drop(planted_graph(
        root,
        &rigger::contextgraph::Graph {
            nodes: vec![stored],
            edges: Vec::new(),
        },
    ));
    let (out, err, ok) = run_rigger(root, &["graph", "--show", "a.rs::alpha"]);
    assert!(
        ok,
        "--show on a stored definition exits SUCCESS; stderr: {err}"
    );
    let body = out.contains("     1 | fn alpha() {}");
    let grammar_note = out.contains("the body extent needs the code-extraction grammar");
    assert_eq!(
        (body, grammar_note),
        (cfg!(feature = "symbols"), !cfg!(feature = "symbols")),
        "a symbols build prints the body, a light-lane build only the missing-grammar note; got:\n{out}"
    );
}

/// NO STORE face: a project set up before any run exists (a `.rigger/` but no event log) is not an
/// error either - both graph verbs answer from the project's own `.rigger/`, print show's
/// not-found note and EXIT SUCCESS, never a "no rigger store found" refusal.
#[test]
fn graph_show_and_around_with_no_store_print_the_not_found_note() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);

    let (out, err, ok) = run_rigger(root, &["graph", "--show", "alpha"]);
    assert!(ok, "--show with no store exits SUCCESS; stderr: {err}");
    assert!(
        out.contains("no such entity") && out.contains("rigger graph build"),
        "--show with no store prints the not-found note naming `rigger graph build`; got:\n{out}"
    );
    let (out, err, ok) = run_rigger(root, &["graph", "--around", "a.rs"]);
    assert!(ok, "--around with no store exits SUCCESS; stderr: {err}");
    assert!(
        out.contains("no such entity") && out.contains("rigger graph build"),
        "--around with no store prints show's not-found note naming `rigger graph build`; got:\n{out}"
    );
}

/// MEMBERS face (spec 119, THE MEMBER RULE) at the operator's `--around`: GIVEN a `graph.db`
/// holding [`member_graph`]'s nodes and no edge, so no `CONTAINS` reaches any node, WHEN the
/// operator runs `rigger graph --around` on a file, THEN depth 0 prints the file alone and depth 1
/// adds its nested method and its file-mate, never the placeholder, the bare parent or the
/// `artifact` its id range holds; on the nested method depth 1 prints its file and depth 2 its
/// file-mate too; and the placeholder, the bare parent and the artifact reach no file at depth 2,
/// nor a member whose file the store holds no node for at depth 1, while that file's path, which
/// no node holds and so resolves to nothing, seeds the walk as typed and reaches the member at
/// depth 1 (spec 117), where the `rigger_graph` tool's `around` answers `status` `one` and that
/// path as its `seed` (spec 152). Lane-independent: the rows are written straight into the store
/// the binary reads.
#[test]
fn graph_around_a_file_lists_its_members_and_a_member_its_file_with_no_contains() {
    let dir = temp_project();
    let root = dir.path();
    drop(planted_graph(root, &member_graph()));
    let printed = |seed: &str, depth: i64, nodes: &[(&str, &str)]| {
        let mut out = format!("subgraph around {seed:?} (depth {depth}):\n");
        for (id, kind) in nodes {
            out.push_str(&format!("  node {id:<24} {kind}\n"));
        }
        out
    };
    let (file, make) = (file_half(NESTED_METHOD), file_half(MAKE_TARGET));
    let (as_file, as_entity) = ((file, KIND_FILE), (NESTED_METHOD, KIND_CODE_ENTITY));
    let mate = (FILE_MATE, KIND_CODE_ENTITY);
    for (seed, depth, nodes) in [
        (file, 0, vec![as_file]),
        (file, 1, vec![as_file, as_entity, mate]),
        (NESTED_METHOD, 0, vec![as_entity]),
        (NESTED_METHOD, 1, vec![as_file, as_entity]),
        (NESTED_METHOD, 2, vec![as_file, as_entity, mate]),
        (
            make,
            1,
            vec![(make, KIND_FILE), (MAKE_TARGET, KIND_CODE_ENTITY)],
        ),
        (
            LEAF_PLACEHOLDER,
            2,
            vec![(LEAF_PLACEHOLDER, KIND_CODE_ENTITY)],
        ),
        (BARE_PARENT, 2, vec![(BARE_PARENT, KIND_CODE_ENTITY)]),
        (RANGE_ARTIFACT, 2, vec![(RANGE_ARTIFACT, KIND_ARTIFACT)]),
        (
            FILELESS_MEMBER,
            1,
            vec![(FILELESS_MEMBER, KIND_CODE_ENTITY)],
        ),
        (
            file_half(FILELESS_MEMBER),
            1,
            vec![(FILELESS_MEMBER, KIND_CODE_ENTITY)],
        ),
    ] {
        assert_eq!(
            run_around(root, seed, depth).0,
            printed(seed, depth, &nodes),
            "--around {seed} at depth {depth}"
        );
    }
    common::cli::init_event_log(root);
    let mut mcp = common::mcp::McpSession::start(root);
    let tool = mcp.around_answer(file_half(FILELESS_MEMBER));
    mcp.finish_cleanly();
    assert_eq!(
        (&tool["status"], &tool["seed"], common::mcp::node_ids(&tool)),
        (
            &serde_json::json!("one"),
            &serde_json::json!(file_half(FILELESS_MEMBER)),
            vec![FILELESS_MEMBER]
        ),
        "the tool walks the path no node holds as typed and names it as its seed; answer: {tool}"
    );
}

/// ARG EDGE: `graph` with neither `--around` nor `--show` is a usage error whose message names
/// BOTH selectors (the show flag joined the existing structural one). Guards the changed guard in
/// `cmd_graph` through the real CLI. Lane-independent.
#[test]
fn graph_requires_around_or_show() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);

    let (_out, err, ok) = run_rigger(root, &["graph"]);
    assert!(
        !ok,
        "`graph` with no selector must fail; it printed nothing to stderr? err: {err:?}"
    );
    assert!(
        err.contains("--around") && err.contains("--show"),
        "the usage error names BOTH selectors (--around and --show); got stderr:\n{err}"
    );
}

/// EXTENT face: a definition's body is bounded by its OWN extent - the grammar's tree-sitter node
/// boundary - so it ends on the definition's own last line and never bleeds into a following item or
/// its preamble (a blank line then the successor's doc comment). Under the symbols authority the
/// extent is the whole `function_item` node, whose range does not include a following sibling's
/// leading comment. Gated to the `symbols` lane (the light lane shows no body).
#[cfg(feature = "symbols")]
#[test]
fn graph_show_bounds_body_at_the_definitions_own_extent() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);

    // c.rs: `one` (lines 1-3) then a blank + a doc comment (the separator that attaches to `two`),
    // then `two` at line 6. `one`'s tree-sitter node spans lines 1-3, so its body is 1-3; the
    // trailing blank (4) and doc comment (5) belong to `two`, not `one`.
    std::fs::write(
        root.join("c.rs"),
        "fn one() {\n\
         \x20\x20\x20\x20let body_of_one = 1;\n\
         }\n\
         \n\
         // doc for the next item\n\
         fn two() {\n\
         \x20\x20\x20\x20let body_of_two = 2;\n\
         }\n",
    )
    .unwrap();
    common::fixtures::commit_tree(root);
    let (out, err, ok) = run_rigger(root, &["graph", "--show", "one"]);
    assert!(ok, "graph --show one must succeed; stderr: {err}");
    // The definition's own body is shown, line-numbered from its recorded line.
    assert!(
        out.lines().any(|l| l.contains("fn one") && l.contains('1')),
        "the definition body starts at its recorded line 1; got:\n{out}"
    );
    assert!(
        out.contains("body_of_one"),
        "the definition's own body line is shown; got:\n{out}"
    );
    // The extent stops at one's own closing brace: none of `two`'s lines appear.
    assert!(
        !out.contains("fn two") && !out.contains("body_of_two"),
        "the body is bounded by the definition's own extent (never bleeds into `two`); got:\n{out}"
    );
    // The trailing separator (blank + the following item's doc comment) is not part of one's node.
    assert!(
        !out.contains("doc for the next item"),
        "the following item's preamble is not part of the body; got:\n{out}"
    );
    assert_eq!(
        body_line_count(&out),
        3,
        "the body is exactly one's own three lines (1-3); got:\n{out}"
    );
}

/// NESTED-DEFINITION face: a definition that CONTAINS a nested `fn`/item shows its FULL body past
/// that nested definition - never truncated to its signature. The graph records the next definition
/// BY LINE, which for a container is its nested child; bounding by that child would silently print
/// only the lines before it (just the signature when the child is on the very next line). The
/// symbols authority bounds the definition by the grammar's own node range, which SPANS the nested
/// child, so the child is part of the shown body and the extent stops at the definition's own end -
/// never bleeding into a following sibling. This is the criterion-1 OUTPUT truncation the round-1
/// defect exposed; here it is bounded through the shared multi-grammar authority. Gated to `symbols`.
#[cfg(feature = "symbols")]
#[test]
fn graph_show_shows_full_body_past_nested_definition() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);

    // outer.rs: `outer` (lines 1-6) CONTAINS a nested `helper` (lines 2-4) and calls it (line 5);
    // then a blank + doc-comment separator, then a top-level `sibling` at line 9. The graph records
    // outer@1, helper@2 (the next definition by line - nested inside outer, at its path
    // `outer::helper`), sibling@9. A
    // next-def-by-line bound would truncate outer's body to line 1 alone (`fn outer() {`) because
    // helper begins on line 2; the node-range extent spans outer's whole body through line 6.
    std::fs::write(
        root.join("outer.rs"),
        "fn outer() {\n\
         \x20\x20\x20\x20fn helper() {\n\
         \x20\x20\x20\x20\x20\x20\x20\x20let inner_body = 1;\n\
         \x20\x20\x20\x20}\n\
         \x20\x20\x20\x20let outer_body = helper();\n\
         }\n\
         \n\
         // doc for the sibling\n\
         fn sibling() {\n\
         \x20\x20\x20\x20let sibling_body = 2;\n\
         }\n",
    )
    .unwrap();
    // `--show outer`: the FULL body is shown, INCLUDING the nested `helper`, not truncated to the
    // `fn outer` signature line.
    common::fixtures::commit_tree(root);
    let (out, err, ok) = run_rigger(root, &["graph", "--show", "outer"]);
    assert!(ok, "graph --show outer must succeed; stderr: {err}");
    assert!(
        out.contains("fn outer"),
        "the outer definition's signature is shown; got:\n{out}"
    );
    assert!(
        out.contains("fn helper"),
        "the NESTED definition is part of the shown body, not truncated away; got:\n{out}"
    );
    assert!(
        out.contains("inner_body"),
        "the nested definition's own body line is shown inside outer; got:\n{out}"
    );
    assert!(
        out.contains("outer_body"),
        "outer's body AFTER the nested definition is shown (the extent spans past it); got:\n{out}"
    );
    // The extent stops at outer's own closing brace: the following sibling never bleeds in.
    assert!(
        !out.contains("fn sibling") && !out.contains("sibling_body"),
        "the body stops at outer's own closing brace (never bleeds into the sibling); got:\n{out}"
    );
    assert!(
        !out.contains("doc for the sibling"),
        "the following sibling's preamble is not part of outer's body; got:\n{out}"
    );

    // `--show helper`: the nested child shows its OWN body (lines 2-4), bounded by its own node -
    // it does NOT over-extend to outer's tail just because the next definition BY LINE (`sibling`)
    // lies far below.
    let (hout, herr, hok) = run_rigger(root, &["graph", "--show", "helper"]);
    assert!(hok, "graph --show helper must succeed; stderr: {herr}");
    assert!(
        hout.contains("fn helper") && hout.contains("inner_body"),
        "the nested definition shows its own body; got:\n{hout}"
    );
    assert!(
        !hout.contains("outer_body") && !hout.contains("sibling_body"),
        "the nested definition's extent is its own node, not the parent's tail; got:\n{hout}"
    );
}

/// SIGNATURE-BRACE face: a signature that itself carries a `{ }` - a struct-destructuring parameter
/// (`fn f(Point { x, y }: Point) {`) or an `= {}` default - must NOT early-close the body. A lexer
/// that counts the FIRST `{` on the signature line opens and immediately closes the extent ON the
/// signature, silently truncating the body to that one line. The symbols authority bounds by the
/// grammar's own node range, which spans the WHOLE function, so the full body is shown. This is the
/// exact round-2 reject (adv-u58c1-signature-brace-early-close) proven fixed through the real CLI.
/// Gated to `symbols`.
#[cfg(feature = "symbols")]
#[test]
fn graph_show_shows_full_body_of_a_destructuring_signature() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);

    // sig.rs: `config` (lines 1-4) destructures a `Point { x, y }` PARAMETER - a brace ON the
    // signature line - then a blank + a top-level `sibling` at line 6. A first-`{` lexer truncates
    // config's body to line 1 (`fn config(Point { x, y }: Point) -> u32 {`); the node-range extent
    // spans config's full body through line 4.
    std::fs::write(
        root.join("sig.rs"),
        "fn config(Point { x, y }: Point) -> u32 {\n\
         \x20\x20\x20\x20let sum = x + y;\n\
         \x20\x20\x20\x20sum\n\
         }\n\
         \n\
         fn sibling() {\n\
         \x20\x20\x20\x20let after = 1;\n\
         }\n",
    )
    .unwrap();
    common::fixtures::commit_tree(root);
    let (out, err, ok) = run_rigger(root, &["graph", "--show", "config"]);
    assert!(ok, "graph --show config must succeed; stderr: {err}");
    assert!(
        out.contains("fn config"),
        "the destructuring signature is shown; got:\n{out}"
    );
    // The body PAST the signature brace is shown - the exact line a first-`{` lexer would truncate.
    assert!(
        out.contains("let sum = x + y"),
        "the body past the signature's destructuring brace is shown, not signature-only; got:\n{out}"
    );
    assert_eq!(
        body_line_count(&out),
        4,
        "the FULL body (lines 1-4) is shown, never truncated to the signature line alone; got:\n{out}"
    );
    // The extent stops at config's own closing brace: the following sibling never bleeds in.
    assert!(
        !out.contains("fn sibling") && !out.contains("after"),
        "the body stops at config's own extent (never over-reads into the sibling); got:\n{out}"
    );
}

/// LEXICAL face: the extent counts only STRUCTURAL braces - a `}` inside a string literal, a line
/// comment, or a char literal does NOT close the body. A naive brace counter would stop at the first
/// such `}` and silently truncate the body to a fragment; the grammar knows the `}` is inside a
/// string / comment / char, so the extent spans the whole definition. Gated to `symbols`.
#[cfg(feature = "symbols")]
#[test]
fn graph_show_extent_ignores_braces_in_strings_comments_and_chars() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);

    // tricky.rs: `tricky` (lines 1-6) whose body carries a `}` inside a string (line 2), inside a
    // line comment (line 3), and as a `'}'` char literal (line 4) - each a false close a naive
    // counter would trip on - before its real closing brace at line 6, then a top-level `after`.
    std::fs::write(
        root.join("tricky.rs"),
        "fn tricky() {\n\
         \x20\x20\x20\x20let s = \"a } brace in a string\";\n\
         \x20\x20\x20\x20// a } brace in a comment\n\
         \x20\x20\x20\x20let c = '}';\n\
         \x20\x20\x20\x20let real_tail = 1;\n\
         }\n\
         \n\
         fn after() {}\n",
    )
    .unwrap();
    common::fixtures::commit_tree(root);
    let (out, err, ok) = run_rigger(root, &["graph", "--show", "tricky"]);
    assert!(ok, "graph --show tricky must succeed; stderr: {err}");
    // The body spans PAST every false-close `}` to the real closing brace at line 6.
    assert!(
        out.contains("real_tail"),
        "the body spans past the string/comment/char braces to its real tail; got:\n{out}"
    );
    assert!(
        out.contains("a } brace in a string") && out.contains("let c = '}';"),
        "the lines carrying the false-close braces are themselves shown; got:\n{out}"
    );
    // The extent stops at tricky's own closing brace and never bleeds into the sibling.
    assert!(
        !out.contains("fn after"),
        "the body stops at tricky's own closing brace (never bleeds into after); got:\n{out}"
    );
}

/// MULTI-GRAMMAR face (Python, a BRACELESS grammar): the extent authority is the grammar's own node
/// range, so a Python nested `def` inside an outer `def` is bounded by the block's DEDENT - the
/// outer's body spans past the nested child, and the nested child is bounded by its own block, not
/// the outer's tail. A Rust brace lexer finds no `{` and falls back to a next-def-by-line truncation
/// on this grammar; the shared symbols authority is correct. Proves the extent generalizes across
/// the grammars the graph ingests (adv-u58c1-multigrammar-mislex). Gated to `symbols`.
#[cfg(feature = "symbols")]
#[test]
fn graph_show_shows_full_body_of_a_python_nested_def() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);

    // nested.py: `outer` (lines 1-5) CONTAINS a nested `inner` (lines 2-3); the blocks are bounded
    // by indentation, not braces. The graph records outer@1, inner@2 at its path `outer::inner`.
    std::fs::write(
        root.join("nested.py"),
        "def outer(n):\n\
         \x20\x20\x20\x20def inner(k):\n\
         \x20\x20\x20\x20\x20\x20\x20\x20return k + 1\n\
         \x20\x20\x20\x20total = inner(n)\n\
         \x20\x20\x20\x20return total\n",
    )
    .unwrap();
    // `--show outer`: the FULL indented block is shown, INCLUDING the nested `inner`, then outer's
    // own body after it - never truncated at the nested child.
    common::fixtures::commit_tree(root);
    let (out, err, ok) = run_rigger(root, &["graph", "--show", "outer"]);
    assert!(
        ok,
        "graph --show outer (python) must succeed; stderr: {err}"
    );
    assert!(
        out.contains("def outer") && out.contains("def inner"),
        "the outer python def and its nested inner def are both shown; got:\n{out}"
    );
    assert!(
        out.contains("return total"),
        "outer's body AFTER the nested def is shown (the extent spans the whole block); got:\n{out}"
    );
    assert_eq!(
        body_line_count(&out),
        5,
        "the outer def spans its whole indented block (lines 1-5), not truncated at inner; got:\n{out}"
    );

    // `--show inner`: the nested def is bounded by its OWN block (lines 2-3), not the outer's tail.
    let (iout, ierr, iok) = run_rigger(root, &["graph", "--show", "inner"]);
    assert!(
        iok,
        "graph --show inner (python) must succeed; stderr: {ierr}"
    );
    assert!(
        iout.contains("def inner") && iout.contains("return k + 1"),
        "the nested python def shows its own block; got:\n{iout}"
    );
    assert!(
        !iout.contains("return total"),
        "the nested def's extent is its own block, not the outer's tail; got:\n{iout}"
    );
    assert_eq!(
        body_line_count(&iout),
        2,
        "the nested def spans exactly its own two lines (2-3); got:\n{iout}"
    );
}

/// MULTI-GRAMMAR face (JS, a single-quote-string body): a function body holding a single-quote
/// string that carries a lone `{` must NOT over-read into the NEXT function. A Rust brace lexer that
/// does not treat a single quote as a string delimiter counts that `{` as a body open and swallows
/// the following function (presenting an adjacent definition as this body - worse than truncation).
/// The grammar knows the quote is a string, so the extent stops at the function's own close. Proves
/// the extent generalizes to JS (adv-u58c1-multigrammar-mislex, the over-read case). Gated to
/// `symbols`.
#[cfg(feature = "symbols")]
#[test]
fn graph_show_does_not_overread_a_js_single_quote_brace_body() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);

    // widget.js: `open` (lines 1-4) whose body holds a `'{'` single-quote string (line 2), then a
    // separate `next` (lines 5-7). The graph records open@1, next@5.
    std::fs::write(
        root.join("widget.js"),
        "function open() {\n\
         \x20\x20\x20\x20const brace = '{';\n\
         \x20\x20\x20\x20return brace;\n\
         }\n\
         function next() {\n\
         \x20\x20\x20\x20return 2;\n\
         }\n",
    )
    .unwrap();
    common::fixtures::commit_tree(root);
    let (out, err, ok) = run_rigger(root, &["graph", "--show", "open"]);
    assert!(ok, "graph --show open (js) must succeed; stderr: {err}");
    assert!(
        out.contains("function open") && out.contains("const brace = '{'"),
        "open's body (including the single-quote brace line) is shown; got:\n{out}"
    );
    // The extent stops at open's own closing brace: the single-quote `{` never over-reads into next.
    assert!(
        !out.contains("function next") && !out.contains("return 2"),
        "the single-quote `{{` never over-reads the extent into the next function; got:\n{out}"
    );
    assert_eq!(
        body_line_count(&out),
        4,
        "open's body is exactly its own four lines (1-4), never swallowing next; got:\n{out}"
    );
}

/// CLAMP: a body longer than the max window (`SHOW_MAX_BODY_LINES`, 60) is bounded to that many
/// lines AND carries an explicit omitted-line note - the show surface never dumps an unbounded body,
/// even when the definition's OWN closing brace sits far past the cap, and a clamp is never read as
/// the whole definition. Guards the `window_cap` (`start + SHOW_MAX_BODY_LINES - 1`) and the clamp
/// note through the real CLI: it is the one bound that survives a definition whose extent would
/// otherwise run to end-of-file. (`SHOW_MAX_BODY_LINES` is a private binary const, so 60 is asserted
/// by value here.) Gated to `symbols` (the extent is grammar-derived).
#[cfg(feature = "symbols")]
#[test]
fn graph_show_clamps_body_to_the_max_window() {
    let dir = temp_project();
    let root = dir.path();
    seed_rigger_dir(root);

    // big.rs: `fn big` opens at line 1; 58 brace-free filler lines carry it well past the cap; a
    // distinctive token sits AT the 60th line (the cap) and the 61st (one past it); the definition's
    // own closing brace is line 62. The node-range extent is 62, but `window_cap` = 1 + 60 - 1 = 60
    // clamps the printed body to line 60 and the surface announces the omitted lines.
    let mut lines = vec!["fn big() {".to_string()];
    for n in 2..=59 {
        lines.push(format!("    let filler_{n} = {n};"));
    }
    lines.push("    let clamp_boundary_60 = 60;".to_string()); // line 60: the cap itself
    lines.push("    let beyond_clamp_61 = 61;".to_string()); // line 61: one line past the cap
    lines.push("}".to_string()); // line 62: the definition's real closing brace
    std::fs::write(root.join("big.rs"), format!("{}\n", lines.join("\n"))).unwrap();

    common::fixtures::commit_tree(root);
    let (out, err, ok) = run_rigger(root, &["graph", "--show", "big"]);
    assert!(ok, "graph --show big must succeed; stderr: {err}");
    // The line AT the cap is shown; the line just past it - and the real closing brace beyond it -
    // are not: the body is clamped, not run to the definition's own end.
    assert!(
        out.contains("clamp_boundary_60"),
        "the body extends up to the 60th line (the cap); got:\n{out}"
    );
    assert!(
        !out.contains("beyond_clamp_61"),
        "the body is clamped at the max window and never dumps past the 60-line cap; got:\n{out}"
    );
    assert_eq!(
        body_line_count(&out),
        60,
        "the printed body is clamped to exactly 60 lines (SHOW_MAX_BODY_LINES); got:\n{out}"
    );
    // The clamp is ANNOUNCED: an explicit note names the omitted lines through the extent's true end
    // (line 62), so a clamped body is never silently read as the whole definition.
    assert!(
        out.contains("clamped") && out.contains("62"),
        "a clamp carries an explicit omitted-line note through the extent's true end; got:\n{out}"
    );
}
