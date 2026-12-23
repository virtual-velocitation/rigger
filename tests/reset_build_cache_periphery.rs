//! Periphery (CLI) tests for spec 77, criterion 5 - the BOUNDED SHARED CACHE:
//! `rigger reset --build-cache` reclaims the shared gate build cache under the scratch root.
//!
//! What this file OWNS (criterion 5) and what it deliberately does not:
//!
//!   - OWNS: `rigger reset --build-cache` deletes a real, populated shared cache and reports
//!     the exact bytes reclaimed; it is idempotent (a second call, or a call against a project
//!     that never built anything, reports zero rather than erroring); it composes with
//!     `--runs`/`--derived` in either order; it REFUSES (non-zero exit, never blocks) while a
//!     rigger-launched shared-cache build holds the guard, and leaves the cache byte-for-byte
//!     untouched when it does; the flag is registered (parses, rejects a duplicate); it
//!     resolves a CONFIGURED `defaults.workdir` scratch root, never silently falling back to
//!     the project-relative default - the exact guard/cache-path divergence class this
//!     criterion's own prior review history was rejected over more than once; and the
//!     producer half's fault against a real project's shared cache - a real
//!     `gate::ExecRunner::run` whose guard probe fails returns the `ProbeFault` naming the
//!     guard and the OS error, runs no gate command and writes nothing into the shared cache
//!     (spec 121 criterion 19); and the same fault at the operator's surface - a `rigger run`
//!     whose deferred gate's guard probe fails exits non-zero printing that fault as the
//!     conductor's error, with no deferred verdict, nothing charged and the inline verdict
//!     kept, and the next run after the guard is fixed finishes (spec 121 criterion 19); and
//!     the lock's lifetime between the real producer and the real consumer - after
//!     `rigger gate` has run and exited, a gate command's background child, its output sent
//!     away from the gate's pipes, keeps the guard and so keeps `rigger reset --build-cache`
//!     refused with the cache untouched until it exits, and the reset reclaims the cache once
//!     it has (spec 125 criterion 10).
//!   - NOT OWNED: the exclusion PRIMITIVE's own unit-level contract
//!     (`reclaim_shared_build_cache`'s rename/idempotent-zero/busy/prompt-release behavior) -
//!     pinned in-crate beside its definition in `src/cli/mod.rs`; the PRODUCER half's OWN
//!     internal shape (how `gate::hold_shared_lock` takes the shared lock and
//!     `subprocess::inherit_on_exec` hands its descriptor across exec, the guard probe's fault
//!     decision, holding the guard SHARED for a genuinely guarded cargo invocation) - pinned in
//!     `crates/rigger-gates-shell/src/gate.rs`, `crates/rigger-process/src/subprocess.rs` and
//!     `crates/rigger-conductor/src/conductor.rs`;
//!     the probe fault's literal message - pinned in `crates/rigger-conductor/src/conductor.rs`'s
//!     `assert_probe_fault_halts_the_step`, which this file's run test prints through; and
//!     `rigger validate`'s FOOTPRINT ACCOUNTING category for this cache - spec 77 criterion 5's
//!     own surface.

use crate::common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::cli::read_run_events;
use common::cli::run_recording;
use common::cli::run_rigger;
use common::cli::temp_store_project;
use common::cli::write_workflow_fixture;
use common::cli::WorkflowFixture;
use common::cli::ISOLATED_WORKER;
use common::fixtures::build_declaring;
use common::fixtures::contended;
use common::fixtures::count_of_type;
use common::fixtures::gate_outcomes;
use common::fixtures::try_exclusive_lock;
use common::fixtures::wait_until;
use common::fixtures::write_file;
use common::git::commit_definitions;
use common::git::temp_git_project_with_commit;
use rigger::budget::BuildBudget;
use rigger::gate::{Autonomy, BuildEnv, ExecRunner, Gate, Kind, ProbeFault, Runner};

/// The shared gate build cache's entry name under the default scratch root.
const SHARED_CACHE: &str = "cargo-target";

/// The shared cache's guard lock file's entry name under the default scratch root.
const CACHE_GUARD: &str = "cargo-target.lock";

/// `entry`'s resolved path under the default scratch root of a `temp_project()` with no
/// `defaults.workdir` override (spec 89, criterion 2 - the default scratch root itself no
/// longer nests inside the repo's own `.rigger`; see [`common::default_scratch_root`]).
fn scratch_entry(root: &Path, entry: &str) -> PathBuf {
    common::default_scratch_root(root).join(entry)
}

/// Total bytes of every regular file under `path`, recursively (a missing path sizes to 0) -
/// a minimal local mirror of `main.rs::dir_size_bytes` so this black-box suite verifies the
/// printed byte count against an INDEPENDENT measurement, not the same function under test.
fn dir_bytes(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push(entry.path());
            } else if let Ok(md) = entry.metadata() {
                total += md.len();
            }
        }
    }
    total
}

#[test]
fn reset_build_cache_deletes_a_real_populated_cache_and_reports_its_bytes() {
    let project = temp_store_project();
    let root = project.path();
    let cache = scratch_entry(root, SHARED_CACHE);
    write_file(&cache.join("debug").join("a.rlib"), &[0u8; 5_000]);
    write_file(&cache.join("debug").join("b.rlib"), &[0u8; 2_500]);
    let bytes = dir_bytes(&cache);
    assert_eq!(
        bytes, 7_500,
        "sanity: the fixture itself sums to 7500 bytes"
    );

    let (out, err, ok) = run_rigger(root, &["reset", "--build-cache"]);
    assert!(
        ok,
        "reset --build-cache must succeed on a real populated cache; stderr: {err}"
    );
    assert!(
        out.contains("--build-cache:") && out.contains("7500 byte(s)"),
        "stdout must report the exact bytes reclaimed: {out:?}"
    );
    assert!(
        !cache.exists(),
        "the cache must be gone (no restore path - cargo recreates it on demand): {cache:?}"
    );
}

