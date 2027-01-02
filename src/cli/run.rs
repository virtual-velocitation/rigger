use super::{
    acquire_step_lock, canonical_or_spelled, clone_at, clone_stamp, conductor, config,
    config_store, contextgraph, critique_store, current_run_units, dash, definition_hash,
    git_repo_at, held_line, instruction_layer_root, item_landed, item_run_done, judges_items_of,
    ledger, live_branches_for_sweep, metrics, migrate_identity_at, not_folded, on_record,
    on_the_run, open_graph, outside_the_repository, over_the_run_store_at,
    parallelism_retention_line, parse_run_args, progress, reap_dead_run_branch,
    reap_then_remove_dir, reclaim_orphan_scratch, reclaim_shared_build_cache,
    reclaim_spawn_registered_scratch, recorded_run_base, refresh_registry_entry,
    refuse_an_uncommitted_definition, refuse_when_base_lacks_spec_paths,
    refuse_when_base_unreachable, refuse_while_the_shared_run_branch_exists, registry_entry,
    relaunch, relaunch_at_login, relaunch_if_released, require_store_dir, resolve_run_base,
    resolve_run_checkout_or_refuse, resolve_store, result_advisories, result_refusal,
    run_code_store, runscope, runscope_store, scratch_defaults, select_grounder, spawn,
    spawn_store, spec, spec_difference, spec_lint_warning_lines, stderr_line, store_to_write_with,
    subprocess, turns_owed, what_sets_going, with_archived_episodes, Deps, Direction, Event,
    EventStore, ExecRunner, ExpectedRevision, Filter, HandOver, HeldLock, IfMoved, KeptRecord,
    Landings, Namespaced, Path, PathBuf, ReadGraph, Res, RunArgs, RunBranchSetup, RunState, Site,
    SiteOpens, SpawnEvent, Stamp, Stdio, Store, StoreLocation, StoreSelection, Worktree,
    AT_LOGIN_FLAG, DASH_ATTEMPT_FILE, DASH_MARKER_FILE, DASH_URL_FILE, RIGGER_DIR, WORKFLOW_FILE,
};

use rigger::asked::AskedDriver;
use rigger::driver::claude_code;
use rigger::eventstore::TypeSelection;
use rigger::held::HeldDriver;
use rigger::keep_awake::{OsSleepHold, KEEP_AWAKE_ENV};
use rigger::login_start::{Entry, LoginStart, OsLoginStart, Program, Unlisted, LOGIN_START_ENV};
use rigger::operator_lines;
use rigger::review;
use rigger::sleep_hold::{SleepGuard, SleepHold, Unavailable};

/// Record that THIS run just attempted a dash start (spec 69, round-8 fix; see
/// [`DASH_ATTEMPT_FILE`]'s doc for the full rationale). Best-effort like every other dash
/// breadcrumb write in this module - a failed write only risks a later false suppression of an
/// anomaly this run's own dash-liveness probe should catch anyway via the timestamp fallback,
/// never a broken run. `run_id` empty (no run started yet in this project) writes nothing: there
/// is no run for the breadcrumb to name, so a later watch poll correctly falls back to the
/// existing unknown-run handling rather than matching an empty string against another empty one.
fn record_dash_attempt(loc: &StoreLocation, run_id: &str) {
    if !run_id.is_empty() {
        let _ = std::fs::write(loc.file(DASH_ATTEMPT_FILE), run_id);
    }
}

/// Environment opt-out for every run entry's always-on dashboard: when
/// [`DASH_DISABLE_ENV`] is set (to any value) `rigger run` does
/// NOT auto-start a run dashboard. Production leaves it unset (the dash is always-on, no opt-in
/// flag - spec 19b); a headless CI or the crate's own integration tests set it so a short-lived
/// run never spawns a real dashboard process.
const DASH_DISABLE_ENV: &str = "RIGGER_NO_DASH";

/// How often a held [`RunRegistration`] refreshes its heartbeat: a THIRD of the registry's idle
/// window ([`rigger::registry::DEFAULT_IDLE_MS`]), so a live in-process run is re-stamped at least
/// three times before a reader would consider its entry stale - comfortably inside the window even
/// under scheduling jitter or one very long in-process gate.
fn registry_heartbeat_interval() -> std::time::Duration {
    std::time::Duration::from_millis(rigger::registry::DEFAULT_IDLE_MS / 3)
}

/// A LIVE registration in the machine-global discovery registry (spec 50), held for as long as the
/// run it represents is in flight. Its initial entry is written synchronously by
/// [`register_run_instance`]; while this guard is held a background thread REFRESHES the heartbeat
/// every [`registry_heartbeat_interval`], and dropping it (the run scope ends, on success OR error)
/// signals that thread to stop and joins it. The periodic refresh is what keeps a run driven WHOLLY
/// in-process (`rigger run` - a single `conductor::run` call that can drive for hours) from
/// aging out of discovery MID-RUN: a one-shot register alone would let a reader prune the live
/// entry after the window.
struct RunRegistration {
    /// Dropping this disconnects the channel, so the heartbeat thread's `recv_timeout` returns at
    /// once (never waiting out a full interval) and the join below completes promptly.
    tx: Option<std::sync::mpsc::Sender<()>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl RunRegistration {
    /// An inert guard that holds no thread - the homeless/unwritable degrade path, so the caller
    /// binds one uniform type whether or not a registry entry was actually written.
    fn inert() -> Self {
        RunRegistration {
            tx: None,
            handle: None,
        }
    }
}

impl Drop for RunRegistration {
    fn drop(&mut self) {
        // Disconnect first so the sleeping heartbeat thread wakes immediately, THEN reap it. Both
        // are best-effort: a poisoned/panicked thread never blocks the run's teardown.
        drop(self.tx.take());
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Register THIS invocation's instance in the machine-global discovery registry (spec 50, criterion
/// 2): the project `identity`, its root, the credential-free store identity, and a fresh heartbeat, keyed so a
/// re-registration refreshes one entry in place. This is the SINGLE registration writer - the
/// run entry point (the in-process `rigger run` driver) requests through it, so the
/// machine-global registry sees every invocation that starts or advances a run. That invocation
/// DRIVES the run while it lives, so the entry and each heartbeat re-stamp are written as
/// [`rigger::registry::Writer::Driver`]: the
/// driver-liveness stamp, which a courier's discovery refresh ([`refresh_registry_entry`]) never
/// is.
///
/// Returns a [`RunRegistration`] the CALLER MUST HOLD for the life of the run (`let _reg = ...;`):
/// the initial entry is written here, synchronously, and the returned guard's background thread
/// keeps its heartbeat fresh until the guard drops. BEST-EFFORT and warn-only throughout: the
/// registry is discovery metadata whose loss is harmless (live instances repopulate it), so a
/// homeless environment or a write error degrades to an inert guard and NEVER fails the run.
#[must_use = "hold the RunRegistration for the life of the run so its heartbeat stays fresh"]
fn register_run_instance(
    repo: &str,
    loc: &StoreLocation,
    identity: &str,
    selection: &StoreSelection,
) -> RunRegistration {
    let Some(dir) = rigger::registry::default_dir() else {
        return RunRegistration::inert(); // homeless environment: degrade to no registration
    };
    let root = if repo.is_empty() {
        loc.owner()
    } else {
        PathBuf::from(repo)
    };
    let writer = rigger::registry::Writer::Driver;
    let inst = registry_entry(identity.to_string(), loc, &root, selection, writer);
    // The initial, synchronous registration. On failure, degrade to an inert guard rather than
    // spawn a heartbeat thread that could only fail the same way.
    if let Err(e) = rigger::registry::write(&dir, &inst) {
        rigger::whole_line::say(format_args!(
            "rigger: instance registry write skipped ({e}); discovery is unaffected"
        ));
        return RunRegistration::inert();
    }
    // The heartbeat thread re-stamps `inst` every interval until the guard drops
    // ([`tick_until_stopped`]): the guard's drop ends the wait at once, so teardown never waits
    // out a full interval.
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let interval = registry_heartbeat_interval();
    let handle = std::thread::spawn(move || {
        tick_until_stopped(&rx, interval, || {
            let refreshed = rigger::registry::Instance {
                heartbeat_ms: rigger::registry::now_ms(),
                ..inst.clone()
            };
            let _ = rigger::registry::write(&dir, &refreshed); // best-effort refresh
        })
    });
    RunRegistration {
        tx: Some(tx),
        handle: Some(handle),
    }
}

/// Enforce the run's definition pin (spec 13, unit 1) at the CLI boundary, BEFORE the
/// conductor drives: adopt-or-mint the run for `criteria` with `definition` pinned, and act on
/// the outcome. A fresh or unchanged run continues silently; `--rebase-definition` on a drifted
/// run records the supersession and continues with a notice; a drifted run WITHOUT the flag
/// returns a loud error, so `rigger run` HALTS naming the drift instead of driving a
/// campaign whose replay semantics silently changed. The conductor's own (unpinned)
/// `ensure_started` then simply ADOPTS the run this ensured, whose id this returns.
///
/// `definition` is the hash the run is held to with the workflow in it, which the start or the re-pin
/// that pins it records (spec 220).
///
/// `parsed` is the start's arguments: its `--rebase-definition`, and the spec it was launched
/// with, persisted on a freshly-minted RunStarted (spec 82, criterion 1) the same mint-only way as
/// `base`, so the ready-to-release handoff can later derive this run's per-run-unique PR head name.
///
/// `base` is the resolved run-branch base to persist on a freshly-minted RunStarted (spec 38,
/// criterion 3), so `rigger status`/`rigger dash` later read the run's actual base from the
/// log rather than re-resolving without the run's `--base` flag. On an ADOPTED (resumed) run
/// it is ignored - the base its original start stamped stands.
///
/// `base_tip` is the run branch's tip commit sha this run anchored at, persisted on a
/// freshly-minted RunStarted alongside `base` so the check-in stage's gates can later diff
/// the whole spec's work against it via `$RIGGER_RUN_BASE`, never a `git merge-base` with
/// the run branch. Mint-only, exactly like `base`.
///
/// `tree` is the item's tree the run anchored in, `""` with no repository. A drifted run's halt
/// names it as where the run reads its definition. A run whose recorded spec names another item is
/// refused before its pin is read (spec 165), the error naming both items and what this start left of
/// the new one ([`item_left`]). A run of an item another clone's live run builds is begun by nobody
/// here ([`built_elsewhere`], spec 215).
fn enforce_definition_pin(
    store: &dyn EventStore,
    criteria: &[String],
    definition: runscope::Definition,
    parsed: &RunArgs,
    base: &str,
    base_tip: &str,
    tree: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    match runscope_store::ensure_started_pinned(
        store,
        criteria,
        definition,
        parsed.rebase_definition,
        base,
        base_tip,
        parsed.spec.as_deref().unwrap_or(""),
    )? {
        runscope::RunStart::Ready(run) => Ok(run),
        runscope::RunStart::Rebased {
            run,
            pinned,
            current,
        } => {
            rigger::whole_line::say(format_args!(
                "rigger: --rebase-definition: recorded the definition supersession \
                 ({pinned} -> {current}) on run {run}; continuing on the new definition."
            ));
            Ok(run)
        }
        runscope::RunStart::Drifted {
            run,
            pinned,
            current,
        } => {
            // With no repository the run reads the project's own files, so there is no tree to
            // name.
            let read_from = if tree.is_empty() {
                String::new()
            } else {
                format!(
                    " The run reads its definition from its item's tree {tree}, where an edit \
                     reaches it once committed onto the item."
                )
            };
            Err(format!(
                "definition drift - the workflow/agent definition the run reads (hash {current}) \
                 differs from the hash run {run} pinned at start ({pinned}).{read_from} A live \
                 run pins its definition so replay semantics cannot silently change \
                 mid-campaign. Re-run with --rebase-definition to record the supersession \
                 ({pinned} -> {current}) and continue, or restore the definition to match the pin."
            )
            .into())
        }
        runscope::RunStart::OnAnotherItem {
            run,
            recorded,
            current,
        } => Err(format!(
            "run {run} drives the item {recorded:?}, not the item {current:?} this start drives, \
             so it refuses and did not adopt the run; start the run with its spec at the path the \
             run recorded.{}",
            item_left(&current, base_tip, tree)
        )
        .into()),
        runscope::RunStart::BuiltElsewhere(other) => {
            Err(built_elsewhere(&other, base_tip, tree).into())
        }
    }
}

/// The refusal of a start that would begin a run of an item the live run `other` of another clone
/// builds (spec 215), naming that run and what this start left of the item here ([`item_left`]).
fn built_elsewhere(other: &runscope::BuiltElsewhere, base_tip: &str, tree: &str) -> String {
    format!("{other}.{}", item_left(&other.item, base_tip, tree))
}

/// What a start that refuses once its item is anchored says it left: the item `item` at `base_tip` in
/// its tree `tree`, with the commands that remove them and restore the item, since nothing is removed
/// here; nothing with no repository, where `tree` is `""`.
fn item_left(item: &str, base_tip: &str, tree: &str) -> String {
    if tree.is_empty() {
        return String::new();
    }
    format!(
        " The item {item:?} is at {base_tip}, in its tree {tree}: once nothing there is wanted, \
         `git worktree remove {tree}` then `git branch -D {item}` remove them, and `git branch \
         {item} {base_tip}` restores the item"
    )
}

/// EXACTLY ONE ROOT (spec 89, criterion 4): refuses BEFORE any scratch reclaim or scratch write
/// when the store the invoking `command` is about to open, the repository `git` resolved for the
/// same `cwd`, and the scratch root it is about to use disagree on their owning root - a
/// three-way check, not two. `rigger critique`
/// (which writes a critique's transcript and liveness marker into it and removes them, spec 112)
/// and `rigger run` (whose teardown reclaims it) call it; `command` names the invoking command in
/// the refusal, as [`resolve_main_worktree_or_refuse`](super::resolve_main_worktree_or_refuse) takes it.
///
/// LEG ONE (`cwd` vs `repo`): `RIGGER_DIR` is opened cwd-relative (never walked up), while
/// `repo` can walk PAST a `.git`-less `cwd` to an ENCLOSING repository - the two diverge
/// exactly when `cwd` has no `.git` of its own, e.g. a test fixture nested under a scratch
/// root (u87c3, 2026-09-11): the fixture's own store held none of the real run's events,
/// `git` resolved the REAL enclosing repository, so a reclaim keyed on the fixture's events
/// would remove every live worktree of the run actually using that scratch root.
///
/// LEG TWO (`scratch_root` vs `repo`, round 2 adjudication
/// `adv-u89c4-r2-one-root-check-is-two-of-three-scratch-root-never-compared`): leg one alone
/// still lets a scratch root aimed at an unrelated real repository through unrefused.
/// `RIGGER_TMPDIR` (read unconditionally by `worktree::scratch_root_from_env`, ahead of any
/// repo-derived default) can point `scratch_root` anywhere; run from the real repository root
/// (so leg one passes) with `RIGGER_TMPDIR` aimed at some OTHER real project's own scratch
/// tree, this command would act on THAT project's real worktrees using this run's
/// events - the same hazard leg one guards against, reached from the opposite direction.
/// Resolved with the SAME "which repository does this path belong to" primitive leg one
/// already trusts (`git_repo_at`, not raw path containment): a scratch root with NO
/// enclosing git repository of its own - the common case for an arbitrary external tmp
/// directory, e.g. `tests/cli.rs`'s
/// `the_liveness_marker_path_follows_a_non_default_scratch_root` - is vacuously safe (there
/// is no OTHER repository's worktrees to endanger, and the default `<repo>/.rigger/tmp`
/// naturally resolves back to `repo` itself); only a scratch root whose OWN git toplevel
/// resolves to a DIFFERENT repository than the one leg one just verified trips the refusal.
///
/// A repo-less `cwd` (`repo` empty) has nothing to cross-check, matching every other
/// repo-gated branch in `run_cli`.
pub(crate) fn refuse_unless_one_root(
    cwd: &Path,
    repo: &str,
    scratch_root: Option<&str>,
    command: &str,
) -> Result<(), String> {
    if repo.is_empty() {
        return Ok(());
    }
    let cwd_canon = canonical_or_spelled(cwd);
    let repo_canon = canonical_or_spelled(Path::new(repo));
    if cwd_canon != repo_canon {
        return Err(format!(
            "{command}: refusing - the store this command would open and the repository git \
             resolved for this directory disagree on their root: git toplevel (and the scratch \
             root this command uses, {scratch}) is {repo}, but the store under {RIGGER_DIR} \
             would be opened relative to the current directory {cwd} instead - a DIFFERENT root. \
             This shape arises when the current directory has no `.git` of its own (e.g. a test \
             fixture nested under a scratch root): `git rev-parse` then walks UP past it to an \
             ENCLOSING repository while the store stays right here, so this command would act on \
             that enclosing repository's real worktrees and scratch using THIS directory's own \
             (unrelated) events. Re-run from the repository root.",
            scratch = scratch_root.unwrap_or("(none)"),
            cwd = cwd_canon.display(),
        ));
    }
    if let Some(scratch) = scratch_root.map(str::trim).filter(|s| !s.is_empty()) {
        let scratch_repo = git_repo_at(Path::new(scratch))?;
        if !scratch_repo.is_empty() {
            let scratch_repo_canon = canonical_or_spelled(Path::new(&scratch_repo));
            if scratch_repo_canon != repo_canon {
                return Err(format!(
                    "{command}: refusing - the scratch root this command would use belongs to \
                     a DIFFERENT repository than the one this command resolved: git toplevel \
                     (and the store under {RIGGER_DIR}, opened relative to the current directory \
                     {cwd}) is {repo}, but the scratch root {scratch} resolves to the \
                     repository {scratch_repo} instead - a DIFFERENT root. This shape arises \
                     when `RIGGER_TMPDIR` (or `defaults.workdir`) is pointed at another \
                     project's own scratch tree: this command would then act on THAT \
                     project's real worktrees and scratch using this project's events. Point the \
                     scratch root back under {repo}, or re-run from the repository the scratch \
                     root belongs to.",
                    cwd = cwd_canon.display(),
                    scratch_repo = scratch_repo_canon.display(),
                ));
            }
        }
    }
    Ok(())
}

/// The file in a scratch root that says which clone works under it ([`claim_scratch_root`]).
const SCRATCH_CLAIM: &str = "clone.lock";

/// Claim the scratch root `scratch` for the clone at `cwd` before `command` writes or sweeps anything
/// (spec 215), refusing, naming both, where another clone that still stands works under it: each
/// would sweep the other's trees and caches as its own leavings, and no record tells them apart,
/// since two clones need not share one. The claim is the clone's path and host in [`SCRATCH_CLAIM`],
/// read and written under that file's lock, so of two clones starting at once one is refused. It is
/// not held past this call: it stays in the root it describes, for the clone's next start to find as
/// its own. A clone is its path: a machine renamed since keeps its claim. A clone gone from its own
/// host ([`rigger_os::host::clone_is_gone`]) gives the root up, and a claim that does not read,
/// which only a write cut short leaves, is nobody's.
pub(crate) fn claim_scratch_root(cwd: &Path, scratch: Option<&str>, command: &str) -> Res {
    let Some(root) = scratch else {
        return Ok(());
    };
    let lock = scratch_root_of_no_other(cwd, root, command)?;
    lock.replace(&serde_json::to_string(&clone_at(cwd))?)?;
    Ok(())
}

/// [`scratch_root_of_no_other`] for a command that sweeps the scratch root `root` and starts no work
/// under it: it claims nothing, and a root no clone claimed is read as nobody's and given no claim.
pub(super) fn refuse_anothers_scratch_root(
    cwd: &Path,
    root: &str,
    command: &str,
) -> Result<Option<HeldLock>, Box<dyn std::error::Error>> {
    if !Path::new(root).join(SCRATCH_CLAIM).exists() {
        return Ok(None);
    }
    scratch_root_of_no_other(cwd, root, command).map(Some)
}

/// The claim of the scratch root `root`, its lock held, or `command`'s refusal where it names a clone
/// other than the one at `cwd` that still stands.
fn scratch_root_of_no_other(
    cwd: &Path,
    root: &str,
    command: &str,
) -> Result<HeldLock, Box<dyn std::error::Error>> {
    let file = Path::new(root).join(SCRATCH_CLAIM);
    let claim = HeldLock::take(&file)
        .and_then(|lock| Ok((lock.contents()?, lock)))
        .map_err(|e| {
            format!(
                "{command}: the claim {} cannot be read: {e}",
                file.display()
            )
        });
    let (claimed, lock) = claim?;
    let (here, host) = clone_at(cwd);
    let claimed = serde_json::from_str::<(String, String)>(&claimed).ok();
    if let Some((clone, on)) =
        claimed.filter(|(clone, on)| *clone != here && !rigger_os::host::clone_is_gone(clone, on))
    {
        return Err(format!(
            "{command}: refusing - the scratch root {root} is the one the clone {clone} on {on} \
             works under, and this is the clone {here} on {host}: each would sweep the work of the \
             other. Give this one a scratch root of its own, with RIGGER_TMPDIR or \
             `defaults.workdir`, or remove {} once that clone uses another",
            file.display()
        )
        .into());
    }
    Ok(lock)
}

/// The project scratch root `rigger run` and `rigger critique` work under: `None` in a project
/// with no git repository, where nothing keys a scratch root and no liveness marker or
/// transcript is written; else the root `scratch_root_from_env` resolves for the repository and
/// `defaults.workdir`. The one home of that rule, so the roots a hosted run writes under and
/// reclaims, a critique writes under, and [`refuse_unless_one_root`] checks, can never
/// disagree.
pub(crate) fn project_scratch_root(repo: &str, cfg: &config::Config) -> Option<String> {
    (!repo.is_empty())
        .then(|| rigger::worktree::scratch_root_from_env(repo, &cfg.workflow.defaults.workdir))
}

/// The progress store (`progress.db`) of the store `loc`, the separate log a headless host
/// records a spawn's launch and live activity to, never the run stream.
pub(super) fn open_progress_backend(
    loc: &StoreLocation,
) -> Result<Store, Box<dyn std::error::Error>> {
    Ok(Store::open(&loc.file("progress.db"))?)
}

/// This binary's own path, so a child rigger process is always the same build as its parent (no
/// PATH ambiguity); `rigger` on `$PATH` when the path cannot be read.
pub(crate) fn running_executable() -> String {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "rigger".to_string())
}

/// How every agent session this process launches holds its process tree: the containment this
/// OS gives a tree kept by this very build
/// ([`rigger::child_tree::Containment::of_running_binary`]), detected once per process, so the
/// probe runs at most once however many sessions launch.
pub(crate) fn session_containment() -> &'static rigger::child_tree::Containment {
    static CONTAINMENT: std::sync::OnceLock<rigger::child_tree::Containment> =
        std::sync::OnceLock::new();
    CONTAINMENT.get_or_init(rigger::child_tree::Containment::of_running_binary)
}

/// Load the config a RUN will drive, refusing to start when a gating persona guarantees an
/// integration-gate stall (spec 18, unit 2). This is the single load seam the run entry
/// (`run_cli`) and `rigger gate` share, so the run-start refusal cannot be present
/// at one entry and silently missing at another. `run_cli` calls it for both its loads: the main
/// checkout's before the step lock and, in a repository, the item's tree's after the anchor.
///
/// The integration gate reads a gating agent's RESULT channel for a `{"verdict":...}` line and
/// never reads emitted events (a deliberate load-bearing decision); a gating persona (a review
/// adjudicator on any tier, or a plan-critique adjudicator) that records its verdict ONLY via
/// `rigger_emit` is therefore a guaranteed stall - the gate finds no verdict, folds it as a
/// non-approval, and the unit remediates until it escalates. Rather than begin that doomed run,
/// `rigger run` refuses up front with the SAME deterministic fix message
/// `rigger validate` gives. The check itself has ONE authority - `config::lint_gating_verdict_lines`
/// (spec 18, unit 1) - reused here, never re-derived; this seam only wires it onto the run path.
pub(crate) fn load_run_config(dir: &str) -> Result<config::Config, Box<dyn std::error::Error>> {
    let cfg = config_store::load(dir)?;
    config::lint_gating_verdict_lines(&cfg)?;
    Ok(cfg)
}

/// The refusal a run started outside a rigger project gives: `cwd` holds no workflow file, so
/// there is nothing to drive.
#[derive(Debug, thiserror::Error)]
#[error(
    "{command}: not a rigger project - {cwd} has no {RIGGER_DIR}/{WORKFLOW_FILE}; run \
     `rigger setup` in the project root first, or run from the directory that holds it"
)]
struct NotAProject {
    command: &'static str,
    cwd: String,
}

