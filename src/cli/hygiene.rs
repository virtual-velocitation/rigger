use super::onto::{reset_onto, ONTO};
use super::{
    acquire_step_lock, archive_beside, archive_kept_out, canonical_or_spelled, clone_stamp,
    conductor, config_store, contextgraph, dir_size_bytes, fold_loss_clause,
    footprint_reclaim_lines, human_size, item_landed, joined_with_archive, judges_items_of, ledger,
    marker_root, migrate_identity_at, open_graph, open_sqlite_store, over_the_run_store_at,
    reclaim_dead_footprint, reclaim_shared_build_cache, registry_store_identity, relaunch,
    require_store_dir, runscope, stderr_line, store_fence, Archive, BuildCacheReclaim, Direction,
    Event, EventStore, ExpectedRevision, HeldLock, IfMoved, Path, PathBuf, Projector, PruneStats,
    RecordFold, Res, RunState, Site, StoreLocation, StoreSelection, RIGGER_DIR, STEP_BUSY_TOKEN,
};
use rigger::operator_lines::{self, ONTO_USAGE};
use rigger_os::host::clone_is_gone;
use runscope::{superseded_edge_boundary, superseded_graph_nodes};

/// `rigger reset` - the supported prunes, one flag per accumulation, and the move of the whole record
/// onto a server.
///
/// `--onto` moves the record (spec 217, [`reset_onto`]) and prunes nothing: it is given alone, so it
/// is handed off before any mode below is read. Each mode sheds a DIFFERENT pile, so they name
/// themselves explicitly and compose in one invocation.
///
///   - `--runs` (spec 21, unit 2) prunes the CONTEXT GRAPH. First, with no driver of this clone
///     alive, it closes the units of the clone's own run landed by hand and
///     deletes every item whose last run is done and landed ([`item_landed`]), with its clean,
///     unheld tree, naming each item it keeps and why (spec 163), and with no driver of any clone on
///     the record alive it moves the ended runs' episodes from the EVENT LOG to the archive beside
///     it (spec 143), naming each other clone it waits on (spec 224); the reap also judges each
///     `rigger-item-` directory under the scratch root that no item names, removing one at which
///     git lists no tree of this repository and that holds no `.git`, no file and no process,
///     and naming each other with what this repository's git reports there, leaving it for the
///     operator (spec 169): see [`reset_runs`]. Beside an archive that is not the log's, or that
///     cannot be opened, it moves nothing and says why, and the command ends as a failure once every
///     mode given has run (spec 315).
///   - `--derived` deletes the EVENT LOG's derived events: see [`reset_derived`]. Once the delete
///     has run it clears the code store's facts memo ([`clear_code_facts_memo`]), so a refused
///     `--derived` removes nothing.
///
/// A BARE `rigger reset` (no flags at all) is a MENU, not an error (spec 68, "the reset
/// surface"): see [`reset_menu`]. Only a TRULY empty `args` takes that path - any non-empty
/// args that select no mode (an unknown flag, or `--force-live` alone) fall through to
/// [`reset_modes`]'s existing refusal exactly as before this menu existed, so that refusal and
/// its tests are untouched.
///
/// PRECHECKS FIRST, and exactly what they promise. The flags are parsed, `--runs` given with
/// `--derived` on a server-backed record is refused ([`derived_backend_refusal`]), and the scratch
/// root, registry and instant the modes read are resolved once ([`ResetEnv`], fail-closed) BEFORE
/// the first prune runs when a selected mode reads them ([`ResetModes::reads_env`]), so a composed
/// invocation never starts work an environment it cannot resolve would stop. A mode that reads none
/// of that environment (`--scratch-orphans`, and `--derived --force-live`, whose override skips the
/// live-writer guard entirely) never resolves it, so selected without a mode that reads it, it is
/// never failed by what it does not read. Without `--runs`, the `--derived` backend refusal is
/// settled inside `--derived`'s own block, after `--build-cache` and `--scratch-orphans` have run,
/// because a sibling mode with no backend dependency of its own is never dropped by it (spec 77,
/// criterion 4). Each mode's own prune is atomic (one transaction over one file), and the modes
/// run in order: if a prune fails on a genuine IO or lock fault after an earlier one committed, the
/// earlier prune HAS happened and is reported on stdout above the error. `--runs` also removes
/// files besides pruning its graph (what a session's keeper left running, a rebuild's stale pruned
/// copy, a relaunched driver's output, an item its done run landed with its tree, and an empty
/// `rigger-item-` directory no item names at which git lists no tree), each a step
/// of its own taken before the prune: a later
/// failure leaves each such removal done, and said on stdout above the error. Its episode move,
/// also before the prune, is two commits over two files ([`move_episodes`]): a move that stops
/// ends the reset before the prune, saying what it left and that a rerun completes it. An archive
/// `--runs` kept out of the move ([`archive_kept_out`]) ends the command as a failure only after the
/// last mode, so it holds none back; a mode that fails first ends the command with its own error, the
/// archive's line on stdout above it. That is the honest statement of the composition, and it is deliberately not called all-or-nothing:
/// two files cannot be committed together, and claiming otherwise would tell an operator not to
/// look.
pub(crate) fn cmd_reset(args: &[String]) -> Res {
    if args.is_empty() {
        let (loc, selection) = require_store_dir(IfMoved::Say)?;
        if selection.is_sqlite() {
            migrate_identity_at(&loc, None)?;
        }
        return reset_menu(&loc, &selection);
    }

    if args.iter().any(|arg| arg.starts_with(ONTO)) {
        return reset_onto(args);
    }

    let modes = reset_modes(args)?;

    // A record that moved is pruned no more: its rows stand as the move read them.
    let (loc, selection) = require_store_dir(match modes.runs || modes.derived {
        true => IfMoved::Refuse,
        false => IfMoved::Say,
    })?;
    // `--runs` prunes on any backend, so beside a `--derived` this record cannot take, the whole
    // reset is refused before anything changes.
    if modes.runs && modes.derived && !selection.is_sqlite() {
        return Err(derived_backend_refusal().into());
    }
    // Resolved here, before the identity migration and the first prune, when a selected mode
    // reads it; every reading mode below then takes this one resolution.
    let mut env = None;
    if modes.reads_env() {
        ResetEnv::resolved(&mut env, &loc)?;
    }
    // Before ANY prune reads a stream name: run the one-time spec-09 identity migration, exactly
    // as `run` / `playbooks` do before they open their store. Both prunes
    // address this project's history BY ITS CURRENT IDENTITY, and a store bloated enough to need
    // compacting is by construction an OLD store whose history was written under the pre-identity
    // basename namespace. Without this, `reset` would match no stream at all on exactly the log it
    // exists for and report a perfectly successful prune of zero rows - the silent no-op this
    // command's whole design refuses. Anchored at the RESOLVED store root, not the process cwd, so
    // a reset run from a nested worktree migrates the store it is about to prune.
    if selection.is_sqlite() {
        migrate_identity_at(&loc, None)?;
    }
    let kept_out = match modes.runs {
        true => reset_runs(&loc, &selection, ResetEnv::resolved(&mut env, &loc)?)?,
        false => None,
    };
    if modes.build_cache {
        // A pure filesystem reclaim over the scratch root, orthogonal to the event log and
        // graph `--runs`/`--derived` prune, and carrying NO backend requirement at all
        // (spec 77 Design) - the one config value it needs (`defaults.workdir`) comes from
        // [`ResetEnv`]'s lightweight `config_store::read_scratch_workdir` probe, never the full
        // `config::load` (which would additionally require a loadable agent fleet just to
        // reclaim disk space). Dispatched BEFORE `--derived` below (not after, as its
        // Design-bullet order might suggest) so a composed `--build-cache --derived` on a
        // server-backed project still reclaims the cache and reports it - `--derived`'s own
        // backend refusal below must never silently drop a sibling mode with no backend
        // dependency of its own (spec 77 c4 review history: the identical composition defect an
        // earlier attempt at this feature was caught for, reproduced independently before this
        // fix landed).
        reset_build_cache(&loc, &selection, ResetEnv::resolved(&mut env, &loc)?)?;
    }
    if modes.scratch_orphans {
        reset_scratch_orphans()?;
    }
    if modes.derived {
        // Decided up front, before deleting: deleting rows and reclaiming the file are mechanics
        // of the embedded log, not interface operations, so `--derived` names the backend it needs
        // rather than quietly doing nothing on one the delete does not run on.
        // With `--runs` it was refused above. Checked HERE otherwise, so `--build-cache` and
        // `--scratch-orphans` complete whatever `--derived` decides.
        if !selection.is_sqlite() {
            return Err(derived_backend_refusal().into());
        }
        // THE DELETE REFUSES LIVE WRITERS (spec 71, criterion 2): `--derived` leaves revision
        // gaps by design, and a writer built before this delete ran can reissue one of those
        // gaps and reorder the log (the incident spec 71 records) if the log changes under it.
        // `--force-live` is the explicit, named escape hatch that skips this check entirely (it
        // verifies nothing - the operator owns that risk once they pass it).
        //
        // The step lock the guard took is held until the delete returns, so its verdict that
        // no `rigger run` of this clone is running stays true while the log is rewritten: one started
        // meanwhile refuses on the held lock. Another clone on the record holds a lock of its own, so
        // a run it starts meanwhile is not held back.
        let _step_lock = if modes.force_live {
            None
        } else {
            refuse_derived_reset_if_live(&loc, &selection, ResetEnv::resolved(&mut env, &loc)?)?
        };
        reset_derived(&loc)?;
        // The code store's facts memo last, once every refusal above has passed: a refused
        // `--derived` removes nothing.
        if let Some(line) = clear_code_facts_memo(Path::new(&loc.repo_root())) {
            println!("{line}");
        }
    }
    // Last, so an archive the reset kept out holds back no mode given beside `--runs`.
    kept_out.map_or(Ok(()), |line| Err(line.into()))
}

/// What `--derived` says of a record the delete does not run on.
fn derived_backend_refusal() -> String {
    format!(
        "reset --derived: the delete removes rows of the event log and vacuums the \
         file, which is a mechanic of the embedded {RIGGER_DIR}/events.db store; this \
         project is configured for the server-backed store, where the delete does not \
         run. Re-run it against a project on the sqlite backend. Refusing rather than \
         reporting a delete that did not happen."
    )
}

/// What `rigger reset`'s modes and `rigger setup`'s new rebuild read from outside the store:
/// resolved ONCE by its composition root - [`cmd_reset`] when a selected mode reads it
/// ([`ResetModes::reads_env`]), [`reset_onto`] for its own refusal, setup's `rebuild_owed_graph` only
/// once a new rebuild is owed - and
/// handed to the live-writer probe (`--derived` without `--force-live`, `--runs`, `--onto`, and
/// setup's live-run refusal) and to `--build-cache`'s shared-cache reclaim, so the probe reads no
/// configuration, environment or clock of its own and judges every signal at one instant under
/// one scratch root.
pub(super) struct ResetEnv {
    /// The store's configured `defaults.workdir` (empty when unset).
    workdir: String,
    /// The scratch root this store's runs write under ([`marker_root`]), resolved from this
    /// process's environment: the build caches `--build-cache` reclaims, and the root the guard
    /// reads a spawn's liveness marker under only when the spawn's request recorded none of its
    /// own ([`rigger::liveness::MarkerRoots`] - where a marker lives is log-carried, spec 101).
    scratch_root: String,
    /// The machine-global instance registry (spec 50); `None` in a homeless environment.
    registry_dir: Option<PathBuf>,
    /// The one instant, in Unix-epoch milliseconds, every liveness judgment of this command is
    /// made at: registry heartbeats and spawn markers alike.
    now_ms: u64,
}

impl ResetEnv {
    /// Resolves the scratch root FAIL-CLOSED (ruling adj-u101gl-marker-root-fail-closed): a
    /// `defaults` block [`config_store::read_scratch_workdir`] cannot parse fails the command with
    /// the config's own error, and a store whose owning root has no UTF-8 path - which resolves
    /// no scratch root at all - is refused, because the live-writer guard may only refuse: a root
    /// it cannot resolve must never read as "no spawn marker, so nothing is live". The refusal
    /// names no command, since `rigger reset`'s modes and `rigger setup`'s new rebuild both reach
    /// it.
    pub(super) fn resolve(loc: &StoreLocation) -> Result<Self, Box<dyn std::error::Error>> {
        let workdir = config_store::read_scratch_workdir(&loc.dir)?;
        let scratch_root = marker_root(&loc.repo_root(), &workdir);
        if scratch_root.is_empty() {
            return Err(format!(
                "the store at {} has no UTF-8 owning root, so the scratch root its runs write \
                 their liveness markers and build caches under cannot be resolved; refusing \
                 rather than reading that as no live spawn",
                loc.absolute_dir().display()
            )
            .into());
        }
        Ok(Self {
            workdir,
            scratch_root,
            registry_dir: rigger::registry::default_dir(),
            now_ms: rigger::registry::now_ms(),
        })
    }

    /// The env in `slot`, [`Self::resolve`]d into it by the first read and returned as stored by
    /// every later one, so one command resolves it at most once and only once a mode reads it.
    fn resolved<'s>(
        slot: &'s mut Option<Self>,
        loc: &StoreLocation,
    ) -> Result<&'s Self, Box<dyn std::error::Error>> {
        let env = match slot.take() {
            Some(env) => env,
            None => Self::resolve(loc)?,
        };
        Ok(slot.insert(env))
    }
}

/// Bare `rigger reset` (spec 68, "the reset surface"): a MENU, not an error. Prints one line per
/// prunable accumulation `--runs` / `--derived` would act on, each with a MEASURED count and the
/// flag that acts on it, then exits 0. Read-only by construction - every number here comes from a
/// `SELECT`, never from running a prune, so invoking the bare command is always safe to do "just
/// to look". The `--derived` line reads [`Store::count_derived`](rigger::eventstore::sqlite::Store::count_derived) over the project's run stream,
/// the predicate the delete itself acts on, so what it names never drifts from what `--derived`
/// deletes.
///
/// WHY A COUNT, NOT A DISK-BYTE FORECAST. The flagged reports name bytes RECLAIMED
/// ([`reclamation_lines`], `reset_runs`'s own line) because they measure a real before/after
/// across the mutation that just ran - `Reclamation::reclaimed_bytes`'s own docs are explicit
/// that this is "MEASURED, NOT DERIVED" over the actual rewrite, and `Projector::compact`'s docs
/// say the same of `VACUUM`: a page-count delta is only meaningful once the rewrite has happened.
/// There is no honest byte figure to preview BEFORE that rewrite runs - printing one here would
/// be exactly the fabricated number this whole command's design otherwise refuses to print. A
/// COUNT of what would be removed is the real, read-only measurement the preview CAN make
/// ([`contextgraph::sqlite::Projector::count_prunable`] / [`Store::count_derived`](rigger::eventstore::sqlite::Store::count_derived), each the
/// read-only twin of what its flag removes), so that is what this menu reports.
fn reset_menu(loc: &StoreLocation, selection: &StoreSelection) -> Res {
    // --runs: works over ANY backend, exactly like a real `--runs` does (the context graph is
    // always a local file; only the EVENT log may be server-backed) - so this reads the whole run
    // stream through the resolved backend precisely as `reset_runs` does.
    let events = over_the_run_store_at(loc, selection, |store| Ok(the_run_log(store)?))?;
    let drop = superseded_graph_nodes(&events);
    let boundary = superseded_edge_boundary(&events);
    let graph = Projector::open(&loc.file("graph.db"), &loc.identity()?)?;
    // A graph that owes its rebuild is read as it stands, which may predate the tables the prune
    // reads: nothing is prunable from it until `rigger setup` pays that, exactly as `--runs`
    // refuses until then.
    if graph.rebuild_owed()? {
        println!("--runs: {}", contextgraph::REBUILD_OWED);
    } else {
        println!(
            "{}",
            runs_menu_line(&graph.count_prunable(&drop, boundary)?)
        );
    }

    // --derived: the delete is a mechanic of the embedded sqlite store (see `reset_derived`'s
    // own doc) - honest per backend rather than a count of a store it does not run on.
    if selection.is_sqlite() {
        let es = open_sqlite_store(&loc.record())?;
        let counted = es.count_derived(&loc.run_stream()?)?;
        println!("{}", derived_menu_line(selection, Some(counted)));
    } else {
        println!("{}", derived_menu_line(selection, None));
    }
    Ok(())
}

/// The `--runs` line of [`reset_menu`], pure over the already-measured [`PruneStats`] so the
/// wording is unit-testable without a store.
fn runs_menu_line(stats: &PruneStats) -> String {
    format!(
        "--runs: {} dead-run node(s) and {} superseded edge(s) prunable from the context graph; \
         rerun `rigger reset --runs` to reclaim them",
        stats.nodes, stats.superseded_edges
    )
}

/// What a store holding no derived event is told of it, by the menu's `--derived` line and by
/// `rigger reset --derived` itself.
const NO_DERIVED_EVENT_TO_DELETE: &str = "no derived event to delete";

/// THE ONE READING of a count of derived events ([`Store::count_derived`](rigger::eventstore::sqlite::Store::count_derived)): `None` for none, and
/// otherwise how the operator is told of them. The menu's `--derived` line and `rigger
/// validate`'s log-bloat advisory each ask this whether the store holds a derived event.
pub(crate) fn derived_events_held(counted: usize) -> Option<String> {
    match counted {
        0 => None,
        events => Some(format!("{events} derived event(s)")),
    }
}

/// The `--derived` line of [`reset_menu`], pure over the already-read count (or its absence, on
/// a backend the delete does not run on) so every branch is unit-testable without a store or a
/// live server: `counted` is `Some` on the sqlite backend (`selection.is_sqlite()`) and `None` on
/// any other, and this reads `selection` only to name the backend it is honest about.
fn derived_menu_line(selection: &StoreSelection, counted: Option<usize>) -> String {
    match counted.map(derived_events_held) {
        Some(None) => format!("--derived: {NO_DERIVED_EVENT_TO_DELETE}"),
        Some(Some(held)) => format!(
            "--derived: {held} to delete from the event log; rerun `rigger reset --derived` to \
             delete them"
        ),
        None => {
            debug_assert!(
                !selection.is_sqlite(),
                "derived_menu_line: a `None` count on the sqlite backend would hide a real \
                 measurement the caller could have taken"
            );
            "--derived: unavailable on this backend - the delete removes rows of the event log \
             and vacuums the file, a mechanic of the embedded sqlite events.db store; this \
             project is configured for the server-backed store, where the delete does not run"
                .to_string()
        }
    }
}

/// Every event of the run stream of `store`, in log order: by position, the order a rebuild of the
/// graph folds them in, so a reset and a rebuild judge the runs over one order.
fn the_run_log(store: &dyn EventStore) -> Result<Vec<Event>, rigger::eventstore::Error> {
    let mut events = store.read_stream(conductor::STREAM, 0, Direction::Forward)?;
    events.sort_by_key(|e| e.position);
    Ok(events)
}

/// Which prunes one `rigger reset` invocation was asked for.
struct ResetModes {
    runs: bool,
    derived: bool,
    /// spec 77 criterion 5 (BOUNDED SHARED CACHE): reclaim the shared gate build cache -
    /// a pure cache (always safe to cold-rebuild), so this mode carries no store-mutation
    /// implication at all and composes freely with `runs`/`derived`.
    build_cache: bool,
    /// Reclaim every cache-home scratch root whose repo no longer exists - the on-demand
    /// form of the sweep [`rigger::worktree::scratch_root_with`] runs whenever it creates a
    /// default-placed root. Touches no store and composes with every other mode.
    scratch_orphans: bool,
    /// The override for `--derived`'s live-writer guard (spec 71, criterion 2): skips
    /// [`refuse_derived_reset_if_live`] entirely rather than acting on what it would have found -
    /// the operator asked to compact WHATEVER the run machinery looks like, and this flag owns
    /// that risk (see its help text and [`live_writer_refusal`]). Meaningless on its own; only
    /// `--derived` ever reads it. Not itself a mode - a bare `--force-live` with no
    /// `--runs`/`--derived` still falls through the "at least one mode" refusal below exactly as
    /// before this flag existed.
    force_live: bool,
}

impl ResetModes {
    /// Whether a selected mode reads [`ResetEnv`]: `--runs` and `--build-cache` always, and
    /// `--derived` unless `--force-live` skips its live-writer guard. `--scratch-orphans` reads
    /// none of it.
    fn reads_env(&self) -> bool {
        self.runs || self.build_cache || (self.derived && !self.force_live)
    }
}

