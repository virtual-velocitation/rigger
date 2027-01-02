//! Periphery tests for spec 78's TEST HELPER (`tests/common/mod.rs::terminate_pid`/`is_alive`,
//! plus spec 62's `stop_pid` and the `OwnedPid` guard that ends a process through
//! `terminate_pid`), the sanctioned test-side signal calls, and the guard behavior
//! every other suite's converted call sites (formerly `tests/cli.rs::reap_pid`, formerly a
//! shelled-out probe/termination pair in `tests/reset_build_cache_periphery.rs`, and `stop_pid`'s
//! own two HELD-PORT DIAGNOSIS fixture call sites in `tests/cli.rs`) now depend on.
//!
//! `common::mod.rs` is compiled into every suite that declares `mod common;` but has no
//! `#[cfg(test)]` module of its own, so no suite exercises its CONTRACT directly today - this
//! file is that contract's home: the pid-0/pid-1/own-pid refusals, that the happy path actually
//! reaches and ends a real process this test holds no `Child` handle to (exactly the shape every
//! converted call site uses it in), and - closing a gap a `sleep`-only fixture cannot see - that
//! termination is genuinely SIGKILL rather than a SIGTERM that merely happens to also end a
//! non-trapping target, mirroring the identical proof `crates/rigger-os/src/reap.rs`'s own
//! periphery suites (`tests/spawn_scratch_reap_authorized_root_periphery.rs` and its sibling)
//! already run for the production reaper's SIGKILL escalation stage.

use crate::common;

use common::fixtures::cleanup;
use common::wait_until;
use std::path::Path;
use std::process::{Child, Command};

/// Spawn a real, long-lived `sleep` - the test signals it ONLY by its bare pid through
/// [`common::terminate_pid`], never through this returned `Child`'s own `kill`, mirroring how
/// every converted call site (a detached dash read back from a marker file, an orphaned build
/// read back from a pidfile) uses the helper: it has no handle, only a number.
fn spawn_sleeper() -> Child {
    Command::new("sleep")
        .arg("300")
        .spawn()
        .expect("spawn a sleeper fixture")
}

/// Spawn a long-lived process that IGNORES SIGTERM, so only SIGKILL (uncatchable, unblockable)
/// can end it - a target `sleep` cannot discriminate a correct SIGKILL from a wrong-but-still-
/// fatal SIGTERM. Mirrors the fixture already established in
/// `tests/spawn_scratch_reap_authorized_root_periphery.rs` and its sibling, for the same
/// reason: proving the SIGKILL-specific promise, not merely that "some signal" ended the target -
/// but touches `ready_marker` only AFTER the trap is installed, so the caller can wait for that
/// mark rather than race the shell's own startup: a signal sent before the trap statement has
/// run kills the process via SIGTERM's DEFAULT disposition, which would look identical to a
/// true SIGTERM-vs-SIGKILL failure without actually proving one (caught empirically: a
/// same-instant signal after spawn killed this exact fixture in ~25ms via signal 15, before the
/// unmarked version of this fixture ever reached its own `trap` statement).
fn spawn_sigterm_ignorer(ready_marker: &Path) -> Child {
    Command::new("sh")
        .arg("-c")
        .arg(format!(
            "trap '' TERM; touch {}; while :; do sleep 1; done",
            shell_quote(ready_marker)
        ))
        .spawn()
        .expect("spawn a SIGTERM-ignoring fixture process")
}

/// Single-quote `path` for safe interpolation into the `sh -c` argument above (tempdir paths
/// contain no single quotes, but escaping properly rather than assuming that keeps this
/// fixture correct even if the temp-path format ever changes).
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

#[test]
fn terminate_pid_ends_a_real_process_it_holds_no_child_handle_to() {
    let mut child = spawn_sleeper();
    let pid = child.id();
    assert!(
        common::is_alive(pid),
        "the freshly spawned fixture must be alive before termination"
    );

    common::terminate_pid(pid);

    let died = wait_until(|| matches!(child.try_wait(), Ok(Some(_))));
    // cleanup() never leaks the fixture regardless of the assertion outcome below, and never
    // blocks indefinitely the way a bare child.wait() would if terminate_pid regressed.
    cleanup(&mut child);
    assert!(
        died,
        "terminate_pid must actually end pid {pid} within the timeout"
    );
    assert!(
        !common::is_alive(pid),
        "the pid must read as dead once terminate_pid has ended it"
    );
}

