# 157 - a re-plan runs in its gate's review tree and the deferred gates in the run's checkout

## Goal

A `rigger run` driver hands each spawn a working directory (`SpawnOpts.dir`) and each gate one
(the `dir` of `gate::Runner::run`). An empty one means the driver's own directory
(`session_dir` in `crates/rigger-process/src/subprocess.rs`). The driver never changes its
directory, and `main_worktree_or_refuse` accepts a start from a directory below the checkout's
root, so the driver's directory is the operator's checkout or a directory inside it, on whichever
branch that checkout holds.

Two sites hand an empty directory where the run placed the work elsewhere:

- `re_plan`, which spawns the planner again after a plan-critique reject, hands the re-planner an
  empty `dir`. The project's planner (`.rigger/agents/planner.md`) sets no `isolation`, so
  `AgentDef::isolated` answers true and its first-wave spawn runs in its own worktree. Its
  re-planner alone runs in the operator's checkout, where what it edits or commits lands on the
  checkout's branch outside any worktree's lifecycle. The demo's planner
  (`examples/demo/.rigger/agents/planner.md`) sets `isolation: none` and holds only `Read`, `Grep`
  and `Glob`, so both its spawns run in the driver's directory and write nothing. `re_plan`'s doc
  and inner comment say the planner is `isolation: none`, which holds for the demo's alone, and
  that the first-wave spawn rejects an isolated planner, which holds for neither.
- `run_deferred_gates` runs each deferred gate with an empty `dir`, so a run started from a
  directory below the checkout's root runs its deferred gates there and not over the integrated
  tree at the root.

This spec changes exactly these: `re_plan` runs an isolated planner in the plan-critique gate's
review tree and a planner with `isolation: none` where it runs now; `run_deferred_gates` hands the
gate runner the run's checkout (`deps.repo`); and the docs of `re_plan`, `plan_critique_loop`,
`spawn_site` and `run_deferred_gates` say what the code does.

OUT: the first-wave planner and the stages with `isolation: none`, which keep their dirs; a
re-planner's commits and files, which go with the review tree; and the further cases the Notes
name OUT.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The plan-critique review tree (`review_only_worktree`, removed by `run_plan_critique_gate`) | `conductor.rs`, `conductor/planning.rs` | the isolated re-planner runs in it |
| Whether an agent is isolated (`RunCtx::agent_isolated`) | `conductor/adoption.rs` | chooses the re-planner's dir |
| The spawn's build environment (`spawn_env` over `spawn_site`) | `conductor/build_env.rs` | handed the re-planner's dir, as each review tier's spawn is |
| The gate runner's `dir` (`gate::Runner::run`, `session_dir`) | `crates/rigger-gates-shell/src/gate.rs` | handed the run's checkout at the deferred gates |
| The fixtures `reject_then_approve_critique`, `Stub::dirs_for`, `RecordingRunner`, `deferred_gate_run` | `conductor/tests.rs` | the criteria's tables read through them |

**MECHANISMS CONSIDERED AND NOT USED.**

- `deps.repo` as the re-planner's dir: the re-planner would still write in the operator's
  checkout, and the per-spawn scratch the replay driver assigns (`spawn_scratch_root`, the parent
  of `opts.dir`) would sit beside the checkout.
- A worktree of the re-plan's own: a third worktree to add and tear down beside the plan unit's
  and the review tree.
- The plan unit's worktree, its commits landed by `integrate_plan_commits`: landing a re-plan's
  commits has outcomes of its own that need a spec of their own.
- The review tree's commits landed by `integrate_plan_commits_inner` before the tree is removed:
  the tree is throwaway. A parked re-plan's tree is kept at its attempt's path while the next step
  critiques in a fresh one, so the landing would also have to run from a later step over a tree no
  step owns. The adversary and the adjudicator run in the same tree, so their stray commits would
  land, or fail the landing, with the re-planner's. And a landed re-plan needs answers no
  mechanism gives: the plan unit already carries its one `UnitIntegrated`, so the re-plan's shas
  have none of their own for `commits_to_compensate` to read, and each outcome that does not land
  (`OutOfScope`, `Uncommitted`, `Conflict`) needs a destination inside the critique loop.