/// Refuse, creating nothing, unless `cwd` holds a rigger project's workflow file.
fn refuse_outside_a_project(cwd: &Path, command: &'static str) -> Res {
    if cwd.join(RIGGER_DIR).join(WORKFLOW_FILE).is_file() {
        return Ok(());
    }
    Err(Box::new(NotAProject {
        command,
        cwd: cwd.display().to_string(),
    }))
}

pub(crate) fn cmd_run(args: &[String]) -> Res {
    let parsed = parse_run_args(args)?;
    if let Some(root) = &parsed.at_login {
        return relaunch_at_login(root, &*login_start());
    }
    let left = std::cell::OnceCell::new();
    let ran = run_cli(&parsed, &*sleep_hold(), &left);
    // A release or an answer that landed once the driver had read its hold found the step lock held,
    // so it started nothing; the lock is free now, and one of the two sees both.
    if let Some((loc, selection)) = left.get() {
        relaunch_if_released(&Site::here(), loc, selection);
    }
    ran
}

/// `rigger resume-unit <unit> [--attempts N]` (default `N`: 1) - spec 88, criterion 3
/// (ESCALATION RESUMES). An escalated unit is otherwise final: this is the one operator
/// lever that gives it another chance without replanning the whole spec. Appends
/// [`ledger::TYPE_UNIT_RESUMED`] (`{unit, attempts_granted, by: "operator"}`) to the
/// CURRENT run's stream; the ledger folds it back to a mid-remediation `Failed` unit
/// with a widened per-unit bound ([`ledger::Unit::resume_bound`]), so the next `rigger
/// run` re-parks the implementer on the unit's SAME durable branch (resume-continuity
/// already treats `Failed` this way - no second resume path is introduced) and
/// `rigger status` names the grant until it is spent or superseded by a fresh resume.
///
/// Refuses loudly, appending nothing, when: the unit is unknown to the current run; it waits for
/// a question that holds it, whatever its status, its questions answered or not
/// ([`rigger::questions::waiting`], spec 202), the refusal reading the piece as every surface does,
/// the questions left named; its status is not `Escalated` (only a unit that genuinely gave up may be
/// resumed - a mid-remediation or already-landed unit has nothing to resume FROM). Each of
/// these refusals of a piece whose answers have come ([`rigger::questions::answered`]) names what
/// sets it going ([`what_sets_going`]). It refuses too when its
/// recorded durable branch no longer exists in the repo (deleted or reclaimed out of band) -
/// named alongside a `git reflog` hint, per the spec's own constraints walk, since a
/// resume with no branch to re-park the implementer on would strand the implementer on
/// a fresh, empty checkout instead of the unit's actual prior work. A unit that escalated
/// as a speculation group is granted without its branch: the group re-enters on fresh lane
/// worktrees.
pub(crate) fn cmd_resume_unit(args: &[String]) -> Res {
    let mut unit_id: Option<&str> = None;
    let mut attempts_granted: u32 = 1;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--attempts" => {
                let raw = it.next().ok_or(
                    "resume-unit: --attempts expects a number: \
                     rigger resume-unit <unit> [--attempts N]",
                )?;
                attempts_granted =
                    raw.parse::<u32>().ok().filter(|n| *n >= 1).ok_or_else(|| {
                        format!("resume-unit: --attempts value {raw:?} must be a positive integer")
                    })?;
            }
            other if unit_id.is_none() && !other.starts_with("--") => {
                unit_id = Some(other);
            }
            other => {
                return Err(format!(
                    "resume-unit: unknown argument {other:?} \
                     (usage: rigger resume-unit <unit> [--attempts N])"
                )
                .into());
            }
        }
    }
    let unit_id = unit_id
        .ok_or("resume-unit: expected a unit id: rigger resume-unit <unit> [--attempts N]")?;

    on_the_run(|loc, store| {
        // The run with every decision carried over, so a question asked before it started holds.
        let read = runscope::read::read_run(store, conductor::STREAM)?;
        let run_events = &runscope::current_run(&read);
        let rs = ledger::project(run_events)?;
        let sets_going =
            match rigger::questions::answered(&rigger::questions::asked(&read), unit_id) {
                true => format!("; {}", what_sets_going(&loc.dir, &rs)),
                false => String::new(),
            };

        let unit = rs.units.get(unit_id).ok_or_else(|| {
            format!("resume-unit: no unit {unit_id:?} in the current run{sets_going}")
        })?;
        let waiting = rigger::questions::waiting(&read);
        if let Some(waits) = waiting.get(unit_id).filter(|waits| !waits.going) {
            return Err(format!(
                "resume-unit: unit {unit_id:?} is {} - a piece handed back for a question is not \
                 resumed by hand, so nothing was granted{sets_going}",
                waits.line()
            )
            .into());
        }
        if unit.status != ledger::Status::Escalated {
            return Err(format!(
                "resume-unit: unit {unit_id:?} is not escalated (status: {:?}) - only a unit \
                 that has genuinely given up (\"escalated (awaiting a human)\") can be \
                 resumed{sets_going}",
                unit.status.as_str()
            )
            .into());
        }
        let branch = unit.branch.clone();
        if !branch.is_empty()
            && !conductor::escalated_as_speculation_group(run_events, unit_id)
            && !rigger::worktree::branch_exists(&loc.repo_root(), &branch)
        {
            return Err(format!(
                "resume-unit: unit {unit_id:?}'s durable branch {branch:?} is gone (deleted or \
                 reclaimed) - refusing to resume with nothing to re-park the implementer on. \
                 Check `git reflog` for its last commit and recreate the branch at that sha \
                 before retrying."
            )
            .into());
        }

        let ev = Event::new(
            ledger::TYPE_UNIT_RESUMED,
            serde_json::to_vec(
                &serde_json::json!({"unit": unit_id, "attempts_granted": attempts_granted, "by": "operator"}),
            )?,
        );
        // The folding store puts the resume on the log first and opens `graph.db` only after (spec
        // 101), so a graph that cannot be had costs the operator's recovery verb only the fold,
        // which it says.
        store.append(
            conductor::STREAM,
            ExpectedRevision::Any,
            std::slice::from_ref(&ev),
        )?;

        println!(
            "resumed unit {unit_id:?}: {attempts_granted} attempt(s) granted (by operator) - the \
             next `rigger run` re-parks its implementer on {branch:?}"
        );
        Ok(())
    })
}

/// Reclaim the run's run-level shared scratch at a terminal run state (spec 34, criterion 3),
/// once `rigger run`'s conductor loop returns done:
/// `agent-scratch` (probe repos + verify builds a worker parks there), `agent-live` (per-spawn
/// liveness markers), `agent-stream` (a headless host's raw transcripts), and the SHARED build
/// cache - `cargo-target` and `target` directly under the scratch root, the driver's
/// `CARGO_TARGET_DIR`, the unbounded multi-GB leak. These are run-level areas a live spawn
/// may still be building into while the run drives; once the run is terminal and no spawn is
/// live they are pure residue, so this teardown - and only this teardown - reclaims them. The
/// two build-cache names mirror exactly what `rigger validate`'s residue report flags as a
/// shared cache (`scan_residue`), so validate-reports and run-reclaims stay in lockstep.
///
/// The three agent areas are reclaimed entry by entry ([`remove_agent_area_entries`]), each area
/// then removed once empty: a critique run's entries (`critique-<hash>`) share those areas and
/// are left to that critique's own next call, so a critique still running as the run ends keeps
/// its scratch and its processes. Each reclaimed entry and the bare `target` are
/// reaped-then-removed (spec 23): any process still rooted in one is reaped BEFORE the dir is
/// removed so nothing outlives a dir holding a now-deleted cwd. Scoped to the EXACT
/// dir removed under the resolved scratch `root` (`RIGGER_TMPDIR` > `defaults.workdir` > repo
/// default), never a hardcoded `.rigger/tmp`, so a relocated scratch root stays safe and only
/// rigger's own scratch is ever reaped. Every half is best-effort - a missing area is a graceful
/// no-op (platform-tolerant, idempotent), never an error that fails the run. Per-unit worktrees
/// and their `cargo-target-<slug>` caches are NOT this function's concern - those are reclaimed
/// by `Worktree::remove` at the end of their unit's stage, never while a later stage of the same
/// unit still needs them.
///
/// The bare `cargo-target`/`target` removals are the first code to delete those names directly
/// under the root (`Worktree::remove` and `rigger validate` only ever touch the per-unit
/// `cargo-target-<slug>` siblings), so this is safe ONLY because `root` is the RESOLVED rigger
/// scratch root (`RIGGER_TMPDIR` > `defaults.workdir` > the repo default `.rigger/tmp`), a
/// directory rigger owns end to end - never the repo root. An operator who misconfigures the
/// scratch root TO the repo root would have rigger park every worker's scratch there too, so the
/// misconfiguration is self-evident long before this teardown; this function does not re-derive
/// or second-guess `root`, it trusts the one resolution authority all scratch paths share.
///
/// The `cargo-target` reap (spec 77 criterion 5, BOUNDED SHARED CACHE) routes through
/// [`reclaim_shared_build_cache`] - the SAME guarded reclaim `rigger reset --build-cache`
/// calls - rather than a second, unguarded `remove_dir_all` over the identical resource:
/// spec 77's Global Constraint 3 (fail-safe deletion only, skip anything a liveness guard
/// claims) is spec-wide, and this run-teardown fires automatically and unconditionally
/// whenever a run reaches a terminal state with no live worker, which says nothing about
/// whether a rigger-launched build (an agent's own manual `cargo test` against this exact
/// shared cache, per the driver's own scratch-policy convention) is still mid-flight.
/// Contention here is a SILENT best-effort skip (never a loud refusal) - matching every
/// other area this function reaps: a still-building cache is simply left for a LATER
/// teardown, exactly like a missing area is a graceful no-op. The bare `target` dir (a
/// defensive sweep for a build that ran with no `CARGO_TARGET_DIR` override at all,
/// landing in the ambient cwd-relative default) is NOT this guard's concern - the naming
/// convention and guard protocol are specifically for the shared `cargo-target` name every
/// rigger-directed build actually targets; `target` stays a bare reap as before.
fn reclaim_run_scratch(root: &str) {
    let base = std::path::Path::new(root);
    remove_agent_area_entries(base, |name| !review::is_critique_run(name));
    for area in AGENT_AREAS {
        let _ = std::fs::remove_dir(base.join(area));
    }
    let _ = reclaim_shared_build_cache(&base.join(rigger::worktree::SHARED_BUILD_CACHE_NAME), base);
    reap_then_remove_dir(&base.join("target"), base);
}

/// The one teardown every ending of a `rigger run` passes through: dropped as `run_cli` returns,
/// done, halted, escalated or failed, it reclaims the run-level scratch ([`reclaim_run_scratch`])
/// unless the run ended with a unit awaiting a human, whose review resumes it. No spawn of the run
/// is live by then: the run reaps every earlier launch at its start and the driver reaps each
/// launch it makes before the conductor returns. A log that cannot be read reclaims nothing, and a
/// project with no scratch root has none to reclaim.
struct RunTeardown<'a> {
    scratch: Option<&'a str>,
    store: &'a dyn EventStore,
}

impl Drop for RunTeardown<'_> {
    fn drop(&mut self) {
        if let Some(root) = self.scratch.filter(|_| awaits_no_human(self.store)) {
            reclaim_run_scratch(root);
        }
    }
}

/// Whether the current run's log reads, and no unit of it awaits a human's review.
fn awaits_no_human(store: &dyn EventStore) -> bool {
    runscope::read::read_current_run(store, conductor::STREAM)
        .ok()
        .and_then(|(events, _)| ledger::project(&events).ok())
        .is_some_and(|rs| rs.manual_review.is_empty())
}

/// The agent areas under a scratch root, each holding one entry per run: the scratch a worker
/// parks probe repos and verify builds in, per-spawn liveness markers, and a headless host's raw
/// transcripts.
const AGENT_AREAS: [&str; 3] = [
    rigger::driver::replay::SPAWN_SCRATCH_SUBDIR,
    rigger::liveness::MARKER_SUBDIR,
    claude_code::AGENT_STREAM_SUBDIR,
];

