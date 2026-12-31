//! The core lane's script, `.rigger/gates/lanes.sh core`, does what a lane is for: it reaches every
//! workspace member that declares a `core` feature, and it fails a test step that ran no test.
//!
//! The pure `core` lane (`--no-default-features --features core`, see `Cargo.toml`) is a `cfg`
//! universe of its own: code behind a feature vanishes there, so a lint or a failing test can live
//! in it alone. The script derives the lane's members from `cargo metadata`, so a new crate joins
//! the lane without an edit anywhere, and a lane that tests nothing is an instrument that cannot
//! fail, never a green lane.
//!
//! It is intentionally NOT feature-gated: it reads manifests and runs a shell script, touching no
//! feature-gated symbol.

use crate::common;
use common::repo::{repo_root, repo_text, stub_path, table_declares_key, table_lines};
use common::shell_outcome;
use std::process::Command;

/// The script CI and the loop run the core lane through, relative to the repository root.
const LANES_SCRIPT: &str = ".rigger/gates/lanes.sh";

/// Does `line` contain every fragment of `needles` in order? (An ordered-subsequence
/// substring match on ONE physical line, so the tokens belong to the SAME command.)
fn line_has_all(line: &str, needles: &[&str]) -> bool {
    let mut rest = line;
    needles.iter().all(|needle| match rest.find(needle) {
        Some(idx) => {
            rest = &rest[idx + needle.len()..];
            true
        }
        None => false,
    })
}

/// The core lane reaches every workspace member that declares a `core` feature, derived from
/// the workspace rather than listed: each is linted under `--no-default-features --features
/// core`, over all its targets, and its library and integration tests run there too. A member
/// that ships a binary compiles only its library under `core` (THE FEATURE SPLIT gates the
/// binary, and the tests that drive it, behind `store`), so it is linted on its library alone
/// and runs no core test step.
#[test]
fn the_lanes_script_names_every_member_with_a_core_feature() {
    let members = core_members();
    assert!(
        members.len() > 1,
        "the workspace must have several members with a `core` feature, found {members:?}"
    );
    let commands = core_lane_dry_run();
    let names = |line: &str, member: &str| {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        tokens.windows(2).any(|pair| pair == ["-p", member])
    };
    let with = |prefix: &str, member: &str| -> Vec<String> {
        commands
            .iter()
            .filter(|line| line.starts_with(prefix) && names(line, member))
            .cloned()
            .collect()
    };
    for line in &commands {
        assert!(
            line_has_all(line, &["--no-default-features", "--features core"]),
            "every core-lane command runs under the core cfg: {line}"
        );
    }
    for (member, ships_binary) in &members {
        let clippy = with("cargo clippy", member);
        let tests = with("cargo test", member);
        let targets = if *ships_binary {
            "--lib"
        } else {
            "--all-targets"
        };
        assert!(
            clippy.len() == 1 && clippy[0].split_whitespace().any(|t| t == targets),
            "member `{member}` must be linted once, with `{targets}`: {commands:#?}"
        );
        assert_eq!(
            tests.len(),
            usize::from(!ships_binary),
            "member `{member}` must run its core tests exactly when it ships no binary: \
             {commands:#?}"
        );
        assert!(
            tests
                .iter()
                .all(|line| line.split_whitespace().any(|t| t == "--tests")),
            "member `{member}`'s core tests take its library and integration tests: {tests:#?}"
        );
    }
}

/// The core lane's test step fails when every test binary reports `running 0 tests`: a lane that
/// ran no test proves nothing, so it must never pass as if it had. One binary that ran a test is
/// enough to pass, and a test step that fails fails the lane whatever it ran.
#[test]
fn a_lane_test_step_whose_every_binary_runs_zero_tests_fails() {
    let (passed, out) = run_core_lane_with_stub_cargo("0", "0");
    assert!(
        !passed && out.contains("ran no test"),
        "the lane must fail a test step whose every binary ran zero tests:\n{out}"
    );
    let (passed, out) = run_core_lane_with_stub_cargo("2", "0");
    assert!(
        passed,
        "the lane must pass a test step in which one binary ran tests:\n{out}"
    );
    let (passed, out) = run_core_lane_with_stub_cargo("2", "101");
    assert!(
        !passed,
        "the lane must fail when its test step fails:\n{out}"
    );
}

/// The commands `sh .rigger/gates/lanes.sh core` derives, run at the repository root
/// under `LANES_DRY=1`, which prints each command as a `+ <command>` line and runs none of them.
fn core_lane_dry_run() -> Vec<String> {
    let out = Command::new("sh")
        .arg(LANES_SCRIPT)
        .arg("core")
        .env("LANES_DRY", "1")
        .current_dir(repo_root())
        .output()
        .expect("sh must spawn");
    let (ok, text) = shell_outcome(&out);
    assert!(
        ok,
        "`LANES_DRY=1 sh {LANES_SCRIPT} core` must succeed:\n{text}"
    );
    text.lines()
        .filter_map(|line| line.strip_prefix("+ "))
        .map(str::to_string)
        .collect()
}

/// `sh .rigger/gates/lanes.sh core` run for real at the repository root against the stand-in
/// `cargo` (`tests/fixtures/lanes-cargo.sh`), whose first test binary runs `tests` tests and
/// whose `cargo test` exits `exit`. Returns (passed, output).
fn run_core_lane_with_stub_cargo(tests: &str, exit: &str) -> (bool, String) {
    let work = tempfile::tempdir().unwrap();
    let out = Command::new("sh")
        .arg(LANES_SCRIPT)
        .arg("core")
        .current_dir(repo_root())
        .env(
            "PATH",
            stub_path(work.path(), "cargo", Some("lanes-cargo.sh")),
        )
        .env_remove("LANES_DRY")
        .env("LANES_CARGO_TESTS", tests)
        .env("LANES_CARGO_EXIT", exit)
        .output()
        .expect("sh must spawn");
    shell_outcome(&out)
}

/// Every workspace member that declares a `core` feature, by package name, with whether it ships
/// a binary (a `[[bin]]` table or a `src/main.rs`) - read from the manifests, independently of the
/// lanes script's own `cargo metadata` derivation.
fn core_members() -> Vec<(String, bool)> {
    let root = repo_text("Cargo.toml");
    let members_line = table_lines(&root, "workspace")
        .into_iter()
        .find(|line| line.trim_start().starts_with("members"))
        .expect("the root manifest lists its workspace members");
    members_line
        .split('"')
        .skip(1)
        .step_by(2)
        .filter_map(|dir| {
            let manifest = repo_text(&format!("{dir}/Cargo.toml"));
            if !table_declares_key(&manifest, "features", "core") {
                return None;
            }
            let name = table_lines(&manifest, "package")
                .into_iter()
                .find_map(|line| {
                    let value = line.trim().strip_prefix("name")?.trim().strip_prefix('=')?;
                    Some(value.trim().trim_matches('"').to_string())
                })
                .expect("every member manifest names its package");
            let ships_binary =
                manifest.contains("[[bin]]") || repo_root().join(dir).join("src/main.rs").is_file();
            Some((name, ships_binary))
        })
        .collect()
}
