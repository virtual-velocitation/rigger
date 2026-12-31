//! THE PRINCIPLE GATES ARE DEFINITION: the gates that hold every unit to the engineering
//! principles mechanically are declared in the workflow `rigger init --template <dir>` scaffolds
//! for a consumer project from the gate template set in that root matching its language, each
//! listed on the stages it guards. That scaffolded workflow, written beside a root `Cargo.toml`
//! from the Rust set this repository's root holds, is the one workflow this file reads, loaded
//! through the production parser
//! (`rigger::config_store::load`), so a gate that is merely mentioned in a comment, or declared
//! but never listed on a stage, fails.

use crate::common;
#[cfg(unix)]
use common::cli::{
    ambient_tools_bin, fake_claude_env, install_fake_claude, read_run_events, recorded_progress,
    run_payloads, run_rigger_envs, write_workflow_fixture, WorkflowFixture, RECORDING_WORKER_ARM,
    REVIEWLESS_GIT_UNIT_WORKFLOW,
};
use common::cli::{cargo_project, loaded_config, run_rigger};
#[cfg(unix)]
use common::fixtures::{commit_definitions, count_status_marker, temp_git_project_with_commit};
use common::fixtures::{
    container_labels_and_host_ports, with_kurrentdb_container, TEST_CONTAINER_LABEL,
};
#[cfg(unix)]
use common::git::git_ok;
use common::git::{
    build_unit_branch, commit_files, git_out, init_repo, unit_branch_repo, RunBranch,
};
use common::repo::{
    repo_root, run_gate_script, run_gate_script_exit, run_sh, sh_command, stub_path,
};
#[cfg(unix)]
use common::{shell_exit, shell_outcome};
#[cfg(unix)]
use rigger::failure::{FailureClass, Signal, Taxonomy};
use rigger::spawn::RUN_BRANCH_ENV;
#[cfg(unix)]
use std::collections::BTreeMap;
use std::ffi::OsStr;
#[cfg(unix)]
use std::ffi::OsString;
use std::path::Path;
#[cfg(unix)]
use std::process::Command;

/// A fixture project holding a root `Cargo.toml`, after `rigger init --template <this repository's
/// root>` ran in it.
fn rust_project_after_init() -> tempfile::TempDir {
    let dir = cargo_project();
    let template = repo_root();
    let (_out, err, ok) = run_rigger(
        dir.path(),
        &["init", "--template", template.to_str().unwrap()],
    );
    assert!(ok, "rigger init must succeed; stderr:\n{err}");
    dir
}

/// `rigger init` beside a root `Cargo.toml` writes the Rust gate template set's workflow: it loads
/// through `config_store::load`, declares exactly the Rust set's gates and lists them on the
/// implement and check-in stages in order - the one pin of the Rust set's gate ids and stage
/// lists - and the scaffolded personas carry every checklist line ([`PERSONA_CHECKLIST`]).
#[test]
fn a_scaffolded_rust_project_carries_the_rust_sets_gates_and_every_checklist_line() {
    let dir = rust_project_after_init();
    let cfg = loaded_config(dir.path());
    let wf = &cfg.workflow;
    assert_eq!(
        wf.gates.keys().map(String::as_str).collect::<Vec<_>>(),
        ["build", "fmt", "lint", "red-before-green", "test"],
        "the Rust set declares exactly its five gates"
    );
    assert_eq!(
        wf.stages["implement"].gates,
        ["fmt", "build", "test", "lint", "red-before-green"]
    );
    assert_eq!(wf.stages["checkin"].gates, ["fmt", "build", "test", "lint"]);
    let missing = missing_checklist_lines(dir.path(), PERSONA_CHECKLIST);
    assert!(
        missing.is_empty(),
        "the scaffolded .rigger/agents: {missing:#?}"
    );
}

/// `rigger init` beside a root `Cargo.toml` writes every path the Rust set's `files` lists, each
/// with the bytes of this repository's copy.
#[test]
fn init_writes_each_file_the_rust_set_lists() {
    let dir = rust_project_after_init();
    let listed = std::fs::read_to_string(repo_root().join("scaffold/rust/files")).unwrap();
    let paths: Vec<&str> = listed.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        paths,
        [".rigger/gates/red-before-green.sh"],
        "the Rust set lists its one script"
    );
    for path in paths {
        let shipped = std::fs::read(repo_root().join(path))
            .unwrap_or_else(|e| panic!("the shipped {path}: {e}"));
        let scaffolded = std::fs::read(dir.path().join(path))
            .unwrap_or_else(|e| panic!("rigger init must write {path}: {e}"));
        assert_eq!(
            scaffolded, shipped,
            "the consumer gets the same {path}, byte for byte"
        );
    }
}

/// The fixture's committed source file: one function and a trailing test module.
const LIB: &str = "pub fn f() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn f_is_one() {\n        assert_eq!(super::f(), 1);\n    }\n}\n";

/// The shipped red-before-green gate script run on `repo`'s unit branch against `rigger-run`.
/// Returns (passed, output).
fn run_red_before_green(repo: &Path) -> (bool, String) {
    run_gate_script(repo, "red-before-green.sh", &[], &[])
}

/// The `red-before-green` command the workflow `rigger init` scaffolds in a Rust fixture project,
/// run under `sh -c` from the project root as the gate runner runs it, on the unit branch that
/// `commits` build on [`LIB`]. Returns (passed, output) and each commit's short sha.
fn run_scaffolded_red_before_green(commits: &[(&str, &str, &str)]) -> (bool, String, Vec<String>) {
    let dir = rust_project_after_init();
    let cfg = loaded_config(dir.path());
    let command = &cfg.workflow.gates["red-before-green"].run;
    let shas = build_unit_branch(dir.path(), LIB, commits);
    let (passed, out) = run_sh(dir.path(), &["-c".as_ref(), command.as_ref()], &[]);
    (passed, out, shas)
}

/// The gate's verdict failed the commit at index `offender` of `commits` (short shas `shas`),
/// naming it as the first source commit no test commit precedes.
fn assert_fails_naming(
    (passed, out): (bool, String),
    shas: &[String],
    commits: &[(&str, &str, &str)],
    offender: usize,
) {
    assert!(!passed, "the gate passed a test-less source commit: {out}");
    assert!(
        out.contains("error[red-before-green]")
            && out.contains(&shas[offender])
            && out.contains(commits[offender].2),
        "the failure must name the offending commit: {out}"
    );
}

const LIB_WITH_G: &str = "pub fn f() -> u8 {\n    1\n}\n\npub fn g() -> u8 {\n    2\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn f_is_one() {\n        assert_eq!(super::f(), 1);\n    }\n}\n";

/// A fixture test file, committed on its own as the red half.
const TEST_FILE: &str = "#[test]\nfn g_is_two() {}\n";

/// A column-0 `#[cfg(test)]` on an import, heading a file: it opens no test module.
const TEST_IMPORT: &str = "#[cfg(test)]\nuse some::thing;\n\n";

/// A column-0 `#[cfg(test)]` on a module whose body lives in another file, heading a file: it
/// opens no test module in this one.
const TEST_MODULE_DECLARATION: &str = "#[cfg(test)]\nmod fixtures;\n\n";

/// `lib` with its test's assertion reworded: an edit inside the trailing test module.
fn with_an_edited_test(lib: &str) -> String {
    lib.replace(
        "assert_eq!(super::f(), 1);",
        "assert_eq!(super::f(), 1, \"f\");",
    )
}

/// The gate passes a unit branch that `commits` build on the fixture base `lib`.
fn red_before_green_passes(lib: &str, commits: &[(&str, &str, &str)]) {
    let (dir, _) = unit_branch_repo(lib, commits);
    let (passed, out) = run_red_before_green(dir.path());
    assert!(passed, "{out}");
}

/// The gate fails a unit branch that `commits` build on the fixture base `lib`, naming the
/// commit at index `offender` as the first source commit no test commit precedes.
fn red_before_green_fails_naming(lib: &str, commits: &[(&str, &str, &str)], offender: usize) {
    let (dir, shas) = unit_branch_repo(lib, commits);
    assert_fails_naming(run_red_before_green(dir.path()), &shas, commits, offender);
}

/// The shipped red-before-green gate script run with `args` on the unit branch whose first commit
/// is a source commit with no test, then a test commit and a source commit, with
/// `RIGGER_RUN_BRANCH` set to `value` and the run branch `branch` arranges: answers exactly
/// `expected`, its exit code and whole output, read with `{first}` as the first commit's short sha
/// and `{base}` as the run base's. The default `rigger-run` fails the first commit, so only a
/// script that reads the variable passes the row that names the branch at it.
fn red_before_green_reads_the_run_branch(
    branch: RunBranch,
    args: &[&str],
    value: &str,
    expected: (Option<i32>, String),
) {
    let (dir, shas) = unit_branch_repo(
        LIB,
        &[
            ("src/lib.rs", LIB_WITH_G, "green without red"),
            ("tests/g.rs", TEST_FILE, "red"),
            ("src/lib.rs", &with_an_edited_test(LIB_WITH_G), "green"),
        ],
    );
    branch.arrange(dir.path(), &shas[0]);
    let base = git_out(dir.path(), &["rev-parse", "--short", "rigger-run"]);
    assert_eq!(
        run_gate_script_exit(
            dir.path(),
            "red-before-green.sh",
            args,
            &[(RUN_BRANCH_ENV, value.as_ref())],
        ),
        (
            expected.0,
            expected
                .1
                .replace("{first}", &shas[0])
                .replace("{base}", &base)
        )
    );
}

/// The gate's exit code and whole output when it reads `rigger-run` and fails the first commit,
/// which no test commit precedes.
fn fails_the_first_commit() -> (Option<i32>, String) {
    (
        Some(1),
        "error[red-before-green]: {first} green without red is this unit's first source commit \
         and no test commit precedes it - commit the failing test first (red), then the code \
         that makes it pass (green); rebuild the branch with `git reset --soft {base}` and two \
         commits in that order\n"
            .to_string(),
    )
}

