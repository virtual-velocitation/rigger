use super::{gate, BuildBudget, Config, Error, Event, Path, RunCtx, GATE_SOCKET_ENV};
use rigger_domain::liveness::SpawnMarkers;
use rigger_worktree::discover::{discover, Location};
use std::path::PathBuf;

/// The build environment every gate and spawn of `cfg` carries: the workflow's declared
/// `build.env`, checked by [`gate::BuildEnv::declared`], with `run_base` as
/// [`crate::spawn::RUN_BASE_ENV`] and then `run_branch` as [`crate::spawn::RUN_BRANCH_ENV`]
/// (empty adds nothing). The one resolution [`RunCtx::build_env`] and [`GateInputs::resolve`]
/// share, so every gate and every spawn of a run carries the same declaration, run base and run
/// branch, and [`RunCtx::reviewer_has_build_cache`] reads with neither; its `Err` is the
/// declaration's refusal.
pub(super) fn build_env_of(
    cfg: &Config,
    run_base: &str,
    run_branch: &str,
) -> Result<gate::BuildEnv, Error> {
    Ok(gate::BuildEnv::declared(&cfg.workflow.build)
        .map_err(Error)?
        .with_var(crate::spawn::RUN_BASE_ENV, run_base)
        .with_var(crate::spawn::RUN_BRANCH_ENV, run_branch))
}

/// The machine-wide build budget of `cfg` (spec 65): `build.max_concurrent` slots in the
/// directory every process of the machine shares, which its adapter names. The one resolution [`RunCtx::build_budget`] and [`gate_once`]
/// share.
pub(super) fn build_budget_of(cfg: &Config) -> BuildBudget {
    BuildBudget::new(cfg.workflow.build.max_concurrent, PathBuf::new())
}

/// The unit's review cache beside the worktree at `dir`, which holds every reviewer's own
/// ([`reviewer_cache`]), or `None` when `dir` has no unit sibling - a review-only worktree,
/// whoever runs in it, a canary's.
fn review_cache(dir: &str) -> Option<String> {
    crate::worktree::unit_sibling(dir, crate::worktree::UNIT_REVIEW_CACHE_PREFIX)
}

/// The build cache of the reviewer at `dir` whose role token is `role`: a directory of its own
/// inside the unit's [`review_cache`], so no two reviewers of a unit build into one, and whatever
/// removes the review cache removes them all. Named by the injective
/// [`SpawnMarkers::file_name`], so two role tokens never share one. A
/// role token stays the same over a respawn and a later round, and so does its cache.
pub(super) fn reviewer_cache(markers: &dyn SpawnMarkers, dir: &str, role: &str) -> Option<String> {
    let own = markers.file_name(role)?;
    review_cache(dir).map(|shared| format!("{shared}/{own}"))
}

/// Whether a reviewer spawned at `dir` under `build_env` carries a build cache in its
/// environment, the condition under which its prompt carries [`REVIEWER_BUILD_CACHE`]
/// ([`reviewer_discipline`]): the one predicate every review prompt's flag is read from, the
/// live loop's and the canary's. It needs no role: every reviewer has a [`reviewer_cache`]
/// exactly when `dir` has the [`review_cache`] it lies in.
pub(crate) fn reviewer_carries_build_cache(build_env: &gate::BuildEnv, dir: &str) -> bool {
    !build_env
        .at(&review_cache(dir).unwrap_or_default())
        .cache
        .is_empty()
}

/// The path the scratch root of the project at `repo` is keyed on: the physical main checkout
/// (`Repository::main_root`) when `repo` is the top of a worktree, the main checkout's own or a
/// linked one, however spelled; `repo` as spelled when it lies in no repository (an empty `repo`
/// names none) or below the top of a worktree. Where [`discover`] fails, as when git refuses the
/// repository `repo` lies in, `Err` names `repo` and then that failure, whose text may hold git's
/// stderr on lines of its own.
pub(super) fn scratch_key(repo: &str) -> Result<String, String> {
    match discover(Path::new(repo)) {
        Ok(Some(found)) if found.answer(Location::Prefix).is_empty() => {
            Ok(found.main_root().to_string_lossy().into_owned())
        }
        Ok(_) => Ok(repo.to_string()),
        Err(why) => Err(format!(
            "rigger: the scratch root of {repo} keys on that spelling, as git refuses it: {why}"
        )),
    }
}

