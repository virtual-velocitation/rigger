//! Periphery for spec 220 (A RUN RECORDS THE WORKFLOW IT STARTED WITH): drives `rigger run` through
//! the real compiled binary and reads, off the run's log, the workflows the run was driven by
//! ([`rigger::run::workflow::workflows_of`]) as the project's workflow file changes under it. The
//! run's own landing of a changed workflow is driven in `tests/run_branch_move_repin_periphery.rs`.

use crate::common;
use common::cli::{escalate_solo_unit, read_run_events, run_on_arms, run_starts, NO_SPEC_ITEM};
use common::default_scratch_root;
use common::fixtures::{commit_definitions, item_tree, temp_git_project_with_commit, write_files};

use std::path::Path;

use rigger::config::Stage;
use rigger::run::current_run;
use rigger::run::workflow::{workflows_of, RecordedStage};

/// The one-stage workflow of the run's start with a stage after it, whose name comes first, and
/// another remediation bound.
const CHANGED: &str = r#"defaults:
  grounder: nop
  max_retries: 2
gates:
  red: { run: "false", kind: core }
stages:
  solo:
    agent: worker
    gates: [red]
    on_pass: merge
  again:
    needs: [solo]
    agent: worker
"#;

/// The stage `name` as the driver resolves it: worked by the worker, one candidate at a time, over at
/// most `max_retries` attempts, with what `declared` sets.
fn resolved(name: &str, max_retries: u32, declared: Stage) -> RecordedStage {
    RecordedStage {
        name: name.to_string(),
        stage: Stage {
            name: name.to_string(),
            agent: "worker".to_string(),
            speculation_width: 1,
            max_retries,
            ..declared
        },
        test_author: String::new(),
    }
}

fn solo(max_retries: u32) -> RecordedStage {
    let declared = Stage {
        gates: vec!["red".to_string()],
        on_pass: "merge".to_string(),
        ..Stage::default()
    };
    resolved("solo", max_retries, declared)
}

/// Run `rigger` with `args` at `root`, its worker writing a change, and assert it drove the run to
/// its end.
fn drives(root: &Path, args: &[&str]) {
    let arm = "  *\"Do the unit.\"*) echo \"pub fn work() {}\" >> work.rs ;;\n";
    let (out, err, ok, _fake) = run_on_arms(root, args, &default_scratch_root(root), arm);
    assert!(ok, "{args:?}; stderr:\n{err}\nstdout:\n{out}");
}

/// A RUN SAYS WHICH WORKFLOWS DROVE IT: given a run started under one workflow, when its item's
/// workflow file changes, then the run still reads the one it started with; when it goes on under
/// the changed one with `--rebase-definition`, it reads both, in order; and a start afresh reads the
/// changed one alone.
#[test]
fn a_run_reads_the_workflow_it_started_with_and_each_it_went_on_under() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    let read = || workflows_of(&current_run(&read_run_events(root)));
    let started = vec![Some(vec![solo(1)])];
    let after_solo = Stage {
        needs: vec!["solo".to_string()],
        ..Stage::default()
    };
    let changed = vec![Some(vec![solo(2), resolved("again", 2, after_solo)])];

    escalate_solo_unit(root);
    assert_eq!(read(), started, "as it started");

    let tree = item_tree(root, &default_scratch_root(root), NO_SPEC_ITEM);
    write_files(&tree, &[(".rigger/workflow.yml", CHANGED)]);
    commit_definitions(&tree);
    assert_eq!(read(), started, "once the file changed");

    drives(root, &["run", "--rebase-definition"]);
    let both = [started, changed.clone()].concat();
    assert_eq!(read(), both, "once it went on");
    assert_eq!(run_starts(root).len(), 1, "it is the same run");

    drives(root, &["run", "--fresh"]);
    assert_eq!(read(), changed, "a start afresh");
}
