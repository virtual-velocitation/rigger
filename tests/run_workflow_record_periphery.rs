//! Periphery for spec 220 (A RUN RECORDS THE WORKFLOW IT STARTED WITH): drives `rigger run` through
//! the real compiled binary and reads, off the run's log, the workflows the run was driven by
//! ([`rigger::run::workflow::workflows_of`]) as the project's workflow file changes under it, by an
//! edit from outside the run or by the run's own landing. A landing of a workflow that does not load
//! is driven through the conductor in `tests/run_branch_move_repin_periphery.rs`.

use crate::common;
use common::cli::{
    assert_stopped_at_the_grounder, definition_of, escalate_solo_unit, read_run_events,
    run_on_arms, run_rigger, run_starts, stopping_at_the_grounder, with_run_store, write_scaffold,
    write_workflow_fixture, NO_SPEC_ITEM, REVIEWLESS_GIT_UNIT_WORKFLOW, UNISOLATED_WORKER,
};
use common::default_scratch_root;
use common::fixtures::{commit_definitions, item_tree, temp_git_project_with_commit, write_files};

use std::path::Path;

use rigger::config::Stage;
use rigger::run::workflow::{workflows_of, RecordedStage};
use rigger::run::{current_run, effective_definition};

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

/// A workflow whose defaults reach its stages in every way the driver applies them.
const DEFAULTED: &str = "defaults:
  grounder: nop
  autonomy: auto-notify
  partition: by-blast-radius
  max_retries: 4
  speculation_width: 2
  test_author: sdet
  review: {lenses: [arch], adversary: adv, adjudicator: adj}
gates:
  ok: {run: 'true', kind: core}
stages:
  plan: {agent: planner, produces: dag}
  critique: {needs: [plan], adversary: adv, adjudicator: adj}
  implement: {needs: [critique], agent: worker, strategy: fan-out, gates: [ok], on_pass: merge}
  audit: {needs: [implement], agents: [arch], adversary: adv, adjudicator: adj}
";

/// [`DEFAULTED`]'s stages as the driver resolves them, under the workflow file's own names.
const RESOLVED: &str = "stages:
  plan: {agent: planner, produces: dag, partition: by-blast-radius, max_retries: 4}
  critique:
    {needs: [plan], adversary: adv, adjudicator: adj, partition: by-blast-radius, max_retries: 4}
  implement:
    needs: [critique]
    agent: worker
    strategy: fan-out
    gates: [ok]
    on_pass: merge
    autonomy: auto-notify
    partition: by-blast-radius
    max_retries: 4
    speculation_width: 2
    review: {lenses: [arch], adversary: adv, adjudicator: adj}
  audit:
    needs: [implement]
    agents: [arch]
    adversary: adv
    adjudicator: adj
    partition: by-blast-radius
    max_retries: 4
";

/// [`RESOLVED`] as it is read back, each stage after those it needs, the test author beside the one
/// stage whose units an agent builds.
fn defaulted() -> Vec<RecordedStage> {
    let mut stages = rigger::config_store::parse_workflow(RESOLVED)
        .unwrap()
        .stages;
    [
        ("plan", ""),
        ("critique", ""),
        ("implement", "sdet"),
        ("audit", ""),
    ]
    .map(|(name, test_author)| RecordedStage {
        name: name.to_string(),
        stage: stages.remove(name).expect("a resolved stage"),
        test_author: test_author.to_string(),
    })
    .to_vec()
}

/// A RUN FROM BEFORE THE WORKFLOW WAS RECORDED: given a run whose start carries none, when a plain
/// `rigger run` goes on with it, then it still reads as not recorded; when it goes on under a changed
/// workflow, it reads that one after, with the defaults the driver applies, its start staying not
/// recorded; and a start afresh reads its own alone.
#[test]
fn a_run_from_before_workflows_were_recorded_reads_not_recorded_until_a_changed_one_is_pinned() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    let agent = |id: &str| UNISOLATED_WORKER.replace("id: worker", &format!("id: {id}"));
    let ids = ["worker", "planner", "arch", "adv", "adj", "sdet"];
    let texts = ids.map(agent);
    let agents: Vec<(&str, &str)> = (ids.into_iter())
        .zip(texts.iter().map(String::as_str))
        .collect();
    let old = stopping_at_the_grounder(REVIEWLESS_GIT_UNIT_WORKFLOW.body);
    write_scaffold(root, &agents, &old);
    commit_definitions(root);
    let pinned = definition_of(root, root);
    with_run_store(root, |store| {
        rigger::run_store::start_fresh(store, &[], pinned.as_str(), "", "", "").unwrap();
    });
    let goes_on = |args: &[&str]| {
        assert_stopped_at_the_grounder(&run_rigger(root, args), &format!("{args:?}"));
        workflows_of(&current_run(&read_run_events(root)))
    };

    assert_eq!(goes_on(&["run"]), [None], "adopted as it was");

    let tree = item_tree(root, &default_scratch_root(root), NO_SPEC_ITEM);
    let changed = stopping_at_the_grounder(DEFAULTED);
    write_files(&tree, &[(".rigger/workflow.yml", &changed)]);
    commit_definitions(&tree);
    let went_on = goes_on(&["run", "--rebase-definition"]);
    assert_eq!(went_on, [None, Some(defaulted())], "once it went on");

    let afresh = goes_on(&["run", "--fresh"]);
    assert_eq!(afresh, [Some(defaulted())], "a start afresh");
}

/// A RUN THAT LANDS A CHANGE OF ITS OWN DEFINITION: given a run its unit's landing re-pins, when the
/// landing changed the workflow file, then the run reads the workflow it started with and the landed
/// one, in order; when it changed a prompt alone, it reads the one it started with.
#[test]
fn a_run_whose_unit_lands_a_workflow_change_reads_both_and_a_prompt_change_adds_none() {
    let landed = |name: &str, declared: Stage| {
        // The workflow sets no bound of attempts, so each stage has the built-in one.
        resolved(name, 3, declared)
    };
    let solo = landed(
        "solo",
        Stage {
            gates: vec!["ok".to_string()],
            on_pass: "merge".to_string(),
            ..Stage::default()
        },
    );
    let later = landed(
        "later",
        Stage {
            needs: vec!["solo".to_string()],
            ..Stage::default()
        },
    );
    // (what the unit edits, the line it adds there, the workflows read)
    let rows = [
        (
            ".rigger/workflow.yml",
            "  later: {needs: [solo], agent: worker}",
            vec![Some(vec![solo.clone()]), Some(vec![solo.clone(), later])],
        ),
        (
            ".rigger/agents/worker.md",
            "Edited by the unit.",
            vec![Some(vec![solo])],
        ),
    ];
    for (file, line, read) in rows {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        write_workflow_fixture(root, &REVIEWLESS_GIT_UNIT_WORKFLOW);
        commit_definitions(root);
        let started = definition_of(root, root);
        let scratch = default_scratch_root(root);
        let arm = format!("  *\"Do the unit.\"*) echo \"{line}\" >> {file} ;;\n");
        let (out, err, ok, _fake) = run_on_arms(root, &["run"], &scratch, &arm);
        assert!(ok, "{file}; stderr:\n{err}\nstdout:\n{out}");

        let recorded = read_run_events(root);
        let events = current_run(&recorded);
        let tree = item_tree(root, &scratch, NO_SPEC_ITEM);
        let now = definition_of(&tree, &tree);
        assert_ne!(now, started, "{file}: the landing changed the definition");
        assert_eq!(effective_definition(&events), now, "{file}: the pin");
        assert_eq!(workflows_of(&events), read, "{file}");
    }
}