/// The gate's exit code and whole output when `RIGGER_RUN_BRANCH` is `value`, which names no
/// commit sharing a merge base with HEAD.
fn refuses_the_run_branch(value: &str) -> (Option<i32>, String) {
    (
        Some(1),
        format!(
            "error[red-before-green]: {RUN_BRANCH_ENV}='{value}' shares no merge base with HEAD \
             (it names no commit, or one sharing no history with HEAD), so there is no unit to \
             check; refusing\n"
        ),
    )
}

// GIVEN a unit branch whose first commit is a source commit with no test, WHEN the shipped
// red-before-green gate runs with RIGGER_RUN_BRANCH naming a branch at that commit, THEN the unit
// starts after it and the gate passes, an empty argument read as none; and a name the repository
// lacks, an orphan branch or a value git would read as an option, a help flag git answers with its
// usage on stdout included, exits 1 naming the variable and its value, never "nothing to check".
// A branch handed as the argument wins over the variable and runs as with none set: one at that
// commit passes, and one the repository lacks, a help flag git answers with its usage on stdout
// included, finds nothing to check. An empty variable is read as none, so the gate reads
// rigger-run and fails the first commit.
rigger::test_cases! {
    red_before_green_reads_the_run_branch_the_variable_names:
        red_before_green_reads_the_run_branch(
            RunBranch::AtFirstUnitCommit,
            &[],
            RunBranch::NAME,
            (Some(0), String::new()),
        );
    red_before_green_refuses_a_run_branch_the_repository_lacks:
        red_before_green_reads_the_run_branch(
            RunBranch::Missing,
            &[],
            RunBranch::NAME,
            refuses_the_run_branch(RunBranch::NAME),
        );
    red_before_green_refuses_an_orphan_run_branch:
        red_before_green_reads_the_run_branch(
            RunBranch::Orphan,
            &[],
            RunBranch::NAME,
            refuses_the_run_branch(RunBranch::NAME),
        );
    red_before_green_refuses_an_option_shaped_run_branch:
        red_before_green_reads_the_run_branch(
            RunBranch::Missing,
            &[],
            "--octopus",
            refuses_the_run_branch("--octopus"),
        );
    red_before_green_refuses_a_help_flag_run_branch:
        red_before_green_reads_the_run_branch(
            RunBranch::Missing,
            &[],
            "-h",
            refuses_the_run_branch("-h"),
        );
    red_before_green_reads_the_variable_past_an_empty_argument:
        red_before_green_reads_the_run_branch(
            RunBranch::AtFirstUnitCommit,
            &[""],
            RunBranch::NAME,
            (Some(0), String::new()),
        );
    red_before_green_reads_a_handed_run_branch_over_the_variable:
        red_before_green_reads_the_run_branch(
            RunBranch::AtFirstUnitCommit,
            &[RunBranch::NAME],
            "rigger-run",
            (Some(0), String::new()),
        );
    red_before_green_finds_nothing_to_check_on_a_handed_branch_the_repository_lacks:
        red_before_green_reads_the_run_branch(
            RunBranch::Missing,
            &[RunBranch::NAME],
            "rigger-run",
            (
                Some(0),
                format!(
                    "red-before-green: no merge base with {} or origin/main; nothing to check\n",
                    RunBranch::NAME
                ),
            ),
        );
    red_before_green_finds_nothing_to_check_on_a_handed_help_flag:
        red_before_green_reads_the_run_branch(
            RunBranch::Missing,
            &["-h"],
            "rigger-run",
            (
                Some(0),
                "red-before-green: no merge base with -h or origin/main; nothing to check\n"
                    .to_string(),
            ),
        );
    red_before_green_reads_rigger_run_under_an_empty_variable:
        red_before_green_reads_the_run_branch(
            RunBranch::AtFirstUnitCommit,
            &[],
            "",
            fails_the_first_commit(),
        );
}

/// The `sh` a fixture's gate script runs under, built with `envs` ([`sh_command`]), sets exactly
/// `RIGGER_RUN_BRANCH` to `expected`: `None` removes it from what the shell inherits, so a gate's
/// own `cargo test` cannot hand its run's branch to a fixture repository.
fn sh_sets_the_run_branch_to(envs: &[(&str, &OsStr)], expected: Option<&str>) {
    let sh = sh_command(Path::new("."), &[], envs);
    assert_eq!(
        sh.get_envs().collect::<Vec<_>>(),
        [(OsStr::new(RUN_BRANCH_ENV), expected.map(OsStr::new))]
    );
}

// GIVEN a row that sets no run branch, WHEN its gate script's shell is built, THEN the variable is
// removed from what it inherits; and a row that sets it hands the shell that value.
rigger::test_cases! {
    the_gate_shell_removes_an_inherited_run_branch: sh_sets_the_run_branch_to(&[], None);
    the_gate_shell_carries_the_run_branch_a_row_sets: sh_sets_the_run_branch_to(
        &[(RUN_BRANCH_ENV, RunBranch::NAME.as_ref())],
        Some(RunBranch::NAME),
    );
}

/// A source file holding one function and no test.
const MEMBER_LIB: &str = "pub fn g() -> u8 {\n    2\n}\n";

/// The scaffolded `red-before-green` command fails a test-less `src/` commit, naming it.
#[test]
fn the_scaffolded_red_before_green_command_fails_a_test_less_source_commit_naming_it() {
    let commits = [("src/lib.rs", LIB_WITH_G, "green without red")];
    let (passed, out, shas) = run_scaffolded_red_before_green(&commits);
    assert_fails_naming((passed, out), &shas, &commits, 0);
}

/// The scaffolded `red-before-green` command passes a branch whose test commit comes first.
#[test]
fn the_scaffolded_red_before_green_command_passes_a_test_commit_before_the_source_commit() {
    let (passed, out, _) = run_scaffolded_red_before_green(&[
        ("tests/g.rs", TEST_FILE, "red"),
        ("src/lib.rs", LIB_WITH_G, "green"),
    ]);
    assert!(passed, "{out}");
}

rigger::test_cases! {
    /// A test commit, then the source commit it drives.
    red_before_green_passes_a_test_commit_before_the_source_commit: red_before_green_passes(LIB, &[
        ("tests/g.rs", TEST_FILE, "red"),
        ("src/lib.rs", LIB_WITH_G, "green"),
    ]);
    /// One commit whose source change adds its own `#[test]`.
    red_before_green_passes_one_commit_that_carries_its_own_test: red_before_green_passes(LIB, &[(
        "src/lib.rs",
        &LIB_WITH_G.replace(
            "        assert_eq!(super::f(), 1);\n    }\n",
            "        assert_eq!(super::f(), 1);\n    }\n\n    #[test]\n    fn g_is_two() {\n        \
             assert_eq!(super::g(), 2);\n    }\n",
        ),
        "test and code together",
    )]);
    /// One commit whose source change also edits a test inside the trailing test module.
    red_before_green_counts_an_edit_inside_the_trailing_test_module_as_a_test:
        red_before_green_passes(LIB, &[(
            "src/lib.rs",
            &with_an_edited_test(LIB_WITH_G),
            "code with a changed test",
        )]);
    /// The same edit in a file whose first column-0 `#[cfg(test)]` gates an import: the test
    /// module still starts at the `#[cfg(test)]` that opens `mod tests`.
    red_before_green_counts_an_edit_inside_the_test_module_below_a_cfg_test_import:
        red_before_green_passes(&format!("{TEST_IMPORT}{LIB}"), &[(
            "src/lib.rs",
            &with_an_edited_test(&format!("{TEST_IMPORT}{LIB_WITH_G}")),
            "code with a changed test",
        )]);
    /// One commit whose code change adds a `#[test]` function outside any test module.
    red_before_green_counts_a_test_added_outside_any_test_module:
        red_before_green_passes(&format!("{TEST_IMPORT}{LIB}"), &[(
            "src/lib.rs",
            &format!(
                "{TEST_IMPORT}{}",
                LIB_WITH_G.replace(
                    "    2\n}\n",
                    "    2\n}\n\n#[test]\nfn g_is_two() {\n    assert_eq!(g(), 2);\n}\n",
                )
            ),
            "code with a test beside it",
        )]);
    /// One commit whose code change adds the file's first test module. Its async test carries
    /// no `#[test]`, so only the added module marks the commit as a test.
    red_before_green_counts_a_test_module_the_commit_adds:
        red_before_green_passes(&format!("{TEST_IMPORT}pub fn f() -> u8 {{\n    1\n}}\n"), &[(
            "src/lib.rs",
            &format!(
                "{TEST_IMPORT}{}",
                LIB_WITH_G.replace("#[test]\n    fn", "#[tokio::test]\n    async fn")
    /// A commit that changes only wording kept under `src/`: source is a Rust file, so a text one
    /// owes no test.
    red_before_green_passes_a_commit_that_changes_only_a_text_file_under_src:
        red_before_green_passes(LIB, &[(
            "src/instructions/rule.md",
            "a rule\n",
            "wording only",
        )]);
            ),
            "code with a new test module",
        )]);
    /// A branch that never touches source.
    red_before_green_passes_a_branch_with_no_source_commit: red_before_green_passes(LIB, &[(
        "docs/note.md",
        "a note\n",
        "docs only",
    )]);
    /// A source commit, then the test commit that should have preceded it.
    red_before_green_fails_a_source_commit_no_test_commit_precedes_naming_it:
        red_before_green_fails_naming(LIB, &[
            ("src/lib.rs", LIB_WITH_G, "green first"),
            ("tests/g.rs", TEST_FILE, "red after"),
        ], 0);
    /// A test-less code edit in a file whose first column-0 `#[cfg(test)]` gates an import: the
    /// edit sits below that line, yet outside the test module.
    red_before_green_fails_a_code_edit_below_a_cfg_test_import:
        red_before_green_fails_naming(&format!("{TEST_IMPORT}{LIB}"), &[(
            "src/lib.rs",
            &format!("{TEST_IMPORT}{LIB_WITH_G}"),
            "code below a test import",
        )], 0);
    /// The same edit below a column-0 `#[cfg(test)]` on a bodiless `mod fixtures;` declaration.
    red_before_green_fails_a_code_edit_below_a_cfg_test_module_declaration:
        red_before_green_fails_naming(&format!("{TEST_MODULE_DECLARATION}{LIB}"), &[(
            "src/lib.rs",
            &format!("{TEST_MODULE_DECLARATION}{LIB_WITH_G}"),
            "code below a test module declaration",
        )], 0);
    /// A test-less code edit that also adds a `#[cfg(test)]` import: an added `#[cfg(test)]`
    /// that opens no test module is not a test.
    red_before_green_fails_a_code_edit_that_adds_a_cfg_test_import:
        red_before_green_fails_naming(LIB, &[(
            "src/lib.rs",
            &format!("{TEST_IMPORT}{LIB_WITH_G}"),
            "code with a test import",
        )], 0);
    /// A test-less commit to a workspace member kept outside `crates/`: any file with a `src/`
    /// path component is source, whatever the layout.
    red_before_green_fails_a_test_less_commit_to_a_member_outside_crates:
        red_before_green_fails_naming(LIB, &[(
            "tools/x/src/lib.rs",
            MEMBER_LIB,
            "member code without a test",
        )], 0);
    /// A member's own test commit, then the member source it drives: a test under any `tests`
    /// directory counts, whatever the layout.
    red_before_green_passes_a_member_test_commit_before_the_member_source_commit:
        red_before_green_passes(LIB, &[
            ("tools/x/tests/g.rs", TEST_FILE, "member red"),
            ("tools/x/src/lib.rs", MEMBER_LIB, "member green"),
        ]);
    /// A test-less commit to a directory whose name only ends in `src`: source is a whole `src/`
    /// path component, so the branch touches no source.
    red_before_green_passes_a_commit_to_a_directory_whose_name_only_ends_in_src:
        red_before_green_passes(LIB, &[(
            "tools/xsrc/lib.rs",
            MEMBER_LIB,
            "not a source component",
        )]);
}

