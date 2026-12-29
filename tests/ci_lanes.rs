//! Guard the CI invariant that EVERY feature lane stays fully gated, and that CI runs the
//! non-default lanes through the one lanes script.
//!
//! rigger ships with `symbols` and `store` as its *default* features, a deliberate
//! `--no-default-features` "grep-only" opt-out, and the pure `core` lane (`--no-default-features
//! --features core`, see `Cargo.toml`). Those are distinct `cfg` universes: code behind a feature
//! vanishes in a lane that drops it, and code only *reachable* there (a fallback path) is dead in
//! the others. Any lane can grow a lint - an unused import, dead code, a
//! `needless_return` - that `cargo build` still accepts but `cargo clippy -- -D warnings`
//! rejects, or a test that fails in that universe alone.
//!
//! So the gate battery only holds if it runs on EVERY lane. The default lane's battery - `fmt`,
//! `clippy --all-targets -D warnings`, `build` and `test` - is listed in the committed workflow
//! itself. The other two lanes run through ONE script, `.rigger/gates/lanes.sh <no-default|core>`,
//! which CI calls. The script derives the core lane's members from `cargo metadata` (every
//! workspace member that declares a `core` feature), so a new crate joins the lane without an
//! edit anywhere, and it fails a test step whose every test binary runs zero tests: a lane that
//! tests nothing is an instrument that cannot fail, never a green lane.
//!
//! Discriminating by construction. The default lane's commands are prefixes of a light-lane
//! command (which adds `--no-default-features`), so a naive substring match for the default
//! battery would be satisfied by a light-lane line. The default-lane assertions are therefore
//! ANCHORED: the matched physical line must contain the gate tokens AND must NOT contain
//! `--no-default-features` (see `assert_lane_command`'s `forbidden` arg).
//!
//! It is intentionally NOT feature-gated: it reads YAML files and runs a shell script, touching
//! no feature-gated symbol, so it runs identically in every lane that runs it.

use crate::common;
use common::repo::{repo_root, repo_text, stub_path, table_declares_key, table_lines};
use common::shell_outcome;
use std::process::Command;

/// The script CI runs each non-default feature lane through, relative to the repository root.
const LANES_SCRIPT: &str = ".rigger/gates/lanes.sh";

/// The feature lanes [`LANES_SCRIPT`] runs, by the argument that selects each.
const LANES: [&str; 2] = ["no-default", "core"];

/// The committed CI workflow, resolved from the crate manifest dir so the test is
/// CWD-independent (integration tests may run from anywhere).
fn workflow_yaml() -> serde_yaml::Value {
    let text = repo_text(".github/workflows/rust.yml");
    serde_yaml::from_str(&text)
        .unwrap_or_else(|e| panic!("CI workflow .github/workflows/rust.yml is not valid YAML: {e}"))
}

/// The steps of the named job, in order; a workflow without a `jobs.<job>.steps` sequence fails
/// the test that asked, naming the job.
fn job_steps<'a>(workflow: &'a serde_yaml::Value, job: &str) -> &'a [serde_yaml::Value] {
    workflow
        .get("jobs")
        .and_then(|j| j.get(job))
        .and_then(|j| j.get("steps"))
        .and_then(|s| s.as_sequence())
        .unwrap_or_else(|| panic!("workflow has no `jobs.{job}.steps` sequence"))
}

/// Does `step` run the action `action` (its `uses` names it, at any version)?
fn step_uses(step: &serde_yaml::Value, action: &str) -> bool {
    step.get("uses")
        .and_then(|u| u.as_str())
        .is_some_and(|u| u.starts_with(action))
}

