//! Periphery (real-on-disk-config, real-git, cross-module) test for spec 92's checkin-stage
//! re-enumeration over commit `7f65c40` ("rigger's own integration commits bypass git hooks"),
//! the follow-up fix `tests/checkpoint_commit_hook_bypass_periphery.rs`'s own failing test
//! (`sdet-u92-checkin-gap12-merge-into-worktree-commit-untested`) triggered: that fix switched
//! THREE of rigger's own machine-bookkeeping commit sites to bypass a repository's git hooks
//! (`--no-verify`), all under one escalation ruling, `d-checkin-rigger-own-commits-bypass-hooks`
//! (`crates/rigger-worktree/src/worktree.rs`, `Worktree::commit`'s and
//! `Worktree::commit_checkpoint`'s own doc comments name all three by role).
//!
//! WHAT THE OTHER TWO SITES ALREADY HAVE. `a_pre_gate_attempt_commit_bypasses_an_installed_
//! refusing_hook` (the sibling periphery file above) drives a real, refusing-hook-equipped
//! `conductor::run()` for a single, conflict-free unit end to end. `Worktree::merge_into_
//! worktree`'s OWN code (`crates/rigger-worktree/src/worktree.rs`) always finalizes its `git merge
//! --no-commit --no-ff` with a separate commit regardless of whether a conflict ever arose
//! (`--no-commit` leaves `MERGE_HEAD` set even on a clean merge), so that single-unit run already
//! drives BOTH of `merge_into_worktree`'s own hook-bypass sites - its pre-merge `commit_checkpoint`
//! call AND its merge-conclusion `git commit --no-edit --no-verify` - for real, through the real
//! hook, on every unit that test lands. Confirmed by reading `merge_into_worktree` directly:
//! there is no conflict-only branch guarding the finalize commit.
//!
//! WHAT THAT LEAVES UNTESTED - THIS FILE'S OWN GAP. `Worktree::revert_on_base`
//! (`crates/rigger-worktree/src/worktree.rs`) is a separate, free-standing `pub fn`: it does NOT go
//! through `commit`/`commit_checkpoint`/`commit_with` at all, so neither the implementer's own
//! white-box `commit_checkpoint_commits_through_a_refusing_hook_while_commit_is_refused` test
//! nor the sibling periphery file above exercises its `--no-verify` flag even indirectly - a
//! future refactor could drop just this one inline flag and nothing anywhere would catch it.
//! Nothing in the diff's own three `revert_on_base_*` white-box tests
//! (`crates/rigger-worktree/src/worktree.rs`'s `mod tests`, untouched by commit `7f65c40`) installs
//! a hook either. This drives the conductor's REAL compensation path (spec 12, unit 4:
//! `RunCtx::drain_compensations` -> `Worktree::revert_on_base`) end to end through a real,
//! always-refusing `pre-commit` hook installed in the run's own repository - the seeded
//! two-unit contradiction shape `crates/rigger-conductor/src/conductor/tests.rs`'s own
//! `a_contradiction_compensates_reverts_and_re_enters_the_integrated_unit` establishes (unit-b's
//! adjudicator proves already-integrated unit-a wrong), reproduced here black-box because the
//! SDET periphery layer never edits the implementer's own `mod tests`.
//!
//! Verified RED then GREEN by hand: reverting `revert_on_base`'s `--no-verify` flag (restoring
//! `run_git(repo, &["commit", "--no-edit", "-m", message])`) makes
//! `a_compensation_revert_bypasses_an_installed_refusing_hook` fail - `run` returns an `Err`
//! carrying the hook's own refusal text (`drain_compensations` propagates `revert_on_base`'s
//! `Err` with a bare `?`), never a silent hang or a differently-shaped failure - confirming the
//! assertion is load-bearing; restoring the fix verbatim (`git diff` on `src/` clean) returns it
//! to green.
//!
//! The same path also covers a compensation with nothing left to undo (spec 208): the later unit
//! took the wrong unit's file out itself, so the revert would record no change, and an untracked
//! file or an unstaged edit in the run's checkout beside it does not make that an error.

use crate::common;