#[test]
fn reset_build_cache_is_idempotent_zero_report_on_a_project_that_never_built_anything() {
    let project = temp_store_project();
    let root = project.path();
    // No cache ever created at all.

    let (out, err, ok) = run_rigger(root, &["reset", "--build-cache"]);
    assert!(
        ok,
        "an absent cache must succeed with a zero report, not an error; stderr: {err}"
    );
    assert!(
        out.contains("0 byte(s)"),
        "a project that never built anything must report zero, not omit the line: {out:?}"
    );

    // Repeated call: still a clean zero, not an error - the exclusion protocol is not a
    // single-shot mechanism.
    let (out2, err2, ok2) = run_rigger(root, &["reset", "--build-cache"]);
    assert!(
        ok2,
        "repeated reset --build-cache must stay idempotent; stderr: {err2}"
    );
    assert!(
        out2.contains("0 byte(s)"),
        "the repeat must also report zero: {out2:?}"
    );
}

#[test]
fn reset_build_cache_composes_with_runs_and_derived_in_either_order() {
    let project = temp_store_project();
    let root = project.path();
    write_file(
        &scratch_entry(root, SHARED_CACHE).join("x.rlib"),
        &[0u8; 10],
    );
    let (out, err, ok) = run_rigger(root, &["reset", "--runs", "--build-cache", "--derived"]);
    assert!(
        ok,
        "--build-cache must compose freely with BOTH siblings in one invocation; stderr: {err}"
    );
    assert!(
        out.contains("--runs:") && out.contains("--build-cache:") && out.contains("--derived:"),
        "each mode's own report line must appear: {out:?}"
    );
    assert!(
        !scratch_entry(root, SHARED_CACHE).exists(),
        "the composed call must still reclaim the cache"
    );

    // The reverse order, against a freshly re-seeded cache, must succeed identically -
    // composition is order-independent.
    write_file(
        &scratch_entry(root, SHARED_CACHE).join("y.rlib"),
        &[0u8; 10],
    );
    let (_out, err, ok) = run_rigger(root, &["reset", "--build-cache", "--runs"]);
    assert!(
        ok,
        "the reverse flag order must compose identically; stderr: {err}"
    );
}

#[test]
fn reset_build_cache_flag_is_registered_and_rejects_a_duplicate() {
    let project = temp_store_project();
    let root = project.path();

    let (_out, err, ok) = run_rigger(root, &["reset", "--build-cache", "--build-cache"]);
    assert!(!ok, "a duplicate --build-cache must be refused");
    assert!(
        err.contains("more than once"),
        "the refusal must name the duplicate, not a generic parse failure: {err:?}"
    );
}

#[test]
fn reset_build_cache_is_not_dropped_when_composed_with_derived_on_a_server_backend() {
    // spec 77 Design: --build-cache carries "no backend requirement" (unlike --derived,
    // which is a sqlite-only mechanic). `--derived`'s static backend-mismatch refusal must
    // therefore never silently swallow a co-requested `--build-cache` - each mode sheds
    // only its own accumulation. Selects the server backend the same way an operator would
    // (KURRENTDB_CONN alone, rung 2 of the store-selection precedence) - unreachable is
    // fine, since `--build-cache` never opens the store at all.
    let project = temp_store_project();
    let root = project.path();
    let cache = scratch_entry(root, SHARED_CACHE);
    write_file(&cache.join("x.rlib"), &[0u8; 16]);

    let mut cmd = common::rigger_courier();
    cmd.args(["reset", "--build-cache", "--derived"])
        .current_dir(root)
        .env("RIGGER_NO_DASH", "1")
        .env(
            "KURRENTDB_CONN",
            "http://127.0.0.1:1/unreachable-on-purpose",
        );
    let state = tempfile::tempdir().expect("create a temp XDG_STATE_HOME");
    cmd.env("XDG_STATE_HOME", state.path());
    let out = cmd.output().expect("failed to spawn the rigger binary");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    // The overall command still fails (--derived is genuinely unsupported on this backend),
    // but that must not come at the cost of silently skipping the co-requested, backend-
    // independent --build-cache: its own report line must still appear, and the cache it
    // names must actually be gone.
    assert!(
        !out.status.success(),
        "the --derived half must still refuse on a server backend"
    );
    assert!(
        stdout.contains("--build-cache:"),
        "the --build-cache report must NOT be dropped by --derived's own backend refusal: \
         stdout {stdout:?} stderr {stderr:?}"
    );
    assert!(
        !cache.exists(),
        "the shared cache must actually be reclaimed, not merely reported: {cache:?}"
    );
}