/// The workspace the `fmt` gate runs on, every file formatted: an edition 2021 root package whose
/// `src/lib.rs` declares `plain` the ordinary way and `hidden` inside `std::cfg_select!`, and an
/// edition 2024 member whose `src/lib.rs` declares `inner` inside `std::cfg_select!`.
const FMT_FIXTURE: &[(&str, &str)] = &[
    (
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\
         members = [\".\", \"member\"]\n",
    ),
    (
        "member/Cargo.toml",
        "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    ),
    (
        "src/lib.rs",
        "mod plain;\n\nstd::cfg_select! {\n    _ => {\n        mod hidden;\n    }\n}\n",
    ),
    ("src/plain.rs", "pub fn f() {}\n"),
    ("src/hidden.rs", "pub fn g() {}\n"),
    (
        "member/src/lib.rs",
        "std::cfg_select! {\n    _ => {\n        mod inner;\n    }\n}\n",
    ),
    ("member/src/inner.rs", "pub fn h() {}\n"),
];

/// An item rustfmt respaces.
const MISFORMATTED: &str = "const   A :u8=1;\n";

/// An import list in the order edition 2024's style sorts it, upper case first; the style of every
/// earlier edition sorts it the other way.
const IMPORTS_IN_2024_ORDER: &str = "use m::{B, a};\n";

/// The shipped fmt gate script run from a committed copy of [`FMT_FIXTURE`] with each
/// `(path, content)` of `changes` written over it. Returns (passed, output).
fn run_fmt_gate(changes: &[(&str, &str)]) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    commit_files(dir.path(), &[FMT_FIXTURE, changes].concat(), "fixture");
    run_gate_script(dir.path(), "fmt.sh", &[], &[])
}

/// The fmt gate script passes the fixture with `changes` written over it when `failing` is
/// `None`, and otherwise fails naming the file `failing`.
fn fmt_gate_verdict(changes: &[(&str, &str)], failing: Option<&str>) {
    let (passed, out) = run_fmt_gate(changes);
    match failing {
        None => assert!(passed, "the fmt gate must pass a formatted tree: {out}"),
        Some(path) => assert!(
            !passed && out.contains(path),
            "the fmt gate must fail naming the mis-formatted {path}: {out}"
        ),
    }
}

rigger::test_cases! {
    /// Every file formatted.
    the_fmt_gate_passes_a_formatted_workspace: fmt_gate_verdict(&[], None);
    /// A mis-formatted module declared inside `std::cfg_select!`, which cargo fmt's module walk
    /// does not visit on every toolchain.
    the_fmt_gate_fails_a_misformatted_module_declared_inside_cfg_select:
        fmt_gate_verdict(&[("src/hidden.rs", MISFORMATTED)], Some("src/hidden.rs"));
    /// A mis-formatted module declared the ordinary way, which cargo fmt's module walk reaches.
    the_fmt_gate_fails_a_misformatted_module_declared_the_ordinary_way:
        fmt_gate_verdict(&[("src/plain.rs", MISFORMATTED)], Some("src/plain.rs"));
    /// Imports in edition 2024's order in the edition 2024 member: a file is checked by its own
    /// crate's edition.
    the_fmt_gate_checks_a_file_by_its_own_crates_edition:
        fmt_gate_verdict(&[("member/src/inner.rs", IMPORTS_IN_2024_ORDER)], None);
    /// The same imports in the edition 2021 root package, out of that edition's order.
    the_fmt_gate_fails_imports_out_of_their_own_crates_edition_order:
        fmt_gate_verdict(&[("src/hidden.rs", IMPORTS_IN_2024_ORDER)], Some("src/hidden.rs"));
    /// The edition 2024 member's manifest with CRLF line endings, as a Windows checkout writes it:
    /// its edition is still read.
    the_fmt_gate_reads_the_edition_of_a_crlf_manifest: fmt_gate_verdict(
        &[
            (
                "member/Cargo.toml",
                "[package]\r\nname = \"member\"\r\nversion = \"0.1.0\"\r\nedition = \"2024\"\r\n",
            ),
            ("member/src/inner.rs", IMPORTS_IN_2024_ORDER),
        ],
        None,
    );
}

/// The review checklist line each persona carries for the principle gates, as `(agent file,
/// line)`: the lens names the principle, the adjudicator never trades a red gate away, the test
/// lens checks red before green.
const PERSONA_CHECKLIST: &[(&str, &str)] = &[
    (
        "architecture-reviewer.md",
        "Name the SOLID principle for each finding",
    ),
    (
        "adjudicator.md",
        "A red gate is non-negotiable: never weaken, skip or re-wire a gate to get green.",
    ),
    ("sdet.md", RED_BEFORE_GREEN_LINE),
    ("architecture-reviewer.md", GATES_GRADE),
    ("sdet.md", GATES_GRADE),
    ("adversary.md", GATES_GRADE),
];

/// The test lens's red-before-green checklist line. The seeded `sdet` carries it, since a project
/// may wire no `red-before-green` gate; this repository's `sdet` does not, since its implement
/// stage runs that gate on every unit.
const RED_BEFORE_GREEN_LINE: &str =
    "Confirm the unit's first source commit follows a test commit (red before green).";

/// The line every reviewer persona carries for the gates' proof: deterministic instruments grade
/// the work, reviewers judge the residue, so no reviewer re-runs a gate already green on the tree.
const GATES_GRADE: &str = "Never re-run a gate the GATE EVIDENCE block in your prompt shows green \
                           on the tree under review";

/// The build-seam test author keeps TDD whole on each test it writes, runs the hand-over checks
/// on the tree it hands to the gates, and leaves the rest to the gates and CI; the shared test
/// homes are not the implementer's, so a fixture both need moves to the shared home, while the
/// implementer's unit tests stay the implementer's.
#[test]
fn the_sdet_author_runs_its_own_tests_alone_then_the_hand_over_checks_and_shares_the_fixtures() {
    let text = std::fs::read_to_string(repo_root().join(".rigger/agents/sdet-author.md")).unwrap();
    assert!(
        text.contains("with `cargo test -p <crate> <test>` for that test alone"),
        "{text}"
    );
    assert!(!text.contains("Local-first"), "{text}");
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for gone in ["the battery is theirs", "you do not touch theirs"] {
        assert!(!flat.contains(gone), "sdet-author.md still says {gone:?}");
    }
    for wanted in [
        "Then run the hand-over checks below on the tree you hand to the gates",
        "The test homes are shared, not theirs",
    ] {
        assert!(flat.contains(wanted), "sdet-author.md must say {wanted:?}");
    }
}

/// Every line of `checklist` missing from the persona files under `root/.rigger/agents`.
fn missing_checklist_lines(root: &Path, checklist: &[(&str, &str)]) -> Vec<String> {
    checklist
        .iter()
        .filter(|(file, line)| {
            let text =
                std::fs::read_to_string(root.join(".rigger/agents").join(file)).unwrap_or_default();
            !text.contains(line)
        })
        .map(|(file, line)| format!("{file}: {line:?}"))
        .collect()
}

/// This repository's personas carry every checklist line but the test lens's red-before-green
/// one, which the `red-before-green` gate its implement stage runs checks instead.
#[test]
fn every_persona_carries_its_principle_gate_checklist_line() {
    let root = repo_root();
    let checklist: Vec<(&str, &str)> = PERSONA_CHECKLIST
        .iter()
        .copied()
        .filter(|(_, line)| *line != RED_BEFORE_GREEN_LINE)
        .collect();
    let missing = missing_checklist_lines(&root, &checklist);
    let sdet = std::fs::read_to_string(root.join(".rigger/agents/sdet.md")).unwrap();
    assert_eq!(
        (missing, sdet.contains(RED_BEFORE_GREEN_LINE)),
        (Vec::<String>::new(), false),
        ".rigger/agents: the missing checklist lines, and whether sdet.md still checks red before green"
    );
}

/// The container runtime snippet a gate that runs tests sources, relative to the worktree.
const CONTAINER_SNIPPET: &str = ".rigger/gates/container-env.sh";

/// The one listing the container runtime snippet asks for: every container carrying the label
/// key the test fixtures put on each container they start, running or not, so a container
/// without the label is never listed.
fn labelled_listing() -> String {
    [
        "ps -a --filter label=",
        TEST_CONTAINER_LABEL.0,
        " --format {{.ID}} {{.CreatedAt}}",
    ]
    .concat()
}

/// The tools the container runtime snippet and its stand-in CLI run, but `date`, whose clock
/// [`SnippetHost::sh`] stops.
#[cfg(unix)]
const SNIPPET_TOOLS: &[&str] = &["cat", "id", "mktemp", "rm", "sleep", "timeout"];

/// The machine the container runtime snippet is sourced on, standing in a scratch directory: the
/// snippet's PATH holds its own tools and `clis` alone, and the machine-wide `/run/user` and
/// `/var/run/docker.sock` it names are that directory's, so no container runtime of the machine the
/// tests run on is ever read. Its clock stands still (`tests/fixtures/still-date.sh`).
#[cfg(unix)]
struct SnippetHost<'a> {
    /// What XDG_RUNTIME_DIR is set to.
    runtime_dir: RuntimeDirOf,
    /// The files that stand for a runtime's sockets, relative to the scratch directory.
    sockets: &'a [&'a str],
    /// The container CLIs on PATH, each the stand-in `tests/fixtures/recording-podman.sh`, whose
    /// labelled test containers are `fresh` (5 s old) and `old` (an hour old).
    clis: &'a [&'a str],
    /// The stand-in's fault, as its header spells one.
    fault: &'a str,
    /// What else the caller's environment sets: DOCKER_HOST, RIGGER_TEST_CONTAINER_MAX_AGE_S and
    /// RIGGER_TEST_CONTAINER_RUNTIME_LIMIT_S are unset unless named here.
    env: &'a [(&'a str, &'a str)],
}

