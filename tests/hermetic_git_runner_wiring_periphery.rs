//! SDET periphery test for spec 90 criterion 1 (hermetic test git): the REAL runner-wiring
//! path, which is the one boundary claim `tests/hermetic_test_git_audit.rs` (the implementer's
//! own Done-when audit test) does not reach.
//!
//! That file proves two things: the runner SCRIPT's own source text assigns and exports the
//! fixed git-hermeticity block, and a `git commit` given that block directly ON ITS OWN
//! `Command` (via `.env(...)`, or by inheriting whatever this process's ambient environment
//! already happens to be) beats a hostile global config. Neither is a direct, unconditional
//! proof of the WIRING itself: that `.cargo/config.toml` really routes every test binary
//! through `.cargo/pidns-runner.sh` for the target this crate actually builds and tests on, and
//! that when `cargo test` invokes a real test binary through that chain (`nice` -> `setpriv` ->
//! `unshare` -> `timeout` -> `prlimit` -> the binary), the exported block survives the whole
//! chain and lands in that binary's own ambient process environment - with the test setting
//! nothing itself. A reverted or retargeted `runner =` line, or an exec hop in the script that
//! drops exported vars, would leave every assertion in the other file green (it reads the
//! script's text directly by hardcoded path, and it sets its own env on the child it spawns) while
//! the real guarantee - "every test binary gets this, hermetically, without asking" - silently
//! stops holding. This file is itself one of "every test binary" the runner promises to cover,
//! so it can observe its own environment directly, the same way `src/worktree.rs`'s and
//! `src/conductor.rs`'s ~43 `git commit` sites (which set no identity of their own) actually do.

use crate::common;
use common::repo::repo_text;

/// The keys that keep the machine's git configuration out, and the identity + no-prompt keys
/// criterion 1 completes (spec 90's own Design text: "this spec
/// completes the block"), scoped deliberately to exclude the pre-landed environment-config
/// signing-suppression channel `tests/hermetic_test_git_audit.rs` already owns. Two reasons:
/// (1) that channel already has a stronger, more direct end-to-end proof than a plain
/// `env::var` check could add - its control/treatment pair drives a REAL `git commit` against
/// a hostile global config and shows gpg is never invoked, which an ambient-env check here
/// would only approximate; (2) that file's own `no_test_source_sets_the_signing_hermetic_variables_itself`
/// audit bans its two literal key/value tokens from appearing anywhere else under `src/` and
/// `tests/` (see decision `u90c1-audit-scope-signing-only` for the exact, deliberately narrow
/// scope) - this file does not own that channel and must not re-name either token, even in a
/// comment explaining why. Kept as an independent copy rather than shared with that file's own
/// constant - integration test files are separate binaries with no shared module here, and this
/// file proves a different claim (the wiring) so it must not couple to that file's.
const EXPECTED: [(&str, &str); 7] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_AUTHOR_NAME", "rigger-test"),
    ("GIT_AUTHOR_EMAIL", "rigger-test@localhost"),
    ("GIT_COMMITTER_NAME", "rigger-test"),
    ("GIT_COMMITTER_EMAIL", "rigger-test@localhost"),
    ("GIT_TERMINAL_PROMPT", "0"),
];

/// Criterion 1's missing half, part one: THIS test binary is itself one of "every test binary"
/// the runner promises to cover. If `cargo test` did not actually route it through
/// `.cargo/pidns-runner.sh` (a broken or reverted `.cargo/config.toml` entry, a target-triple
/// mismatch, or an `unshare`/`setpriv`/`timeout`/`prlimit` exec hop that dropped the exported
/// vars along the way) every assertion in `tests/hermetic_test_git_audit.rs` would still pass
/// in full - it never reads this process's real environment, only the runner script's source
/// text and a child process it configures by hand. This test reads `std::env::var` directly:
/// no subprocess, no simulation, no fixture - the actual ambient environment this actual test
/// process is running under, right now, as `cargo test` really invoked it.
#[test]
fn this_test_binary_actually_inherits_the_runners_fixed_git_identity_from_its_own_environment() {
    let mut missing = Vec::new();
    let mut wrong = Vec::new();
    for (key, want) in EXPECTED {
        match std::env::var(key) {
            Ok(got) if got == want => {}
            Ok(got) => wrong.push(format!("{key}: expected {want:?}, found {got:?}")),
            Err(_) => missing.push(key),
        }
    }
    assert!(
        missing.is_empty() && wrong.is_empty(),
        "this test binary's own process environment does not carry the runner's fixed \
         no-machine-config + identity + no-prompt block - either `.cargo/config.toml`'s \
         target-runner entry is not routing `cargo test` through `.cargo/pidns-runner.sh` for this target, or that \
         script's exec chain (nice/setpriv/unshare/timeout/prlimit) is dropping the exported \
         vars before reaching the test binary. missing: {missing:?}; wrong: {wrong:?}"
    );
}