/// The run's scratch root for the project at `repo` under `cfg`, keyed on [`scratch_key`]'s
/// answer: the one resolution [`RunCtx::scratch_root`] and [`shared_build_cache_paths_of`]
/// share.
pub(super) fn scratch_root_of(cfg: &Config, repo: &str, log: &dyn Fn(&str)) -> String {
    let key = match scratch_key(repo) {
        Ok(key) => key,
        // A repository that broke keys on the caller's spelling, as no repository does.
        Err(line) => {
            log(&line);
            repo.to_string()
        }
    };
    crate::worktree::scratch_root_from_env(&key, &cfg.workflow.defaults.workdir)
}

/// The shared gate build cache's DIR and guard-lock PATH for the project at `repo` (spec 77
/// criterion 5), both derived from one [`scratch_root_of`] call. The one resolution
/// [`RunCtx::shared_build_cache_paths`] and [`gate_once`] share.
pub(super) fn shared_build_cache_paths_of(
    cfg: &Config,
    repo: &str,
    log: &dyn Fn(&str),
) -> (String, String) {
    let scratch = scratch_root_of(cfg, repo, log);
    let dir = format!("{scratch}/{}", crate::worktree::SHARED_BUILD_CACHE_NAME);
    let guard = crate::worktree::shared_build_cache_guard_path(&scratch);
    (dir, guard)
}

/// The run's `$RIGGER_RUN_BASE` over `events`, the current run's slice: the run branch's tip
/// when the run started, or empty for a run that recorded none.
pub(super) fn run_base_of(events: &[Event]) -> String {
    crate::run::current_run_base_tip(events).unwrap_or_default()
}