/// Remove every entry of the [`AGENT_AREAS`] under `scratch_root` whose name `takes` accepts: a
/// directory through the reap-then-remove every scratch removal shares, scoped to
/// `scratch_root`, anything else as a file. Best-effort: an area or entry that cannot be read or
/// removed stays for a later call.
pub(crate) fn remove_agent_area_entries(scratch_root: &Path, takes: impl Fn(&str) -> bool) {
    for area in AGENT_AREAS {
        let Ok(entries) = std::fs::read_dir(scratch_root.join(area)) else {
            continue;
        };
        for entry in entries.flatten() {
            if !takes(&entry.file_name().to_string_lossy()) {
                continue;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                reap_then_remove_dir(&entry.path(), scratch_root);
            } else {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// AN ITEM NAME GIT CANNOT HOLD APART (spec 165): refuse, before any item or item tree is
/// made, a start whose item `item` would not be a branch of its own in the repository at `desk`:
/// its spec `spec` stems to nothing, so it would share the item of a start with no spec; git refuses `item` as a branch
/// name ([`rigger::worktree::branch_name_is_valid`]); or `item` differs only in case from an
/// existing item, and a case-insensitive filesystem stores the two loose refs as one file. A read
/// git cannot answer refuses in git's words. `cmd` labels the refusal.
fn refuse_an_item_git_cannot_hold(desk: &str, spec: Option<&str>, item: &str, cmd: &str) -> Res {
    let rename = "so it refuses and made no item; rename the spec, and if a run recorded this \
                  path, start the renamed spec with `--fresh`";
    if let Some(spec) = spec.filter(|spec| ledger::spec_stem(spec).is_empty()) {
        return Err(format!(
            "{cmd}: the spec {spec:?} leaves no name for its item branch, {rename}"
        )
        .into());
    }
    if !rigger::worktree::branch_name_is_valid(desk, item)? {
        return Err(
            format!("{cmd}: git cannot hold the item {item:?} as a branch name, {rename}").into(),
        );
    }
    let items = rigger::worktree::item_branches(desk)?;
    if let Some(other) = items
        .iter()
        .find(|other| *other != item && other.eq_ignore_ascii_case(item))
    {
        return Err(format!(
            "{cmd}: the item {item:?} differs only in case from the existing item {other:?}, \
             which a case-insensitive filesystem stores as one, so it refuses and made no item; \
             this start stays refused while {other:?} exists: `rigger reset --runs` deletes it \
             once it has landed, and `git worktree remove` of its tree, then `git branch -D \
             {other}`, delete it once its work is held elsewhere"
        )
        .into());
    }
    Ok(())
}

/// A BASE NAMING AN ITEM (spec 165): refuse, before any item is made, a start whose effective base
/// `base` names an item by name ([`ledger::names_an_item`]), whether or not that ref resolves and
/// whatever the planned anchor: an absent item would be cut from another item's unlanded work, and
/// a mint would record the item as the run's base. `cmd` labels the refusal.
fn refuse_a_base_naming_an_item(base: &str, cmd: &str) -> Res {
    if ledger::names_an_item(base) {
        return Err(format!(
            "{cmd}: the base {base:?} names an item, so it refuses and made no item; start again \
             with `--base` and `RIGGER_BASE` naming no item, such as the branch that item lands \
             on once it has landed"
        )
        .into());
    }
    Ok(())
}

/// THE ITEM TREE (spec 164): stand `item`, the branch a run of its spec drives, up in its own
/// tree under the scratch root `scratch`, working from the desk `desk`, and answer how the item
/// was stood up and the directory of its tree. An item that exists is reused where it stands; an
/// absent one is cut with no upstream from `base`, or from `HEAD` when `base` does not resolve
/// ([`Worktree::planned_run_branch_setup`]). Its tree is `<scratch>/<item_tree_name>`, named for
/// the desk's main checkout as `rigger reset --runs` names it, and [`Worktree::create`] answers
/// it: a tree there is adopted, on the item or, while the item is checked out nowhere, off it, so
/// the caller checks the tree's branch ([`refuse_unless_on_branch`]); a tree removed is added
/// again, a registration whose directory is gone is pruned and added again, and a directory git
/// does not list is cleared first. An item checked out outside the scratch root refuses in
/// `create`'s words; one checked out in another directory under it, which `create` adopts,
/// refuses here, naming that directory, and nothing there is changed. The desk's `HEAD`, index
/// and files are never written.
fn ensure_item(
    desk: &str,
    item: &str,
    base: &str,
    scratch: &str,
) -> Result<(RunBranchSetup, String), rigger::worktree::Error> {
    let setup = Worktree::planned_run_branch_setup(desk, item, base);
    match setup {
        RunBranchSetup::Reused => {}
        RunBranchSetup::CreatedFromBase => drop(Worktree::create_branch_at(desk, item, base)?),
        RunBranchSetup::CreatedFromHead => drop(Worktree::create_branch_at(desk, item, "HEAD")?),
    }
    let main = Site::of(Path::new(desk))
        .project_root()
        .map_err(rigger::worktree::Error)?;
    let name = rigger::spawn::item_tree_name(&main.to_string_lossy(), item);
    let own = format!("{scratch}/{name}");
    let found = Worktree::create(desk, &own, item, scratch)?.dir;
    if canonical_or_spelled(Path::new(&found)) != canonical_or_spelled(Path::new(&own)) {
        return Err(rigger::worktree::Error(format!(
            "the item {item:?} is checked out at {found}, a tree other than its own, {own}: \
             nothing there is adopted or changed\n\
             `git -C {desk} worktree remove {found}` removes that tree once nothing in it is \
             wanted, and the next start adds the item's own"
        )));
    }
    Ok((setup, found))
}

/// ON ITS ITEM (spec 165): refuse a `command` start whose item's tree `dir` is not on the item
/// `branch` ([`rigger::worktree::head_off_branch`]), naming the tree, what git's status there
/// reads and the command that switches it back, which is never run here. A tree git cannot read
/// refuses in git's words. `changed` says what the start changed before this.
fn refuse_unless_on_branch(dir: &str, branch: &str, command: &str, changed: &str) -> Res {
    let off = rigger::worktree::head_off_branch(dir, branch).map_err(|e| {
        format!(
            "{command}: could not read what the item's tree {dir} is on, so it refuses and \
             {changed}: {}",
            e.0
        )
    })?;
    if let Some(on) = off {
        return Err(format!(
            "{command}: the item's tree {dir} whose git status reads \"{on}\", not the item \
             {branch:?}, so it refuses and {changed}; switch that tree back to the item (`git -C \
             {dir} switch {branch}`) and start it again"
        )
        .into());
    }
    Ok(())
}

/// Anchor a run on `item` before a run entry drives the conductor, so every unit worktree
/// branches off the item and integration merges never land on the operator's own branch (spec
/// 18, criterion 6 threads `--base` here): [`ensure_item`] stands the item up in its tree under
/// `scratch`, reusing an existing item untouched, and this answers that tree and the commit the
/// item is at there, the tip the run starts from. A tree off the item is refused, left as it
/// stands ([`refuse_unless_on_branch`]), the refusal naming the item when this start cut it
/// again. An item that stands somewhere other than the base the operator asked for is said on
/// stderr, an advisory and no error, so a divergence is never silent: a cut from the desk's
/// `HEAD`, said before that refusal, since the cut stands though the start does not, and a
/// reused item handed an explicit base. `cmd` labels the command in the errors and the
/// advisories. A failure aborts the run with an actionable error
/// rather than driving the conductor on the wrong branch - isolation is a precondition, not
/// best-effort: an item or tree `ensure_item` could not prepare is named with where the item is
/// checked out, in git's words or `ensure_item`'s. Callers guard this on a real repo (a
/// repo-less invocation has no item). The base refusals run BEFORE this, gated on
/// [`Worktree::planned_run_branch_setup`], so a wrong-base run is refused without ever making
/// an item to anchor here.
fn anchor_run_branch(
    desk: &str,
    item: &str,
    cmd: &str,
    base: &str,
    base_explicit: bool,
    scratch: &str,
) -> Result<(String, String), Box<dyn std::error::Error>> {
    let (setup, tree) = ensure_item(desk, item, base, scratch).map_err(|e| {
        format!(
            "{cmd}: could not prepare the item {item:?} and its tree (base {base:?}), so the run \
             did not start; resolve what this names (the item, its tree, or where the item is \
             checked out) and retry: {e}"
        )
    })?;
    let changed = match setup {
        RunBranchSetup::Reused => "changed no item or item tree".to_string(),
        RunBranchSetup::CreatedFromBase | RunBranchSetup::CreatedFromHead => {
            format!("changed no item tree, but cut the item {item:?} again")
        }
    };
    // The configured base did not resolve, but the desk's `HEAD` is a real commit (an unborn one
    // is refused before this, `refuse_when_base_unreachable`), so a PR still applies to the item.
    if setup == RunBranchSetup::CreatedFromHead {
        rigger::whole_line::say(format_args!(
            "{cmd}: base {base:?} did not resolve, so the item {item:?} was anchored on the \
             current HEAD instead (unit isolation is intact, but not anchored on {base:?}). Fetch \
             the base or pass an existing ref as --base to anchor there."
        ));
    }
    refuse_unless_on_branch(&tree, item, cmd, &changed)?;
    let base_tip = rigger::worktree::branch_tip(desk, item).unwrap_or_default();
    // Reusing the item on the default base at every start is the expected steady state and stays
    // silent; only an EXPLICIT --base that got ignored (because re-anchoring would orphan
    // integrated work), an adopting relaunch's included, is worth a word, so the operator is not
    // left thinking their re-anchor took effect.
    if setup == RunBranchSetup::Reused && base_explicit {
        rigger::whole_line::say(format_args!(
            "{cmd}: the item {item:?} already exists and was reused at {base_tip} (its integrated \
             work is preserved); --base {base:?} was NOT applied. Re-anchoring an existing item \
             would discard integrated units; `rigger reset --runs` deletes the item once its work \
             has landed, and the next start of its spec then anchors it on its base."
        ));
    }
    Ok((tree, base_tip))
}

/// One beat of the supervisor (spec 105 LIVENESS): a [`SupervisorBeat`] on the progress stream of
/// the run current at this beat, re-read here so the beat follows whichever run is current. Only
/// the current run's `RunStarted` is read, from its boundary, since a beat wants one id every
/// interval for as long as the run lives. A run log that cannot be read, or that names no run, beats nothing, and a write the
/// progress store refuses is ignored: the next tick is the retry either way.
///
/// [`SupervisorBeat`]: rigger::progress::SupervisorBeat
fn beat(run_store: &dyn EventStore, progress: &dyn EventStore) {
    if let Ok(Some(run)) = runscope::read::read_current_run_id(run_store, conductor::STREAM) {
        let _ = rigger::progress_store::append_stamped(
            progress,
            &run,
            &rigger::progress::SupervisorBeat::default(),
            "the supervisor beat",
        );
    }
}

/// Hand back what `drive` returns, with the supervisor beating beside it ([`ticking`] a [`beat`]
/// each `interval`): a beat as `drive` starts, so an adopting supervisor is on record at once, and
/// none once `drive` returns. A failed beat freezes silent time and no host state hangs on it, but
/// a beat still running as `drive` returns is waited out, and one that panics is re-raised then.
fn beating<T>(
    run_store: &dyn EventStore,
    progress: &dyn EventStore,
    interval: std::time::Duration,
    drive: impl FnOnce() -> T,
) -> T {
    ticking(interval, || beat(run_store, progress), drive)
}

/// Hand back what `drive` returns, with `tick` running beside it on a thread of its own: once as
/// `drive` starts, then once each `interval` after the last tick ends. The thread sleeps on a
/// channel whose one sender lives only as long as `drive`, so `drive`'s return wakes it at once and
/// it ticks no further; the scope joins it, so a tick still running when `drive` returns is waited
/// out, never cut short.
fn ticking<T>(
    interval: std::time::Duration,
    tick: impl Fn() + Send,
    drive: impl FnOnce() -> T,
) -> T {
    use std::sync::mpsc::channel;

    std::thread::scope(|scope| {
        let (_driving, driven) = channel::<()>();
        scope.spawn(move || {
            tick();
            tick_until_stopped(&driven, interval, &tick);
        });
        drive()
    })
}

/// Call `tick` once each `interval` until `stop` receives or its sender drops. The wait is a
/// `recv_timeout` on `stop`, so the sender's drop ends it at once, never after a full interval.
fn tick_until_stopped(
    stop: &std::sync::mpsc::Receiver<()>,
    interval: std::time::Duration,
    tick: impl Fn(),
) {
    while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = stop.recv_timeout(interval) {
        tick();
    }
}

/// Which adapter of an OS facility a knob selects ([`adapter_knob`]).
enum Knob {
    /// The host's own.
    Host,
    /// The recording fake, appending to the file at this path.
    Record(PathBuf),
    /// A fake answering every call unavailable with this reason.
    Unavailable(String),
}

/// The adapter of the OS facility `facility` the variable `var` selects: unset, the host's;
/// `record:<path>`, the recording fake appending to `<path>`; `unavailable:<reason>`, a fake
/// answering `<reason>`; any other value, a fake answering that the value names no adapter, so a
/// mistyped knob never takes the host's facility unasked.
fn adapter_knob(var: &str, facility: &str) -> Knob {
    let Some(knob) = std::env::var_os(var) else {
        return Knob::Host;
    };
    let knob = knob.to_string_lossy();
    if let Some(path) = knob.strip_prefix("record:") {
        return Knob::Record(PathBuf::from(path));
    }
    Knob::Unavailable(match knob.strip_prefix("unavailable:") {
        Some(why) => why.to_string(),
        None => format!("{var}={knob} names no {facility} adapter"),
    })
}

/// The keep-awake adapter [`KEEP_AWAKE_ENV`] selects ([`adapter_knob`]): the host's
/// [`OsSleepHold`], a [`RecordingSleepHold`] or an [`UnavailableSleepHold`].
fn sleep_hold() -> Box<dyn SleepHold> {
    match adapter_knob(KEEP_AWAKE_ENV, "keep-awake") {
        Knob::Host => Box::new(OsSleepHold),
        Knob::Record(path) => Box::new(RecordingSleepHold(path)),
        Knob::Unavailable(why) => Box::new(UnavailableSleepHold(why)),
    }
}

/// The login-start adapter [`LOGIN_START_ENV`] selects ([`adapter_knob`]): the host's
/// [`OsLoginStart`], a [`RecordingLoginStart`] or an [`UnavailableLoginStart`].
pub(super) fn login_start() -> Box<dyn LoginStart> {
    match adapter_knob(LOGIN_START_ENV, "login-start") {
        Knob::Host => Box::new(OsLoginStart),
        Knob::Record(path) => Box::new(RecordingLoginStart(path)),
        Knob::Unavailable(why) => Box::new(UnavailableLoginStart(why)),
    }
}

/// Append `line` to the recording fake's file at `path`, a failure answered unavailable.
fn record_line(path: &Path, line: &str) -> Result<(), Unavailable> {
    append_line(path, line)
        .map_err(|e| Unavailable(format!("cannot record to {}: {e}", path.display())))
}

/// The keep-awake fake [`KEEP_AWAKE_ENV`]'s `record:<path>` selects: an acquire appends the line
/// `acquire <reason>` to the file at `<path>` and its guard's drop appends `release`, so a test
/// reads when a driver held the machine awake. An acquire it cannot record answers unavailable.
struct RecordingSleepHold(PathBuf);

impl SleepHold for RecordingSleepHold {
    fn acquire(&self, reason: &str) -> Result<SleepGuard, Unavailable> {
        record_line(&self.0, &format!("acquire {reason}"))?;
        let record = self.0.clone();
        // A release the record cannot take leaves its acquire standing alone, which a test reads
        // as a hold never released.
        Ok(SleepGuard::new(move || {
            let _ = append_line(&record, "release");
        }))
    }
}

/// Append `line` and a newline to the file at `path` in one write, creating the file when absent.
pub(crate) fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    rigger::whole_line::write_line(&mut file, format_args!("{line}"))
}

/// The keep-awake fake whose every acquire answers unavailable with its reason: what
/// [`KEEP_AWAKE_ENV`]'s `unavailable:<reason>` selects, and what a value naming no adapter gets.
struct UnavailableSleepHold(String);

impl SleepHold for UnavailableSleepHold {
    fn acquire(&self, _reason: &str) -> Result<SleepGuard, Unavailable> {
        Err(Unavailable(self.0.clone()))
    }
}

/// The login-start fake [`LOGIN_START_ENV`]'s `record:<path>` selects: a registration appends the
/// line `register <key> <program> <args>` to the file at `<path>` and a removal `unregister
/// <key>`, so a test reads what a run registered with the host's login facility, and its listing
/// is the entries those lines leave standing. A line `unreadable <key> <why>`, which a test writes
/// and no call does, stands an entry under `<key>` whose file could not be read for `<why>`. A
/// call it cannot record answers unavailable.
struct RecordingLoginStart(PathBuf);

impl LoginStart for RecordingLoginStart {
    fn register(&self, key: &str, program: &str, args: &[String]) -> Result<(), Unavailable> {
        record_line(
            &self.0,
            &format!("register {key} {program} {}", args.join(" ")),
        )
    }

    fn unregister(&self, key: &str) -> Result<(), Unavailable> {
        record_line(&self.0, &format!("unregister {key}"))
    }

    /// Each key a `register` or `unreadable` line names until an `unregister` line names it, by
    /// key: a `register` line's program the text between the key and ` run --at-login `, which a
    /// program path holding a space keeps whole, and foreign for a line without that text; an
    /// `unreadable` line's entry unreadable for the rest of its line. Empty when no record is
    /// made, and unreadable, naming the record and the error, when it cannot be read.
    fn entries(&self) -> Result<Vec<Entry>, Unlisted> {
        let text = match std::fs::read_to_string(&self.0) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            text => text.map_err(|e| {
                Unlisted::Unreadable(Unavailable(format!(
                    "cannot read {}: {e}",
                    self.0.display()
                )))
            })?,
        };
        let separator = format!(" run {AT_LOGIN_FLAG} ");
        let mut standing = std::collections::BTreeMap::new();
        for line in text.lines() {
            if let Some(key) = line.strip_prefix("unregister ") {
                standing.remove(key);
            } else if let Some(entry) = line.strip_prefix("register ") {
                let (key, command) = entry.split_once(' ').unwrap_or((entry, ""));
                let program = command
                    .split_once(separator.as_str())
                    .map_or(Program::Foreign, |(program, _)| {
                        Program::Read(program.to_string())
                    });
                standing.insert(key.to_string(), program);
            } else if let Some(entry) = line.strip_prefix("unreadable ") {
                let (key, why) = entry.split_once(' ').unwrap_or((entry, ""));
                standing.insert(key.to_string(), Program::Unreadable(why.to_string()));
            }
        }
        Ok(standing
            .into_iter()
            .map(|(key, program)| Entry { key, program })
            .collect())
    }
}

/// The login-start fake whose every call answers unavailable with its reason: what
/// [`LOGIN_START_ENV`]'s `unavailable:<reason>` selects, and what a value naming no adapter gets.
struct UnavailableLoginStart(String);

impl LoginStart for UnavailableLoginStart {
    fn register(&self, _key: &str, _program: &str, _args: &[String]) -> Result<(), Unavailable> {
        Err(Unavailable(self.0.clone()))
    }

    fn unregister(&self, _key: &str) -> Result<(), Unavailable> {
        Err(Unavailable(self.0.clone()))
    }

    fn entries(&self) -> Result<Vec<Entry>, Unlisted> {
        Err(Unlisted::NoFacility(Unavailable(self.0.clone())))
    }
}

/// The keep-awake hold `command` takes from `sleep` as it starts driving a run (spec 105), held
/// until the caller drops it as it stops driving; or, when the facility is unavailable, none, after
/// the one line on stderr saying so, since an unavailable facility never fails the run.
fn keep_awake(sleep: &dyn SleepHold, command: &str) -> Option<SleepGuard> {
    sleep
        .acquire(&format!("{command} is driving a run"))
        .map_err(|Unavailable(why)| {
            stderr_line(&format!(
                "rigger: keep-awake unavailable: {why}; a sleep pauses the run and it resumes by itself"
            ))
        })
        .ok()
}

/// How often a launch waiting on a held run reads the run again (spec 105), and how often the hold
/// controller polls for a probe its open hold is owed.
const HOLD_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// The pause between two reads of a standing hold, each run path's [`HeldDriver`] sleeping it.
fn pause_a_hold_poll() {
    std::thread::sleep(HOLD_POLL_INTERVAL);
}

/// A supervisor start's reconciliation (spec 105, RESUME BY SESSION): every launch the progress
/// `store` holds open, of any run ([`progress::open_launches`]), is closed
/// [`progress::ENDED_INTERRUPTED`] with no class on its own run's stream, as whose its open record
/// says it is ([`rigger::progress_store::record_close_of`]), so the close enters no fault count.
/// The start holds the step lock, so no other `rigger run` is driving them; a live `rigger
/// critique`'s launch is closed too, and that false close stands until its own close lands. Each
/// launch is reaped before its close, so a crash between the two re-reaps at the next start: what
/// is still rooted under its `dir`, when the project has a `scratch` root and the record names a
/// dir, through `reap` called with that dir and the root; the composition root passes
/// [`rigger::reap::reap_processes_rooted_under`], whose containment check refuses a dir outside the
/// scratch root by name and reaps nothing there. A read or an append that fails ends the start with
/// its error.
fn reconcile_open_launches(
    store: &dyn EventStore,
    scratch: Option<&str>,
    reap: &dyn Fn(&Path, &Path),
) -> Res {
    let every_run = Filter {
        stream_prefix: Some(progress::STREAM.to_string()),
    };
    let events = store.read_all(0, Direction::Forward, &every_run)?;
    for (opened, open) in progress::open_launches(&events) {
        if let Some(root) = scratch.filter(|_| !open.dir.is_empty()) {
            reap(Path::new(&open.dir), Path::new(root));
        }
        let close = progress::SpawnLaunched::closed(
            open.spawn,
            open.launch,
            open.session_id,
            progress::ENDED_INTERRUPTED,
            "",
        );
        rigger::progress_store::record_close_of(store, opened, &close)?;
    }
    Ok(())
}

/// The standalone CLI path: ground, host the agents as headless `claude` sessions
/// ([`claude_code::Driver`]), each launch told the questions already asked about the run's spec and
/// each new session the operator's decisions on it ([`AskedDriver`]), behind the [`HeldDriver`] that launches nothing while the run is
/// held, drive the DAG to integration with the supervisor [`beating`] and the hold controller
/// ([`rigger::hold_controller::probe_an_owed_hold`] each [`HOLD_POLL_INTERVAL`]) [`ticking`] beside it, and reclaim a done
/// run's scratch. The store is selected by flag and wrapped in the per-project namespace
/// decorator before it is injected (§5.1.1, R9). It holds the step lock from right after its root
/// check and spec read until it returns. Under it, before it keeps any record of itself, a start
/// that is no adoption refuses while the item's copy of the spec is another text than the one it
/// read, and an adopting one says so in one line ([`spec_difference`]). Before its base gates it
/// closes and reaps every launch the progress store holds open ([`reconcile_open_launches`]). In a repository it drives the
/// configuration its item's tree holds, loaded once the anchor has made or reused that tree, and
/// refuses a tree whose configuration does not load or whose `defaults.workdir` is not the main
/// checkout's; before that anchor it refuses, making no item, while the main checkout holds an
/// uncommitted definition edit the commit its item starts from lacks
/// ([`refuse_an_uncommitted_definition`]). The machine stays awake through `sleep` from the
/// moment the loop starts driving until this returns ([`keep_awake`]). `left` is set to the store it
/// drove when it ends under a manual hold with its record left in the step lock for whoever releases
/// the run.
fn run_cli(
    parsed: &RunArgs,
    sleep: &dyn SleepHold,
    left: &std::cell::OnceCell<(StoreLocation, StoreSelection)>,
) -> Res {
    let command = "rigger run";
    // THE RUN RESOLVES THE MAIN WORKTREE (spec 89, criterion 4): resolved and refused-or-not
    // FIRST, in a repository with a main checkout - see `resolve_run_checkout_or_refuse`'s doc
    // comment.
    let site = Site::here();
    let cwd = site.located()?.to_path_buf();
    let repo = resolve_run_checkout_or_refuse(&site, command)?;
    // The project is the one governing the site ([`instruction_layer_root`]), so from below the
    // root the run reads the root's definition and refuses on the root check below, never as
    // though no project were set up.
    let project = instruction_layer_root(&site)?;
    refuse_outside_a_project(&project, command)?;
    // Refuse before starting if a gating persona would stall the integration gate (spec 18,
    // unit 2); `load_run_config` reuses unit 1's lint at this run's config-load seam. This is
    // the main checkout's configuration: it resolves the scratch root and gives the seats of the
    // spec's meeting, and in a repository the run drives the one its item's tree holds, loaded
    // after the anchor.
    let desk = load_run_config(&project.to_string_lossy())?;
    // THE SESSION HOST RUNS THE HOOKS: the exec-form hooks are written with the hook `args`
    // field, which the host added at the minimum version, so the run refuses a host below it
    // here, before any start effect and so before any session starts, with the line `rigger
    // validate` warns with; a version it cannot read refuses nothing. The host is the one the
    // run's driver starts every session from, so the version checked is the binary launched.
    let host = rigger::claude_auth::SessionHost::default();
    if let Ok(version) = rigger::claude_version::read(&host, rigger::claude_version::READ_BOUND) {
        if let Some(line) = rigger::claude_version::too_old(&host, version) {
            return Err(line.into());
        }
    }
    // EXACTLY ONE ROOT: this run's teardown reclaims the scratch root and its hosted agents write
    // into it, so it is refused here, before anything is reclaimed, reaped or anchored.
    let scratch = project_scratch_root(&repo, &desk);
    refuse_unless_one_root(&cwd, &repo, scratch.as_deref(), command)?;
    // NO START DRIVES THE SHARED RUN BRANCH (spec 164): a repository that still holds it is
    // refused here, naming the migration, before the store is made or the lock taken.
    refuse_while_the_shared_run_branch_exists(&repo, command)?;
    let (criteria, text) = load_criteria(parsed.spec.as_deref())?;
    // ONE CLONE TO A SCRATCH ROOT (spec 215): refused here, before the store is made or anything
    // under the root is written or swept.
    claim_scratch_root(&cwd, scratch.as_deref(), command)?;
    // The run's store is the root's, made where absent, through the one writer resolver
    // ([`store_to_write_with`]): the root check above keeps the run at the root.
    let (loc, selection) =
        store_to_write_with(&site, parsed.store, parsed.conn.as_deref(), IfMoved::Refuse)?;
    // ONE DRIVER AT A TIME (spec 105, RESUME BY SESSION): the step lock is held from here until
    // this run returns, before any store is opened, any launch closed or any run branch anchored,
    // so a second `rigger run` beside this one refuses with the busy refusal
    // first, and a run that hangs keeps it, which keeps `rigger watch`'s dead-driver alert silent.
    let lock = acquire_step_lock(&loc.dir)?;
    // THE ITEM (spec 164): in a repository this start drives its spec's item, read here from
    // the spec path alone, so no store opens for it, in the item's own tree under the scratch
    // root, named for the main checkout. A project with no repository has no item. Its anchor is
    // planned here too, over the base the refusals below judge. A mint records `recorded_base`,
    // which is that base but where the default one does not resolve ([`recorded_run_base`]).
    let (base, base_explicit) = resolve_run_base(
        parsed.base.as_deref(),
        std::env::var("RIGGER_BASE").ok().as_deref(),
    );
    let recorded_base = recorded_run_base(&repo, &base, base_explicit);
    let item = match scratch.as_deref() {
        Some(scratch) => {
            let stem = ledger::spec_stem(parsed.spec.as_deref().unwrap_or(""));
            let item = ledger::item_branch(&stem);
            let main = site.project_root()?;
            let name = rigger::spawn::item_tree_name(&main.to_string_lossy(), &item);
            let planned = Worktree::planned_run_branch_setup(&repo, &item, &base);
            Some((scratch, item, format!("{scratch}/{name}"), planned))
        }
        None => None,
    };
    // THE TWO TEXTS OF THE SPEC (spec 313): the run's pieces are built from the item's copy, so a
    // start given another text refuses, before this driver keeps a record, so what a dead one left
    // stands, and before it registers a login entry. One that adopts a run already going, which
    // every relaunch rigger makes does, says the difference and goes on.
    if let (Some((_, item, own, planned)), Some(spec)) = (&item, parsed.spec.as_deref()) {
        let differs = spec_difference(&repo, item, own, &base, *planned, spec, &text)
            .unwrap_or_else(|e| {
                Some(format!(
                    "could not read whether the item {item} holds the main checkout's text of \
                     {spec}: {e}"
                ))
            });
        if let Some(differs) = differs {
            if parsed.adopt.is_none() {
                // An item name or a base no start can use is refused as below, not told to hold a
                // text.
                refuse_an_item_git_cannot_hold(&repo, Some(spec), item, command)?;
                refuse_a_base_naming_an_item(&base, command)?;
                return Err(format!("{command}: refusing to start: {differs}").into());
            }
            stderr_line(&format!("{command}: {differs}"));
        }
    }
    // The lock keeps this driver's record ([`KeptRecord`]), emptied however the driver ends
    // short of a death, so an invocation that finds a record nobody holds relaunches the run.
    let step_record = KeptRecord::hold(lock);
    // Each session's keeper this run starts is handed the store's keeper output as an absolute
    // path, since a keeper runs in its main's directory, to append what its end left running to
    // where it cannot tell this driver.
    rigger::child_tree::report_left_running_to(
        cwd.join(&loc.dir).join(relaunch::KEEPER_OUTPUT_FILE),
    );
    // `--relaunch-at-login` registers the run's login entry once the lock is held and before any
    // start effect, so a launch refused for the busy lock registers nothing, one the facility
    // refuses refuses here, and the record's keeper removes the entry as it returns.
    if parsed.relaunch_at_login {
        step_record.register_at_login(login_start(), &loc.dir)?;
    }
    // `--adopt <run>` is checked first of all, before any start effect: an adoption this start
    // cannot make refuses here, and the record's keeper clears the record as it returns. Its
    // compare reads the item's tree only where that directory is there and git lists a tree at
    // it; a tree not there, a registration whose directory is gone and a directory git does not
    // list go to the anchor below, which adds the tree again. The desk's branch bounds no run.
    if let Some(wanted) = &parsed.adopt {
        let (run_branch, tree) = match &item {
            Some((_, item, tree, _)) => (item.as_str(), tree.as_str()),
            None => ("", ""),
        };
        let listed =
            Path::new(tree).is_dir() && rigger::worktree::listed_at(&repo, tree)?.is_some();
        refuse_an_adoption_it_cannot_make(
            &AdoptionSite {
                repo: if listed { tree } else { "" },
                run_branch,
                loc: &loc,
                selection: &selection,
                site: &site,
            },
            &criteria,
            parsed.spec.is_some(),
            wanted,
            command,
        )?;
    }
    // Migrate a pre-spec-09 store's legacy-namespace history to the minted identity once,
    // before opening the run backend (spec 09). Local-sqlite only - the migration renames
    // streams in the local `.rigger/events.db`; a shared KurrentDB backend is out of scope.
    if selection.is_sqlite() {
        migrate_identity_at(&loc, None)?;
    }
    let progress_backend = open_progress_backend(&loc)?;
    let identity = loc.identity_in(&site)?;
    // Whose everything this driver appends is (spec 215): this clone's, and of no run until the
    // run below is minted or adopted. What it records till then for a run or a launch it did not
    // begin, a launch's close, a re-pin or the release of the run it ends, says whose that one is.
    let stamp = clone_stamp(&loc);
    let progress = Namespaced::new(&progress_backend, &identity).stamped(Some(stamp.clone()));
    // No launch the progress store holds open has a live driver now that this run holds the
    // step lock: each is reaped and closed before the base gates, so a start they refuse has
    // already reconciled. The reconciliation reads the progress store alone, so the run store
    // still opens after the anchor, behind this instance's registration.
    reconcile_open_launches(
        &progress,
        scratch.as_deref(),
        &rigger::reap::reap_processes_rooted_under,
    )?;
    // ANCHOR THE RUN ON ITS ITEM, in the item's tree (spec 164), BEFORE the conductor branches
    // any unit worktree, so machine-generated units never branch from or merge onto the
    // operator's own branch and the desk's `HEAD`, index and files are never written. Every
    // start in a repository takes this one path, an adopting one included: the item is reused
    // where it stands, or cut from the effective base (the `--base` flag, then the `RIGGER_BASE`
    // env override, then `origin/main`), and its tree is adopted or added again; a tree off the
    // item refuses (spec 165). `tree` is the checkout the run drives and `base_tip` the
    // item's tip commit sha AT THIS ANCHOR (spec 91), threaded to `fresh_run_if_requested`
    // so a mint persists the tip the run genuinely started at, and with `tree` so it refuses to
    // adopt a run of another item (spec 165); both are `""` with no repository.
    let (tree, base_tip) = match &item {
        Some((scratch, item, own, planned)) => {
            // An item name git cannot hold apart refuses first (spec 165).
            refuse_an_item_git_cannot_hold(&repo, parsed.spec.as_deref(), item, command)?;
            // Then a base naming an item, on every plan (spec 165).
            refuse_a_base_naming_an_item(&base, command)?;
            // Refuse an obviously-wrong base BEFORE anchoring (spec 18, criterion 7), gating on
            // the side-effect-free planned anchor so no wrong-base item is ever made and the
            // corrected `--base` retry anchors fresh.
            let planned = *planned;
            // Loop-readiness gate (spec 38, criterion 2): refuse a run with no reachable base (an
            // unresolvable base AND no HEAD to fall back to) loudly rather than minting an item
            // that branches from nowhere.
            refuse_when_base_unreachable(&repo, item, command, &base, planned)?;
            refuse_when_base_lacks_spec_paths(&repo, item, command, &base, planned, &text)?;
            // Last, on every plan: a definition edit the main checkout holds uncommitted, which
            // the commit the item starts from lacks, would reach no run of the item (spec 171).
            refuse_an_uncommitted_definition(&repo, item, own, command, &base, planned)?;
            anchor_run_branch(&repo, item, command, &base, base_explicit, scratch)?
        }
        None => (String::new(), String::new()),
    };
    // THE CONFIGURATION (spec 167): in a repository the run drives the configuration its item's
    // tree holds, loaded here once the anchor has made or reused that tree, and every reader
    // below takes it as `cfg`; `desk` keeps the scratch root above, the seats of the spec's
    // meeting and, beside `cfg`, the stages the run-start sweeps spare. A tree whose configuration does not
    // load refuses here, before any instance is registered, the run store opened or anything
    // swept, and leaves the item and its tree for the commit that ends the refusal. With no
    // repository there is no tree, and `cfg` is the project's own load.
    let cfg = match &item {
        Some((_, item, ..)) => {
            // Both refusals below end on it: the commit that ends either changes the definition
            // a started run is pinned to.
            let relaunch = "relaunch, with --rebase-definition if the run was already started";
            let cfg = load_run_config(&tree).map_err(|e| {
                format!(
                    "{command}: the item {item}'s configuration in {tree} does not load: {e}\n\
                     commit the fix onto {item} in {tree} and {relaunch}"
                )
            })?;
            // THE KEY: the scratch root was resolved from the main checkout's
            // `defaults.workdir` and holds the item's tree, and the conductor resolves its own
            // from the item's (`scratch_root_of`), so the two are held equal as text: a start
            // whose values differ refuses, whatever roots they resolve.
            let (ours, theirs) = (
                &desk.workflow.defaults.workdir,
                &cfg.workflow.defaults.workdir,
            );
            if theirs != ours {
                return Err(format!(
                    "{command}: the item {item}'s defaults.workdir is \"{theirs}\" and the main \
                     checkout's is \"{ours}\", whose scratch root holds {tree}; commit the main \
                     checkout's defaults.workdir onto {item} in {tree} and {relaunch}"
                )
                .into());
            }
            Some(cfg)
        }
        None => None,
    };
    let cfg = cfg.as_ref().unwrap_or(&desk);
    // The host values every spawn of this run carries, resolved once, after the anchor: its
    // `defaults` are the item's workflow's, the helper copies are the item's tree's, the ones
    // the run drives, its definition pin folds and a landing's compare reads, and a producer's
    // output is the specs location the project at the desk declares. The models offered are
    // read from the host this run launches, each time it starts; a failed read leaves them
    // unknown and refuses nothing.
    let mut spawn_host =
        super::spawn_host(&cfg.workflow.defaults, Path::new(&repo), Path::new(&tree))?;
    spawn_host.offered =
        rigger::claude_models::read(&host, rigger::claude_version::READ_BOUND).ok();
    // Register this instance in the machine-global discovery registry (spec 50, criterion 2).
    // `rigger run` drives the WHOLE run in-process through a single `conductor::run` below, so the
    // held guard's heartbeat thread (not a one-shot register) is what keeps the entry from aging out
    // of discovery mid-run; it is dropped when `run_cli` returns. Best-effort - it never blocks the
    // run. Registered here, off the same resolved `selection` the run store opens on, so
    // discovery names the store this run drives.
    let _registration = register_run_instance(&repo, &loc, &identity, &selection);
    // The boxed backend and its namespaced wrapper both live here, in this stack
    // frame, for the whole run: the decorator borrows the concrete store, and both
    // outlive the `conductor::run` call below.
    let backend = resolve_store(&selection, &loc.record())?;
    let store = Namespaced::new(backend.as_ref(), &identity).stamped(Some(stamp.clone()));
    let graph = open_graph(&loc, &identity, &selection, "run")?;
    // Every appended event is folded into the graph as it lands, on `--fresh`'s mint and on the
    // results the host records alike.
    let folding = rigger::ingest::folding_into(&store, Some(&graph), &stderr_line);
    // Every way this run ends from here - done, a halt, an escalation, a refusal or an error -
    // passes through this one teardown, dropped after the driver, the dash and the gate socket.
    let _teardown = RunTeardown {
        scratch: scratch.as_deref(),
        store: &store,
    };
    // RUN-START SWEEPS: leftovers of earlier runs are reclaimed under the step lock, before the
    // conductor adds any unit worktree. The terminal sweep runs ahead of the definition pin, so a
    // run that halts on drift still reclaims its integrated worktrees.
    // Both sweeps spare the dirty tree of a unit a stage of either workflow declares.
    let declaring = [&desk.workflow, &cfg.workflow];
    if let Some((root, item, ..)) = &item {
        sweep_terminal_at_start(&repo, item, root, &declaring, &store, &stamp);
    }
    // `--fresh`: begin a NEW run before driving, so the conductor's own `ensure_started`
    // adopts this just-minted boundary instead of the (possibly wedged) latest run. See
    // `runscope_store::begin` - the evented restart for a terminal escalation on an
    // unchanged spec.
    let spec_root = review::spec_root(&cwd, &repo);
    let run = fresh_run_if_requested(
        parsed,
        &folding,
        &criteria,
        &recorded_base,
        &base_tip,
        &tree,
        &RunStartCritique {
            command,
            backend: backend.as_ref(),
            identity: &identity,
            workflow: &desk.workflow,
            root: &spec_root,
            project: Path::new(&cfg.dir),
            drives: &cfg.workflow,
            helpers: &spawn_host.helpers,
            text: &text,
            by_option: parsed.store.is_some() || parsed.conn.is_some(),
        },
    )?;
    // From here every append, the conductor's, the host's and its sessions', is of that run: of the
    // clone and the orchestrator that started it, whoever drives it now.
    let (started, _) = runscope::read::read_current_run(&store, conductor::STREAM)?;
    let stamp = stamp.of_run(&run, &started);
    let store = Namespaced::new(backend.as_ref(), &identity).stamped(Some(stamp.clone()));
    let progress = Namespaced::new(&progress_backend, &identity).stamped(Some(stamp.clone()));
    let folding = rigger::ingest::folding_into(&store, Some(&graph), &stderr_line);
    // The spec that run records, which each agent's first task names.
    spawn_host.spec = run_spec(
        runscope::current_run_spec_path(&started),
        parsed.spec.as_deref(),
        &cwd,
        spec_root,
    );
    step_record.keep(parsed, &cwd, &loc.dir, &run, &|var| std::env::var_os(var));
    // The orphan sweep runs behind `--fresh`'s mint, so a superseded run's scratch reads as dead.
    if let Some((root, ..)) = &item {
        reclaim_orphans_at_start(
            &repo,
            root,
            &declaring,
            &store,
            &stamp,
            &|log| with_archived_episodes(&loc.record(), &selection, log),
            &mut stderr_line,
        );
    }
    let driver = claude_code::Driver {
        host,
        rigger_bin: running_executable(),
        progress_store: &progress,
        run_store: &folding,
        scratch_root: scratch.clone().unwrap_or_default(),
        stop_grace: claude_code::STOP_GRACE,
        handed_env: [selection.handed_env(), stamp.handed_env()].concat(),
        beat_source: Some(&progress),
        hold_sink: Some(&folding),
        containment: session_containment(),
    };
    // Inside the held-run decorator, so each launch it lets through, a hold's relaunch included,
    // is told the questions asked, and a new session the decisions made, by then.
    let asked = AskedDriver::new(&driver, &folding);
    // The decorator records the errors it hands the conductor on the folding store the host
    // records results on, so the graph folds them as it folds the host's.
    // An adopting driver parks on an operator hold, so the hold stops it rather than keeping it
    // waiting with the step lock held.
    let held = HeldDriver::new(&asked, &folding, &pause_a_hold_poll);
    let held = if parsed.adopt.is_some() {
        held.parking_on_an_operator_hold()
    } else {
        held
    };
    // The run refuses a linked worktree, so `repo` is the desk, the operator checkout the store
    // and the code store are rooted at: the code store follows the desk's `HEAD`. The run's
    // reads find their repository from the item's tree, anew for each open.
    let code_store = run_code_store(&Site::of(Path::new(&repo)))?;
    let site = Site::of(Path::new(&tree));
    let grounder = select_grounder(
        SiteOpens::held(site.anew()),
        &cfg.workflow.defaults.grounder,
    )?;
    let root = repo;
    // The grounding reads compare with the item's tree the run lands its merges in, named as
    // every reader names its worktree; a unit's read compares with the unit's own worktree.
    let read_graph = ReadGraph::held(&graph, &site)?;
    // The anchor above left the item checked out in its tree, the checkout the run drives.
    let run_branch = item.map(|(_, item, ..)| item);
    let deps = Deps {
        store: &store,
        driver: &held,
        gates: &ExecRunner,
        repo: tree,
        run_branch,
        grounder: Some(grounder.as_ref()),
        graph: Some(&graph),
        criteria,
        log: &stderr_line,
        check_emit: &rigger::contextgraph::check_emit,
        clone_is_gone: rigger_os::host::clone_is_gone,
        trees: &rigger_worktree::trees::GitTrees,
        definition: &config_store::ProjectDefinition,
        spawn_markers: &rigger::liveness::SpawnFiles,
        spawn_host,
        code_store: code_store.as_deref(),
        context: Some(&read_graph),
    };
    // Always-on dash (spec 19b, unit 1): auto-start a `rigger dash` serving this run before
    // the loop begins, so an active harness is never invisible. Held for the whole run - the
    // guard reaps the dash when this scope ends (unit 3's reaping mechanism).
    let _dash = start_run_dashboard(cfg.workflow.dash_enabled(), &store, &loc);
    let _awake = keep_awake(sleep, command);
    // The hold controller polls beside the drive, on the folding store the host holds the run on.
    let control_holds = || {
        let now = std::time::SystemTime::now();
        if let Err(e) =
            rigger::hold_controller::probe_an_owed_hold(&folding, &progress, &driver, &root, now)
        {
            stderr_line(&format!("rigger run: the hold probe: {e}"));
        }
    };
    // SIGNED VERDICTS: this driver process's verdict key lives only in its memory, and the
    // project's gate request socket ([`rigger::gate_socket::socket_path`]) carries each
    // `rigger gate <id>` to it for as long as the run drives; every spawn is handed its path as
    // `RIGGER_GATE_SOCKET`. A socket that cannot be bound leaves the verb information-only. A
    // project with no repository has no unit worktree a request could come from, so it binds none.
    let socket = (!root.is_empty())
        .then(|| {
            rigger::gate_socket::socket_path(Path::new(&root))
                .and_then(|path| rigger::gate_socket::GateSocket::bind(&path))
                .inspect_err(|e| {
                    stderr_line(&format!(
                        "rigger run: gate requests are not served ({e}); `rigger gate <id>` runs \
                         for information only and records nothing"
                    ))
                })
                .ok()
        })
        .flatten();
    let channel = socket
        .as_ref()
        .map(|s| s as &dyn rigger::gate_channel::GateChannel);
    let leave_for_release = || {
        step_record.leave_for_release();
        let _ = left.set((loc.clone(), selection.clone()));
    };
    // A driver that parked a launch on a manual hold, or whose drive left the run with nothing but
    // waiting for answers, drives again once the hold is gone, since a release while it still runs
    // relaunches nothing; it ends only while the hold stands. A drive that failed under such a
    // hold, the conductor's own fault hold included, leaves its record for `rigger release` the
    // same way, and so does a drive whose spawn the API refused, which the decorator parked on the
    // hold it put on the run: that driver fails, naming the fault. A drive left waiting for answers
    // ends under the hold it took for them, or the operator's, and leaves its record too, answered
    // since or not, and nothing failed. Each drive holds a verdict key of its own, as a relaunched
    // driver would.
    let rs = loop {
        let verdict_key = rigger::verdict_mac::VerdictKey::generate()?;
        let driven = beating(
            &store,
            &progress,
            rigger::progress::SUPERVISOR_BEAT_INTERVAL,
            || {
                ticking(HOLD_POLL_INTERVAL, control_holds, || {
                    conductor::run_serving(cfg, &deps, verdict_key, channel)
                })
            },
        );
        let rs = match driven {
            Ok(rs) => rs,
            Err(e) => {
                // Only a hold read leaves a failed driver's record for `rigger release`.
                if let Ok(Some(hold)) =
                    runscope::read::read_manual_hold(&folding, conductor::STREAM)
                {
                    leave_for_release();
                    stderr_line(&ended_held(command, &run, Some(&hold), "ended"));
                }
                return Err(e.into());
            }
        };
        let refused = held.take_rejected_spawn();
        let parked = held.take_parked();
        if !(parked || rs.left_waiting) {
            // Whoever answers from here on is not told that the run is going.
            step_record.run_over();
            break rs;
        }
        // A hold read that fails is read as standing: a run not proved free of one launches
        // nothing.
        let hold = match runscope::read::read_manual_hold(&folding, conductor::STREAM) {
            Ok(None) => continue,
            read => read.ok().flatten(),
        };
        leave_for_release();
        if let Some(fault) = refused {
            stderr_line(&ended_held(command, &run, hold.as_ref(), "ended"));
            return Err(fault.into());
        }
        let ended = match parked {
            true => "parked its next launch and ended",
            false => "ended",
        };
        stderr_line(&ended_held(command, &run, hold.as_ref(), ended));
        break rs;
    };
    // A done run releases its open hold, an operator hold included (spec 105); any other exit
    // leaves it to the next supervisor's probes. A failed release never fails a run that already
    // succeeded: the hold stays open for `rigger release` or the next mint.
    if rs.done() {
        let now = std::time::SystemTime::now();
        if let Err(e) = runscope_store::release_hold(&folding, runscope::HOLD_BY_HOST, now) {
            stderr_line(&format!(
                "rigger run: the done run's hold was not released: {e}"
            ));
        }
    }
    // The release-target base the ready-to-release handoff names (spec 38, criterion 3): read
    // the base PERSISTED on this run's RunStarted, so the end-of-run summary, `rigger status`,
    // and `rigger dash` all name the ONE base the run anchored on. A run started before base
    // persistence existed (or without a repo) carries none, so fall back to the base this
    // start records. The same read answers the open questions about the run's spec, from any run
    // (spec 201), and what each unit waiting for its questions waits on (spec 202); one that
    // fails says so, since the handoff below then names none.
    let read = read_back(
        runscope::read::read_run(&store, conductor::STREAM),
        &mut stderr_line,
    );
    let release_base = runscope::current_run_base(&read).unwrap_or(recorded_base);
    let project = loc.repo_root();
    let waiting = rigger::questions::waiting(&read);
    // Nothing is left to land once the run's work has landed (spec 318), which `rigger status` judges
    // the same way. A run that could not be read back is handed over.
    let (own, _) = runscope::read::current_of(&read);
    let to_land = || {
        let decisions = || runscope::read_decisions(&store, conductor::STREAM);
        let on_record = || on_record(&own, decisions);
        Landings::default().to_land(&project, &own, &release_base, on_record)
    };
    print_run_state(
        &rs,
        &waiting,
        deps.run_branch.as_deref(),
        &release_base,
        to_land,
        || rigger::questions::open_about_run(&read, Path::new(&project)),
    );
    if let Some(line) = halted_line(&rs) {
        println!("{line}");
    }
    // The run's parallelism retention, the SAME line the `rigger stats` row shows (one
    // authority), whenever it was measured. Best-effort: a read hiccup never fails a run that
    // already succeeded, and an unmeasured retention prints nothing.
    if let Ok((events, _)) = runscope::read::read_current_run(&store, conductor::STREAM) {
        if let Some(line) = parallelism_retention_line(&metrics::project(&events)) {
            rigger::whole_line::say(format_args!("rigger: {line}"));
        }
    }
    Ok(())
}

/// The unit branches `workflows` declare, the union of their stages': config, never the event
/// log, so it is populated even before a project's first run records an event. Both run-start
/// sweeps spare a dirty candidate only when it is one of these. In a repository `run_cli` hands
/// the main checkout's workflow and the item's, so a stage either declares is spared.
fn declared_unit_branches(workflows: &[&config::Workflow]) -> std::collections::HashSet<String> {
    workflows
        .iter()
        .flat_map(|workflow| workflow.stages.keys())
        .map(|slug| conductor::unit_branch(slug))
        .collect()
}

/// Remove the review trees an earlier run left under `root`, each with its branch, ending what
/// still runs in one ([`rigger::worktree::remove_review_trees`]): no review is in flight at a start,
/// so this reads no record and goes ahead where the stream cannot be read. Then remove the terminal
/// worktrees under `root` (integrated units) that an earlier run left, sparing every unit still
/// live in the own run of the clone `clone` names ([`runscope::read::read_own_run`]), whatever
/// another clone has started since, any branch whose latest spawn is still in flight and the dirty
/// tree of a unit a stage of `workflows` declares ([`rigger::worktree::sweep_terminal`],
/// [`declared_unit_branches`]). An unreadable stream skips that sweep
/// ([`live_branches_for_sweep`]), since liveness may be under- but never over-determined.
/// Best-effort: a failure warns and never blocks the run.
fn sweep_terminal_at_start(
    repo: &str,
    run_branch: &str,
    root: &str,
    workflows: &[&config::Workflow],
    store: &dyn EventStore,
    clone: &Stamp,
) {
    rigger::worktree::remove_review_trees(repo, root, &|_| None, &mut |line| {
        stderr_line(&format!("rigger run: {line}"))
    });
    let own = runscope::read::read_own_run(store, conductor::STREAM, clone);
    let Some(live_branches) = live_branches_for_sweep(&own) else {
        return;
    };
    match rigger::worktree::sweep_terminal(
        repo,
        root,
        run_branch,
        &live_branches,
        &declared_unit_branches(workflows),
        &own.unwrap_or_default(),
    ) {
        Ok(0) => {}
        Ok(n) => stderr_line(&format!(
            "rigger run: swept {n} terminal worktree(s) from {root}"
        )),
        Err(e) => stderr_line(&format!("rigger run: scratch sweep skipped: {e}")),
    }
}

/// Reclaim the scratch under `root` no live unit owns of the run driven, the own run of the clone
/// `clone` names ([`runscope::read::read_own_run`]): an earlier run's
/// stranded worktree or build cache, or a cache an agent wrote outside its assigned path
/// ([`reclaim_orphan_scratch`]); the shared areas a running spawn may write into are spared, and
/// so is the dirty tree of a unit a stage of `workflows` declares ([`declared_unit_branches`],
/// which the judging of the unit branches below reads too). Then
/// THE PASS (spec 166), after that removal and its summary line: every unit branch
/// ([`rigger::worktree::UNIT_BRANCHES`]) no tree git lists has checked out
/// ([`rigger::worktree::checked_out_branches`]) is judged in name order on the item its run's spec
/// names ([`reap_dead_run_branch`]) and its line, when it has one, is said; a listing git refuses
/// is one line and judges nothing. Each store read is made once, at its first use: every run's
/// lifecycle before the first branch is judged, and the last-run read (every run's events but
/// perception, with the episodes `rigger reset --runs` moved beside the log merged back by
/// `archived`, [`with_archived_episodes`] over that log) when a branch first reaches the arm that
/// reads it, so a start with no unheld unit branch reads its own run alone. Each item that arm asks of
/// is judged once, at its first branch. Of each read, the records
/// of another clone are left out ([`runscope::stamp::is_from`]), but for the landings the last-run
/// read keeps whoever recorded them ([`judges_items_of`]). Best-effort: a
/// failure warns and never blocks the run. `say` takes every line this sweep gives, in the order
/// it gives them: the trees it keeps, its summary and its branch decisions.
fn reclaim_orphans_at_start(
    repo: &str,
    root: &str,
    workflows: &[&config::Workflow],
    store: &dyn EventStore,
    clone: &Stamp,
    archived: &dyn Fn(Vec<Event>) -> Result<Vec<Event>, Box<dyn std::error::Error>>,
    say: &mut dyn FnMut(&str),
) {
    let of_this_clone = |mut events: Vec<Event>| {
        events.retain(|e| runscope::stamp::is_from(e, clone.clone_id()));
        events
    };
    match runscope::read::read_own_run(store, conductor::STREAM, clone) {
        Ok(own) => {
            let declared = declared_unit_branches(workflows);
            let removed =
                reclaim_orphan_scratch(repo, root, &current_run_units(&own), &declared, say);
            if removed > 0 {
                say(&format!(
                    "rigger run: reclaimed {removed} orphaned scratch entr{} under {root}",
                    if removed == 1 { "y" } else { "ies" }
                ));
            }
            let unheld = rigger::worktree::checked_out_branches(repo).and_then(|held| {
                let mut branches =
                    rigger::worktree::branches_under(repo, &[rigger::worktree::UNIT_BRANCHES])?;
                branches.retain(|(branch, _)| !held.contains(branch));
                Ok(branches)
            });
            let lifecycle = std::cell::LazyCell::new(|| {
                store
                    .read_stream_typed(
                        conductor::STREAM,
                        0,
                        TypeSelection::Only(&runscope::read::ADOPTION_TYPES),
                    )
                    .map(of_this_clone)
            });
            let history = std::cell::LazyCell::new(|| {
                let live = store
                    .read_stream_typed(
                        conductor::STREAM,
                        0,
                        TypeSelection::Except(&rigger::retention::PERCEPTION_TYPES),
                    )
                    .map_err(|e| e.to_string())?;
                let mut history = archived(live).map_err(|e| e.to_string())?;
                history.retain(|e| judges_items_of(clone, e));
                Ok(history)
            });
            let mut judged = std::collections::HashMap::new();
            let mut last_run = |item: &str, exists: bool| {
                let history = (*history).as_ref().map_err(String::clone)?;
                let judge = || match exists {
                    true => item_landed(repo, item, history).map(drop),
                    false => item_run_done(item, history),
                };
                let verdict = judged.entry(item.to_string()).or_insert_with(judge);
                Ok(verdict.clone())
            };
            match unheld {
                Ok(unheld) => {
                    for (branch, tip) in &unheld {
                        if let Some(line) = reap_dead_run_branch(
                            repo,
                            branch,
                            tip,
                            &own,
                            &lifecycle,
                            &mut last_run,
                            &declared,
                        ) {
                            say(&line);
                        }
                    }
                }
                Err(e) => say(&format!(
                    "rigger run: orphan sweep: unit branches not judged: {e}"
                )),
            }
        }
        Err(e) => say(&format!("rigger run: orphan sweep skipped: {e}")),
    }
}

/// The line `command`'s driver says as it ends with `run` held, leaving its record for `rigger
/// release`: whom `hold` is held for and the hold as they are told it ([`ledger::Hold::told`]:
/// its cause, its detail's first line and its action), then how the driver `ended`. A hold that
/// could not be read is named held alone.
fn ended_held(command: &str, run: &str, hold: Option<&ledger::Hold>, ended: &str) -> String {
    let held = hold.map_or_else(String::new, |hold| {
        format!(" for {} ({})", hold.held_for(), hold.told())
    });
    format!("{command}: run {run} is held{held}, so this driver {ended}; `rigger release` relaunches it")
}

/// Begin (or adopt) and definition-PIN the run `rigger run` drives (spec 13, unit 1).
/// First, a run that is not `--fresh` reads its hold and names a standing one on stderr
/// ([`held_line`], this driver's own beat being the latest), failing on a hold it cannot read.
/// Then, before anything is appended, a command that would begin a new run on a spec whose text is
/// neither settled nor closed by its author is refused (spec 229,
/// [`RunStartCritique::refuse_unless_settled`]; the caller hands `critique`, naming its own command).
/// When `--fresh` is set it appends a new pinned `RunStarted` for `criteria` so the run starts
/// a clean slice even if the latest run already matches (which `ensure_started` would adopt),
/// printing the new run id, and refuses where another clone's live run builds the item
/// ([`built_elsewhere`]). It then enforces the definition pin ([`enforce_definition_pin`]):
/// a drifted live-run definition HALTS loudly unless `--rebase-definition` records the
/// supersession and continues, and a run whose recorded spec names another item is refused
/// (spec 165). A fresh or unchanged run continues silently.
///
/// `base` is the base the caller's start records ([`recorded_run_base`]: the `--base` flag, then the
/// `RIGGER_BASE` env override, then the default, or the checkout's branch where that does not
/// resolve), persisted on the `RunStarted` this mints (spec 38, criterion 3). Persisted only on a mint (a `--fresh` boundary or a new campaign); an adopted
/// resume keeps its original stamp.
///
/// `base_tip` is the run branch's tip commit sha the caller anchored at (spec 91), resolved via
/// [`worktree::branch_tip`](rigger::worktree::branch_tip) right after its own `anchor_run_branch` call - BEFORE the conductor
/// (or anything else) advances that branch - so this always names the tip AT run start, never a
/// live re-resolution. Persisted only on a mint, exactly like `base`; `""` from a repo-less path
/// leaves the checkin stage (which never runs without a real repo anyway) nothing to diff.
///
/// `tree` is the item's tree that anchor answered, which the refusals of another item's run and of
/// an item built elsewhere and the halt on drift name; `""` from a repo-less path, which drives no item.
///
/// `--adopt <run>` was checked before this ([`refuse_an_adoption_it_cannot_make`]). It returns the
/// id of the run it began or adopted.
fn fresh_run_if_requested(
    parsed: &RunArgs,
    store: &dyn EventStore,
    criteria: &[String],
    base: &str,
    base_tip: &str,
    tree: &str,
    critique: &RunStartCritique,
) -> Result<String, Box<dyn std::error::Error>> {
    // A HELD RUN IS NAMED FIRST: a plain run reads its hold ahead of the critique refusal, so a
    // held run names its hold before anything refuses it and a hold it cannot read fails the run
    // before any refusal. `--fresh` decides its refusal first, since its mint ends the hold.
    if !parsed.fresh {
        if let Some(hold) = runscope::read::read_current_hold(store, conductor::STREAM)? {
            let now = std::time::SystemTime::now();
            stderr_line(&format!(
                "{}: {}",
                critique.command,
                held_line(&hold, Some(now), now)
            ));
        }
    }
    critique.refuse_unless_settled(store, parsed.spec.as_deref(), criteria, parsed.fresh)?;
    let hash = definition_hash(&critique.project.to_string_lossy(), critique.helpers)?;
    let definition = runscope::Definition {
        hash: &hash,
        workflow: &rigger::wave::recorded_workflow(critique.drives),
    };
    if parsed.fresh {
        let run = runscope_store::begin(
            store,
            criteria,
            definition,
            base,
            base_tip,
            parsed.spec.as_deref().unwrap_or(""),
        )?
        .map_err(|other| built_elsewhere(&other, base_tip, tree))?;
        println!("rigger: --fresh: began a new run {run} (the prior run stays in the log)");
    }
    enforce_definition_pin(store, criteria, definition, parsed, base, base_tip, tree)
}

/// What the run tells its agents of the spec it records at `recorded`, a path in the project at
/// `root`: none when it records none. The file is the one this start was handed, `typed` from
/// `cwd`; a start handed none that adopts a run with one reads the recorded path from there too.
fn run_spec(
    recorded: String,
    typed: Option<&str>,
    cwd: &Path,
    root: PathBuf,
) -> Option<conductor::RunSpec> {
    (!recorded.is_empty()).then(|| conductor::RunSpec {
        file: cwd.join(typed.unwrap_or(&recorded)),
        recorded,
        root,
    })
}

/// Where an adopting start reads what it refuses on: the item's tree `repo` (`""` where there is
/// none to read: no repository, a tree not there, a directory git lists no tree at), the item
/// `run_branch` that tree must be on and the run must drive (`""` with no repository), and the run
/// store at `loc` under `selection`, its identity read from `site`.
struct AdoptionSite<'a> {
    repo: &'a str,
    run_branch: &'a str,
    loc: &'a StoreLocation,
    selection: &'a StoreSelection,
    site: &'a Site,
}

/// THE ADOPTION IS CHECKED FIRST OF ALL: refuse a `command` start with `--adopt <wanted>`, before
/// it closes a launch, makes an item or a tree or sweeps a worktree, when it cannot adopt that run
/// as it stands: the item's tree off the item ([`refuse_unless_on_branch`]), a start that would
/// adopt another run or mint one ([`refuse_unless_adopting`]), a run already done, or, in a
/// repository, a run whose recorded spec names another item (spec 165). The desk's own branch
/// bounds nothing. It reads the run store as the run opens it later, this clone's
/// ([`clone_stamp`]), so the runs it judges are this clone's, and writes nothing.
fn refuse_an_adoption_it_cannot_make(
    at: &AdoptionSite,
    criteria: &[String],
    by_spec: bool,
    wanted: &str,
    command: &str,
) -> Res {
    if !at.repo.is_empty() {
        refuse_unless_on_branch(
            at.repo,
            at.run_branch,
            &format!("{command}: --adopt {wanted}"),
            "changed nothing",
        )?;
    }
    let backend = resolve_store(at.selection, &at.loc.record())?;
    let store = Namespaced::new(backend.as_ref(), &at.loc.identity_in(at.site)?)
        .stamped(Some(clone_stamp(at.loc)));
    refuse_unless_adopting(&store, criteria, by_spec, wanted, command)?;
    let (events, _) = runscope::read::read_current_run(&store, conductor::STREAM)?;
    let state = ledger::project(&events)?;
    if state.done() {
        return Err(format!(
            "{command}: --adopt {wanted}: run {wanted} is done, so there is nothing to adopt; it \
             refuses and changed nothing"
        )
        .into());
    }
    let recorded = ledger::item_of(&state.spec_path);
    if !at.run_branch.is_empty() && recorded != at.run_branch {
        return Err(format!(
            "{command}: --adopt {wanted}: run {wanted} drives the item {recorded:?}, not the item \
             {:?} this start drives, so it refuses and changed nothing; start the run with its \
             spec at the path the run recorded",
            at.run_branch
        )
        .into());
    }
    Ok(())
}

/// Refuse a `command` start with `--adopt <wanted>` unless the mint decision
/// ([`runscope::adopted_run`] over the [`runscope::MINT_DECISION_TYPES`] events of the own run of
/// `store`'s clone, as the store's own adopt-or-mint asks it for `criteria`, `by_spec` naming
/// whether the start names a spec) adopts that very run. It writes nothing.
fn refuse_unless_adopting(
    store: &dyn EventStore,
    criteria: &[String],
    by_spec: bool,
    wanted: &str,
    command: &str,
) -> Res {
    let types = &runscope::MINT_DECISION_TYPES;
    let started = runscope::read::read_current_run_typed(store, conductor::STREAM, types)?;
    let would = match runscope::adopted_run(&started, criteria, false, by_spec) {
        Some(run) if run.run == wanted => return Ok(()),
        Some(run) => format!("adopt run {}", run.run),
        None => "begin a new run".to_string(),
    };
    Err(format!(
        "{command}: --adopt {wanted}: this start would {would}, not adopt run {wanted}, so it \
         refuses and nothing was recorded"
    )
    .into())
}

/// What the spec-critique refusal ([`RunStartCritique::refuse_unless_settled`]) reads beside the
/// run a command is about to begin or adopt (spec 229): every input but the spec, its criteria and
/// `--fresh`, which the run entry holds. It
/// carries too what the definition a run pins is hashed from, `project` and `helpers`, and the
/// workflow in it, `drives`.
struct RunStartCritique<'a> {
    /// The invoking command: the prefix of the refusal and of the no-critic line.
    command: &'a str,
    /// The selected backend, which the critique's own store ([`critique_store`]) is namespaced
    /// over.
    backend: &'a dyn EventStore,
    /// The project identity that store is namespaced by.
    identity: &'a str,
    /// The main checkout's workflow, whose seats ([`rigger::wave::meeting_seats`]) the meeting is
    /// read with, as `rigger critique` reads them; with none the refusal does not apply.
    workflow: &'a config::Workflow,
    /// The root the spec path and every `governs` entry are made relative to
    /// ([`review::spec_root`]).
    root: &'a Path,
    /// The directory the run's configuration was loaded from, whose definition the run drives
    /// and pins ([`definition_hash`]): the item's tree in a repository, and with none the
    /// project ([`instruction_layer_root`]).
    project: &'a Path,
    /// The workflow of that configuration, which a run records where it pins that definition.
    drives: &'a config::Workflow,
    /// The fan-out helpers the caller's spawn host resolved, so the definition a minted run pins
    /// folds the same helper copies its spawns carry ([`definition_hash`]).
    helpers: &'a [conductor::HelperCopy],
    /// The exact spec text `load_criteria` read for this command: the meeting on it is keyed on
    /// its hash.
    text: &'a str,
    /// Whether the command's `--eventstore` or `--conn` chose the backend, which a refusal then says
    /// ([`turns_owed`]).
    by_option: bool,
}

