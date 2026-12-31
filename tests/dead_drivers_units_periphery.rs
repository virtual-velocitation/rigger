//! Periphery for spec 313's take-over of the dead drivers' units: the built binary drives one run
//! three times, each time in a service-manager unit of its own. The first two drivers die mid-unit,
//! one after the other; the third drives the run to its end, and its reaps end what is left in the
//! unit of each, and hold apart, by name, only what runs in a unit neither of them recorded.
//!
//! The units are real control groups the test makes beneath its own, named as a scope is, since the
//! test runner's namespace (`.cargo/pidns-runner.sh`) cannot reach the user's service manager.

use crate::common;

use common::cli::{
    current_run_id_of, driver_record, fake_claude_env, install_fake_claude, release_the_unit,
    rigger_command, unit_started, write_workflow_fixture, HOLDING_WORKER_ARM, POLLS_BESIDE_A_RUN,
    REVIEWLESS_GIT_UNIT_WORKFLOW,
};
use common::fixtures::{
    commit_definitions, temp_git_project_with_commit, wait_until, wait_until_for, OwnedChild,
};
use common::witness::{Reading, Witness};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where the unified hierarchy is mounted (`cgroups(7)`).
const GROUPS: &str = "/sys/fs/cgroup";

/// A unit this test made: a control group beneath its own, named as a service manager names a scope.
/// Dropping it removes the group once every process in it has exited.
struct Unit(PathBuf);

impl Unit {
    /// A fresh unit, or why this host lets the test make none.
    fn new() -> Result<Unit, String> {
        let file = rigger_process::os_process::cgroup(std::process::id());
        let own = (file.as_deref())
            .and_then(|file| file.trim_end().strip_prefix("0::/"))
            .ok_or_else(|| format!("this process's cgroup file reads {file:?}"))?;
        let own = Path::new(GROUPS).join(own);
        let unit = tempfile::Builder::new()
            .prefix("rigger-test-")
            .suffix(".scope")
            .tempdir_in(&own)
            .map(|dir| Unit(dir.keep()))
            .map_err(|e| format!("no group can be made in {}: {e}", own.display()))?;
        // Moving a process also needs the right to write the group it leaves.
        let moved = unit.run(&Command::new("true")).output();
        match moved {
            Ok(out) if out.status.success() => Ok(unit),
            other => Err(format!("no process can be moved into a group: {other:?}")),
        }
    }

    /// The unit's path as a cgroup file names it.
    fn path(&self) -> String {
        format!("/{}", self.0.strip_prefix(GROUPS).unwrap().display())
    }

    /// The unit's name.
    fn name(&self) -> String {
        self.0.file_name().unwrap().to_str().unwrap().to_string()
    }

    /// `command`, run in this unit from its first instruction on.
    fn run(&self, command: &Command) -> Command {
        let mut inside = Command::new("sh");
        inside
            .args(["-c", "echo 0 > \"$0\" && exec \"$@\""])
            .arg(self.0.join("cgroup.procs"))
            .arg(command.get_program())
            .args(command.get_args());
        for (name, value) in command.get_envs() {
            match value {
                Some(value) => inside.env(name, value),
                None => inside.env_remove(name),
            };
        }
        if let Some(cwd) = command.get_current_dir() {
            inside.current_dir(cwd);
        }
        inside
    }

    /// A process running in this unit with its working directory at `dir`, as one a driver there
    /// left, and the witness that reads whether it runs still.
    fn left_in(&self, dir: &Path) -> (OwnedChild, Witness) {
        let mut witness = Witness::new();
        let mut shell = Command::new("sh");
        shell
            .args(["-c", &Witness::script("up; held")])
            .envs(witness.env())
            .current_dir(dir);
        let left = OwnedChild::new(self.run(&shell).spawn().expect("start what a driver left"));
        assert!(witness.wait_up(1), "the process in {} is up", self.name());
        (left, witness)
    }
}

impl Drop for Unit {
    fn drop(&mut self) {
        // A group is removed only empty, and what ran in it may still be exiting.
        if !wait_until(|| std::fs::remove_dir(&self.0).is_ok()) {
            eprintln!("the group {} was left standing", self.0.display());
        }
    }
}

