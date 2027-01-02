//! Rigger's verification discipline: a gate is a command, and it yields compact
//! evidence (never a raw log). The domain's `Runner` is the interface; `ExecRunner` is the adapter.

use std::collections::BTreeMap;
use std::process::Command;

use crate::budget::AcquireSlot;
use crate::subprocess::{find_executable, inherit_on_exec, session_dir, shell_command, SearchPath};

pub use rigger_domain::gate::*;

/// Sets a [`SiteEnv`]'s variables on a process.
trait SetOnCommand {
    /// Set every pair on `cmd`.
    fn apply(&self, cmd: &mut Command);
}

impl SetOnCommand for SiteEnv {
    fn apply(&self, cmd: &mut Command) {
        for (k, v) in &self.vars {
            cmd.env(k, v);
        }
    }
}

/// One requirement a gate declares, resolved: the `requires` entry as written (`name`) and the
/// absolute path of the executable it resolved to (`at`) - spec 113, A GATE DECLARES WHAT IT
/// REQUIRES.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedRequirement {
    pub name: String,
    pub at: std::path::PathBuf,
}

/// One declared gate's resolved requirements, in the order its `requires` lists them. A gate
/// requiring nothing holds an empty list; an unresolved entry is never held, because the
/// resolver answers it as [`RequirementUnavailable`] instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateRequirements {
    pub gate: String,
    pub requires: Vec<ResolvedRequirement>,
}

/// A declared gate whose `requires` entry is not an executable on PATH: the operator wired the
/// gate, so its missing tool refuses the load rather than failing the gate mid-run.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "gate {gate:?} requires {requirement:?}, which is not an executable on PATH (config key: \
     gates.{gate}.requires)"
)]
pub struct RequirementUnavailable {
    pub gate: String,
    pub requirement: String,
}

/// The one requirement resolver (the search path as a value): every entry of every declared
/// gate, in gate-id order and then list order, as written - a name listed twice resolves twice -
/// each looked up over `search` through [`find_executable`]. The first entry that resolves to
/// nothing is the `Err`, so the success value holds resolved entries only.
pub fn resolve_requirements(
    gates: &BTreeMap<String, rigger_domain::config::Gate>,
    search: &SearchPath,
) -> Result<Vec<GateRequirements>, RequirementUnavailable> {
    gates
        .iter()
        .map(|(gate, def)| {
            let requires = def
                .requires
                .iter()
                .map(|name| {
                    find_executable(search, name)
                        .map(|at| ResolvedRequirement {
                            name: name.clone(),
                            at,
                        })
                        .ok_or_else(|| RequirementUnavailable {
                            gate: gate.clone(),
                            requirement: name.clone(),
                        })
                })
                .collect::<Result<_, _>>()?;
            Ok(GateRequirements {
                gate: gate.clone(),
                requires,
            })
        })
        .collect()
}

/// The ambient edge of [`resolve_requirements`]: reads the real search path once, here,
/// through [`SearchPath::ambient`]. `Config::validate` calls it last, once per validating load.
pub fn resolve_requirements_on_path(
    gates: &BTreeMap<String, rigger_domain::config::Gate>,
) -> Result<Vec<GateRequirements>, RequirementUnavailable> {
    resolve_requirements(gates, &SearchPath::ambient())
}

/// ExecRunner runs a gate as a shell command, reducing output to compact evidence.
pub struct ExecRunner;

impl Runner for ExecRunner {
    fn run(
        &self,
        g: &Gate,
        dir: &str,
        target_dir: &str,
        gate_scratch: &str,
        build_cache_dir: &str,
        build_cache_guard: &str,
        store_fence: &str,
        build_env: &BuildEnv,
        budget: &BuildBudget,
    ) -> Result<GateResult, ProbeFault> {
        // The gate's command line runs whole in the host's shell (spec 125 criterion 10): `sh
        // -c` on Linux and macOS, `cmd` on Windows, in `dir` or this process's own directory.
        let mut cmd = shell_command(&g.run, session_dir(dir));
        if !target_dir.is_empty() {
            // The gate store fence (spec 70 criterion 3): a non-empty
            // target_dir means this gate runs inside a unit worktree, so a store-opening
            // courier the gate's spawned process runs must never walk up into the repo's
            // LIVE run stream. Pin a sibling scratch dir (never inside target_dir itself,
            // which cargo owns and may wipe) so main.rs's store-resolution authority
            // resolves there instead of walking up. This branch always wins over
            // `store_fence` below - a unit worktree derives its own fence from target_dir.
            cmd.env(STORE_FENCE_ENV, format!("{target_dir}{STORE_FENCE_SUFFIX}"));
        } else {
            // Widened (spec 70, u4 round 2 fix for
            // adv-u3c70-store-fence-half-wired-review-worktree-call-site-unfenced, then
            // u4 round 3 fix for arch-u4c70r2-fence-signal-not-injected-into-runner-review-case):
            // a standalone review stage's EXHAUSTIVE gate pass (`run_fan_out_stage` ->
            // `run_gates`) runs with `dir` set to the throwaway review worktree and an
            // EMPTY target_dir (a review worktree owns no per-unit build cache, so the
            // branch above never fires), yet it is a real, unconditional gate run inside a
            // scratch-root worktree whose spawned process must be fenced the same way.
            // `store_fence` is a plain, caller-injected value here rather than derived
            // by THIS module from `dir` - the caller (`conductor::run_gates`) computes it
            // via `worktree::review_fence_sibling(dir)`, so `gate.rs` never depends on
            // `worktree` and the one-directional dependency (`conductor` -> `{gate,
            // worktree}`) stays intact.
            if !store_fence.is_empty() {
                cmd.env(STORE_FENCE_ENV, store_fence);
            }
        }
        // The unit's gate scratch root (spec 113): its own check, independent of
        // `target_dir`'s branch above. Set from a non-empty `gate_scratch`; on an empty one
        // REMOVED, never left to inheritance - this repository's own `test` gate runs the
        // suite with the variable naming the outer unit's root, and an inner gate on a review
        // worktree or with no worktree must still run without it.
        if gate_scratch.is_empty() {
            cmd.env_remove(GATE_SCRATCH_ENV);
        } else {
            cmd.env(GATE_SCRATCH_ENV, gate_scratch);
        }
        // The ONE build-environment authority's gate site: the declared variables resolved
        // over this gate's build cache - the unit's `target_dir`, else the shared
        // `build_cache_dir` the guard protects (spec 77 criterion 5) - so a declaration
        // pointing a build at `{build_cache}` builds into the directory the guard names. With
        // nothing declared it sets nothing, and a variable rigger's environment holds reaches
        // the gate unchanged; a guarded gate holds the shared lock whatever it builds into,
        // since an inherited variable may point its build at the shared cache too.
        build_env
            .at(&gate_site_cache(target_dir, build_cache_dir))
            .apply(&mut cmd);
        // The machine-wide build budget's ONE gating point (spec 65): held for exactly
        // this command's duration, so a concurrent gate build elsewhere on the machine
        // waits for a free slot rather than stacking another compiler fleet into
        // memory. Never held across anything but this call - a hung command still
        // frees its slot the instant it is killed, and no other code path in the crate
        // acquires a slot, so non-build work is never gated. A slot directory where no slot
        // can ever be locked is the [`ProbeFault::BudgetSlot`], before the command runs; one
        // whose slot directory cannot be created admits the command outside the budget, and the
        // result's note says why. A command that waited for a slot says how long in the note,
        // never in the evidence a failure is classified from.
        let slot = budget
            .acquire()
            .map_err(|e| ProbeFault::BudgetSlot(e.to_string()))?;
        let note = match (slot.unenforced(), slot.waited().as_millis()) {
            ("", 0) => String::new(),
            ("", ms) => format!("build slot waited {ms} ms; "),
            (why, _) => format!("build budget not enforced: {why}; "),
        };
        // The shared gate build cache's exclusion protocol, PRODUCER half (spec 77 criterion 5,
        // BOUNDED SHARED CACHE; spec 125 criterion 10): a non-empty `build_cache_guard` names the
        // lock file `rigger reset --build-cache` takes EXCLUSIVE before it reclaims the shared
        // cache, and a guarded gate holds it SHARED for as long as what it started may still
        // build there. `hold_shared_lock` takes the lock in this process, immediately before the
        // command spawns, and `inherit_on_exec` hands its open guard across the command's exec;
        // this process closes its own handle once the command returns, never unlocking. On unix
        // the lock belongs to the open guard every process the gate started shares while it
        // keeps the inherited descriptor, so it lives until the last of them exits: a build the
        // command leaves running in the background, or one this process leaves behind when it
        // dies mid-build, keeps the cache excluded. On Windows it lives as long as this process's
        // handle, the gate's run: a child the gate leaves running is outside the exclusion, and
        // no holder check stands in for it, since the reclaim renames the shared cache whole
        // once it takes the guard. A guard that cannot be locked returns
        // its [`ProbeFault`] before the command runs, releasing the slot (spec 121 criterion
        // 19), so a gate never builds unguarded into the directory the guard protects nor
        // anywhere else. An empty guard takes no lock: a unit's own build cache is never one
        // `rigger reset --build-cache` reclaims.
        let _lock = if build_cache_guard.is_empty() {
            None
        } else {
            let lock = hold_shared_lock(build_cache_guard)?;
            inherit_on_exec(&mut cmd, &lock);
            Some(lock)
        };
        Ok(match cmd.output() {
            Ok(out) => {
                let mut evidence = String::from_utf8_lossy(&out.stdout).into_owned();
                evidence.push_str(&String::from_utf8_lossy(&out.stderr));
                let pass = out.status.success();
                GateResult {
                    pass,
                    evidence: compact(pass, &evidence),
                    note,
                }
            }
            Err(e) => GateResult {
                pass: false,
                evidence: format!("FAIL\ngate {}: {e}", g.id),
                note,
            },
        })
    }
}