/// The podman socket under the scratch directory XDG_RUNTIME_DIR names.
#[cfg(unix)]
const PODMAN_SOCKET: &str = "podman/podman.sock";

/// The stand-in for the machine-wide docker socket, the first place testcontainers looks.
#[cfg(unix)]
const DOCKER_SOCKET: &str = "var/run/docker.sock";

/// A machine whose podman answers on its socket and whose snippet reads the caller's defaults.
#[cfg(unix)]
const PODMAN_HOST: SnippetHost = SnippetHost {
    runtime_dir: |work| Some(work.into()),
    sockets: &[PODMAN_SOCKET],
    clis: &["podman"],
    fault: "",
    env: &[],
};

/// What sourcing the container runtime snippet did.
#[cfg(unix)]
struct Sourced {
    /// Whether it sourced cleanly, so the gate goes on to its tests.
    clean: bool,
    /// Its output, the scratch directory spelled `{work}`.
    out: String,
    /// One line per call of a container CLI, its argv.
    calls: Vec<String>,
    /// The CLI and the socket each call was sent to, the scratch directory spelled `{work}`.
    sent: Vec<String>,
    /// The environment it leaves exported to the tests the gate runs next (empty unless `clean`).
    exported: BTreeMap<String, String>,
    took: std::time::Duration,
}

/// What a row sets XDG_RUNTIME_DIR to, given the scratch directory the snippet runs in: `None`
/// leaves it unset.
#[cfg(unix)]
type RuntimeDirOf = fn(&Path) -> Option<OsString>;

/// The shipped snippet with the machine-wide paths it names moved under `work`.
#[cfg(unix)]
fn snippet_under(work: &Path) -> String {
    let work = work.display();
    std::fs::read_to_string(repo_root().join(CONTAINER_SNIPPET))
        .unwrap()
        .replace("/run/user/", &format!("{work}/run/user/"))
        .replace("/var/run/docker.sock", &format!("{work}/{DOCKER_SOCKET}"))
}

#[cfg(unix)]
impl SnippetHost<'_> {
    /// Puts this machine's sockets under `work` and its CLIs in `work/bin`, and returns the
    /// environment the CLIs read.
    fn stand_in(&self, work: &Path) -> [(&'static str, String); 3] {
        for cli in self.clis {
            stub_path(work, cli, Some("recording-podman.sh"));
        }
        for socket in self.sockets {
            let at = work.join(socket);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            // The bound file outlives its listener, so the stand-in CLI alone says who answers.
            drop(std::os::unix::net::UnixListener::bind(at).unwrap());
        }
        let log = work.join("podman.log").display().to_string();
        [
            ("RECORDING_PODMAN_LOG", log),
            ("RECORDING_PODMAN_CONTAINERS", "fresh:5 old:3600".into()),
            ("RECORDING_PODMAN_FAULT", self.fault.into()),
        ]
    }

    /// `/bin/sh` on this machine, standing in `work`, with `args` to run.
    fn sh(&self, work: &Path, args: &[&OsStr]) -> Command {
        let bin = ambient_tools_bin(&work.join("bin"), SNIPPET_TOOLS);
        stub_path(work, "date", Some("still-date.sh"));
        let mut cmd = Command::new("/bin/sh");
        cmd.args(args)
            .current_dir(work)
            .env("PATH", &bin)
            .env("HOME", work.join("home"))
            .envs(self.stand_in(work));
        for unset in [
            "DOCKER_HOST",
            "CONTAINER_HOST",
            "XDG_RUNTIME_DIR",
            "RIGGER_TEST_AS_BYTES",
            "RIGGER_TEST_CONTAINER_MAX_AGE_S",
            "RIGGER_TEST_CONTAINER_RUNTIME_LIMIT_S",
        ] {
            cmd.env_remove(unset);
        }
        cmd.envs(self.env.iter().copied());
        if let Some(dir) = (self.runtime_dir)(work) {
            cmd.env("XDG_RUNTIME_DIR", dir);
        }
        cmd
    }

    /// Sources the snippet on this machine as a gate does.
    fn source(&self) -> Sourced {
        let work = tempfile::tempdir().unwrap();
        let work = work.path();
        let snippet = work.join("container-env.sh");
        std::fs::write(&snippet, snippet_under(work)).unwrap();
        let exported = work.join("exported.env");
        let mut sh = self.sh(
            work,
            &[
                "-c".as_ref(),
                ". \"$0\" && /usr/bin/env -0 > \"$1\"".as_ref(),
                snippet.as_ref(),
                exported.as_ref(),
            ],
        );
        let started = std::time::Instant::now();
        let (clean, out) = shell_outcome(&sh.output().unwrap());
        let took = started.elapsed();
        let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
        let spelled = |text: String| text.replace(work.to_str().unwrap(), "{work}");
        let lines = |text: String| text.lines().map(str::to_string).collect();
        Sourced {
            clean,
            out: spelled(out),
            calls: lines(read(&work.join("podman.log"))),
            sent: lines(spelled(read(&work.join("podman.log.sent")))),
            exported: read(&exported)
                .split('\0')
                .filter_map(|var| var.split_once('='))
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            took,
        }
    }

    /// [`Self::source`] where the snippet must source cleanly. Returns its output, one line per
    /// CLI call, and the environment it leaves exported.
    fn source_cleanly(&self) -> (String, Vec<String>, BTreeMap<String, String>) {
        let sourced = self.source();
        assert!(
            sourced.clean,
            "the snippet must source cleanly: {}",
            sourced.out
        );
        (sourced.out, sourced.calls, sourced.exported)
    }
}

/// Having found the podman socket, the snippet exports DOCKER_HOST at it and leaves the test
/// runner's per-process address-space cap as the caller left it (unset here, so the runner's own
/// default): the gate judges the container-backed tests under the same cap as a plain
/// `cargo test` run with DOCKER_HOST already set, never under a raised one.
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
#[test]
fn the_container_snippet_exports_the_found_socket_and_leaves_the_test_runner_cap_alone() {
    let (out, _, exported) = PODMAN_HOST.source_cleanly();
    let socket = format!("unix://{}/podman/podman.sock", exported["XDG_RUNTIME_DIR"]);
    assert_eq!(exported.get("DOCKER_HOST"), Some(&socket), "{out}");
    assert_eq!(exported.get("RIGGER_TEST_AS_BYTES"), None, "{out}");
}

/// The snippet looks for the podman socket under XDG_RUNTIME_DIR only when that is an absolute
/// path, as the XDG base directory specification requires; an unset, empty or relative value
/// falls back to `/run/user/<uid>`. Each row runs the snippet from a directory holding a podman
/// socket, so a relative value naming that directory, if honoured, would find it.
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
#[test]
fn the_container_snippet_honours_only_an_absolute_runtime_dir() {
    let uid = Command::new("id").arg("-u").output().unwrap().stdout;
    let fallback = format!(
        "run/user/{}/podman/podman.sock",
        String::from_utf8_lossy(&uid).trim()
    );
    let rows: [(&str, RuntimeDirOf, &str); 5] = [
        ("absolute", |work| Some(work.into()), PODMAN_SOCKET),
        ("unset", |_| None, &fallback),
        ("empty", |_| Some("".into()), &fallback),
        ("relative", |_| Some(".".into()), &fallback),
        ("dot-relative", |_| Some("./".into()), &fallback),
    ];
    for (row, runtime_dir, found) in rows {
        let sourced = SnippetHost {
            runtime_dir,
            sockets: &[PODMAN_SOCKET, &fallback],
            ..PODMAN_HOST
        }
        .source();
        assert!(sourced.clean, "{row}: {}", sourced.out);
        assert_eq!(
            sourced.sent[0],
            format!("podman unix://{{work}}/{found}"),
            "{row}: {}",
            sourced.out
        );
        assert!(
            sourced.exported["DOCKER_HOST"].ends_with(&format!("/{found}")),
            "{row}: {:?}",
            sourced.exported
        );
    }
}