/// Criterion 1's missing half, part two: the other audit test hardcodes the path
/// `.cargo/pidns-runner.sh` and reads it directly, so it would keep passing even if
/// `.cargo/config.toml` stopped pointing there at all - the script's promises would then be
/// true of a script nothing actually invokes, and part one above would start failing with no
/// test naming the real cause. This test proves the wiring on the other side: the crate's
/// `.cargo/config.toml` really does name THIS script as the runner for the triple this repo
/// builds and tests on.
#[test]
fn cargo_config_actually_wires_the_hermetic_runner_for_the_test_target() {
    let text = repo_text(".cargo/config.toml");

    let mut in_target_section = false;
    let mut runner_line = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_target_section = line == "[target.x86_64-unknown-linux-gnu]";
            continue;
        }
        if in_target_section && line.starts_with("runner") {
            runner_line = Some(line.to_string());
            break;
        }
    }
    let runner_line = runner_line.unwrap_or_else(|| {
        panic!(
            ".cargo/config.toml has no `runner = ...` entry under \
             [target.x86_64-unknown-linux-gnu] - every test binary on this target would run \
             WITHOUT the hermetic-git block (and without the pid-namespace containment spec 78 \
             requires) instead of through the vetted script"
        )
    });
    assert!(
        runner_line.contains(".cargo/pidns-runner.sh"),
        "[target.x86_64-unknown-linux-gnu]'s runner entry ({runner_line:?}) must point at \
         .cargo/pidns-runner.sh - the exact script tests/hermetic_test_git_audit.rs reads and \
         asserts the fixed git-hermeticity block against, and the exact script this file's own \
         env-inheritance test above depends on actually running under; any other target \
         silently defeats both proofs at once"
    );
}

/// A run started with `RIGGER_TMPDIR` set hands it to every agent and gate, and so to `cargo test`
/// run from either: a test that then read it would build its fixtures in that live run's scratch
/// root, and a fixture's sweep would delete the run's own files there. The runner takes it from
/// every test process, so the code a test runs in-process never reads it either.
#[test]
fn no_test_process_inherits_the_scratch_root_of_a_run() {
    assert_eq!(std::env::var_os(rigger::worktree::SCRATCH_ROOT_ENV), None);
}

/// The product, and a shell that starts it, inherit no scratch root from a test's environment
/// either, however the test is run, and take the one a test sets on the prepared command.
#[cfg(unix)]
#[test]
fn a_tests_rigger_takes_no_scratch_root_but_the_tests_own() {
    let var = rigger::worktree::SCRATCH_ROOT_ENV;
    let mut shell = std::process::Command::new("sh");
    shell.args(["-c", &format!("printf %s \"${{{var}-unset}}\"")]);
    let mut sees = |own: Option<&str>| {
        let cmd = common::unfenced(shell.env(var, "/a/live/run"));
        let out = cmd.envs(own.map(|own| (var, own))).output();
        String::from_utf8(out.unwrap().stdout).unwrap()
    };
    assert_eq!([sees(None), sees(Some("/its/own"))], ["unset", "/its/own"]);
    let courier = common::rigger_courier();
    let taken = courier.get_envs().any(|set| set == (var.as_ref(), None));
    assert!(taken, "a courier drops the inherited {var}");
}

/// Tests started at once over a cache home left stale by hours of idling each keep what they put
/// in it: the runner removes it once, before the first of them uses it, and never from under one.
#[cfg(target_os = "linux")]
#[test]
fn tests_started_at_once_over_a_stale_cache_home_never_lose_it() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("xdg-cache");
    std::fs::create_dir_all(cache.join("leftover")).unwrap();
    // The starts overlap: each has looked for stale entries before the first has removed any.
    let stand_in = tempfile::tempdir().unwrap();
    let slow_rm = common::repo::stub_path(stand_in.path(), "rm", Some("slow-rm.sh"));
    let idle = std::time::SystemTime::now() - std::time::Duration::from_secs(4 * 60 * 60);
    std::fs::File::open(&cache)
        .and_then(|dir| dir.set_modified(idle))
        .unwrap();
    let uses_it = r#"at="$XDG_CACHE_HOME/live-$0"; mkdir -p "$at" && sleep 1 && test -d "$at""#;
    let started: Vec<_> = (0..16)
        .map(|n| {
            std::process::Command::new("sh")
                .arg(common::repo::repo_root().join(".cargo/pidns-runner.sh"))
                .args(["sh", "-c", uses_it, &n.to_string()])
                .env("PATH", &slow_rm)
                .env("RIGGER_TEST_TMPDIR", tmp.path())
                // This test's own process is already inside the namespace.
                .env("RIGGER_PIDNS", "off")
                .spawn()
                .unwrap()
        })
        .collect();
    let kept: Vec<bool> = (started.into_iter())
        .map(|mut start| start.wait().unwrap().success())
        .collect();
    assert_eq!(kept, [true; 16]);
    assert!(
        !cache.join("leftover").exists(),
        "the stale cache home is removed"
    );
}
