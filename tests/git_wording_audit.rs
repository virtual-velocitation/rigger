//! THE GIT WORDING AUDIT: the git interface (`crates/rigger-worktree-git/src/`) decides what a
//! commit, a merge or a cherry-pick did from git's state, never from a phrase git prints: a later
//! git words them differently, and a branch on the old words is then never taken. Each phrase
//! below, on a line of that crate's production code, fails the suite, naming file and line; a
//! `#[cfg(test)]` module and a comment line are not production code and are skipped.

use crate::common;
use crate::source_audit;
use source_audit::Finding;
use std::path::Path;

/// The production code of the git interface.
const GIT_INTERFACE: &str = "crates/rigger-worktree-git/src/";

/// The phrases git prints for the states the interface reads, in lower case: each is found
/// however a line spells its case.
const PHRASES: [&str; 6] = [
    "nothing to commit",
    "not possible to fast-forward",
    "would be overwritten by merge",
    "previous cherry-pick is now empty",
    "could not apply",
    "after resolving the conflicts",
];

/// The word git opens a conflict's line with, found only as git spells it: in lower case it is
/// this project's own word.
const CONFLICT_WORD: &str = "CONFLICT";

/// No file: every file of the interface is scanned.
const NO_HOME: &str = "";

const SHAPE: &str = "a phrase git prints, where the git interface reads git's state";

/// Every phrase of git's the interface's production code under `root` holds.
fn scan_tree(root: &Path) -> Vec<Finding> {
    let mut sources = common::repo::production_sources(root);
    sources.retain(|(rel, _)| rel.starts_with(GIT_INTERFACE));
    let mut findings = source_audit::literal_outside(&sources, NO_HOME, CONFLICT_WORD, SHAPE);
    for (_, text) in &mut sources {
        text.make_ascii_lowercase();
    }
    for phrase in PHRASES {
        findings.extend(source_audit::literal_outside(
            &sources, NO_HOME, phrase, SHAPE,
        ));
    }
    findings
}

#[test]
fn the_real_git_interface_holds_no_phrase_git_prints() {
    source_audit::assert_real_tree_clean(scan_tree, "the git wording audit", "phrases git prints");
}

#[cfg(test)]
mod tests {
    use super::*;

    use source_audit::none;

    /// A file of the git interface.
    const INTERFACE_FILE: &str = "crates/rigger-worktree-git/src/x.rs";

    /// The `(file, line)` of each finding a fixture tree holding `content` at `rel` yields.
    fn flagged(rel: &str, content: &str) -> Vec<(String, usize)> {
        source_audit::flagged_by(scan_tree, rel, content)
    }

    /// The source of a branch on `phrase`, on its second line.
    fn branch_on(phrase: &str) -> String {
        format!("fn f(out: &str) -> bool {{\n    out.contains(\"{phrase}\")\n}}\n")
    }

    // GIVEN a source file, WHEN the audit reads it, THEN it names each line of the interface's
    // production code that holds a phrase git prints, and nothing else.
    rigger::test_cases! {
        each_phrase_in_the_interface_is_named: for phrase in PHRASES.iter().chain([&CONFLICT_WORD]) {
            assert_eq!(
                flagged(INTERFACE_FILE, &branch_on(phrase)),
                [(INTERFACE_FILE.to_string(), 2)],
                "{phrase}"
            );
        };
        a_phrase_in_gits_own_case_is_named: assert_eq!(
            flagged(INTERFACE_FILE, &branch_on("Not possible to fast-forward")),
            [(INTERFACE_FILE.to_string(), 2)]
        );
        this_projects_own_word_for_a_conflict_is_never_named: assert_eq!(
            flagged(INTERFACE_FILE, "fn f() -> Outcome {\n    Outcome::Conflict\n}\n"),
            none()
        );
        a_phrase_outside_the_interface_is_never_named: assert_eq!(
            flagged("crates/c/src/lib.rs", &branch_on("nothing to commit")),
            none()
        );
        a_phrase_in_a_test_module_is_never_named: assert_eq!(
            flagged(
                INTERFACE_FILE,
                "#[cfg(test)]\nmod tests {\n    const OUT: &str = \"nothing to commit\";\n}\n"
            ),
            none()
        );
        a_phrase_on_a_comment_line_is_never_named: assert_eq!(
            flagged(INTERFACE_FILE, "// a tree with nothing to commit\nfn f() {}\n"),
            none()
        );
    }
}