/// Once it has found the runtime, the snippet removes the labelled test containers an earlier
/// run left behind past the default max age of 600 s, and only those: a fresh one stays.
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
#[test]
fn the_container_snippet_removes_only_the_labelled_test_containers_past_their_age() {
    let (out, calls, _) = PODMAN_HOST.source_cleanly();
    assert_eq!(calls, [labelled_listing().as_str(), "rm -f old"], "{out}");
}

/// With RIGGER_TEST_CONTAINER_MAX_AGE_S=0 every labelled test container goes, the fresh one too.
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
#[test]
fn the_container_snippet_removes_every_labelled_test_container_at_a_zero_max_age() {
    let (out, calls, _) = SnippetHost {
        env: &[("RIGGER_TEST_CONTAINER_MAX_AGE_S", "0")],
        ..PODMAN_HOST
    }
    .source_cleanly();
    assert_eq!(
        calls,
        [labelled_listing().as_str(), "rm -f fresh", "rm -f old"],
        "{out}"
    );
}

/// The KurrentDB fixture puts the test label on the container it starts, so the snippet's
/// listing names that server and one a test ended by a signal left running is removed by the next
/// gate. The container is the one publishing the host port its connection string carries - a
/// port no other container on the host holds - read through the runtime the fixture reached.
/// Skips, as the fixture does, where no container runtime is reachable.
#[test]
fn the_kurrentdb_fixture_labels_its_container_for_the_snippet() {
    with_kurrentdb_container(|conn, id| {
        let port: u16 = conn
            .rsplit_once(':')
            .and_then(|(_, rest)| rest.split('?').next())
            .and_then(|port| port.parse().ok())
            .unwrap_or_else(|| panic!("no host port in the connection string {conn}"));
        let (labels, host_ports) = container_labels_and_host_ports(id)
            .expect("the container runtime inspects the fixture's container");
        assert!(
            host_ports.contains(&port),
            "the container {id} must publish the server's port {port}; it publishes {host_ports:?}"
        );
        let (key, value) = TEST_CONTAINER_LABEL;
        assert_eq!(
            labels.get(key).map(String::as_str),
            Some(value),
            "the KurrentDB container {id} must carry the label {key}={value}; its labels: {labels:?}",
        );
    });
}

/// What podman 4.9.3 prints for a socket nothing listens behind.
#[cfg(unix)]
const PODMAN_REFUSED: &str = "say Cannot connect to Podman. Please verify your connection to the \
     Linux system using `podman system connection list`\nError: unable to connect to Podman \
     socket: Get \"http://d/v4.9.3/libpod/_ping\": dial unix: connect: no such file or directory";

/// What podman 4.9.3 prints when its service answers the ping and closes the connection on the call
/// itself.
#[cfg(unix)]
const PODMAN_DROPPED: &str =
    "say Error: Get \"http://d/v4.9.3/libpod/containers/json?all=true\": EOF";

/// What podman 4.9.3 prints when its service answers the ping and its socket is gone by the call
/// itself.
#[cfg(unix)]
const PODMAN_VANISHED: &str =
    "say Error: Get \"http://d/v4.9.3/libpod/containers/json?all=true\": \
     dial unix /run/user/1000/podman/podman.sock: connect: no such file or directory";

/// What podman 4.9.3 prints when its service ends part way through its reply.
#[cfg(unix)]
const PODMAN_CUT_OFF: &str = "say Error: unable to process API response: unexpected EOF";

/// What podman 4.9.3 prints for a docker service that answers on the socket: that it could not
/// connect to podman, and the answer it got.
#[cfg(unix)]
const PODMAN_MET_DOCKER: &str = "say Cannot connect to Podman. Please verify your connection to \
     the Linux system using `podman system connection list`\nError: unable to connect to Podman \
     socket: ping response was 404";

/// The snippet's one line for a runtime `cli` that did not answer, `why` saying how.
#[cfg(unix)]
fn unanswered(cli: &str, why: &str) -> String {
    format!(
        "container-env: {cli} did not answer (resource temporarily unavailable): {why}, so no \
         test was started\n"
    )
}

/// On `host` the snippet fails its gate within a minute with exactly the line `expected`, one the
/// shipped taxonomy reads as an infrastructure cause, after the container CLI calls `calls`.
#[cfg(unix)]
fn the_gate_stops_unanswered(host: SnippetHost, calls: &[&str], expected: String) {
    let sourced = host.source();
    assert_eq!((sourced.clean, &sourced.out), (false, &expected));
    assert_eq!(sourced.calls, calls);
    assert!(
        sourced.took < std::time::Duration::from_secs(60),
        "took {:?}",
        sourced.took
    );
    let taxonomy = Taxonomy::default();
    let rule = taxonomy.classify(&Signal {
        exit_status: Some(1),
        ..Signal::from_output(sourced.out)
    });
    assert_eq!(rule.unwrap().class, FailureClass::Infra);
}

/// The limit a hanging row sets, so it does not wait out the default.
#[cfg(unix)]
const LIMIT_1: (&str, &str) = ("RIGGER_TEST_CONTAINER_RUNTIME_LIMIT_S", "1");

// GIVEN a machine whose container runtime does not answer the snippet's calls, or that has one
// installed and no socket a test could reach it by, WHEN a gate sources the snippet, THEN the gate
// fails within a minute with one line naming the runtime, which reads as an infrastructure cause.
// The first call that is not answered ends it.
#[cfg(unix)]
rigger::test_cases! {
    the_gate_stops_when_the_listing_hangs_past_the_default_limit: the_gate_stops_unanswered(
        SnippetHost { fault: "ps hang", ..PODMAN_HOST },
        &[&labelled_listing()],
        unanswered("podman", "`podman ps` took more than 20 s"),
    );
    the_gate_stops_when_a_hung_cli_and_its_child_ignore_being_ended: the_gate_stops_unanswered(
        SnippetHost { fault: "ps ignore", env: &[LIMIT_1], ..PODMAN_HOST },
        &[&labelled_listing()],
        unanswered("podman", "`podman ps` took more than 1 s"),
    );
    the_gate_stops_at_the_first_removal_that_hangs: the_gate_stops_unanswered(
        SnippetHost {
            fault: "rm hang",
            // Room for the listing, which the same limit bounds and which must answer first.
            env: &[
                ("RIGGER_TEST_CONTAINER_RUNTIME_LIMIT_S", "5"),
                ("RIGGER_TEST_CONTAINER_MAX_AGE_S", "0"),
            ],
            ..PODMAN_HOST
        },
        &[&labelled_listing(), "rm -f fresh"],
        unanswered("podman", "`podman rm` took more than 5 s"),
    );
    the_gate_stops_when_a_removal_cannot_connect: the_gate_stops_unanswered(
        SnippetHost { fault: &format!("rm {PODMAN_REFUSED}"), ..PODMAN_HOST },
        &[&labelled_listing(), "rm -f old"],
        unanswered(
            "podman",
            "`podman rm` could not connect to unix://{work}/podman/podman.sock",
        ),
    );
    the_gate_stops_when_podmans_socket_file_has_no_service: the_gate_stops_unanswered(
        SnippetHost { fault: &format!("ps {PODMAN_REFUSED}"), ..PODMAN_HOST },
        &[&labelled_listing()],
        unanswered(
            "podman",
            "`podman ps` could not connect to unix://{work}/podman/podman.sock",
        ),
    );
    the_gate_stops_when_the_listing_is_dropped: the_gate_stops_unanswered(
        SnippetHost { fault: &format!("ps {PODMAN_DROPPED}"), ..PODMAN_HOST },
        &[&labelled_listing()],
        unanswered(
            "podman",
            "`podman ps` got no whole reply through unix://{work}/podman/podman.sock",
        ),
    );
    the_gate_stops_when_the_socket_vanishes_before_the_listing: the_gate_stops_unanswered(
        SnippetHost { fault: &format!("ps {PODMAN_VANISHED}"), ..PODMAN_HOST },
        &[&labelled_listing()],
        unanswered(
            "podman",
            "`podman ps` got no whole reply through unix://{work}/podman/podman.sock",
        ),
    );
    the_gate_stops_when_the_reply_to_the_listing_is_cut_off: the_gate_stops_unanswered(
        SnippetHost { fault: &format!("ps {PODMAN_CUT_OFF}"), ..PODMAN_HOST },
        &[&labelled_listing()],
        unanswered(
            "podman",
            "`podman ps` got no whole reply through unix://{work}/podman/podman.sock",
        ),
    );
    the_gate_stops_when_the_reply_to_the_listing_is_reset: the_gate_stops_unanswered(
        SnippetHost {
            fault: "ps say Error: unable to process API response: read unix @->podman.sock: \
                    read: connection reset by peer",
            ..PODMAN_HOST
        },
        &[&labelled_listing()],
        unanswered(
            "podman",
            "`podman ps` got no whole reply through unix://{work}/podman/podman.sock",
        ),
    );
    the_gate_stops_when_dockers_reply_to_the_listing_is_cut_off: the_gate_stops_unanswered(
        SnippetHost {
            sockets: &[DOCKER_SOCKET],
            clis: &["docker"],
            fault: "ps say unexpected EOF",
            ..PODMAN_HOST
        },
        &[&labelled_listing()],
        unanswered(
            "docker",
            "`docker ps` got no whole reply through unix://{work}/var/run/docker.sock",
        ),
    );
    the_gate_stops_when_a_removal_is_dropped: the_gate_stops_unanswered(
        SnippetHost { fault: &format!("rm {PODMAN_DROPPED}"), ..PODMAN_HOST },
        &[&labelled_listing(), "rm -f old"],
        unanswered(
            "podman",
            "`podman rm` got no whole reply through unix://{work}/podman/podman.sock",
        ),
    );
    the_gate_stops_when_the_socket_vanishes_before_a_removal: the_gate_stops_unanswered(
        SnippetHost { fault: &format!("rm {PODMAN_VANISHED}"), ..PODMAN_HOST },
        &[&labelled_listing(), "rm -f old"],
        unanswered(
            "podman",
            "`podman rm` got no whole reply through unix://{work}/podman/podman.sock",
        ),
    );
    the_gate_stops_when_podman_is_installed_and_has_no_socket: the_gate_stops_unanswered(
        SnippetHost { sockets: &[], ..PODMAN_HOST },
        &[],
        unanswered(
            "podman",
            "it is installed and there is no socket at {work}/podman/podman.sock, nor where \
             testcontainers looks for docker's",
        ),
    );
    the_gate_stops_when_docker_is_installed_and_has_no_socket: the_gate_stops_unanswered(
        SnippetHost { sockets: &[], clis: &["docker"], ..PODMAN_HOST },
        &[],
        unanswered(
            "docker",
            "it is installed and there is no socket at {work}/podman/podman.sock, nor where \
             testcontainers looks for docker's",
        ),
    );
    the_gate_stops_when_dockers_socket_file_has_no_service: the_gate_stops_unanswered(
        SnippetHost {
            sockets: &[DOCKER_SOCKET],
            clis: &["docker", "podman"],
            fault: "ps say Cannot connect to the Docker daemon at unix:///var/run/docker.sock. \
                    Is the docker daemon running?",
            ..PODMAN_HOST
        },
        &[&labelled_listing()],
        unanswered(
            "docker",
            "`docker ps` could not connect to unix://{work}/var/run/docker.sock",
        ),
    );
    the_gate_stops_when_docker_loses_its_connection_during_the_listing: the_gate_stops_unanswered(
        SnippetHost {
            sockets: &[DOCKER_SOCKET],
            clis: &["docker"],
            fault: "ps say error during connect: Get \"http://%2Fvar%2Frun%2Fdocker.sock/v1.47/\
                    containers/json?all=1\": EOF",
            ..PODMAN_HOST
        },
        &[&labelled_listing()],
        unanswered(
            "docker",
            "`docker ps` could not connect to unix://{work}/var/run/docker.sock",
        ),
    );
    the_gate_stops_when_podman_finds_no_service_behind_a_leftover_docker_socket:
        the_gate_stops_unanswered(
            SnippetHost {
                sockets: &["home/.docker/desktop/docker.sock"],
                fault: &format!("ps {PODMAN_REFUSED}"),
                ..PODMAN_HOST
            },
            &[&labelled_listing()],
            unanswered(
                "podman",
                "`podman ps` could not connect to unix://{work}/home/.docker/desktop/docker.sock",
            ),
        );
}