use common::fixtures::review_panel;
use common::fixtures::run_isolated as run;
use common::fixtures::test_spawn_host;
use common::fixtures::{git_ok, git_out, temp_git_project_with_commit};
use common::fixtures::{repo_with_refusing_hook, workflow_cfg};
use rigger::conductor::{
    AgentDriver, AgentResult, Deps, Error, SpawnOpts, META_COMPENSATED, STREAM,
};
use rigger::config::{AgentDef, Stage};
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Direction, Event, EventStore};
use rigger::ledger;
use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn mk_stage(name: &str, needs: Vec<String>) -> Stage {
    Stage {
        name: name.into(),
        agent: "worker".into(),
        gates: vec!["g".into()],
        on_pass: "merge".into(),
        needs,
        review: review_panel(),
        ..Default::default()
    }
}

/// The shape of the conductor's own `tests::CompDriver` (private to that module): each unit's
/// implementer writes its OWN disjoint file (so the two land with no merge conflict), unit-b's
/// then does what the test hands it, unit-a's adjudicator always approves outright, and unit-b's adjudicator approves
/// its OWN work but names already-integrated unit-a as the compensation target - the seeded
/// two-unit contradiction that drives `RunCtx::drain_compensations` -> `Worktree::revert_on_base`
/// for real.
struct CompDriver {
    /// What unit-b's implementer does beside its own file, handed its worktree.
    unit_b_also: Box<dyn Fn(&Path) + Send + Sync>,
}

impl AgentDriver for CompDriver {
    fn spawn(
        &self,
        _a: &AgentDef,
        _prompt: &str,
        opts: &SpawnOpts,
        _emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        let unit = opts.id.split('/').next().unwrap_or_default();
        if opts.id.contains("/implementer#") {
            if !opts.dir.is_empty() {
                let (file, content) = match unit {
                    "unit-a" => ("a.rs", "fn a() {}\n"),
                    _ => ("b.rs", "fn b() {}\n"),
                };
                std::fs::write(Path::new(&opts.dir).join(file), content).unwrap();
                if unit == "unit-b" {
                    (self.unit_b_also)(Path::new(&opts.dir));
                }
            }
            return Ok(AgentResult::default());
        }
        if opts.id.contains("/adjudicator#") {
            let out = if unit == "unit-b" {
                r#"{"verdict":"approve","compensate":"unit-a"}"#
            } else {
                r#"{"verdict":"approve"}"#
            };
            return Ok(AgentResult {
                output: out.into(),
                resolved_model: String::new(),
                ..Default::default()
            });
        }
        Ok(AgentResult {
            output: "reviewed the diff".into(),
            resolved_model: String::new(),
            ..Default::default()
        })
    }
}

/// Drive the two units over the repository at `repo_path`, and answer how the run ended with the
/// events it recorded.
fn run_compensation(
    repo_path: &str,
    driver: &CompDriver,
) -> (Result<ledger::RunState, Error>, Vec<Event>) {
    // unit-b needs unit-a, so unit-a integrates FIRST and unit-b's review can then prove that
    // already-integrated unit-a wrong (the ordering `drain_compensations` requires).
    let cfg = workflow_cfg(
        &["worker", "lens", "judge"],
        &[("g", "exit 0")],
        vec![
            mk_stage("unit-a", vec![]),
            mk_stage("unit-b", vec!["unit-a".into()]),
        ],
    );

    let store = Store::open(":memory:").unwrap();
    let deps = Deps {
        store: &store,
        driver,
        gates: &rigger::gate::ExecRunner,
        run_branch: common::fixtures::branch_of(repo_path),
        repo: repo_path.to_string(),
        grounder: None,
        graph: None,
        criteria: Vec::new(),
        log: &|_| {},
        check_emit: &rigger::contextgraph::check_emit,
        clone_is_gone: rigger_os::host::clone_is_gone,
        trees: &rigger_worktree::trees::GitTrees,
        definition: &rigger_config::config_store::ProjectDefinition,
        spawn_markers: &rigger_os::spawn_files::SpawnFiles,
        spawn_host: test_spawn_host(),
        code_store: None,
        context: None,
    };

    let ended = run(&cfg, &deps);
    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    (ended, events)
}

