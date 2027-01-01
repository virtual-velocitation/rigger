//! Spec 214 - rigger has one build: the switch over the code-graph parser is gone.
//!
//! GIVEN the committed manifests, WHEN cargo resolves a build, THEN the parser's crates are in
//! every native one and in no part of the browser build of the console's core.

use crate::common;

use common::repo::cargo_tree;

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
            &[
                "-p",
                "rigger-console-wasm",
                "--target",
                "wasm32-unknown-unknown",
            ],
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