/// Opens the shared-cache guard file at `path`, creating its parent directory and the file
/// when absent and never truncating it: the one open both a gate's shared lock
/// ([`hold_shared_lock`]) and `rigger reset --build-cache`'s reclaim take on the guard.
pub fn open_build_cache_guard(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
}

/// Takes the in-process shared lock on the shared-cache guard at `guard` (spec 77 criterion 5,
/// BOUNDED SHARED CACHE; spec 121 criterion 19; spec 125 criterion 10) and answers the open
/// guard holding it. The guard is opened through [`open_build_cache_guard`], so a missing
/// scratch root is created rather than faulted, and locked shared through std's
/// [`File::lock_shared`](std::fs::File::lock_shared) (`flock(2)` on unix, `LockFileEx` on
/// Windows), waiting while `rigger reset --build-cache` holds it exclusive. Nothing here unlocks
/// it: the lock lasts while the answered file stays open, and on unix while any process that
/// inherited its descriptor ([`inherit_on_exec`]) keeps it. A refused create, open or lock is
/// the [`ProbeFault`] naming `guard` and the OS error.
pub fn hold_shared_lock(guard: &str) -> Result<std::fs::File, ProbeFault> {
    lock_guard(guard, std::fs::File::lock_shared)
}

/// Opens the guard at `guard` through [`open_build_cache_guard`], takes `lock` on it and
/// answers the open guard; a refused create, open or lock is the [`ProbeFault`] naming `guard`
/// and the OS error. [`hold_shared_lock`] passes the shared lock; a test passes a lock that
/// refuses, the answer of a filesystem without advisory locks, which no test can mount.
fn lock_guard(
    guard: &str,
    lock: impl FnOnce(&std::fs::File) -> std::io::Result<()>,
) -> Result<std::fs::File, ProbeFault> {
    let fault = |e: std::io::Error| ProbeFault::Guard {
        guard: guard.to_string(),
        error: e.to_string(),
    };
    let file = open_build_cache_guard(std::path::Path::new(guard)).map_err(fault)?;
    lock(&file).map_err(fault)?;
    Ok(file)
}

/// Cap on the length of any single evidence line (§3.3).
const LINE_CAP: usize = 200;
/// Cap on the number of signal lines carried in the evidence (§3.3).
const MAX_LINES: usize = 5;

/// Reduce a gate's raw output to a compact summary (§3.3; ranking per spec
/// 70 criterion 2): the verdict (`PASS`/`FAIL`) followed by up to five lines
/// that signal failure. Genuine failure syntax (a `FAILED` test line, a
/// rustc `error[...]` code, a `panicked at` location, or the `failures:` /
/// `test result: FAILED` summary) fills the budget first; other lines merely
/// containing `error`, `fail`, `panic`, or `assert` (case-insensitive) fill
/// any remaining slots. A passing `test <name> ... ok` line never occupies a
/// slot, even when the test's own name contains one of those keywords. If
/// nothing signals, the last five non-empty lines are used instead. Each
/// line is length-capped; the raw log is never carried.
fn compact(pass: bool, s: &str) -> String {
    let verdict = if pass { "PASS" } else { "FAIL" };
    let lines: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();

    // Real failure markers rank above mere keyword hits, so a keyword hit
    // can only consume a slot once every marker has been carried.
    let markers = lines.iter().filter(|l| is_failure_marker(l)).copied();
    let keyword_hits = lines
        .iter()
        .filter(|l| is_signal(l) && !is_failure_marker(l))
        .copied();
    let signal: Vec<&str> = markers.chain(keyword_hits).take(MAX_LINES).collect();

    let chosen: Vec<&str> = if signal.is_empty() {
        // No failure-signalling line matched: fall back to the last few lines.
        let start = lines.len().saturating_sub(MAX_LINES);
        lines[start..].to_vec()
    } else {
        signal
    };

    let mut out = String::from(verdict);
    for line in chosen {
        out.push('\n');
        out.push_str(&cap_line(line));
    }
    out
}

/// Whether a line reports a passing test result (`test <name> ... ok`). Such
/// a line must never consume an evidence slot, even when the test's own name
/// contains a failure keyword like `assert` or `panic` (spec 70 criterion 2).
fn is_passing_test_line(line: &str) -> bool {
    line.starts_with("test ") && line.ends_with("... ok")
}

/// Whether a line is genuine cargo/rustc failure syntax rather than a mere
/// keyword hit: a `FAILED` test result, a compiler error code, a panic
/// location, or the `failures:` / `test result: FAILED` summary lines. These
/// rank above other keyword-matching lines (spec 70 criterion 2).
fn is_failure_marker(line: &str) -> bool {
    (line.starts_with("test ") && line.ends_with("... FAILED"))
        || line.starts_with("error[")
        || line.contains("panicked at")
        || line == "failures:"
        || line.starts_with("test result: FAILED")
}

