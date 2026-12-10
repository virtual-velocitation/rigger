# 155 - the conductor resolves the run's scratch root in one place

## Goal

The run's scratch root is the directory a run's worktrees, build caches and gate scratch sit
under. The conductor resolves it by spelling out
`crate::worktree::scratch_root_from_env(&self.deps.repo, &self.cfg.workflow.defaults.workdir)` at
seven `RunCtx` sites: `halted_spawn_checkpoint_permitted`, `postmerge_unit_dir`,
`gc_integrated_branches_logged`, `integrate_and_emit`, `stage_worktree` and
`review_only_worktree` in `crates/rigger-conductor/src/conductor.rs`, and
`speculation_lane_worktree` in `conductor/speculation.rs`. An eighth spelling,
`shared_build_cache_paths_of` in `conductor/build_env.rs`, serves `gate_once` and
`RunCtx::shared_build_cache_paths`. A change to what keys the scratch root has to find and change
eight copies, and a copy it misses puts that site's directories under another root.

This spec changes exactly these: one function, `scratch_root_of(cfg, repo)` in
`conductor/build_env.rs`, holds the `scratch_root_from_env` call; `shared_build_cache_paths_of`
calls it; a method, `RunCtx::scratch_root`, calls it for the run's own config and repo; and the
seven `RunCtx` sites call `self.scratch_root()`. Each site resolves the root it resolves now.

OUT: the scratch-root reads outside `crates/rigger-conductor` (the `rigger` binary's, the driver
crates', `rigger replay`'s); what the root is keyed on; and the further cases the Notes name OUT.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The scratch root's precedence (`scratch_root_from_env` over `scratch_root`) | `crates/rigger-worktree-git/src/worktree.rs` | called from one function only |
| The free `_of` resolvers beside their `RunCtx` methods (`build_env_of`, `build_budget_of`, `shared_build_cache_paths_of`) | `conductor/build_env.rs` | `scratch_root_of` joins them |
| The listed-site audits (`production_sources`, `ProductionFile::site`, `site_set`, `list_drift`) | `tests/boundary_audit.rs`, `tests/common/repo.rs` | the sites audit reads through them |
| `RunCtx::for_test` | `conductor.rs` | the method's row builds its `RunCtx` through it |

**MECHANISMS CONSIDERED AND NOT USED.**

- A scratch-root field on `RunCtx` set once at construction: `scratch_root` creates the directory
  and, on the cache-home rung, sweeps orphaned roots, so the field would do both when a `RunCtx`
  is built, where no site does them now.
- `scratch_root_path_from_env`, the variant that creates nothing: each of the seven sites resolves
  the root to place a directory under it, and switching would change when the root is created.
- Changing the signatures of `GateInputs::resolve`, `gate_once` or `run_gate_for_information`:
  they reach the root through `shared_build_cache_paths_of`, whose signature is unchanged.
- Listing the two new items in `LEAF_REGIONS`: `misplaced_leaf_items` reads only names a row
  lists, so no test fails on a name left out, and the sites audit already places both in
  `conductor/build_env.rs`.

**THE HOME, decided here.** `pub(super) fn scratch_root_of(cfg: &Config, repo: &str) -> String`
in `conductor/build_env.rs` answers `crate::worktree::scratch_root_from_env(repo,
&cfg.workflow.defaults.workdir)`, its doc "The run's scratch root for the project at `repo` under
`cfg`: the one resolution `RunCtx::scratch_root` and `shared_build_cache_paths_of` share."
`shared_build_cache_paths_of` reads `let scratch = scratch_root_of(cfg, repo);` and is otherwise
unchanged.

**THE METHOD AND ITS SITES, decided here.** `pub(super) fn scratch_root(&self) -> String` on
`RunCtx`, in `conductor/build_env.rs` beside `shared_build_cache_paths`, answers
`scratch_root_of(self.cfg, &self.deps.repo)`. Each of the seven sites binds `let scratch =
self.scratch_root();` in place of its call, and nothing else at the site changes.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, file, limit or constant.
- Each of the eight sites resolves the root it resolves now, and creates it when it creates it now.
- No interim tree carries a non-test function that no non-test code calls.