#[test]
fn reset_build_cache_refuses_rather_than_waits_while_a_build_holds_the_guard() {
    // spec 77 Design: EXCLUSIVE and NON-BLOCKING - never waiting, so no build can queue
    // behind the delete. Simulate a rigger-launched shared-cache build (the guard SHARED
    // for a build's duration - `gate::ExecRunner::run`'s own shape) with a real external
    // `flock -s`, then run the real compiled binary against the identical guard path it
    // independently derives.
    let project = temp_store_project();
    let root = project.path();
    let cache = scratch_entry(root, SHARED_CACHE);
    write_file(&cache.join("debug").join("a.rlib"), &[0u8; 64]);
    let guard = scratch_entry(root, CACHE_GUARD);
    std::fs::create_dir_all(guard.parent().unwrap()).unwrap();
    std::fs::write(&guard, b"").unwrap();

    // `flock -s <path> sleep 30` forks; the locked fd is inherited by the sleep child across
    // that fork, holding a real shared flock on the guard path for the wrapper's lifetime.
    let mut holder = Command::new("flock")
        .arg("-s")
        .arg(&guard)
        .arg("sleep")
        .arg("30")
        .spawn()
        .expect("spawn an external flock holder for the fixture");

    // Wait until the external holder has actually taken the shared lock (an exclusive try-lock
    // is refused) before racing the real reset against it.
    let held = wait_until(|| try_exclusive_lock(&guard) == contended());
    assert!(
        held,
        "the external fixture holder must take the guard shared before this test proceeds"
    );

    let (out, err, ok) = run_rigger(root, &["reset", "--build-cache"]);
    let _ = holder.kill();
    let _ = holder.wait();

    assert!(
        !ok,
        "reset --build-cache must refuse while the guard is held, never wait for it"
    );
    assert!(
        err.contains("in use") || err.contains("guard"),
        "the refusal must explain WHY, not just fail silently: stdout {out:?} stderr {err:?}"
    );
    assert!(
        cache.join("debug").join("a.rlib").exists(),
        "a refused reclaim must leave the cache completely untouched"
    );
}