/// On `host` the snippet sources cleanly with exactly the output `out`, after the container CLI
/// calls `calls`, and exports a DOCKER_HOST ending in `docker_host` (none for `None`).
#[cfg(unix)]
fn the_gate_goes_on(host: SnippetHost, calls: &[&str], out: &str, docker_host: Option<&str>) {
    let sourced = host.source();
    assert_eq!((sourced.clean, sourced.out.as_str()), (true, out));
    assert_eq!(sourced.calls, calls);
    let exported = sourced.exported.get("DOCKER_HOST");
    assert_eq!(exported.is_some(), docker_host.is_some(), "{exported:?}");
    if let (Some(exported), Some(docker_host)) = (exported, docker_host) {
        assert!(exported.ends_with(docker_host), "{exported}");
    }
}

// GIVEN a machine with no container runtime installed, one whose runtime answers, slowly or with a
// failure, one whose tests reach docker by themselves, or a caller that set DOCKER_HOST, WHEN a
// gate sources the snippet, THEN it goes on to its tests. A docker service is only asked: nothing
// is removed there and DOCKER_HOST stays unset.
#[cfg(unix)]
rigger::test_cases! {
    the_gate_goes_on_silently_with_no_runtime_installed:
        the_gate_goes_on(SnippetHost { sockets: &[], clis: &[], ..PODMAN_HOST }, &[], "", None);
    the_gate_goes_on_silently_with_a_docker_socket_and_no_cli: the_gate_goes_on(
        SnippetHost { sockets: &[DOCKER_SOCKET], clis: &[], ..PODMAN_HOST },
        &[],
        "",
        None,
    );
    /// A runtime with neither a podman nor a docker CLI on PATH costs one line of output.
    the_gate_goes_on_past_a_podman_socket_with_no_cli: the_gate_goes_on(
        SnippetHost { clis: &[], ..PODMAN_HOST },
        &[],
        "container-env: no podman or docker CLI on PATH, so no leftover test container is \
         removed\n",
        Some("/podman/podman.sock"),
    );
    the_gate_goes_on_when_the_listing_is_slow_within_the_limit: the_gate_goes_on(
        SnippetHost { fault: "ps slow", ..PODMAN_HOST },
        &[&labelled_listing(), "rm -f old"],
        "container-env: removed leftover test container old (3600 s old)\n",
        Some("/podman/podman.sock"),
    );
    the_gate_goes_on_when_the_listing_fails_for_another_reason: the_gate_goes_on(
        SnippetHost { fault: "ps say Error: invalid filter", ..PODMAN_HOST },
        &[&labelled_listing()],
        "Error: invalid filter\n",
        Some("/podman/podman.sock"),
    );
    the_gate_goes_on_when_each_removal_fails_for_another_reason: the_gate_goes_on(
        SnippetHost {
            fault: "rm say Error: no such container",
            env: &[("RIGGER_TEST_CONTAINER_MAX_AGE_S", "0")],
            ..PODMAN_HOST
        },
        &[&labelled_listing(), "rm -f fresh", "rm -f old"],
        "",
        Some("/podman/podman.sock"),
    );
    the_gate_goes_on_when_docker_answers_and_podman_has_no_socket: the_gate_goes_on(
        SnippetHost {
            sockets: &[DOCKER_SOCKET],
            clis: &["docker", "podman"],
            ..PODMAN_HOST
        },
        &[&labelled_listing()],
        "",
        None,
    );
    /// The daemon's own error is its answer, though it tells of a connection or a reply it lost.
    the_gate_goes_on_when_dockers_daemon_answers_with_a_connection_error_of_its_own:
        the_gate_goes_on(
            SnippetHost {
                sockets: &[DOCKER_SOCKET],
                clis: &["docker"],
                fault: "ps say Error response from daemon: failed to connect to containerd: \
                        unexpected EOF",
                ..PODMAN_HOST
            },
            &[&labelled_listing()],
            "Error response from daemon: failed to connect to containerd: unexpected EOF\n",
            None,
        );
    /// Podman prints its service's own error with no word saying whose it is.
    the_gate_goes_on_when_podmans_service_answers_with_a_connection_error_of_its_own:
        the_gate_goes_on(
            SnippetHost {
                fault: "ps say Error: failed to connect to the network backend: unexpected EOF",
                ..PODMAN_HOST
            },
            &[&labelled_listing()],
            "Error: failed to connect to the network backend: unexpected EOF\n",
            Some("/podman/podman.sock"),
        );
    the_gate_goes_on_when_podman_meets_a_docker_service_that_answers: the_gate_goes_on(
        SnippetHost {
            sockets: &[DOCKER_SOCKET],
            fault: &format!("ps {PODMAN_MET_DOCKER}"),
            ..PODMAN_HOST
        },
        &[&labelled_listing()],
        &format!("{}\n", PODMAN_MET_DOCKER.strip_prefix("say ").unwrap()),
        None,
    );
    the_gate_asks_nothing_when_the_caller_set_docker_host: the_gate_goes_on(
        SnippetHost {
            fault: "ps hang",
            env: &[("DOCKER_HOST", "tcp://callers:2375")],
            ..PODMAN_HOST
        },
        &[],
        "",
        Some("tcp://callers:2375"),
    );
}

/// With no podman socket the snippet asks the docker socket testcontainers would use: the first
/// that exists of the four it looks for, in its order.
#[cfg(unix)]
#[test]
fn the_container_snippet_asks_the_docker_socket_testcontainers_would_use() {
    let looked_for = [
        DOCKER_SOCKET,
        ".docker/run/docker.sock",
        "home/.docker/run/docker.sock",
        "home/.docker/desktop/docker.sock",
    ];
    for (nth, first) in looked_for.iter().enumerate() {
        let sourced = SnippetHost {
            sockets: &looked_for[nth..],
            clis: &["docker"],
            ..PODMAN_HOST
        }
        .source();
        assert_eq!(
            (sourced.clean, sourced.sent),
            (true, vec![format!("docker unix://{{work}}/{first}")]),
            "{}",
            sourced.out
        );
    }
}

/// Each gate script that runs tests ends red with the snippet's one line when the container runtime
/// does not answer, and `cargo` never starts.
#[cfg(unix)]
#[test]
fn no_gate_script_starts_a_test_when_the_container_runtime_does_not_answer() {
    for script in ["test.sh", "mutation.sh"] {
        let work = tempfile::tempdir().unwrap();
        let work = work.path();
        let tree = tree_with_snippet(work, &snippet_under(work));
        let gate = tree.join(".rigger/gates").join(script);
        for copied in [script, "base.sh"] {
            let shipped = repo_root().join(".rigger/gates").join(copied);
            std::fs::copy(shipped, gate.with_file_name(copied)).unwrap();
        }
        init_repo(&tree);
        let base = commit_files(&tree, &[("work.rs", "")], "base");
        commit_files(&tree, &[("Cargo.lock", "")], "a change that selects tests");
        let dump = work.join("cargo.dump");
        let host = SnippetHost {
            fault: "ps hang",
            env: &[LIMIT_1],
            ..PODMAN_HOST
        };
        let mut gate = host.sh(work, &[gate.as_ref()]);
        ambient_tools_bin(&work.join("bin"), &["awk", "dirname", "git", "sort"]);
        stub_test_tools(work);
        gate.current_dir(tree)
            .env("RIGGER_GATE_SCRATCH", work.join("scratch"))
            .env("RIGGER_RUN_BASE", &base)
            .env(RUN_BRANCH_ENV, &base)
            .env("RECORDING_CARGO_DUMP_FILE", &dump);
        assert_eq!(
            shell_exit(&gate.output().unwrap()),
            (
                Some(1),
                unanswered("podman", "`podman ps` took more than 1 s")
            ),
            "{script}"
        );
        assert!(!dump.exists(), "{script}: cargo must not run");
    }
}