/// Given two drivers of a run that died one after the other, each in a unit of its own, when the
/// next driver drives the run to its end from a third, then what is left in the worktree it reclaims
/// is ended where it runs in either dead driver's unit, and runs on, named with its unit, where it
/// runs in one neither recorded. The second driver's record names the first's unit beside its own,
/// and not one a driver before them recorded that is gone.
#[test]
fn a_driver_ends_what_two_dead_drivers_left_and_holds_apart_only_what_neither_recorded() {
    let units: Result<Vec<Unit>, String> = (0..4).map(|_| Unit::new()).collect();
    let units = match units {
        Ok(units) => units,
        Err(reason) => {
            eprintln!("SKIP: this test can make no unit here: {reason}");
            return;
        }
    };
    let [first, second, next, neither] = &units[..] else {
        unreachable!("four units were made")
    };
    let gone = Unit::new().expect("a fifth unit").path();

    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_workflow_fixture(root, &REVIEWLESS_GIT_UNIT_WORKFLOW);
    commit_definitions(root);
    let scratch = common::default_scratch_root(root);
    let (fake, path_env) = install_fake_claude(HOLDING_WORKER_ARM);
    let state = tempfile::tempdir().unwrap();
    let start = |unit: &Unit| {
        let envs = fake_claude_env(&path_env, &scratch);
        let mut driver = unit.run(&rigger_command(root, &["run"], &envs, state.path()));
        let driver = driver
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start a driver");
        OwnedChild::new(driver)
    };
    // A driver in `unit` that dies once its implementer is mid-unit, and the record it left.
    let started = unit_started(fake.path());
    let dies_in = |unit: &Unit| {
        let _ = std::fs::remove_file(&started);
        let mut driver = start(unit);
        wait_until_for(POLLS_BESIDE_A_RUN, || {
            started.exists() || !matches!(driver.child().try_wait(), Ok(None))
        });
        if !started.exists() {
            let ended = driver.into_child().wait_with_output();
            panic!("the driver must reach its implementer; it ended with {ended:?}");
        }
        drop(driver);
        let record: serde_json::Value =
            serde_json::from_str(&driver_record(root)).expect("a dead driver leaves its record");
        record
    };

    let mut record = dies_in(first);
    let run = current_run_id_of(root);
    record["earlier_units"] = serde_json::json!([gone]);
    std::fs::write(
        common::cli::rigger_file(root, "step.lock"),
        record.to_string(),
    )
    .unwrap();
    let record = dies_in(second);
    assert_eq!(
        (&record["cgroup"], &record["earlier_units"]),
        (
            &serde_json::json!(format!("0::{}\n", second.path())),
            &serde_json::json!([first.path()])
        ),
        "the second driver records its own unit and the first's, and not one that is gone"
    );

    let tree = std::fs::read_to_string(fake.path().join("bin/cwd")).unwrap();
    let tree = Path::new(tree.trim());
    let mut left = [first, second, neither].map(|unit| unit.left_in(tree));
    release_the_unit(fake.path());
    let mut driver = start(next);
    let ended = wait_until_for(POLLS_BESIDE_A_RUN, || {
        !matches!(driver.child().try_wait(), Ok(None))
    });
    assert!(ended, "the next driver drives the run to its end");
    let out = driver.into_child().wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);

    let readings = left.each_mut().map(|(_, witness)| witness.read());
    let named = [first, second, neither].map(|unit| err.contains(&unit.name()));
    assert_eq!(
        (out.status.success(), current_run_id_of(root), tree.exists()),
        (true, run, false),
        "the next driver ends the run the dead ones drove and reclaims its worktree; stderr: {err}"
    );
    assert_eq!(
        (readings, named),
        (
            [Reading::Ended, Reading::Ended, Reading::Held],
            [false, false, true]
        ),
        "what the first and the second driver left is ended, and only what neither left runs on, \
         named with its unit; stderr: {err}"
    );
}