/// Parse `rigger reset`'s flags: any combination of the named modes, in any order, each at most
/// once, and at least one of them; `--force-live` composes with either and is at most once too.
///
/// Every mode is explicit and an unrecognized argument is REFUSED rather than ignored, because
/// both failure modes here are silent: a bare `reset` that guessed a mode would prune something
/// the operator did not ask for, and a tolerated typo would report success for work it never did.
fn reset_modes(args: &[String]) -> Result<ResetModes, Box<dyn std::error::Error>> {
    let mut modes = ResetModes {
        runs: false,
        derived: false,
        build_cache: false,
        scratch_orphans: false,
        force_live: false,
    };
    for arg in args {
        let slot = match arg.as_str() {
            "--runs" => &mut modes.runs,
            "--derived" => &mut modes.derived,
            "--build-cache" => &mut modes.build_cache,
            "--scratch-orphans" => &mut modes.scratch_orphans,
            "--force-live" => &mut modes.force_live,
            other => {
                return Err(format!(
                    "reset: expected --runs and/or --derived and/or --build-cache and/or \
                     --scratch-orphans (with an optional --force-live), got {other}: rigger \
                     reset --runs | rigger reset --derived [--force-live] | rigger reset \
                     --build-cache | rigger reset --scratch-orphans | {ONTO_USAGE}"
                )
                .into())
            }
        };
        if *slot {
            return Err(format!("reset: {arg} was given more than once").into());
        }
        *slot = true;
    }
    if !modes.runs && !modes.derived && !modes.build_cache && !modes.scratch_orphans {
        return Err(
            "reset: expected at least one mode: rigger reset --runs (prune the context \
                    graph), rigger reset --derived (delete the event log's derived events), rigger \
                    reset \
                    --build-cache (reclaim the shared gate build cache), and/or rigger reset \
                    --scratch-orphans (reclaim cache-home scratch roots whose repo is gone)"
                .into(),
        );
    }
    Ok(modes)
}

/// `rigger reset --scratch-orphans`: reclaim every root under `<cache-home>/rigger` whose
/// repo no longer exists ([`rigger::worktree::sweep_orphan_scratch_roots`]) and report how
/// many went. The directory is resolved from the ambient `XDG_CACHE_HOME` and the home directory
/// ([`rigger_os::home_dir`]) exactly as the default scratch-root rung resolves it, so the
/// sweep and the placement can never name different directories.
fn reset_scratch_orphans() -> Res {
    let Some(cache_home) = rigger::driver::replay::cache_home_from(
        std::env::var_os(rigger::driver::replay::CACHE_HOME_ENV),
        rigger_os::home_dir(),
    ) else {
        return Err(
            "reset --scratch-orphans: neither XDG_CACHE_HOME nor a home directory is known, so \
                    there is no cache-home scratch directory to sweep"
                .into(),
        );
    };
    let dir = cache_home.join("rigger");
    let reclaimed = rigger::worktree::sweep_orphan_scratch_roots(&dir);
    println!(
        "--scratch-orphans: reclaimed {reclaimed} scratch root(s) whose repo no longer exists \
         under {}",
        dir.display()
    );
    Ok(())
}

/// `rigger reset --build-cache` (spec 77 criterion 5, BOUNDED SHARED CACHE; gap 96): reclaims
/// every dead footprint class `rigger validate` names with this verb - dead per-unit caches,
/// dead spawns' registered scratch, unowned agent scratch ([`reclaim_dead_footprint`] over the
/// one [`super::validate::measure_footprint`] accounting, skipping any entry a live process
/// holds) - and the shared gate build cache under the resolved scratch root. All of it is
/// rebuildable scratch, so this is the one reset mode with no store-mutation implication at
/// all and no backend requirement (unlike `--derived`).
///
/// The scratch root and `workdir` are [`ResetEnv`]'s, resolved once and fail-closed by
/// [`cmd_reset`] from the ALREADY-RESOLVED store dir through [`marker_root`], the read-only
/// `scratch_root_path_from_env(repo, workdir)` authority `rigger validate`'s residue scan and
/// the live-writer guard also resolve through - so `reset --build-cache` can never disagree with
/// either about which directory is "the shared cache".
///
/// Delegates the actual reclaim to [`reclaim_shared_build_cache`], the ONE mutation
/// authority over this resource, and reports what happened via
/// [`build_cache_reclaim_report`]: bytes reclaimed on success, or a loud, non-zero-exit
/// refusal when a rigger-launched shared-cache build holds the guard. A root another clone works
/// under is refused before anything there is judged ([`super::run::refuse_anothers_scratch_root`]).
fn reset_build_cache(loc: &StoreLocation, selection: &StoreSelection, env: &ResetEnv) -> Res {
    let scratch = PathBuf::from(&env.scratch_root);
    // What is dead is told by this clone's runs alone, so a root another clone works under is its to
    // sweep.
    let command = "rigger reset --build-cache";
    let _claim =
        super::run::refuse_anothers_scratch_root(&loc.owner(), &env.scratch_root, command)?;
    // Every dead class the footprint accounting names with this verb first (gap 96), so a
    // busy shared cache below never keeps the rest from being reclaimed - unless the run log
    // cannot be read: then nothing says which units and spawns are live, and every
    // liveness-dependent class is left alone (FAIL CLOSED), reported after the shared cache,
    // whose own guard lock decides it independently.
    let (categories, liveness_unknown) =
        super::validate::measure_footprint(loc, selection, &env.workdir)?;
    if liveness_unknown.is_none() {
        for line in footprint_reclaim_lines(&reclaim_dead_footprint(&categories)) {
            println!("{line}");
        }
    }
    let cache = scratch.join(rigger::worktree::SHARED_BUILD_CACHE_NAME);
    let outcome = reclaim_shared_build_cache(&cache, &scratch)?;
    println!("{}", build_cache_reclaim_report(outcome)?);
    match liveness_unknown {
        None => Ok(()),
        Some(why) => Err(format!(
            "reset --build-cache: reclaimed nothing from per-unit caches, registered scratch \
             roots or unowned agent scratch - {why}, so which units and spawns are live cannot \
             be read, and an unknown is never treated as dead; repair the run log and rerun"
        )
        .into()),
    }
}

/// The line (success) or refusal (busy) `rigger reset --build-cache` reports, rendered from
/// the already-computed [`BuildCacheReclaim`] - pure, mirroring [`reclamation_lines`]'s own
/// "render from the real outcome, never re-derive it" convention.
fn build_cache_reclaim_report(outcome: BuildCacheReclaim) -> Result<String, String> {
    match outcome {
        BuildCacheReclaim::Reclaimed(bytes) => Ok(format!(
            "--build-cache: reclaimed {} ({bytes} byte(s)) from the shared gate build cache",
            human_size(bytes)
        )),
        BuildCacheReclaim::Busy => Err(
            "reset --build-cache: the shared gate build cache is in use by a rigger-launched \
             build (its guard lock is held); refusing rather than waiting - retry once it is \
             idle"
                .to_string(),
        ),
    }
}