#[test]
fn a_compensation_revert_bypasses_an_installed_refusing_hook() {
    let (repo, repo_path) = repo_with_refusing_hook();

    let driver = CompDriver {
        unit_b_also: Box::new(|_| {}),
    };
    let (ended, _) = run_compensation(&repo_path, &driver);

    let rs = ended.expect(
        "the compensation revert's own commit must go through the installed refusing hook - a \
         hook refusal here would surface as a run Err (drain_compensations propagates \
         revert_on_base's Err with a bare ?), never a silent hang",
    );

    // CONVERGENCE: unit-a re-integrated after its compensation rollback; unit-b integrated.
    assert_eq!(
        rs.units["unit-a"].status,
        ledger::Status::Integrated,
        "unit-a re-integrates after its compensation rollback"
    );
    assert_eq!(
        rs.units["unit-b"].status,
        ledger::Status::Integrated,
        "unit-b integrates"
    );

    // The revert actually landed as a real, evented commit on the run branch - not merely
    // skipped because the hook silently swallowed it into a no-op.
    let log = Command::new("git")
        .arg("-C")
        .arg(&repo_path)
        .args(["log", "--pretty=%s"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&log.stdout);
    assert!(
        log.lines().any(|l| l.contains("compensate unit-a")),
        "the run branch must carry the evented revert of unit-a's integrating commit; log:\n{log}"
    );

    // And unit-a's final content is the RE-implemented tree, not merely the pre-revert one -
    // confirming the revert genuinely removed the original commit's effect before unit-a
    // re-landed it (the same file, re-created by the second implementer spawn).
    assert_eq!(
        std::fs::read_to_string(Path::new(&repo_path).join("a.rs")).unwrap(),
        "fn a() {}\n",
        "unit-a's re-integrated work must have actually landed"
    );

    drop(repo);
}

/// GIVEN unit-b lands taking unit-a's file out, and the run's checkout holds work of its own that
/// no commit records, WHEN unit-b's review proves unit-a wrong, THEN the run records unit-a's
/// compensation, makes no commit for it, leaves the other work as it was and lands unit-a again.
#[test]
fn a_compensation_with_nothing_left_to_undo_is_no_error_beside_other_work_in_the_checkout() {
    // (the work beside the compensation: the file, its text, the checkout's status with it)
    for (file, text, status) in [
        ("stray.txt", "stray\n", "?? stray.txt"),
        ("base.txt", "edited\n", "M base.txt"),
    ] {
        let repo = temp_git_project_with_commit();
        let repo_path = repo.path().to_str().unwrap().to_string();
        std::fs::write(repo.path().join("base.txt"), "base\n").unwrap();
        git_ok(&repo_path, &["add", "base.txt"]);
        git_ok(&repo_path, &["commit", "-q", "-m", "base"]);
        let beside = repo.path().join(file);
        let driver = CompDriver {
            unit_b_also: Box::new({
                let beside = beside.clone();
                move |worktree| {
                    std::fs::remove_file(worktree.join("a.rs")).unwrap();
                    std::fs::write(&beside, text).unwrap();
                }
            }),
        };

        let (ended, events) = run_compensation(&repo_path, &driver);
        let rs = ended.unwrap_or_else(|e| panic!("{file}: nothing to undo is no error: {}", e.0));

        for unit in ["unit-a", "unit-b"] {
            assert_eq!(
                rs.units[unit].status,
                ledger::Status::Integrated,
                "{file}: {unit}"
            );
        }
        assert_eq!(
            events
                .iter()
                .filter(|e| e.type_ == ledger::TYPE_UNIT_FAILED
                    && e.meta.contains_key(META_COMPENSATED))
                .count(),
            1,
            "{file}: unit-a's compensation is recorded once"
        );
        let subjects = git_out(&repo_path, &["log", "--pretty=%s"]);
        assert!(
            !subjects.contains("compensate unit-a"),
            "{file}: a revert that would record no change makes no commit:\n{subjects}"
        );
        assert_eq!(
            git_out(&repo_path, &["status", "--porcelain"]),
            status,
            "{file}: the other work stays"
        );
        assert_eq!(std::fs::read_to_string(&beside).unwrap(), text, "{file}");
        assert_eq!(
            std::fs::read_to_string(repo.path().join("a.rs")).unwrap(),
            "fn a() {}\n",
            "{file}: unit-a lands again"
        );
    }
}