impl RunCtx<'_> {
    /// The build environment for this run (the ONE build-environment authority): the
    /// workflow's declared `build.env` and `build.jobs` with the run's recorded base
    /// ([`run_base_env`](Self::run_base_env), folded once from the store) and its branch
    /// ([`run_branch_env`](Self::run_branch_env)), resolved by the one [`build_env_of`] that a
    /// gate build also reaches through [`GateInputs::resolve`] ([`run_gates`](Self::run_gates)),
    /// so a deferred gate ([`run_deferred_gates`](Self::run_deferred_gates)), an agent-spawn
    /// build (every `SpawnOpts.env`) and every other gate can never derive two disagreeing copies.
    ///
    /// A refused declaration is caught by `Config::validate` at run start for the ordinary CLI
    /// entry points (`config::load` calls it before `self.cfg` can exist), but [`run`] is a
    /// `pub` library entry point too: a caller that builds a `Config` by hand and passes it
    /// straight to [`run`] never goes through `config::load`. This function therefore
    /// PROPAGATES the refusal, so a library caller gets the identical loud failure a CLI caller
    /// does.
    pub(super) fn build_env(&self) -> Result<gate::BuildEnv, Error> {
        build_env_of(self.cfg, self.run_base_env(), self.run_branch_env())
    }

    /// Whether a reviewer spawned at `dir` carries a build cache
    /// ([`reviewer_carries_build_cache`]), read over the workflow's declaration with no run base
    /// and no run branch: a site's cache rests on a declared `{build_cache}` variable alone,
    /// never on the run base or branch [`build_env`](Self::build_env) layers on, so the flag
    /// reads no event stream and still agrees with the cache the reviewer's spawn carries.
    pub(super) fn reviewer_has_build_cache(&self, dir: &str) -> Result<bool, Error> {
        Ok(reviewer_carries_build_cache(
            &build_env_of(self.cfg, "", "")?,
            dir,
        ))
    }

    /// The run's own `$RIGGER_RUN_BASE`: the SINGLE resolution the one build environment
    /// ([`build_env`](Self::build_env), and through [`GateInputs::resolve`] every gate) carries
    /// to every gate and every spawn, beside the run's branch
    /// ([`run_branch_env`](Self::run_branch_env)) - never a second, independently re-derived
    /// copy. Folded once, when this context is built, from the run's own `RunStarted` by
    /// [`crate::run::current_run_base_tip`]: the run branch's tip commit sha AT THE MOMENT this
    /// run started, persisted once at mint (`RunStarted::base_tip`) and never re-resolved live -
    /// so a unit that lands mid-run never shifts what a LATER gate diffs against, and the check-in
    /// stage's gates always diff the whole spec's work against the recorded base, never a moving
    /// target.
    ///
    /// Empty (so [`gate::BuildEnv::with_var`] injects nothing) when this run predates the
    /// field - a legacy `RunStarted`; a gate script's own `test -n "$RIGGER_RUN_BASE"` guard then
    /// refuses loud rather than diffing an empty range, the behavior a run with nothing to diff
    /// against needs.
    pub(super) fn run_base_env(&self) -> &str {
        &self.run_base
    }

    /// The run's own `$RIGGER_RUN_BRANCH`: the branch the run integrates onto
    /// ([`Deps::run_branch`]), which the one build environment ([`build_env`](Self::build_env),
    /// and through [`GateInputs::resolve`] every gate) carries beside
    /// [`run_base_env`](Self::run_base_env) to every gate and every spawn. Empty (so
    /// [`gate::BuildEnv::with_var`] injects nothing) for a run that names no branch.
    pub(super) fn run_branch_env(&self) -> &str {
        self.deps.run_branch.as_deref().unwrap_or("")
    }

    /// What a spawn's OWN process carries: `build_env` resolved at `cache`, the build cache the
    /// spawn builds into - the vars the workflow's `build.env` exports there, and the site cache a
    /// `{build_cache}` variable rests on, which the spawn's request builds into - PLUS the gate
    /// socket pair of a run serving a gate channel. `cache` is `None` for a spawn whose dir has no
    /// unit sibling (empty, or not a `rigger-wt-*` unit worktree - a review-only worktree,
    /// `re_plan`'s planner), so a `{build_cache}` variable is left out and every other declared
    /// variable is still exported.
    ///
    /// The SINGLE place every `SpawnOpts.env` is assembled from `build_env`, so every spawn
    /// carries `$RIGGER_RUN_BASE` and `$RIGGER_RUN_BRANCH` beside every gate: the five spawn
    /// call sites ([`reviewer_spawn_opts`](Self::reviewer_spawn_opts) - and through it
    /// [`spawn_sdet_author`](Self::spawn_sdet_author) - the single-lane implementer in
    /// [`run_single_stage`](Self::run_single_stage), each lane in
    /// [`run_speculation`](Self::run_speculation), [`re_plan`](Self::re_plan) and
    /// [`spawn_conflict_resolution_implementer`](Self::spawn_conflict_resolution_implementer))
    /// each pass their own cache through this ONE fn so none can ever derive a disagreeing
    /// copy.
    ///
    /// Every spawn that builds the unit's tree (the implementer, the sdet-author, the planner)
    /// passes its dir's [`worktree::unit_cache_sibling`], the SAME per-unit cache
    /// [`run_gates`](Self::run_gates) points a gate's own build at, so an agent's own
    /// `cargo build` builds where the unit's gates do rather than inside its throwaway worktree. A
    /// reviewer passes its own [`reviewer_cache`]: its reproductions run in scratch worktrees at
    /// whatever sha they probe and must never swap a binary in the cache the unit's gates or
    /// another reviewer use.
    ///
    /// A run serving a gate channel adds its address as [`GATE_SOCKET_ENV`], the
    /// `SSH_AUTH_SOCK` convention, so `rigger gate` in the spawn asks this driver at the path it
    /// bound, whatever temp directory the spawn's host hands its tools.
    pub(super) fn spawn_env(
        &self,
        build_env: &gate::BuildEnv,
        cache: Option<String>,
    ) -> gate::SiteEnv {
        let mut site = build_env.at(&cache.unwrap_or_default());
        site.vars.extend(
            self.gate_address
                .clone()
                .map(|address| (GATE_SOCKET_ENV.to_string(), address)),
        );
        site
    }

    /// The resolved machine-wide build budget for this run (spec 65): re-derived from the
    /// committed `build.max_concurrent` config each call, just like [`build_env`]
    /// (Self::build_env) - a single resolver, called from every gate-build call site
    /// ([`run_gates`](Self::run_gates), [`run_deferred_gates`](Self::run_deferred_gates)),
    /// so no site ever derives its own disagreeing slot count or directory. The slot
    /// directory is left unnamed, which its adapter reads as the one shared by every
    /// rigger process on the machine, never configurable per-project (the budget spans
    /// every project checked out on the machine, so it cannot live under any one
    /// project's own `.rigger/`).
    pub(super) fn build_budget(&self) -> BuildBudget {
        build_budget_of(self.cfg)
    }

    /// The shared gate build cache's DIR and guard-lock PATH (spec 77 criterion 5, BOUNDED
    /// SHARED CACHE), named as `reset_build_cache` (`src/cli/hygiene.rs`) and
    /// `reclaim_shared_build_cache` (`src/cli/mod.rs`) name theirs
    /// ([`worktree::shared_build_cache_guard_path`] plus the shared
    /// [`worktree::SHARED_BUILD_CACHE_NAME`] constant, the ONE naming authority for each). Reset
    /// keys its own pair on the store's owning root as spelled; this pair keys on
    /// [`scratch_key`]'s answer, the physical main checkout for a worktree's top. An absolute
    /// root (`RIGGER_TMPDIR` or `defaults.workdir`) keys on neither, a relative one names one
    /// directory for either spelling of one checkout, and the cache-home default parts for any
    /// two spellings that differ. Where the owning root is a linked worktree, a relative root
    /// parts too unless it resolves to one directory from both checkouts. Wherever the two keys
    /// name different directories, `rigger reset --build-cache` neither guards nor reclaims the
    /// cache a gate build here uses. Both derived from ONE
    /// [`scratch_root_of`] call, just like [`build_env`] (Self::build_env)
    /// and [`build_budget`](Self::build_budget) - never a second, independently-spelled copy.
    /// Returned together (not as two separate methods) so a caller can never thread one
    /// without the other and let them drift out of step.
    ///
    /// Threaded to every gate call whose OWN `target_dir` is empty (the shared/ambient-cache
    /// case); a per-unit build's own `cargo-target-<slug>` cache is never at risk from that
    /// command and passes an empty pair instead (mirroring `target_dir`'s own "empty means
    /// off" convention). The DIR half is that gate's site cache ([`gate::gate_site_cache`]):
    /// `gate::ExecRunner` resolves a declared variable's `{build_cache}` to it, so a workflow
    /// declaring its build tool's target directory over `{build_cache}` builds into exactly the
    /// path the guard protects, wherever RIGGER_TMPDIR or `defaults.workdir` puts it.
    pub(super) fn shared_build_cache_paths(&self) -> (String, String) {
        shared_build_cache_paths_of(self.cfg, &self.deps.repo, self.deps.log)
    }

    /// The run's scratch root: [`scratch_root_of`] over this run's config and repo.
    pub(super) fn scratch_root(&self) -> String {
        scratch_root_of(self.cfg, &self.deps.repo, self.deps.log)
    }
}