impl RunStartCritique<'_> {
    /// Refuse a command that would begin a new run on `spec` unless its text is settled or closed by
    /// its author - the one decision every CLI run start makes before it appends anything. A command
    /// with no spec, and one that adopts the latest run of `store`'s clone
    /// ([`runscope::adopted_run`] over that run's [`runscope::MINT_DECISION_TYPES`] events,
    /// `criteria` and `fresh`, as a command naming its spec), proceeds. Under a workflow naming no
    /// critic a new run proceeds after one line on stderr saying so. Otherwise a spec outside the
    /// repository is refused, since no meeting is held on one, and one inside it proceeds only once
    /// no turn is owed on its text ([`Self::refusal`]). It writes nothing.
    fn refuse_unless_settled(
        &self,
        store: &dyn EventStore,
        spec: Option<&str>,
        criteria: &[String],
        fresh: bool,
    ) -> Res {
        let Some(spec) = spec else {
            return Ok(());
        };
        let types = &runscope::MINT_DECISION_TYPES;
        let started = runscope::read::read_current_run_typed(store, conductor::STREAM, types)?;
        if runscope::adopted_run(&started, criteria, fresh, true).is_some() {
            return Ok(());
        }
        let path = rigger::spec_path::normalize_spec_path(self.root, spec);
        let named = rigger::spec_path::spec_name(self.root, spec);
        let seats = rigger::wave::meeting_seats(self.workflow);
        if seats.is_empty() {
            rigger::whole_line::say(format_args!(
                "{}: no spec critique for {named}: {}",
                self.command,
                rigger::wave::NO_CRITIC_CLAUSE
            ));
            return Ok(());
        }
        let refusal = match &path {
            Some(path) => self.refusal(store, path, &seats)?,
            None => Some(outside_the_repository(self.root)),
        };
        refusal.map_or(Ok(()), |why| {
            let command = self.command;
            Err(operator_lines::new_run_refusal(command, &named, &why).into())
        })
    }

    /// Why the meeting of `seats` on this text refuses a new run, `spec` being its repo-relative
    /// path: what its author is told while a seat owes a turn on it ([`turns_owed`]); `None` once the
    /// text is settled or closed. The turns are read through the critique's own store, what the author
    /// said from the `project` run stream.
    fn refusal(
        &self,
        project: &dyn EventStore,
        spec: &str,
        seats: &[String],
    ) -> Result<Option<String>, Box<dyn std::error::Error>> {
        let critiques = critique_store(self.backend, self.identity);
        let record = review::MeetingRecord::read(&critiques, project, spec, self.root)?;
        let hash = review::critique_hash(self.text);
        let stands = record.stands(seats, &hash);
        Ok(turns_owed(spec, &hash, &stands, self.by_option))
    }
}