/// `rigger reset --derived`'s clear of the code store's facts memo
/// ([`rigger_code_store::code::Store::memo_dir`]) in the project at `root`: the whole directory goes,
/// since a read extracts again any file whose entry it needs, and a reader racing it extracts its
/// files again. It runs last in `--derived`, once the delete has run, so a `--derived` refused on
/// its backend, on a live run or on a rebuild leaves the memo as it stands. Answers the line that
/// says what it removed, or none when there was no memo. A clear left partial is no error, since
/// the delete before it has already run: a reader writing an entry while the directory goes can
/// keep it from going, and the line then names the bytes left, which the memo's reaper bounds,
/// never saying the memo was removed.
///
/// reap-exempt (spec 79, criterion 2): the memo is a flat directory of entry files the code store
/// writes and reads from within rigger's own process, never a working directory: no process
/// rigger runs is ever started with its cwd inside it, so nothing can be rooted there to reap.
fn clear_code_facts_memo(root: &Path) -> Option<String> {
    let memo = rigger_code_store::code::Store::new(root).memo_dir();
    let bytes = dir_size_bytes(&memo);
    match std::fs::remove_dir_all(&memo) {
        Ok(()) => Some(format!(
            "reset --derived: removed the code facts memo ({})",
            human_size(bytes)
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(format!(
            "reset --derived: could not remove the whole code facts memo ({e}); {} left, which \
             its reaper bounds",
            human_size(dir_size_bytes(&memo))
        )),
    }
}

/// `rigger reset --derived`: delete every derived event of the event log, the step that ends the
/// migration to the records-only fold, since the code store re-derives each of them from the tree
/// and no fold reads one.
///
/// It is orchestration over [`delete_derived_events`] on the project's run stream, the one stream
/// a sink ever appended a derived event to, named through the SAME stream-prefix spelling every
/// namespaced read and write of this project uses (`StoreLocation::run_stream`).
///
/// The sqlite store is constructed through [`open_sqlite_store`], the one sqlite event-log
/// constructor (§48), exactly as the local identity migration does when it needs the concrete
/// store for a maintenance operation the interface does not carry.
///
/// It refuses, in this order and before it changes anything: a rebuild lock another holds
/// ([`Projector::lock_rebuild`]), which it takes first and holds until it returns; a rebuild
/// left unfinished ([`Projector::rebuild_unfinished`]), naming `rigger setup`; and a standing
/// `graph.db` that owes its rebuild. It appends nothing, folds nothing and writes nothing to
/// `graph.db`.
fn reset_derived(loc: &StoreLocation) -> Res {
    // The rebuild lock first, before anything more is read, and held until this returns: no
    // rebuild starts under the delete, and another already holding it - a `rigger setup` or a
    // `rigger reset` - refuses this at once.
    let graph_db = loc.file("graph.db");
    let held = Projector::lock_rebuild(&graph_db)?;
    // A rebuild left unfinished is `rigger setup`'s to finish. The check opens no graph file that
    // does not stand; with no shadow beside it, it opens a standing `graph.db` to read its cursor.
    if Projector::rebuild_unfinished(&held)? {
        return Err(
            "reset --derived: a rebuild of graph.db was left unfinished - run `rigger setup` to \
             finish it"
                .into(),
        );
    }
    // A `graph.db` that owes its rebuild is refused here as every command that depends on the
    // fold refuses it (spec 101): the delete runs once `rigger setup` has paid the rebuild, so
    // the records-only fold has proven it loses nothing before a derived row goes.
    if Path::new(&graph_db).exists() {
        open_graph(
            loc,
            &loc.identity()?,
            &StoreSelection::Sqlite,
            "reset --derived",
        )?;
    }
    let store = open_sqlite_store(&loc.record())?;
    for line in delete_derived_events(&store, &loc.run_stream()?)? {
        println!("{line}");
    }
    Ok(())
}

/// Delete every derived event `stream` holds in one transaction ([`Store::delete_derived`](rigger::eventstore::sqlite::Store::delete_derived)),
/// then reclaim the space the log's file holds free ([`Store::reclaim_space`](rigger::eventstore::sqlite::Store::reclaim_space)) against the size
/// the log had on disk before the transaction, and answer the lines that say what each did
/// ([`reclamation_lines`]), so a rerun after a reclamation that failed reclaims what it left. The
/// one body of `rigger reset --derived` and of the delete `rigger setup` runs after a migration;
/// each caller holds the rebuild lock and has refused a live run first.
pub(super) fn delete_derived_events(
    store: &rigger::eventstore::sqlite::Store,
    stream: &str,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    // THE OPERATOR'S BEFORE, taken before the transaction opens: what the reclamation reports is
    // the space the log lost on disk across the whole delete.
    let on_disk_before = store.bytes_on_disk();
    let deleted = match store.delete_derived(stream)? {
        0 => format!("reset --derived: {NO_DERIVED_EVENT_TO_DELETE}"),
        n => format!("reset --derived: deleted {n} derived event(s) from the event log"),
    };
    Ok(std::iter::once(deleted)
        .chain(reclamation_lines(
            "reset --derived",
            &store.reclaim_space(on_disk_before),
        ))
        .collect())
}

/// The lines a reset prints for what reclaiming the log's space did, each opening with `label`
/// (`reset --derived` after its delete, `reset --runs` after its episode move, [`move_episodes`]),
/// a pure function of the [`Reclamation`](rigger::eventstore::sqlite::Reclamation): one rendering
/// per state the store tells apart, because four of the five are unreachable from a happy-path run
/// of the binary and each exists to be READ correctly by an operator.
///
/// The command's own change has committed before any of this is decided, so none of them is a
/// failure of the command:
///   - the rewrite failed: the failure by name, and the two facts that follow from the ordering
///     (what the run changed is durable; a re-run is safe, and it retries the reclamation because
///     what triggers the rewrite is the free space still in the file).
///   - the file had no free space to reclaim: it is deliberately not rewritten. Read from
///     `compaction_ran`, never inferred from a zero count.
///   - the reclamation was measured: the bytes the log lost on disk.
///   - the truncating checkpoint was declined by a concurrent reader: the freed pages stay in
///     the write-ahead log, so it is reported as unmeasured rather than as a byte count the
///     operator's own `ls` would contradict.
///   - the database has no file behind it at all: there was never a before-measurement to take.
///     Read from `on_disk_measured`, never folded into the declined-checkpoint arm, which would
///     name a concurrent reader this function was not handed.
fn reclamation_lines(
    label: &str,
    reclamation: &rigger::eventstore::sqlite::Reclamation,
) -> Vec<String> {
    match (
        &reclamation.compaction_error,
        reclamation.compaction_ran,
        reclamation.reclaimed_bytes,
        reclamation.on_disk_measured,
    ) {
        (Some(err), _, _, _) => not_compacted_lines(label, "the log file", err),
        (None, false, _, _) => vec![operator_lines::log_left_as_it_stands_line(label)],
        (None, true, Some(bytes), _) => vec![format!(
            "{label}: compacted the log file and reclaimed {bytes} byte(s) on disk"
        )],
        (None, true, None, true) => vec![format!(
            "{label}: compacted the log file, but the freed pages could not be folded \
             back into it: a concurrent reader held the write-ahead log through {}, so they land \
             at the next checkpoint and this run reclaimed an unmeasured amount",
            rigger::sqlite::truncate_bound()
        )],
        (None, true, None, false) => vec![format!(
            "{label}: compacted the log, which has no file behind it (an in-memory or temporary \
             database): there are no bytes on disk to have been reclaimed, so the reclamation is \
             unmeasured rather than zero"
        )],
    }
}

/// The lines a reset prints where the rewrite of `file` failed with `err` after its change committed,
/// each opening with `label`.
fn not_compacted_lines(label: &str, file: &str, err: &str) -> Vec<String> {
    vec![
        format!("{label}: {file} could NOT be compacted: {err}"),
        format!(
            "{label}: what this run changed is committed and durable, so re-running the \
             command is safe - and it retries the reclamation, because the space this run \
             could not reclaim is still free in the file"
        ),
    ]
}

/// The reasons `rigger reset --derived` must refuse, from the three already-gathered facts that
/// show a DRIVER AT WORK (spec 101, THE LIVE-WRITER GUARD READS LIVENESS, owns this definition; the
/// refusal itself is spec 71, criterion 2's; a live run is one more reason of its own,
/// [`live_runs_reason`]). The recorded incident this guard exists to prevent
/// is a compaction that ran WHILE a writer was still appending, and each fact is a writer proving
/// it is alive right now:
///   - `step_lock_held`: a `rigger run` is running right now, for its whole life, hung or not
///     (see [`acquire_step_lock`]).
///   - `live_spawns`: an in-flight spawn of this clone's own run - no recorded result, or only a
///     liveness fault, which a resumed worker outlives - whose liveness marker is younger than
///     its own wall-clock bound ([`rigger::liveness::live_spawns`]): a worker still writing to
///     the store even with no `run` process alive.
///   - `driver_registrations`: entries in the machine-global instance registry (spec 50) for THIS
///     project's exact store, of the clones the caller asks after ([`DriversOf`]), whose DRIVER
///     heartbeat is younger than
///     [`rigger::registry::DEFAULT_IDLE_MS`] ([`driving_clones`]): a `rigger run`
///     (which holds `step.lock` too) elsewhere on this machine. A courier's discovery refresh is
///     not one.
///
/// Unit terminality is NOT a sign of a driver, and neither is an in-flight spawn on its own,
/// without a marker inside its bound: a run whose driver died leaves both behind forever.
///
/// Pure (no IO) so the composition - list EVERY applicable reason, never just the first, so an
/// operator sees the whole picture in one refusal instead of clearing one and retrying into the
/// next - is unit-tested without any of the three. Empty means quiet: safe to compact.
fn live_writer_reasons(
    step_lock_held: bool,
    live_spawns: &[rigger::liveness::LiveSpawn],
    driver_registrations: usize,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if step_lock_held {
        reasons.push(operator_lines::STEP_LOCK_REASON.to_string());
    }
    if !live_spawns.is_empty() {
        let named: Vec<String> = live_spawns.iter().map(live_spawn_named).collect();
        reasons.push(format!(
            "{} in-flight spawn(s) in the current run touched their liveness marker within their \
             wall-clock bound: {}",
            live_spawns.len(),
            named.join(", "),
        ));
    }
    if driver_registrations > 0 {
        reasons.push(format!(
            "{driver_registrations} driver registration(s) for this project's store in the \
             machine-global instance registry (spec 50) heartbeat within the last {}s - a \
             `rigger run` may be advancing this run elsewhere on this machine",
            rigger::registry::DEFAULT_IDLE_MS / 1000,
        ));
    }
    reasons
}

/// One live spawn as a refusal names it: its id, how long ago its marker was touched, and the
/// bound that keeps it live. An unbounded spawn's marker never goes stale, so the only thing that
/// ends it is its recorded result - named here, since that is the operator's way past it once its
/// worker is gone.
fn live_spawn_named(s: &rigger::liveness::LiveSpawn) -> String {
    let ago = s.silent_for.as_secs();
    if s.bound.is_zero() {
        format!(
            "{id} (marker touched {ago}s ago; unbounded, so it stays live until its result is \
             recorded - `rigger result {id} --error <why>` once its worker is gone)",
            id = s.id,
        )
    } else {
        format!(
            "{} (marker touched {ago}s ago, bound {}s)",
            s.id,
            s.bound.as_secs()
        )
    }
}

/// The reason the live runs on the record `events` give (spec 215, [`runscope::live::live_runs`]),
/// whichever clone started each and its driver alive or dead, naming each with its clone and host;
/// `None` where none is live. A run from before the stamps names no clone and gives none: its driver
/// alone says whether it is at work ([`live_writer_reasons`]).
fn live_runs_reason(events: &[Event]) -> Option<String> {
    let named: Vec<String> = runscope::live::live_runs(events, clone_is_gone)
        .into_iter()
        .filter_map(|start| {
            let (clone, host) = runscope::stamp::clone_of(start)?;
            let run = start.decode::<runscope::RunStarted>()?.run;
            Some(format!("{run} of the clone {clone} on {host}"))
        })
        .collect();
    (!named.is_empty()).then(|| {
        format!(
            "{} run(s) on the record are live, each until it is done or its clone starts another, \
             its driver alive or dead: {}",
            named.len(),
            named.join(", ")
        )
    })
}

/// The loud refusal `rigger reset --derived` prints for a non-empty [`live_writer_reasons`] or a
/// [`live_runs_reason`], `reasons` being them as [`LiveWriterProbe::lock_unless_live`] joins them:
/// names every reason, the concrete risk, and the override. `--force-live` is named here and in its own help text (spec 71: "an explicit
/// override flag whose help text owns the risk") so an operator reads the same risk-owning
/// sentence wherever they meet the flag.
fn live_writer_refusal(reasons: &str) -> String {
    format!(
        "reset --derived: refusing to delete the event log's derived events while the run is live \
         - {reasons}. The delete leaves REVISION GAPS by design; a writer whose append \
         cursor was built before this delete ran can reissue one of those gap revisions, and \
         every later event then sorts BELOW it in revision order - the incident this guard \
         exists to prevent, and the corruption forcing past a genuinely live writer would risk. \
         Stop the run machinery and end each run named above and retry, or pass \
         --force-live to delete them anyway if you are certain no writer is using this store \
         (--force-live checks nothing; it trusts you with that risk)."
    )
}

/// Refuse `rigger reset --derived` while a driver is at work on this store (spec 71, criterion 2)
/// or any run on its record is live ([`live_runs_reason`], spec 215), in the words of
/// [`live_writer_refusal`]. When nothing is live it returns the step lock its probe took, still held,
/// for the caller to hold until the compaction returns ([`LiveWriterProbe`]). That lock is this
/// clone's: it holds back no run another clone starts meanwhile.
fn refuse_derived_reset_if_live(
    loc: &StoreLocation,
    selection: &StoreSelection,
    env: &ResetEnv,
) -> Result<Option<HeldLock>, Box<dyn std::error::Error>> {
    over_the_run_store_at(loc, selection, |store| {
        let events = the_run_log(store)?;
        live_writer_facts(loc, selection, env, &events, DriversOf::EveryClone)?
            .lock_unless_live(live_runs_reason(&events), live_writer_refusal)
    })
}

/// Whose driver registrations a caller asks after ([`driving_clones`]), where several clones share a
/// record.
#[derive(Clone, Copy)]
pub(super) enum DriversOf {
    /// This clone's alone: what the caller writes is this clone's own, as its `graph.db`, its items
    /// and the units of its own run are.
    ThisClone,
    /// Every clone's but this one's: whose runs the record waits on once this clone is idle.
    OtherClones,
    /// Every clone's: what the caller deletes from, rewrites or moves is the record itself.
    EveryClone,
}

/// Gather [`live_writer_reasons`]'s three facts over `log`'s run stream, counting the
/// registrations of `drivers`, and refuse when any
/// applies, failing with the text `refusal` words for the reasons joined with "; ": the refusal
/// of the new rebuild of `graph.db` `rigger setup` pays (`pay_owed_rebuild`, spec 124), which
/// another clone's driver on the record does not hold back, and of its
/// delete of the derived events and its indexes of the log and the move of the record onto a server
/// ([`reset_onto`]), which one does. A live run with no
/// driver at work holds back none of them
/// ([`refuse_derived_reset_if_live`] refuses on one too). IMPURE (a lock probe,
/// a store read, marker reads, an optional registry read) so the decision composition itself stays
/// pure and unit-tested without any of the three. When nothing is live it returns the step lock
/// its probe took, still held, for the caller to hold while it acts ([`LiveWriterProbe`]).
///
/// The registry directory, the marker root and the instant are INJECTED through `env` (mirrors
/// `dashboard::dash_resolve_attach`'s existing DI shape) rather than read ambiently in here: each
/// composition root (`cmd_reset`, `reset_onto` and setup's `rebuild_owed_graph`) resolves them once
/// ([`ResetEnv::resolve`], the marker root fail-closed), exactly as every other
/// ambient-environment read in this crate is pushed to a caller rather than repeated inside a
/// callee. A `None` registry directory (a homeless environment) degrades to zero registrations -
/// the same degrade `register_run_instance` itself takes for the identical reason: the registry's
/// loss is harmless discovery metadata, never a signal this guard can invent.
///
/// This probe is read-only in effect, not just in name: it reads via
/// [`rigger::registry::read_live_no_prune`], never [`rigger::registry::read_live`], so checking
/// for live writers here never deletes a stale registry entry as a side effect - neither command
/// performs registry hygiene of its own; deletion stays reserved exclusively to the dashboard's
/// self-reap watcher tick (see `read_live_no_prune`'s doc for why a prune here would be unsafe).
///
/// FAIL-SAFE in two different ways for two different faults:
///   - a run-stream read failure (a malformed spawn request, or a malformed result where a
///     marker inside its bound needs it read) propagates as a command error rather than folding
///     into "no in-flight spawns" - this guard may only REFUSE, never approve an act it could not
///     actually verify was safe (an unreadable stream is never read as "nobody is here").
///   - a step-lock probe error that is NOT the lock actually being held (e.g. a permission
///     fault) also propagates as a command error rather than being misread as "a run is
///     running": only [`STEP_BUSY_TOKEN`] in the probe's own error names a genuinely held
///     lock, so an operator troubleshooting an unrelated IO fault gets that fault's own message
///     instead of a misdiagnosis pointing them at a `rigger run` that is not actually running.
pub(super) fn refuse_if_live(
    loc: &StoreLocation,
    selection: &StoreSelection,
    env: &ResetEnv,
    log: &dyn EventStore,
    drivers: DriversOf,
    refusal: fn(&str) -> String,
) -> Result<Option<HeldLock>, Box<dyn std::error::Error>> {
    live_writer_facts(loc, selection, env, &the_run_log(log)?, drivers)?
        .lock_unless_live(None, refusal)
}

/// The three facts [`live_writer_reasons`] composes, gathered once so every consumer reads the
/// same liveness: the refusals of `reset --derived` ([`refuse_derived_reset_if_live`]) and of
/// `rigger setup` and `reset --onto` ([`refuse_if_live`]), and `reset --runs`'s dead-driver test, which its close
/// ([`close_landed_units`]) and its reap ([`reap_project_items`]) pass on, and its episode move
/// ([`episode_move_refusal`]) where no other clone's driver is alive either.
struct LiveWriterFacts {
    step_lock_held: bool,
    live_spawns: Vec<rigger::liveness::LiveSpawn>,
    driver_registrations: usize,
}

impl LiveWriterFacts {
    fn reasons(&self) -> Vec<String> {
        live_writer_reasons(
            self.step_lock_held,
            &self.live_spawns,
            self.driver_registrations,
        )
    }

    /// Nothing is driving the run: none of the facts that show a driver at work holds - the one
    /// definition [`refuse_if_live`] passes on and `reset --runs` closes
    /// ([`close_landed_units`]) and reaps ([`reap_project_items`]) by. A non-terminal
    /// unit, a spawn with no marker, or a spawn whose marker has outlived its bound (whether it
    /// has no result or only its liveness fault) is not a driver - it is exactly what a dead
    /// driver leaves behind.
    fn driver_dead(&self) -> bool {
        self.reasons().is_empty()
    }
}

/// [`LiveWriterFacts`] as [`live_writer_facts`] probed them, with the step lock the probe took.
/// The lock is HELD for as long as the probe lives, so the probe's verdict that no `rigger run`
/// is running stays true while the caller acts on it: a run started meanwhile refuses with
/// [`STEP_BUSY_TOKEN`] until the operator re-runs it, so none runs against the close, the episode
/// move, the compaction or the rebuild the caller makes under the probe.
struct LiveWriterProbe {
    facts: LiveWriterFacts,
    /// The step lock this probe holds; `None` exactly when a `rigger run` already held it (`facts.step_lock_held`).
    step_lock: Option<HeldLock>,
}

impl LiveWriterProbe {
    /// The step lock this probe holds, for the caller to hold while it acts, or the text `refusal`
    /// words for every reason not to, joined with "; ": each driver at work the probe found, then
    /// `runs`, what the live runs on the record give where the caller asks after them.
    fn lock_unless_live(
        self,
        runs: Option<String>,
        refusal: fn(&str) -> String,
    ) -> Result<Option<HeldLock>, Box<dyn std::error::Error>> {
        let mut reasons = self.facts.reasons();
        reasons.extend(runs);
        if reasons.is_empty() {
            return Ok(self.step_lock);
        }
        Err(refusal(&reasons.join("; ")).into())
    }
}

/// Probe [`LiveWriterFacts`] over `events` (the whole run stream), reading each spawn marker of
/// this clone's own run ([`runscope::live::own_records`]) under the root its request recorded (`env`'s scratch root only for one that
/// recorded none), counting the registrations of `drivers` on the record and judging every signal
/// at `env`'s one instant, and keep the step lock the
/// probe took ([`LiveWriterProbe`]). IMPURE (a lock probe, marker reads and an optional registry
/// read) so the decisions built on it stay pure and unit-tested.
fn live_writer_facts(
    loc: &StoreLocation,
    selection: &StoreSelection,
    env: &ResetEnv,
    events: &[Event],
    drivers: DriversOf,
) -> Result<LiveWriterProbe, Box<dyn std::error::Error>> {
    // A non-blocking probe of the SAME advisory lock `rigger run` holds for its whole life, resolved at THIS STORE's own directory (never the
    // process cwd) - `reset --derived` is run from a nested worktree just as every other courier
    // is (see `require_store_dir`), and a cwd-relative probe would open a `.rigger/step.lock`
    // under the WRONG (or nonexistent) directory there. Acquiring it proves nobody else holds it,
    // and the probe keeps holding it so that stays true while the caller acts. A failure whose
    // message names the busy token proves a run IS running; any OTHER failure (a
    // permission fault, a read-only filesystem) is a real fault this command cannot silently
    // misdiagnose as "held", so it propagates instead.
    let step_lock = match acquire_step_lock(&loc.dir) {
        Ok(lock) => Some(lock),
        Err(e) if e.to_string().contains(STEP_BUSY_TOKEN) => None,
        Err(e) => return Err(e),
    };

    // The spawns of this clone's own run, whichever run is the newest on the record, under the one
    // live-spawn rule the halted-spawn checkpoint also applies: no real result, and a marker inside
    // the spawn's own bound.
    let own = runscope::live::own_records(events, &clone_stamp(loc));
    let live_spawns = rigger::liveness::live_spawns(
        &own,
        &env.scratch_root,
        &runscope::current_run_id(&own).unwrap_or_default(),
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(env.now_ms),
    )?;

    Ok(LiveWriterProbe {
        facts: LiveWriterFacts {
            step_lock_held: step_lock.is_none(),
            live_spawns,
            driver_registrations: driving_clones(loc, selection, env, drivers).len(),
        },
        step_lock,
    })
}

/// The root of each entry in `env`'s machine-global registry that records a live DRIVER of the store
/// `selection` selects at `loc`, as of `env`'s one instant
/// ([`rigger::registry::Instance::driver_live`]), of the clones `drivers` asks after: clones that
/// share a record register the same store, each under its own root. Each root is as the filesystem
/// resolves it, in path order; with no registry there is none. A courier's discovery
/// re-stamp (`emit`, `result`, `progress`) is not one: it drives nothing, and counting it would
/// read an operator's own courier, seconds before a reset, as the live driver that keeps the
/// reset from closing a hand-landed unit. A courier entry still counts while it carries a fresh
/// driver stamp, so a live driver's own agent never hides that driver.
fn driving_clones(
    loc: &StoreLocation,
    selection: &StoreSelection,
    env: &ResetEnv,
    drivers: DriversOf,
) -> Vec<PathBuf> {
    let Some(dir) = env.registry_dir.as_deref() else {
        return Vec::new();
    };
    let expected = registry_store_identity(selection, loc, &loc.owner());
    let this = canonical_or_spelled(&loc.owner());
    let idle_ms = rigger::registry::DEFAULT_IDLE_MS;
    // `read_live_no_prune`, not `read_live`: this probe must never delete a foreign project's
    // registry entry as a side effect of checking THIS store for live writers (spec 62
    // criterion 5 round 4 - see `read_live_no_prune`'s doc).
    let mut roots: Vec<PathBuf> = rigger::registry::read_live_no_prune(dir, env.now_ms, idle_ms)
        .into_iter()
        .filter(|inst| inst.store == expected && inst.driver_live(env.now_ms, idle_ms))
        .map(|inst| canonical_or_spelled(Path::new(&inst.root)))
        .filter(|root| match drivers {
            DriversOf::ThisClone => *root == this,
            DriversOf::OtherClones => *root != this,
            DriversOf::EveryClone => true,
        })
        .collect();
    roots.sort();
    roots
}

/// `rigger reset --runs` (spec 21, unit 2) - drop the decisions and findings of every
/// SUPERSEDED / dead run from the context graph, PRESERVING every `LessonLearned` and the
/// decisions and findings of each clone's newest run ([`runscope::live::kept`], spec 215). It is the supported way to shed dead-run noise
/// without deleting the whole store: this prune DELETES NO EVENT - only the graph the grounder
/// reads is pruned (there is no way to shed the noise today short of wiping `graph.db` wholesale).
///
/// WHAT WAITS ON WHOM (spec 224): what is this clone's own - its run's hand-landed units, its items
/// and their trees - waits on this clone's drivers and spawns alone; the episode move rewrites the
/// record every clone on it shares, so it waits on every clone's driver.
///
/// THE EPISODE MOVE (spec 143), before the prune and while the probe's step lock is held: with no
/// driver of any clone alive and an embedded log, every episodic row of the runs that ended
/// ([`runscope::live::ended_rows`]: all but the newest of each clone that still stands, by the run
/// each row names) moves to the archive beside the log and the log's file gives back the space they held
/// ([`move_episodes`]), unless that archive is kept out of the move, below; every lesson, decision and finding, and every row of a live run, whichever
/// clone started it, stay in the log. A driver alive, or a server-backed log, moves nothing and
/// says why, naming each other clone whose driver is alive ([`episode_move_refusal`]), and the prune
/// goes on either way.
///
/// THE REAP (spec 163), after the close and before the move, under the same lock: with no driver
/// of this clone alive, it deletes an item whose last run is done and landed ([`item_landed`]), with
/// its clean, unheld tree and any file git ignores in it, and names each item it keeps and why; it also
/// judges each `rigger-item-` directory under the scratch root that no item names, removing one
/// at which git lists no tree of this repository and that holds no `.git`, no file and no
/// process, and naming each other with what this repository's git reports there, leaving it for
/// the operator (spec 169) ([`reap_project_items`]). Before the items, and with no driver of this
/// clone alive either, every leftover review tree under the scratch root goes with its branch, one
/// git marks locked or a process holds staying, named (spec 312) ([`reap_review_trees`]). In a gate,
/// whose store is not the project's, none is removed.
///
/// Before anything else it prints and removes what a session's keeper left running
/// (`.rigger/keeper.out`, [`relaunch::left_running_lines`]), whether or not a driver holds the
/// step lock, so a reset that refuses later still takes it; inside a run it takes nothing.
///
/// WHAT THE COMMAND AROUND IT DOES WRITE TO THE LOG besides the move, stated here because this
/// function's own report used to promise an untouched log and no longer can: [`cmd_reset`] runs
/// the one-time spec-09 identity migration before EITHER mode, so on a store still filed under the
/// legacy basename namespace that migration renames its streams to the minted identity and appends
/// one `DecisionMade` recording the rename. No event is dropped, reordered, or altered in content
/// by it, and it prints its own line when it fires - but an untouched log is not what a `rigger
/// reset --runs` leaves on the one class of store the migration exists for, so the printed report
/// says what IS true instead. The migration is deliberately not gated on `--derived`:
/// `reset_runs` reads the run store [`over_the_run_store_at`] opens, scoped by `loc.identity()`,
/// so skipping it on an unmigrated store would read an empty stream and report a confident prune
/// of zero dead-run nodes - the silent no-op the migration is there to prevent, moved from one
/// mode to the other.
///
/// This is pure orchestration over single authorities: the disposition comes from the
/// run-attribution primitive ([`superseded_graph_nodes`] over `run::run_attribution` +
/// `run::live::kept`), the deletion is the graph-mutation primitive ([`Projector::prune`]),
/// and the move is the log's own
/// ([`Store::archive_episodes`](rigger::eventstore::sqlite::Store::archive_episodes)). ONE whole-stream forward read feeds the attribution AND the
/// node-id lookup (the index-keying contract `run_attribution` documents - a filtered slice
/// would misattribute); the derived node ids are then handed to the prune, and the rows the episode
/// move takes are read from the same read.
///
/// THE ARCHIVE THE LOG DID NOT WRITE (spec 315): beside an embedded log's archive that is not that
/// log's, that cannot be opened or that cannot be checked against it ([`archive_kept_out`]), judged
/// whether or not a row is due or a run is live, it says so as soon as it has read the log, moves
/// nothing, and does the rest. The line it said is the answer, for [`cmd_reset`] to end the command on; `None` where it kept no archive out.
fn reset_runs(
    loc: &StoreLocation,
    selection: &StoreSelection,
    env: &ResetEnv,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    relaunch::print_left_running(&mut relaunch::left_running_lines(&loc.dir));
    // The private pruned copy a rebuild's stopped swap left is a graph file with no other reaper
    // but the next rebuild: removed before the prune, whether or not the graph goes on to refuse
    // it, and kept, naming the lock's holder, while another holds the rebuild lock (spec 101).
    let graph_db = loc.file("graph.db");
    let copy = contextgraph::sqlite::rebuild::pruned_copy("graph.db");
    match Projector::forget_stale_copy(&graph_db)? {
        contextgraph::sqlite::rebuild::StaleCopy::Absent => {}
        contextgraph::sqlite::rebuild::StaleCopy::Removed => println!(
            "reset --runs: removed {copy}, the pruned copy a rebuild's stopped swap left beside graph.db"
        ),
        contextgraph::sqlite::rebuild::StaleCopy::InUse => println!(
            "reset --runs: kept {copy}: {}",
            contextgraph::sqlite::rebuild::REBUILD_IN_PROGRESS
        ),
    }
    over_the_run_store_at(loc, selection, |store| {
        // ONE whole-stream forward read: it feeds BOTH the attribution and the per-index node-id
        // lookup inside `superseded_graph_nodes`, honoring run_attribution's whole-stream contract.
        let events = the_run_log(store)?;
        // Said here, before a graph that refuses or a later mode that does can end the command.
        let kept_out = (selection.is_sqlite())
            .then(|| archive_kept_out(&loc.record()))
            .flatten()
            .map(|why| format!("reset --runs: moves no episode row: {why}"));
        kept_out.iter().for_each(|line| println!("{line}"));
        let drop = superseded_graph_nodes(&events);
        // Spec 41: the retention cutoff for the superseded-edge reclamation - the first start of the
        // SAME kept runs the node drop-set is derived against. `None` (a legacy store
        // with no run) reclaims no edge, so LIVE and recent history are both untouched.
        let boundary = superseded_edge_boundary(&events);

        let graph = open_graph(loc, &loc.identity()?, selection, "reset --runs")?;
        // The probe's step lock is held until the close, the reap and the episode move return, so
        // no `rigger run` of this clone starts against a run this reset is closing, an item it is
        // deleting or a log it is moving rows of; the graph prune below takes no part in it.
        let probe = live_writer_facts(loc, selection, env, &events, DriversOf::ThisClone)?;
        // A driver holding the step lock may be the relaunched one still writing its output.
        if !probe.facts.step_lock_held && relaunch::forget_driver_output(&loc.dir)? {
            println!(
                "reset --runs: removed {}, the output of the driver a check last relaunched",
                relaunch::DRIVER_OUTPUT_FILE
            );
        }
        close_landed_units(loc, store, &graph, &events, &probe.facts)?;
        match ReapDesk::of(loc, env) {
            Ok(Some(desk)) => {
                reap_review_trees(&desk, &probe.facts);
                reap_project_items(loc, store, selection, &desk, &probe.facts)?;
            }
            Ok(None) => {}
            Err(why) => println!("reset --runs: {why}"),
        }
        let others = driving_clones(loc, selection, env, DriversOf::OtherClones);
        let moved = match episode_move_refusal(selection, &probe.facts, &others) {
            Some(refusal) => vec![refusal],
            None if kept_out.is_some() => Vec::new(),
            None => match runscope::live::ended_rows(&events, clone_is_gone) {
                Some(ended) => move_episodes(loc, &ended)?,
                None => Vec::new(),
            },
        };
        moved.iter().for_each(|line| println!("{line}"));
        std::mem::drop(probe);
        let removed = graph.prune(&drop, boundary)?;
        // Compact the projection file so the prune reclaims DISK, not just rows (spec 46, criterion
        // 3): the deletes free pages inside graph.db that SQLite retains on a freelist, so without
        // a VACUUM the file stays as LARGE on disk as before even though the dead rows are gone.
        // VACUUM reclaims disk ONLY - it changes no query result and gives no query or fold
        // speedup; it rebuilds only the rebuildable projection, never the event log.
        let reclaimed = match graph.compact()? {
            Some(bytes) => format!("reclaimed {bytes} byte(s) on disk"),
            None => format!(
                "a concurrent reader held its write-ahead log through {}, so the freed pages \
                 land at the next checkpoint and the bytes reclaimed are unmeasured",
                rigger::sqlite::truncate_bound()
            ),
        };
        println!(
            "reset --runs: {} from the context graph, then compacted the graph file ({reclaimed}) \
             - every lesson, each clone's newest run, and every live edge are preserved. Besides the \
             episode move, which prints its own lines, this prune deletes no event from the log. \
             The one other thing `rigger reset` writes there is the one-time identity \
             migration it runs first: on a store still under the legacy basename namespace that \
             renames its streams and records one DecisionMade, and it prints its own line when it \
             does",
            operator_lines::pruned_line(removed.nodes, removed.superseded_edges),
        );
        Ok(kept_out)
    })
}

/// Why `reset --runs` moves no episode row, or `None` when it may: a server-backed log keeps its
/// episodes, since the move removes rows of the embedded store's file, and with that store a run of
/// this clone that some fact of [`LiveWriterFacts`] shows live keeps them, named by each fact that
/// holds, and so does the driver of each of the `others`, the clones it names by their roots.
/// An archive the move must keep out of is [`archive_kept_out`]'s to say, live run or none.
fn episode_move_refusal(
    selection: &StoreSelection,
    facts: &LiveWriterFacts,
    others: &[PathBuf],
) -> Option<String> {
    if let StoreSelection::Server(_) = selection {
        return Some(format!(
            "reset --runs: the episode move removes rows of the event log, a mechanic of the \
             embedded {RIGGER_DIR}/events.db store, so this server-backed log keeps its episodes"
        ));
    }
    let mut reasons = facts.reasons();
    reasons.extend(others.iter().map(|clone| {
        format!(
            "a `rigger run` of another clone, {}, may be advancing its run on this record: its \
             driver registration heartbeat within the last {}s",
            clone.display(),
            rigger::registry::DEFAULT_IDLE_MS / 1000,
        )
    }));
    (!reasons.is_empty()).then(|| {
        format!(
            "reset --runs: moved no episode row, since {}",
            run_is_live(&reasons)
        )
    })
}

/// Move the episodic rows of the run stream at the positions `ended`, the ended runs' rows
/// ([`runscope::live::ended_rows`]), from the log to its [`EPISODE_ARCHIVE`] file, beside it wherever the clone's record is,
/// which seals them, and with them the rows of an archive from before it was sealed, whether or not one
/// of the log is due ([`Store::archive_episodes`](rigger::eventstore::sqlite::Store::archive_episodes)), then
/// reclaim the space the log's file holds free against its size on disk before the move, and
/// answer [`moved_lines`] and [`reclamation_lines`]. A move that stops is the error that ends the
/// reset, naming what it left and that a rerun completes it.
///
/// [`EPISODE_ARCHIVE`]: rigger::retention::EPISODE_ARCHIVE
fn move_episodes(
    loc: &StoreLocation,
    ended: &[rigger::eventstore::Position],
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let store = open_sqlite_store(&loc.record())?;
    let before = store.bytes_on_disk();
    let archive = loc.archive_named();
    let archived = store
        .archive_episodes(
            &archive_beside(&loc.record()),
            &loc.identity()?,
            conductor::STREAM,
            ended,
        )
        .map_err(|e| {
            format!(
                "reset --runs: the episode move stopped: {e}. Each due row is in the log, in \
                 {archive} or in both, and rerunning the reset once the fault named above is \
                 cleared completes the move"
            )
        })?;
    let mut lines = moved_lines(&archive, &archived);
    lines.extend(reclamation_lines(
        "reset --runs",
        &store.reclaim_space(before),
    ));
    Ok(lines)
}

/// The lines that say what the episode move `archived` did with the archive named `archive`: what it
/// moved there and, where that file could not be compacted after it, why not.
fn moved_lines(archive: &str, archived: &rigger::eventstore::sqlite::Archived) -> Vec<String> {
    let moved = format!(
        "reset --runs: moved {} of {} episode row(s) of ended runs to {archive}",
        archived.moved, archived.due
    );
    let failed = archived.compaction_error.iter();
    std::iter::once(moved)
        .chain(failed.flat_map(|err| not_compacted_lines("reset --runs", archive, err)))
        .collect()
}

/// Close the hand-landed units of this clone's own run ([`runscope::live::own_records`]), whichever run
/// is the newest on the record and whichever other clone's driver is alive on it: when nothing
/// drives this clone's run ([`LiveWriterFacts::driver_dead`]) and every spawn of the run has ended on a real result
/// ([`rigger::liveness::unended_spawns`], the one authority the run teardown reads too), record
/// the `UnitIntegrated` the conductor never minted for every unit whose branch work is landed on
/// its run's item ([`conductor::current_run_item`], read by
/// [`rigger::worktree::landed_branch_tip`]); an item that does not exist has nothing landed on it. A run the operator finished by hand
/// otherwise stays "working" forever, because only the conductor mints that event and `rigger
/// emit` refuses it. Appends only - no event is deleted or rewritten - and a live run is never
/// touched. The reap [`reset_runs`] runs next re-reads the stream, so a unit this closes counts
/// toward its run reading done there, and with no driver of this clone alive deletes an item whose last run is
/// done and landed ([`item_landed`]), with its clean, unheld tree and any file git ignores in it,
/// naming each item it keeps and why; it also judges each `rigger-item-` directory under the
/// scratch root that no item names, removing one at which git lists no tree of this repository
/// and that holds no `.git`, no file and no process, and naming each other with what this
/// repository's git reports there, leaving it for the operator ([`reap_project_items`]).
///
/// A spawn that has not ended is resumed whatever its marker says: one with no result stays in
/// the pending wave, and one answered only by a liveness fault is hung - a relaunched driver
/// launches it again - so closing its unit would hand a relaunched driver a spawn of an
/// integrated unit. A pending spawn leaves the landed units open silently; a hung one leaves them
/// open naming each with the hung spawns and their remedy, a real result recorded with `rigger
/// result`. The spawns are read before the liveness test, so a spawn event the log
/// cannot decode fails the command rather than reading as "nothing awaits".
fn close_landed_units(
    loc: &StoreLocation,
    store: &dyn EventStore,
    graph: &Projector,
    events: &[Event],
    facts: &LiveWriterFacts,
) -> Res {
    let own = runscope::live::own_records(events, &clone_stamp(loc));
    let unended = rigger::liveness::unended_spawns(&own)?;
    if !unended.pending.is_empty() || !facts.driver_dead() {
        return Ok(());
    }
    let run = ledger::project(&own)?;
    let repo = loc.repo_root();
    let item = conductor::current_run_item(&own);
    let item_ref = format!("refs/heads/{item}");
    let landed = landed_units(&run, |branch| {
        rigger::worktree::landed_branch_tip(&repo, branch, &item_ref)
    });
    let run_id = runscope::current_run_id(&own).unwrap_or_default();
    if !unended.hung.is_empty() {
        let hung = rigger::liveness::halt_reason(&unended.hung);
        for (unit, tip) in &landed {
            println!(
                "reset --runs: left unit {unit:?} of run {run_id} open although its branch tip \
                 {tip} is landed on {item}: {hung}"
            );
        }
        return Ok(());
    }
    let closing = landed
        .iter()
        .map(|(unit, tip)| {
            let body = serde_json::json!({"id": unit, "commit": tip, "by": "operator"});
            Ok(Event::new(
                ledger::TYPE_UNIT_INTEGRATED,
                serde_json::to_vec(&body)?,
            ))
        })
        .collect::<Result<Vec<Event>, serde_json::Error>>()?;
    let done = rigger::ingest::folding_into(store, Some(graph), &stderr_line).append_and_fold(
        conductor::STREAM,
        ExpectedRevision::Any,
        &closing,
    )?;
    let lost = fold_loss_clause(&done.fold);
    for (unit, tip) in &landed {
        println!(
            "{}{lost}",
            operator_lines::closed_unit_line(unit, &run_id, tip, &item)
        );
    }
    Ok(())
}

/// The units of `run` that have not integrated but whose branch `landed_tip` reports landed,
/// as `(unit, tip)` in the run's unit order. Pure over the injected landing oracle.
fn landed_units(
    run: &RunState,
    landed_tip: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    run.units
        .values()
        .filter(|u| u.status != ledger::Status::Integrated && !u.branch.is_empty())
        .filter_map(|u| landed_tip(&u.branch).map(|tip| (u.id.clone(), tip)))
        .collect()
}

/// Where `reset --runs` reaps: the repository its store's owning root lies in, resolved once for
/// the review trees ([`reap_review_trees`]) and the items ([`reap_project_items`]).
struct ReapDesk {
    /// The main checkout.
    main: PathBuf,
    /// The git top-level of the worktree the owning root lies in.
    toplevel: String,
    /// The scratch root this process resolves for it ([`marker_root`]).
    scratch: String,
}

impl ReapDesk {
    /// The desk of the store `loc`, `None` where it lies in no repository, so no item and no review
    /// tree can exist; an error in git's words where git refuses to read one.
    fn of(loc: &StoreLocation, env: &ResetEnv) -> Result<Option<Self>, String> {
        let site = Site::of(Path::new(&loc.repo_root()));
        let Some(main) = site.main_root()? else {
            return Ok(None);
        };
        let toplevel = site.toplevel()?;
        let scratch = marker_root(&toplevel, &env.workdir);
        Ok(Some(Self {
            main,
            toplevel,
            scratch,
        }))
    }
}

/// `reset --runs`' removal of the review trees a stopped gate left (spec 312), with their branches
/// ([`rigger::worktree::remove_review_trees`]), printing each line as `reset --runs: <line>`. No item
/// is judged here, so the store need not lie at the repository's top. A tree a process holds stays,
/// naming it. While `facts` show this clone's run live it removes none, since a review may be running
/// in one, nor in a gate, whose fenced store ([`store_fence`]) says nothing of the project's driver,
/// and says so in one line where a review branch exists.
fn reap_review_trees(desk: &ReapDesk, facts: &LiveWriterFacts) {
    let say = |line: &str| println!("reset --runs: {line}");
    let main = desk.main.to_string_lossy();
    let refusal = if store_fence().is_some() {
        Some(
            "this store is a gate's own and does not tell whether the project's run is live"
                .to_string(),
        )
    } else {
        (!facts.driver_dead()).then(|| run_is_live(&facts.reasons()))
    };
    if let Some(why) = refusal {
        if rigger::worktree::review_branches(&main).is_ok_and(|branches| !branches.is_empty()) {
            say(&format!("removed no review tree, since {why}"));
        }
        return;
    }
    let held = |tree: &str| held_by("it", &rigger::holders::processes_holding(Path::new(tree)));
    rigger::worktree::remove_review_trees(&main, &desk.scratch, &held, &mut |line| say(line));
}

/// Why a step of `reset --runs` does nothing beside a live run, by the `reasons` it reads as live.
fn run_is_live(reasons: &[String]) -> String {
    format!("a run is live: {}", reasons.join("; "))
}

/// Which processes hold `what`: each of `holders`, by pid and command, or `None` with no holder.
fn held_by(what: &str, holders: &[u32]) -> Option<String> {
    let line = |&pid: &u32| {
        // On one line, whatever a script given as an argument holds.
        let command = rigger_domain::reply::normalize_ws(&rigger::os_process::command(pid));
        format!("{what} is held by process {pid} ({command})")
    };
    let lines: Vec<String> = holders.iter().map(line).collect();
    (!lines.is_empty()).then(|| lines.join(", "))
}

/// `reset --runs`' reap of this project's items ([`reap_items`]), printing each line as `reset
/// --runs: <line>`. Its repository is that of `desk` ([`ReapDesk`]). It judges nothing
/// while `facts` show this clone's run live, nor where the owning root, its git top-level and the main
/// checkout are not one path (a store below its repository's top, or in a linked worktree), and
/// then says one line why when an item exists. Otherwise it re-reads the whole run stream from
/// `store`, so a unit [`close_landed_units`] just closed counts, beside what an earlier reset moved to
/// the archive of the records that say whether a run is done ([`runscope::landing::DONE_TYPES`]), so an
/// ended run is judged by its plan and its end-of-run gates too (beside an archive that cannot be
/// read no item is judged, and one line says why when an item exists). It reaps over the main checkout
/// and the scratch root of `desk`; only there, with
/// or without an item, is a `rigger-item-` directory no item names judged (spec 169), while an
/// item's tree is found under whatever root its run kept it (spec 224). The items are this clone's
/// repository's, so the records of another clone's runs, but for the landings on record, are left out
/// of what judges them ([`judges_items_of`]).
fn reap_project_items(
    loc: &StoreLocation,
    store: &dyn EventStore,
    selection: &StoreSelection,
    desk: &ReapDesk,
    facts: &LiveWriterFacts,
) -> Res {
    let say = |line: String| println!("reset --runs: {line}");
    let owner = loc.repo_root();
    let ReapDesk {
        main,
        toplevel,
        scratch,
    } = desk;
    let desk = main.to_string_lossy();
    let paths = [Path::new(&owner), Path::new(toplevel), main].map(canonical_or_spelled);
    let refusal = if !facts.driver_dead() {
        Some(format!(
            "judged no item, since {}",
            run_is_live(&facts.reasons())
        ))
    } else if paths.iter().any(|path| *path != paths[0]) {
        Some(format!(
            "judged no item, since the store's owning root {owner}, its git top-level \
             {toplevel} and the main checkout {desk} are not one path, and the reap judges \
             items only where they are"
        ))
    } else {
        None
    };
    let refuse = |refusal: String| match rigger::worktree::item_branches(&desk) {
        Ok(items) if items.is_empty() => {}
        Ok(_) => say(refusal),
        Err(e) => say(e.to_string()),
    };
    if let Some(refusal) = refusal {
        refuse(refusal);
        return Ok(());
    }
    let clone = clone_stamp(loc);
    let done = rigger::eventstore::TypeSelection::Only(&runscope::landing::DONE_TYPES);
    let live = the_run_log(store)?;
    let (mut events, archive) =
        joined_with_archive(&loc.record(), selection, live, None, |store| {
            store.read_stream_typed(conductor::STREAM, 0, done)
        });
    if let Archive::Unreadable { reason } = archive {
        refuse(format!("judged no item, since {reason}"));
        return Ok(());
    }
    events.retain(|e| judges_items_of(&clone, e));
    reap_items(&desk, scratch, &events, say);
    Ok(())
}

/// THE REAP (spec 163): every item branch of `desk`, the main checkout, in name order, is deleted
/// when its last run is done and landed ([`item_landed`], over `events`, this clone's runs' part of
/// the run stream and every landing on it), with its tree, under `scratch` or any other root its run
/// kept it (spec 224), when that is clean and held by no process
/// ([`rigger::worktree::remove_clean_worktree_at`]). Its last step judges each `rigger-item-`
/// directory under `scratch` that no item it kept names ([`name_unnamed_item_dirs`], spec 169), so
/// a leftover at the name of an item just deleted is judged too. `say` takes git's words alone when
/// the items cannot be read, and nothing is judged then; every other line names an item, a
/// `rigger-item-` directory no item names or the path in one that a read or a removal failed on, the scratch
/// root a walk failed on, an entry whose type could not be read, or the desk whose worktree list
/// git refused, and what was done or why. With no item the reap names only the unnamed
/// directories. It deletes no unit branch, makes no tree, reaps no process, forces nothing and
/// writes no event.
fn reap_items(desk: &str, scratch: &str, events: &[Event], mut say: impl FnMut(String)) {
    let mut items = match rigger::worktree::item_branches(desk) {
        Ok(items) => items,
        Err(e) => return say(e.to_string()),
    };
    items.retain(|item| {
        let reaped = reap_item(desk, scratch, events, item);
        say(match &reaped {
            Ok(tip) => operator_lines::item_deleted_line(item, tip),
            Err(why) => operator_lines::item_kept_line(item, why),
        });
        reaped.is_err()
    });
    name_unnamed_item_dirs(desk, scratch, &items, say);
}

/// One item of [`reap_items`]: its judged tip once its tree and its branch are gone, or why it is
/// kept. Its tree is the one git lists with the item checked out in a directory named
/// [`item_tree_name`](rigger::spawn::item_tree_name), under whatever scratch root its run was
/// started with; a tree of any other name on the item is a person's and is never touched, git then
/// refusing the branch. With no such tree, anything at that name under `scratch`, or where git
/// lists a tree of that name off the item, keeps the item.
fn reap_item(desk: &str, scratch: &str, events: &[Event], item: &str) -> Result<String, String> {
    let tip = item_landed(desk, item, events)?;
    let name = rigger::spawn::item_tree_name(desk, item);
    let words = |e: rigger::worktree::Error| e.to_string();
    let trees = rigger::worktree::registered_trees_named(desk, &name).map_err(words)?;
    let on_item = trees.iter().find(|(_, on)| on.as_deref() == Some(item));
    if let Some((tree, _)) = on_item {
        let held = rigger::worktree::remove_clean_worktree_at(desk, tree).map_err(words)?;
        if let Some(why) = held_by(&format!("its tree {tree}"), &held) {
            return Err(why);
        }
    } else {
        let there = std::iter::once(format!("{scratch}/{name}"))
            .chain(trees.into_iter().map(|(tree, _)| tree))
            .find(|tree| std::fs::symlink_metadata(tree).is_ok());
        if let Some(tree) = there {
            return Err(format!(
                "{tree} is there but git has not the item checked out there; git -C {desk} \
                 worktree remove {tree} removes it, refusing in git's words one holding \
                 uncommitted work, and where git answers '{tree}' is not a working tree, rm -r \
                 {tree} removes it once nothing in it is wanted"
            ));
        }
    }
    rigger::worktree::delete_branch_at(desk, item, &tip).map_err(words)?;
    Ok(tip)
}

/// THE UNNAMED DIRECTORIES (spec 169), [`reap_items`]' last step: each directory directly under
/// `scratch` whose name starts with [`ITEM_TREE_PREFIX`](rigger::spawn::ITEM_TREE_PREFIX) and
/// that none of `items`, the items of `desk` the reap kept, names
/// ([`item_tree_name`](rigger::spawn::item_tree_name)) is judged, in name order, and `say` takes
/// one line for it. A link, a file, a directory an item names and any other name are passed
/// over.
///
/// The line names the directory, says no item names it and what this repository's git lists
/// there ([`rigger::worktree::listed_at`]: a tree, a tree with git's `locked` or `prunable`
/// mark, or no tree), and that rigger leaves it for the operator to judge. One directory is
/// removed instead, its line saying so: one git lists no tree at, with nothing at its `.git` (a
/// link there is not followed), holding nothing but directories (links not followed) and held
/// by no process ([`processes_holding`](rigger::holders::processes_holding), read after the walk
/// and before the first removal). Its directories go deepest first, each by a removal that
/// refuses a directory that gained an entry. `dir` already gone when it is read or removed
/// counts as removed, another reset having got there first.
///
/// An OS error is one line, `<path>: <its words>`. A scratch root that cannot be read is that
/// line and ends the pass, one that does not exist ending it silently. Each other error is its
/// line and the pass goes on to the next entry or directory: the scratch root for an entry of it
/// that cannot be read, an entry whose type cannot be read, and, in a directory git lists no
/// tree at, its `.git`, the directory a walk could not read or the one a removal failed on,
/// after which nothing more of that directory is removed. A worktree list git refuses is one
/// line, `<desk>: ` and the last line git said, and no further directory is judged.
///
/// It deletes no branch, removes no judged directory this repository's git lists a tree at, prints
/// no command, runs no git command in a judged directory, reaps no process and writes no event.
/// Git is asked about the judged directory alone: one holding only directories goes even where git
/// still lists a tree at an empty directory inside it.
fn name_unnamed_item_dirs(
    desk: &str,
    scratch: &str,
    items: &[String],
    mut say: impl FnMut(String),
) {
    let not_found = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let entries = match std::fs::read_dir(scratch) {
        Ok(entries) => entries,
        Err(e) if not_found(&e) => return,
        Err(e) => return say(format!("{scratch}: {e}")),
    };
    let named: Vec<String> = items
        .iter()
        .map(|item| rigger::spawn::item_tree_name(desk, item))
        .collect();
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                say(format!("{scratch}: {e}"));
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(rigger::spawn::ITEM_TREE_PREFIX) || named.contains(&name) {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => dirs.push(entry.path()),
            Ok(_) => {}
            Err(e) => say(format!("{}: {e}", entry.path().display())),
        }
    }
    dirs.sort();
    // Whether `dir`, which git lists no tree at, was removed: it is when nothing is at its
    // `.git`, it holds nothing but directories and no process holds it. The error is the path
    // a read or a removal failed on.
    let remove_if_empty = |dir: &Path| -> Result<bool, (PathBuf, std::io::Error)> {
        let dot_git = dir.join(".git");
        match std::fs::symlink_metadata(&dot_git) {
            Ok(_) => return Ok(false),
            Err(e) if not_found(&e) => {}
            Err(e) => return Err((dot_git, e)),
        }
        // Level order, so every directory comes before those it holds, and a file beside a
        // directory that cannot be read keeps `dir` before that directory is read.
        let mut found = vec![dir.to_path_buf()];
        let mut read = 0;
        while read < found.len() {
            let at = found[read].clone();
            read += 1;
            let listing =
                std::fs::read_dir(&at).and_then(|entries| entries.collect::<Result<Vec<_>, _>>());
            let mut held = match listing {
                Ok(held) => held,
                Err(e) if at == dir && not_found(&e) => return Ok(true),
                Err(e) => return Err((at, e)),
            };
            held.sort_by_key(std::fs::DirEntry::file_name);
            for entry in held {
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => found.push(entry.path()),
                    Ok(_) => return Ok(false),
                    Err(e) => return Err((entry.path(), e)),
                }
            }
        }
        if !rigger::holders::processes_holding(dir).is_empty() {
            return Ok(false);
        }
        for path in found.iter().rev() {
            match std::fs::remove_dir(path) {
                Err(e) if path != dir || !not_found(&e) => return Err((path.clone(), e)),
                _ => {}
            }
        }
        Ok(true)
    };
    let (tree, no_tree) = (
        "git lists a tree of this repository there",
        "git lists no tree of this repository there",
    );
    let left = "rigger leaves it for the operator to judge";
    for dir in dirs {
        let judged = match rigger::worktree::listed_at(desk, &dir.to_string_lossy()) {
            Ok(Some(None)) => Ok(format!("{tree}; {left}")),
            Ok(Some(Some(mark))) => Ok(format!("{tree}, {mark}; {left}")),
            Ok(None) => remove_if_empty(&dir).map(|removed| {
                if removed {
                    format!("{no_tree} and it held no .git and no file; it is removed")
                } else {
                    format!("{no_tree}; {left}")
                }
            }),
            Err(e) => {
                let refusal = e.to_string();
                let words = refusal.lines().rev().find(|line| !line.trim().is_empty());
                return say(format!("{desk}: {}", words.unwrap_or_default()));
            }
        };
        say(match judged {
            Ok(state) => format!("{}: no item names it; {state}", dir.display()),
            Err((path, e)) => format!("{}: {e}", path.display()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::{metrics, spawn, store_identity, Namespaced};
    use super::*;
    use crate::test_support::ev;
    use crate::test_support::RecordsRead;
    use rigger::registry::{Writer, DEFAULT_IDLE_MS};

    /// Spec 21, unit 2: the drop-set derivation `rigger reset --runs` hands to the prune. It
    /// reuses the SINGLE run-attribution authority (`run_attribution` + `live::kept`), so a
    /// SUPERSEDED run's decision/finding AND a PRE-BOUNDARY one (recorded before the first
    /// `RunStarted`) are both dropped, while every `LessonLearned` (even a pre-boundary one) and
    /// the ACTIVE run's decisions/findings are preserved. Index-keyed off the whole forward
    /// stream, mapping each dropped index back to its event body's id; sorted + de-duplicated.
    ///
    /// Two hazards are pinned here that the naive skip-live-index derivation gets wrong:
    /// - KEEP INVARIANT under cross-run id reuse: `shared-d` is recorded in BOTH the dead run
    ///   r1 AND the active run r2, so its dead-run index is a drop candidate while its
    ///   active-run index is live. The one graph node must be PRESERVED - the drop set is the
    ///   candidates MINUS the active run's node ids, not merely the non-live indices.
    /// - SENTINEL arm: a dead-run decision with an EMPTY id and one with a MALFORMED (non-JSON)
    ///   body must be SKIPPED (`graph_node_id` returns `None`), never panicking and never
    ///   contributing a bogus id to the drop set.
    #[test]
    fn superseded_graph_nodes_drops_dead_runs_and_preboundary_keeping_lessons_active_and_reused_ids(
    ) {
        fn run_started(run: &str) -> Event {
            ev(
                runscope::TYPE_RUN_STARTED,
                &format!(r#"{{"run":"{run}","criteria":["crit"]}}"#),
            )
        }
        let events = vec![
            // Pre-boundary (before any RunStarted): decision + finding DROP, lesson KEEPS.
            ev(contextgraph::TYPE_DECISION_MADE, r#"{"id":"pre-d"}"#),
            ev(contextgraph::TYPE_REVIEW_FINDING, r#"{"id":"pre-f"}"#),
            ev(contextgraph::TYPE_LESSON_LEARNED, r#"{"id":"pre-lesson"}"#),
            run_started("r1"),
            // Superseded run r1: decision + finding DROP, lesson KEEPS.
            ev(contextgraph::TYPE_DECISION_MADE, r#"{"id":"r1-d"}"#),
            ev(contextgraph::TYPE_REVIEW_FINDING, r#"{"id":"r1-f"}"#),
            ev(contextgraph::TYPE_LESSON_LEARNED, r#"{"id":"r1-lesson"}"#),
            // A decision id reused across runs, recorded here in the DEAD run r1 first.
            ev(contextgraph::TYPE_DECISION_MADE, r#"{"id":"shared-d"}"#),
            // Sentinel arms in the dead run: an empty id and a malformed (non-JSON) body must
            // be skipped, never dropped and never panicking.
            ev(contextgraph::TYPE_DECISION_MADE, r#"{"id":""}"#),
            ev(contextgraph::TYPE_REVIEW_FINDING, "not json at all"),
            run_started("r2"),
            // Active run r2: decision + finding KEEP, lesson KEEPS.
            ev(contextgraph::TYPE_DECISION_MADE, r#"{"id":"r2-d"}"#),
            ev(contextgraph::TYPE_REVIEW_FINDING, r#"{"id":"r2-f"}"#),
            ev(contextgraph::TYPE_LESSON_LEARNED, r#"{"id":"r2-lesson"}"#),
            // The SAME reused id recorded again in the ACTIVE run r2: the node must survive.
            ev(contextgraph::TYPE_DECISION_MADE, r#"{"id":"shared-d"}"#),
        ];

        let drop = superseded_graph_nodes(&events);
        assert_eq!(
            drop,
            vec!["pre-d", "pre-f", "r1-d", "r1-f"],
            "exactly the dead-run + pre-boundary decisions/findings, sorted; lessons, the active \
             run (r2), a cross-run-reused id, and malformed/empty-id events are all preserved"
        );
    }

    /// Spec 41: the retention cutoff `rigger reset --runs` hands to the extended prune for the
    /// superseded-edge reclamation. It is the ACTIVE run's `RunStarted` `valid_from` in the graph's
    /// nanosecond-since-epoch time base (an edge's stored `valid_to`), derived from the SAME
    /// `run::live::kept` runs the node drop-set uses - so a superseded edge retired before the
    /// active run is reclaimed and one retired during it is kept. With NO run started (a legacy
    /// store) it is `None`, so nothing is reclaimed and LIVE plus recent history are both untouched.
    #[test]
    fn superseded_edge_boundary_is_the_active_runs_start_or_none_without_a_run() {
        use std::time::{Duration, UNIX_EPOCH};
        fn event_at(type_: &str, data: &str, secs: u64) -> Event {
            Event::new(type_, data.as_bytes().to_vec())
                .with_valid_from(UNIX_EPOCH + Duration::from_secs(secs))
        }
        let run_started = runscope::TYPE_RUN_STARTED;
        let decision = contextgraph::TYPE_DECISION_MADE;

        // No RunStarted at all (a legacy store): no boundary, so the reclamation is skipped entirely.
        let legacy = vec![event_at(decision, r#"{"id":"d0"}"#, 50)];
        assert_eq!(
            superseded_edge_boundary(&legacy),
            None,
            "with no run started there is no boundary - nothing is reclaimed"
        );

        // Two runs: the cutoff is the LATEST (active) run's start (300s), NOT the prior run's (100s),
        // so an edge superseded during run r1 (before 300s) is reclaimable and r2's own is retained.
        let events = vec![
            event_at(run_started, r#"{"run":"r1","criteria":["crit"]}"#, 100),
            event_at(decision, r#"{"id":"r1-d"}"#, 150),
            event_at(run_started, r#"{"run":"r2","criteria":["crit"]}"#, 300),
            event_at(decision, r#"{"id":"r2-d"}"#, 350),
        ];
        assert_eq!(
            superseded_edge_boundary(&events),
            Some(Duration::from_secs(300).as_nanos() as i64),
            "the boundary is the active run's RunStarted valid_from in the edge time base (nanos)"
        );
    }

    /// Spec 43, criterion 4 (CONSUMERS ARE UNAFFECTED). The graph fold de-noises to the target
    /// project: it stopped projecting the loop's own run machinery (the agent / unit / gate NODES,
    /// the `agent --TOUCHES--> file` edge, and the agent-attribution edges). This test proves the
    /// three named functional consumers produce the SAME result before and after that de-noise,
    /// because NONE of them reads a dropped node - each reads a substrate the fold change never
    /// touches:
    ///
    ///   * `metrics::project` folds the EVENT LOG. The de-noise removed the graph NODES for
    ///     `GateVerdict` / `UnitStarted` / `UnitIntegrated`, but those EVENTS still stand in the
    ///     log, and metrics reads them from there (it never receives a `RecordFold`), so its counts
    ///     are unmoved.
    ///   * run pruning (`superseded_graph_nodes` -> `Projector::prune`) derives its drop set from
    ///     the EVENT LOG through the one `run::run_attribution` authority, which attributes ONLY
    ///     decisions / findings / lessons - never a `UnitStarted` / `FileTouched` / `GateVerdict`.
    ///     So no machinery id can enter the drop set, the derivation is byte-identical whether or
    ///     not the machinery events are present, and pruning the de-noised graph (which has no
    ///     machinery nodes) still drops exactly the dead-run content and keeps the active run's.
    ///   * blast radius grounds over the CODE cross-reference (here the always-available `Grep`
    ///     default over the source tree; the `symbols` grounder likewise reads its symbol index) -
    ///     never the context graph - so a graph-only change cannot alter a radius.
    ///
    /// This owns the safe-consumer guarantee; it deliberately does NOT re-assert content survival
    /// (criterion 2 owns that). The event stream carries the machinery in its RAW production shape
    /// (a `UnitStarted` with both `id` and `unit`, a `GateVerdict` with `pass`, a `FileTouched`
    /// with `by`) - the exact payloads the log records and the de-noise now ignores.
    #[test]
    fn the_denoise_leaves_metrics_run_pruning_and_blast_radius_unaffected() {
        use rigger::grounder::{Grep, Grounder};

        // One positioned event in raw on-log JSON. Distinct positions are required: the graph fold
        // dedups on position (`INSERT OR IGNORE INTO applied`), and metrics / attribution key by
        // index, so a monotonic position per event models the real append order.
        use crate::test_support::ev_at;

        // A whole run stream spanning a DEAD run r1 and the ACTIVE run r2, each interleaving the
        // machinery the de-noise dropped (FileTouched / UnitStarted / GateVerdict / UnitIntegrated)
        // with the content (DecisionMade / ReviewFinding) and the unit lifecycle metrics folds.
        let stream = vec![
            // --- Dead run r1 ---
            ev_at(
                1,
                runscope::TYPE_RUN_STARTED,
                serde_json::json!({ "run": "r1", "criteria": ["c"] }),
            ),
            ev_at(
                2,
                contextgraph::TYPE_FILE_TOUCHED,
                serde_json::json!({ "path": "src/combat.rs", "by": "rust-engineer" }),
            ),
            ev_at(
                3,
                ledger::TYPE_UNIT_STARTED,
                serde_json::json!({ "id": "u_r1", "unit": "u_r1", "criterion": "c1", "agent": "rust-engineer", "needs": [] }),
            ),
            ev_at(
                4,
                contextgraph::TYPE_GATE_VERDICT,
                serde_json::json!({ "gate": "build", "pass": true }),
            ),
            ev_at(
                5,
                contextgraph::TYPE_DECISION_MADE,
                serde_json::json!({ "id": "d_r1", "summary": "dead-run decision", "governs": ["src/combat.rs"], "supersedes": "" }),
            ),
            ev_at(
                6,
                contextgraph::TYPE_REVIEW_FINDING,
                serde_json::json!({ "id": "f_r1", "by": "tech-lens", "unit": "u_r1", "summary": "dead-run finding", "about": ["src/combat.rs"] }),
            ),
            ev_at(
                7,
                ledger::TYPE_UNIT_STATUS,
                serde_json::json!({ "id": "u_r1", "status": "verified" }),
            ),
            ev_at(
                8,
                ledger::TYPE_UNIT_STATUS,
                serde_json::json!({ "id": "u_r1", "status": "reviewed" }),
            ),
            ev_at(
                9,
                ledger::TYPE_UNIT_INTEGRATED,
                serde_json::json!({ "id": "u_r1", "commit": "abc1" }),
            ),
            // --- Active run r2 ---
            ev_at(
                10,
                runscope::TYPE_RUN_STARTED,
                serde_json::json!({ "run": "r2", "criteria": ["c"] }),
            ),
            ev_at(
                11,
                contextgraph::TYPE_FILE_TOUCHED,
                serde_json::json!({ "path": "src/combat.rs", "by": "rust-engineer" }),
            ),
            ev_at(
                12,
                ledger::TYPE_UNIT_STARTED,
                serde_json::json!({ "id": "u_r2", "unit": "u_r2", "criterion": "c1", "agent": "rust-engineer", "needs": [] }),
            ),
            ev_at(
                13,
                contextgraph::TYPE_GATE_VERDICT,
                serde_json::json!({ "gate": "clippy", "pass": true }),
            ),
            ev_at(
                14,
                contextgraph::TYPE_DECISION_MADE,
                serde_json::json!({ "id": "d_r2", "summary": "active-run decision", "governs": ["src/combat.rs"], "supersedes": "" }),
            ),
            ev_at(
                15,
                ledger::TYPE_UNIT_STATUS,
                serde_json::json!({ "id": "u_r2", "status": "verified" }),
            ),
            ev_at(
                16,
                ledger::TYPE_UNIT_STATUS,
                serde_json::json!({ "id": "u_r2", "status": "reviewed" }),
            ),
            ev_at(
                17,
                ledger::TYPE_UNIT_INTEGRATED,
                serde_json::json!({ "id": "u_r2", "commit": "abc2" }),
            ),
        ];

        // ===================================================================================
        // CONSUMER 1 - metrics::project folds the EVENT LOG, machinery events and all.
        // ===================================================================================
        // The de-noise stopped projecting `GateVerdict` / `UnitStarted` / `UnitIntegrated` as graph
        // nodes, but metrics reads those events from the log - so it still tallies two started
        // units, two clean first passes, both gates, and two review approvals. Asserting the
        // headline fields (not the whole struct) keeps the pin focused on the de-noised event types
        // without coupling to the unrelated review-quality fold.
        let m = metrics::project(&stream);
        assert_eq!(
            m.units_started, 2,
            "both UnitStarted events fold from the log"
        );
        assert_eq!(
            m.first_pass_clean, 2,
            "both units integrated with no failure - metrics reads the lifecycle from the log, not the graph"
        );
        assert_eq!(
            m.gates.get("build").map(|g| (g.pass, g.fail)),
            Some((1, 0)),
            "the build GateVerdict is still folded from the log though it is no longer a graph node"
        );
        assert_eq!(
            m.gates.get("clippy").map(|g| (g.pass, g.fail)),
            Some((1, 0)),
            "the clippy GateVerdict is still folded from the log"
        );
        assert_eq!(m.units_escalated, 0, "no unit escalated");
        assert_eq!(
            m.review_approve, 2,
            "both `reviewed` statuses count as approvals"
        );
        assert_eq!(m.review_reject, 0, "no review rejected");

        // ===================================================================================
        // CONSUMER 2 - run pruning derives its drop set from the EVENT LOG.
        // ===================================================================================
        // `superseded_graph_nodes` reuses `run::run_attribution`, which attributes ONLY
        // decision / finding / lesson events - so the machinery events (a `UnitStarted` carrying an
        // `id`, a `FileTouched`, a `GateVerdict`, a `UnitIntegrated`) contribute NOTHING to the drop
        // set, and it is exactly the dead run's decision and finding.
        let drop = superseded_graph_nodes(&stream);
        assert_eq!(
            drop,
            vec!["d_r1", "f_r1"],
            "the drop set is precisely the dead run's content - no machinery id (u_r1, u_r2, build, clippy, src/combat.rs) leaks in"
        );

        // The derivation is UNAFFECTED by the machinery events' presence: stripping every
        // FileTouched / UnitStarted / GateVerdict / UnitStatus / UnitIntegrated from the stream (the
        // events the de-noise stopped projecting) leaves the drop set byte-identical. This is the
        // "same result before and after the de-noise" guarantee for the pruning consumer.
        let content_only: Vec<Event> = stream
            .iter()
            .filter(|e| {
                e.type_ == runscope::TYPE_RUN_STARTED
                    || e.type_ == contextgraph::TYPE_DECISION_MADE
                    || e.type_ == contextgraph::TYPE_REVIEW_FINDING
                    || e.type_ == contextgraph::TYPE_LESSON_LEARNED
            })
            .cloned()
            .collect();
        assert_eq!(
            superseded_graph_nodes(&content_only),
            drop,
            "removing the machinery events does not change the pruning drop set - it reads only the run windows and the content ids"
        );

        // End-to-end: fold the whole run into the DE-NOISED graph (which projects no machinery
        // node), then run the real prune. It still drops exactly the dead-run content and keeps the
        // active run's decision plus the code it governs.
        let graph = Projector::open(":memory:", "test").unwrap();
        crate::test_support::folds_each(&graph, &stream);
        let boundary = superseded_edge_boundary(&stream);
        graph.prune(&drop, boundary).unwrap();

        let g = graph
            .subgraph(
                &[
                    "d_r1".to_string(),
                    "f_r1".to_string(),
                    "d_r2".to_string(),
                    "src/combat.rs".to_string(),
                ],
                2,
            )
            .unwrap();
        assert!(
            g.nodes
                .iter()
                .any(|n| n.id == "d_r2" && n.kind == contextgraph::KIND_DECISION),
            "the active run's decision survives the prune; got {:?}",
            g.nodes.iter().map(|n| (&n.id, &n.kind)).collect::<Vec<_>>()
        );
        assert!(
            g.edges.iter().any(|e| e.rel == contextgraph::REL_GOVERNS
                && e.from == "d_r2"
                && e.to == "src/combat.rs"),
            "and its GOVERNS edge to the code it concerns survives"
        );
        assert!(
            !g.nodes.iter().any(|n| n.id == "d_r1"),
            "the dead run's decision is pruned"
        );
        assert!(
            !g.nodes.iter().any(|n| n.id == "f_r1"),
            "the dead run's finding is pruned"
        );

        // ===================================================================================
        // CONSUMER 3 - blast radius grounds over the CODE cross-reference, never the graph.
        // ===================================================================================
        // A blast radius is a function of the source tree (via the `Grep` default here, or the
        // `symbols` grounder's cross-reference index), never of the context graph - so removing
        // machinery graph nodes cannot move it. The radius of `apply_damage` covers the file that
        // defines it and the file that references it, and excludes an unrelated file.
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(
            repo.path().join("combat.rs"),
            "pub fn apply_damage(target: &mut Enemy) { target.hp -= 1; }\n",
        )
        .unwrap();
        std::fs::write(
            repo.path().join("enemy.rs"),
            "fn hit(e: &mut Enemy) { apply_damage(e); }\n",
        )
        .unwrap();
        std::fs::write(repo.path().join("audio.rs"), "pub fn play_sound() {}\n").unwrap();
        let grep = Grep {
            root: repo.path().to_string_lossy().into_owned(),
        };
        let br = grep.blast_radius("apply_damage");
        assert!(
            br.safe.iter().any(|f| f == "combat.rs"),
            "the safe radius covers the file that DEFINES apply_damage; got {:?}",
            br.safe
        );
        assert!(
            br.safe.iter().any(|f| f == "enemy.rs"),
            "and the file that REFERENCES it; got {:?}",
            br.safe
        );
        assert!(
            !br.safe.iter().any(|f| f == "audio.rs"),
            "an unrelated file is not in the radius; got {:?}",
            br.safe
        );
    }

    // --- Spec 107, criterion 16, and spec 143: what a reset SAYS about the reclamation ---

    /// The two resets whose reclamation [`reclamation_lines`] renders, each line opening with
    /// the one the operator ran.
    const LABELS: [&str; 2] = ["reset --derived", "reset --runs"];

    /// The lines [`reclamation_lines`] renders under `label` for a hand-built reclamation in the
    /// given state.
    ///
    /// `compaction_ran` and `on_disk_measured` are parameters of their own rather than inferred
    /// from `reclaimed`, as the lines read them rather than inferring them: a file that was not
    /// rewritten and a rewrite that reclaimed nothing are both `Some(0)`, and a rewrite a reader
    /// declined to let land and one over a database with no file are both a rewritten file with
    /// no number.
    fn lines_of(
        label: &str,
        compaction_ran: bool,
        reclaimed: Option<u64>,
        on_disk_measured: bool,
        failure: Option<&str>,
    ) -> Vec<String> {
        reclamation_lines(
            label,
            &rigger::eventstore::sqlite::Reclamation {
                reclaimed_bytes: reclaimed,
                compaction_ran,
                on_disk_measured,
                compaction_error: failure.map(str::to_string),
            },
        )
    }

    /// A compaction that failed AFTER the delete committed is reported, not swallowed into an
    /// error: the failure by name on one line, and on the next the two things that follow from
    /// the ordering - what the run changed is durable and a re-run is safe and retries.
    #[test]
    fn a_compaction_that_failed_after_the_deletes_is_reported_beside_the_counts() {
        for label in LABELS {
            assert_eq!(
                lines_of(label, true, None, true, Some("database or disk is full")),
                [
                    format!(
                        "{label}: the log file could NOT be compacted: database or disk is full"
                    ),
                    format!(
                        "{label}: what this run changed is committed and durable, so re-running \
                         the command is safe - and it retries the reclamation, because the space \
                         this run could not reclaim is still free in the file"
                    ),
                ],
                "{label}"
            );
        }
    }

    /// An episode move says what it moved, and where its archive could not be compacted it says that too,
    /// naming the archive, in the words a reset says it of the log.
    #[test]
    fn a_move_whose_archive_was_not_compacted_says_so_beside_what_it_moved() {
        let moved = "reset --runs: moved 2 of 3 episode row(s) of ended runs to a/episodes.db";
        let failed = [
            moved,
            "reset --runs: a/episodes.db could NOT be compacted: database or disk is full",
            "reset --runs: what this run changed is committed and durable, so re-running the command \
             is safe - and it retries the reclamation, because the space this run could not reclaim \
             is still free in the file",
        ];
        for (compaction_error, lines) in [
            (None, &failed[..1]),
            (Some("database or disk is full".to_string()), &failed[..]),
        ] {
            let archived = rigger::eventstore::sqlite::Archived {
                moved: 2,
                due: 3,
                compaction_error,
            };
            assert_eq!(moved_lines("a/episodes.db", &archived), lines);
        }
    }

    /// A file holding no free page is said to have been left as it stands: zero bytes is the
    /// measurement there, never a rewrite that reclaimed nothing.
    #[test]
    fn a_prune_that_shed_nothing_is_justified_by_this_log_not_by_when_it_was_written() {
        for label in LABELS {
            assert_eq!(
                lines_of(label, false, Some(0), true, None),
                [format!(
                    "{label}: the log file holds no reclaimable free page, so it was left as it \
                     stands rather than rewritten to reclaim nothing"
                )],
                "{label}"
            );
        }
    }

    /// "The file was left alone" is a statement about THE REWRITE, not about the row count: a
    /// pass that rewrote the file reports the bytes the log lost on disk, and never says the
    /// file was left as it stands.
    #[test]
    fn a_pass_that_deleted_nothing_but_reclaimed_space_reports_the_reclamation() {
        for label in LABELS {
            assert_eq!(
                lines_of(label, true, Some(8192), true, None),
                [format!(
                    "{label}: compacted the log file and reclaimed 8192 byte(s) on disk"
                )],
                "{label}"
            );
        }
    }

    /// An unmeasured reclamation has TWO causes, and the lines name only the one they were told
    /// about: a checkpoint a concurrent reader declined, whose pages land later, or a database
    /// with no file behind it, where there were never bytes on disk to measure.
    #[test]
    fn an_unmeasurable_database_is_not_reported_as_a_checkpoint_a_reader_declined() {
        for label in LABELS {
            assert_eq!(
                (
                    lines_of(label, true, None, false, None),
                    lines_of(label, true, None, true, None)
                ),
                (
                    vec![format!(
                        "{label}: compacted the log, which has no file behind it (an in-memory \
                         or temporary database): there are no bytes on disk to have been \
                         reclaimed, so the reclamation is unmeasured rather than zero"
                    )],
                    vec![format!(
                        "{label}: compacted the log file, but the freed pages could not be \
                         folded back into it: a concurrent reader held the write-ahead log \
                         through the checkpoint's 5 asks 50 ms apart, its bound \
                         (TRUNCATE_ATTEMPTS, TRUNCATE_BACKOFF), so they land at the next \
                         checkpoint and this run reclaimed an unmeasured amount"
                    )],
                ),
                "{label}"
            );
        }
    }

    /// A writer racing `reset --derived`'s clear of the code facts memo can leave it partial, and
    /// that is no error: GIVEN a memo of many entries and a writer adding entries until the clear
    /// returns, WHEN the clear runs, THEN it answers one line, and a clear the writer left partial
    /// names the bytes it left, measured after the delete and so not the memo's size before it,
    /// rather than saying it removed the memo. Rounds repeat until one races.
    #[test]
    fn a_writer_racing_the_memo_clear_leaves_a_line_naming_what_is_left() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        // Seeds whose size dwarfs anything the writer adds while one clear runs.
        const SEEDS: usize = 500;
        const SEED: usize = 4096;
        let before = human_size((SEEDS * SEED) as u64);
        let mut raced = false;
        for round in 0..50 {
            let root = tempfile::tempdir().unwrap();
            let memo = rigger_code_store::code::Store::new(root.path()).memo_dir();
            std::fs::create_dir_all(&memo).unwrap();
            for n in 0..SEEDS {
                std::fs::write(memo.join(format!("seeded-{n}.facts")), [b'x'; SEED]).unwrap();
            }
            let clearing = AtomicBool::new(true);
            let answer = std::thread::scope(|scope| {
                scope.spawn(|| {
                    for n in 0u64.. {
                        if !clearing.load(SeqCst) {
                            break;
                        }
                        let _ = std::fs::create_dir_all(&memo);
                        let _ = std::fs::write(memo.join(format!("written-{n}.facts")), b"entry");
                    }
                });
                let answer = clear_code_facts_memo(root.path());
                clearing.store(false, SeqCst);
                answer
            });
            let line = answer.unwrap_or_else(|| panic!("round {round}: a memo was there"));
            if line.starts_with("reset --derived: could not remove the whole code facts memo (") {
                assert!(line.ends_with(" left, which its reaper bounds"), "{line}");
                assert!(!line.contains("removed"), "{line}");
                assert!(!line.contains(&format!(" {before} left")), "{line}");
                assert!(memo.is_dir(), "round {round}: {line}");
                raced = true;
                break;
            }
            let removed = "reset --derived: removed the code facts memo (";
            assert!(line.starts_with(removed), "round {round}: {line}");
        }
        assert!(raced, "no round's writer raced the clear");
    }

    // --- Spec 71, criterion 2: COMPACTION REFUSES LIVE WRITERS (spec 101: it reads liveness) ---

    /// A live spawn `id`, its marker touched `ago` seconds back, bounded at `bound` seconds.
    fn live_spawn(id: &str, ago: u64, bound: u64) -> rigger::liveness::LiveSpawn {
        rigger::liveness::LiveSpawn {
            id: id.to_string(),
            silent_for: std::time::Duration::from_secs(ago),
            bound: std::time::Duration::from_secs(bound),
        }
    }

    use crate::test_support::{seed_registry, STEP_LOCK_REASON};

    /// The pure core: all three facts quiet is the only quiet state, and each fact alone draws
    /// exactly its own reason.
    #[test]
    fn live_writer_reasons_is_empty_only_when_all_three_facts_are_quiet() {
        assert_eq!(live_writer_reasons(false, &[], 0), Vec::<String>::new());
        assert_eq!(live_writer_reasons(true, &[], 0), vec![STEP_LOCK_REASON]);
        assert_eq!(
            live_writer_reasons(false, &[live_spawn("a/implementer#0", 12, 300)], 0).len(),
            1
        );
        assert_eq!(live_writer_reasons(false, &[], 1).len(), 1);
    }

    /// Spec 143, IN RESET --RUNS: the episode move is refused by a whole line naming why - a
    /// server-backed log first, whatever its liveness, then a live run with every reason it is
    /// live joined by `; ` - and is let through, `None`, exactly when the log is the embedded one
    /// and nothing drives a run on it, each other clone whose driver is alive named after this
    /// clone's own reasons.
    #[test]
    fn episode_move_refusal_names_each_reason() {
        const SERVER: &str = "reset --runs: the episode move removes rows of the event log, a \
                              mechanic of the embedded .rigger/events.db store, so this \
                              server-backed log keeps its episodes";
        let live = |reasons: &str| {
            Some(format!(
                "reset --runs: moved no episode row, since a run is live: {reasons}"
            ))
        };
        let facts =
            |step_lock_held: bool, spawns: &[&str], driver_registrations: usize| LiveWriterFacts {
                step_lock_held,
                live_spawns: spawns.iter().map(|id| live_spawn(id, 12, 300)).collect(),
                driver_registrations,
            };
        let server = StoreSelection::Server("esdb://127.0.0.1:2113?tls=false".to_string());
        let sqlite = StoreSelection::Sqlite;
        let registration = live_writer_reasons(false, &[], 1).remove(0);
        let spawn =
            live_writer_reasons(false, &[live_spawn("a/implementer#0", 12, 300)], 0).remove(0);
        let other = |clone: &str| {
            format!(
                "a `rigger run` of another clone, {clone}, may be advancing its run on this \
                 record: its driver registration heartbeat within the last 900s"
            )
        };
        let cases = [
            (
                "server, quiet",
                &server,
                facts(false, &[], 0),
                vec![],
                Some(SERVER.to_string()),
            ),
            (
                "server, live",
                &server,
                facts(true, &[], 1),
                vec!["/work/b"],
                Some(SERVER.to_string()),
            ),
            (
                "sqlite, step lock",
                &sqlite,
                facts(true, &[], 0),
                vec![],
                live(STEP_LOCK_REASON),
            ),
            (
                "sqlite, live spawn",
                &sqlite,
                facts(false, &["a/implementer#0"], 0),
                vec![],
                live(&spawn),
            ),
            (
                "sqlite, registration",
                &sqlite,
                facts(false, &[], 1),
                vec![],
                live(&registration),
            ),
            (
                "sqlite, lock and registration",
                &sqlite,
                facts(true, &[], 1),
                vec![],
                live(&format!("{STEP_LOCK_REASON}; {registration}")),
            ),
            (
                "sqlite, another clone's driver",
                &sqlite,
                facts(false, &[], 0),
                vec!["/work/b"],
                live(&other("/work/b")),
            ),
            (
                "sqlite, lock and two other clones' drivers",
                &sqlite,
                facts(true, &[], 0),
                vec!["/work/b", "/work/c"],
                live(&format!(
                    "{STEP_LOCK_REASON}; {}; {}",
                    other("/work/b"),
                    other("/work/c")
                )),
            ),
            ("sqlite, quiet", &sqlite, facts(false, &[], 0), vec![], None),
        ];
        for (case, selection, facts, others, expected) in cases {
            let others: Vec<PathBuf> = others.into_iter().map(PathBuf::from).collect();
            let refusal = episode_move_refusal(selection, &facts, &others);
            assert_eq!(refusal, expected, "{case}");
        }
    }

    /// A held step lock is named by exactly what it is, and the refusal points at the override -
    /// with a phrase that OWNS the risk, not merely the bare flag token (spec 71: "an explicit
    /// override flag whose help text owns the risk").
    #[test]
    fn refusal_names_a_held_step_lock_and_the_force_live_override_owning_the_risk() {
        let out = live_writer_refusal(STEP_LOCK_REASON);
        for (phrase, why) in [
            ("step.lock", "must name the held lock"),
            ("--force-live", "must name the override"),
            ("reset --derived", "must name the refused command"),
            ("corruption", "must OWN the risk, not just name the flag"),
        ] {
            assert!(out.contains(phrase), "{why}; got {out:?}");
        }
    }

    /// Every live spawn is named by id with its marker's age and the bound keeping it live, in
    /// the order given, and the count is stated.
    #[test]
    fn refusal_names_every_live_spawn_with_its_marker_age_and_bound() {
        let spawns = [
            live_spawn("a/implementer#0", 12, 300),
            live_spawn("b/reviewer#1", 299, 3600),
        ];
        assert_eq!(
            live_writer_reasons(false, &spawns, 0),
            vec![
                "2 in-flight spawn(s) in the current run touched their liveness marker within \
                 their wall-clock bound: a/implementer#0 (marker touched 12s ago, bound 300s), \
                 b/reviewer#1 (marker touched 299s ago, bound 3600s)"
            ]
        );
    }

    /// An unbounded spawn never goes stale, so its refusal names the one way it ends: recording
    /// its result.
    #[test]
    fn refusal_names_an_unbounded_live_spawn_and_the_result_that_ends_it() {
        assert_eq!(
            live_writer_reasons(false, &[live_spawn("a/implementer#0", 86_400, 0)], 0),
            vec![
                "1 in-flight spawn(s) in the current run touched their liveness marker within \
                 their wall-clock bound: a/implementer#0 (marker touched 86400s ago; unbounded, \
                 so it stays live until its result is recorded - `rigger result a/implementer#0 \
                 --error <why>` once its worker is gone)"
            ]
        );
    }

    /// Live driver registrations are named by their count, the mechanism (spec 50) they come from
    /// and the idle window their heartbeat is inside.
    #[test]
    fn refusal_names_the_driver_registration_count_and_the_idle_window() {
        assert_eq!(
            live_writer_reasons(false, &[], 3),
            vec![
                "3 driver registration(s) for this project's store in the machine-global \
                 instance registry (spec 50) heartbeat within the last 900s - a \
                 `rigger run` may be advancing this run elsewhere on this machine"
            ]
        );
    }

    /// ALL applicable reasons are named together, not just the first found - so an operator sees
    /// the whole picture in one refusal instead of clearing one and retrying into the next.
    #[test]
    fn refusal_names_every_applicable_reason_together_not_just_the_first() {
        let spawns = [live_spawn("b/reviewer#1", 5, 300)];
        let reasons = live_writer_reasons(true, &spawns, 1);
        assert_eq!(reasons.len(), 3, "one reason per live fact: {reasons:?}");
        assert_eq!(reasons[0], STEP_LOCK_REASON);
        assert!(reasons[1].contains("b/reviewer#1"), "{reasons:?}");
        assert!(
            reasons[2].contains("1 driver registration(s)"),
            "{reasons:?}"
        );
    }

    /// The one liveness definition decides `reset --runs`'s dead-driver test too: dead exactly
    /// when no fact holds, live on any one of them.
    #[test]
    fn a_driver_is_dead_exactly_when_no_liveness_fact_holds() {
        let facts = |step_lock_held, live_spawns: Vec<_>, driver_registrations| LiveWriterFacts {
            step_lock_held,
            live_spawns,
            driver_registrations,
        };
        assert!(facts(false, vec![], 0).driver_dead());
        assert!(!facts(true, vec![], 0).driver_dead());
        assert!(!facts(false, vec![live_spawn("a/implementer#0", 1, 300)], 0).driver_dead());
        assert!(!facts(false, vec![], 1).driver_dead());
    }

    // --- Driver liveness: only a driver's registration keeps the driver alive ---

    /// Quiet [`LiveWriterFacts`] but for the driver registrations counted, as of `now_ms`, from a
    /// registry holding one entry for this store written by `writer` at `heartbeat_ms`.
    fn facts_over_one_registration(
        writer: Writer,
        heartbeat_ms: u64,
        now_ms: u64,
    ) -> LiveWriterFacts {
        let root = "/home/dev/proj";
        let (state, _entry) = seed_registry("proj", root, heartbeat_ms, writer);
        let loc = StoreLocation::at(Path::new(root).join(RIGGER_DIR));
        let env = registry_env(rigger::registry::instances_dir(state.path()), now_ms);
        let every = DriversOf::EveryClone;
        LiveWriterFacts {
            step_lock_held: false,
            live_spawns: Vec::new(),
            driver_registrations: driving_clones(&loc, &StoreSelection::Sqlite, &env, every).len(),
        }
    }

    /// The [`ResetEnv`] that reads the registry at `dir` as of `now_ms`, and names no scratch root.
    fn registry_env(dir: PathBuf, now_ms: u64) -> ResetEnv {
        ResetEnv {
            workdir: String::new(),
            scratch_root: String::new(),
            registry_dir: Some(dir),
            now_ms,
        }
    }

    /// The run's driver reads dead exactly when `dead` over one registration by `writer` at
    /// `heartbeat_ms`, judged at `now_ms` (`why`).
    fn assert_driver_dead(writer: Writer, heartbeat_ms: u64, now_ms: u64, dead: bool, why: &str) {
        let facts = facts_over_one_registration(writer, heartbeat_ms, now_ms);
        assert_eq!(facts.driver_dead(), dead, "{why}");
    }

    rigger::test_cases! {
        /// A courier's discovery refresh drives nothing: seconds old, it leaves the driver dead.
        a_courier_only_registration_leaves_the_driver_dead: assert_driver_dead(
            Writer::Courier { driver_heartbeat_ms: None },
            1_000,
            1_500,
            true,
            "a fresh courier-only entry is no live driver",
        );
        a_fresh_driver_registration_keeps_the_driver_alive: assert_driver_dead(
            Writer::Driver,
            1_000,
            1_500,
            false,
            "a fresh driver entry is a live driver",
        );
        a_stale_driver_registration_leaves_the_driver_dead: assert_driver_dead(
            Writer::Driver,
            0,
            DEFAULT_IDLE_MS + 1,
            true,
            "a driver entry past the idle window is no live driver",
        );
        /// A courier run by a live driver's own agent re-stamps the entry but carries the
        /// driver's stamp, so the driver stays alive.
        a_courier_carrying_a_fresh_driver_stamp_keeps_the_driver_alive: assert_driver_dead(
            Writer::Courier { driver_heartbeat_ms: Some(1_000) },
            1_200,
            1_500,
            false,
            "a courier entry carrying a fresh driver stamp is a live driver",
        );
        /// The recorded shape: a dead driver's stamp stays dead under a fresh courier re-stamp.
        a_courier_carrying_a_stale_driver_stamp_leaves_the_driver_dead: assert_driver_dead(
            Writer::Courier { driver_heartbeat_ms: Some(0) },
            DEFAULT_IDLE_MS + 1,
            DEFAULT_IDLE_MS + 1,
            true,
            "a fresh courier entry carrying a stale driver stamp is no live driver",
        );
    }

    /// Given a record two clones name, a driver of each registered live on it, one asked after every
    /// clone's drivers names both, one asked after its own names the one under its root, however that
    /// is spelled, and none for a clone with no driver, and one asked after the others' names the
    /// rest, in the order of their paths.
    #[test]
    fn the_clones_driving_a_record_are_those_the_caller_asks_after() {
        let dir = tempfile::tempdir().unwrap();
        let [one, other, idle] = ["one", "other", "idle"].map(|name| dir.path().join(name));
        let conn = StoreSelection::Server("esdb://shared:2113?tls=false".to_string());
        let store = store_identity(&conn, String::new());
        let registry = dir.path().join("registry");
        for root in [&one, &other] {
            std::fs::create_dir(root).unwrap();
            let driver = rigger::registry::Instance {
                project: "proj".to_string(),
                root: root.to_string_lossy().into_owned(),
                store: store.clone(),
                heartbeat_ms: 1_000,
                writer: Writer::Driver,
            };
            rigger::registry::write(&registry, &driver).unwrap();
        }
        let env = registry_env(registry, 1_500);
        let spelled_apart = other.join("..").join("one");
        let [at_one, at_other] = [&one, &other].map(|root| root.canonicalize().unwrap());
        let both = vec![at_one.clone(), at_other.clone()];
        for (from, own, others) in [
            (&one, vec![at_one.clone()], vec![at_other.clone()]),
            (&spelled_apart, vec![at_one.clone()], vec![at_other]),
            (&other, vec![both[1].clone()], vec![at_one]),
            (&idle, vec![], both.clone()),
        ] {
            let loc = StoreLocation::at(from.join(RIGGER_DIR));
            let driving = |of| driving_clones(&loc, &conn, &env, of);
            assert_eq!(
                [
                    driving(DriversOf::EveryClone),
                    driving(DriversOf::ThisClone),
                    driving(DriversOf::OtherClones),
                ],
                [both.clone(), own, others],
                "from {from:?}"
            );
        }
    }

    /// The `.rigger` directory made under `dir`, holding no log yet, and the [`ResetEnv`] a
    /// live-writer probe of it judges by: no registry, a scratch root of its own under `dir`, and
    /// now.
    fn probed_store(dir: &Path) -> (StoreLocation, ResetEnv) {
        let rigger_dir = dir.join(RIGGER_DIR);
        std::fs::create_dir_all(&rigger_dir).unwrap();
        let env = ResetEnv {
            workdir: String::new(),
            scratch_root: dir.join("scratch").to_string_lossy().into_owned(),
            registry_dir: None,
            now_ms: rigger::registry::now_ms(),
        };
        (StoreLocation::at(rigger_dir), env)
    }

    /// The live-run refusal names every live reason at once, in the order the probe lists them
    /// and joined with "; ": with a `rigger run` holding the lock and a driver of this store
    /// fresh in the registry, the text the refusal words is handed both reasons as one.
    #[test]
    fn the_live_run_refusal_joins_every_live_reason_in_the_order_the_probe_lists_them() {
        let dir = tempfile::tempdir().unwrap();
        let (loc, env) = probed_store(dir.path());
        let (state, _entry) = seed_registry(
            "proj",
            dir.path().to_str().unwrap(),
            env.now_ms,
            Writer::Driver,
        );
        let env = ResetEnv {
            registry_dir: Some(rigger::registry::instances_dir(state.path())),
            ..env
        };
        let log = rigger::eventstore::sqlite::Store::open(&loc.file("events.db")).unwrap();
        let _step = acquire_step_lock(&loc.dir).unwrap();

        let drivers = DriversOf::ThisClone;
        let refusal = |reasons: &str| reasons.to_string();
        let refused = refuse_if_live(&loc, &StoreSelection::Sqlite, &env, &log, drivers, refusal);
        let Err(err) = refused else {
            panic!("a held step lock and a fresh driver registration must refuse");
        };
        assert_eq!(
            err.to_string(),
            format!(
                "{STEP_LOCK_REASON}; {}",
                live_writer_reasons(false, &[], 1)[0]
            )
        );
    }

    /// The step lock the live-writer probe takes is held for as long as the probe lives - through
    /// the close and the compaction its caller runs under it - so a `rigger run` started
    /// meanwhile refuses with the busy token and never runs against the prune; once the probe
    /// drops, the next run acquires the lock.
    #[test]
    fn the_live_writer_probe_holds_the_step_lock_until_it_drops() {
        let dir = tempfile::tempdir().unwrap();
        let (loc, env) = probed_store(dir.path());

        let probe = live_writer_facts(
            &loc,
            &StoreSelection::Sqlite,
            &env,
            &[],
            DriversOf::ThisClone,
        )
        .unwrap();
        let racing = acquire_step_lock(&loc.dir).map(drop);
        drop(probe);
        let err = racing.expect_err("a run started under the probe must refuse");
        assert!(
            err.to_string().contains(STEP_BUSY_TOKEN),
            "the racing run's refusal carries the busy token: {err}"
        );
        acquire_step_lock(&loc.dir).expect("the next run acquires once the probe drops");
    }

    /// A malformed event in the current run's slice (the `Err(_)` sentinel of the in-flight-spawn
    /// read) makes the guard REFUSE rather than silently read as quiet - the fail-safe direction
    /// spec 71 requires: an unreadable signal is never treated as "nobody is here".
    #[test]
    fn refuse_derived_reset_if_live_fails_safe_on_a_malformed_spawn_event() {
        let dir = tempfile::tempdir().unwrap();
        let (loc, env) = probed_store(dir.path());
        let identity = loc.identity().unwrap();
        let backend = rigger::eventstore::sqlite::Store::open(&loc.file("events.db")).unwrap();
        let store = Namespaced::new(&backend, &identity);
        // A malformed SpawnRequested body: valid JSON but missing the fields `spawn::recorded`
        // needs, so decoding it fails and `spawn::recorded` returns `Err`.
        store
            .append(
                conductor::STREAM,
                ExpectedRevision::Any,
                &[Event::new(spawn::TYPE_SPAWN_REQUESTED, b"{}".to_vec())],
            )
            .unwrap();
        drop(store);
        drop(backend);

        let err = refuse_derived_reset_if_live(&loc, &StoreSelection::Sqlite, &env)
            .expect_err("a malformed spawn event must refuse, never read as quiet");
        assert!(
            !err.to_string().is_empty(),
            "the refusal must carry a message an operator can act on"
        );
    }

    /// A store whose owning root has no UTF-8 path resolves no scratch root, and the env refuses
    /// it, naming no command since `rigger reset` and `rigger setup` both resolve it, rather than
    /// reading that as "no spawn marker, so nothing is live" (the guard may only refuse) or
    /// reclaiming a build cache under a root it never resolved.
    #[cfg(unix)]
    #[test]
    fn reset_env_refuses_a_store_whose_owning_root_has_no_utf8_path() {
        use std::os::unix::ffi::OsStrExt;
        let dir =
            Path::new(std::ffi::OsStr::from_bytes(b"/nonexistent-\xff-root")).join(RIGGER_DIR);
        let loc = StoreLocation::at(dir.clone());
        let Err(err) = ResetEnv::resolve(&loc) else {
            panic!("an owning root with no UTF-8 path must refuse, never resolve a scratch root");
        };
        assert_eq!(
            err.to_string(),
            crate::test_support::unresolved_scratch_root_refusal(&dir)
        );
    }

    /// The reset modes `args` parse to (`what` names the accepted form).
    fn reset_modes_of(args: &[&str], what: &str) -> ResetModes {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        reset_modes(&args).unwrap_or_else(|e| panic!("{what}: {e}"))
    }

    /// The refusal `args` meet (`what` names why they must be refused).
    fn reset_refusal(args: &[&str], what: &str) -> String {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        match reset_modes(&args) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("{what}"),
        }
    }

    /// `reset_modes` accepts `--force-live` alongside `--derived`, at most once, and it never
    /// implies a mode on its own - a bare `--force-live` still falls through the existing "at
    /// least one mode" refusal exactly as before this flag existed.
    #[test]
    fn reset_modes_parses_force_live_alongside_derived_rejects_duplicates_and_never_implies_a_mode()
    {
        let modes = reset_modes_of(
            &["--derived", "--force-live"],
            "--derived --force-live must parse",
        );
        assert!(modes.derived && modes.force_live && !modes.runs);

        let err = reset_refusal(
            &["--force-live", "--force-live"],
            "a duplicate --force-live must be refused",
        );
        assert!(err.contains("more than once"), "got {err}");

        let err = reset_refusal(&["--force-live"], "--force-live alone names no mode");
        assert!(
            err.contains("at least one mode"),
            "a bare --force-live must fall through the same 'at least one mode' refusal as a \
             bare reset; got {err}"
        );
    }

    /// Exactly the selections with a mode that reads [`ResetEnv`] resolve it: `--runs` and
    /// `--build-cache` always, `--derived` unless `--force-live` skips its live-writer guard, and
    /// never `--scratch-orphans`, alone or beside a `--force-live` that has nothing to skip.
    #[test]
    fn reset_modes_read_env_exactly_for_runs_build_cache_and_a_guarded_derived() {
        let reads = |args: &[&str]| reset_modes_of(args, &args.join(" ")).reads_env();
        assert_eq!(
            [
                reads(&["--runs"]),
                reads(&["--build-cache"]),
                reads(&["--derived"]),
                reads(&["--runs", "--force-live"]),
                reads(&["--scratch-orphans", "--derived"]),
                reads(&["--build-cache", "--derived", "--force-live"]),
                reads(&["--derived", "--force-live"]),
                reads(&["--scratch-orphans"]),
                reads(&["--scratch-orphans", "--force-live"]),
            ],
            [true, true, true, true, true, true, false, false, false]
        );
    }

    /// spec 77 criterion 5 (BOUNDED SHARED CACHE): `--build-cache` is a mode exactly like
    /// `--runs`/`--derived` - parses alone, composes with either sibling, is rejected on
    /// a duplicate, and (matching every other mode) never implied on its own from a bare
    /// `reset` with no flags at all.
    #[test]
    fn reset_modes_parses_scratch_orphans_alone_and_composed_and_rejects_duplicates() {
        let modes = reset_modes(&["--scratch-orphans".to_string()]).expect("alone");
        assert!(modes.scratch_orphans && !modes.runs && !modes.derived && !modes.build_cache);
        let modes = reset_modes(&["--build-cache".to_string(), "--scratch-orphans".to_string()])
            .expect("composed with another mode");
        assert!(modes.scratch_orphans && modes.build_cache);
        let err = reset_modes(&[
            "--scratch-orphans".to_string(),
            "--scratch-orphans".to_string(),
        ])
        .err()
        .expect("a duplicate is refused")
        .to_string();
        assert!(err.contains("more than once"), "{err}");
        let err = reset_modes(&["--bogus".to_string()])
            .err()
            .expect("unknown")
            .to_string();
        assert!(
            err.contains("--scratch-orphans"),
            "the usage names the new mode: {err}"
        );
    }

    #[test]
    fn reset_modes_parses_build_cache_alone_and_composed_and_rejects_duplicates() {
        let modes = reset_modes_of(&["--build-cache"], "--build-cache alone");
        assert!(modes.build_cache && !modes.runs && !modes.derived);

        let modes = reset_modes_of(
            &["--runs", "--build-cache"],
            "--runs --build-cache must compose",
        );
        assert!(modes.runs && modes.build_cache && !modes.derived);

        let modes = reset_modes_of(
            &["--derived", "--build-cache"],
            "--derived --build-cache must compose",
        );
        assert!(modes.derived && modes.build_cache);

        let err = reset_refusal(
            &["--build-cache", "--build-cache"],
            "a duplicate --build-cache must be refused",
        );
        assert!(err.contains("more than once"), "got {err}");
    }

    // --- Spec 68, criterion 3: the bare-menu report lines (pure, no store, no live server) ---

    #[test]
    fn runs_menu_line_names_the_measured_counts_and_the_flag() {
        let line = runs_menu_line(&PruneStats {
            nodes: 4,
            superseded_edges: 2,
        });
        assert!(
            line.contains("--runs:"),
            "must name its own flag; got {line:?}"
        );
        assert!(
            line.contains("4 dead-run node(s)") && line.contains("2 superseded edge(s)"),
            "must name the measured counts; got {line:?}"
        );
        assert!(
            line.contains("--runs"),
            "must tell the operator which flag reclaims it; got {line:?}"
        );

        let zero = runs_menu_line(&PruneStats::default());
        assert!(
            zero.contains("0 dead-run node(s)") && zero.contains("0 superseded edge(s)"),
            "an empty store must report zero, not omit the line; got {zero:?}"
        );
    }

    /// A count of no derived event has no phrase; any other is phrased by its events.
    #[test]
    fn derived_events_held_phrases_a_count_holding_a_derived_event_and_answers_none_for_zero() {
        assert_eq!(
            [0, 1, 7].map(derived_events_held),
            [
                None,
                Some("1 derived event(s)".to_string()),
                Some("7 derived event(s)".to_string()),
            ]
        );
    }

    /// Each row: what the project's facts memo holds, and the line clearing it answers. Every
    /// row leaves no memo.
    #[test]
    fn clearing_the_code_facts_memo_removes_it_and_names_its_bytes() {
        type Case = (&'static str, Option<&'static [usize]>, Option<&'static str>);
        let cases: [Case; 3] = [
            ("no memo", None, None),
            (
                "an empty memo",
                Some(&[]),
                Some("reset --derived: removed the code facts memo (0B)"),
            ),
            (
                "a memo of two entries",
                Some(&[10, 20]),
                Some("reset --derived: removed the code facts memo (30B)"),
            ),
        ];
        for (case, entries, want) in cases {
            let root = tempfile::tempdir().unwrap();
            let memo = rigger_code_store::code::Store::new(root.path()).memo_dir();
            if let Some(entries) = entries {
                std::fs::create_dir_all(&memo).unwrap();
                for (at, len) in entries.iter().enumerate() {
                    std::fs::write(memo.join(format!("{at}.facts")), vec![0u8; *len]).unwrap();
                }
            }
            let line = clear_code_facts_memo(root.path());
            assert_eq!(line.as_deref(), want, "{case}");
            assert!(!memo.exists(), "{case}: the memo is left");
        }
    }

    #[test]
    fn derived_menu_line_names_the_events_held_and_the_flag_or_none_to_delete() {
        assert_eq!(
            [Some(7), Some(0)].map(|counted| derived_menu_line(&StoreSelection::Sqlite, counted)),
            [
                "--derived: 7 derived event(s) to delete from the event log; rerun `rigger reset \
                 --derived` to delete them",
                "--derived: no derived event to delete",
            ]
        );
    }

    /// The per-backend honesty branch (spec 68 Design: "a backend where a prune is unavailable
    /// says so on that line"). `StoreSelection` is private to this module, so this is the ONE
    /// place able to construct `Server(..)` directly and prove the wording without a live
    /// server - `derived_menu_line` never opens a connection either way.
    #[test]
    fn derived_menu_line_on_a_server_backend_says_the_delete_does_not_run_there() {
        let server = StoreSelection::Server("esdb://127.0.0.1:2113?tls=false".to_string());
        assert_eq!(
            derived_menu_line(&server, None),
            "--derived: unavailable on this backend - the delete removes rows of the event log \
             and vacuums the file, a mechanic of the embedded sqlite events.db store; this \
             project is configured for the server-backed store, where the delete does not run"
        );
    }

    /// A repository whose `main` holds one commit and whose item `rigger/item/x` sits at it, with
    /// the scratch root a reap of it reads: (its owner, the repository's physical path, the
    /// scratch root's owner, its physical path, the item's tree there, `main`'s tip).
    fn item_repo() -> (
        tempfile::TempDir,
        String,
        tempfile::TempDir,
        String,
        String,
        String,
    ) {
        use crate::test_support::{git_ok, git_out, init_repo, physical};
        let repo = tempfile::tempdir().unwrap();
        init_repo(repo.path());
        let desk = physical(repo.path());
        git_ok(&desk, &["branch", "-M", "main"]);
        git_ok(&desk, &["branch", "rigger/item/x"]);
        let scratch = tempfile::tempdir().unwrap();
        let root = physical(scratch.path());
        let tree = format!(
            "{root}/{}",
            rigger::spawn::item_tree_name(&desk, "rigger/item/x")
        );
        let tip = git_out(&desk, &["rev-parse", "main"]);
        (repo, desk, scratch, root, tree, tip)
    }

    /// THE REAP (spec 163): an item is deleted, with its clean, unheld tree, only when its run
    /// reads done and landed; each other arm keeps it, saying why in one line - git's words
    /// re-asked where git refused - and leaves its tree, its branch and any process holding the
    /// tree as they were. The item's tree is found under whatever root its run kept it (spec 224), so
    /// each arm that has one answers the same under another scratch root as under the one the reap
    /// is handed. Its last step names the unnamed directories (spec 169): with no item
    /// it removes an empty `rigger-item-` directory, named, and where the items cannot be read
    /// it says git's words alone and the directory stays.
    #[test]
    fn reap_items_deletes_a_landed_item_with_its_tree_and_keeps_every_other_saying_why() {
        use crate::test_support::{
            git_answer, git_ok, item_deleted_line, item_kept_line, item_run, unnamed_dir_kept_line,
            unnamed_dir_removed_line, waiting_shell, OwnedChild, GIT_LISTS_NO_TREE,
        };
        #[derive(Clone, Copy, PartialEq)]
        enum Case {
            NoRepository,
            NoItem,
            NoRunNamesIt,
            RegistryUnreadable,
            TreeHeld,
            TreeDirty,
            TreeLocked,
            TreeGone,
            LeftoverAtTheName,
            PlainDirAtTheName,
            OtherBranchAtTheName,
            OtherBranchTreeGone,
            BranchHeldElsewhere,
            LandedWithItsTree,
            LandedWithNoTree,
        }
        /// The scratch root a row's item tree is under.
        #[derive(Clone, Copy, PartialEq)]
        enum Root {
            /// The one the reap is handed.
            Handed,
            /// Another, the one the item's run was started with.
            Another,
        }
        use Root::{Another, Handed};
        let rows = [
            ("a desk holding no repository", Case::NoRepository, Handed),
            ("a repository with no item", Case::NoItem, Handed),
            ("an item no run names", Case::NoRunNamesIt, Handed),
            ("a tree a process holds", Case::TreeHeld, Handed),
            ("a tree a process holds", Case::TreeHeld, Another),
            ("a tree with an untracked file", Case::TreeDirty, Handed),
            ("a tree with an untracked file", Case::TreeDirty, Another),
            ("a locked tree", Case::TreeLocked, Handed),
            ("a locked tree", Case::TreeLocked, Another),
            ("a tree gone from disk", Case::TreeGone, Handed),
            ("a tree gone from disk", Case::TreeGone, Another),
            (
                "a tree, and a leftover at its name under the root the reap is handed",
                Case::LeftoverAtTheName,
                Another,
            ),
            (
                "a plain directory at the item's tree name",
                Case::PlainDirAtTheName,
                Handed,
            ),
            (
                "another branch's tree at the item's tree name",
                Case::OtherBranchAtTheName,
                Handed,
            ),
            (
                "another branch's tree at the item's tree name",
                Case::OtherBranchAtTheName,
                Another,
            ),
            (
                "another branch's tree at the item's tree name, gone from disk",
                Case::OtherBranchTreeGone,
                Another,
            ),
            (
                "a landed item a tree of another name has checked out",
                Case::BranchHeldElsewhere,
                Handed,
            ),
            (
                "a landed item with its tree",
                Case::LandedWithItsTree,
                Handed,
            ),
            (
                "a landed item with its tree",
                Case::LandedWithItsTree,
                Another,
            ),
            ("a landed item with no tree", Case::LandedWithNoTree, Handed),
            (
                "a worktree registry git cannot read",
                Case::RegistryUnreadable,
                Handed,
            ),
        ];
        let item = "rigger/item/x";
        for (row, case, under) in rows {
            let (_repo, repo_desk, _scratch, root, handed_tree, tip) = item_repo();
            let another = tempfile::tempdir().unwrap();
            let (row, tree) = match under {
                Handed => (row.to_string(), handed_tree.clone()),
                Another => (
                    format!("{row}, under another scratch root"),
                    handed_tree.replace(&root, &crate::test_support::physical(another.path())),
                ),
            };
            let plain = tempfile::tempdir().unwrap();
            let desk = match case {
                Case::NoRepository => plain.path().to_str().unwrap().to_string(),
                _ => repo_desk.clone(),
            };
            let spec = match case {
                Case::NoRunNamesIt => "specs/y.md",
                _ => "specs/x.md",
            };
            let events = item_run("r1", spec, "main", true);
            // A directory with the item-tree prefix that no item names, empty but where it is the
            // leftover at the name of an item the reap deletes.
            let unnamed = match case {
                Case::LeftoverAtTheName => handed_tree,
                _ => format!("{root}/rigger-item-unnamed"),
            };
            if matches!(
                case,
                Case::NoRepository | Case::NoItem | Case::LeftoverAtTheName
            ) {
                std::fs::create_dir(&unnamed).unwrap();
            }
            let mut child = None;
            match case {
                Case::NoItem => {
                    git_ok(&desk, &["branch", "-D", item]);
                }
                Case::RegistryUnreadable => {
                    git_ok(&desk, &["config", "worktree.guessRemote", "garbage"]);
                }
                Case::TreeHeld
                | Case::TreeDirty
                | Case::TreeLocked
                | Case::TreeGone
                | Case::LeftoverAtTheName
                | Case::LandedWithItsTree => {
                    git_ok(&desk, &["worktree", "add", "-q", &tree, item]);
                }
                Case::PlainDirAtTheName => std::fs::create_dir(&tree).unwrap(),
                Case::OtherBranchAtTheName | Case::OtherBranchTreeGone => {
                    git_ok(&desk, &["worktree", "add", "-q", "-b", "other", &tree]);
                }
                Case::BranchHeldElsewhere => {
                    git_ok(
                        &desk,
                        &["worktree", "add", "-q", &format!("{root}/elsewhere"), item],
                    );
                }
                Case::NoRepository | Case::NoRunNamesIt | Case::LandedWithNoTree => {}
            }
            match case {
                Case::TreeDirty => std::fs::write(format!("{tree}/wip.txt"), "wip\n").unwrap(),
                Case::TreeHeld => {
                    // Its exec is done once it is returned, so its command reads the same from
                    // here on.
                    let held = OwnedChild::new(waiting_shell("true", Path::new(&tree)));
                    assert!(
                        rigger::holders::processes_holding(Path::new(&tree)).contains(&held.id()),
                        "{row}: the child holds the tree"
                    );
                    child = Some(held);
                }
                Case::TreeLocked => {
                    git_ok(&desk, &["worktree", "lock", &tree]);
                }
                Case::TreeGone | Case::OtherBranchTreeGone => {
                    std::fs::remove_dir_all(&tree).unwrap()
                }
                Case::LeftoverAtTheName => {
                    std::fs::write(format!("{unnamed}/left.txt"), "left\n").unwrap()
                }
                _ => {}
            }
            let command = child.as_ref().map(|c| rigger::os_process::command(c.id()));

            let mut lines = Vec::new();
            reap_items(&desk, &root, &events, |line| lines.push(line));

            let running = child
                .as_mut()
                .map(|c| matches!(c.child().try_wait(), Ok(None)));
            let pid = child.as_ref().map(OwnedChild::id);
            let kept = |why: String| vec![item_kept_line(item, &why)];
            let plain_dir = || {
                kept(format!(
                    "{tree} is there but git has not the item checked out there; git -C {desk} \
                     worktree remove {tree} removes it, refusing in git's words one holding \
                     uncommitted work, and where git answers '{tree}' is not a working tree, rm \
                     -r {tree} removes it once nothing in it is wanted"
                ))
            };
            // (the lines, the item's tree there, the item there, the child running, the unnamed
            // directory there)
            let expected: (Vec<String>, bool, bool, Option<bool>, bool) = match case {
                Case::NoRepository => (
                    vec![rigger::worktree::item_branches(&desk)
                        .unwrap_err()
                        .to_string()],
                    false,
                    true,
                    None,
                    true,
                ),
                Case::NoItem => (
                    vec![unnamed_dir_removed_line(&unnamed)],
                    false,
                    false,
                    None,
                    false,
                ),
                Case::NoRunNamesIt => (
                    kept("no run in the log names it".into()),
                    false,
                    true,
                    None,
                    false,
                ),
                Case::RegistryUnreadable => (
                    kept(
                        rigger::worktree::checked_out_branches(&desk)
                            .unwrap_err()
                            .to_string(),
                    ),
                    false,
                    true,
                    None,
                    false,
                ),
                Case::TreeHeld => (
                    kept(format!(
                        "its tree {tree} is held by process {} ({})",
                        pid.unwrap(),
                        command.clone().unwrap()
                    )),
                    true,
                    true,
                    Some(true),
                    false,
                ),
                Case::TreeDirty | Case::TreeLocked => (
                    kept(
                        rigger::worktree::remove_clean_worktree_at(&desk, &tree)
                            .unwrap_err()
                            .to_string(),
                    ),
                    true,
                    true,
                    None,
                    false,
                ),
                Case::PlainDirAtTheName | Case::OtherBranchAtTheName => {
                    (plain_dir(), true, true, None, false)
                }
                Case::BranchHeldElsewhere => (
                    kept(
                        rigger::worktree::delete_branch_at(&desk, item, &tip)
                            .unwrap_err()
                            .to_string(),
                    ),
                    false,
                    true,
                    None,
                    false,
                ),
                Case::LeftoverAtTheName => (
                    vec![
                        item_deleted_line(item, &tip),
                        unnamed_dir_kept_line(&unnamed, GIT_LISTS_NO_TREE),
                    ],
                    false,
                    false,
                    None,
                    true,
                ),
                Case::LandedWithItsTree
                | Case::LandedWithNoTree
                | Case::TreeGone
                | Case::OtherBranchTreeGone => (
                    vec![item_deleted_line(item, &tip)],
                    false,
                    false,
                    None,
                    false,
                ),
            };
            let present = git_answer(
                &repo_desk,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "refs/heads/rigger/item/x",
                ],
            );
            assert_eq!(
                (
                    lines,
                    Path::new(&tree).exists(),
                    present.is_some(),
                    running,
                    Path::new(&unnamed).exists()
                ),
                expected,
                "{row}"
            );
            if case == Case::TreeDirty {
                assert_eq!(
                    std::fs::read_to_string(format!("{tree}/wip.txt")).unwrap(),
                    "wip\n",
                    "{row}: the untracked file stays"
                );
            }
        }
    }

    /// Two repositories sharing one scratch root, each with a landed item `rigger/item/x` and its
    /// tree: the reap over one removes that repository's tree and item alone, since each tree's
    /// name is keyed on its repository, and names the other's tree as a directory no item of
    /// this repository names, at which its git lists no tree, and leaves it.
    #[test]
    fn reap_items_over_one_repository_leaves_anothers_item_tree_in_a_shared_scratch_root() {
        use crate::test_support::{
            git_answer, git_ok, item_deleted_line, item_run, unnamed_dir_kept_line,
            GIT_LISTS_NO_TREE,
        };
        let item = "rigger/item/x";
        let (_one, one, _scratch, root, one_tree, one_tip) = item_repo();
        let (_two, two, _unused, _, _, _) = item_repo();
        let two_tree = format!("{root}/{}", rigger::spawn::item_tree_name(&two, item));
        for (desk, tree) in [(&one, &one_tree), (&two, &two_tree)] {
            git_ok(desk, &["worktree", "add", "-q", tree, item]);
        }
        let events = item_run("r1", "specs/x.md", "main", true);

        let mut lines = Vec::new();
        reap_items(&one, &root, &events, |line| lines.push(line));

        let present = |desk: &str| {
            git_answer(
                desk,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "refs/heads/rigger/item/x",
                ],
            )
            .is_some()
        };
        assert_eq!(
            (
                lines,
                Path::new(&one_tree).exists(),
                present(&one),
                Path::new(&two_tree).exists(),
                present(&two),
            ),
            (
                vec![
                    item_deleted_line(item, &one_tip),
                    unnamed_dir_kept_line(&two_tree, GIT_LISTS_NO_TREE)
                ],
                false,
                false,
                true,
                true
            )
        );
    }

    /// THE UNNAMED DIRECTORIES (spec 169): each directory directly under the scratch root whose
    /// name starts with `rigger-item-` and that no listed item names gets one line, in name
    /// order. One this repository's git lists a tree at stays, named with what git lists there,
    /// its mark included; one git lists no tree at stays, named, while it holds a `.git`, a file
    /// or a process, and is removed, named, when it holds only directories. A read or a removal
    /// the OS refuses is one line naming the path it failed on, the directory's own included,
    /// nothing more of that directory goes, and the next directory is judged; a list git refuses
    /// is one line in git's words, and no directory is judged after it. A link or a file with the
    /// prefix, a tree an item names, a `rigger-wt-` tree and a directory without the prefix are
    /// neither named nor touched. A link inside a judged directory keeps it and is not followed,
    /// and of several directories in one that cannot be read the first by name is the one named.
    #[test]
    fn name_unnamed_item_dirs_names_each_directory_no_item_names_and_removes_only_an_empty_unlisted_one(
    ) {
        use crate::test_support::{
            git_ok, git_out, init_repo, physical, run_git, unnamed_dir_kept_line as kept,
            unnamed_dir_removed_line as removed, OwnedChild, GIT_LISTS_A_TREE, GIT_LISTS_NO_TREE,
        };
        #[cfg(unix)]
        use crate::test_support::{sleeper_in, wait_until};
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;

        #[derive(Clone, Copy, PartialEq)]
        enum Case {
            CleanTreeOnABranch,
            TreeOfARenamedRepository,
            LockedTree,
            TreeWithoutItsGitFile,
            HoldsAFile,
            HoldsAnEmptyGitDirectory,
            HoldsOnlyEmptyDirectories,
            #[cfg(unix)]
            HeldByAChild,
            #[cfg(unix)]
            HoldsALinkOut,
            #[cfg(unix)]
            CannotBeSearched,
            #[cfg(unix)]
            CannotBeRead,
            #[cfg(unix)]
            SixteenCannotBeRead,
            #[cfg(unix)]
            CannotBeRemoved,
            NotJudged,
            SixteenShuffled,
            EmptyListing,
            NoRepository,
            NoScratchRoot,
            FileAtTheScratchRoot,
        }
        #[cfg(unix)]
        let set_mode = |path: &str, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        let rows = vec![
            ("a clean tree on a branch", Case::CleanTreeOnABranch),
            (
                "a tree of a repository renamed after git made it",
                Case::TreeOfARenamedRepository,
            ),
            ("a tree git marks locked", Case::LockedTree),
            (
                "a tree whose .git file was removed",
                Case::TreeWithoutItsGitFile,
            ),
            ("plain directories holding a file", Case::HoldsAFile),
            (
                "a plain directory holding an empty .git directory",
                Case::HoldsAnEmptyGitDirectory,
            ),
            (
                "a plain directory holding only empty directories",
                Case::HoldsOnlyEmptyDirectories,
            ),
            (
                "a link and a file with the prefix, the item's own tree, a rigger-wt- tree and \
                 a directory without the prefix",
                Case::NotJudged,
            ),
            (
                "sixteen plain directories made in shuffled order",
                Case::SixteenShuffled,
            ),
            (
                "an empty item listing beside an empty directory",
                Case::EmptyListing,
            ),
            (
                "a desk holding no repository beside two directories",
                Case::NoRepository,
            ),
            ("a scratch root that does not exist", Case::NoScratchRoot),
            (
                "a file at the scratch root's path",
                Case::FileAtTheScratchRoot,
            ),
        ];
        // Unix only: Windows reports no process's working directory, takes a privilege to make a
        // link and has no mode bits.
        #[cfg(unix)]
        let rows = {
            let mut rows = rows;
            rows.push((
                "an empty directory a child process has as its working directory",
                Case::HeldByAChild,
            ));
            rows.push((
                "a directory holding a link to one outside the scratch root",
                Case::HoldsALinkOut,
            ));
            // The effective uid 0 reads and removes whatever the modes say.
            if !rustix::process::geteuid().is_root() {
                rows.push((
                    "a directory that cannot be searched",
                    Case::CannotBeSearched,
                ));
                rows.push((
                    "a directory holding one that cannot be read, and one that cannot be read \
                     itself",
                    Case::CannotBeRead,
                ));
                rows.push((
                    "a directory holding sixteen that cannot be read, made in shuffled order",
                    Case::SixteenCannotBeRead,
                ));
                rows.push((
                    "a directory whose empty directory cannot be removed, and one that cannot be \
                     removed itself",
                    Case::CannotBeRemoved,
                ));
            }
            rows
        };
        let item = "rigger/item/a";
        let shuffled = [11, 3, 14, 0, 7, 9, 2, 15, 5, 12, 1, 8, 13, 4, 10, 6];
        for (row, case) in rows {
            // One directory holds the repository and, beside it, the scratch root.
            let holder = tempfile::tempdir().unwrap();
            let home = physical(holder.path());
            let (made, root) = (format!("{home}/made"), format!("{home}/scratch"));
            let plain = |path: &str| std::fs::create_dir_all(path).unwrap();
            plain(&made);
            if case != Case::NoRepository {
                init_repo(&made);
            }
            if !matches!(case, Case::NoScratchRoot | Case::FileAtTheScratchRoot) {
                plain(&root);
            }
            let under = |name: &str| format!("{root}/{name}");
            let (one, two) = (under("rigger-item-one"), under("rigger-item-two"));
            let numbered = |n: usize| under(&format!("rigger-item-{n:02}"));
            #[cfg(unix)]
            let sealed = |n: usize| format!("{one}/{n:02}");
            // A tree of the repository at `at`, before any rename.
            let tree = |at: &str, how: &[&str]| {
                git_ok(
                    &made,
                    &[&["worktree", "add", "-q"][..], how, &[at]].concat(),
                );
            };
            let mut child: Option<OwnedChild> = None;
            // What the row makes under the scratch root, each path read again after the pass.
            let stood: Vec<String> = match case {
                Case::CleanTreeOnABranch => {
                    tree(&one, &["-b", "other"]);
                    vec![one.clone()]
                }
                Case::TreeOfARenamedRepository => {
                    tree(&one, &["--detach"]);
                    vec![one.clone()]
                }
                Case::LockedTree => {
                    tree(&one, &["--detach"]);
                    git_ok(
                        &made,
                        &["worktree", "lock", "--reason", "kept by hand", &one],
                    );
                    vec![one.clone()]
                }
                // Its directory is then empty, and git marks its entry prunable.
                Case::TreeWithoutItsGitFile => {
                    tree(&one, &["--detach"]);
                    std::fs::remove_file(format!("{one}/.git")).unwrap();
                    vec![one.clone()]
                }
                Case::HoldsAFile => {
                    plain(&one);
                    plain(&format!("{two}/deep"));
                    let files = vec![format!("{one}/kept.txt"), format!("{two}/deep/kept.txt")];
                    for file in &files {
                        std::fs::write(file, "kept\n").unwrap();
                    }
                    files
                }
                Case::HoldsAnEmptyGitDirectory => {
                    plain(&format!("{one}/.git"));
                    vec![format!("{one}/.git")]
                }
                Case::HoldsOnlyEmptyDirectories => {
                    plain(&format!("{one}/x/y"));
                    plain(&format!("{one}/z"));
                    vec![one.clone()]
                }
                #[cfg(unix)]
                Case::HeldByAChild => {
                    plain(&one);
                    let held = OwnedChild::new(sleeper_in(Path::new(&one)));
                    let id = held.id();
                    assert!(
                        wait_until(
                            || rigger::holders::processes_holding(Path::new(&one)).contains(&id)
                        ),
                        "{row}: the child holds the directory"
                    );
                    child = Some(held);
                    vec![one.clone()]
                }
                // A walk that followed the link would find only directories, and take the empty one
                // the link leads to.
                #[cfg(unix)]
                Case::HoldsALinkOut => {
                    let outside = format!("{home}/outside");
                    plain(&one);
                    plain(&format!("{outside}/empty"));
                    std::os::unix::fs::symlink(&outside, format!("{one}/out")).unwrap();
                    vec![format!("{one}/out"), format!("{outside}/empty")]
                }
                // Nothing in it can be reached, its `.git` included.
                #[cfg(unix)]
                Case::CannotBeSearched => {
                    plain(&one);
                    set_mode(&one, 0o000);
                    vec![one.clone()]
                }
                // The second can be searched, so nothing is read at its `.git`, but not listed.
                #[cfg(unix)]
                Case::CannotBeRead => {
                    plain(&format!("{one}/sealed"));
                    plain(&two);
                    set_mode(&format!("{one}/sealed"), 0o000);
                    set_mode(&two, 0o300);
                    vec![format!("{one}/sealed"), two.clone()]
                }
                #[cfg(unix)]
                Case::SixteenCannotBeRead => {
                    for n in shuffled {
                        plain(&sealed(n));
                        set_mode(&sealed(n), 0o000);
                    }
                    (0..16).map(sealed).collect()
                }
                // The empty directory beside the shut one is one a removal that went on past the
                // refusal would take. The second is empty, and the scratch root is shut before
                // the pass, once the item's tree is in it.
                #[cfg(unix)]
                Case::CannotBeRemoved => {
                    plain(&format!("{one}/open"));
                    plain(&format!("{one}/shut/inner"));
                    plain(&two);
                    set_mode(&format!("{one}/shut"), 0o555);
                    vec![
                        format!("{one}/open"),
                        format!("{one}/shut/inner"),
                        two.clone(),
                    ]
                }
                // The directory without the prefix is empty, so only its name keeps it.
                Case::NotJudged => {
                    let (wt, file, other) = (
                        under("rigger-wt-u1"),
                        under("rigger-item-file"),
                        under("other"),
                    );
                    tree(&wt, &["--detach"]);
                    std::fs::write(&file, "kept\n").unwrap();
                    plain(&other);
                    // Unix only: making a link takes a privilege on Windows.
                    #[cfg(unix)]
                    let link = {
                        let link = under("rigger-item-link");
                        std::os::unix::fs::symlink(&wt, &link).unwrap();
                        Some(link)
                    };
                    #[cfg(not(unix))]
                    let link = None;
                    [wt, file, other].into_iter().chain(link).collect()
                }
                Case::SixteenShuffled => {
                    for n in shuffled {
                        plain(&numbered(n));
                    }
                    (0..16).map(numbered).collect()
                }
                Case::EmptyListing => {
                    plain(&one);
                    vec![one.clone()]
                }
                Case::NoRepository => {
                    plain(&one);
                    plain(&two);
                    vec![one.clone(), two.clone()]
                }
                Case::NoScratchRoot => Vec::new(),
                Case::FileAtTheScratchRoot => {
                    std::fs::write(&root, "a file\n").unwrap();
                    vec![root.clone()]
                }
            };
            let desk = match case {
                Case::TreeOfARenamedRepository => {
                    let renamed = format!("{home}/renamed");
                    std::fs::rename(&made, &renamed).unwrap();
                    renamed
                }
                _ => made.clone(),
            };
            // The item and its tree, made after the rename, in every row but the four that hand
            // an empty listing.
            let listing_empty = matches!(
                case,
                Case::EmptyListing
                    | Case::NoRepository
                    | Case::NoScratchRoot
                    | Case::FileAtTheScratchRoot
            );
            let own_tree = under(&rigger::spawn::item_tree_name(&desk, item));
            let items: Vec<String> = if listing_empty {
                Vec::new()
            } else {
                git_ok(&desk, &["branch", item]);
                git_ok(&desk, &["worktree", "add", "-q", &own_tree, item]);
                vec![item.to_string()]
            };
            // The scratch root shut, so the empty directory in it cannot be removed.
            #[cfg(unix)]
            if case == Case::CannotBeRemoved {
                set_mode(&root, 0o555);
            }

            let mut lines = Vec::new();
            name_unnamed_item_dirs(&desk, &root, &items, |line| lines.push(line));

            // The words git or the OS gives where the pass asked, asked again here in the order
            // it asked, and the modes a row set put back so its directories can be dropped.
            let words: Vec<String> = match case {
                Case::TreeWithoutItsGitFile => {
                    vec![git_out(&desk, &["worktree", "list", "--porcelain"])
                        .lines()
                        .find(|line| line.starts_with("prunable "))
                        .expect("git marks the tree prunable")
                        .to_string()]
                }
                Case::NoRepository => {
                    let refused = run_git(&desk, &["worktree", "list", "--porcelain"]);
                    vec![String::from_utf8_lossy(&refused.stderr)
                        .trim_end()
                        .lines()
                        .last()
                        .expect("git refuses the list in words")
                        .to_string()]
                }
                Case::FileAtTheScratchRoot => {
                    vec![std::fs::read_dir(&root).unwrap_err().to_string()]
                }
                #[cfg(unix)]
                Case::CannotBeSearched => {
                    let asked = std::fs::symlink_metadata(format!("{one}/.git"));
                    set_mode(&one, 0o755);
                    vec![asked.unwrap_err().to_string()]
                }
                #[cfg(unix)]
                Case::CannotBeRead => {
                    let asked = [
                        std::fs::read_dir(format!("{one}/sealed")),
                        std::fs::read_dir(&two),
                    ];
                    set_mode(&format!("{one}/sealed"), 0o755);
                    set_mode(&two, 0o755);
                    asked.map(|answer| answer.unwrap_err().to_string()).to_vec()
                }
                #[cfg(unix)]
                Case::SixteenCannotBeRead => {
                    let asked = std::fs::read_dir(sealed(0));
                    for n in shuffled {
                        set_mode(&sealed(n), 0o755);
                    }
                    vec![asked.unwrap_err().to_string()]
                }
                #[cfg(unix)]
                Case::CannotBeRemoved => {
                    let asked = [
                        std::fs::remove_dir(format!("{one}/shut/inner")),
                        std::fs::remove_dir(&two),
                    ];
                    set_mode(&format!("{one}/shut"), 0o755);
                    set_mode(&root, 0o755);
                    asked.map(|answer| answer.unwrap_err().to_string()).to_vec()
                }
                _ => Vec::new(),
            };
            let gone: Vec<&String> = stood
                .iter()
                .filter(|path| std::fs::symlink_metadata(path).is_err())
                .collect();
            let running = child
                .as_mut()
                .map(|c| matches!(c.child().try_wait(), Ok(None)));
            let own_tree_there = Path::new(&own_tree).join(".git").exists();
            // (the lines, what is gone of what the row made, the child running)
            let expected: (Vec<String>, Vec<&String>, Option<bool>) = match case {
                Case::CleanTreeOnABranch | Case::TreeOfARenamedRepository => {
                    (vec![kept(&one, GIT_LISTS_A_TREE)], Vec::new(), None)
                }
                Case::LockedTree => (
                    vec![kept(
                        &one,
                        &format!("{GIT_LISTS_A_TREE}, locked kept by hand"),
                    )],
                    Vec::new(),
                    None,
                ),
                Case::TreeWithoutItsGitFile => (
                    vec![kept(&one, &format!("{GIT_LISTS_A_TREE}, {}", words[0]))],
                    Vec::new(),
                    None,
                ),
                Case::HoldsAFile => (
                    vec![kept(&one, GIT_LISTS_NO_TREE), kept(&two, GIT_LISTS_NO_TREE)],
                    Vec::new(),
                    None,
                ),
                Case::HoldsAnEmptyGitDirectory => {
                    (vec![kept(&one, GIT_LISTS_NO_TREE)], Vec::new(), None)
                }
                #[cfg(unix)]
                Case::HoldsALinkOut => (vec![kept(&one, GIT_LISTS_NO_TREE)], Vec::new(), None),
                Case::HoldsOnlyEmptyDirectories | Case::EmptyListing => {
                    (vec![removed(&one)], vec![&one], None)
                }
                #[cfg(unix)]
                Case::HeldByAChild => (vec![kept(&one, GIT_LISTS_NO_TREE)], Vec::new(), Some(true)),
                #[cfg(unix)]
                Case::CannotBeSearched => {
                    (vec![format!("{one}/.git: {}", words[0])], Vec::new(), None)
                }
                #[cfg(unix)]
                Case::CannotBeRead => (
                    vec![
                        format!("{one}/sealed: {}", words[0]),
                        format!("{two}: {}", words[1]),
                    ],
                    Vec::new(),
                    None,
                ),
                #[cfg(unix)]
                Case::SixteenCannotBeRead => (
                    vec![format!("{}: {}", sealed(0), words[0])],
                    Vec::new(),
                    None,
                ),
                #[cfg(unix)]
                Case::CannotBeRemoved => (
                    vec![
                        format!("{one}/shut/inner: {}", words[0]),
                        format!("{two}: {}", words[1]),
                    ],
                    Vec::new(),
                    None,
                ),
                Case::NotJudged | Case::NoScratchRoot => (Vec::new(), Vec::new(), None),
                Case::SixteenShuffled => (
                    (0..16).map(|n| removed(&numbered(n))).collect(),
                    stood.iter().collect(),
                    None,
                ),
                Case::NoRepository => (vec![format!("{desk}: {}", words[0])], Vec::new(), None),
                Case::FileAtTheScratchRoot => {
                    (vec![format!("{root}: {}", words[0])], Vec::new(), None)
                }
            };
            assert_eq!((lines, gone, running), expected, "{row}");
            assert_eq!(
                own_tree_there, !listing_empty,
                "{row}: the item's own tree is as the row made it"
            );
        }
    }
}