#[test]
fn terminate_pid_uses_sigkill_not_sigterm() {
    // terminate_pid's own doc comment promises it "SIGKILLs via the internal rustix syscall" -
    // a specific signal, not merely "some signal that ends the target". A plain `sleep` dies
    // to SIGTERM too, so `terminate_pid_ends_a_real_process_it_holds_no_child_handle_to` above
    // cannot tell a correct SIGKILL apart from a regression to SIGTERM; a SIGTERM-ignoring
    // fixture can, the same way every sibling reap-periphery test in this tree already proves
    // the production reaper's own SIGKILL escalation stage.
    let ready_dir = tempfile::tempdir().unwrap();
    let ready_marker = ready_dir.path().join("trap-installed");
    let mut child = spawn_sigterm_ignorer(&ready_marker);
    let pid = child.id();
    assert!(
        common::is_alive(pid),
        "the freshly spawned fixture must be alive before termination"
    );
    assert!(
        wait_until(|| ready_marker.exists()),
        "precondition: the fixture must have installed its SIGTERM trap (signalled by its own \
         marker touch) before this test signals it - signalling any earlier would race the \
         shell's startup and could kill it via SIGTERM's default disposition instead of \
         actually exercising the trap, proving nothing about terminate_pid's own signal choice"
    );

    common::terminate_pid(pid);

    let died = wait_until(|| matches!(child.try_wait(), Ok(Some(_))));
    // cleanup() never leaks the fixture regardless of the assertion outcome below, and never
    // blocks indefinitely the way a bare child.wait() would if terminate_pid regressed to
    // SIGTERM (which this fixture ignores) - see cleanup()'s own doc comment.
    cleanup(&mut child);
    assert!(
        died,
        "terminate_pid must end pid {pid} even though it ignores SIGTERM - a regression to \
         SIGTERM here would leave this fixture running forever and this assertion would time \
         out instead of failing fast"
    );
}

#[test]
fn terminate_pid_on_an_already_exited_pid_is_a_silent_no_op() {
    // "ignores ESRCH" (spec 78, THE TEST HELPER): calling it a SECOND time, after the target
    // has already exited, must never panic - the target being gone is exactly the state a
    // "make sure this is dead" caller wants.
    let mut child = spawn_sleeper();
    let pid = child.id();
    common::terminate_pid(pid);
    assert!(wait_until(|| matches!(child.try_wait(), Ok(Some(_)))));
    let _ = child.wait();

    common::terminate_pid(pid); // must not panic
}

/// A dropped [`common::OwnedPid`] whose pid still carries the start time it was read with ends
/// that process through [`common::terminate_pid`], so by SIGKILL exactly.
#[test]
fn a_dropped_owned_pid_ends_its_process_by_sigkill() {
    use std::os::unix::process::ExitStatusExt;
    let mut child = spawn_sleeper();

    drop(common::OwnedPid::new(child.id()));

    let died = wait_until(|| matches!(child.try_wait(), Ok(Some(_))));
    let signal = child.try_wait().ok().flatten().and_then(|s| s.signal());
    // cleanup() never leaks the fixture regardless of the assertion outcome below.
    cleanup(&mut child);
    assert_eq!(
        (died, signal),
        (true, Some(9)),
        "a dropped owned pid ends its process by SIGKILL"
    );
}

/// A dropped [`common::OwnedPid`] whose pid no longer carries the start time it was read with, as
/// a pid recycled onto another process reads, leaves that process running: the drop re-reads the
/// witness and refuses a pid whose start time moved. The half-second bound is the wait a wrongly
/// ended process would need to be seen gone.
#[test]
fn a_dropped_owned_pid_whose_start_time_moved_leaves_its_process_running() {
    let mut child = spawn_sleeper();
    let started = rigger::reap::pid_starttime(child.id()).expect("the sleeper's start time");

    drop(common::OwnedPid::with_witness(child.id(), started + 1));

    let ended = common::fixtures::wait_until_for(20, || matches!(child.try_wait(), Ok(Some(_))));
    // cleanup() never leaks the fixture regardless of the assertion outcome below.
    cleanup(&mut child);
    assert!(!ended, "a pid whose start time moved is never ended");
}