/// Extract the spec's acceptance criteria, enforcing the loop-ready gate (§8): a
/// spec with no enumerable Done-when criteria blocks until a human adds them; no
/// spec path means an unconstrained run (empty criteria).
///
/// The ONE in-run spec-lint call site (spec 66, criterion 4 - ONE LINT AUTHORITY): the live-run
/// entry (`rigger run` via `run_cli`) and `rigger critique` call this SAME function to load a
/// spec's criteria, so wiring the lint here reaches both without a bespoke call site per entry.
/// Prints via `spec_lint_warning_lines` - the identical formatter `cmd_validate` (the pre-launch,
/// standalone `rigger validate <spec>`) uses, itself built on `spec::spec_lint_advisories`
/// (criterion 3's untouched classification) - so an operator who launches straight into a run
/// without a separate `rigger validate` pass still sees the same advisories. Advisory only, exactly
/// like the pre-launch surface: never refuses the run.
///
/// It hands back the criteria beside the exact text its one read read (an empty text, with no
/// read, when there is no spec path), so a caller that also hashes or prompts on the spec - the
/// `rigger critique` verb (spec 112), at its start and for each text its author brings into the open
/// meeting (spec 232) - works on the text this checked.
pub(crate) fn load_criteria(
    spec_path: Option<&str>,
) -> Result<(Vec<String>, String), Box<dyn std::error::Error>> {
    let Some(spec_path) = spec_path else {
        return Ok((Vec::new(), String::new()));
    };
    let text =
        std::fs::read_to_string(spec_path).map_err(|e| format!("read spec {spec_path}: {e}"))?;
    for line in spec_lint_warning_lines(spec_path, &text) {
        rigger::whole_line::say(format_args!("{line}"));
    }
    let criteria = spec::extract_criteria(&text);
    if criteria.is_empty() {
        return Err(format!(
            "loop-ready: spec {spec_path} has no enumerable Done-when criteria (checkbox items); add them before running"
        )
        .into());
    }
    Ok((criteria, text))
}

/// Auto-start a read-only `rigger dash` for the run a driver is about to drive, so an active
/// harness is never invisible (spec 19b, unit 1: always-on, no opt-in flag). The dash binds
/// [`dash::DEFAULT_PORT`] or the next free loopback port itself (so two concurrent harnesses each
/// get their OWN); its URL is printed at run start and recorded in `.rigger/`[`DASH_URL_FILE`]
/// so `rigger status` can surface it.
///
/// Returns the [`RunDash`] guard the DRIVER holds for the whole run: dropping it (on a normal
/// finish OR an unwinding panic) reaps the dash and removes its marker. That guard is unit 3's reaping
/// mechanism, reused here as the single reaper - THIS unit owns only start + discoverability,
/// never stopping. Best-effort: if the dash cannot be started the run still proceeds (the
/// dash is observability, not the deliverable), so a port-starved or spawn-refused
/// environment degrades to a headless run rather than aborting one.
///
/// `store` is read once here to stamp [`DASH_ATTEMPT_FILE`] with the current run's id via
/// [`record_dash_attempt`] (spec 69, round-8 fix) - by the time this runs,
/// `fresh_run_if_requested` has already ensured/minted the run, so the id is always available
/// for a real run.
///
/// OPT-OUT: the one opt-out ([`dash_opted_out`] over `config_dash_enabled`, the workflow's
/// resolved [`config::Workflow::dash_enabled`]) starts no dash and stamps no attempt.
fn start_run_dashboard(
    config_dash_enabled: bool,
    store: &dyn EventStore,
    loc: &StoreLocation,
) -> Option<RunDash> {
    if dash_opted_out(config_dash_enabled) {
        return None;
    }
    if let Ok((_, run_id)) = runscope::read::read_current_run(store, conductor::STREAM) {
        record_dash_attempt(loc, &run_id);
    }
    match spawn_run_dashboard(loc) {
        Ok((guard, url)) => {
            // Stderr: stdout is the run's own report, which the run-start pointer stays out of.
            // One write, since the dash just started says its own line on the same stream.
            rigger::whole_line::on_stderr(|err| rigger::dash::announce_run_serving(err, &url));
            Some(guard)
        }
        Err(e) => {
            rigger::whole_line::say(format_args!(
                "rigger: could not auto-start the dashboard ({e}); the run continues headless"
            ));
            None
        }
    }
}

/// How long the run waits for its dash to report the address it bound before it continues
/// headless: a dash that fails to start ends its stdout and is noticed at once, so the bound only
/// ever holds a run whose dash hangs before binding.
const DASH_REPORT_BOUND: std::time::Duration = std::time::Duration::from_secs(10);