- `assert_isolated_cwd` at the re-plan: it refuses only an empty dir or the repo, which the
  chosen dir never is in a run with a repo, so it would add no check.

**THE RE-PLAN'S DIR, decided here.** `re_plan` gains `review_dir: &str`, the dir
`plan_critique_loop` hands its reviewers, and `plan_critique_loop` passes its `dir`. `re_plan`
computes `let dir = if self.agent_isolated(&plan_st.agent) { review_dir } else { "" };` and hands
`dir` to both `spawn_env` and `SpawnOpts.dir`. `SpawnOpts.isolation` stays false, as the review
tiers' spawns in the same tree set it, and no production code reads it. `SpawnOpts.tree_duty`
stays `TreeDuty::None`. A run with no repo has no
review tree (`review_only_worktree` answers `None`), so its re-planner's dir stays empty.

**THE RE-PLANNER'S WRITES, decided here.** A re-plan's product is its `UnitProposed` records.
`REPLAN_LEAD` asks for nothing else, and the re-plan's spawn carries no tree duty
(`TreeDuty::None`), so no `Stop` hook asks it to commit. The first-wave producer's spawn carries
`TreeDuty::OwnCommits`, and its commits under the producer's output land through the plan landing
(spec 88); the re-plan never had that landing. Its records reach the log as now, and
`harvest_proposed` reads them from there. What the re-planner writes stays in the
review tree and goes with it: `run_plan_critique_gate` removes the tree (`remove_or_say`, a forced
`git worktree remove`) and deletes its branch on each exit but a park. A commit the re-planner
makes no longer lands on the branch the operator's checkout holds, where today it lands outside
the plan landing (`integrate_plan_commits`): no scope check, no intent record, and no sha on any
`UnitIntegrated`. The gate's later rounds, in the same tree, read it; the fan-out does not. A spec
amendment or a plan document a re-planner writes reaches no branch.

**THE DEFERRED GATES' DIR, decided here.** `run_deferred_gates` hands the gate runner
`&self.deps.repo` as `dir`, which is empty in a run with no repo, as now. Its `target_dir`,
`gate_scratch`, `store_fence`, the shared build-cache pair, the verdict key and the
`VerdictRow` (`unit` and `commit` empty) are unchanged, so a recorded deferred verdict replays as
before. `ExecRunner::run` runs the command at `session_dir(dir)`, and `ReplayRunner` reads no
`dir`.

**THE DOCS, decided here.** `re_plan`'s doc says an isolated planner re-plans in the gate's review
tree and a planner with `isolation: none` in the driver's directory, and its inner comment drops
the claims that the planner is `isolation: none`, that the first-wave spawn rejects an isolated
planner and that the planner's dir is always empty. `plan_critique_loop`'s doc says `dir` is where
the reviewers and an isolated re-planner run. `spawn_site`'s doc names a review-only worktree,
whether a reviewer or a re-planner runs in it, in place of "`re_plan`'s planner's empty dir".
`run_deferred_gates`'s doc and inner comments say the gate runs in the run's checkout, the
integrated tree, in place of "dir \"\"".

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, file, limit or constant.
- The first-wave planner, a planner with `isolation: none`, each review tier and a run with no
  repo keep the dirs they are handed now.
- No interim tree carries a non-test function that no non-test code calls.

## Done when

- [ ] a test proves THE RE-PLAN RUNS IN THE GATE'S REVIEW TREE: a table in
  `crates/rigger-conductor/src/conductor/tests.rs` runs `reject_then_approve_critique(false)` over
  `critique_cfg` through `run_isolated`, its deps built as `critique_step_under` builds them, and
  compares the re-planner's dir (`dirs_for("planner")[1]`) with the first round's adjudicator's
  (`dirs_for("judge")[0]`). In a run over `temp_git_project_with_commit` with `run_branch:
  branch_of(repo)` and the planner isolated, the two are equal, the dir's file name starts with
  `rigger-review-`, it is not `same_path` as the repo, and nothing is left at it once the run
  returns. In the same run with the planner's `isolation` set to `none`, and in a run with no
  repo, the re-planner's dir is empty. This criterion OWNS `re_plan`'s `review_dir` parameter and
  its choice of dir, `plan_critique_loop`'s call, the docs of `re_plan`, `plan_critique_loop` and
  `spawn_site`, and this table; the deferred gates are criterion THE DEFERRED GATES RUN IN THE
  RUN'S CHECKOUT's, NOT this one's.