/// Every `run:` script across the steps of the named job, concatenated. A step's
/// `run` may be a single command or a multi-line block; both flatten to text we can
/// substring-match the gate commands against.
fn job_run_scripts(workflow: &serde_yaml::Value, job: &str) -> String {
    job_steps(workflow, job)
        .iter()
        .filter_map(|step| step.get("run").and_then(|r| r.as_str()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The `with.targets` value of the named job's `dtolnay/rust-toolchain@*` step, or an empty
/// string if the job has no such step or that step declares no extra targets. Toolchain
/// targets are a step INPUT, not a `run:` script, so this reads `uses`/`with` rather than
/// `job_run_scripts`'s `run:` text.
fn job_toolchain_targets(workflow: &serde_yaml::Value, job: &str) -> String {
    job_steps(workflow, job)
        .iter()
        .find(|step| step_uses(step, "dtolnay/rust-toolchain"))
        .and_then(|step| step.get("with"))
        .and_then(|w| w.get("targets"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string()
}

/// Does `line` contain every fragment of `needles` in order? (An ordered-subsequence
/// substring match on ONE physical line, so the tokens belong to the SAME command -
/// order-tolerant matching across the whole script is too weak: `clippy` and a flag
/// could come from two different steps.)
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

/// Assert some single `run:` line contains every token of `needles` (in order) AND
/// does NOT contain `forbidden`. The `forbidden` clause is what makes a lane assertion
/// DISCRIMINATING: the default lane's commands are prefixes of the grep-only lane's (which
/// just add `--no-default-features`), so without excluding that flag the default-lane
/// assertions would be satisfied by grep-only lines and pass even if the whole default lane
/// were deleted. Pass `forbidden = None` when no anchor is needed (e.g. a
/// grep-only assertion that already requires `--no-default-features` positively).
fn assert_lane_command(script: &str, needles: &[&str], forbidden: Option<&str>, what: &str) {
    let found = script
        .lines()
        .any(|line| line_has_all(line, needles) && forbidden.is_none_or(|bad| !line.contains(bad)));
    assert!(
        found,
        "the lane must run {what}: no single command line contained \
         all of {needles:?}{}.\nScript was:\n{script}",
        match forbidden {
            Some(bad) => format!(" while NOT containing {bad:?}"),
            None => String::new(),
        }
    );
}

/// The default-feature lane must run the full gate battery: fmt check, clippy over all
/// targets with warnings denied (the `lint` job), the default `cargo build`, and the test suite
/// (the `test` job). Every feature-sensitive assertion is ANCHORED to exclude
/// `--no-default-features` so a matching grep-only line cannot vacuously satisfy it - deleting the default lane makes this test fail
/// (verified by the reviewer's lane-deletion simulation), which is the whole point of the guard.
#[test]
fn default_lane_runs_the_full_gate_battery() {
    let wf = workflow_yaml();
    let lint = job_run_scripts(&wf, "lint");
    let test = job_run_scripts(&wf, "test");
    const NO_DEFAULTS: &str = "--no-default-features";

    // `cargo fmt` takes no feature flags and runs once for both cfg universes; it never
    // carries --no-default-features, so anchoring against that flag is a no-op here but
    // keeps the assertion shape uniform across lanes.
    assert_lane_command(
        &lint,
        &["cargo fmt", "--check"],
        Some(NO_DEFAULTS),
        "cargo fmt --check",
    );
    assert_lane_command(
        &lint,
        &["cargo clippy", "--all-targets", "-D warnings"],
        Some(NO_DEFAULTS),
        "cargo clippy --all-targets -- -D warnings on the default build",
    );
    assert_lane_command(
        &test,
        &["cargo build"],
        Some(NO_DEFAULTS),
        "cargo build on the default build",
    );
    assert_lane_command(
        &test,
        &["cargo test"],
        Some(NO_DEFAULTS),
        "cargo test on the default build",
    );
}

/// CI runs both non-default lanes through the lanes script and lists no light-lane or core-lane
/// cargo command of its own: a hand-listed lane drifts from the one the lanes script runs, and a
/// hand-listed core step reaches only the package it names - the root package's `--lib` alone runs
/// zero tests, while every member crate's core-cfg tests go unrun.
#[test]
fn ci_runs_the_no_default_and_core_lanes_through_the_lanes_script() {
    let wf = workflow_yaml();
    let script = job_run_scripts(&wf, "lanes");
    for lane in LANES {
        let call = format!("sh {LANES_SCRIPT} {lane}");
        assert!(
            script.lines().any(|line| line.trim() == call),
            "the lanes job must run the {lane} lane as `{call}`.\nScript was:\n{script}"
        );
    }
    let linux = ["lint", "test", "lanes"].map(|job| job_run_scripts(&wf, job));
    let hand_listed: Vec<&str> = linux
        .iter()
        .flat_map(|script| script.lines())
        .map(str::trim)
        .filter(|line| line.starts_with("cargo ") && line.contains("--no-default-features"))
        .collect();
    assert!(
        hand_listed.is_empty(),
        "every no-default and core lane command runs through {LANES_SCRIPT}, never as a CI line \
         of its own: {hand_listed:#?}"
    );
}

/// The loop runs each non-default lane through the lanes script as a gate of its own, so a lane
/// is an instrument, never a reviewer's hand run: every implement round gates the core lane and,
/// as a gate of its own, the no-default lane's lint command - the first command the lanes script
/// derives for that lane - so a lane that stops compiling is caught at the unit that broke it,
/// and the check-in gates both lanes in full on the merged tree.
#[test]
fn the_loop_gates_the_core_lane_and_the_no_default_lint_every_round_and_both_lanes_at_check_in() {
    let cfg = common::cli::loaded_config(&repo_root());
    let lint = lanes_dry_run("no-default")
        .into_iter()
        .next()
        .expect("the no-default lane derives its lint command first");
    assert_eq!(
        cfg.workflow.stages["implement"]
            .gates
            .iter()
            .filter(|id| cfg.workflow.gates[id.as_str()].run == lint)
            .collect::<Vec<_>>(),
        ["clippy-no-default"],
        "the implement stage runs the no-default lane's lint, {lint:?}, as one gate"
    );
    let lane_gates = |stage: &str| -> Vec<String> {
        cfg.workflow.stages[stage]
            .gates
            .iter()
            .filter_map(|id| {
                let run = &cfg.workflow.gates[id].run;
                LANES
                    .iter()
                    .find(|lane| run.ends_with(&format!("sh {LANES_SCRIPT} {lane}")))
                    .map(|lane| format!("{id}={lane}"))
            })
            .collect()
    };
    assert_eq!(lane_gates("implement"), ["lane-core=core"]);
    assert_eq!(
        lane_gates("checkin"),
        ["lane-no-default=no-default", "lane-core=core"]
    );
}

/// The light lane lints every workspace target with warnings denied and runs every workspace
/// test, both without the default features - the battery the default lane runs, on the
/// grep-only `cfg` universe.
#[test]
fn the_no_default_lane_lints_and_tests_the_whole_workspace() {
    let commands = lanes_dry_run("no-default").join("\n");
    assert_lane_command(
        &commands,
        &[
            "cargo clippy",
            "--workspace",
            "--all-targets",
            "--no-default-features",
            "-D warnings",
        ],
        Some("--features"),
        "cargo clippy --workspace --all-targets --no-default-features -- -D warnings",
    );
    assert_lane_command(
        &commands,
        &["cargo test", "--workspace", "--no-default-features"],
        Some("--features"),
        "cargo test --workspace --no-default-features",
    );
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
    let commands = lanes_dry_run("core");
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

/// A lane's test step whose every test binary reports `running 0 tests` fails, in both lanes:
/// a lane that ran no test proves nothing, so it must never pass as if it had. One binary that
/// ran a test is enough to pass, and a test step that fails fails the lane whatever it ran.
#[test]
fn a_lane_test_step_whose_every_binary_runs_zero_tests_fails() {
    for lane in LANES {
        let (passed, out) = run_lane_with_stub_cargo(lane, "0", "0");
        assert!(
            !passed && out.contains("ran no test"),
            "the {lane} lane must fail a test step whose every binary ran zero tests:\n{out}"
        );
        let (passed, out) = run_lane_with_stub_cargo(lane, "2", "0");
        assert!(
            passed,
            "the {lane} lane must pass a test step in which one binary ran tests:\n{out}"
        );
        let (passed, out) = run_lane_with_stub_cargo(lane, "2", "101");
        assert!(
            !passed,
            "the {lane} lane must fail when its test step fails:\n{out}"
        );
    }
}

/// Every lane names the whole workspace: each `cargo fmt` line of the lint job carries
/// `--all`, and each `cargo clippy`, `cargo build` and `cargo test` line of the default lane and
/// of the lanes script's no-default lane carries `--workspace`. At the repository root a bare
/// `cargo clippy`, `cargo build` or `cargo test` reaches the root package alone, so a lane that
/// drops the flag still passes while no member crate's own tests run and none of its clippy
/// targets are linted. Flags are matched as whole tokens, so `--all-targets` never passes for
/// `--all`. The core lane names its members one `-p` each, pinned by
/// `the_lanes_script_names_every_member_with_a_core_feature`.
#[test]
fn every_lane_names_the_whole_workspace() {
    let wf = workflow_yaml();
    let ci = ["lint", "test"]
        .map(|job| job_run_scripts(&wf, job))
        .join("\n");
    let light = lanes_dry_run("no-default").join("\n");
    let unscoped: Vec<&str> = lines_missing_the_workspace_scope(&ci)
        .into_iter()
        .chain(lines_missing_the_workspace_scope(&light))
        .collect();
    assert!(
        unscoped.is_empty(),
        "every `cargo fmt` line of the lint job must carry `--all`, and every `cargo \
         clippy`/`cargo build`/`cargo test` line of the default and no-default lanes must carry \
         `--workspace` (a bare command at the repository root reaches the root package alone). \
         Unscoped: {unscoped:#?}"
    );
}

/// The lines of `script` that run a lane command without naming the whole workspace: a `cargo
/// fmt` without the `--all` token, or a `cargo clippy`/`cargo build`/`cargo test` without the
/// `--workspace` token.
fn lines_missing_the_workspace_scope(script: &str) -> Vec<&str> {
    script
        .lines()
        .map(str::trim)
        .filter(|line| {
            let has = |flag: &str| line.split_whitespace().any(|token| token == flag);
            if line.starts_with("cargo fmt") {
                return !has("--all");
            }
            compiles(line) && !has("--workspace")
        })
        .collect()
}

/// Does the trimmed command `line` compile the workspace on the dev profile: a `cargo clippy`,
/// `cargo build` or `cargo test`?
fn compiles(line: &str) -> bool {
    ["cargo clippy", "cargo build", "cargo test"]
        .iter()
        .any(|command| line.starts_with(command))
}

/// The commands `sh .rigger/gates/lanes.sh <lane>` derives for `lane`, run at the repository root
/// under `LANES_DRY=1`, which prints each command as a `+ <command>` line and runs none of them.
fn lanes_dry_run(lane: &str) -> Vec<String> {
    let out = Command::new("sh")
        .arg(LANES_SCRIPT)
        .arg(lane)
        .env("LANES_DRY", "1")
        .current_dir(repo_root())
        .output()
        .expect("sh must spawn");
    let (ok, text) = shell_outcome(&out);
    assert!(
        ok,
        "`LANES_DRY=1 sh {LANES_SCRIPT} {lane}` must succeed:\n{text}"
    );
    text.lines()
        .filter_map(|line| line.strip_prefix("+ "))
        .map(str::to_string)
        .collect()
}

/// `sh .rigger/gates/lanes.sh <lane>` run for real at the repository root against the stand-in
/// `cargo` (`tests/fixtures/lanes-cargo.sh`), whose first test binary runs `tests` tests and
/// whose `cargo test` exits `exit`. Returns (passed, output).
fn run_lane_with_stub_cargo(lane: &str, tests: &str, exit: &str) -> (bool, String) {
    let work = tempfile::tempdir().unwrap();
    let out = Command::new("sh")
        .arg(LANES_SCRIPT)
        .arg(lane)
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

/// A pull request waits only for what CI alone proves: the full Linux suites, `test` and `lanes`,
/// run on every event but a pull request, and every other job runs on every event. The workflow
/// triggers on a push to main, a pull request and a manual run.
#[test]
fn only_the_full_linux_suites_skip_a_pull_request() {
    let wf = workflow_yaml();
    let on: serde_yaml::Value =
        serde_yaml::from_str("{push: {branches: [main]}, pull_request: , workflow_dispatch: }")
            .expect("the expected triggers are valid YAML");
    assert_eq!(wf["on"], on, "the workflow's triggers");
    let conditions: Vec<(&str, Option<&str>)> = wf["jobs"]
        .as_mapping()
        .expect("the workflow must have a `jobs` mapping")
        .iter()
        .map(|(name, job)| {
            let condition = job.get("if").map(|c| c.as_str().unwrap_or("not a string"));
            (name.as_str().unwrap_or_default(), condition)
        })
        .collect();
    let not_on_a_pull_request = Some("github.event_name != 'pull_request'");
    assert_eq!(
        conditions,
        [
            ("lint", None),
            ("test", not_on_a_pull_request),
            ("lanes", not_on_a_pull_request),
            ("install-nolock", None),
            ("kurrentdb", None),
            ("cross-os-check", None),
        ],
        "each job and its `if:`"
    );
}

/// The CI workflow raises no test address-space cap: every test step runs under the test
/// runner's default bound (`.cargo/pidns-runner.sh`), the bound the loop's own test gate runs
/// under, so a test that needs more address space than that fails CI exactly as it fails the
/// gate - never passing CI on a raised cap the gate does not have.
#[test]
fn the_ci_workflow_raises_no_test_address_space_cap() {
    let text = repo_text(".github/workflows/rust.yml");
    let raised: Vec<(usize, &str)> = text
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("RIGGER_TEST_AS_BYTES"))
        .map(|(index, line)| (index + 1, line.trim()))
        .collect();
    assert!(
        raised.is_empty(),
        ".github/workflows/rust.yml must not name the test runner's address-space override: \
         {raised:#?}"
    );
}

/// Every CI job that compiles the workspace on the dev profile (a `cargo clippy`, `cargo build`
/// or `cargo test` step) sets `CARGO_PROFILE_DEV_DEBUG: line-tables-only` in its job env: the dev
/// profile's default full debuginfo, in every test binary of every feature lane, outgrows a
/// hosted runner's disk, while line tables keep the file:line a failing test's panic message and
/// backtrace need. `cargo install` builds the release profile, so `install-nolock` is not one.
#[test]
fn every_job_that_compiles_the_dev_profile_builds_it_with_line_tables_only() {
    let wf = workflow_yaml();
    let jobs = wf["jobs"]
        .as_mapping()
        .expect("the workflow must have a `jobs` mapping");
    let compiling: Vec<&str> = jobs
        .keys()
        .filter_map(serde_yaml::Value::as_str)
        .filter(|job| {
            job_run_scripts(&wf, job)
                .lines()
                .map(str::trim)
                .any(compiles)
        })
        .collect();
    assert!(
        !compiling.is_empty(),
        "the workflow must have a job that compiles the dev profile"
    );
    let unset: Vec<(&str, &serde_yaml::Value)> = compiling
        .into_iter()
        .map(|job| (job, &wf["jobs"][job]["env"]["CARGO_PROFILE_DEV_DEBUG"]))
        .filter(|(_, debug)| debug.as_str() != Some("line-tables-only"))
        .collect();
    assert!(
        unset.is_empty(),
        "every job that compiles the dev profile must set `CARGO_PROFILE_DEV_DEBUG: \
         line-tables-only` in its job env (job, value found): {unset:#?}"
    );
}

/// The `install-nolock` job must run `cargo install --path .` WITHOUT `--locked` and then
/// execute the resulting binary. That job is the regression guard for dependency skew on a
/// FRESH resolve (`cargo install` without `--locked` ignores Cargo.lock and re-resolves to
/// the newest versions the manifest constraints allow - exactly how an end user installs,
/// and where a transitive crate can skew forward past the version a pinned direct dependency
/// was built against). This test ensures the CI job that PROVES the resolve stays coherent
/// cannot be quietly deleted or have its teeth pulled by someone adding `--locked` (which
/// would make the install pass by reusing the committed lockfile, defeating the entire point
/// of the guard). Like the rest of this
/// file it parses the committed workflow rather than the running config, so it fails at
/// `cargo test` time - in the default lane above - if the guard erodes.
#[test]
fn install_nolock_job_runs_a_fresh_unlocked_install_and_executes_the_binary() {
    let wf = workflow_yaml();
    let script = job_run_scripts(&wf, "install-nolock");

    // The load-bearing command: a path install that re-resolves from scratch. Anchored to
    // FORBID `--locked`, because a `--locked` install reuses Cargo.lock and would never
    // exercise a fresh resolution - the exact thing this job exists to test.
    assert_lane_command(
        &script,
        &["cargo install", "--path", "."],
        Some("--locked"),
        "cargo install --path . WITHOUT --locked (a --locked install would reuse Cargo.lock \
         and never exercise a fresh resolution, defeating the dep-skew guard)",
    );

    // A clean resolve that yields a broken binary is still a regression, so the job must
    // actually run the installed executable. It lives under the temp --root the install
    // step wrote to; asserting the `bin/rigger` invocation keeps the "prove it runs" step
    // from being dropped while the install step stays.
    assert_lane_command(
        &script,
        &["/bin/rigger"],
        None,
        "execution of the freshly-installed rigger binary (so a clean resolve that produces \
         a non-working binary still fails CI)",
    );
}

/// The dedicated `kurrentdb` CI job must stay CONSISTENT with the retired feature (spec
/// 47). The adapter is compiled into every build now, so the job carries no
/// `--features kurrentdb` / `-F kurrentdb`: passing the retired feature would make cargo
/// reject the command as an unknown feature and break CI. The job must still run the
/// adapter's contract test (`eventstore::kurrentdb`) against a real KurrentDB - that
/// container-backed proxy-fidelity check is the reason the job exists, so a change that
/// drops the feature flag must not also gut the test it guards - and it must run it in the
/// crate that holds the adapter, `rigger-store-sqlite`: in the root package the same filter
/// matches no test and the job passes having run nothing. Like the rest of this file it
/// parses the committed workflow, so an inconsistency fails at `cargo test` time.
#[test]
fn kurrentdb_job_carries_no_retired_feature_flag_and_still_runs_the_contract_test() {
    let wf = workflow_yaml();
    let script = job_run_scripts(&wf, "kurrentdb");

    assert!(
        !script.contains("--features kurrentdb") && !script.contains("-F kurrentdb"),
        "the `kurrentdb` CI job must NOT pass the retired `kurrentdb` cargo feature (spec 47): the \
         feature no longer exists, so cargo would reject the command as an unknown feature.\n\
         Script was:\n{script}"
    );
    assert!(
        script.contains("eventstore::kurrentdb"),
        "the `kurrentdb` CI job must still run the adapter's contract test (`eventstore::kurrentdb`) \
         against a real KurrentDB - the container-backed proxy-fidelity check the job exists for.\n\
         Script was:\n{script}"
    );
    assert_lane_command(
        &script,
        &[
            "cargo test",
            "-p rigger-store-sqlite",
            "eventstore::kurrentdb",
        ],
        None,
        "the adapter's tests in the crate that holds them (in the root package the filter \
         matches no test)",
    );
}

/// Spec 93 criterion 3, THE BUILD EMBEDS IT: "a workflow-level install in
/// `.github/workflows/rust.yml`; no unit installs it". `crates/rigger-dash/build.rs`'s nested
/// cross-compile of `crates/console-core` for `wasm32-unknown-unknown` runs whenever the outer
/// build compiles `crates/rigger-dash/src/dash.rs`, and five jobs' cargo invocations do:
/// `lint`'s clippy, `test`'s default lane, `lanes`' `--no-default-features` lane,
/// `install-nolock`'s default-feature install and `cross-os-check`'s `cargo check --workspace --all-targets`, which runs the build
/// script of every package it checks. Each of those five jobs' own `dtolnay/rust-toolchain@*` step must
/// therefore declare the target - a job whose toolchain step lacks it would fail on a runner with
/// no target preinstalled. The `kurrentdb` job builds `rigger-store-sqlite` alone, which never
/// compiles dash.rs, and neither does `lanes`' pure `--features core` lane.
#[test]
fn every_job_that_builds_dash_installs_the_console_core_wasm_target() {
    let wf = workflow_yaml();
    for job in ["lint", "test", "lanes", "install-nolock", "cross-os-check"] {
        let targets = job_toolchain_targets(&wf, job);
        assert!(
            targets.contains("wasm32-unknown-unknown"),
            "job `{job}`'s rust-toolchain step must declare `targets: wasm32-unknown-unknown` \
             (spec 93 criterion 3: build.rs's nested cross-compile of crates/console-core \
             needs it whenever a cargo invocation compiles crates/rigger-dash/src/dash.rs, and \
             `{job}`'s cargo invocations do). Found targets: {targets:?}"
        );
    }
}

/// THE CROSS-OS CHECK (spec 125 criterion 12): CI compiles the workspace on Windows and on macOS,
/// and runs the process crate's own tests there.
/// The `cross-os-check` job's `strategy.matrix` is exactly `os: [windows-latest, macos-latest]`,
/// with no `include` or `exclude` to add or drop a leg, and its `runs-on` is that matrix value, so
/// each leg runs on its own OS. Its strategy sets `fail-fast: false`, so a red leg never cancels
/// the other before that one reports its own errors, and neither the job nor any of its steps
/// carries an `if` or a `continue-on-error`, so each leg checks and a red one fails the job. Its
/// checkout fetches full history. Each of its `run:` steps runs under `bash` on every runner and
/// exports an empty `RUSTC_WRAPPER` in its own shell before its cargo command: the empty value
/// overrides `.cargo/config.toml`'s Unix wrapper script for cargo and every nested cargo it
/// starts. The first steps run the tests of `rigger-process`, the crate whose own tests hold the
/// rows for the macOS and Windows adapters, so they run on their own OS whatever else fails to
/// compile there. One step builds them (`--no-run`, bounded by `timeout-minutes: 5`); then seven
/// steps run the `reap::` module's tests by the path a process is ended through, one step runs
/// each other module whose tests start and signal processes (`child_tree::`, `os_process::`), and
/// a last one runs every other test (`--skip` of each of those). Each group of steps ends in one
/// that runs what the group's others leave (`--skip` of their filters), so a test added to a group
/// runs in it and the steps together run each test once. Each test step runs its tests one at a
/// time (`--test-threads=1`), so libtest prints each test's name as it starts, and `--nocapture`
/// prints what each writes as it writes it. Each is bounded by `timeout-minutes: 2`, many times its
/// usual seconds, so a test that hangs ends its step with a log whose last name is that test. A
/// stall that takes the runner out keeps no log, and the step left unfinished in the job's timeline
/// is then the only name left, so no step holds many tests. The last step runs `cargo check
/// --workspace --all-targets --keep-going`, so every test that names one of those adapters compiles
/// there, and one run names every target that does not, and then the one suite of the product's own
/// that proves an OS's behaviour, `bare_rigger_hooks_resolve_periphery`. The job's wasm target is
/// pinned once, by `every_job_that_builds_dash_installs_the_console_core_wasm_target`.
#[test]
fn the_cross_os_check_job_checks_the_workspace_on_windows_and_macos() {
    const JOB: &str = "cross-os-check";
    let wf = workflow_yaml();
    let job = &wf["jobs"][JOB];
    let matrix: serde_yaml::Value = serde_yaml::from_str("os: [windows-latest, macos-latest]")
        .expect("the expected matrix is valid YAML");
    assert_eq!(
        job["strategy"]["matrix"], matrix,
        "job `{JOB}`'s matrix must be exactly `os: [windows-latest, macos-latest]`"
    );
    assert_eq!(
        job["runs-on"].as_str(),
        Some("${{ matrix.os }}"),
        "job `{JOB}` must run on its matrix value, one leg per OS"
    );
    assert_eq!(
        job["strategy"]["fail-fast"].as_bool(),
        Some(false),
        "job `{JOB}` must set `fail-fast: false`, so a red leg never cancels the other"
    );
    let steps = job_steps(&wf, JOB);
    let conditioned: Vec<(usize, &str)> = std::iter::once(job)
        .chain(steps)
        .enumerate()
        .flat_map(|(at, node)| {
            ["if", "continue-on-error"]
                .into_iter()
                .filter(move |key| node.get(key).is_some())
                .map(move |key| (at, key))
        })
        .collect();
    assert_eq!(
        conditioned,
        Vec::<(usize, &str)>::new(),
        "neither job `{JOB}` (0) nor any of its steps (1 on) may carry an `if` or a \
         `continue-on-error` (where, key): one lets a leg check nothing, the other a red leg pass"
    );
    let checkout_depths: Vec<Option<u64>> = steps
        .iter()
        .filter(|step| step_uses(step, "actions/checkout"))
        .map(|step| step["with"]["fetch-depth"].as_u64())
        .collect();
    assert_eq!(
        checkout_depths,
        [Some(0)],
        "job `{JOB}` must check out once, with `fetch-depth: 0` (full history)"
    );
    let run_steps: Vec<(Option<&str>, Option<u64>, Vec<&str>)> = steps
        .iter()
        .filter_map(|step| {
            let lines = step.get("run")?.as_str()?.lines().map(str::trim);
            Some((
                step["shell"].as_str(),
                step["timeout-minutes"].as_u64(),
                lines.filter(|line| !line.is_empty()).collect(),
            ))
        })
        .collect();
    let unwrapped = |minutes, cargo| (Some("bash"), minutes, vec!["export RUSTC_WRAPPER=", cargo]);
    let one_at_a_time = |filters: &str| {
        unwrapped(
            Some(2),
            format!("cargo test -p rigger-process --lib -- --nocapture --test-threads=1 {filters}")
                .leak(),
        )
    };
    assert_eq!(
        run_steps,
        [
            unwrapped(Some(5), "cargo test -p rigger-process --lib --no-run"),
            one_at_a_time(
                "reap::tests::ends::the_watched_end_ends reap::tests::ends::the_watched_end_freezes \
                 reap::tests::ends::the_watched_end_stops reap::tests::ends::the_watched_end_walks"
            ),
            one_at_a_time(
                "reap::tests::ends::the_watched_end_never reap::tests::ends::the_watched_end_of_a_main"
            ),
            one_at_a_time(
                "reap::tests::ends::the_watched_end --skip reap::tests::ends::the_watched_end_ends \
                 --skip reap::tests::ends::the_watched_end_freezes \
                 --skip reap::tests::ends::the_watched_end_stops \
                 --skip reap::tests::ends::the_watched_end_walks \
                 --skip reap::tests::ends::the_watched_end_never \
                 --skip reap::tests::ends::the_watched_end_of_a_main"
            ),
            one_at_a_time("reap::tests::ends::the_ --skip reap::tests::ends::the_watched_end"),
            one_at_a_time("reap::tests::ends:: --skip reap::tests::ends::the_"),
            one_at_a_time(
                "reap::tests::reap_ reap::tests::processes_rooted_under \
                 reap::tests::signal_if_unchanged"
            ),
            one_at_a_time(
                "reap:: --skip reap::tests::ends:: --skip reap::tests::reap_ \
                 --skip reap::tests::processes_rooted_under --skip reap::tests::signal_if_unchanged"
            ),
            one_at_a_time("child_tree::"),
            one_at_a_time("os_process::"),
            one_at_a_time("--skip reap:: --skip child_tree:: --skip os_process::"),
            (
                Some("bash"),
                None,
                vec![
                    "export RUSTC_WRAPPER=",
                    "cargo check --workspace --all-targets --keep-going",
                    "cargo test -p rigger --test bare_rigger_hooks_resolve_periphery",
                ],
            ),
        ],
        "job `{JOB}` must have these `run:` steps, each under `shell: bash` exporting an empty \
         `RUSTC_WRAPPER`: the process crate's tests built, then run one at a time in bounded \
         steps of few tests each, so the crate's rows run whatever else fails to compile and a \
         hung one is named by its log or its step, then `cargo check --workspace --all-targets \
         --keep-going`, so one run names every target that does not compile, and the bare-rigger \
         hook suite (shell, timeout-minutes, lines)"
    );
}