/// Spawn `rigger dash --port-from <DEFAULT_PORT>` as a child of the current executable, read the
/// URL it reports once it has bound the first free port, and record that URL in the run's store
/// `loc` as [`DASH_URL_FILE`] for `rigger status` and its port and pid as [`DASH_MARKER_FILE`] for
/// `rigger watch` and `rigger status`. The dash chooses its
/// own port by binding it, so two runs starting together never record one address. The child's
/// stdout is piped to this read alone, never the run's own report; the dash logs to its own
/// stderr. Its stdin is a pipe whose write end the guard's child handle holds for the whole run,
/// and the dash runs with `--exit-on-stdin-close`, so however the run ends, the closed pipe ends
/// the dash with it. A dash that reports no address within [`DASH_REPORT_BOUND`] is reaped and
/// nothing is recorded. Returns the guard plus the URL for the run-start pointer.
fn spawn_run_dashboard(
    loc: &StoreLocation,
) -> Result<(RunDash, String), Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?;
    let mut child = dash::ReapedChild::new(
        subprocess::command(exe)
            .arg("dash")
            .arg("--port-from")
            .arg(dash::DEFAULT_PORT.to_string())
            .arg("--exit-on-stdin-close")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut reported = None;
    child.read_lines_until(std::time::Instant::now() + DASH_REPORT_BOUND, |line| {
        reported = dash::url_port(line);
        if reported.is_some() {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    });
    let port = reported.ok_or("the dashboard reported no address it serves at")?;
    let url = format!("http://127.0.0.1:{port}/");
    // Discoverability breadcrumb for `rigger status`; best-effort and overwritten each run.
    // `.rigger/` already exists (the driver created it before reaching here).
    let _ = std::fs::write(loc.file(DASH_URL_FILE), &url);
    let marker = dash::DashMarker {
        port,
        pid: child.id(),
    };
    let marker_path = PathBuf::from(loc.file(DASH_MARKER_FILE));
    let _ = marker.write(&marker_path);
    Ok((
        RunDash {
            child: Some(child),
            marker,
            marker_path,
        },
        url,
    ))
}

/// The dash `rigger run` started, held for the whole run: dropping it reaps the dash child
/// ([`dash::ReapedChild`]) and then removes the [`DASH_MARKER_FILE`] it recorded, unless the
/// file by then names another dash, so a marker on disk names a dash a run still holds or one
/// whose run never reached its teardown. A run that never reaches its teardown still takes its
/// dash with it: the child handle holds the dash's stdin pipe, which closes when the run ends.
struct RunDash {
    child: Option<dash::ReapedChild>,
    marker: dash::DashMarker,
    marker_path: PathBuf,
}

impl Drop for RunDash {
    fn drop(&mut self) {
        drop(self.child.take());
        if dash::DashMarker::read(&self.marker_path) == Some(self.marker) {
            let _ = std::fs::remove_file(&self.marker_path);
        }
    }
}

/// Whether the always-on dash auto-ensure is SUPPRESSED for this run (spec 50, criterion 4) -
/// the single opt-out authority. It is suppressed by EITHER opt-out: the environment disable
/// ([`DASH_DISABLE_ENV`] set to any value, `env_disabled`) OR the config opt-out (`dash: off`,
/// surfaced here as `config_dash_enabled == false`). Pure over its two resolved inputs so both
/// opt-out paths - and the fact that either alone suffices - are provable without mutating the
/// process environment or cwd; the real caller resolves `env_disabled` from the environment and
/// `config_dash_enabled` from the already-loaded workflow.
fn dash_ensure_suppressed(env_disabled: bool, config_dash_enabled: bool) -> bool {
    env_disabled || !config_dash_enabled
}

/// [`dash_ensure_suppressed`] with `env_disabled` read from the process environment: the opt-out
/// every run entry's always-on dash honors.
fn dash_opted_out(config_dash_enabled: bool) -> bool {
    dash_ensure_suppressed(
        std::env::var_os(DASH_DISABLE_ENV).is_some(),
        config_dash_enabled,
    )
}

/// A parsed `rigger result` invocation (see [`cmd_result`]): the spawn `id`, the
/// optional outcome `text` (`None` means "read it from stdin"), whether `--error`
/// marks it a failure, and whether `--supersede` replaces the result of a spawn that
/// already ended.
struct ResultArgs {
    id: String,
    text: Option<String>,
    is_error: bool,
    supersede: bool,
}

/// Parse `rigger result <id> [<output>] [--error] [--supersede]`.
///
/// `<id>` is the required deterministic spawn id (`{unit}/{role}#{attempt}`). The
/// outcome payload is an OPTIONAL second positional; when omitted, [`cmd_result`]
/// reads it from stdin. `--error` is a bare flag that turns the payload into the failure
/// message rather than the agent's output. `--supersede` is a bare flag: the explicit
/// operator repair that replaces the result of a spawn that already ended, which a plain
/// record refuses ([`result_refusal`]). Unknown flags, a missing/empty id and a third
/// positional are all rejected with a clear message.
fn parse_result_args(args: &[String]) -> Result<ResultArgs, Box<dyn std::error::Error>> {
    const USAGE: &str = "rigger result <id> [<output>] [--error] [--supersede]";
    let mut id: Option<String> = None;
    let mut text: Option<String> = None;
    let mut is_error = false;
    let mut supersede = false;
    for arg in args {
        match arg.as_str() {
            "--error" => is_error = true,
            "--supersede" => supersede = true,
            flag if flag.starts_with("--") => {
                return Err(format!("result: unknown flag {flag:?}").into());
            }
            positional => {
                if id.is_none() {
                    id = Some(positional.to_string());
                } else if text.is_none() {
                    text = Some(positional.to_string());
                } else {
                    return Err(format!(
                        "result: unexpected extra argument {positional:?}; usage: {USAGE}"
                    )
                    .into());
                }
            }
        }
    }
    let id = id.ok_or_else(|| format!("result: expected a spawn id: {USAGE}"))?;
    if id.is_empty() {
        return Err("result: the spawn id must not be empty".into());
    }
    Ok(ResultArgs {
        id,
        text,
        is_error,
        supersede,
    })
}

/// Build the [`spawn::SpawnResult`] a `rigger result` invocation records, from its
/// parsed pieces and the already-resolved outcome `text` (positional arg or stdin).
///
/// Split from [`cmd_result`] (which does the stdin + store I/O) so the outcome-shaping
/// rules are a pure, unit-testable function. `--error` needs a NON-EMPTY message: a
/// blank error would leave [`spawn::SpawnResult::is_error`] false, so the replay driver
/// would answer the spawn AS a success and silently swallow the failure the operator
/// meant to record. A success may carry empty output (an agent that finished with no
/// final message is a valid outcome).
fn build_result(
    id: &str,
    text: &str,
    is_error: bool,
) -> Result<spawn::SpawnResult, Box<dyn std::error::Error>> {
    if !is_error {
        return Ok(spawn::SpawnResult::ok(id, text));
    }
    if text.trim().is_empty() {
        return Err(format!(
            "result: --error for {id:?} needs a non-empty message (a blank error would replay as a success)"
        )
        .into());
    }
    Ok(spawn::SpawnResult::failed(id, text))
}

/// Read the outcome payload from stdin when it was not given as an argument. A pipe /
/// heredoc conventionally appends a trailing newline (e.g. `echo "$out" | rigger
/// result ...`), so a SINGLE trailing `\n` (and a preceding `\r`) is stripped, leaving
/// exactly the payload rather than the shell's line terminator. Reading from an
/// interactive terminal with no argument would block forever, so that is a clear error
/// instead.
fn read_outcome_from_stdin() -> Result<String, Box<dyn std::error::Error>> {
    use std::io::{IsTerminal, Read};
    if std::io::stdin().is_terminal() {
        return Err("result: no outcome given - pass it as an argument (rigger result <id> <output>) or pipe it on stdin".into());
    }
    let mut buf = String::new();
    std::io::stdin().read_to_string(&mut buf)?;
    if buf.ends_with('\n') {
        buf.pop();
        if buf.ends_with('\r') {
            buf.pop();
        }
    }
    Ok(buf)
}

/// `rigger result <id> [<output>] [--error] [--supersede]` - record a spawn's OUTCOME to
/// the run log, so the next `rigger run` answers that spawn from the log instead of
/// running it. It is the operator's repair for a halt that names it: a reviewer whose
/// recorded result carries no verdict, or only empty output, is answered by recording the
/// substantive result over the standing one with `--supersede`, then relaunching the run.
///
/// The [`spawn::SpawnResult`] is appended to the SAME per-project [`Namespaced`] `run`
/// stream the conductor drives, so the write lands exactly where the replay reads.
/// A recorded failure replays AS a failure - the conductor remediates it just as it would
/// a live one. The store is RESOLVED by walking up to the project's existing `.rigger`
/// (refusing to fabricate one in the wrong cwd - see [`require_store_dir`]); and before
/// recording, a single pre-write read of the stream refuses to replace the result of a
/// spawn that already ended unless `--supersede` (see [`result_refusal`]), then prints
/// stderr advisories for an ORPHAN id (no matching spawn request) or for SUPERSEDING an
/// existing result (see [`result_advisories`]).
pub(crate) fn cmd_result(args: &[String]) -> Res {
    let parsed = parse_result_args(args)?;
    // The outcome text comes from the positional arg when given, else stdin. Resolving
    // it here keeps `build_result` a pure function of already-resolved pieces.
    let text = match parsed.text {
        Some(t) => t,
        None => read_outcome_from_stdin()?,
    };
    let res = build_result(&parsed.id, &text, parsed.is_error)?;

    // Resolve the EXISTING store (walk up; refuse if none) rather than fabricating one
    // in the wrong cwd, scoped by the RESOLVED root's identity, so the record lands in the
    // stream the run reads (see [`require_store_dir`] / [`StoreLocation::identity`]).
    let (loc, selection) = require_store_dir(IfMoved::Refuse)?;
    // A recorded result is project activity: re-stamp this project's registry heartbeat before
    // the work below, so the instance stays discoverable. Best-effort; never fails the result.
    refresh_registry_entry(&loc, &selection);
    over_the_run_store_at(&loc, &selection, |store| {
        // One cheap pre-write read of the run stream. A plain record over the result of a spawn
        // that already ended is refused unless `--supersede` names the repair; a record that
        // goes ahead is then advised (on stderr) about an orphan id or about superseding an
        // existing result (see [`result_advisories`]).
        let (prior, _) = runscope::read::read_current_run(store, conductor::STREAM)?;
        if let Some(refusal) = result_refusal(&prior, &res.id, parsed.supersede)? {
            return Err(refusal.into());
        }
        for note in result_advisories(&prior, &res.id) {
            rigger::whole_line::say(format_args!("{note}"));
        }
        let kind = if res.is_error() {
            "error result"
        } else {
            "result"
        };
        let pos = spawn_store::record_result(store, &res)?;
        println!("recorded {kind} for {} (position {pos})", res.id);

        // Fold the just-recorded result into this run's context graph through the same fold
        // outcome `rigger emit` reports (see [`cmd_emit`] / [`mcpserver::emit_event`]). An
        // adjudicator's recorded `SpawnResult` is where a review's findings are disposed: the
        // `TYPE_SPAWN_RESULT` fold arm reads its verdict line's `discarded` ids and invalidates
        // those findings' graph edges, so grounding stops surfacing them. Only an adjudicator
        // result disposes anything, so folding every recorded result is safe.
        //
        // AFTER the durable append, as `emit_event` does: the record already landed in the log, so
        // a fold that cannot happen never fails it - but it is SAID, with the reason, because a
        // graph that missed the fold keeps the result out of grounding until a later
        // `rigger setup` folds it.
        if let contextgraph::Fold::NotFolded(why) =
            fold_recorded_result(&loc, &selection, &res, pos)
        {
            println!("{}", not_folded(&why));
        }

        // Reclaim the dedicated scratch dir rigger assigned this spawn under `.rigger/tmp`, for
        // any outcome. Best-effort: the record already landed durably, so scratch reclamation
        // never fails a recorded result, and an already-gone path is a graceful no-op.
        reclaim_spawn_scratch(&loc, &prior, &res.id);
        Ok(())
    })
}

/// Reclaim the per-spawn scratch dir [`spawn_scratch_path`](rigger_os::spawn_files::spawn_scratch_path) assigned spawn `spawn_id`,
/// resolving the scratch root and run id the SAME way the assignment (the replay driver's
/// park) did so the reclaim targets the exact path the run created (spec 34, criterion 1).
/// Only the reporting spawn's own agent scratch is reclaimed: the path is keyed by the FULL
/// spawn id, so concurrent speculation lanes of one unit never share a reclaim target.
///
/// Entirely best-effort and platform-tolerant: the result already landed durably in
/// `events.db`, so neither resolving a root nor removing a dir may surface an error that fails
/// a recorded result, and an already-gone (or never-populated) path is a graceful no-op. A
/// DEGENERATE id (`spawn_scratch_path` returning `None` -
/// [`marker_filename`](rigger_os::spawn_files::marker_filename)'s own doc comment) is likewise a no-op, never a
/// fabricated path to reap: no fixed placeholder drawn from that function's own reachable
/// alphabet can ever be proven disjoint from a real id's own mapped output (round-6 review
/// reject), so skipping is the only fail-safe answer.
/// [`reap_then_remove_dir`] reaps any process still rooted under the scratch (spec 23) before
/// removing it, so a build a hung worker left running never outlives its now-deleted cwd.
fn reclaim_spawn_scratch(loc: &StoreLocation, prior: &[Event], spawn_id: &str) {
    let repo = loc.repo_root();
    if repo.is_empty() {
        return;
    }
    // The run's scratch root by the SAME precedence the run assigned the path with
    // (`scratch_root_from_env`: RIGGER_TMPDIR > `defaults.workdir` > the `<repo>/.rigger/tmp`
    // default). The courier inherits the run's `RIGGER_TMPDIR`; `workdir` reads best-effort
    // via the shared `scratch_defaults` (spec 83 criterion 2 round 2), falling back to the
    // repo default when the config is momentarily unreadable (the overwhelming common
    // placement). The read-only `_path_` resolver never conjures a root.
    let (workdir, _max_retries) = scratch_defaults(loc);
    let scratch_root = rigger::worktree::scratch_root_path_from_env(&repo, &workdir);
    let run_id = runscope::current_run_id(prior).unwrap_or_default();
    reclaim_spawn_registered_scratch(&scratch_root, &run_id, spawn_id);
}

/// Fold a just-recorded [`spawn::SpawnResult`] into the run's context graph at its recorded
/// `position`, so an adjudicator verdict that disposes a review's findings invalidates their
/// graph edges (the `contextgraph` `TYPE_SPAWN_RESULT` fold arm), and answer what became of the
/// fold. This is the result-channel counterpart of [`mcpserver::emit_event`](rigger::mcpserver::emit_event): rebuild the
/// appended event, stamp it with the position the append returned and the run stream
/// ([`conductor::STREAM`]) the result was recorded on, and fold it through the one
/// [`contextgraph::Fold::of`] into the graph [`StoreLocation::graph`] opens under the store
/// `selection` the courier resolved, the same opener [`cmd_emit`](super::graph::cmd_emit) hands the emit core.
///
/// The result is already on the log, so nothing here fails it: a graph that owes its rebuild,
/// one whose write lock or catch-up held it past the appender's ceiling (spec 124), or a result
/// that will not serialize (unreachable for one that just serialized to append) is answered as
/// [`contextgraph::Fold::NotFolded`], with the reason, for the caller to report. A graph that
/// owes its rebuild re-derives the result from the
/// log when `rigger setup` rebuilds it, and a current graph that missed it is left with a hole in
/// its applied ledger at the result's position (a `SpawnResult` is in the live selection): setup's
/// seeding of a file not yet carrying the `caught_up` cursor reads that ledger against the log up
/// to the bound [`contextgraph::sqlite::Projector::seed_cursor`] names, and rebuilds the file for
/// a hole there it finds old (spec 124); a hole above the file's cursor, a young one the seeding
/// seeds the cursor below included, setup's catch-up folds forward from that cursor
/// ([`contextgraph::sqlite::Projector::catch_up`]).
fn fold_recorded_result(
    loc: &StoreLocation,
    selection: &StoreSelection,
    res: &spawn::SpawnResult,
    pos: rigger::eventstore::Position,
) -> contextgraph::Fold {
    match res.to_event() {
        Ok(event) => contextgraph::Fold::of(
            loc.graph(selection),
            &event.appended_at(conductor::STREAM, pos, Some(std::time::SystemTime::now())),
        ),
        Err(e) => contextgraph::Fold::NotFolded(e.to_string()),
    }
}

/// The run as `read` answers it once the run has ended; for a read that failed, one line to `say`
/// why the hand-over names no question, and no event, so nothing is said of them there.
fn read_back(
    read: Result<Vec<Event>, rigger::eventstore::Error>,
    say: &mut dyn FnMut(&str),
) -> Vec<Event> {
    read.unwrap_or_else(|e| {
        say(&format!(
            "rigger run: the run could not be read back, so no open question about its spec is \
             named: {e}"
        ));
        Vec::new()
    })
}

/// Print the run as it ended: each unit's status, a unit waiting for its questions, or at the
/// attempt their answers gave it, reading as `waiting` says it is (spec 202), whether every unit integrated and the
/// end-of-run gates still to pass where every one did, and on a done run whose work has not landed,
/// for which `to_land` answers how it is, the ready-to-release handoff.
fn print_run_state(
    rs: &RunState,
    waiting: &std::collections::BTreeMap<String, rigger::questions::Waiting>,
    run_branch: Option<&str>,
    base: &str,
    to_land: impl FnOnce() -> Option<HandOver>,
    questions: impl FnOnce() -> Option<Vec<rigger::questions::Asked>>,
) {
    println!("run state:");
    for (name, u) in &rs.units {
        let status = waiting.get(name).map(rigger::questions::Waiting::line);
        println!(
            "  {:<20} {}",
            name,
            status.as_deref().unwrap_or(u.status.as_str())
        );
    }
    if rs.done() {
        println!("done: every unit integrated");
    } else if let Some(why) = rs.waits_for_its_gates() {
        println!("incomplete: every unit integrated, and {why}");
    } else {
        println!("incomplete: not every unit integrated");
    }
    // The ready-to-release handoff (spec 38, criterion 3): on a DONE run, surface the run
    // branch, the release-target base, the integrated-unit count, the exact commands
    // the human runs to land it as `to_land` answers, and the open `questions` about its spec - the same
    // one-authority render `rigger status` shows. The loop STOPS here: it surfaces the handoff, it
    // never merges to the base. A run with no repository has no run branch (`None`), and one that has
    // landed has no way left to land (`to_land` answers `None`), so neither has anything to hand over.
    if let Some(rr) =
        run_branch.and_then(|branch| rs.release_ready(branch, base, to_land, questions))
    {
        for line in rr.lines() {
            println!("{line}");
        }
    }
}

/// The halt line a run entry prints after its run state (spec 115): `halted: <reason>` when the
/// run stopped on a plan-critique spec defect ([`RunState::spec_defect_reason`]), `None` on any
/// other stop.
fn halted_line(rs: &RunState) -> Option<String> {
    rs.spec_defect_reason()
        .map(|reason| format!("halted: {reason}"))
}

#[cfg(test)]
mod tests {
    use super::super::RUN_BRANCH;
    use super::*;

    /// THE END OF A RUN THAT CANNOT BE READ BACK says so and names no question: one line with the
    /// read's error, and a read of which the hand-over says nothing of questions, never `none`. A
    /// run read back is answered as it was read, with nothing said.
    #[test]
    fn the_end_of_a_run_that_cannot_be_read_back_says_so_and_names_no_question() {
        let started = Event::new(
            runscope::TYPE_RUN_STARTED,
            br#"{"run":"r1","spec":"specs/x.md"}"#.to_vec(),
        );
        let failed = rigger::eventstore::Error::Backend("the disk is gone".to_string());
        let why = format!(
            "rigger run: the run could not be read back, so no open question about its spec is \
             named: {failed}"
        );
        // (the read, the lines said, how many questions the hand-over names, `None` for nothing
        // said of them)
        let rows = [
            (Ok(vec![started]), vec![], Some(0)),
            (Err(failed), vec![why], None),
        ];
        for (read, lines, named) in rows {
            let mut said = Vec::new();
            let events = read_back(read, &mut |line| said.push(line.to_string()));
            let open = rigger::questions::open_about_run(&events, Path::new("/project"));
            assert_eq!((said, open.map(|open| open.len())), (lines, named));
        }
    }

    /// What `rigger result <args>` parses to: `Ok((id, text, is_error, supersede))`, or the
    /// error it refuses with.
    fn assert_parsed_result(args: &[&str], want: Result<(&str, Option<&str>, bool, bool), &str>) {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let got = parse_result_args(&args)
            .map(|a| (a.id, a.text, a.is_error, a.supersede))
            .map_err(|e| e.to_string());
        let want = want
            .map(|(id, text, is_error, supersede)| {
                (
                    id.to_string(),
                    text.map(str::to_string),
                    is_error,
                    supersede,
                )
            })
            .map_err(str::to_string);
        assert_eq!(got, want, "rigger result {args:?}");
    }

    /// The spec a run's agents are told of (spec 200) is the one the run records, its file the one
    /// this start was handed: a spec renamed since names the new file, a path typed absolute stands
    /// as typed, and a start handed none that adopts a run with one names the recorded path from
    /// its own directory, never an empty one. A run that records none tells of none.
    #[test]
    fn a_runs_spec_is_the_one_it_records_at_the_file_this_start_was_handed() {
        const RECORDED: &str = "specs/s.md";
        let [cwd, root] = ["/work/desk", "/work/root"].map(PathBuf::from);
        // (case, the path the run records, the path this start was handed, the file named)
        let rows = [
            (
                "the recorded path",
                RECORDED,
                Some(RECORDED),
                Some("/work/desk/specs/s.md"),
            ),
            (
                "a spec renamed since",
                RECORDED,
                Some("specs/renamed.md"),
                Some("/work/desk/specs/renamed.md"),
            ),
            (
                "a path typed absolute",
                RECORDED,
                Some("/elsewhere/s.md"),
                Some("/elsewhere/s.md"),
            ),
            (
                "a start handed none",
                RECORDED,
                None,
                Some("/work/desk/specs/s.md"),
            ),
            ("a run recording none", "", Some(RECORDED), None),
            ("no spec at all", "", None, None),
        ];
        for (case, recorded, typed, file) in rows {
            assert_eq!(
                run_spec(recorded.to_string(), typed, &cwd, root.clone()),
                file.map(|file| conductor::RunSpec {
                    recorded: recorded.to_string(),
                    root: root.clone(),
                    file: file.into(),
                }),
                "{case}"
            );
        }
    }

    /// THE DRIFT LINE: a start whose definition differs from its run's pin halts naming both
    /// hashes and `--rebase-definition`; in a repository it also names the item's tree the run
    /// reads its definition from and says an edit reaches it once committed onto the item, and
    /// with no repository, where the run reads the project's own files, it names no tree.
    #[test]
    fn a_drifted_start_names_the_tree_its_run_reads_its_definition_from() {
        let rows = [
            ("", String::new()),
            (
                "/scratch/tree",
                " The run reads its definition from its item's tree /scratch/tree, where an edit \
                 reaches it once committed onto the item."
                    .to_string(),
            ),
        ];
        for (tree, read_from) in rows {
            let store = Store::open(":memory:").unwrap();
            let criteria = ["c".to_string()];
            let run = runscope_store::start_fresh(&store, &criteria, "old", "", "", "").unwrap();
            let halted = enforce_definition_pin(
                &store,
                &criteria,
                "new".into(),
                &RunArgs::default(),
                "",
                "",
                tree,
            )
            .unwrap_err()
            .to_string();
            assert_eq!(
                halted,
                format!(
                    "definition drift - the workflow/agent definition the run reads (hash new) \
                     differs from the hash run {run} pinned at start (old).{read_from} A live run \
                     pins its definition so replay semantics cannot silently change \
                     mid-campaign. Re-run with --rebase-definition to record the supersession \
                     (old -> new) and continue, or restore the definition to match the pin."
                ),
                "tree {tree:?}"
            );
        }
    }

    rigger::test_cases! {
        parse_result_takes_an_id_and_an_optional_output_arg: assert_parsed_result(
            &["u/implementer#0", "the diff"],
            Ok(("u/implementer#0", Some("the diff"), false, false)),
        );
        /// Just an id leaves the text unset, so `cmd_result` reads the outcome from stdin.
        parse_result_with_no_output_defers_to_stdin: assert_parsed_result(
            &["u/implementer#0"],
            Ok(("u/implementer#0", None, false, false)),
        );
        parse_result_error_flag_before_the_output: assert_parsed_result(
            &["u/adjudicator#1", "--error", "boom"],
            Ok(("u/adjudicator#1", Some("boom"), true, false)),
        );
        parse_result_error_flag_after_the_output: assert_parsed_result(
            &["u/adjudicator#1", "boom", "--error"],
            Ok(("u/adjudicator#1", Some("boom"), true, false)),
        );
        parse_result_supersede_is_a_bare_flag: assert_parsed_result(
            &["u/implementer#0", "--supersede", "corrected"],
            Ok(("u/implementer#0", Some("corrected"), false, true)),
        );
        parse_result_requires_an_id: assert_parsed_result(
            &[],
            Err("result: expected a spawn id: rigger result <id> [<output>] [--error] [--supersede]"),
        );
        parse_result_rejects_an_empty_id: assert_parsed_result(
            &[""],
            Err("result: the spawn id must not be empty"),
        );
        parse_result_rejects_a_third_positional: assert_parsed_result(
            &["id", "out", "extra"],
            Err("result: unexpected extra argument \"extra\"; usage: rigger result <id> [<output>] [--error] [--supersede]"),
        );
        parse_result_rejects_an_unknown_flag: assert_parsed_result(
            &["id", "--if-absent"],
            Err("result: unknown flag \"--if-absent\""),
        );
    }

    /// What [`build_result`] makes of `(text, is_error)`: `Ok((is_error, output, error))`, or
    /// a refusal. A blank `--error` would replay as a success, so it is refused.
    fn assert_built_result(text: &str, is_error: bool, want: Option<(bool, &str, &str)>) {
        let got = build_result("u/adjudicator#1", text, is_error)
            .ok()
            .map(|r| (r.is_error(), r.output, r.error));
        let want = want.map(|(e, o, err)| (e, o.to_string(), err.to_string()));
        assert_eq!(got, want, "build_result({text:?}, {is_error})");
    }

    rigger::test_cases! {
        build_result_records_output_as_a_success: assert_built_result("the diff", false, Some((false, "the diff", "")));
        /// An agent that finished with no final message is a valid outcome.
        build_result_keeps_an_empty_success: assert_built_result("", false, Some((false, "", "")));
        build_result_records_an_error_as_a_failure: assert_built_result("crashed", true, Some((true, "", "crashed")));
        build_result_refuses_a_blank_error: assert_built_result("   ", true, None);
        build_result_refuses_an_empty_error: assert_built_result("", true, None);
    }

    /// Spec 50, criterion 4 (opt-out): the always-on ensure is suppressed by EITHER opt-out - the
    /// environment disable OR the config `dash: off` (surfaced as `config_dash_enabled == false`) -
    /// and only proceeds when NEITHER is set. Pins that the two opt-out paths are independent (each
    /// alone suffices) and that a run with no opt-out still ensures the dash.
    #[test]
    fn dash_ensure_is_suppressed_by_either_opt_out_and_proceeds_when_neither_is_set() {
        // Neither opt-out: the ensure proceeds (the always-on default).
        assert!(
            !dash_ensure_suppressed(false, true),
            "with no env disable and the config dash ON, the ensure proceeds"
        );
        // The ENV opt-out alone suppresses it (even with the config dash ON).
        assert!(
            dash_ensure_suppressed(true, true),
            "RIGGER_NO_DASH alone suppresses the ensure"
        );
        // The CONFIG opt-out alone suppresses it (even with no env disable).
        assert!(
            dash_ensure_suppressed(false, false),
            "`dash: off` alone suppresses the ensure"
        );
        // Both set: still suppressed.
        assert!(
            dash_ensure_suppressed(true, false),
            "both opt-outs set stays suppressed"
        );
    }

    #[test]
    fn reclaim_run_scratch_removes_the_run_level_areas_and_spares_per_unit_scratch() {
        // spec 34, criterion 3: the terminal-state run teardown reclaims EXACTLY the run-level
        // shared areas - `agent-scratch`, `agent-live`, `agent-stream`, and the SHARED build cache
        // (`cargo-target` + `target` directly under the root, the driver's `CARGO_TARGET_DIR`) -
        // and NOTHING else. Per-unit worktrees (`rigger-wt-<slug>`) and per-unit build caches
        // (`cargo-target-<slug>`) are owned by their unit's own reclamation
        // (`Worktree::remove`), never this run-level teardown, so they are SPARED here even
        // though `cargo-target-<slug>` shares the build-cache prefix.
        const AREAS: [&str; 5] = [
            "agent-scratch",
            "agent-live",
            "agent-stream",
            "cargo-target",
            "target",
        ];
        let root = tempfile::tempdir().unwrap();
        let base = root.path();

        // The run-level areas the teardown OWNS.
        for area in AREAS {
            let dir = base.join(area);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("residue.bin"), [0u8; 32]).unwrap();
        }

        // Scratch the teardown must SPARE: a per-unit worktree, its per-unit build cache (whose
        // `cargo-target-` prefix must NOT be mistaken for the bare shared `cargo-target`), and an
        // unrelated file.
        let unit_wt = base.join("rigger-wt-some-unit");
        std::fs::create_dir_all(&unit_wt).unwrap();
        let unit_cache = base.join("cargo-target-some-unit");
        std::fs::create_dir_all(&unit_cache).unwrap();
        let unrelated = base.join("keep.txt");
        std::fs::write(&unrelated, b"durable").unwrap();

        reclaim_run_scratch(base.to_str().unwrap());

        for area in AREAS {
            assert!(
                !base.join(area).exists(),
                "the run teardown must reclaim the run-level {area}"
            );
        }
        assert!(
            unit_wt.exists(),
            "a per-unit worktree is owned by its unit's terminal reclamation, not the run teardown"
        );
        assert!(
            unit_cache.exists(),
            "a per-unit cargo-target-<slug> cache must be spared (prefix must not match the bare shared cache)"
        );
        assert!(unrelated.exists(), "an unrelated file must be spared");

        // Idempotent + platform-tolerant: a second call over the now-empty root is a graceful
        // no-op (the areas are already gone), never a panic or error.
        reclaim_run_scratch(base.to_str().unwrap());
    }

    #[test]
    fn reclaim_run_scratch_leaves_a_critique_runs_entries_in_every_agent_area() {
        // A critique run shares the scratch root's agent areas with the loop run and reclaims its
        // own entries on its next call, so a done run's teardown reclaims only the loop run's
        // entries: a critique still running as the run ends keeps its marker, transcript and
        // scratch, and no process rooted in them is reaped.
        const CRITIQUE: &str = "critique-0123456789abcdef";
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let areas = [
            rigger::driver::replay::SPAWN_SCRATCH_SUBDIR,
            rigger::liveness::MARKER_SUBDIR,
            claude_code::AGENT_STREAM_SUBDIR,
        ];
        for area in areas {
            for run in ["run-1", CRITIQUE] {
                let dir = base.join(area).join(run);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("residue.bin"), [0u8; 32]).unwrap();
            }
        }

        reclaim_run_scratch(base.to_str().unwrap());

        for area in areas {
            let area_dir = base.join(area);
            assert_eq!(
                (
                    area_dir.join("run-1").exists(),
                    area_dir.join(CRITIQUE).join("residue.bin").exists()
                ),
                (false, true),
                "{area}: the run's entry is reclaimed and the critique's is left to its own next call"
            );
        }
    }

    #[test]
    fn reclaim_run_scratch_spares_the_shared_build_cache_while_a_build_holds_its_guard() {
        // spec 77 criterion 5 / Global Constraint 3: this run-teardown fires automatically
        // and unconditionally at every qualifying terminal state, with no operator action -
        // so it must route the shared `cargo-target` reap through the SAME guarded
        // primitive `rigger reset --build-cache` uses, never a second, unguarded
        // `remove_dir_all` that could corrupt a rigger-launched build still mid-flight.
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let cache = base.join("cargo-target");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("residue.bin"), [0u8; 32]).unwrap();
        let agent_scratch = base.join("agent-scratch");
        std::fs::create_dir_all(&agent_scratch).unwrap();

        let guard_path = rigger::worktree::shared_build_cache_guard_path(base.to_str().unwrap());
        let held = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&guard_path)
            .expect("open guard");
        held.lock_shared()
            .expect("simulate a build's own shared hold");

        reclaim_run_scratch(base.to_str().unwrap());

        assert!(
            cache.exists() && cache.join("residue.bin").exists(),
            "a live build's shared cache must survive a run teardown that races it"
        );
        assert!(
            !agent_scratch.exists(),
            "contention on the shared cache alone must never abort the REST of the teardown"
        );
    }

    // --- Spec 105, LIVENESS: the supervisor beat ---

    /// Mint `run` on `run_log`'s run stream.
    fn mint_run(run_log: &Store, run: &str) {
        run_log
            .append(
                conductor::STREAM,
                rigger::eventstore::ExpectedRevision::Any,
                &[crate::test_support::run_started(run, &[])],
            )
            .unwrap();
    }

    /// The stream of every supervisor beat `progress` holds, oldest first.
    fn beat_streams(progress: &Store) -> Vec<String> {
        let everything = rigger::eventstore::Filter {
            stream_prefix: None,
        };
        progress
            .read_all(0, Direction::Forward, &everything)
            .unwrap()
            .into_iter()
            .filter(|event| event.type_ == rigger::progress::TYPE_SUPERVISOR_BEAT)
            .map(|event| event.stream)
            .collect()
    }

    /// Each beat re-reads the current run: it lands on the run current at that beat, again on a
    /// run that stands, and nowhere when no run has started. A row mints its run, then beats once;
    /// its list is every beat on record after that.
    #[test]
    fn a_beat_lands_on_the_run_current_at_that_beat() {
        let run_log = Store::open(":memory:").unwrap();
        let progress = Store::open(":memory:").unwrap();
        let (first, newer) = ("progress/run-a", "progress/run-b");
        for (case, minted, streams) in [
            ("no run yet", None, vec![]),
            ("a first run", Some("run-a"), vec![first]),
            ("the same run again", None, vec![first, first]),
            ("a newer run", Some("run-b"), vec![first, first, newer]),
        ] {
            if let Some(run) = minted {
                mint_run(&run_log, run);
            }
            beat(&run_log, &progress);
            assert_eq!(beat_streams(&progress), streams, "{case}");
        }
    }

    /// A run log that cannot be read names no run to beat on: the beat writes nothing and the
    /// supervisor stands.
    #[test]
    fn a_failed_read_of_the_current_run_writes_no_beat() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("events.db");
        let run_log = Store::open(db.to_str().unwrap()).unwrap();
        mint_run(&run_log, "run-a");
        crate::test_support::drop_the_log(&db);
        let progress = Store::open(":memory:").unwrap();
        beat(&run_log, &progress);
        assert_eq!(beat_streams(&progress), Vec::<String>::new());
    }

    /// A beat whose write the progress store refuses is ignored: the first tick meets another
    /// writer's lock past its busy timeout and fails, the thread stands, and the next tick lands
    /// the one beat on record. The interval outlasts what remains of the lock, and the driven work
    /// returns on that beat, so no third tick comes.
    #[test]
    fn a_failed_beat_write_is_ignored_and_the_next_tick_lands_its_beat() {
        use crate::test_support::{wait_until_for, with_graph_locked_for};

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("progress.db");
        let progress = Store::open(db.to_str().unwrap()).unwrap();
        let run_log = Store::open(":memory:").unwrap();
        mint_run(&run_log, "run-a");
        let landed = with_graph_locked_for(&db, || {
            beating(
                &run_log,
                &progress,
                std::time::Duration::from_secs(3),
                || wait_until_for(800, || !beat_streams(&progress).is_empty()),
            )
        });
        assert!(landed, "the tick after the refused one lands its beat");
        assert_eq!(beat_streams(&progress), vec!["progress/run-a"]);
    }

    /// spec 105, RESUME BY SESSION: a start's reconciliation reaps the dir of each open launch that
    /// names one, under the project's scratch root and while that launch still stands open, so a
    /// crash ahead of the close re-reaps at the next start, then closes every open launch
    /// `interrupted` with no class. A project with no scratch root (a repo-less run) has no root to
    /// authorize a reap against, and a launch naming no dir has nothing to reap, so neither reaches
    /// the reaper.
    #[test]
    fn a_reconciliation_reaps_each_named_dir_under_the_scratch_root_ahead_of_its_close() {
        use rigger::progress::{SpawnLaunched, ENDED_INTERRUPTED};
        use std::cell::RefCell;
        const ROOT: &str = "/scratch";
        const DIR: &str = "/scratch/agent-scratch/run-a/u1";
        let launches = [
            ("run-a", "u1/implementer#0", DIR),
            ("run-b", "u2/implementer#0", ""),
        ];
        for (name, scratch, reaped) in [
            (
                "a scratch root",
                Some(ROOT),
                vec![(DIR.to_string(), ROOT.to_string(), true)],
            ),
            ("no scratch root", None, Vec::new()),
        ] {
            let progress = Store::open(":memory:").unwrap();
            let opened: Vec<SpawnLaunched> = launches
                .iter()
                .map(|&(run, spawn, dir)| {
                    let open = SpawnLaunched {
                        spawn: spawn.into(),
                        launch: 0,
                        session_id: format!("s-{run}"),
                        started: 1,
                        dir: dir.into(),
                        ..SpawnLaunched::default()
                    };
                    rigger::progress_store::record_launch(&progress, run, &open).unwrap();
                    open
                })
                .collect();
            // The fake reaper records each call with whether the launch naming its dir still
            // stands open in the store as it is called.
            let reaps = RefCell::new(Vec::new());
            let reap = |dir: &Path, root: &Path| {
                let every_run = Filter {
                    stream_prefix: Some(progress::STREAM.to_string()),
                };
                let events = progress
                    .read_all(0, Direction::Forward, &every_run)
                    .unwrap();
                let open = progress::open_launches(&events)
                    .iter()
                    .any(|(_, launch)| Path::new(&launch.dir) == dir);
                reaps.borrow_mut().push((
                    dir.display().to_string(),
                    root.display().to_string(),
                    open,
                ));
            };

            let reconciled =
                reconcile_open_launches(&progress, scratch, &reap).map_err(|e| e.to_string());

            let records = |run: &str| -> Vec<SpawnLaunched> {
                progress::read_run(&progress, run)
                    .unwrap()
                    .iter()
                    .map(|e| serde_json::from_slice(&e.data).unwrap())
                    .collect()
            };
            let ran = |open: &SpawnLaunched| {
                let closed = SpawnLaunched::closed(
                    open.spawn.clone(),
                    0,
                    open.session_id.clone(),
                    ENDED_INTERRUPTED,
                    "",
                );
                vec![open.clone(), closed]
            };
            assert_eq!(
                (
                    reconciled,
                    reaps.into_inner(),
                    records("run-a"),
                    records("run-b")
                ),
                (Ok(()), reaped, ran(&opened[0]), ran(&opened[1])),
                "{name}: each named dir is reaped while its launch stands open, then every launch \
                 closes interrupted"
            );
        }
    }

    /// EACH CLOSE IS WHOSE THE LAUNCH IT CLOSES IS (spec 215): a start that closes the launches two
    /// runs and a critique left open closes each as whose its open record says it is, and one whose
    /// record says nobody as the starter's.
    #[test]
    fn a_reconciliation_closes_each_launch_as_whose_its_open_record_says() {
        use rigger::progress::SpawnLaunched;
        use rigger::run::stamp::STAMPS;
        let backend = Store::open(":memory:").unwrap();
        let by =
            |clone: &str, name: &str| Some(Stamp::of_clone(clone, "host", Some(name.to_string())));
        let over = |stamp| Namespaced::new(&backend, "p").stamped(stamp);
        // (the run, who launched it, whose its close is)
        let rows = [
            ("critique-1", by("/work/b", "team"), ["/work/b", "team"]),
            ("run-a", by("/work/a", "engine"), ["/work/a", "engine"]),
            ("run-b", by("/work/a", "max"), ["/work/a", "max"]),
            ("run-old", None, ["/work/a", "console"]),
        ];
        for (run, launcher, _) in rows.clone() {
            let open = SpawnLaunched {
                spawn: "u/implementer#0".into(),
                ..SpawnLaunched::default()
            };
            rigger::progress_store::record_launch(&over(launcher), run, &open).unwrap();
        }

        let progress = over(by("/work/a", "console"));
        reconcile_open_launches(&progress, None, &|_, _| {}).unwrap();

        for (run, _, [clone, name]) in rows {
            let close = progress::read_run(&progress, run).unwrap().pop().unwrap();
            let launch: SpawnLaunched = close.decode().unwrap();
            assert_eq!(launch.ended.as_deref(), Some(progress::ENDED_INTERRUPTED));
            let says = STAMPS.map(|(key, _)| close.meta.get(key).map(String::as_str));
            assert_eq!(says, [run, clone, "host", name].map(Some), "{run}");
        }
    }

    /// WHOSE A SCRATCH ROOT IS (spec 215): given what a root's claim says, when this clone claims it, then
    /// it is refused only where the claim names another clone that may stand, and is this clone's
    /// after, or stands as it was where it is refused; a project with no scratch root claims none.
    #[test]
    fn a_scratch_root_is_claimed_unless_another_clone_that_may_stand_claimed_it() {
        let [here, other] = [(); 2].map(|()| tempfile::tempdir().unwrap());
        let path = |dir: &Path| canonical_or_spelled(dir).to_string_lossy().into_owned();
        let host = rigger_os::host::host_name();
        let renamed = format!("was-{host}");
        let claim = |clone: &str, on: &str| serde_json::to_string(&(clone, on)).unwrap();
        let gone = path(&other.path().join("gone"));
        let ours = claim(&path(here.path()), &host);
        let rows = [
            ("nobody's", None, true),
            ("this clone's", Some(ours.clone()), true),
            (
                "this clone's under the machine's old name",
                Some(claim(&path(here.path()), &renamed)),
                true,
            ),
            (
                "another clone's that stands",
                Some(claim(&path(other.path()), &host)),
                false,
            ),
            (
                "a clone's that is gone from this machine",
                Some(claim(&gone, &host)),
                true,
            ),
            (
                "a clone's on another machine",
                Some(claim(&gone, &renamed)),
                false,
            ),
            ("cut short", Some(ours[..ours.len() - 1].to_string()), true),
        ];
        for (case, claimed, taken) in rows {
            let root = tempfile::tempdir().unwrap();
            let file = root.path().join(SCRATCH_CLAIM);
            if let Some(claimed) = &claimed {
                std::fs::write(&file, claimed).unwrap();
            }
            let scratch = root.path().to_str();
            let answer = claim_scratch_root(here.path(), scratch, "rigger run");
            assert_eq!(answer.is_ok(), taken, "{case}: {answer:?}");
            let left = if taken { Some(ours.clone()) } else { claimed };
            assert_eq!(std::fs::read_to_string(&file).ok(), left, "{case}");
        }
        claim_scratch_root(here.path(), None, "rigger run").unwrap();
    }

    /// Each reader handed the item `item-x` names `item-x`: `anchor_run_branch` puts `item-x` in
    /// its `item_tree_name` tree under the scratch root it is handed and answers that tree, the
    /// desk's branch as before and no `rigger-run` branch made; and an adoption handed a tree on a
    /// `rigger-run` branch refuses, naming that tree, what git's status there reads and the item
    /// `"item-x"`, and leaves the tree where it was.
    #[test]
    fn the_readers_name_the_branch_they_are_handed() {
        type Reader = fn(&str, &str, &str) -> Result<String, Box<dyn std::error::Error>>;
        let anchor: Reader = |repo, item, scratch| {
            anchor_run_branch(repo, item, "rigger run", "HEAD", false, scratch)
                .map(|(tree, _)| tree)
        };
        let adopt: Reader = |tree, item, _| {
            let dir = Path::new(tree);
            refuse_an_adoption_it_cannot_make(
                &AdoptionSite {
                    repo: tree,
                    run_branch: item,
                    loc: &StoreLocation::at(dir.join(".rigger")),
                    selection: &StoreSelection::Sqlite,
                    site: &Site::of(dir),
                },
                &[],
                false,
                "run-1",
                "rigger run",
            )
            .map(|()| String::new())
        };
        for (reader, checkout, read, want) in [
            (
                "anchor_run_branch",
                None,
                anchor,
                (Ok("{own}"), Some("item-x"), false),
            ),
            (
                "refuse_an_adoption_it_cannot_make",
                Some(RUN_BRANCH),
                adopt,
                (
                    Err(
                        "rigger run: --adopt run-1: the item's tree {desk} whose git status reads \
                         \"On branch rigger-run\", not the item \"item-x\", so it refuses and \
                         changed nothing; switch that tree back to the item (`git -C {desk} \
                         switch item-x`) and start it again",
                    ),
                    None,
                    true,
                ),
            ),
        ] {
            let dir = crate::test_support::temp_git_project_with_commit();
            let repo = dir.path().to_str().unwrap();
            let scratch = tempfile::tempdir().unwrap();
            let own = crate::test_support::item_tree(dir.path(), scratch.path(), "item-x");
            let own = own.to_str().unwrap();
            let scratch = scratch.path().to_str().unwrap();
            if let Some(branch) = checkout {
                crate::test_support::git_ok(dir.path(), &["checkout", "-q", "-b", branch]);
            }
            let before = rigger::worktree::current_branch(repo).unwrap();
            let got = read(repo, "item-x", scratch).map_err(|e| e.to_string());
            let (result, in_its_tree, run_branch_made) = want;
            let spelled = |line: &str| line.replace("{own}", own).replace("{desk}", repo);
            assert_eq!(
                (
                    got,
                    rigger::worktree::current_branch(repo).unwrap(),
                    rigger::worktree::current_branch(own).ok().flatten(),
                    rigger::worktree::branch_exists(repo, RUN_BRANCH)
                ),
                (
                    result.map(spelled).map_err(spelled),
                    before,
                    in_its_tree.map(str::to_string),
                    run_branch_made
                ),
                "{reader}: handed item-x, it names item-x, the desk's branch as before"
            );
        }
    }

    /// The run-start sweeps, in the order `run_cli` runs them, keep a unit tree git marks
    /// `prunable` while its dir is still there (its link lost, or a remove git did not finish):
    /// its files and its registration survive, while a merged tree beside it is still swept.
    #[test]
    fn the_run_start_sweeps_keep_a_tree_git_marks_prunable_with_its_dir_there() {
        use crate::test_support::{git_ok, git_out, init_repo, write_file};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        init_repo(&root);
        git_ok(&root, &["checkout", "-q", "-b", RUN_BRANCH]);
        let repo = root.to_str().unwrap();
        let tree = |slug: &str| {
            let dir = root.join(format!("rigger-wt-{slug}"));
            rigger::worktree::Worktree::create(
                repo,
                dir.to_str().unwrap(),
                &format!("rigger/u/{slug}"),
                "",
            )
            .unwrap();
            write_file(&dir.join("work.txt"), b"work\n");
            dir
        };
        let merged = tree("merged");
        let prunable = tree("lost-link");
        std::fs::remove_file(prunable.join(".git")).unwrap();
        let store = Store::open(":memory:").unwrap();
        let workflow = config::Workflow::default();
        let clone = Stamp::of_clone(repo, "host", None);
        sweep_terminal_at_start(repo, RUN_BRANCH, repo, &[&workflow], &store, &clone);
        reclaim_orphans_at_start(repo, repo, &[&workflow], &store, &clone, &Ok, &mut |_| {});
        let listed = git_out(&root, &["worktree", "list", "--porcelain"]);
        let registered = |dir: &std::path::Path| {
            listed
                .lines()
                .any(|line| line == format!("worktree {}", dir.display()))
        };
        assert_eq!(
            (
                merged.exists(),
                prunable.join("work.txt").exists(),
                registered(&prunable)
            ),
            (false, true, true),
            "the merged tree is swept; the prunable tree's work and registration survive:\n{listed}"
        );
    }

    /// A LEFTOVER REVIEW TREE GOES AT THE START though the record cannot be read (spec 312): no
    /// review is in flight then, whatever the record holds, so its tree, whose branch carries a
    /// commit, goes with that branch, and the process working in it ends; a unit's merged tree waits
    /// for a start that can read which units are live.
    #[cfg(unix)]
    #[test]
    fn a_start_removes_a_review_tree_and_its_branch_though_the_record_cannot_be_read() {
        use crate::test_support::{
            git_answer, git_ok, git_ok_with_identity, init_repo, sleeper_in, wait_until,
            OwnedChild, ReadsFailWhenArmed,
        };
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        init_repo(&root);
        git_ok(&root, &["checkout", "-q", "-b", RUN_BRANCH]);
        let repo = root.to_str().unwrap();
        let tree = |name: &str, branch: &str| {
            let dir = root.join(name);
            rigger::worktree::Worktree::create(repo, dir.to_str().unwrap(), branch, "").unwrap();
            dir
        };
        let review = tree("rigger-review-plan-0", "rigger/review/plan-0");
        let commit = [
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "a re-planner's commit",
        ];
        git_ok_with_identity(&review, &commit);
        let unit = tree("rigger-wt-merged", "rigger/u/merged");
        let mut child = OwnedChild::new(sleeper_in(&review));
        assert!(
            wait_until(|| rigger::holders::processes_holding(&review).contains(&child.id())),
            "the child works in the review tree"
        );
        let store = Store::open(":memory:").unwrap();
        let armed = std::sync::atomic::AtomicBool::new(true);
        let unreadable = ReadsFailWhenArmed {
            inner: &store,
            armed: &armed,
        };
        let workflow = config::Workflow::default();
        let clone = Stamp::of_clone(repo, "host", None);

        sweep_terminal_at_start(repo, RUN_BRANCH, repo, &[&workflow], &unreadable, &clone);

        let branch = [
            "rev-parse",
            "--verify",
            "-q",
            "refs/heads/rigger/review/plan-0",
        ];
        assert_eq!(
            (
                review.exists(),
                git_answer(&root, &branch),
                wait_until(|| child.child().try_wait().unwrap().is_some()),
                unit.exists(),
            ),
            (false, None, true, true),
            "(the review tree, its branch, its process ended, the unit's tree)"
        );
    }

    /// THE RUN-START SWEEPS SPARE THIS CLONE'S LIVE UNITS, whatever another clone has started since on
    /// the record they share: the merged, clean tree of a unit at work in this clone's own run stays
    /// and one whose name only the other clone's run has at work goes, while on a record from before
    /// the stamps the newest run's units are the live ones.
    #[test]
    fn the_run_start_sweeps_spare_the_live_units_of_this_clones_own_run() {
        use crate::test_support::{ev, init_repo, run_started};
        use rigger::eventstore::{EventStore, ExpectedRevision};
        let ours = Stamp::of_clone("/work/ours", "host", None);
        let theirs = Stamp::of_clone("/work/theirs", "host", None);
        let at_work = |run: &str, unit: &str| {
            let started = format!(r#"{{"id":"{unit}","branch":"rigger/u/{unit}"}}"#);
            [run_started(run, &[]), ev("UnitStarted", &started)]
        };
        let by = |clone: &Stamp, run: &str, unit: &str| {
            at_work(run, unit).map(|e| clone.of_run(run, &[]).mark(e))
        };
        // (the case, the record, the unit whose tree stays)
        let rows = [
            (
                "another clone's run started since",
                [by(&ours, "ours", "u1"), by(&theirs, "theirs", "u2")].concat(),
                "u1",
            ),
            (
                "a record from before the stamps",
                [at_work("r0", "u1"), at_work("r1", "u2")].concat(),
                "u2",
            ),
        ];
        for (case, record, stays) in rows {
            type Sweep<'a> = &'a dyn Fn(&str, &dyn EventStore);
            let sweeps: [(&str, Sweep); 2] = [
                ("the terminal sweep", &|repo, store| {
                    let workflow = config::Workflow::default();
                    sweep_terminal_at_start(repo, RUN_BRANCH, repo, &[&workflow], store, &ours)
                }),
                ("the orphan sweep", &|repo, store| {
                    let workflow = config::Workflow::default();
                    let say = &mut |_: &str| {};
                    reclaim_orphans_at_start(repo, repo, &[&workflow], store, &ours, &Ok, say)
                }),
            ];
            for (name, sweep) in sweeps {
                let tmp = tempfile::tempdir().unwrap();
                let root = tmp.path().canonicalize().unwrap();
                init_repo(&root);
                let repo = root.to_str().unwrap();
                crate::test_support::git_ok(&root, &["checkout", "-q", "-b", RUN_BRANCH]);
                let trees = ["u1", "u2"].map(|unit| {
                    let dir = root.join(format!("rigger-wt-{unit}"));
                    let branch = format!("rigger/u/{unit}");
                    let at = dir.to_str().unwrap();
                    rigger::worktree::Worktree::create(repo, at, &branch, "").unwrap();
                    (unit, dir)
                });
                let store = Store::open(":memory:").unwrap();
                store
                    .append(conductor::STREAM, ExpectedRevision::Any, &record)
                    .unwrap();

                sweep(repo, &store);

                let left: Vec<&str> = trees
                    .iter()
                    .filter(|(_, dir)| dir.exists())
                    .map(|(unit, _)| *unit)
                    .collect();
                assert_eq!(left, [stays], "{case}: {name}");
            }
        }
    }

    /// The run-start orphan sweep says every line it gives through the sink it is handed, in the
    /// order it gives them: the line keeping a tree git has on an item branch, then the count of
    /// what it reclaimed.
    #[test]
    fn reclaim_orphans_at_start_says_every_line_through_the_sink_it_is_handed() {
        use crate::test_support::{init_repo, kept_item_tree_line};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        init_repo(&root);
        let repo = root.to_str().unwrap();
        let item = root.join("rigger-wt-item-orphan");
        rigger::worktree::Worktree::create(repo, item.to_str().unwrap(), "rigger/item/x", "")
            .unwrap();
        std::fs::create_dir(root.join("rigger-wt-dead")).unwrap();
        let store = Store::open(":memory:").unwrap();
        let mut lines = Vec::new();
        reclaim_orphans_at_start(
            repo,
            repo,
            &[&config::Workflow::default()],
            &store,
            &Stamp::of_clone(repo, "host", None),
            &Ok,
            &mut |line| lines.push(line.to_string()),
        );
        assert_eq!(
            lines,
            [
                kept_item_tree_line(&item),
                format!("rigger run: reclaimed 1 orphaned scratch entry under {repo}")
            ]
        );
    }

    /// THE ORPHAN SWEEP JUDGES EVERY UNHELD UNIT BRANCH ON ITS RUN'S ITEM (spec 166). After the
    /// removal and its summary line the run-start orphan sweep judges each unit branch no tree
    /// git lists has checked out, reading the log's lifecycle once, before the first: a branch
    /// the workflow declares and one the current run's units started stay, unsaid; one no unit
    /// start records and one started before any run stay, named. Each other is judged on the
    /// item its run's spec names, by THE ARMS: one whose item holds its tip is deleted, under
    /// any spec; one of this run's item that the item lacks is kept; one of another item goes to
    /// that item's last run, read once over the log and the episodes moved beside it. There an
    /// item that exists must read landed, on the base its last run recorded or by a landing
    /// recorded by hand in any clone, and a gone item's last run must read done, base or none, for
    /// the branch to be deleted, its line naming the restore; every other answer, an archive that is unreadable or another log's among them, keeps it, named. Two
    /// branches going to a last run are each judged, in name order whichever started first,
    /// on that one read of each kind and, where they are of one item, on one judging of it, whatever
    /// its base takes meanwhile. A deletion git refuses keeps the branch, a branch
    /// another tree holds is not judged, a repository with no unheld unit branch is read no
    /// further than `read_own_run` reads it, and a directory holding no repository says the one
    /// line that nothing was judged. Another clone's runs on the record say nothing of this one's
    /// branches: not which run started a branch, nor whether its item's last run is done.
    #[test]
    fn the_orphan_sweep_reaps_a_dead_runs_unit_branch_with_its_stranded_tree() {
        use crate::test_support::{
            archive_not_the_logs, git_ok, git_ok_long_ago, git_out, init_repo, kept_branch_line,
            landed_by_hand, no_commit_is_the_item, run_git, seed_another_history,
            unreadable_archive, write_file, CountedRead, ReadCountingStore, GONE_AND_NOT_DONE,
            NOT_A_DATABASE, NOT_A_DATABASE_BYTES, NO_UNIT_START_RECORDS_IT,
        };
        use rigger::eventstore::{Direction, EventStore, ExpectedRevision};
        /// The base every run but one whose corner is a missing base records.
        const BASE: &str = "main";
        /// The item the fixture's main checkout is on: the one `specs/1-old.md` names.
        const ITEM: &str = "rigger/item/1-old";
        const OLD: &str = "specs/1-old.md";
        const NEW: &str = "specs/2-new.md";
        /// A spec whose item `rigger/item/3-gone` the fixture never makes.
        const GONE: &str = "specs/3-gone.md";
        /// One event of a row's log.
        #[derive(Clone, Copy)]
        enum Ev {
            /// The `RunStarted` of the run, on the spec (empty for none), recording the base
            /// (empty for none).
            Run(&'static str, &'static str, &'static str),
            /// The `UnitStarted` of the unit, recording its branch `rigger/u/<unit>`.
            Started(&'static str),
            Integrated(&'static str),
            Escalated(&'static str),
            /// The `DagRecorded` owing the units.
            Owes(&'static [&'static str]),
            /// The landing of the run on [`BASE`], recorded by hand.
            LandedByHand(&'static str),
            /// The event as the run named recorded it in this clone.
            Ours(&'static str, &'static Ev),
            /// The event as the run `theirs` of another clone on the record recorded it.
            Theirs(&'static Ev),
        }
        /// This clone, and another sharing its record.
        fn clones() -> [Stamp; 2] {
            ["/work/ours", "/work/theirs"].map(|clone| Stamp::of_clone(clone, "host", None))
        }
        impl Ev {
            fn event(self) -> Event {
                let of = |type_: &str, body: String| Event::new(type_, body.into_bytes());
                match self {
                    Ev::Run(run, spec, base) => runscope::RunStarted {
                        run: run.to_string(),
                        spec: spec.to_string(),
                        base: base.to_string(),
                        ..Default::default()
                    }
                    .to_event()
                    .unwrap(),
                    Ev::Started(unit) => of(
                        ledger::TYPE_UNIT_STARTED,
                        format!(r#"{{"id":"{unit}","branch":"rigger/u/{unit}"}}"#),
                    ),
                    Ev::Integrated(unit) => of(
                        ledger::TYPE_UNIT_INTEGRATED,
                        format!(r#"{{"id":"{unit}","commit":"abc"}}"#),
                    ),
                    Ev::Escalated(unit) => {
                        of(ledger::TYPE_UNIT_ESCALATED, format!(r#"{{"id":"{unit}"}}"#))
                    }
                    Ev::Owes(units) => of(
                        ledger::TYPE_DAG_RECORDED,
                        serde_json::to_string(&ledger::DagRecorded {
                            units: units.iter().map(|unit| unit.to_string()).collect(),
                            ..Default::default()
                        })
                        .unwrap(),
                    ),
                    Ev::LandedByHand(run) => landed_by_hand(run, BASE),
                    Ev::Ours(run, ev) => clones()[0].of_run(run, &[]).mark(ev.event()),
                    Ev::Theirs(ev) => clones()[1].of_run("theirs", &[]).mark(ev.event()),
                }
            }
        }
        const OLD_RUN: Ev = Ev::Run("r0", OLD, BASE);
        const NEW_RUN: Ev = Ev::Run("r1", NEW, BASE);
        const SAME_SPEC_RUN: Ev = Ev::Run("r1", OLD, BASE);
        const GONE_RUN: Ev = Ev::Run("r0", GONE, BASE);
        const START: Ev = Ev::Started("u1");
        const LANDED: Ev = Ev::Integrated("u1");
        #[derive(Clone, Copy)]
        enum Tree {
            /// A unit tree git lists, on the unit's branch, which holds a commit of its own.
            Listed,
            /// A bare `rigger-wt-` dir git never listed, the branch standing apart at the
            /// item's tip.
            Bare,
            /// A listed tree whose branch a second tree outside the sweep also has checked out.
            AlsoElsewhere,
            /// A repository with no unit tree and no unit branch.
            NoBranch,
            /// A directory holding no repository.
            NoRepository,
        }
        /// What stands at `episodes.db` beside the log.
        #[derive(Clone, Copy)]
        enum Archive {
            Absent,
            /// The episodes `Store::archive_episodes` moves from below the current run's start.
            Moved,
            /// A file that is no database.
            NotADatabase,
            /// The archive of another log.
            AnotherLogs,
        }
        /// What the sweep says after its summary line.
        #[derive(Clone, Copy)]
        enum Said {
            Nothing,
            /// The whole line keeping the branch, for this reason.
            Kept(&'static str),
            /// The whole line deleting the branch: these words after its name.
            Deleted(&'static str),
            /// The one line that no unit branch was judged, in git's words.
            NotJudged,
        }
        /// A store read the sweep makes beyond `read_own_run`'s.
        #[derive(Clone, Copy)]
        enum Read {
            /// Every run's lifecycle events, by type.
            Lifecycle,
            /// Every run's events but perception.
            History,
        }
        const LIFECYCLE: &[Read] = &[Read::Lifecycle];
        const HISTORY: &[Read] = &[Read::Lifecycle, Read::History];
        struct Row {
            name: &'static str,
            events: &'static [Ev],
            tree: Tree,
            /// The item is fast-forwarded to the unit branch before the sweep.
            integrated: bool,
            /// The item gained, long ago, a commit its base lacks.
            off_base: bool,
            declared: bool,
            archive: Archive,
            /// A `refs/heads/rigger/u/u1.lock` file stands beside the branch.
            ref_locked: bool,
            /// A second unit branch no tree has checked out, [`BESIDE`], stands on a commit of
            /// its own the item lacks: why the sweep keeps it, said before `rigger/u/u1`'s
            /// line, its `{tip}` that commit.
            beside: Option<&'static str>,
            /// The base takes the item as soon as the sweep has said the first branch's line: one start
            /// judges an item once.
            taken_since: bool,
            /// `{tip}` is the branch's tip, `{off_base}` why an item off [`BASE`] is kept,
            /// `{unreadable}` the error of an archive that is no
            /// database, `{another_logs}` the words for another log's, `{refused}` git's words and `{restore}` [`RESTORE`].
            said: Said,
            /// The reads made beyond `read_own_run`'s, in order.
            reads: &'static [Read],
        }
        /// An unlanded branch in a listed tree, of which nothing is said and nothing read.
        const ROW: Row = Row {
            name: "",
            events: &[],
            tree: Tree::Listed,
            integrated: false,
            off_base: false,
            declared: false,
            archive: Archive::Absent,
            ref_locked: false,
            beside: None,
            taken_since: false,
            said: Said::Nothing,
            reads: &[],
        };
        /// The second unit branch of a row that has one: it sorts before `rigger/u/u1`.
        const BESIDE: &str = "rigger/u/u0";
        const HELD: &str = "of earlier run r0, whose tip {tip} its item rigger/item/1-old holds";
        const NOT_DONE: &str = "its item rigger/item/1-old lacks its tip {tip}, and run r0 is not \
                                done; `git branch -D rigger/u/u1` deletes it";
        const OFF_BASE: &str = "its item rigger/item/1-old lacks its tip {tip}, and {off_base}; \
                                `git branch -D rigger/u/u1` deletes it";
        const GONE_AND_DONE: &str = "of earlier run r0: its item rigger/item/3-gone is gone and \
                                     its last run reads done{restore}";
        const ABANDONED: &str = "of abandoned run r0: its item rigger/item/1-old lacks its tip \
                                 and its last run reads landed{restore}";
        const RESTORE: &str = "; its tip was {tip}: `git branch <name> {tip}` restores it until \
                               git prunes that commit, and a name outside `rigger/u/` keeps the \
                               next start from deleting it again";
        let rows = [
            Row {
                name: "an earlier run's branch its item holds, under another spec",
                events: &[OLD_RUN, START, NEW_RUN],
                integrated: true,
                said: Said::Deleted(HELD),
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name: "an earlier run's branch its item holds, under this run's spec",
                events: &[OLD_RUN, START, SAME_SPEC_RUN],
                integrated: true,
                said: Said::Deleted(HELD),
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name: "a bare dir's branch, at the item's tip",
                events: &[OLD_RUN, START, NEW_RUN],
                tree: Tree::Bare,
                said: Said::Deleted(HELD),
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name: "the unlanded branch of this run's item",
                events: &[OLD_RUN, START, SAME_SPEC_RUN],
                said: Said::Kept(
                    "its item rigger/item/1-old is this run's and lacks its tip {tip}",
                ),
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name: "another spec's unlanded branch whose item's last run is not done",
                events: &[OLD_RUN, START, NEW_RUN],
                said: Said::Kept(NOT_DONE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "the same with a later done run of that spec, on whose base its item sits",
                events: &[
                    OLD_RUN,
                    START,
                    Ev::Run("r0-again", OLD, BASE),
                    Ev::Started("u2"),
                    Ev::Integrated("u2"),
                    NEW_RUN,
                ],
                said: Said::Deleted(ABANDONED),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "the same, its item off that base",
                events: &[
                    OLD_RUN,
                    START,
                    Ev::Run("r0-again", OLD, BASE),
                    Ev::Started("u2"),
                    Ev::Integrated("u2"),
                    NEW_RUN,
                ],
                off_base: true,
                said: Said::Kept(OFF_BASE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name:
                    "two unlanded branches of an item off its base, which takes the item once the \
                       first is judged",
                events: &[
                    OLD_RUN,
                    START,
                    Ev::Started("u0"),
                    Ev::Run("r0-again", OLD, BASE),
                    Ev::Started("u2"),
                    Ev::Integrated("u2"),
                    NEW_RUN,
                ],
                off_base: true,
                beside: Some(
                    "its item rigger/item/1-old lacks its tip {tip}, and {off_base}; `git branch \
                     -D rigger/u/u0` deletes it",
                ),
                taken_since: true,
                said: Said::Kept(OFF_BASE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "the same, that run's landing recorded by hand from another clone",
                events: &[
                    OLD_RUN,
                    START,
                    Ev::Run("r0-again", OLD, BASE),
                    Ev::Started("u2"),
                    Ev::Integrated("u2"),
                    NEW_RUN,
                    Ev::Theirs(&Ev::LandedByHand("r0-again")),
                ],
                off_base: true,
                said: Said::Deleted(ABANDONED),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "two unlanded branches of another spec's run that is not done, the first by \
                       name started second",
                events: &[OLD_RUN, START, Ev::Started("u0"), NEW_RUN],
                beside: Some(
                    "its item rigger/item/1-old lacks its tip {tip}, and run r0 is not done; \
                     `git branch -D rigger/u/u0` deletes it",
                ),
                said: Said::Kept(NOT_DONE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "a branch whose item is gone and whose last run is done",
                events: &[GONE_RUN, START, LANDED, NEW_RUN],
                said: Said::Deleted(GONE_AND_DONE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "a branch whose gone item's last run is done and recorded no base",
                events: &[Ev::Run("r0", GONE, ""), START, LANDED, NEW_RUN],
                said: Said::Deleted(GONE_AND_DONE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "a branch whose item is gone and whose last run is not done",
                events: &[GONE_RUN, START, NEW_RUN],
                said: Said::Kept(GONE_AND_NOT_DONE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "a branch of an earlier run naming no spec, whose item is gone",
                events: &[Ev::Run("r0", "", BASE), START, NEW_RUN],
                said: Said::Kept(
                    "its item rigger/item/-no-spec is gone, and run r0 is not done; `git branch \
                     -D rigger/u/u1` deletes it",
                ),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "another spec's unlanded branch while this run names no spec",
                events: &[OLD_RUN, START, Ev::Run("r1", "", BASE)],
                said: Said::Kept(NOT_DONE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "a branch whose existing item's last run recorded no base",
                events: &[Ev::Run("r0", OLD, ""), START, NEW_RUN],
                said: Said::Kept(
                    "its item rigger/item/1-old lacks its tip {tip}, and run r0 recorded no \
                     base; `git branch -D rigger/u/u1` deletes it",
                ),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "a branch of an earlier run owing a unit it never started, its DagRecorded \
                       moved to the archive",
                events: &[OLD_RUN, Ev::Owes(&["u1", "u9"]), START, LANDED, NEW_RUN],
                archive: Archive::Moved,
                said: Said::Kept(NOT_DONE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "a branch reaching the last run's read beside an archive that is no database",
                events: &[OLD_RUN, START, NEW_RUN],
                archive: Archive::NotADatabase,
                said: Said::Kept(
                    "the last run of its item rigger/item/1-old could not be read: {unreadable}",
                ),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "a branch reaching the last run's read beside another log's archive",
                events: &[OLD_RUN, START, NEW_RUN],
                archive: Archive::AnotherLogs,
                said: Said::Kept(
                    "the last run of its item rigger/item/1-old could not be read: {another_logs}",
                ),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "a branch no unit start records",
                events: &[NEW_RUN],
                integrated: true,
                said: Said::Kept(NO_UNIT_START_RECORDS_IT),
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name: "a branch started before any run",
                events: &[START, NEW_RUN],
                integrated: true,
                said: Said::Kept("the run log does not say which run started it"),
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name: "the current run's escalated unit's branch",
                events: &[OLD_RUN, NEW_RUN, START, Ev::Escalated("u1")],
                integrated: true,
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name: "a branch the workflow declares",
                events: &[OLD_RUN, START, NEW_RUN],
                declared: true,
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name:
                    "a branch of this clone's own run, another clone's done since with a unit of \
                       the same name",
                events: &[
                    Ev::Ours("r1", &NEW_RUN),
                    Ev::Ours("r1", &START),
                    Ev::Ours("r1", &Ev::Escalated("u1")),
                    Ev::Theirs(&Ev::Run("theirs", GONE, BASE)),
                    Ev::Theirs(&START),
                    Ev::Theirs(&LANDED),
                ],
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name: "an earlier run's branch, another clone's later run of that spec done",
                events: &[
                    Ev::Ours("r0", &OLD_RUN),
                    Ev::Ours("r0", &START),
                    Ev::Theirs(&Ev::Run("theirs", OLD, BASE)),
                    Ev::Theirs(&Ev::Started("u2")),
                    Ev::Theirs(&Ev::Integrated("u2")),
                    Ev::Ours("r1", &NEW_RUN),
                ],
                said: Said::Kept(NOT_DONE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name:
                    "an earlier run's branch, done among another clone's unfinished run's records",
                events: &[
                    Ev::Ours("r0", &GONE_RUN),
                    Ev::Theirs(&Ev::Run("theirs", OLD, BASE)),
                    Ev::Ours("r0", &START),
                    Ev::Theirs(&START),
                    Ev::Ours("r0", &LANDED),
                    Ev::Ours("r1", &NEW_RUN),
                ],
                said: Said::Deleted(GONE_AND_DONE),
                reads: HISTORY,
                ..ROW
            },
            Row {
                name: "a branch only another clone's unit of the same name is recorded for",
                events: &[
                    Ev::Theirs(&Ev::Run("theirs", GONE, BASE)),
                    Ev::Theirs(&START),
                    Ev::Theirs(&LANDED),
                    Ev::Ours("r1", &NEW_RUN),
                ],
                said: Said::Kept(NO_UNIT_START_RECORDS_IT),
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name: "a branch another tree still has checked out",
                events: &[OLD_RUN, START, NEW_RUN],
                tree: Tree::AlsoElsewhere,
                ..ROW
            },
            Row {
                name: "a landed branch beside a refs/heads/rigger/u/u1.lock file",
                events: &[OLD_RUN, START, NEW_RUN],
                integrated: true,
                ref_locked: true,
                said: Said::Kept("deleting it failed: {refused}"),
                reads: LIFECYCLE,
                ..ROW
            },
            Row {
                name: "a repository with no unit branch",
                events: &[OLD_RUN, NEW_RUN],
                tree: Tree::NoBranch,
                ..ROW
            },
            Row {
                name: "a directory holding no repository",
                events: &[NEW_RUN],
                tree: Tree::NoRepository,
                said: Said::NotJudged,
                ..ROW
            },
        ];
        for row in rows {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let repo = root.to_str().unwrap();
            let branch = "rigger/u/u1";
            let dir = root.join("rigger-wt-u1");
            if !matches!(row.tree, Tree::NoRepository) {
                init_repo(&root);
                git_ok(&root, &["branch", "-M", BASE]);
                git_ok_long_ago(&root, &["checkout", "-q", "-b", ITEM]);
            }
            if row.off_base {
                write_file(&root.join("off.txt"), b"off\n");
                git_ok(&root, &["add", "off.txt"]);
                git_ok_long_ago(&root, &["commit", "-q", "-m", "off"]);
            }
            match row.tree {
                Tree::Bare => {
                    git_ok(&root, &["branch", branch]);
                    std::fs::create_dir(&dir).unwrap();
                }
                Tree::Listed | Tree::AlsoElsewhere => {
                    rigger::worktree::Worktree::create(repo, dir.to_str().unwrap(), branch, "")
                        .unwrap();
                    write_file(&dir.join("work.txt"), b"work\n");
                    git_ok(&dir, &["add", "work.txt"]);
                    git_ok(&dir, &["commit", "-q", "-m", "work"]);
                }
                Tree::NoBranch | Tree::NoRepository => {}
            }
            if row.integrated {
                git_ok(&root, &["merge", "-q", "--ff-only", branch]);
            }
            if let Tree::AlsoElsewhere = row.tree {
                let elsewhere = root.join("elsewhere");
                git_ok(
                    &root,
                    &[
                        "worktree",
                        "add",
                        "-q",
                        "-f",
                        elsewhere.to_str().unwrap(),
                        branch,
                    ],
                );
            }
            let beside = row.beside.map(|why| {
                let tree = format!("{ITEM}^{{tree}}");
                let own = git_out(&root, &["commit-tree", "-m", "beside", "-p", ITEM, &tree]);
                git_ok(&root, &["branch", BESIDE, &own]);
                let why = why.replace("{off_base}", &no_commit_is_the_item(BASE));
                kept_branch_line(BESIDE, &why.replace("{tip}", &own))
            });
            let has_branch = !matches!(row.tree, Tree::NoBranch | Tree::NoRepository);
            let tip = if has_branch {
                git_out(&root, &["rev-parse", branch])
            } else {
                String::new()
            };
            // The log, a sqlite file read through its project's view as a run reads it, with
            // the archive's place beside it.
            let rigger_dir = tempfile::tempdir().unwrap();
            let log = rigger_dir.path().join("events.db");
            let archive = rigger_dir.path().join(rigger::retention::EPISODE_ARCHIVE);
            let backend = Store::open(log.to_str().unwrap()).unwrap();
            let store = Namespaced::new(&backend, "proj");
            let events: Vec<Event> = row.events.iter().map(|ev| ev.event()).collect();
            store
                .append(conductor::STREAM, ExpectedRevision::Any, &events)
                .unwrap();
            match row.archive {
                Archive::Absent => {}
                Archive::Moved => {
                    let logged = store
                        .read_stream(conductor::STREAM, 0, Direction::Forward)
                        .unwrap();
                    let cut = logged
                        .iter()
                        .rfind(|e| e.type_ == runscope::TYPE_RUN_STARTED)
                        .unwrap()
                        .position;
                    let moved = backend
                        .archive_episodes(
                            archive.to_str().unwrap(),
                            "proj",
                            conductor::STREAM,
                            &(0..cut).collect::<Vec<_>>(),
                        )
                        .unwrap();
                    assert_eq!(
                        (moved.moved, moved.due),
                        (1, 1),
                        "{}: the earlier run's DagRecorded moves to the archive",
                        row.name
                    );
                }
                Archive::NotADatabase => std::fs::write(&archive, NOT_A_DATABASE_BYTES).unwrap(),
                Archive::AnotherLogs => seed_another_history(
                    &Store::open(archive.to_str().unwrap()).unwrap(),
                    conductor::STREAM,
                ),
            }
            let mut workflow = config::Workflow::default();
            if row.declared {
                workflow
                    .stages
                    .insert("u1".to_string(), config::Stage::default());
            }
            let own_run_alone = ReadCountingStore::new(&store);
            runscope::read::read_own_run(&own_run_alone, conductor::STREAM, &clones()[0]).unwrap();
            if row.ref_locked {
                write_file(&root.join(".git/refs/heads/rigger/u/u1.lock"), b"");
            }

            let counted = ReadCountingStore::new(&store);
            let mut lines = Vec::new();
            reclaim_orphans_at_start(
                repo,
                repo,
                &[&workflow],
                &counted,
                &clones()[0],
                &|live| {
                    with_archived_episodes(log.to_str().unwrap(), &StoreSelection::Sqlite, live)
                },
                &mut |line| {
                    lines.push(line.to_string());
                    if row.taken_since && line.contains(BESIDE) {
                        git_ok(&root, &["branch", "-f", BASE, ITEM]);
                    }
                },
            );

            let [present, beside_present] = [branch, BESIDE].map(|branch| {
                run_git(&root, &["rev-parse", "--verify", "-q", branch])
                    .status
                    .success()
            });
            let refused = match row.tree {
                Tree::NoRepository => rigger::worktree::checked_out_branches(repo)
                    .unwrap_err()
                    .to_string(),
                _ if row.ref_locked => rigger::worktree::delete_branch_at(repo, branch, &tip)
                    .unwrap_err()
                    .to_string(),
                _ => String::new(),
            };
            let said = match row.said {
                Said::Nothing => None,
                Said::Kept(why) => Some(kept_branch_line(branch, why)),
                Said::Deleted(what) => Some(format!(
                    "rigger run: orphan sweep: deleted branch {branch} {what}"
                )),
                Said::NotJudged => Some(
                    "rigger run: orphan sweep: unit branches not judged: {refused}".to_string(),
                ),
            }
            .map(|line| {
                line.replace("{restore}", RESTORE)
                    .replace("{tip}", &tip)
                    .replace("{off_base}", &no_commit_is_the_item(BASE))
                    .replace(
                        "{unreadable}",
                        &unreadable_archive(archive.display(), NOT_A_DATABASE),
                    )
                    .replace("{another_logs}", &archive_not_the_logs(archive.display()))
                    .replace("{refused}", &refused)
            });
            let reclaimed = has_branch
                .then(|| format!("rigger run: reclaimed 1 orphaned scratch entry under {repo}"));
            let typed = |only: bool, types: &[&str]| CountedRead::Typed {
                stream: conductor::STREAM.to_string(),
                from: 0,
                only,
                types: types.iter().map(|t| t.to_string()).collect(),
                materialized: 0,
            };
            let beyond = row.reads.iter().map(|read| match read {
                Read::Lifecycle => typed(true, &runscope::read::ADOPTION_TYPES),
                Read::History => typed(false, &rigger::retention::PERCEPTION_TYPES),
            });
            let uncounted = |reads: Vec<CountedRead>| -> Vec<CountedRead> {
                reads.iter().map(CountedRead::uncounted).collect()
            };
            assert_eq!(
                (
                    dir.exists(),
                    present,
                    beside_present,
                    lines,
                    uncounted(counted.reads())
                ),
                (
                    false,
                    has_branch && !matches!(row.said, Said::Deleted(_)),
                    row.beside.is_some(),
                    reclaimed
                        .into_iter()
                        .chain(beside)
                        .chain(said)
                        .collect::<Vec<_>>(),
                    uncounted(own_run_alone.reads())
                        .into_iter()
                        .chain(beyond)
                        .collect::<Vec<_>>()
                ),
                "{}: (the stranded tree, the branch, the branch beside it, every line said, \
                 every read made)",
                row.name
            );
            if let Said::Deleted(_) = row.said {
                git_ok(&root, &["cat-file", "-e", &tip]);
                git_ok(&root, &["branch", branch, &tip]);
            }
        }
    }
}
