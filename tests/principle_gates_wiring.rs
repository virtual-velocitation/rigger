//! THE PRINCIPLE GATES ARE DEFINITION: the gates that hold every unit to the engineering
//! principles mechanically are declared in the workflow `rigger init --template <dir>` scaffolds
//! for a consumer project from the gate template set in that root matching its language, each
//! listed on the stages it guards. That scaffolded workflow, written beside a root `Cargo.toml`
//! from the Rust set this repository's root holds, is the one workflow this file reads, loaded
//! through the production parser
//! (`rigger::config_store::load`), so a gate that is merely mentioned in a comment, or declared
//! but never listed on a stage, fails.

use crate::common;
use common::cli::{cargo_project, loaded_config, run_rigger};
use common::fixtures::{
    container_labels_and_host_ports, with_kurrentdb_container, TEST_CONTAINER_LABEL,
};
use common::git::{
    build_unit_branch, commit_files, git_out, init_repo, unit_branch_repo, RunBranch,
};
use common::repo::{
    repo_root, run_gate_script, run_gate_script_exit, run_sh, sh_command, stub_path,
};
#[cfg(unix)]
use common::shell_outcome;
use rigger::spawn::RUN_BRANCH_ENV;
#[cfg(unix)]
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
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

/// Every script under `.rigger/gates/` is one `.rigger/workflow.yml` names: the gates are the
/// project's own, wired in its workflow, and rigger keeps no instrument beside them.
#[test]
fn every_script_under_the_gates_directory_is_named_by_the_workflow() {
    let workflow = std::fs::read_to_string(repo_root().join(".rigger/workflow.yml")).unwrap();
    let mut unnamed: Vec<String> = std::fs::read_dir(repo_root().join(".rigger/gates"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !workflow.contains(name.as_str()))
        .collect();
    unnamed.sort();
    assert_eq!(
        unnamed,
        Vec::<String>::new(),
        "scripts the workflow never names"
    );
}

/// This repository's workflow points cargo's target directory at each site's own build cache, so
/// two units' gates and agents never build into one directory. Cargo names a workspace member's
/// artifacts by paths relative to the workspace root and judges them fresh by mtime, so in a
/// target directory two worktrees share, one tree's test binary links the other tree's newer
/// artifacts and its gate goes red on code outside its diff.
#[test]
fn this_repositorys_workflow_builds_each_site_over_its_own_cache() {
    let build = loaded_config(&repo_root()).workflow.build;
    let env = rigger::gate::BuildEnv::declared(&build).unwrap();
    for cache in ["/scratch/cargo-target-a", "/scratch/cargo-target-b"] {
        let site = env.at(cache);
        assert!(
            site.vars
                .contains(&("CARGO_TARGET_DIR".to_string(), cache.to_string())),
            "a build at the site whose cache is {cache} sets CARGO_TARGET_DIR to it; got {:?}",
            site.vars
        );
        assert_eq!(site.cache, cache);
    }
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

/// This repository's declared `fmt` gate command, read through the production parser, run under
/// `sh -c` as the gate runner runs it, from a committed copy of [`FMT_FIXTURE`] with each
/// `(path, content)` of `changes` written over it and this repository's gate scripts under
/// `.rigger/gates/`, where a unit's worktree holds them. Returns (passed, output).
fn run_the_declared_fmt_gate(changes: &[(&str, &str)]) -> (bool, String) {
    let workflow = loaded_config(&repo_root()).workflow;
    let command = &workflow.gates["fmt"].run;
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let gates = dir.path().join(".rigger/gates");
    std::fs::create_dir_all(&gates).unwrap();
    for script in std::fs::read_dir(repo_root().join(".rigger/gates")).unwrap() {
        let script = script.unwrap();
        std::fs::copy(script.path(), gates.join(script.file_name())).unwrap();
    }
    commit_files(dir.path(), &[FMT_FIXTURE, changes].concat(), "fixture");
    run_sh(dir.path(), &["-c".as_ref(), command.as_ref()], &[])
}

/// The declared `fmt` gate passes the fixture with `changes` written over it when `failing` is
/// `None`, and otherwise fails naming the file `failing`.
fn fmt_gate_verdict(changes: &[(&str, &str)], failing: Option<&str>) {
    let (passed, out) = run_the_declared_fmt_gate(changes);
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
/// on the tree it hands to the gates, and leaves the whole suite to the gates; the shared test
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

/// Sources the shipped container runtime snippet as a gate does, with XDG_RUNTIME_DIR naming
/// the scratch directory the snippet runs in ([`source_container_snippet_with`]).
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
fn source_container_snippet(
    runtime: bool,
    cli: bool,
    max_age: Option<&str>,
) -> (String, Vec<String>, BTreeMap<String, String>) {
    source_container_snippet_with(|work| Some(work.into()), runtime, cli, max_age)
}

/// What a row sets XDG_RUNTIME_DIR to, given the scratch directory the snippet runs in: `None`
/// leaves it unset.
type RuntimeDirOf = fn(&Path) -> Option<OsString>;

/// Sources the shipped container runtime snippet as a gate does, from a scratch working
/// directory holding a podman socket at `podman/podman.sock` when `runtime`, with
/// XDG_RUNTIME_DIR set to what `runtime_dir` makes of that directory (unset for `None`), and,
/// when `cli`, a stand-in `podman` on PATH whose labelled test containers are `fresh` (5 s old)
/// and `old` (an hour old); without `cli` the PATH holds no container CLI at all. `max_age` sets
/// RIGGER_TEST_CONTAINER_MAX_AGE_S. Neither DOCKER_HOST nor the test runner's cap
/// RIGGER_TEST_AS_BYTES reaches the snippet. The snippet must source cleanly; returns its output,
/// one line per `podman` call, and the environment it leaves exported to the tests the gate runs
/// next.
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
fn source_container_snippet_with(
    runtime_dir: RuntimeDirOf,
    runtime: bool,
    cli: bool,
    max_age: Option<&str>,
) -> (String, Vec<String>, BTreeMap<String, String>) {
    let work = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(work.path().join("podman")).unwrap();
    let _socket = runtime.then(|| {
        std::os::unix::net::UnixListener::bind(work.path().join("podman/podman.sock")).unwrap()
    });
    let log = work.path().join("podman.log");
    let exported = work.path().join("exported.env");
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(". \"$0\" && /usr/bin/env -0 > \"$1\"")
        .arg(repo_root().join(CONTAINER_SNIPPET))
        .arg(&exported)
        .env(
            "PATH",
            stub_path(work.path(), "podman", cli.then_some("recording-podman.sh")),
        )
        .current_dir(work.path())
        .env("RECORDING_PODMAN_LOG", &log)
        .env("RECORDING_PODMAN_CONTAINERS", "fresh:5 old:3600")
        .env_remove("DOCKER_HOST")
        .env_remove("RIGGER_TEST_AS_BYTES");
    match max_age {
        Some(age) => cmd.env("RIGGER_TEST_CONTAINER_MAX_AGE_S", age),
        None => cmd.env_remove("RIGGER_TEST_CONTAINER_MAX_AGE_S"),
    };
    match runtime_dir(work.path()) {
        Some(dir) => cmd.env("XDG_RUNTIME_DIR", dir),
        None => cmd.env_remove("XDG_RUNTIME_DIR"),
    };
    let (sourced, out) = shell_outcome(&cmd.output().unwrap());
    assert!(sourced, "the snippet must source cleanly: {out}");
    let calls = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    let exported = std::fs::read_to_string(&exported)
        .unwrap()
        .split('\0')
        .filter_map(|var| var.split_once('='))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    (out, calls, exported)
}

/// Having found the podman socket, the snippet exports DOCKER_HOST at it and leaves the test
/// runner's per-process address-space cap as the caller left it (unset here, so the runner's own
/// default): the gate judges the container-backed tests under the same cap as a plain
/// `cargo test` run with DOCKER_HOST already set, never under a raised one.
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
#[test]
fn the_container_snippet_exports_the_found_socket_and_leaves_the_test_runner_cap_alone() {
    let (out, _, exported) = source_container_snippet(true, true, None);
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
        "/run/user/{}/podman/podman.sock",
        String::from_utf8_lossy(&uid).trim()
    );
    let fallback_host = Path::new(&fallback)
        .exists()
        .then(|| format!("unix://{fallback}"));
    let rows: [(&str, RuntimeDirOf, bool); 5] = [
        ("absolute", |work| Some(work.into()), true),
        ("unset", |_| None, false),
        ("empty", |_| Some("".into()), false),
        ("relative", |_| Some(".".into()), false),
        ("dot-relative", |_| Some("./".into()), false),
    ];
    for (row, runtime_dir, honoured) in rows {
        let (out, _, exported) = source_container_snippet_with(runtime_dir, true, true, None);
        let expected = if honoured {
            Some(format!(
                "unix://{}/podman/podman.sock",
                exported["XDG_RUNTIME_DIR"]
            ))
        } else {
            fallback_host.clone()
        };
        assert_eq!(
            exported.get("DOCKER_HOST"),
            expected.as_ref(),
            "{row}: {out}"
        );
    }
}

/// Once it has found the runtime, the snippet removes the labelled test containers an earlier
/// run left behind past the default max age of 600 s, and only those: a fresh one stays.
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
#[test]
fn the_container_snippet_removes_only_the_labelled_test_containers_past_their_age() {
    let (out, calls, _) = source_container_snippet(true, true, None);
    assert_eq!(calls, [labelled_listing().as_str(), "rm -f old"], "{out}");
}

/// With RIGGER_TEST_CONTAINER_MAX_AGE_S=0 every labelled test container goes, the fresh one too.
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
#[test]
fn the_container_snippet_removes_every_labelled_test_container_at_a_zero_max_age() {
    let (out, calls, _) = source_container_snippet(true, true, Some("0"));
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

/// With no runtime found the snippet lists and removes nothing.
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
#[test]
fn the_container_snippet_removes_nothing_when_it_finds_no_runtime() {
    let (out, calls, _) = source_container_snippet(false, true, Some("0"));
    assert!(calls.is_empty(), "{out}{calls:?}");
}

/// A runtime with neither a podman nor a docker CLI on PATH costs one line of output, never
/// a failed gate.
// Unix only: the stand-in podman socket is a unix socket.
#[cfg(unix)]
#[test]
fn the_container_snippet_goes_on_without_a_container_cli() {
    let (out, _, _) = source_container_snippet(true, false, Some("0"));
    assert_eq!(out.lines().count(), 1, "{out}");
}

/// `.rigger/gates/test.sh` run in the worktree `tree` - the gate's working directory - with a
/// stand-in `cargo` (`tests/fixtures/recording-cargo.sh`) that records its argv and the
/// environment it received. Returns (passed, output, what cargo recorded - empty when cargo never
/// ran).
fn run_test_gate(work: &Path, tree: &Path) -> (bool, String, String) {
    let dump = work.join("cargo.dump");
    let path = stub_path(work, "cargo", Some("recording-cargo.sh"));
    let (passed, out) = run_gate_script(
        tree,
        "test.sh",
        &[],
        &[
            ("PATH", path.as_ref()),
            ("RECORDING_CARGO_DUMP_FILE", dump.as_os_str()),
        ],
    );
    (
        passed,
        out,
        std::fs::read_to_string(&dump).unwrap_or_default(),
    )
}

/// A worktree `tree` under `work` holding the container runtime snippet `snippet`.
fn tree_with_snippet(work: &Path, snippet: &str) -> std::path::PathBuf {
    let tree = work.join("tree");
    let at = tree.join(CONTAINER_SNIPPET);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, snippet).unwrap();
    tree
}

/// A unit's worktree can predate the snippet: the script still runs every workspace crate's
/// tests, without it.
#[test]
fn the_test_script_runs_the_workspace_tests_in_a_worktree_holding_no_snippet() {
    let work = tempfile::tempdir().unwrap();
    let tree = work.path().join("tree");
    std::fs::create_dir_all(&tree).unwrap();
    let (passed, out, recorded) = run_test_gate(work.path(), &tree);
    assert!(passed, "{out}");
    assert_eq!(
        recorded.lines().next(),
        Some("ARGS:test --workspace"),
        "{out}"
    );
}

/// A snippet that is present but fails to source fails the script before any test runs, never a
/// silent run without the container runtime.
#[test]
fn the_test_script_fails_before_cargo_runs_when_its_snippet_fails_to_source() {
    let work = tempfile::tempdir().unwrap();
    let tree = tree_with_snippet(work.path(), "false\n");
    let (passed, out, recorded) = run_test_gate(work.path(), &tree);
    assert!(
        !passed,
        "a snippet that fails to source must fail the gate: {out}"
    );
    assert!(recorded.is_empty(), "cargo must not run: {recorded}");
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
    let (passed, out, recorded) = run_test_gate(work.path(), &tree);
    assert!(passed, "{out}");
    let lines: Vec<&str> = recorded.lines().collect();
    assert_eq!(lines.first(), Some(&"ARGS:test --workspace"), "{out}");
    assert!(
        lines.contains(&"SNIPPET_EXPORT=sourced"),
        "the snippet's export must reach cargo: {recorded}"
    );
}