- [ ] a test proves THE DEFERRED GATES RUN IN THE RUN'S CHECKOUT: `RecordingRunner` records the
  `dir` handed to each run in invocation order, and `deferred_gate_run` takes the `repo` its deps
  carry, its existing callers handing an empty one. A table over `deferred_gate_run` expects the
  `dir` of the last run of the `deferred` gate to be the repo's path in a run over
  `temp_git_project_with_commit` with `run_branch: branch_of(repo)`, and empty in a run with no
  repo. This criterion OWNS `run_deferred_gates`'s `dir` argument, its doc and inner comments, the
  comment on the deferred gate's empty `dir` in
  `a_deferred_gate_runs_once_at_the_phase_boundary_not_inline`, `RecordingRunner`'s recorded dirs,
  `deferred_gate_run`'s `repo` parameter, and this table; the re-plan is criterion THE RE-PLAN RUNS
  IN THE GATE'S REVIEW TREE's, NOT this one's.

## Notes

**Accepted as read.**

- The re-planner's build environment: `spawn_env` resolves it at `unit_sibling(dir,
  UNIT_CACHE_PREFIX)`, which answers `None` for a `rigger-review-` tree as for an empty dir, so
  the environment it carries is unchanged.
- The re-planner's per-spawn scratch: the replay driver now assigns it one under the parent of
  `opts.dir`, the scratch root, through the derivation (`spawn_scratch_root`) the review tiers in
  the same tree already go through.
- The deferred gate's working directory at run time: `ExecRunner::run` runs the command at
  `session_dir(dir)`, a one-line function that answers `dir` itself when it is not empty.
- The doc and comment text the two criteria own, which no test reads.

**Corners:**

- A re-plan that parks (a parking driver, or an adopting run's operator hold): the gate's parked
  unwind keeps the review tree, so the parked re-planner runs in it, as parked reviewers do. The
  reject before the re-plan advanced the gate's attempt, and `Throwaway::REVIEW.dir_and_branch`
  keys the tree's path on the attempt, so the next step's `review_only_worktree` creates a fresh
  tree at the new attempt's path and the round it enters re-plans nothing (`plan_critique_loop`).
  The kept tree stays at its own path, as it does today. The re-planner's `UnitProposed` records
  reach the log, and its file writes stay in the kept tree, on no branch the run reads.
- A re-plan the emit guard refused and re-ran (`rerun_once_on_refusal`): the rerun takes the same
  dir.
- `rigger replay` drives the conductor with an empty repo, so its re-plan dir and its deferred
  gates' dir stay empty.
- A run started at the checkout's root runs its deferred gates where it ran them before.

**OUT of scope.**

- Landing a re-planner's commits and files. They go with the review tree. Owed: a spec that lands
  a re-plan's spec amendment through the plan landing (`integrate_plan_commits`) from a durable
  home, so the gate's next round and the fan-out both read it.
- The stages with `isolation: none`, which run in the driver's directory as now.
- The deferred gate's verdict key, digest and `VerdictRow`, its build cache and its scratch.
- `cmd_replay` and the canary's spawns.

## Landing order

1. THE RE-PLAN RUNS IN THE GATE'S REVIEW TREE and THE DEFERRED GATES RUN IN THE RUN'S CHECKOUT, in
   either order: each changes one call and its callee together, so no interim tree holds an
   uncalled function.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. Record the owed re-plan landing (`rigger emit DecisionMade` carrying `owed {owner, reason,
   closes}`), its reason the OUT bullet above.