// Unix only: it reads or signals a process through the unix signal helpers.
#[cfg(unix)]
#[test]
fn reset_build_cache_still_refuses_when_the_guard_holders_orchestrator_died_but_the_build_lives_on()
{
    // REQUIRED FIX for spec 77 criterion 5 round 2 (adv-u77c5bsc-guard-lifetime-bound-to-
    // orchestrator-not-the-cargo-child, UPHELD on adjudication): the shared-cache guard's
    // lock must be held by the process tree that actually WRITES the cache, never merely by
    // the orchestrator that launched it - so a killed orchestrator (the exact "killed runs
    // never clean up" shape spec 77's own Problem statement targets, and the crash class the
    // driver's own liveness heartbeat exists around) must never let `reset --build-cache`
    // reclaim a cache a still-running, now-orphaned build is mid-write into.
    //
    // Simulates the lifetime of the shared lock `gate::ExecRunner::run` takes end to end with
    // real processes (mirroring this file's own `..._refuses_rather_than_waits...` test's
    // simulate-via-real-`flock` style, never re-invoking Rust code cross-process): an
    // "orchestrator" (`sh -c "... & wait"`, spawned and owned by THIS test exactly the way
    // the real rigger process is spawned and owned by whatever launches it) backgrounds
    // `flock -s -F <guard> sh -c '<script>'`, whose exec'd shell keeps the locked guard just
    // as the processes `ExecRunner::run` starts keep the shared lock `gate::hold_shared_lock`
    // takes, inherited through `subprocess::inherit_on_exec` - then blocks on `wait`,
    // mirroring `Command::output()`'s own blocking wait for its child. `&` guarantees the
    // backgrounded chain is a genuinely separate, already-forked process before the
    // orchestrator ever dies (no shell tail-call exec-replace ambiguity, unlike a bare
    // trailing `sh -c "singlecommand"`). Killing ONLY the orchestrator's own pid
    // (`Child::kill`, which signals that one pid, never a process group) must leave the
    // backgrounded flock/sh chain alive and STILL holding the guard.
    let project = temp_store_project();
    let root = project.path();
    let cache = scratch_entry(root, SHARED_CACHE);
    write_file(&cache.join("debug").join("a.rlib"), &[0u8; 64]);
    let guard = scratch_entry(root, CACHE_GUARD);
    std::fs::create_dir_all(guard.parent().unwrap()).unwrap();

    let markers = tempfile::tempdir().expect("tempdir for markers");
    let started = markers.path().join("started");
    let pidfile = markers.path().join("child.pid");
    let guard_str = guard.to_str().unwrap();
    let started_str = started.to_str().unwrap();
    let pidfile_str = pidfile.to_str().unwrap();

    // The simulated "orchestrator": backgrounds `flock -s -F <guard> sh -c '<script>'`, a gate
    // command holding the inherited shared lock, then blocks on `wait` for it - the same
    // spawn-then-block shape `Command::output()` gives the real orchestrator.
    let script = format!(
        "flock -s -F {guard_str} sh -c 'echo $$ > {pidfile_str}; touch {started_str}; \
         sleep 30' & wait"
    );
    let mut orchestrator = Command::new("sh")
        .arg("-c")
        .arg(&script)
        .spawn()
        .expect("spawn the simulated orchestrator");

    let mut started_ok = false;
    for _ in 0..400 {
        if started.exists() {
            started_ok = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert!(
        started_ok,
        "the backgrounded build must start and touch its marker"
    );
    assert_eq!(
        try_exclusive_lock(&guard),
        contended(),
        "the simulated build must actually hold the guard before this test proceeds"
    );

    // Kill ONLY the orchestrator's pid - never its process group - the exact crash shape
    // spec 77 targets: the orchestrator (standing in for the real `rigger` process) dies,
    // but a process it already forked keeps running independently.
    orchestrator
        .kill()
        .expect("SIGKILL the simulated orchestrator");
    orchestrator.wait().expect("reap the killed orchestrator");

    let child_pid: u32 = std::fs::read_to_string(&pidfile)
        .expect("the backgrounded build must have recorded its own pid")
        .trim()
        .parse()
        .expect("the recorded pid must parse as a u32");
    assert!(
        common::is_alive(child_pid),
        "the build must survive its orchestrator's death as a live orphan: pid {child_pid}"
    );
    assert_eq!(
        try_exclusive_lock(&guard),
        contended(),
        "the guard must STILL be held after the orchestrator alone died - the orphaned build \
         keeps it, the (now-dead) orchestrator never held it directly"
    );

    let (out, err, ok) = run_rigger(root, &["reset", "--build-cache"]);
    common::terminate_pid(child_pid);

    assert!(
        !ok,
        "reset --build-cache must still refuse: the guard is held by a live orphaned build, \
         even though the orchestrator that launched it is dead: stdout {out:?} stderr {err:?}"
    );
    assert!(
        err.contains("in use") || err.contains("guard"),
        "the refusal must explain WHY, not just fail silently: stdout {out:?} stderr {err:?}"
    );
    assert!(
        cache.join("debug").join("a.rlib").exists(),
        "a refused reclaim must leave the cache completely untouched"
    );
}

/// Spec 125 criterion 10, THE SHELL AND THE LOCK ARE PORTABLE, through the real producer and the
/// real consumer: GIVEN a committed project whose gate backgrounds a child with its stdout and
/// stderr sent away from the gate's pipes, and a populated shared build cache under the project's
/// scratch root, WHEN an agent runs `rigger gate g` (no driver serves the project, so the gate
/// runs over the shared cache under its guard) and the binary has exited, THEN the child still
/// holds the guard: an exclusive try-lock through a second open of it is refused, and
/// `rigger reset --build-cache` refuses with the cache byte-for-byte untouched; once the child
/// exits, the try-lock is taken and the reset reclaims the cache's exact bytes. The child waits
/// on a marker the test removes, bounded so it never outlives the test, and the test removes it
/// before asserting, so a red run never strands the child on the guard.
#[cfg(unix)]
#[test]
fn a_guarded_gates_background_child_keeps_reset_build_cache_refused_until_it_exits() {
    use common::cli::{committed_project, one_gate_workflow, rigger_in};
    use common::fixtures::{background_hold_command, git_out, wait_until_for};

    let markers = tempfile::tempdir().expect("tempdir for the hold marker");
    let hold = markers.path().join("hold");
    std::fs::write(&hold, b"").expect("write the hold marker");
    let (project, scratch) = committed_project(&one_gate_workflow(&background_hold_command(&hold)));
    let (root, scratch) = (project.path(), scratch.path());
    let cache = scratch.join(SHARED_CACHE);
    write_file(&cache.join("debug").join("a.rlib"), &[0u8; 64]);
    let guard = scratch.join(CACHE_GUARD);
    let head = git_out(root, &["rev-parse", "HEAD"]);

    let (gate_out, gate_err, gate_ok) = rigger_in(root, scratch, &["gate", "g"]);
    let held = try_exclusive_lock(&guard);
    let (busy_out, busy_err, busy_ok) = rigger_in(root, scratch, &["reset", "--build-cache"]);
    let busy_bytes = dir_bytes(&cache);
    std::fs::remove_file(&hold).expect("release the background child");
    let freed = wait_until_for(400, || try_exclusive_lock(&guard) == Ok(()));
    let (reset_out, reset_err, reset_ok) = rigger_in(root, scratch, &["reset", "--build-cache"]);

    assert_eq!(
        (gate_ok, gate_out.lines().next()),
        (true, Some(format!("PASS gate g on {head}").as_str())),
        "the gate passes on the committed tree; stderr:\n{gate_err}"
    );
    assert_eq!(
        held,
        contended(),
        "the binary has exited and its gate's background child still holds the guard"
    );
    assert_eq!(
        (
            busy_ok,
            busy_out.as_str(),
            busy_err.lines().last(),
            busy_bytes
        ),
        (
            false,
            "",
            Some(
                "rigger: reset --build-cache: the shared gate build cache is in use by a \
                 rigger-launched build (its guard lock is held); refusing rather than waiting - \
                 retry once it is idle"
            ),
            64
        ),
        "reset refuses while the child lives and leaves the cache untouched"
    );
    assert!(freed, "once the background child exits the guard is free");
    assert_eq!(
        (reset_ok, reset_out.as_str(), cache.exists()),
        (
            true,
            "--build-cache: reclaimed 64B (64 byte(s)) from the shared gate build cache\n",
            false
        ),
        "reset reclaims the cache once the child has exited; stderr:\n{reset_err}"
    );
}

/// The exclusive probe a test takes on the guard leaves it free once the probe's open closes,
/// while a copy of its descriptor lives, as one does in a process another test thread forks
/// until that process execs. A probe released only by closing its open stays held by the copy,
/// so the `rigger reset --build-cache` that follows a free probe finds the cache in use.
#[test]
fn a_taken_exclusive_probe_leaves_the_guard_free_while_a_copy_of_its_descriptor_lives() {
    use common::fixtures::exclusive_probe;

    let dir = tempfile::tempdir().expect("tempdir for the guard");
    let guard = dir.path().join(CACHE_GUARD);
    let probe = rigger::gate::open_build_cache_guard(&guard).expect("open the guard");
    let copy = probe
        .try_clone()
        .expect("the probe's descriptor duplicates");
    let taken = exclusive_probe(&probe);
    drop(probe);
    let free = try_exclusive_lock(&guard);
    drop(copy);
    assert_eq!(
        (taken, free),
        (Ok(()), Ok(())),
        "the probe takes the free guard and leaves it free while a copy of its descriptor lives"
    );
}

#[test]
fn reset_build_cache_resolves_a_configured_scratch_workdir_not_the_default_path() {
    // spec 77 criterion 5's own prior review history was rejected repeatedly over exactly
    // this divergence class: a guard/cache resolution that disagreed with a configured,
    // non-default scratch root (`RIGGER_TMPDIR`/`defaults.workdir`). `config::
    // read_scratch_workdir` exists specifically so `reset --build-cache` tracks a configured
    // `defaults.workdir` - prove it end to end through the real binary, not merely the
    // lib-level contract already pinned in tests/scratch_workdir_config.rs.
    let project = temp_store_project();
    let root = project.path();
    let scratch = tempfile::tempdir().expect("create a separate configured scratch root");
    std::fs::write(
        root.join(".rigger").join("workflow.yml"),
        format!("defaults:\n  workdir: {}\n", scratch.path().display()),
    )
    .expect("write workflow.yml with a configured defaults.workdir");

    // A decoy at the DEFAULT (unconfigured) location: present so that a bug which ignores
    // the configured workdir and falls back to the default would still find something to
    // reclaim, silently masking the divergence instead of surfacing a mismatched byte count.
    write_file(
        &scratch_entry(root, SHARED_CACHE).join("decoy.bin"),
        &[0u8; 999],
    );
    // The real cache, at the CONFIGURED scratch root - a sibling of `scratch`, never a
    // subdirectory of the project root at all.
    let real_cache = scratch.path().join("cargo-target");
    write_file(&real_cache.join("real.bin"), &[0u8; 4_321]);

    let (out, err, ok) = run_rigger(root, &["reset", "--build-cache"]);
    assert!(
        ok,
        "reset --build-cache must succeed against a configured defaults.workdir; stderr: {err}"
    );
    assert!(
        out.contains("4321 byte(s)"),
        "must report the CONFIGURED cache's exact bytes, not the default-path decoy's: {out:?}"
    );
    assert!(
        !real_cache.exists(),
        "the cache at the configured scratch root must actually be reclaimed: {real_cache:?}"
    );
    assert!(
        scratch_entry(root, SHARED_CACHE).join("decoy.bin").exists(),
        "the default-path decoy must be left completely untouched - reset must resolve the \
         CONFIGURED workdir, never silently fall back to the project-relative default"
    );
}

#[test]
fn a_gate_whose_guard_parent_cannot_be_created_faults_runs_nothing_and_writes_nothing_into_the_shared_cache(
) {
    // Spec 121 criterion 19, THE FAILED GUARD PROBE HALTS THE STEP: a guard probe that fails is
    // an infrastructure fault, never a gate that runs unguarded. Through the REAL producer
    // (`gate::ExecRunner::run`) against a real project's shared cache, holding a pre-existing
    // build: the guard's parent lies under a regular file, so the probe cannot create it, and
    // the run must return the `ProbeFault` naming the guard path and the OS error the create
    // met, never run the gate command, and leave the shared cache exactly as it was. The build
    // environment declares `CARGO_TARGET_DIR` over the gate's build cache, so a gate command that
    // did run would write into the shared cache.
    let project = temp_store_project();
    let root = project.path();
    let cache = scratch_entry(root, SHARED_CACHE);
    write_file(&cache.join("debug").join("preexisting.rlib"), &[0u8; 64]);
    let regular_file = scratch_entry(root, "not-a-directory");
    write_file(&regular_file, b"");
    let parent = regular_file.join("sub");
    let bad_guard = parent.join(CACHE_GUARD);
    let create_error = std::fs::create_dir_all(&parent).unwrap_err().to_string();

    let markers = tempfile::tempdir().expect("tempdir for markers");
    let ran = markers.path().join("ran");
    let gate = Gate {
        id: "shared-cache-probe".to_string(),
        run: format!(
            "touch {}; printf x > \"$CARGO_TARGET_DIR/written.rlib\"",
            ran.display()
        ),
        kind: Kind::Core,
        autonomy: Autonomy::AutoNotify,
        history: Vec::new(),
    };
    let got = ExecRunner.run(
        &gate,
        "",
        "",
        "",
        cache.to_str().unwrap(),
        bad_guard.to_str().unwrap(),
        "",
        &BuildEnv::declared(&build_declaring(
            &[("CARGO_TARGET_DIR", "{build_cache}")],
            0,
        ))
        .unwrap(),
        &BuildBudget::default(),
    );

    assert_eq!(
        got.map(|res| res.pass),
        Err(ProbeFault::Guard {
            guard: bad_guard.to_str().unwrap().to_string(),
            error: create_error,
        }),
        "a guard whose parent cannot be created must return the probe fault"
    );
    assert_eq!(
        (ran.exists(), dir_bytes(&cache)),
        (false, 64),
        "a faulted probe must never run the gate command nor write into the shared cache"
    );
}

/// A one-unit git workflow whose stage carries an inline core gate and a deferred gate. The
/// deferred gate runs in the run's checkout, its item's tree, and touches [`DEFERRED_GATE_RAN`]
/// there, so a test can tell whether it ran.
const DEFERRED_GATE_WORKFLOW: WorkflowFixture = WorkflowFixture {
    worker: ISOLATED_WORKER,
    body: r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
  late: { run: "touch late-ran", kind: deferred }
stages:
  solo:
    agent: worker
    gates: [ok, late]
    on_pass: merge
"#,
};

/// The file [`DEFERRED_GATE_WORKFLOW`]'s deferred gate touches in the run's checkout.
const DEFERRED_GATE_RAN: &str = "late-ran";

/// Spec 121 criterion 19, THE FAILED GUARD PROBE HALTS THE RUN, through the operator's own
/// surface: given a one-unit run whose shared build cache's guard is a directory, when the
/// operator runs `rigger run`, then the unit passes its inline gate and lands, and the run exits
/// non-zero printing exactly the probe fault for this guard path and OS error as the conductor's
/// error; the deferred gate neither runs nor records a verdict, nothing is charged or
/// misattributed to the unit and the inline verdicts stand. Once the guard is fixed, the next
/// run runs the deferred gate and finishes. The guard path and OS error are derived here,
/// independently of the probe; the fault's literal message naming both is pinned by the
/// conductor's `assert_probe_fault_halts_the_step`, so this test pins that the run prints that
/// message unchanged. The scratch root is the test's own, never the ambient one a gate run may
/// carry.
#[test]
fn a_run_whose_deferred_gate_guard_probe_fails_halts_naming_the_guard_and_the_next_run_finishes() {
    let project = temp_git_project_with_commit();
    let root = project.path();
    write_workflow_fixture(root, &DEFERRED_GATE_WORKFLOW);
    let scratch = tempfile::tempdir().expect("tempdir for the scratch root");
    let ran = common::fixtures::item_tree(root, scratch.path(), common::cli::NO_SPEC_ITEM)
        .join(DEFERRED_GATE_RAN);
    let guard = scratch.path().join(CACHE_GUARD);
    std::fs::create_dir_all(&guard).unwrap();
    let open_error = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&guard)
        .unwrap_err()
        .to_string();
    let fault = ProbeFault::Guard {
        guard: guard.to_str().unwrap().to_string(),
        error: open_error,
    };

    commit_definitions(root);
    let (out, err, ok, _fake) = run_recording(root, &["run"], scratch.path());
    assert!(!ok, "the halted run exits non-zero; stdout {out:?}");
    let printed = format!("rigger: {}", rigger::conductor::Error(fault.to_string()));
    assert_eq!(
        err.lines().rfind(|line| line.starts_with("rigger: ")),
        Some(printed.as_str()),
        "the run ends printing the probe fault as the conductor's error, naming the guard and \
         the OS error; stderr:\n{err}"
    );
    assert!(
        !ran.exists(),
        "a faulted probe never runs the deferred gate's command"
    );
    let events = read_run_events(root);
    assert_eq!(
        gate_outcomes(&events),
        vec![("ok".to_string(), true), ("ok".to_string(), true)],
        "the inline verdict and its post-merge re-gate stand and the deferred gate records none"
    );
    for (type_, count) in [
        (rigger::conductor::TYPE_DEFERRED_GATE_FAILED, 0),
        (rigger::contextgraph::TYPE_LESSON_LEARNED, 0),
        (rigger::ledger::TYPE_UNIT_FAILED, 0),
        (rigger::ledger::TYPE_UNIT_ESCALATED, 0),
        (rigger::ledger::TYPE_UNIT_INTEGRATED, 1),
    ] {
        assert_eq!(
            count_of_type(&events, type_),
            count,
            "{type_} after the halted run; events: {events:?}"
        );
    }

    std::fs::remove_dir(&guard).unwrap();
    let (out, err, ok, _fake) = run_recording(root, &["run"], scratch.path());
    assert!(
        ok,
        "with the guard fixed the next run runs the deferred gate and finishes; stdout {out:?} \
         stderr {err:?}"
    );
    assert!(ran.exists());
    assert_eq!(
        gate_outcomes(&read_run_events(root)),
        vec![
            ("ok".to_string(), true),
            ("ok".to_string(), true),
            ("late".to_string(), true)
        ],
        "the inline verdicts are replayed, never re-recorded, and the deferred gate records once"
    );
}

/// Gap 96, ONE ACCOUNTING, ONE REAPER: `rigger reset --build-cache` reclaims every class of dead
/// bytes `rigger validate`'s footprint names with this verb - a dead unit's per-unit cache, a
/// dead spawn's registered agent scratch, and unowned agent scratch - through the same accounting,
/// and leaves alone each dead dir a live process still holds, by either arm of the holder check
/// (here: an open file descriptor in this test process, and a child process whose working
/// directory is inside the dir), naming both in one line, and everything that is not dead
/// footprint (the sweep's mutation anchor).
#[test]
fn reset_build_cache_reclaims_every_dead_class_validate_accounts_and_spares_a_held_dir() {
    let project = temp_store_project();
    let root = project.path();
    let scratch = common::default_scratch_root(root);

    let dead_unit_cache = scratch.join("cargo-target-gone-unit");
    write_file(&dead_unit_cache.join("debug").join("a.rlib"), &[0u8; 1_000]);
    let held_unit_cache = scratch.join("cargo-target-held-unit");
    write_file(&held_unit_cache.join("debug").join("b.rlib"), &[0u8; 300]);
    let cwd_held_unit_cache = scratch.join("cargo-target-cwd-unit");
    write_file(
        &cwd_held_unit_cache.join("debug").join("d.rlib"),
        &[0u8; 400],
    );
    let dead_spawn_leaf = scratch
        .join("agent-scratch")
        .join("run-gone")
        .join("spawn-gone");
    write_file(&dead_spawn_leaf.join("c"), &[0u8; 200]);
    let unowned = scratch.join("agent-scratch").join("adhoc-target");
    write_file(&unowned.join("CACHEDIR.TAG"), &[0u8; 50]);
    let anchor = scratch.join("mutation-anchor").join("tip");
    write_file(&anchor, b"0123abcd\n");

    // The live holders, one per arm of the holder check: this process keeps a file inside the
    // held cache open, and a child process works inside the cwd-held cache.
    let holder = std::fs::File::open(held_unit_cache.join("debug").join("b.rlib"))
        .expect("open the held cache's file");
    let mut cwd_holder = common::fixtures::sleeper_in(&cwd_held_unit_cache.join("debug"));

    let (out, err, ok) = run_rigger(root, &["reset", "--build-cache"]);
    drop(holder);
    common::fixtures::cleanup(&mut cwd_holder);
    assert!(
        ok,
        "reset --build-cache must succeed; stdout {out:?} stderr {err:?}"
    );
    for (what, dir) in [
        ("the dead per-unit cache", &dead_unit_cache),
        ("the dead agent-scratch spawn leaf", &dead_spawn_leaf),
        ("the unowned agent scratch", &unowned),
    ] {
        assert!(
            !dir.exists(),
            "{what} must be reclaimed: {dir:?}; stdout {out:?}"
        );
    }
    assert!(
        out.contains("1000 byte(s)") && out.contains("per-unit caches"),
        "the report names each class and its measured bytes: {out:?}"
    );
    for (what, file) in [
        (
            "held by an open file",
            held_unit_cache.join("debug").join("b.rlib"),
        ),
        (
            "held by a working directory",
            cwd_held_unit_cache.join("debug").join("d.rlib"),
        ),
    ] {
        assert!(
            file.exists(),
            "a dead dir {what} is never removed: {file:?}; stdout {out:?}"
        );
    }
    assert_eq!(
        common::cli::lines_where(&out, |line| line.starts_with("--build-cache: left ")),
        vec![format!(
            "--build-cache: left 2 dead entries of per-unit caches in place - a live process \
             still holds each: {}, {}",
            cwd_held_unit_cache.display(),
            held_unit_cache.display()
        )],
        "the report names each held dir, in name order, and why it stayed: {out:?}"
    );
    assert!(
        anchor.exists(),
        "the mutation anchor is not dead footprint and must survive"
    );
}

/// Spec 113 criterion 7 (THE SPAWN-KEYED CACHE-HOME ROOT IS DELETED): given a dead spawn's
/// agent-scratch leaf and a leftover leaf of a spawn under the cache home's former
/// `rigger-mutants` root, when the operator runs `rigger reset --build-cache`, then the dead
/// agent-scratch leaf is reclaimed and the cache-home leftover is neither removed nor named in
/// the report.
#[test]
fn reset_build_cache_reclaims_dead_agent_scratch_and_never_a_cache_home_leftover() {
    let project = temp_store_project();
    let root = project.path();
    let scratch = common::default_scratch_root(root);
    let dead_spawn_leaf = scratch
        .join("agent-scratch")
        .join("run-gone")
        .join("spawn-gone");
    write_file(&dead_spawn_leaf.join("c"), &[0u8; 200]);
    let leftover = common::cache_home_mutants_leaf(&common::test_cache_home(), "spawn-gone");
    write_file(&leftover.join("d"), &[9u8; 100]);

    let (out, err, ok) = run_rigger(root, &["reset", "--build-cache"]);
    assert!(
        ok,
        "reset --build-cache must succeed; stdout {out:?} stderr {err:?}"
    );
    assert!(
        !dead_spawn_leaf.exists(),
        "the dead agent-scratch spawn leaf must be reclaimed: {dead_spawn_leaf:?}; stdout {out:?}"
    );
    assert_eq!(
        std::fs::read(leftover.join("d")).ok(),
        Some(vec![9u8; 100]),
        "the cache home's former rigger-mutants leaf must survive byte for byte; stdout {out:?}"
    );
    assert!(
        !out.contains("rigger-mutants") && !err.contains("rigger-mutants"),
        "the report must never name the cache home's former root; stdout {out:?} stderr {err:?}"
    );
}

/// Gap 96, FAIL CLOSED: when the run log cannot be read, nothing says which units and spawns
/// are live, so `rigger reset --build-cache` reclaims nothing from the per-unit and scratch
/// classes and says why - it never reads "unknown" as "every unit is dead". The holder check is
/// the second line of defence, not the first.
#[test]
fn reset_build_cache_reclaims_no_unit_or_scratch_class_when_the_run_log_is_unreadable() {
    let project = temp_store_project();
    let root = project.path();
    std::fs::write(
        common::cli::rigger_file(root, "events.db"),
        b"not a sqlite database",
    )
    .expect("corrupt the run log");
    let scratch = common::default_scratch_root(root);
    let unit_cache = scratch.join("cargo-target-maybe-live-unit");
    write_file(&unit_cache.join("debug").join("a.rlib"), &[0u8; 1_000]);
    let spawn_leaf = scratch.join("agent-scratch").join("run-x").join("spawn-x");
    write_file(&spawn_leaf.join("c"), &[0u8; 200]);

    let (out, err, ok) = run_rigger(root, &["reset", "--build-cache"]);
    assert!(
        unit_cache.join("debug").join("a.rlib").exists() && spawn_leaf.join("c").exists(),
        "an unreadable run log must reclaim nothing liveness-dependent; stdout {out:?} stderr {err:?}"
    );
    assert!(
        !ok,
        "the refusal is loud (non-zero exit); stdout {out:?} stderr {err:?}"
    );
    assert!(
        err.contains("cannot be read") && err.contains("live"),
        "the refusal names why: {err:?}"
    );
}

/// One critique run's scratch under the agent scratch root, as `rigger reset --build-cache` meets
/// it: the critic's spawns on the critique's own stream, whether the latest one's liveness marker
/// is fresh, stale or missing, and whether the reset must keep its container.
struct CritiqueScratch {
    what: &'static str,
    hash: &'static str,
    /// The attempts whose spawn recorded a result, ahead of the one in `latest`.
    ended: &'static [u32],
    /// The latest attempt and whether it recorded a result.
    latest: (u32, bool),
    marker: Marker,
    kept: bool,
}

/// The latest spawn's liveness marker.
#[derive(Clone, Copy)]
enum Marker {
    Fresh,
    /// Touched an hour ago, past the spawn's one-minute bound.
    Stale,
    Missing,
}

/// `rigger reset --build-cache` keeps the scratch of a critique whose
/// critic is live (a spawn with no result and a marker inside its bound, on any attempt) and
/// reclaims the whole container of an ended or crashed one, whatever its shape, beside a dead run's
/// spawn leaf; the live containers' bytes are never counted among the reclaimed.
#[test]
fn reset_build_cache_keeps_a_live_critiques_scratch_and_reclaims_an_ended_ones() {
    let rows = [
        CritiqueScratch {
            what: "a critique whose first critic is running",
            hash: "aaaaaaaaaaaaaaaa",
            ended: &[],
            latest: (1, false),
            marker: Marker::Fresh,
            kept: true,
        },
        CritiqueScratch {
            what: "a critique on its second attempt, the first ended",
            hash: "bbbbbbbbbbbbbbbb",
            ended: &[1],
            latest: (2, false),
            marker: Marker::Fresh,
            kept: true,
        },
        CritiqueScratch {
            what: "a critique whose critic recorded its result",
            hash: "cccccccccccccccc",
            ended: &[],
            latest: (1, true),
            marker: Marker::Fresh,
            kept: false,
        },
        CritiqueScratch {
            what: "a critique whose host died before launch",
            hash: "dddddddddddddddd",
            ended: &[],
            latest: (1, false),
            marker: Marker::Missing,
            kept: false,
        },
        CritiqueScratch {
            what: "a critique whose critic went silent past its bound",
            hash: "eeeeeeeeeeeeeeee",
            ended: &[],
            latest: (1, false),
            marker: Marker::Stale,
            kept: false,
        },
    ];
    let project = temp_store_project();
    let root = project.path();
    let scratch = common::default_scratch_root(root);
    let scratch_str = scratch.to_str().expect("a UTF-8 scratch root");
    let agent_scratch = scratch.join("agent-scratch");
    let dead_spawn_leaf = agent_scratch.join("run-gone").join("spawn-gone");
    write_file(&dead_spawn_leaf.join("c"), &[0u8; 200]);
    let mut reclaimed_bytes = 200u64;
    for row in &rows {
        let run = rigger::review::critique_unit(row.hash);
        let request = |attempt: u32| {
            (
                rigger::spawn::TYPE_SPAWN_REQUESTED,
                serde_json::json!({
                    "id": rigger::review::critique_spawn_id(row.hash, attempt),
                    "unit": run,
                    "stage": "critique",
                    "prompt": "p",
                    "max_wall_clock": 60,
                }),
            )
        };
        let result = |attempt: u32| {
            (
                rigger::spawn::TYPE_SPAWN_RESULT,
                serde_json::json!({
                    "id": rigger::review::critique_spawn_id(row.hash, attempt),
                    "output": "{\"verdict\":\"approve\"}",
                }),
            )
        };
        let (latest, answered) = row.latest;
        let mut events = Vec::new();
        for &attempt in row.ended {
            events.extend([request(attempt), result(attempt)]);
        }
        events.push(request(latest));
        if answered {
            events.push(result(latest));
        }
        common::cli::seed_critique(root, &events);
        let spawn = rigger::review::critique_spawn_id(row.hash, latest);
        let leaf = rigger::driver::replay::spawn_scratch_path(scratch_str, &run, &spawn)
            .expect("a spawn scratch path");
        write_file(&leaf.join("probe").join("f"), &[1u8; 300]);
        // A bare file beside the leaf: a shape no loop run's container has.
        write_file(&agent_scratch.join(&run).join("stray.log"), &[2u8; 40]);
        let marker =
            rigger::liveness::marker_path(scratch_str, &run, &spawn).expect("a marker path");
        match row.marker {
            Marker::Missing => {}
            Marker::Fresh | Marker::Stale => {
                write_file(&marker, b"");
                if matches!(row.marker, Marker::Stale) {
                    std::fs::File::options()
                        .write(true)
                        .open(&marker)
                        .and_then(|f| {
                            f.set_modified(
                                std::time::SystemTime::now()
                                    - std::time::Duration::from_secs(3_600),
                            )
                        })
                        .expect("age the marker");
                }
            }
        }
        if !row.kept {
            reclaimed_bytes += 340;
        }
    }

    let (out, err, ok) = run_rigger(root, &["reset", "--build-cache"]);
    assert!(
        ok,
        "reset --build-cache must succeed; stdout {out:?} stderr {err:?}"
    );
    assert!(
        !dead_spawn_leaf.exists(),
        "the dead run's spawn leaf must be reclaimed: {dead_spawn_leaf:?}; stdout {out:?}"
    );
    for row in &rows {
        let container = agent_scratch.join(rigger::review::critique_unit(row.hash));
        if row.kept {
            assert_eq!(
                dir_bytes(&container),
                340,
                "{}: its scratch must be kept whole; stdout {out:?}",
                row.what
            );
        } else {
            assert!(
                !container.exists(),
                "{}: its whole container must be reclaimed: {container:?}; stdout {out:?}",
                row.what
            );
        }
    }
    assert!(
        out.contains(&format!(
            "({reclaimed_bytes} byte(s)) from registered scratch roots"
        )),
        "the reclaimed bytes are the dead leaf and the ended critiques' containers alone: {out:?}"
    );
    assert!(
        !out.contains("from unowned agent scratch"),
        "a critique's container is never unowned agent scratch: {out:?}"
    );
}
