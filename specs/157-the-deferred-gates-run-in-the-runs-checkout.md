# 157 - the deferred gates run in the run's checkout

## Goal

A `rigger run` driver hands each gate a working directory (the `dir` of `gate::Runner::run`), and
an empty one means the driver's own directory (`session_dir` in
`crates/rigger-process/src/subprocess.rs`). `run_deferred_gates` runs each deferred gate with an
empty `dir`, so the deferred gates run in the driver's directory. That directory is the run's
checkout (`Deps::repo`, on the run branch), where the doc of `DEFERRED_GATE_WORKFLOW`
(`tests/reset_build_cache_periphery.rs`) says they run, only because `run_cli` refuses a start
from any other directory (`refuse_unless_one_root`, `src/cli/run.rs`) and the driver never
changes its directory: nothing the conductor holds ties the deferred gates to the run's checkout.

This spec changes exactly this: `run_deferred_gates` hands the gate runner the run's checkout
(`deps.repo`), and the docs THE DOCS names say so. Every run today starts at that checkout, so
its deferred gates run where they did.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The gate runner's `dir` (`gate::Runner::run`; `ExecRunner::run` runs at `session_dir(dir)`) | `crates/rigger-gates-shell/src/gate.rs` | handed the run's checkout at the deferred gates |
| The fixtures `RecordingRunner`, `deferred_gate_run`, `Stub.write_file`, `branch_of`, `temp_git_project_with_commit`, `scratch_cfg`'s workdir | `conductor/tests.rs`, `tests/common/fixtures/` | the criterion's table reads through them |

**MECHANISMS CONSIDERED AND NOT USED.**

- A throwaway tree for the deferred gates, as `Throwaway::POSTMERGE` gives the post-merge re-gate
  (spec 103): their place stays the run's checkout, which `DEFERRED_GATE_WORKFLOW`'s doc in
  `tests/reset_build_cache_periphery.rs` pins. Moving them is a spec of its own (OUT).

**THE DEFERRED GATES' DIR, decided here.** `run_deferred_gates` hands the gate runner
`&self.deps.repo` as `dir`, empty in a run with no repo, as now. Its `target_dir`,
`gate_scratch`, `store_fence`, the shared build-cache pair, the verdict key, the `VerdictRow`
(`unit` and `commit` empty) and the dir it hands `emit_gate_verdict` (empty, so an empty digest)
are unchanged, so a recorded deferred verdict replays as before. `ReplayRunner` reads no `dir`.
A run started at the checkout's root runs its deferred gates where it did.

**THE DOCS, decided here.** `run_deferred_gates`'s doc says each gate runs via the gate runner in
the run's checkout (`deps.repo`), in place of "(in the base repo, dir \"\")". Its inner
comments say: above `build_env`, the gate runs in the run's checkout, in place of "runs in the
base repo"; above `shared_build_cache_paths`, the gate measures the tree with no unit worktree,
in place of "with no worktree dir"; above `recorded_evidence`, the runner's dir is the run's
checkout, keeping "dir \"\" -> empty digest" for the digest's dir.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, file, limit or constant.
- Every other gate and every spawn keep the dirs they are handed now.
- No interim tree carries a non-test function that no non-test code calls.

## Done when

- [ ] a test proves THE DEFERRED GATES RUN IN THE RUN'S CHECKOUT: `RecordingRunner` records the
  `dir` handed to each run in invocation order, beside the values it records now, and
  `deferred_gate_run` takes the `repo` its deps carry, its existing callers handing an empty one.
  For a non-empty repo, `deferred_gate_run` sets `run_branch: branch_of(repo)`, sets
  `defaults.workdir` to `<repo>/.rigger-test-scratch` as `scratch_cfg` sets it, and has the
  stage's agent write `feature.rs` (`Stub.write_file`), as
  `gate_measures_the_committed_artifact_not_the_dirty_worktree` does over a repo with no review
  panel, so the unit lands a commit and integrates. A table in
  `crates/rigger-conductor/src/conductor/tests.rs` over `deferred_gate_run` expects the `dir` of
  the one run of the `deferred` gate to be the repo's path in a run over
  `temp_git_project_with_commit`, and empty in a run with no repo. This criterion OWNS
  `run_deferred_gates`'s `dir` argument, the docs THE DOCS names, `RecordingRunner`'s recorded
  dirs, `deferred_gate_run`'s `repo` parameter, and this table.

## Notes

**Accepted as read.**

- `run_gates_at` skips a deferred gate in every selection (`Kind::runs_inline`), the post-merge
  re-gate included, so the `deferred` gate runs once, at `run_deferred_gates`.
- The doc and comment text the criterion owns, which no test reads.
- The comment in `a_deferred_gate_runs_once_at_the_phase_boundary_not_inline` on the deferred
  gate's empty `dir` stays true: that test's run has no repo.

**Corners:**

- A run with no repo: `deps.repo` is empty, so the dir is empty as now.
- A deferred verdict recorded before this spec lands replays under its unchanged key, as now.
- `rigger replay` drives the conductor with an empty repo, so its deferred gates' dir stays
  empty.
- A run whose operator moves the checkout mid-run: `deps.repo` is the path the run resolved at
  its start, as every other path of the run is.

**OUT of scope.**

- Moving the deferred gates into a throwaway tree.
- The deferred gate's verdict key, digest, `VerdictRow`, build cache and scratch.
- The plan-critique gate's re-plan, whose dir is a spec of its own.

## Landing order

Lands after spec 155, as one item: the `dir` argument, its docs and the criterion's table
together.

## Before launch (operator)

1. In one commit, replace
   `specs/157-a-re-plan-runs-in-its-gates-review-tree-and-the-deferred-gates-in-the-runs-checkout.md`
   with this spec at `specs/157-the-deferred-gates-run-in-the-runs-checkout.md` and re-pin
   `tests/spec_lint.rs`'s corpus totals.