/// One merging unit whose one gate is the shipped test gate.
#[cfg(unix)]
const TEST_GATE_WORKFLOW: WorkflowFixture = WorkflowFixture {
    worker: REVIEWLESS_GIT_UNIT_WORKFLOW.worker,
    body: r#"defaults:
  grounder: nop
gates:
  test: { run: "sh .rigger/gates/test.sh", kind: core }
stages:
  solo:
    agent: worker
    gates: [test]
    on_pass: merge
"#,
};

/// GIVEN a project whose test gate is the shipped one and a machine whose container runtime does
/// not answer, WHEN `rigger run` drives a unit, THEN the gate is rerun to the infrastructure limit
/// with no test started and the one author session kept, the run is held for the orchestrator with
/// the snippet's line, and the piece is charged nothing.
#[cfg(unix)]
#[test]
fn a_run_reruns_then_holds_uncharged_when_its_gates_container_runtime_does_not_answer() {
    let project = temp_git_project_with_commit();
    let root = project.path();
    let host = tempfile::tempdir().unwrap();
    let host = host.path();
    write_workflow_fixture(root, &TEST_GATE_WORKFLOW);
    let gates = root.join(".rigger/gates");
    std::fs::create_dir_all(&gates).unwrap();
    for script in ["test.sh", "base.sh", "container-env.sh"] {
        std::fs::copy(
            repo_root().join(".rigger/gates").join(script),
            gates.join(script),
        )
        .unwrap();
    }
    git_ok(root, &["add", "-f", ".rigger/gates"]);
    git_ok(root, &["commit", "-qm", "gates"]);
    commit_definitions(root);

    let machine = SnippetHost {
        fault: &format!("ps {PODMAN_REFUSED}"),
        ..PODMAN_HOST
    };
    let stand_in = machine.stand_in(host);
    stub_test_tools(host);
    // The worker's change is one the gate selects tests for.
    let (_fake, fake_path) =
        install_fake_claude(&RECORDING_WORKER_ARM.replace("> work.rs", "> Cargo.lock"));
    let path = format!("{}:{fake_path}", host.join("bin").display());
    let scratch = tempfile::tempdir().unwrap();
    let (host_dir, calls, dump) = (
        host.to_str().unwrap(),
        host.join("podman.log"),
        host.join("cargo.dump"),
    );
    let mut envs = fake_claude_env(&path, scratch.path()).to_vec();
    envs.extend([
        ("XDG_RUNTIME_DIR", host_dir),
        ("DOCKER_HOST", ""), // as unset: the gate running this suite exports its own
        ("RECORDING_CARGO_DUMP_FILE", dump.to_str().unwrap()),
    ]);
    envs.extend(stand_in.iter().map(|(name, value)| (*name, value.as_str())));
    let (out, err, ok) = run_rigger_envs(root, &["run"], &envs);

    assert!(!ok, "the held run fails; stdout: {out}\nstderr: {err}");
    assert!(!dump.exists(), "no test may start; stderr: {err}");
    // The taxonomy's infra limit is two reruns: of the gate in place, and of the stage.
    let asked = std::fs::read_to_string(&calls).unwrap_or_default();
    assert_eq!(
        asked.lines().collect::<Vec<_>>(),
        vec![labelled_listing(); 9],
        "stderr: {err}"
    );
    let events = read_run_events(root);
    assert_eq!(
        (
            count_status_marker(&events, "infra-retry"),
            count_status_marker(&events, "infra-halt"),
            run_payloads(root, rigger::ledger::TYPE_UNIT_FAILED),
        ),
        (3, 1, vec![]),
        "a mark per red stage run, the halt and the charges; stderr: {err}"
    );
    assert_eq!(
        recorded_progress::<rigger::progress::SpawnLaunched>(root)
            .iter()
            .filter(|launch| launch.ended.is_some())
            .count(),
        1,
        "the author's session is not run again; stderr: {err}"
    );
    // The run's own cut of a gate's output ends inside the line, past its cause.
    let line = "container-env: podman did not answer (resource temporarily unavailable): `podman \
                ps` could not connect to unix://";
    let holds = run_payloads(root, rigger::run::TYPE_RUN_HELD);
    assert_eq!(holds.len(), 1, "{holds:?}");
    assert_eq!(
        (&holds[0]["cause"], &holds[0]["needs_person"]),
        (&"conductor-fault".into(), &false.into()),
        "{holds:?}"
    );
    for told in [err.as_str(), holds[0]["detail"].as_str().unwrap()] {
        assert!(told.contains(line), "{told}");
    }
}

/// The two tools the test gate starts its tests through, `cargo` and the `cargo-nextest` it looks
/// for before it runs anything, each the stand-in `tests/fixtures/recording-cargo.sh`, first on the
/// PATH returned.
fn stub_test_tools(work: &Path) -> String {
    stub_path(work, "cargo-nextest", Some("recording-cargo.sh"));
    stub_path(work, "cargo", Some("recording-cargo.sh"))
}

/// The `cargo` calls the test gate makes for a change to `Cargo.lock` ([`change_the_lock`]), in
/// order, as the stand-in records them.
const TEST_GATE_CALLS: [&str; 2] = [
    "ARGS:nextest run --workspace --no-fail-fast --status-level fail",
    "ARGS:test --workspace --doc --no-fail-fast",
];

/// Makes `tree` a unit's worktree whose one change is to `Cargo.lock`, which selects every test.
fn change_the_lock(tree: &Path) {
    build_unit_branch(tree, LIB, &[("Cargo.lock", "", "a dependency")]);
}

/// `.rigger/gates/test.sh` run in the worktree `tree` - the gate's working directory - with
/// stand-in tools ([`stub_test_tools`]) that record each call's argv and the environment it
/// received, and fail the calls whose subcommand `fails` names. Returns (passed, output, the
/// recorded lines - none when cargo never ran).
fn run_test_gate(work: &Path, tree: &Path, fails: &str) -> (bool, String, Vec<String>) {
    let dump = work.join("cargo.dump");
    let path = stub_test_tools(work);
    let (passed, out) = run_gate_script(
        tree,
        "test.sh",
        &[],
        &[
            ("PATH", path.as_ref()),
            ("RECORDING_CARGO_DUMP_FILE", dump.as_os_str()),
            ("RECORDING_CARGO_FAILS", fails.as_ref()),
        ],
    );
    let recorded = std::fs::read_to_string(&dump).unwrap_or_default();
    (passed, out, recorded.lines().map(str::to_string).collect())
}

/// The calls among `recorded`'s lines.
fn calls_in(recorded: &[String]) -> Vec<&str> {
    (recorded.iter().map(String::as_str))
        .filter(|line| line.starts_with("ARGS:"))
        .collect()
}

/// A worktree `tree` under `work` holding the container runtime snippet `snippet`.
fn tree_with_snippet(work: &Path, snippet: &str) -> std::path::PathBuf {
    let tree = work.join("tree");
    let at = tree.join(CONTAINER_SNIPPET);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, snippet).unwrap();
    tree
}

/// Every workspace crate's tests run, then their doc tests, whichever of the two fails, and the
/// gate passes only when both do. The worktree holds no container runtime snippet, as a unit's
/// worktree that predates it does not: the script runs the tests without it.
#[test]
fn the_test_script_runs_the_tests_then_the_doc_tests_and_fails_when_either_fails() {
    for (fails, passes) in [
        ("", true),
        ("nextest", false),
        ("test", false),
        ("nextest test", false),
    ] {
        let work = tempfile::tempdir().unwrap();
        let tree = work.path().join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        change_the_lock(&tree);
        let (passed, out, recorded) = run_test_gate(work.path(), &tree, fails);
        assert_eq!(
            (passed, calls_in(&recorded)),
            (passes, TEST_GATE_CALLS.to_vec()),
            "failing calls {fails:?}: {out}"
        );
    }
}

