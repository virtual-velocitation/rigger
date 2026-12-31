//! Spec 214 - rigger has one build: the switch over the code-graph parser is gone.
//!
//! GIVEN the committed manifests and sources, WHEN any build that is not the pure `core` one is
//! resolved, THEN the parser is in it: no manifest declares the `symbols` feature, no line of code
//! names it, and the parser's crates are dependencies no feature switches. The browser build of
//! the console's core resolves none of them, and the `core` build compiles no code that names
//! them.

use crate::common;

use std::collections::BTreeSet;

use common::repo::{
    cargo_tree, files_under, line_above, repo_root, repo_text, rs_sources_under,
    table_declares_key, table_lines, STORE_GATE,
};

use crate::retired_feature;
use retired_feature::assert_no_line_gates_on;

/// The retired feature's name.
const FEATURE: &str = "symbols";

/// The manifest of the member that owns the parser.
const GROUNDER_MANIFEST: &str = "crates/rigger-grounder/Cargo.toml";

/// The table a dependency the browser build never compiles is declared in.
const NATIVE_DEPENDENCIES: &str = "target.'cfg(not(target_arch = \"wasm32\"))'.dependencies";

/// The parser's crates, sorted: the tree-sitter runtime and one grammar per shipped language
/// family.
const PARSER_CRATES: [&str; 7] = [
    "tree-sitter",
    "tree-sitter-c-sharp",
    "tree-sitter-go",
    "tree-sitter-javascript",
    "tree-sitter-python",
    "tree-sitter-rust",
    "tree-sitter-typescript",
];

/// Every workspace manifest, the root's first.
fn manifests() -> impl Iterator<Item = String> {
    std::iter::once("Cargo.toml".to_string())
        .chain(files_under(&repo_root(), &["crates"]))
        .filter(|rel| rel.ends_with("Cargo.toml"))
}

/// No workspace manifest declares the feature, and no feature's value forwards to it.
#[test]
fn no_manifest_declares_the_symbols_feature() {
    let declaring: Vec<String> = manifests()
        .filter(|rel| {
            let manifest = repo_text(rel);
            let values = table_lines(&manifest, "features")
                .into_iter()
                .filter(|line| !line.trim_start().starts_with('#'));
            table_declares_key(&manifest, "features", FEATURE)
                || values.into_iter().any(|line| {
                    line.contains(&format!("\"{FEATURE}\""))
                        || line.contains(&format!("/{FEATURE}\""))
                })
        })
        .collect();
    assert_eq!(declaring, Vec::<String>::new());
}

/// No line of any crate's code or tests, a comment or a quoted fixture included, spells a gate on
/// the feature.
#[test]
fn no_line_of_code_gates_on_the_symbols_feature() {
    assert_no_line_gates_on(
        &["src", "crates", "tests"],
        &[
            &format!("feature=\"{FEATURE}\""),
            &format!("feature=\\\"{FEATURE}\\\""),
        ],
        "the `symbols` cargo feature is retired (spec 214): the parser is in every build but the \
         pure `core` one, so nothing gates on it.",
    );
}

/// The parser's crates are unconditional native dependencies: declared in the table the browser
/// build never reads, with no `optional` a feature would have to switch on.
#[test]
fn the_parsers_crates_are_unconditional_native_dependencies() {
    let manifest = repo_text(GROUNDER_MANIFEST);
    let parser_lines = |header: &str| -> Vec<String> {
        let mut lines: Vec<String> = table_lines(&manifest, header)
            .into_iter()
            .filter(|line| line.starts_with("tree-sitter"))
            .collect();
        lines.sort();
        lines
    };
    let native = parser_lines(NATIVE_DEPENDENCIES);
    let names: Vec<&str> = (native.iter())
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert_eq!(names, PARSER_CRATES, "declared for every native target");
    assert_eq!(
        parser_lines("dependencies"),
        Vec::<String>::new(),
        "none is declared for the browser build"
    );
    assert!(
        native.iter().all(|line| !line.contains("optional")),
        "no feature switches one: {native:?}"
    );
}

/// What cargo resolves: the parser is in the default build and in the build that names neither
/// `store` nor `core`, and in no part of the browser build of the console's core.
#[test]
fn every_build_but_the_browsers_resolves_the_parser() {
    let rows: [(&str, &[&str], &[&str]); 3] = [
        ("the default build", &["-p", "rigger"], &PARSER_CRATES),
        (
            "the build with neither store nor core",
            &["-p", "rigger", "--no-default-features"],
            &PARSER_CRATES,
        ),
        (
            "the browser build of the console's core",
            &["-p", "console-core", "--target", "wasm32-unknown-unknown"],
            &[],
        ),
    ];
    for (build, args, parser) in rows {
        let out = cargo_tree(&[&["--offline", "--edges", "normal"], args].concat());
        assert!(
            out.status.success(),
            "cargo resolves {build}; stderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let tree = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut resolved: Vec<&str> = (tree.lines())
            .filter_map(|line| line.split_whitespace().next())
            .filter(|name| PARSER_CRATES.contains(name))
            .collect();
        resolved.sort_unstable();
        resolved.dedup();
        assert_eq!(resolved, parser, "the parser's crates in {build}");
    }
}

/// The `core` build leaves out all of rigger's code that needs the parser, and every other build
/// keeps it. A native `core` build links the parser's crates, so the compiler refuses no use of
/// them there: only the grounder's manifest declares them, and each of its modules that names
/// them is declared directly under the gate.
#[test]
fn every_module_that_names_the_parser_is_gated_out_of_the_core_build() {
    let declaring: Vec<String> = manifests()
        .filter(|rel| (repo_text(rel).lines()).any(|line| line.starts_with("tree-sitter")))
        .collect();
    assert_eq!(declaring, [GROUNDER_MANIFEST]);

    let src = "crates/rigger-grounder/src";
    let naming: BTreeSet<String> = rs_sources_under(&repo_root(), &[src])
        .into_iter()
        .filter(|(_, text)| text.contains("tree_sitter"))
        .map(|(rel, _)| {
            let inside = rel.trim_start_matches(src).trim_start_matches('/');
            let top = inside.split('/').next().unwrap_or(inside);
            top.trim_end_matches(".rs").to_string()
        })
        .collect();
    let gated: Vec<(&str, String)> = (naming.iter())
        .map(|module| {
            let declaration = format!("pub mod {module};");
            (
                module.as_str(),
                line_above(&format!("{src}/lib.rs"), &declaration),
            )
        })
        .collect();
    let under_the_gate = |module| (module, STORE_GATE.to_string());
    assert_eq!(gated, ["facts", "grounder"].map(under_the_gate));
}