## Done when

- [ ] a test proves THE SCRATCH ROOT HAS ONE HOME: a table in
  `crates/rigger-conductor/src/conductor/tests.rs` over a repo directory inside a temporary
  directory, with `defaults.workdir` rows `../scratch` and the absolute path of a second temporary
  directory, and a row with no repo under that absolute path, expects `scratch_root_of(&cfg,
  repo)` to equal `crate::worktree::scratch_root_from_env(repo, workdir)` and
  `shared_build_cache_paths_of(&cfg, repo)` to equal that root joined with
  `SHARED_BUILD_CACHE_NAME` paired with `shared_build_cache_guard_path` of that root. This
  criterion OWNS `scratch_root_of`, its call in `shared_build_cache_paths_of`, and this table;
  the method and the seven sites are criterion THE SITES READ THE HOME's, NOT this one's.
- [ ] a test proves THE SITES READ THE HOME: a row of the same table expects
  `RunCtx::for_test(&cfg, &deps).scratch_root()` to equal `scratch_root_of(&cfg, &deps.repo)` for
  deps whose `repo` is the row's. A test in `tests/boundary_audit.rs` reads each production call
  under `crates/rigger-conductor/src` of `scratch_root_from_env` and of `scratch_root_of` as a
  `file:item` site (`production_sources`, `ProductionFile::site`) and expects the first only at
  `crates/rigger-conductor/src/conductor/build_env.rs:scratch_root_of` and the second only at
  `crates/rigger-conductor/src/conductor/build_env.rs:scratch_root` and
  `crates/rigger-conductor/src/conductor/build_env.rs:shared_build_cache_paths_of`, and a fixture
  row expects a call of `scratch_root_from_env` in another file's function to be reported by file
  and item. `every_spawn_runs_in_a_worktree_never_the_main_repo_checkout`,
  `a_gate_round_never_creates_the_gate_scratch_root` and the tests over `two_unit_gate_runs` pass
  with their assertions unchanged. This criterion OWNS `RunCtx::scratch_root`, the seven sites'
  calls, the audit and its fixture row, and the method's row; `scratch_root_of` is criterion THE
  SCRATCH ROOT HAS ONE HOME's, NOT this one's.

## Notes

**Accepted as read.**

- That each of the seven sites resolves the root it resolves now: each passes `&self.deps.repo`
  and `&self.cfg.workflow.defaults.workdir`, which `RunCtx::scratch_root` passes, and the audit
  proves no site keeps a call of its own.

**Corners:**

- The rows compare against `scratch_root_from_env`, which reads `RIGGER_TMPDIR` as each site does,
  so they hold with it set. They tell the workdir rows apart only with it unset, as in the gate
  battery.
- No row uses an empty `defaults.workdir`: that rung resolves under the cache home and sweeps its
  orphaned roots, which a unit test does not touch.
- A run with no repo resolves the root as now: `scratch_root_of` hands `scratch_root_from_env` the
  empty repo the sites hand it now.

**OUT of scope.**

- `project_scratch_root` (`src/cli/run.rs`), `marker_root` and `cmd_replay` (`src/cli/mod.rs`),
  and the other scratch-root reads in the `rigger` binary and the driver crates.
- Keying the scratch root on the main checkout's root in place of `deps.repo`.
- `repo_admin_lock` and how the code store is keyed.

## Landing order

1. THE SCRATCH ROOT HAS ONE HOME: `shared_build_cache_paths_of` calls `scratch_root_of`, so it
   lands with a caller.
2. THE SITES READ THE HOME, after 1: `RunCtx::scratch_root` lands with its seven callers, and the
   audit passes once they no longer call `scratch_root_from_env`.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