/// Each changed path makes the test gate run the tests of what it belongs to and no others: these
/// are the `cargo` command lines for one change to a workspace of the root package, whose
/// `Cargo.toml` declares the executables `all` and `own`, and the crate `pkg` in `crates/dir`.
#[test]
fn the_test_script_selects_the_tests_of_what_the_change_touched() {
    const GONE: &str = "tests/gone.rs";
    const FILES: [(&str, &str); 6] = [
        (
            "Cargo.toml",
            "[[test]]\nname = \"all\"\npath = \"tests/all.rs\"\n\n\
             [[test]]\nname = \"own\"\npath = \"tests/own.rs\"\n",
        ),
        (
            "crates/dir/Cargo.toml",
            "[package]\nname = \"pkg\"\n\n[lib]\nname = \"other\"\n",
        ),
        ("src/lib.rs", LIB),
        ("tests/cli.rs", ""),
        ("tests/own.rs", ""),
        (GONE, ""),
    ];
    let run = |of: &str| format!("ARGS:nextest run {of} --no-fail-fast --status-level fail");
    let docs = |of: &str| format!("ARGS:test {of} --doc --no-fail-fast");
    let whole = || vec![run("--workspace"), docs("--workspace")];
    let every_root_test = || vec![run("-p rigger -E package(rigger)")];
    let unit_tests = "package(rigger) & (kind(lib) + kind(bin))";
    let unit_tests_alone = || {
        vec![
            run(&format!("-p rigger -E {unit_tests}")),
            docs("-p rigger"),
        ]
    };
    let unit_tests_and_cli = || {
        let cli = "binary_id(rigger::all) & test(/^cli::/)";
        vec![
            run(&format!("-p rigger -E {cli} + {unit_tests}")),
            docs("-p rigger"),
        ]
    };
    let module = |module: &str| {
        vec![run(&format!(
            "-p rigger -E binary_id(rigger::all) & test(/^{module}::/)"
        ))]
    };
    for (changed, calls) in [
        (
            &["crates/dir/src/lib.rs", "crates/dir/src/more.rs"][..],
            vec![run("-p pkg -E package(pkg)"), docs("-p pkg")],
        ),
        (&["src/lib.rs"], unit_tests_alone()),
        (&["src/own.rs"], unit_tests_alone()),
        (&["src/cli/setup.rs"], unit_tests_and_cli()),
        (&["src/cli.rs"], unit_tests_and_cli()),
        (
            &["tests/own.rs"],
            vec![run("-p rigger -E binary_id(rigger::own)")],
        ),
        (&["tests/cli.rs"], module("cli")),
        (&["tests/cli/part.rs"], module("cli::part")),
        (&["tests/cli/deep/mod.rs"], module("cli::deep")),
        (&["tests/cli/rows.txt"], module("cli")),
        (&["tests/common/mod.rs"], every_root_test()),
        (&["tests/fixtures/stub.sh"], every_root_test()),
        (&[".rigger/gates/fmt.sh"], every_root_test()),
        (&["scaffold/rust/set.yml"], every_root_test()),
        (&["tests/all.rs"], vec![]),
        (&["tests/all.rs", "tests/new.rs"], module("new")),
        (&["Cargo.lock"], whole()),
        (&["crates/dir/Cargo.toml"], whole()),
        (&["crates/dir/build.rs", "tests/cli.rs"], whole()),
        (
            &["crates/dir/src/lib.rs", "docs/note.md", "tests/cli.rs"],
            vec![
                run("-p pkg -p rigger -E package(pkg) + binary_id(rigger::all) & test(/^cli::/)"),
                docs("-p pkg"),
            ],
        ),
        (&["docs/note.md", "specs/1-x.md"], vec![]),
        (&[GONE], vec![]),
    ] {
        let work = tempfile::tempdir().unwrap();
        let tree = work.path().join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        init_repo(&tree);
        commit_files(&tree, &FILES, "base");
        git_out(&tree, &["branch", "rigger-run"]);
        let edits: Vec<(&str, &str)> = (changed.iter())
            .filter(|path| **path != GONE)
            .map(|path| (*path, "name = \"pkg\"\n"))
            .collect();
        if edits.is_empty() {
            std::fs::remove_file(tree.join(GONE)).unwrap();
        }
        commit_files(&tree, &edits, "the change");
        let (passed, out, recorded) = run_test_gate(work.path(), &tree, "");
        assert_eq!(
            (passed, calls_in(&recorded)),
            (true, calls.iter().map(String::as_str).collect()),
            "{changed:?}: {out}"
        );
        if calls.is_empty() {
            assert_eq!(out, "No code changed, so no test was run.\n", "{changed:?}");
        }
    }
}

/// The failed tests a red [`nextest_output`] lists: the status nextest gives each, as it spells
/// it, and the binary and test name.
const NEXTEST_FAILURES: [(&str, &str); 7] = [
    ("FAIL", "nx::it in_a_test_binary"),
    ("FAIL", "nx outer::inner::plain"),
    ("FAIL + LEAK", "nx outer::inner::fails_and_leaks"),
    ("LEAK-FAIL", "nx outer::inner::leaks"),
    ("SIGSEGV", "nx outer::inner::segv"),
    ("SIGABRT", "nx outer::inner::aborts"),
    ("TIMEOUT", "nx outer::inner::hangs"),
];

/// What nextest prints of a run whose failed tests are `failures`: each one's status line and own
/// output, then the summary, which lists every one again. The run also holds a test nextest only
/// warns of, and each failed test's own output spells a status line of some other run.
fn nextest_output(failures: &[(&str, &str)]) -> String {
    let line = |status: &str, name: &str| format!("{status:>12} [   0.006s] ( 2/99) {name}\n");
    let mut text = "    Starting 99 tests across 2 binaries\n".to_string();
    for (status, name) in failures {
        let test = name.split(' ').next_back().unwrap();
        text += &line(status, name);
        text += &format!(
            "  stdout ───\n\n            FAIL [   0.006s] (1/9) other not::here\n    \
             test {test} ... FAILED\n\n    failures:\n\n    failures:\n        {test}\n\n    \
             test result: FAILED. 0 passed; 1 failed\n\n  stderr ───\n\n    \
             thread '{test}' (7) panicked at src/lib.rs:6:20:\n\n"
        );
    }
    text += &line("LEAK", "nx outer::inner::only_warned_of");
    text += "────────────\n     Summary [   2.130s] 99 tests run\n";
    for (status, name) in failures {
        text += &line(status, name);
    }
    text
}

/// A red run prints a `test <name> ... FAILED` line for each failed test, each test once, ahead of
/// nextest's own output, so the evidence rigger keeps of the gate names a different failed test on
/// each of its five lines. A green run prints nextest's output alone. Neither leaves the temporary
/// file it kept that output in.
#[test]
fn the_test_script_names_every_failed_test_before_anything_else() {
    use rigger::gate::{Autonomy, ExecRunner, Gate, Kind, Runner};
    for (failures, fails) in [(&NEXTEST_FAILURES[..], "nextest"), (&[], "")] {
        let work = tempfile::tempdir().unwrap();
        let work = work.path();
        let [tree, scratch] = ["tree", "scratch"].map(|dir| work.join(dir));
        for dir in [&tree, &scratch] {
            std::fs::create_dir_all(dir).unwrap();
        }
        change_the_lock(&tree);
        let output = nextest_output(failures);
        let said = work.join("nextest.out");
        std::fs::write(&said, &output).unwrap();
        let (path, dump) = (stub_test_tools(work), work.join("cargo.dump"));
        let envs: [(&str, &OsStr); 5] = [
            ("PATH", path.as_ref()),
            ("TMPDIR", scratch.as_ref()),
            ("RECORDING_CARGO_DUMP_FILE", dump.as_ref()),
            ("RECORDING_CARGO_NEXTEST_OUTPUT", said.as_ref()),
            ("RECORDING_CARGO_FAILS", fails.as_ref()),
        ];
        let named: Vec<String> = (failures.iter())
            .map(|(_, name)| format!("test {name} ... FAILED"))
            .collect();
        let first: String = named.iter().map(|line| format!("{line}\n")).collect();
        assert_eq!(
            run_gate_script(&tree, "test.sh", &[], &envs),
            (failures.is_empty(), first + &output)
        );
        assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);

        // The gate's command line sets its variables as `sh` reads them, which `cmd` does not.
        if failures.is_empty() || cfg!(windows) {
            continue;
        }
        let set: String = (envs.iter())
            .map(|(name, value)| format!("{name}='{}' ", value.to_str().unwrap()))
            .collect();
        let script = repo_root().join(".rigger/gates/test.sh");
        let gate = Gate {
            id: "test".into(),
            run: format!("{set}sh '{}'", script.display()),
            kind: Kind::Core,
            autonomy: Autonomy::Silent,
            history: Vec::new(),
        };
        let (env, budget) = Default::default();
        let kept = ExecRunner
            .run(
                &gate,
                tree.to_str().unwrap(),
                "",
                "",
                "",
                "",
                "",
                &env,
                &budget,
            )
            .unwrap();
        let mut wanted = vec!["FAIL"];
        wanted.extend(named[..5].iter().map(String::as_str));
        assert_eq!(kept.evidence.lines().collect::<Vec<_>>(), wanted);
    }
}

/// On a machine without `cargo-nextest` the script stops before it runs anything, the container
/// runtime snippet included, with one sentence naming the gate and the missing tool.
// Unix only: the PATH holding no `cargo-nextest` is built of links to the machine's tools.
#[cfg(unix)]
#[test]
fn the_test_script_stops_before_running_anything_when_nextest_is_not_installed() {
    let work = tempfile::tempdir().unwrap();
    let work = work.path();
    let tree = tree_with_snippet(work, "echo sourced\n");
    let bin = ambient_tools_bin(&work.join("bin"), &["sh", "env"]);
    stub_path(work, "cargo", Some("recording-cargo.sh"));
    let dump = work.join("cargo.dump");
    let (passed, out) = run_gate_script(
        &tree,
        "test.sh",
        &[],
        &[
            ("PATH", bin.as_os_str()),
            ("RECORDING_CARGO_DUMP_FILE", dump.as_os_str()),
        ],
    );
    assert_eq!(
        (passed, out.as_str(), dump.exists()),
        (
            false,
            "The test gate needs cargo-nextest, which is not installed, so no test was started.\n",
            false
        )
    );
}

/// A snippet that is present but fails to source fails the script before any test runs, never a
/// silent run without the container runtime.
#[test]
fn the_test_script_fails_before_cargo_runs_when_its_snippet_fails_to_source() {
    let work = tempfile::tempdir().unwrap();
    let tree = tree_with_snippet(work.path(), "false\n");
    change_the_lock(&tree);
    let (passed, out, recorded) = run_test_gate(work.path(), &tree, "");
    assert!(
        !passed,
        "a snippet that fails to source must fail the gate: {out}"
    );
    assert!(recorded.is_empty(), "cargo must not run: {recorded:?}");
}

/// The script sources the snippet in its own shell before it starts `cargo`, so what the snippet
/// exports reaches the tests.
#[test]
fn the_test_script_sources_the_snippet_so_its_exports_reach_cargo() {
    let work = tempfile::tempdir().unwrap();
    let tree = tree_with_snippet(
        work.path(),
        "SNIPPET_EXPORT=sourced\nexport SNIPPET_EXPORT\n",
    );
    change_the_lock(&tree);
    let (passed, out, recorded) = run_test_gate(work.path(), &tree, "");
    assert!(passed, "{out}");
    let seen: Vec<&str> = (recorded.iter().map(String::as_str))
        .filter(|line| line.starts_with("ARGS:") || *line == "SNIPPET_EXPORT=sourced")
        .collect();
    let [tests, doc_tests] = TEST_GATE_CALLS;
    assert_eq!(
        seen,
        [
            tests,
            "SNIPPET_EXPORT=sourced",
            doc_tests,
            "SNIPPET_EXPORT=sourced"
        ],
        "the snippet's export must reach both cargo calls: {out}"
    );
}
