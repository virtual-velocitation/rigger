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
- `run_deferred_gates` runs each deferred gate with an empty `dir`, so a run started below the
  checkout's root runs its deferred gates there, not at the root of the run's checkout (the
  operator's working directory, on the run branch).

And the plan-critique gate critiques one sequence of rounds two ways. `run_plan_critique_gate`
creates the review tree once per call and `plan_critique_loop` runs every round of the call in
it, so a round reads what an earlier round's spawns left there, while a round a later step enters
runs in a tree `review_only_worktree` has just created off the run branch HEAD. With the
re-planner in that tree, a live re-plan's writes would reach the next round and a parked one's
would not, and an approval could rest on a file no fan-out unit sees.

This spec changes exactly these: `plan_critique_loop` recreates the review tree off the run
branch HEAD after each re-plan; `re_plan` runs an isolated planner in that tree and a planner
with `isolation: none` where it runs now; `run_deferred_gates` hands the gate runner the run's
checkout (`deps.repo`); and the docs THE DOCS names say what the code does.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The plan-critique review tree (`review_only_worktree`: `Worktree::discard`, then `Worktree::create` at `Throwaway::REVIEW.dir_and_branch`; removed by `run_plan_critique_gate`) | `conductor.rs`, `conductor/planning.rs` | recreated after each re-plan; the isolated re-planner runs in it |
| Whether an agent is isolated (`RunCtx::agent_isolated`) | `conductor/adoption.rs` | chooses the re-planner's dir |
| The spawn's build environment (`spawn_env` over `spawn_site`) | `conductor/build_env.rs` | handed the re-planner's dir, as each review tier's spawn is |
| The headless host's write guard (`write_roots(dir, container)`) | `crates/rigger-driver/src/driver/claude_code.rs` | admits the review tree and the spawn's scratch container in place of the driver's directory |
| The gate runner's `dir` (`gate::Runner::run`, `session_dir`) | `crates/rigger-gates-shell/src/gate.rs` | handed the run's checkout at the deferred gates |
| The fixtures `reject_then_approve_critique`, `critique_step_under`, `branch_of`, `Stub` (`dirs_for`, `write_files_by_spawn_id`, `git_by_spawn_id`, `read_file_by_agent`), `RecordingRunner`, `deferred_gate_run` | `conductor/tests.rs`, `tests/common/fixtures/conductor.rs` | the criteria's tables read through them |
| The isolation test `every_spawn_runs_in_a_worktree_never_the_main_repo_checkout` | `conductor/tests.rs` | its per-dir checks move into one helper the re-plan table calls too, no assertion changed |

**MECHANISMS CONSIDERED AND NOT USED.**

- `deps.repo` as the re-planner's dir: the re-planner would still write in the operator's
  checkout, and its per-spawn scratch (`spawn_scratch_root`, the parent of `opts.dir`) would sit
  beside the checkout.
- A worktree of the re-plan's own: a third worktree beside the plan unit's and the review tree.
- Landing the re-planner's commits (`integrate_plan_commits`): the plan unit already carries its
  one `UnitIntegrated`, so the re-plan's shas have none for `commits_to_compensate`; each outcome
  that does not land needs a destination inside the critique loop; and the reviewers' stray
  commits in the same tree would land with them. A spec of its own (OUT).
- `assert_isolated_cwd` at the re-plan: it refuses only an empty dir or the repo, never the tree.
- Recreating the tree at the round's own attempt (`attempts`): the path would move each round,
  and the `Worktree` `run_plan_critique_gate` tears down would name a tree already discarded.
- Resetting the tree in place (`Worktree::restore_reviewed_sha`, a reset and `git clean -fd`): it
  keeps ignored files and reaps nothing rooted in the tree, so a later round would start from
  another tree than the first round's.
- A throwaway tree for the deferred gates, as `Throwaway::POSTMERGE` gives the post-merge re-gate
  (spec 103): their place stays the run's checkout, which `DEFERRED_GATE_WORKFLOW`'s doc in
  `tests/reset_build_cache_periphery.rs` pins. Moving them is a spec of its own (OUT).

**THE TREE IS RECREATED AFTER A RE-PLAN, decided here.** In the round head, after `re_plan` and
`harvest_proposed` return, `plan_critique_loop` calls `self.review_only_worktree(gate_st,
seeded)?`, `seeded` being the attempt the loop starts at, the one `run_plan_critique_gate` keyed
the tree on (both read `self.prior_attempts`). The pair runs mid-loop as at the gate's start:

- The path: `Throwaway::REVIEW.dir_and_branch` keys the dir and branch on the stage and the
  attempt, so the seeded attempt gives back the same pair, and `dir`, which each round's spawns
  are handed, stays the tree's.
- What holds it: `run_plan_critique_gate`'s `review_wt`, a `Worktree` naming the dir and branch
  (no `Drop`), removed on each exit but a park; the recreate's `Worktree` names the same pair and
  is dropped. `discard` takes this live tree as a dead step's: no lock mark, a forced `git
  worktree remove` under the per-repo admin lock, which no caller in the loop holds.
- The base: `discard` deletes the branch and `create` makes it again off the repo's current HEAD,
  the run branch the anchor checks out, so a round entered live and one a later step enters both
  critique the run branch HEAD, and a commit on the deleted branch goes with it.
- No repo: `review_only_worktree` answers `None`.

**THE RE-PLAN'S DIR, decided here.** `re_plan` gains `review_dir: &str`, the dir
`plan_critique_loop` hands its reviewers, and `plan_critique_loop` passes its `dir`. `re_plan`
computes `let dir = if self.agent_isolated(&plan_st.agent) { review_dir } else { "" };` and hands
`dir` to both `spawn_env` and `SpawnOpts.dir`. `SpawnOpts.isolation` stays false, as the review
tiers' spawns in the same tree set it, and no production code reads it. `SpawnOpts.tree_duty`
stays `TreeDuty::None`. A run with no repo has no review tree, so its re-planner's dir stays
empty.

**THE RE-PLANNER'S WRITES, decided here.** A re-plan's product is its `UnitProposed` records.
`REPLAN_LEAD` asks for nothing else, and the spawn carries no tree duty, so no `Stop` hook asks
it to commit; the first-wave producer's `TreeDuty::OwnCommits` and the plan landing (spec 88)
never covered the re-plan. Its records reach the log as now, and `harvest_proposed` reads them
there. What it writes stays in the review tree and goes with it: the recreate discards it before
the gate's next round, and `run_plan_critique_gate` removes the tree (`remove_or_say`) and deletes
its branch on each exit but a park. A commit the re-planner makes no longer lands on the branch
the operator's checkout holds, where today it lands with no scope check, no intent record and no
sha on any `UnitIntegrated`. No later round and no fan-out unit reads what it writes.

**THE DEFERRED GATES' DIR, decided here.** `run_deferred_gates` hands the gate runner
`&self.deps.repo` as `dir`, empty in a run with no repo, as now. Its `target_dir`,
`gate_scratch`, `store_fence`, the shared build-cache pair, the verdict key and the `VerdictRow`
(`unit` and `commit` empty) are unchanged, so a recorded deferred verdict replays as before.
`ExecRunner::run` runs at `session_dir(dir)`, `dir` itself when not empty; `ReplayRunner` reads
no `dir`. A run started at the checkout's root runs them where it did.

**THE DOCS, decided here.**

- Criterion THE GATE'S NEXT ROUND CRITIQUES A FRESH TREE: `plan_critique_loop`'s doc lists the
  recreate among the round head's steps; `run_plan_critique_gate`'s says the tree is recreated
  after each re-plan and torn down on each exit but a park, in place of "on every exit path".
- Criterion THE RE-PLAN RUNS IN THE GATE'S REVIEW TREE: `re_plan`'s doc says an isolated planner
  re-plans in the gate's review tree and one with `isolation: none` in the driver's directory,
  and its inner comment drops the three claims the Goal names; `plan_critique_loop`'s doc says
  `dir` is where the reviewers and an isolated re-planner run; the docs of
  `run_plan_critique_gate`, `review_only_worktree` and `Throwaway::REVIEW` name the gate's
  reviewers and isolated re-planner beside a standalone review stage's reviewers; `spawn_site`'s
  doc names a review-only worktree, whoever runs in it, in place of "`re_plan`'s planner's empty
  dir"; `SpawnOpts.isolation`'s doc (`crates/rigger-domain/src/agent.rs`) says false means the
  spawn does not run in its own unit worktree; and the build-cache test
  `each_spawn_builds_into_the_cache_its_tree_carries_and_a_tree_with_no_unit_sibling_none` says
  "the planner re-planning in the plan-critique review tree" in place of "the planner at the
  empty dir of a re-plan".
- Criterion THE DEFERRED GATES RUN IN THE RUN'S CHECKOUT: `run_deferred_gates`'s doc and inner
  comments say the gate runs in the run's checkout, in place of "dir \"\"".

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, file, limit or constant.
- The first-wave planner, a planner with `isolation: none`, each review tier and a run with no
  repo keep the dirs they are handed now.
- No interim tree carries a non-test function that no non-test code calls.

## Done when

- [ ] a test proves THE GATE'S NEXT ROUND CRITIQUES A FRESH TREE: `critique_step_under` takes the
  run's `repo` and hands `run_branch: branch_of(repo)`, its existing callers handing an empty
  one. A table in `crates/rigger-conductor/src/conductor/tests.rs` runs
  `reject_then_approve_critique(false)` over `critique_cfg` through it, the round-0 adjudicator's
  spawn (`spawn_id("plan-critique", ROLE_ADJUDICATOR, 0)`) writing `marker` into its dir and
  committing it (`write_files_by_spawn_id`, `git_by_spawn_id`) and the adversary reading `marker`
  (`read_file_by_agent`). In a run over `temp_git_project_with_commit`, `defaults.workdir` at
  `<repo>/.rigger-test-scratch` as `scratch_cfg` sets it, the adversary's two dirs
  (`dirs_for("adversary")`) are one path, `read_results` holds nothing for the adversary, and
  nothing is left at the path once the run returns; a tree reused across the rounds hands the
  round-1 adversary the committed marker. In a run with no repo, both dirs are empty. This
  criterion OWNS the recreate in `plan_critique_loop`, the docs THE DOCS gives it,
  `critique_step_under`'s `repo` parameter, and this table; the re-planner's dir is criterion THE
  RE-PLAN RUNS IN THE GATE'S REVIEW TREE's, NOT this one's.
- [ ] a test proves THE RE-PLAN RUNS IN THE GATE'S REVIEW TREE: a table in
  `crates/rigger-conductor/src/conductor/tests.rs` runs `reject_then_approve_critique(false)` over
  `critique_cfg` through `critique_step_under` and compares the re-planner's dir
  (`dirs_for("planner")[1]`) with the round-0 adjudicator's (`dirs_for("judge")[0]`). In a run
  over `temp_git_project_with_commit`, its workdir inside the repo as above and the planner
  isolated, the two are equal, the dir passes the isolation test's per-dir checks through the
  helper both tests call, its file name starts with `rigger-review-`, and nothing is left at it
  once the run returns. With the planner's `isolation` set to `none`, and in a run with no repo,
  the re-planner's dir is empty. This criterion OWNS `re_plan`'s `review_dir` parameter and its
  choice of dir, `plan_critique_loop`'s call, the docs THE DOCS gives it, the per-dir helper, and
  this table; the recreate is criterion THE GATE'S NEXT ROUND CRITIQUES A FRESH TREE's and the
  deferred gates are criterion THE DEFERRED GATES RUN IN THE RUN'S CHECKOUT's, NOT this one's.
- [ ] a test proves THE DEFERRED GATES RUN IN THE RUN'S CHECKOUT: `RecordingRunner` records the
  `dir` handed to each run in invocation order, and `deferred_gate_run` takes the `repo` its deps
  carry, its existing callers handing an empty one. A table over `deferred_gate_run` expects the
  `dir` of the last run of the `deferred` gate to be the repo's path in a run over
  `temp_git_project_with_commit` with `run_branch: branch_of(repo)`, and empty in a run with no
  repo. This criterion OWNS `run_deferred_gates`'s `dir` argument, its doc and inner comments, the
  comment on the deferred gate's empty `dir` in
  `a_deferred_gate_runs_once_at_the_phase_boundary_not_inline`, `RecordingRunner`'s recorded dirs,
  `deferred_gate_run`'s `repo` parameter, and this table; the plan-critique gate is the other two
  criteria's, NOT this one's.

## Notes

**Accepted as read.**

- The re-planner's build environment: `spawn_site` answers no site cache at a `rigger-review-`
  tree as at an empty dir, so `.rigger/workflow.yml`'s `CARGO_TARGET_DIR: "{build_cache}"` is
  left out as now (`spawn_env`'s doc); a build the re-planner runs lands in the review tree, as a
  plan-critique reviewer's does, and goes with it.
- The re-planner's per-spawn scratch: the replay driver assigns it one under the scratch root, the
  parent of `opts.dir` (`spawn_scratch_root`), outside the tree, as it does the review tiers in
  the same tree, and the spawn's terminus reclaims it; the recreate leaves it alone.
- Spec 155 holds the isolation test's assertions; the helper moves them unchanged.
- The doc and comment text the criteria own, which no test reads.

**Corners:**

- A recreate that errs (the discard or the create): the error leaves the round head as the pair's
  error at the gate's start does, `run_plan_critique_gate` tears down what is there
  (`remove_or_say` says nothing of a tree already gone), and the step ends on it. The reject and
  the re-plan are on the log, so the next step creates its tree at the next attempt's path.
- A process still rooted in the tree: `discard` reaps what is rooted under the dir before it
  removes it (spec 79, under the scratch root `review_only_worktree` hands it), as at the gate's
  start. A spawn that parks unwinds the call (`is_parked`), so no spawn of the call is in flight
  at the recreate.
- A re-plan that parks (a parking driver, or an adopting run's operator hold): the parked unwind
  keeps the tree, and the recreate does not run. The reject advanced the gate's attempt, so the
  next step creates a fresh tree off the run branch HEAD at the new attempt's path, and the round
  it enters re-plans nothing: it critiques the HEAD a live re-plan's next round critiques. The
  parked re-planner's records reach the log; its file writes stay in the kept tree, on no branch
  the run reads.
- A park after a reject the call recorded keeps the tree at the call's seeded attempt, a path no
  later step recreates. `sweep_terminal` removes it at the next `rigger run` start when its
  branch tip is an ancestor of the run branch and leaves the `rigger/review/` branch; a tree whose
  branch carries a commit stays. This predates this spec and is owed (Before launch).
- A `plan/replan#<k>` request recorded before this spec lands keeps the empty dir it was recorded
  with (`read_or_park` answers a recorded request `Logged::Requested`), so it runs once in the
  driver's directory: a one-time transition.
- A re-plan the emit guard re-runs (`rerun_once_on_refusal`) takes the same dir.
- `rigger replay` drives the conductor with an empty repo, so it recreates no tree and its re-plan
  and deferred gates' dirs stay empty.

**OUT of scope.**

- Landing a re-planner's commits and files. Owed: a spec that lands a re-plan's spec amendment
  through the plan landing from a durable home, so the gate's next round and the fan-out read it.
- Reaping a kept review tree no later step recreates, and its branch. Owed.
- Moving the deferred gates into a throwaway tree.
- The first-wave planner and the stages with `isolation: none`, which keep their dirs.
- The deferred gate's verdict key, digest, `VerdictRow`, build cache and scratch.
- `cmd_replay` and the canary's spawns.

## Landing order

Lands after spec 155. Each item changes one call and its callee together, so no interim tree holds
an uncalled function.

1. THE GATE'S NEXT ROUND CRITIQUES A FRESH TREE and THE DEFERRED GATES RUN IN THE RUN'S CHECKOUT,
   in either order.
2. THE RE-PLAN RUNS IN THE GATE'S REVIEW TREE, after THE GATE'S NEXT ROUND CRITIQUES A FRESH TREE,
   so no interim tree has a later round read the re-planner's writes.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. Record the owed re-plan landing (`rigger emit DecisionMade` carrying `owed {owner, reason,
   closes}`), its reason the first OUT bullet.
3. Record the owed reaper for a kept review tree and its branch the same way, its reason the
   Corner above.