#[test]
fn is_alive_is_false_for_a_pid_that_was_never_a_real_process() {
    // Mirrors `send_signal`'s own liveness twin in `crates/rigger-os/src/reap.rs`: a bogus pid
    // answers `false`, never errors or panics.
    assert!(!common::is_alive(u32::MAX));
}

rigger::test_cases! {
    // Pid 0 can never coincide with this (or any) process's own pid, so this message is
    // deterministic regardless of whether the namespace runner is in effect.
    #[should_panic(expected = "not a real process")]
    terminate_pid_refuses_pid_zero: common::terminate_pid(0);
}

rigger::test_cases! {
    // Always panics, but WHICH message fires is environment-dependent: under
    // `.cargo/pidns-runner.sh` (spec 78, THE NAMESPACE RUNNER) this test binary itself runs
    // as pid 1 of its own namespace, so pid 1 IS this process's own pid there (the "own pid"
    // message); outside the namespace (`RIGGER_PIDNS=off`) it is refused as "not a real
    // process" instead. `terminate_pid_refuses_its_callers_own_pid` below pins the "own pid"
    // message deterministically via `std::process::id()`, and
    // `terminate_pid_refuses_pid_zero` above pins "not a real process" deterministically via
    // a pid that can never be anyone's own - between the two, both messages are proven.
    #[should_panic]
    terminate_pid_refuses_pid_one: common::terminate_pid(1);
}

rigger::test_cases! {
    #[should_panic(expected = "own pid")]
    terminate_pid_refuses_its_callers_own_pid: common::terminate_pid(std::process::id());
}

// --- stop_pid: same guard contract as terminate_pid, plus its own false-return-on-delivery-
// failure contract (adj-u62c3r7-verdict-reject-stop-pid-untested: stop_pid shipped with zero
// dedicated tests - its only two call sites in tests/cli.rs both feed it a pid the test just
// confirmed live, so neither the guard-panic paths nor the false-return path were ever
// exercised). These four mirror the four terminate_pid guard tests above exactly, proving
// stop_pid's independently-duplicated (now shared, via validated_target_pid) guard behaves
// identically, plus one stop_pid-specific test for its bool return contract that terminate_pid
// (a void, best-effort ESRCH-ignoring function) has no analog of.

rigger::test_cases! {
    // Pid 0 can never coincide with this (or any) process's own pid, so this message is
    // deterministic regardless of whether the namespace runner is in effect - mirrors
    // terminate_pid_refuses_pid_zero exactly.
    #[should_panic(expected = "not a real process")]
    stop_pid_refuses_pid_zero: common::stop_pid(0);
}

rigger::test_cases! {
    // Always panics, but WHICH message fires is environment-dependent (see
    // terminate_pid_refuses_pid_one's own comment for why); stop_pid_refuses_its_callers_own_pid
    // below pins the "own pid" message deterministically, and stop_pid_refuses_pid_zero above
    // pins "not a real process" deterministically - between the two, both messages are proven
    // for stop_pid the same way they already are for terminate_pid.
    #[should_panic]
    stop_pid_refuses_pid_one: common::stop_pid(1);
}

rigger::test_cases! {
    #[should_panic(expected = "own pid")]
    stop_pid_refuses_its_callers_own_pid: common::stop_pid(std::process::id());
}

#[test]
fn stop_pid_on_an_already_exited_pid_returns_false() {
    // Unlike terminate_pid's silent SIGKILL-ESRCH ignore, stop_pid's own doc comment promises
    // it reports delivery failure via its bool return ("a caller with no Child handle to
    // inspect ... has no other way to notice a delivery failure"). SIGSTOP against a target
    // that has already exited is exactly that failure case - the kernel has nothing left to
    // signal, so the underlying kill_process call errs and stop_pid must return false rather
    // than panicking or reporting a false success. This is the false-return
    // (signal-delivery-failed) path the round-7 adjudication named as unexercised.
    let mut child = spawn_sleeper();
    let pid = child.id();
    common::terminate_pid(pid);
    assert!(
        wait_until(|| matches!(child.try_wait(), Ok(Some(_)))),
        "precondition: the fixture must actually exit before stop_pid is asked to signal it"
    );
    let _ = child.wait();

    assert!(
        !common::stop_pid(pid),
        "stop_pid must return false when the target has already exited, not panic or report a \
         false success"
    );
}