/// Whether a line signals a failure (matched case-insensitively): `error`,
/// `fail`, `panic`, or `assert` anywhere in the line - except a passing
/// `... ok` test-result line, which never signals even when its test name
/// happens to contain one of those keywords.
fn is_signal(line: &str) -> bool {
    if is_passing_test_line(line) {
        return false;
    }
    let lower = line.to_lowercase();
    ["error", "fail", "panic", "assert"]
        .iter()
        .any(|kw| lower.contains(kw))
}

/// Truncate a line to [`LINE_CAP`] characters, on a char boundary.
fn cap_line(line: &str) -> String {
    if line.chars().count() <= LINE_CAP {
        return line.to_string();
    }
    let truncated: String = line.chars().take(LINE_CAP).collect();
    format!("{truncated}...")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subprocess::is_executable_file;
    use crate::test_support::{
        build_declaring, contended, try_exclusive_lock, wait_until_for, DECLARED_BJL,
    };

    #[test]
    fn exec_runner_reports_pass_fail() {
        assert!(
            ExecRunner
                .run(
                    &gate_cmd("true"),
                    "",
                    "",
                    "",
                    "",
                    "",
                    "",
                    &BuildEnv::default(),
                    &BuildBudget::default()
                )
                .unwrap()
                .pass
        );
        assert!(
            !ExecRunner
                .run(
                    &gate_cmd("false"),
                    "",
                    "",
                    "",
                    "",
                    "",
                    "",
                    &BuildEnv::default(),
                    &BuildBudget::default()
                )
                .unwrap()
                .pass
        );
    }

    #[test]
    fn evidence_names_failure_not_crowded_out_by_passing_keyword_named_tests() {
        // spec 70 criterion 2: passing tests whose own NAMES contain a
        // failure keyword (assert/panic/error/fail) must never crowd the
        // real FAILED line and failures summary out of the five-line budget.
        let output = "\
running 7 tests
test test_assert_boundary ... ok
test test_panic_recovery ... ok
test test_error_handling_ok ... ok
test test_failover_logic ... ok
test test_assertion_helper ... ok
test really_failing_test ... FAILED

failures:

---- really_failing_test stdout ----
thread 'really_failing_test' panicked at src/lib.rs:10:5:
assertion failed: false

failures:
    really_failing_test

test result: FAILED. 6 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
";
        let evidence = compact(false, output);
        assert!(
            evidence.contains("test really_failing_test ... FAILED"),
            "evidence must name the actual failing test: {evidence:?}"
        );
        assert!(
            evidence.contains("test result: FAILED"),
            "evidence must carry the failures summary: {evidence:?}"
        );
        assert!(
            !evidence.lines().any(|l| l.ends_with("... ok")),
            "no passing '... ok' line may occupy an evidence slot: {evidence:?}"
        );
    }

    #[test]
    fn compact_summary_is_verdict_plus_failing_lines() {
        // A gate that prints 20 lines including a failure signal, then fails.
        let mut cmd = String::new();
        for i in 1..=20 {
            if i == 7 {
                cmd.push_str("echo 'error: boom'; ");
            } else {
                cmd.push_str(&format!("echo 'line {i}'; "));
            }
        }
        cmd.push_str("false");
        let res = ExecRunner
            .run(
                &gate_cmd(&cmd),
                "",
                "",
                "",
                "",
                "",
                "",
                &BuildEnv::default(),
                &BuildBudget::default(),
            )
            .unwrap();
        assert!(!res.pass);

        let lines: Vec<&str> = res.evidence.lines().collect();
        // Verdict line plus at most MAX_LINES signal lines.
        assert!(lines.len() <= MAX_LINES + 1, "evidence: {:?}", res.evidence);
        assert_eq!(lines[0], "FAIL", "verdict names the failure");
        assert!(
            res.evidence.contains("error: boom"),
            "evidence keeps the failure line, not just the trailing bytes: {:?}",
            res.evidence
        );
    }

    /// A shell `probe` run as a gate through [`ExecRunner`] with the given `target_dir`,
    /// `build_cache_dir`, `guard` and `env` (every other input empty/default) passes - the
    /// probe asserts the environment the gate command actually sees.
    fn assert_probe_passes(
        probe: &str,
        (target_dir, build_cache_dir, guard): (&str, &str, &str),
        env: &BuildEnv,
        why: &str,
    ) {
        let res = ExecRunner
            .run(
                &gate_cmd(probe),
                "",
                target_dir,
                "",
                build_cache_dir,
                guard,
                "",
                env,
                &BuildBudget::default(),
            )
            .unwrap();
        assert!(res.pass, "{why}: {res:?}");
    }

    /// A shell probe that passes exactly when each `(name, value)` pair holds in the environment
    /// it runs in: `Some(value)` the variable set to `value`, `None` the variable unset.
    fn probe_sees(pairs: &[(&str, Option<&str>)]) -> String {
        pairs
            .iter()
            .map(|(name, value)| {
                format!(
                    "test \"${{{name}-<unset>}}\" = '{}'",
                    value.unwrap_or("<unset>")
                )
            })
            .collect::<Vec<_>>()
            .join(" && ")
    }

    /// The value `name` holds in this test process's own environment, which a gate run
    /// inherits for every variable rigger neither sets nor clears.
    fn ambient(name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    /// The gate site (spec 125 criterion 4): a gate run exports the declared environment over
    /// its site's build cache - the unit's `target_dir` when it has one, else the shared
    /// `build_cache_dir` - under the guard's shared lock too, and with nothing declared sets no
    /// build-cache variable, so `CARGO_TARGET_DIR` reaches the gate exactly as this process
    /// holds it. A declared variable the site cannot resolve is neither set nor cleared.
    #[test]
    fn exec_runner_exports_the_declared_environment_over_its_site_cache() {
        struct Case {
            why: &'static str,
            target_dir: &'static str,
            build_cache_dir: &'static str,
            guarded: bool,
            declared: &'static [(&'static str, &'static str)],
            sees: Vec<(&'static str, Option<String>)>,
        }
        let bjl = |b: Option<&str>| {
            vec![
                ("B", b.map(str::to_string)),
                ("J", Some("3".to_string())),
                ("L", Some("lit".to_string())),
            ]
        };
        let cases = [
            Case {
                why: "a unit's target_dir is the site cache",
                target_dir: "/tmp/rigger-site-t",
                build_cache_dir: "",
                guarded: false,
                declared: &DECLARED_BJL,
                sees: bjl(Some("/tmp/rigger-site-t/x")),
            },
            Case {
                why: "with no target_dir the shared build_cache_dir is the site cache",
                target_dir: "",
                build_cache_dir: "/tmp/rigger-site-s",
                guarded: false,
                declared: &DECLARED_BJL,
                sees: bjl(Some("/tmp/rigger-site-s/x")),
            },
            Case {
                why: "a target_dir wins over a build_cache_dir",
                target_dir: "/tmp/rigger-site-t",
                build_cache_dir: "/tmp/rigger-site-s",
                guarded: false,
                declared: &DECLARED_BJL,
                sees: bjl(Some("/tmp/rigger-site-t/x")),
            },
            Case {
                why: "the declared variables reach the gate under the guard's shared lock",
                target_dir: "",
                build_cache_dir: "/tmp/rigger-site-s",
                guarded: true,
                declared: &DECLARED_BJL,
                sees: bjl(Some("/tmp/rigger-site-s/x")),
            },
            Case {
                why: "a site with no cache exports J and L and leaves B as found",
                target_dir: "",
                build_cache_dir: "",
                guarded: false,
                declared: &DECLARED_BJL,
                sees: bjl(ambient("B").as_deref()),
            },
            Case {
                why: "with nothing declared a unit gate's CARGO_TARGET_DIR is as found",
                target_dir: "/tmp/rigger-site-t",
                build_cache_dir: "",
                guarded: false,
                declared: &[],
                sees: vec![("CARGO_TARGET_DIR", ambient("CARGO_TARGET_DIR"))],
            },
            Case {
                why: "with nothing declared a shared-cache gate's CARGO_TARGET_DIR is as found",
                target_dir: "",
                build_cache_dir: "/tmp/rigger-site-s",
                guarded: false,
                declared: &[],
                sees: vec![("CARGO_TARGET_DIR", ambient("CARGO_TARGET_DIR"))],
            },
        ];
        for case in cases {
            let dir = tempfile::tempdir().expect("tempdir");
            let guard_path = dir.path().join("cargo-target.lock");
            let guard = if case.guarded {
                guard_path.to_str().unwrap()
            } else {
                ""
            };
            let sees: Vec<(&str, Option<&str>)> = case
                .sees
                .iter()
                .map(|(name, value)| (*name, value.as_deref()))
                .collect();
            assert_probe_passes(
                &probe_sees(&sees),
                (case.target_dir, case.build_cache_dir, guard),
                &BuildEnv::declared(&build_declaring(case.declared, 3)).unwrap(),
                case.why,
            );
        }
    }

    /// A SiteEnv applied to a command sets each of its pairs on it.
    #[test]
    fn site_env_apply_sets_every_pair_on_a_command() {
        let site = BuildEnv::declared(&build_declaring(&DECLARED_BJL, 3))
            .unwrap()
            .at("/c");
        let mut cmd = Command::new("sh");
        site.apply(&mut cmd);
        cmd.arg("-c").arg(probe_sees(&[
            ("B", Some("/c/x")),
            ("J", Some("3")),
            ("L", Some("lit")),
        ]));
        assert!(cmd.status().unwrap().success(), "apply sets every pair");
    }

    #[test]
    fn exec_runner_holds_the_shared_build_cache_guard_lock_for_the_whole_cargo_invocation() {
        // spec 77 criterion 5 (BOUNDED SHARED CACHE): a non-empty `build_cache_guard`
        // names the sibling lock file `rigger reset --build-cache` takes EXCLUSIVE and
        // non-blocking; a gate build must hold it SHARED for its whole invocation, so a
        // reset attempted while this gate's command is still running is refused rather
        // than corrupting the cache out from under it. Proven from the OTHER side: while
        // the gate command is still running, an independent probe's exclusive try-lock on
        // the SAME guard path must fail (contended); once the gate command exits, the
        // same probe must succeed (the shared hold was released).
        let dir = tempfile::tempdir().expect("tempdir");
        let guard_path = dir.path().join("cargo-target.lock");
        let started = dir.path().join("started");
        let guard_str = guard_path.to_str().unwrap().to_string();
        let started_str = started.to_str().unwrap().to_string();
        let handle = std::thread::spawn(move || {
            ExecRunner.run(
                &gate_cmd(&format!("touch {started_str}; sleep 1")),
                "",
                "",
                "",
                "",
                &guard_str,
                "",
                &BuildEnv::default(),
                &BuildBudget::default(),
            )
        });
        assert!(
            wait_until_for(400, || started.exists()),
            "the gate command must start and touch its marker"
        );
        assert_eq!(
            try_exclusive_lock(&guard_path),
            contended(),
            "a running shared-cache gate build must hold the guard SHARED, blocking an \
             exclusive probe"
        );
        let res = handle.join().expect("gate thread must not panic").unwrap();
        assert!(res.pass, "the gate command must pass: {res:?}");
        // The gate releases its shared hold by closing the guard, by design, since its command
        // inherits it; a process another test thread forked during the run holds a copy of the
        // guard's descriptor until that process execs, so the release is waited for, bounded.
        assert!(
            wait_until_for(400, || try_exclusive_lock(&guard_path) == Ok(())),
            "once the gate build exits its shared hold must be released"
        );
    }

    /// Spec 125 criterion 10 (THE SHELL AND THE LOCK ARE PORTABLE): the shared lock a guarded
    /// gate takes belongs to every process its command starts, not to the gate's run alone. A
    /// command that backgrounds a child with its stdout and stderr sent away from the gate's
    /// pipes returns at once, and the child still holds the guard: an exclusive try-lock is
    /// refused after the run returns while the child lives, and taken once the child exits.
    /// The child waits on a marker the test removes, bounded so it never outlives the test.
    #[cfg(unix)]
    #[test]
    fn a_guarded_gates_background_child_holds_the_shared_lock_until_it_exits() {
        let dir = tempfile::tempdir().expect("tempdir");
        let guard = dir.path().join("cargo-target.lock");
        let hold = dir.path().join("hold");
        std::fs::write(&hold, b"").expect("write the hold marker");
        let res = ExecRunner
            .run(
                &gate_cmd(&crate::test_support::background_hold_command(&hold)),
                "",
                "",
                "",
                "",
                guard.to_str().unwrap(),
                "",
                &BuildEnv::default(),
                &BuildBudget::default(),
            )
            .expect("a usable guard runs the gate");
        assert_eq!(
            (res.pass, try_exclusive_lock(&guard)),
            (true, contended()),
            "the gate's run has returned and its background child still holds the guard"
        );
        std::fs::remove_file(&hold).expect("release the background child");
        assert!(
            wait_until_for(400, || try_exclusive_lock(&guard) == Ok(())),
            "once the background child exits the guard is free"
        );
    }

    /// A build budget whose slot directory exists but whose every slot fails to open, so no
    /// holder will ever free one, is the probe fault naming the slot, the OS error and the
    /// operator's fix, never a red gate, and the gate's command never runs.
    #[test]
    fn a_budget_no_slot_can_satisfy_is_a_probe_fault_and_runs_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let slot = dir.path().join("slots/slot-0.lock");
        std::fs::create_dir_all(&slot).expect("a directory where the slot file would be");
        let open_error = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&slot)
            .unwrap_err();
        let ran = dir.path().join("ran");
        let got = ExecRunner.run(
            &gate_cmd(&format!("touch {}", ran.display())),
            "",
            "",
            "",
            "",
            "",
            "",
            &BuildEnv::default(),
            &BuildBudget::new(1, dir.path().join("slots")),
        );
        assert_eq!(
            (
                got.map(|res| res.pass).map_err(|fault| fault.to_string()),
                ran.exists()
            ),
            (
                Err(format!(
                    "build budget slot {}: {open_error}; fix the path, then relaunch",
                    slot.display()
                )),
                false
            ),
            "the unlockable budget faults naming the slot and the command never runs"
        );
    }

    /// A build budget whose slot directory cannot be created runs the gate outside the budget
    /// and says so in the result's note, naming why, while the command's evidence is untouched;
    /// an enforced budget's result carries no note.
    #[test]
    fn a_budget_whose_slot_directory_cannot_be_created_runs_the_gate_and_notes_why() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("file");
        std::fs::write(&file, b"")
            .expect("a regular file where the slot directory's parent would be");
        let slot_dir = file.join("slots");
        let create_error = std::fs::create_dir_all(&slot_dir).unwrap_err();
        let run = |budget: BuildBudget| {
            ExecRunner
                .run(
                    &gate_cmd("echo ok"),
                    "",
                    "",
                    "",
                    "",
                    "",
                    "",
                    &BuildEnv::default(),
                    &budget,
                )
                .map(|res| (res.pass, res.evidence, res.note))
                .expect("a budget that admits the build runs the gate")
        };
        assert_eq!(
            [
                run(BuildBudget::new(1, slot_dir.clone())),
                run(BuildBudget::new(1, dir.path().join("slots"))),
            ],
            [
                (
                    true,
                    "PASS\nok".to_string(),
                    format!(
                        "build budget not enforced: slot directory {} could not be created: \
                         {create_error}; ",
                        slot_dir.display()
                    )
                ),
                (true, "PASS\nok".to_string(), String::new()),
            ],
            "only the run the budget could not bound notes it, and its evidence is the command's"
        );
    }

    /// A gate that waits for the budget's only slot runs once it frees, and its note says how
    /// long it waited, within the gate's own run, while its evidence is the command's own.
    #[test]
    fn a_gate_that_waits_for_a_build_slot_notes_the_wait_beside_its_evidence() {
        let dir = tempfile::tempdir().expect("tempdir");
        let budget = BuildBudget::new(1, dir.path().join("slots"));
        let holder = budget.acquire().expect("the only slot is free");
        let waiter = budget.clone();
        let (calling_tx, calling) = std::sync::mpsc::channel();
        let gate = std::thread::spawn(move || {
            calling_tx.send(()).expect("the test waits for the call");
            let call = std::time::Instant::now();
            let ran = ExecRunner
                .run(
                    &gate_cmd("echo ok"),
                    "",
                    "",
                    "",
                    "",
                    "",
                    "",
                    &BuildEnv::default(),
                    &waiter,
                )
                .map(|res| (res.pass, res.evidence, res.note))
                .expect("a budget that admits the build runs the gate");
            (ran, call.elapsed().as_millis())
        });
        calling.recv().expect("the gate thread calls the runner");
        std::thread::sleep(std::time::Duration::from_millis(200));
        drop(holder);
        let ((pass, evidence, note), call_ms) = gate.join().expect("the gate thread");
        let waited_ms = note
            .strip_prefix("build slot waited ")
            .and_then(|rest| rest.strip_suffix(" ms; "))
            .and_then(|ms| ms.parse::<u128>().ok());
        assert_eq!(
            (
                pass,
                evidence.as_str(),
                waited_ms.map(|ms| ms > 0 && ms <= call_ms)
            ),
            (true, "PASS\nok", Some(true)),
            "the note `{note}` names a wait within the gate's {call_ms} ms run, and the evidence \
             is the command's"
        );
    }

    /// [`hold_shared_lock`] takes the guard SHARED: while it holds the guard, a second open of
    /// it takes a shared try-lock and is refused an exclusive one, so two guarded gates on one
    /// cache run side by side and only `rigger reset --build-cache` waits for them.
    #[test]
    fn the_held_guard_admits_a_second_shared_lock_and_refuses_an_exclusive_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let guard = dir.path().join("cargo-target.lock");
        let _held = hold_shared_lock(guard.to_str().unwrap()).expect("a usable guard locks");
        let second = open_build_cache_guard(&guard).expect("a second open of the guard");
        assert_eq!(
            (
                second
                    .try_lock_shared()
                    .map_err(|e| std::io::Error::from(e).kind()),
                try_exclusive_lock(&guard),
            ),
            (Ok(()), contended()),
            "a shared hold shares the guard and refuses an exclusive lock"
        );
    }

    #[test]
    fn exec_runner_never_touches_the_guard_when_build_cache_guard_is_empty() {
        // Empty means off, mirroring `target_dir`'s own convention: a per-unit build's
        // own `cargo-target-<slug>` cache is never at risk from `reset --build-cache`, so
        // it takes no lock at all and never even creates a guard file.
        let dir = tempfile::tempdir().expect("tempdir");
        let guard_path = dir.path().join("cargo-target.lock");
        assert_probe_passes("true", ("", "", ""), &BuildEnv::default(), "true must pass");
        assert!(
            !guard_path.exists(),
            "an empty build_cache_guard must never create a guard file: {guard_path:?}"
        );
    }

    /// One shared-cache gate run through [`ExecRunner`] under a tempdir `root`: the guard is
    /// the path `lay_out` prepares under `root`, the shared cache is `root/cache`, the
    /// workflow declares `CARGO_TARGET_DIR` over the build cache, and the command marks
    /// `root/ran` and builds into `$CARGO_TARGET_DIR`. `os_error` reads, before
    /// the run, the OS error the guard's probe must meet (`None` for a usable guard). A usable
    /// guard runs the command guarded, creating the guard file and building into the shared
    /// cache; an unusable one returns [`ProbeFault`] naming the guard and that error, and runs
    /// and builds nothing, and [`hold_shared_lock`] on it fails with that fault's message.
    fn assert_guard_probe(
        lay_out: fn(&std::path::Path) -> std::path::PathBuf,
        os_error: Option<fn(&std::path::Path) -> std::io::Error>,
    ) {
        let root = tempfile::tempdir().expect("tempdir");
        let guard = lay_out(root.path());
        let guard_str = guard.to_str().unwrap();
        let ran = root.path().join("ran");
        let cache = root.path().join("cache");
        let expected_fault = os_error.map(|error| ProbeFault::Guard {
            guard: guard_str.to_string(),
            error: error(&guard).to_string(),
        });
        let got = ExecRunner.run(
            &gate_cmd(&format!(
                "touch {} && mkdir -p \"$CARGO_TARGET_DIR\"",
                ran.display()
            )),
            "",
            "",
            "",
            cache.to_str().unwrap(),
            guard_str,
            "",
            &BuildEnv::declared(&build_declaring(
                &[("CARGO_TARGET_DIR", "{build_cache}")],
                0,
            ))
            .unwrap(),
            &BuildBudget::default(),
        );
        let ran_and_built = (ran.exists(), cache.is_dir());
        match expected_fault {
            Some(fault) => {
                assert_eq!(
                    got.map(|res| res.pass),
                    Err(fault),
                    "an unusable guard faults"
                );
                assert_eq!(
                    ran_and_built,
                    (false, false),
                    "a faulted probe runs no command and leaves no build directory"
                );
                assert_eq!(
                    hold_shared_lock(guard_str)
                        .map(drop)
                        .map_err(|fault| fault.to_string()),
                    Err(format!(
                        "build cache guard {guard_str:?} failed its probe: {}; fix the path or \
                         set the project's scratch root to a filesystem with advisory locks, \
                         then relaunch",
                        os_error.expect("an unusable guard's OS error")(&guard)
                    )),
                    "a guard that cannot be locked fails with the probe fault's message"
                );
            }
            None => {
                assert_eq!(
                    got.map(|res| res.pass),
                    Ok(true),
                    "a usable guard runs the gate"
                );
                assert_eq!(
                    (ran_and_built, guard.is_file()),
                    ((true, true), true),
                    "a usable guard is created and the command builds into the shared cache"
                );
                assert_eq!(
                    hold_shared_lock(guard_str)
                        .map(drop)
                        .map_err(|fault| fault.to_string()),
                    Ok(()),
                    "a usable guard is locked"
                );
            }
        }
    }

    crate::test_cases! {
        /// Spec 121 criterion 19: the probe creates the guard's missing parent first, so a
        /// scratch root that does not exist yet is never a fault.
        a_guard_over_a_missing_parent_is_created_and_the_gate_runs_guarded:
            assert_guard_probe(|root| root.join("missing-parent").join("cargo-target.lock"), None);
        /// Spec 121 criterion 19: a guard whose parent cannot be created (it lies under a
        /// regular file) is a probe fault naming the create's OS error.
        a_guard_whose_parent_cannot_be_created_is_a_probe_fault_and_runs_nothing:
            assert_guard_probe(
                |root| {
                    std::fs::write(root.join("file"), b"").expect("write the regular file");
                    root.join("file").join("sub").join("cargo-target.lock")
                },
                Some(|guard| std::fs::create_dir_all(guard.parent().unwrap()).unwrap_err()),
            );
        /// Spec 121 criterion 19: a guard the OS refuses to open (it names a directory) is a
        /// probe fault naming the open's OS error.
        a_guard_that_cannot_be_opened_is_a_probe_fault_and_runs_nothing:
            assert_guard_probe(
                |root| {
                    let guard = root.join("cargo-target.lock");
                    std::fs::create_dir(&guard).expect("create the directory guard");
                    guard
                },
                Some(|guard| {
                    std::fs::OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(false)
                        .open(guard)
                        .unwrap_err()
                }),
            );
    }

    /// Spec 125 criterion 10: a guard that opens but whose lock is refused, as a filesystem
    /// without advisory locks refuses it, is the probe fault naming the guard and the lock's
    /// error, taken after the guard is opened, so a gate never builds unguarded.
    #[test]
    fn a_guard_whose_lock_is_refused_is_a_probe_fault() {
        let root = tempfile::tempdir().expect("tempdir");
        let guard = root.path().join("cargo-target.lock");
        let guard_str = guard.to_str().unwrap();
        let got = lock_guard(guard_str, |_| {
            Err(std::io::Error::other("no locks available"))
        });
        assert_eq!(
            (got.map(drop), guard.is_file()),
            (
                Err(ProbeFault::Guard {
                    guard: guard_str.to_string(),
                    error: "no locks available".to_string(),
                }),
                true
            ),
            "a refused lock faults, naming the guard it opened and the lock's error"
        );
    }

    #[test]
    fn exec_runner_fences_gate_store_resolution_when_target_dir_is_given() {
        // Spec 70 criterion 3 (the gate store fence): a gate that runs INSIDE a unit
        // worktree is signaled by the SAME non-empty target_dir Gap 19 already carries
        // (a gate on the single integrated tree gets "" and is never fenced). ExecRunner
        // pins STORE_FENCE_ENV to an isolated scratch location derived from target_dir, so
        // any store-opening courier the gate's spawned process runs (a test invoking
        // `rigger emit`/`result`/`peers`/`reported`, say) resolves to that fenced, empty
        // location instead of walking up into the repo's LIVE run stream - main.rs's
        // require_store_dir honors this env var (see the main.rs-side fence test). The
        // fence is the gate runner's job here, not each test's.
        //
        // Defensively clear any AMBIENT STORE_FENCE_ENV this test binary's own process may
        // have inherited before asserting the unfenced branch below: this exact suite is
        // itself liable to run AS a `cargo test` gate inside a unit worktree (a real,
        // non-empty target_dir), which per the branch just above always pins
        // STORE_FENCE_ENV onto the cargo test process itself - and that would leak onto
        // every subprocess THIS test spawns, silently fencing the one assertion whose whole
        // point is proving the no-override path. Mirrors the identical precedent in
        // tests/gate_store_fence_periphery.rs::an_unfenced_integrated_tree_gate_still_walks_up_to_the_live_store
        // and src/main.rs's own fence tests. Never a race with those: ExecRunner scopes
        // every fence injection to the spawned Command only (never std::env::set_var), so
        // clearing here cannot clobber a concurrent test's in-flight state.
        std::env::remove_var(STORE_FENCE_ENV);
        let with = ExecRunner
            .run(
                &gate_cmd(&format!(
                    "test \"${STORE_FENCE_ENV}\" = /tmp/rigger-gap19-probe-store-fence"
                )),
                "",
                "/tmp/rigger-gap19-probe",
                "",
                "",
                "",
                "",
                &BuildEnv::default(),
                &BuildBudget::default(),
            )
            .unwrap();
        assert!(
            with.pass,
            "a non-empty target_dir must fence the gate's store resolution via {STORE_FENCE_ENV}: {with:?}"
        );

        let without = ExecRunner
            .run(
                &gate_cmd(&format!("test -z \"${STORE_FENCE_ENV}\"")),
                "",
                "",
                "",
                "",
                "",
                "",
                &BuildEnv::default(),
                &BuildBudget::default(),
            )
            .unwrap();
        assert!(
            without.pass,
            "an empty target_dir (the integrated-tree/deferred gate) must not force a store fence: {without:?}"
        );
    }

    #[test]
    fn exec_runner_removes_an_inherited_gate_scratch_root_when_handed_none() {
        // Spec 113, THE GATE SCRATCH ROOT IS HANDED GENERICALLY: the gate scratch root follows
        // the `gate_scratch` the caller hands, never the environment of the process that runs
        // the gate. This repository's own `test` gate runs this very suite with
        // `RIGGER_GATE_SCRATCH` set to the outer unit's root, so the variable is set in THIS
        // process first: handed an empty `gate_scratch`, the gate must find it unset
        // (`${RIGGER_GATE_SCRATCH+set}` expands empty), and handed a path, exactly that path.
        // The prior value is restored afterwards so the rest of the suite sees its own.
        struct Restore(Option<std::ffi::OsString>);
        impl Drop for Restore {
            fn drop(&mut self) {
                match self.0.take() {
                    Some(v) => std::env::set_var(GATE_SCRATCH_ENV, v),
                    None => std::env::remove_var(GATE_SCRATCH_ENV),
                }
            }
        }
        let _restore = Restore(std::env::var_os(GATE_SCRATCH_ENV));
        std::env::set_var(GATE_SCRATCH_ENV, "/inherited/rigger-gate-outer");
        let run = |gate_scratch: &str, check: &str| {
            ExecRunner
                .run(
                    &gate_cmd(check),
                    "",
                    "",
                    gate_scratch,
                    "",
                    "",
                    "",
                    &BuildEnv::default(),
                    &BuildBudget::default(),
                )
                .unwrap()
        };

        let none = run("", &format!("test -z \"${{{GATE_SCRATCH_ENV}+set}}\""));
        assert!(
            none.pass,
            "an empty gate_scratch must remove an inherited {GATE_SCRATCH_ENV}: {none:?}"
        );

        let handed = "/scratch/rigger-gate-unit-7";
        let set = run(handed, &format!("test \"${GATE_SCRATCH_ENV}\" = {handed}"));
        assert!(
            set.pass,
            "a non-empty gate_scratch must reach the gate as {GATE_SCRATCH_ENV}, over the \
             inherited value: {set:?}"
        );
    }

    /// A gate never sees the agents' login token, even when this process holds it: the gate's
    /// command is project code. The gate echoes the variable and fails, so its evidence carries
    /// the line; the assertions never print the evidence, which holds the value when inherited.
    #[test]
    fn exec_runner_never_hands_a_gate_the_agents_login_token() {
        const TOKEN: &str = rigger_domain::spawn::RIGGER_AGENT_TOKEN_VAR;
        struct Restore(Option<std::ffi::OsString>);
        impl Drop for Restore {
            fn drop(&mut self) {
                match self.0.take() {
                    Some(v) => std::env::set_var(TOKEN, v),
                    None => std::env::remove_var(TOKEN),
                }
            }
        }
        let _restore = Restore(std::env::var_os(TOKEN));
        let dummy = "dummy-token-for-test";
        std::env::set_var(TOKEN, dummy);
        let result = ExecRunner
            .run(
                &gate_cmd(&format!("echo \"error: token=[${{{TOKEN}}}]\"; false")),
                "",
                "",
                "",
                "",
                "",
                "",
                &BuildEnv::default(),
                &BuildBudget::default(),
            )
            .unwrap();
        assert!(!result.pass, "the gate exits 1");
        assert!(
            result.evidence.contains("token=[]"),
            "the gate's echo of an unset token reaches the evidence"
        );
        assert!(
            !result.evidence.contains(dummy),
            "a gate must not be handed {TOKEN}"
        );
    }

    #[test]
    fn exec_runner_honors_an_injected_store_fence_override_when_target_dir_is_empty() {
        // Spec 70 criterion 3, u4 round 3 fix for
        // arch-u4c70r2-fence-signal-not-injected-into-runner-review-case /
        // arch-u4c70r2-sharpens-round1-no-cycle-invariant-now-broken: a standalone review
        // stage's EXHAUSTIVE gate pass (conductor.rs's `run_fan_out_stage` -> `run_gates`)
        // runs gates with `dir` set to the throwaway `rigger-review-<stage>-<attempt>`
        // worktree and an EMPTY target_dir (a review worktree owns no per-unit build cache),
        // so the target_dir-driven branch above never fires for this call site even though
        // it is a real, unconditional gate run inside a scratch-root worktree. Before this
        // fix ExecRunner derived that fence ITSELF by calling `worktree::review_fence_sibling
        // (dir)` - a dependency from `gate.rs` back into `worktree.rs` that broke the
        // one-directional dependency shape round 1 certified. Now the CALLER
        // (`conductor::run_gates`) derives it and injects it as a plain `store_fence`
        // parameter; this test proves ExecRunner just forwards whatever it is handed,
        // verbatim, when target_dir is empty - never deriving it, never forcing a
        // CARGO_TARGET_DIR override alongside it (a review worktree has no build cache to
        // key one off). `dir` must actually exist on disk (unlike the target_dir-only tests
        // above) - ExecRunner chdirs the spawned `sh` into it - so this test roots a real
        // dir under a tempdir rather than a literal `/tmp/...` path.
        // Same defensive clear as the sibling test above, for the same reason: this test's
        // final assertion (an empty store_fence must not force a fence) spawns a child with
        // NO override at all, so it would otherwise silently inherit an ambient
        // STORE_FENCE_ENV this test binary's own process carries whenever this exact suite
        // itself runs as a fenced `cargo test` gate.
        std::env::remove_var(STORE_FENCE_ENV);
        let parent = tempfile::tempdir().expect("tempdir");
        let review_dir = parent.path().join("rigger-review-fanout-probe-0");
        std::fs::create_dir_all(&review_dir).expect("create review dir");
        let review_dir = review_dir.to_str().unwrap();
        let injected_fence = format!("{review_dir}-store-fence");

        let with = ExecRunner
            .run(
                &gate_cmd(&format!("test \"${STORE_FENCE_ENV}\" = {injected_fence}")),
                review_dir,
                "",
                "",
                "",
                "",
                &injected_fence,
                &BuildEnv::default(),
                &BuildBudget::default(),
            )
            .unwrap();
        assert!(
            with.pass,
            "an injected store_fence must reach the gate via {STORE_FENCE_ENV} even with an \
             empty target_dir: {with:?}"
        );

        let no_cargo_override = ExecRunner
            .run(
                &gate_cmd(&format!("test \"$CARGO_TARGET_DIR\" != {review_dir}")),
                review_dir,
                "",
                "",
                "",
                "",
                &injected_fence,
                &BuildEnv::default(),
                &BuildBudget::default(),
            )
            .unwrap();
        assert!(
            no_cargo_override.pass,
            "an injected store_fence must never force a CARGO_TARGET_DIR override too: \
             {no_cargo_override:?}"
        );

        let unfenced = ExecRunner
            .run(
                &gate_cmd(&format!("test -z \"${STORE_FENCE_ENV}\"")),
                "",
                "",
                "",
                "",
                "",
                "",
                &BuildEnv::default(),
                &BuildBudget::default(),
            )
            .unwrap();
        assert!(
            unfenced.pass,
            "an empty store_fence (the un-widened default) must not force a fence: {unfenced:?}"
        );
    }

    fn gate_cmd(run: &str) -> Gate {
        Gate {
            id: "g".into(),
            run: run.into(),
            kind: Kind::Core,
            autonomy: Autonomy::Manual,
        }
    }

    // --- resolve_requirements (spec 113, A GATE DECLARES WHAT IT REQUIRES) ------------------
    //
    // The pure core takes PATH as a value, so these drive it against a synthetic PATH built
    // from temp dirs and never touch (or race on) the process-global PATH.
    // The two PATH-component cases stage their stub in this process's working directory,
    // because an empty component names that directory and a relative one resolves against
    // it; `tempfile` removes each stub when its test ends.

    fn write_executable(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").expect("write fixture binary");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod fixture binary");
        }
        path
    }

    /// A search path over `dirs`, in order, with no `PATHEXT`.
    fn search_over(dirs: &[&std::path::Path]) -> SearchPath {
        SearchPath {
            dirs: std::env::join_paths(dirs.iter().copied()).expect("join synthetic PATH"),
            ..SearchPath::default()
        }
    }

    /// A gates map of `(gate id, requires)` pairs, every gate's command `true`.
    fn gates_requiring(
        gates: &[(&str, &[&str])],
    ) -> std::collections::BTreeMap<String, rigger_domain::config::Gate> {
        gates
            .iter()
            .map(|(id, requires)| {
                let gate = rigger_domain::config::Gate {
                    run: "true".into(),
                    requires: requires.iter().map(|r| (*r).to_string()).collect(),
                    ..Default::default()
                };
                ((*id).to_string(), gate)
            })
            .collect()
    }

    fn resolved(name: &str, at: &std::path::Path) -> ResolvedRequirement {
        ResolvedRequirement {
            name: name.into(),
            at: at.to_path_buf(),
        }
    }

    fn unavailable(gate: &str, requirement: &str) -> RequirementUnavailable {
        RequirementUnavailable {
            gate: gate.into(),
            requirement: requirement.into(),
        }
    }

    #[test]
    fn resolve_requirements_resolves_every_entry_in_gate_id_then_list_order_as_written() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tool_a = write_executable(dir.path(), "tool-a");
        let tool_b = write_executable(dir.path(), "tool-b");
        let gates = gates_requiring(&[
            ("sweep", &["tool-b", "tool-a", "tool-b"]),
            ("build", &[]),
            ("lint", &["tool-a"]),
        ]);
        assert_eq!(
            resolve_requirements(&gates, &search_over(&[dir.path()])),
            Ok(vec![
                GateRequirements {
                    gate: "build".into(),
                    requires: vec![],
                },
                GateRequirements {
                    gate: "lint".into(),
                    requires: vec![resolved("tool-a", &tool_a)],
                },
                GateRequirements {
                    gate: "sweep".into(),
                    requires: vec![
                        resolved("tool-b", &tool_b),
                        resolved("tool-a", &tool_a),
                        resolved("tool-b", &tool_b),
                    ],
                },
            ]),
            "every gate in gate-id order, each entry in list order, a repeated name twice"
        );
    }

    #[test]
    fn resolve_requirements_of_no_gates_is_empty() {
        assert_eq!(
            resolve_requirements(&gates_requiring(&[]), &search_over(&[])),
            Ok(vec![])
        );
    }

    #[test]
    fn resolve_requirements_resolves_each_entry_at_the_first_path_directory_holding_it() {
        let first = tempfile::tempdir().expect("tempdir");
        let second = tempfile::tempdir().expect("tempdir");
        let in_first = write_executable(first.path(), "tool");
        write_executable(second.path(), "tool");
        let only_in_second = write_executable(second.path(), "late-tool");
        let gates = gates_requiring(&[("sweep", &["tool", "late-tool"])]);
        assert_eq!(
            resolve_requirements(&gates, &search_over(&[first.path(), second.path()])),
            Ok(vec![GateRequirements {
                gate: "sweep".into(),
                requires: vec![
                    resolved("tool", &in_first),
                    resolved("late-tool", &only_in_second),
                ],
            }])
        );
    }

    #[test]
    fn resolve_requirements_answers_the_first_missing_entry_in_gate_id_then_list_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_executable(dir.path(), "present");
        let gates = gates_requiring(&[
            ("gamma", &["missing-g"]),
            ("alpha", &["present"]),
            ("beta", &["present", "missing-b1", "missing-b2"]),
        ]);
        let err = resolve_requirements(&gates, &search_over(&[dir.path()]))
            .expect_err("a missing requirement refuses");
        assert_eq!(err, unavailable("beta", "missing-b1"));
        assert_eq!(
            err.to_string(),
            "gate \"beta\" requires \"missing-b1\", which is not an executable on PATH \
             (config key: gates.beta.requires)"
        );
    }

    /// The shared case body: `name` resolves missing on a `PATH` of `dir` alone.
    fn assert_requirement_missing(dir: &std::path::Path, name: &str, why: &str) {
        let gates = gates_requiring(&[("sweep", &[name])]);
        assert_eq!(
            resolve_requirements(&gates, &search_over(&[dir])),
            Err(unavailable("sweep", name)),
            "{why}"
        );
    }

    /// The shared case body: `name` resolves missing on a `PATH` of one empty directory.
    fn assert_requirement_missing_on_an_empty_dir(name: &str, why: &str) {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_requirement_missing(dir.path(), name, why);
    }

    crate::test_cases! {
        resolve_requirements_refuses_a_name_on_no_path_directory:
            assert_requirement_missing_on_an_empty_dir("absent-tool", "nothing on PATH holds it");
        resolve_requirements_refuses_an_empty_name:
            assert_requirement_missing_on_an_empty_dir("", "an empty name names no file");
    }

    #[test]
    fn resolve_requirements_ignores_a_same_named_non_executable_file_on_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("tool"), "not a binary").expect("write plain file");
        assert_requirement_missing(
            dir.path(),
            "tool",
            "a stray non-executable file of the same name is never the tool",
        );
    }

    #[test]
    fn resolve_requirements_refuses_a_name_holding_a_slash() {
        let dir = tempfile::tempdir().expect("tempdir");
        let nested = dir.path().join("sub");
        std::fs::create_dir_all(&nested).expect("mkdir sub");
        let stub = write_executable(&nested, "tool");
        assert_requirement_missing(
            dir.path(),
            "sub/tool",
            "a relative name holding `/` names no file in a PATH directory",
        );
        assert_requirement_missing(
            dir.path(),
            stub.to_str().expect("utf-8 stub path"),
            "an absolute name names no file in a PATH directory",
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_requirements_resolves_a_symlink_to_an_executable_at_the_symlinks_own_path() {
        let target_dir = tempfile::tempdir().expect("tempdir");
        let link_dir = tempfile::tempdir().expect("tempdir");
        let target = write_executable(target_dir.path(), "real-tool");
        let link = link_dir.path().join("tool");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let gates = gates_requiring(&[("sweep", &["tool"])]);
        assert_eq!(
            resolve_requirements(&gates, &search_over(&[link_dir.path()])),
            Ok(vec![GateRequirements {
                gate: "sweep".into(),
                requires: vec![resolved("tool", &link)],
            }])
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_requirements_refuses_a_dangling_symlink() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::os::unix::fs::symlink(dir.path().join("nowhere"), dir.path().join("tool"))
            .expect("symlink");
        assert_requirement_missing(dir.path(), "tool", "a dangling symlink resolves missing");
    }

    /// An executable stub staged in this process's working directory, removed when dropped.
    fn executable_in_cwd() -> tempfile::NamedTempFile {
        let stub = tempfile::Builder::new()
            .prefix("rigger-requires-stub-")
            .tempfile_in(std::env::current_dir().expect("cwd"))
            .expect("stub in cwd");
        std::fs::write(stub.path(), "#!/bin/sh\nexit 0\n").expect("write stub");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(stub.path(), std::fs::Permissions::from_mode(0o755))
                .expect("chmod stub");
        }
        stub
    }

    fn file_name(path: &std::path::Path) -> String {
        path.file_name()
            .and_then(|n| n.to_str())
            .expect("utf-8 file name")
            .to_string()
    }

    #[test]
    fn resolve_requirements_skips_an_empty_path_component() {
        let stub = executable_in_cwd();
        let name = file_name(stub.path());
        assert!(
            is_executable_file(&std::path::Path::new("").join(&name)),
            "precondition: the stub is reachable through an empty component"
        );
        let absolute = tempfile::tempdir().expect("tempdir");
        let path = SearchPath {
            dirs: format!("{}:", absolute.path().display()).into(),
            ..SearchPath::default()
        };
        let gates = gates_requiring(&[("sweep", &[name.as_str()])]);
        assert_eq!(
            resolve_requirements(&gates, &path),
            Err(unavailable("sweep", &name))
        );
    }

    /// A directory staged in this process's working directory holding an executable stub,
    /// with the directory's relative name, both removed when the directory is dropped.
    fn relative_dir_holding(name: &str) -> (tempfile::TempDir, String) {
        let dir = tempfile::Builder::new()
            .prefix("rigger-requires-dir-")
            .tempdir_in(std::env::current_dir().expect("cwd"))
            .expect("dir in cwd");
        write_executable(dir.path(), name);
        let relative = file_name(dir.path());
        assert!(
            is_executable_file(&std::path::Path::new(&relative).join(name)),
            "precondition: the stub is reachable through the relative component"
        );
        (dir, relative)
    }

    #[test]
    fn resolve_requirements_skips_a_relative_path_component() {
        let (_dir, relative) = relative_dir_holding("tool");
        let gates = gates_requiring(&[("sweep", &["tool"])]);
        assert_eq!(
            resolve_requirements(
                &gates,
                &SearchPath {
                    dirs: relative.into(),
                    ..SearchPath::default()
                }
            ),
            Err(unavailable("sweep", "tool"))
        );
    }

    #[test]
    fn resolve_requirements_on_path_resolves_against_the_ambient_path() {
        let ambient = SearchPath::ambient();
        let nothing = gates_requiring(&[("sweep", &[])]);
        assert_eq!(
            resolve_requirements_on_path(&nothing),
            Ok(vec![GateRequirements {
                gate: "sweep".into(),
                requires: vec![],
            }])
        );
        let missing = gates_requiring(&[("sweep", &["rigger-no-such-requirement-on-any-path"])]);
        assert_eq!(
            resolve_requirements_on_path(&missing),
            Err(unavailable(
                "sweep",
                "rigger-no-such-requirement-on-any-path"
            ))
        );
        let present = gates_requiring(&[("sweep", &["sh"])]);
        assert_eq!(
            resolve_requirements_on_path(&present),
            resolve_requirements(&present, &ambient)
        );
    }
}
