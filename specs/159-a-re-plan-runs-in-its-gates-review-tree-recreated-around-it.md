# 159 - a re-plan runs in its gate's review tree, recreated around it

## Goal

A `rigger run` driver hands each spawn a working directory (`SpawnOpts.dir`). An empty one means
the driver's own directory (`session_dir` in `crates/rigger-process/src/subprocess.rs`): the
operator's checkout or a directory inside it, on whichever branch that checkout holds.

`re_plan`, which spawns the planner again after a plan-critique reject, hands the re-planner an
empty `dir`. The project's planner (`.rigger/agents/planner.md`) sets no `isolation` and holds
`Bash`, so `AgentDef::isolated` answers true and its first-wave spawn runs in its own worktree,
while its re-planner runs in the operator's checkout, where what it edits or commits lands on
the checkout's branch outside any worktree's lifecycle. The demo's planner
(`examples/demo/.rigger/agents/planner.md`) sets `isolation: none` and holds only `Read`, `Grep`
and `Glob`, so both its spawns run in the driver's directory and write nothing. `re_plan`'s doc
and inner comment say the planner is `isolation: none`, which holds for the demo's alone, and
that the first-wave spawn rejects an isolated planner, which it does not: it runs one in its own
worktree.

The plan-critique gate's review tree is the place an isolated re-planner belongs, but as it
stands it would hand the re-planner what the reject's adversary and adjudicator left there, and
hand the gate's next round what the re-planner leaves. `run_plan_critique_gate` creates the tree
once per call, so today a round entered in the same call reads what the earlier round's spawns
left, while a round a later step enters runs in a tree just created off the run branch HEAD.

This spec changes exactly these: on a retry `plan_critique_loop` recreates the review tree off
the run branch HEAD before the re-plan and again before the next round's critique; `re_plan`
runs an isolated planner in that tree and a planner with `isolation: none` where it runs now;
and the docs THE DOCS names say what the code does.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The plan-critique review tree (`review_only_worktree`: `Worktree::discard`, then `Worktree::create` at `Throwaway::REVIEW.dir_and_branch`; removed by `run_plan_critique_gate`) | `conductor.rs`, `conductor/planning.rs` | called twice more on a retry; the isolated re-planner runs in it |
| Whether an agent is isolated (`RunCtx::agent_isolated`) | `conductor/adoption.rs` | chooses the re-planner's dir |
| The spawn's build environment (`spawn_env` over `spawn_site`) | `conductor/build_env.rs` | handed the re-planner's dir, as each review tier's spawn is |
| The headless host's write guard (`write_roots(dir, container)`) | `crates/rigger-driver/src/driver/claude_code.rs` | admits the review tree and the spawn's scratch container in place of the driver's directory |
| The fixtures `reject_then_approve_critique`, `critique_step_under`, `critique_cfg`, `branch_of`, `Stub` (`dirs_for`, `write_files_by_spawn_id`, `git_by_spawn_id`, `read_file_by_agent`, `read_results`) | `conductor/tests.rs`, `tests/common/fixtures/` | the criterion's table reads through them |
| The per-dir checks of `every_spawn_runs_in_a_worktree_never_the_main_repo_checkout` | `conductor/tests.rs` | move into one helper the table calls too, no assertion changed |

**MECHANISMS CONSIDERED AND NOT USED.**

- A throwaway tree of the re-planner's own: a new `Throwaway` kind is a new constant, with its
  own create, teardown, parked-unwind rule and reaper; and the review tree would still need a
  recreate before the next round, or a round entered in the same call would read what the
  reject's reviewers left. Two calls of the pair the gate already makes add none of these.
- One recreate only: before the re-plan alone, the re-planner's writes reach the next round;
  after it alone, the re-planner starts from what the reject's reviewers left.
- `deps.repo` as the re-planner's dir: the re-planner would still write in the operator's
  checkout, and the reclaim of its per-spawn scratch (`spawn_scratch_root`, the parent of
  `opts.dir`) would look beside the checkout.
- Landing the re-planner's commits (`integrate_plan_commits`): the plan unit already carries its
  one `UnitIntegrated`, so the re-plan's shas have none for `commits_to_compensate`, and the
  reviewers' stray commits in the same tree would land with them. A spec of its own (OUT).
- `assert_isolated_cwd` at the re-plan: it refuses only an empty dir or the repo, never the tree.
- Recreating at the round's own attempt (`attempts`): the path would move each round, and the
  `Worktree` `run_plan_critique_gate` tears down would name a tree already discarded.
- Resetting the tree in place (`Worktree::restore_reviewed_sha`, a reset and `git clean -fd`): it
  keeps ignored files and reaps nothing rooted in the tree.

**THE TREE IS RECREATED AROUND A RE-PLAN, decided here.** In the round head's retry arm,
`plan_critique_loop` calls `self.review_only_worktree(gate_st, seeded)?` before `re_plan`, and
again after `harvest_proposed` returns. `seeded` is the attempt the loop opens at, read from
`self.prior_attempts` as `attempts` first is, the one `run_plan_critique_gate` keyed the tree on.
The escalate arm, the spec-defect stop and a round a later step enters (no reject this call
recorded) recreate nothing. Each call runs the pair as at the gate's start:

- The path: `Throwaway::REVIEW.dir_and_branch` keys the dir and branch on the stage and the
  attempt, so the seeded attempt gives back the same pair, and `dir`, which every spawn of the
  loop is handed, stays the tree's.
- What holds it: `run_plan_critique_gate`'s `review_wt`, a `Worktree` naming the dir and branch
  (no `Drop`), removed with its branch on each exit but a park; each recreate's `Worktree` names
  the same pair and is dropped. `discard` takes this live tree as it takes a dead step's: no lock
  mark, a forced `git worktree remove` under the per-repo admin lock, which no caller in the loop
  holds.
- The base: `discard` deletes the branch (`-D`) and `create` makes it again off the repo's
  current HEAD, the run branch the anchor checks out, so a commit on the deleted branch goes with
  it.
- No repo: `review_only_worktree` answers `None`.

What each spawn of the gate starts from, then: a round's adversary and a re-planner start in a
tree holding the run branch HEAD alone; a round's adjudicator starts in its adversary's tree, as
now, so it can read what its adversary wrote; a re-plan's `~retry1` (`rerun_once_on_refusal`)
starts in the tree its refused attempt wrote in, since the retry is the same re-plan told why
its record was refused. A round a later step enters runs both its reviewers in the tree that
step creates, a parked adversary among them, since the host launches a spawn a later step asks
for again with the dir that step hands it (Notes).

**THE RE-PLAN'S DIR, decided here.** `re_plan` gains `review_dir: &str`, the dir
`plan_critique_loop` hands its reviewers, and `plan_critique_loop` passes its `dir`. `re_plan`
computes `let dir = if self.agent_isolated(&plan_st.agent) { review_dir } else { "" };` and hands
`dir` to both `spawn_env` and `SpawnOpts.dir`. `SpawnOpts.isolation` stays false, as the review
tiers' spawns in the same tree set it, and no production code reads it. `SpawnOpts.tree_duty`
stays `TreeDuty::None`. A run with no repo has no review tree, so its re-planner's dir stays
empty.

**THE RE-PLANNER'S WRITES, decided here.** A re-plan's product is its `UnitProposed` records.
`REPLAN_LEAD` asks for nothing else and the spawn carries no tree duty, so no `Stop` hook asks it
to commit; the first-wave producer's `TreeDuty::OwnCommits` and the plan landing (spec 88) never
covered the re-plan. Its records reach the log as now, and `harvest_proposed` reads them there.
What it writes or commits stays in the review tree on its `rigger/review/` branch: the second
recreate discards both before the gate's next round, and a park keeps them in a tree no later
step critiques in (Corners). The fan-out units' trees branch off the run branch, so no later
round and no fan-out unit reads what the re-planner writes, and a commit it makes no longer
lands on the branch the operator's checkout holds.

**THE DOCS, decided here.** `re_plan`'s doc says an isolated planner re-plans in the gate's
review tree and one with `isolation: none` in the driver's directory, and its inner comment drops
the three claims the Goal names. `plan_critique_loop`'s doc lists both recreates among the round
head's steps, says `dir` is where the reviewers and an isolated re-planner run, and says the
wrapper tears the tree down on each exit but a park, in place of "on EVERY exit path".
`run_plan_critique_gate`'s doc says the tree is recreated around each re-plan and torn down on
each exit but a park, in place of "on every exit path". The `Throwaway` type doc and
`review_only_worktree`'s inner comment say the tree carries no durable checkpoint and may be
written by an isolated re-planner, dropping "read-only". The docs of `review_only_worktree` and
`Throwaway::REVIEW` name the gate's reviewers and isolated re-planner beside a standalone review
stage's reviewers. `spawn_site`'s doc names a review-only worktree, whoever runs in it, in place
of "`re_plan`'s planner's empty dir". `SpawnOpts.isolation`'s doc
(`crates/rigger-domain/src/agent.rs`) says false means the spawn does not run in its own unit
worktree. The build-cache test
`each_spawn_builds_into_the_cache_its_tree_carries_and_a_tree_with_no_unit_sibling_none` says
"the planner re-planning in the plan-critique review tree" in place of "the planner at the empty
dir of a re-plan".

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, file, limit or constant.
- The first-wave planner, a planner with `isolation: none`, each review tier and a run with no
  repo keep the dirs they are handed now.
- No interim tree carries a non-test function that no non-test code calls.

## Done when

- [ ] a test proves A RE-PLAN RUNS IN A FRESH REVIEW TREE: `critique_step_under` takes the run's
  `repo`; for a non-empty one it hands `run_branch: branch_of(repo)` and sets `defaults.workdir`
  to `<repo>/.rigger-test-scratch` as `scratch_cfg` sets it, and its existing callers hand an
  empty one. The isolation test's per-dir checks move into one helper both tests call, every
  assertion unchanged, its comments saying the cwd is a rigger worktree, not the repo root, in
  place of "under the temp dir" and "worktrees live in temp_dir()". A table in
  `crates/rigger-conductor/src/conductor/tests.rs` runs `reject_then_approve_critique(false)` over
  `critique_cfg` through `critique_step_under`, its `Stub` extended so the round-0 adjudicator
  (`spawn_id("plan-critique", ROLE_ADJUDICATOR, 0)`) writes and commits `reviewed`, and the
  re-plan (`spawn_id("plan", ROLE_REPLAN, 1)`) writes and commits `replanned`, in their dirs
  (`write_files_by_spawn_id`, `git_by_spawn_id`), while the planner reads `reviewed` and the
  adversary and the worker read `replanned` (`read_file_by_agent`). In a run over
  `temp_git_project_with_commit` with the planner isolated: the re-planner's dir
  (`dirs_for("planner")[1]`), the round-0 adjudicator's (`dirs_for("judge")[0]`) and the round-1
  adversary's (`dirs_for("adversary")[1]`) are one path, which passes the helper and whose file
  name starts with `rigger-review-`; the worker spawned (`dirs_for("worker")` is not empty);
  `read_results` holds nothing for the planner, the adversary or the worker; and nothing is left
  at the path once the run returns. With the planner's `isolation` set to `none`, and in a run
  with no repo, the re-planner's dir is empty. This criterion OWNS both recreate calls in
  `plan_critique_loop`, `re_plan`'s `review_dir` parameter and its choice of dir, the docs THE
  DOCS names, `critique_step_under`'s `repo` parameter, the per-dir helper, and this table.

## Notes

**Accepted as read.**

- `rigger run` drives the headless host behind the held driver (`HeldDriver`,
  `src/cli/run.rs`), which launches each spawn and waits on its result
  (`crates/rigger-driver/src/driver/replay.rs`'s module doc). It parks a spawn only on an
  operator hold, before the launch, in an adopting run or once a spawn of the drive has parked,
  or on the API's refusal of a launch (`wait_out_the_hold`, `park_the_refused`). A
  parked spawn a later step asks for again launches with the dir that step hands it, a recorded
  request included (`Driver::before_launch`), and a parked re-plan is not asked for again.
- The re-planner's build environment: `spawn_site` answers no site cache at a `rigger-review-`
  tree as at an empty dir, so `.rigger/workflow.yml`'s `CARGO_TARGET_DIR: "{build_cache}"` is
  left out as now; a build the re-planner runs lands in the review tree and goes with it.
- The re-planner's per-spawn scratch: the headless host keeps it under its scratch root
  (`spawn_scratch_path`), the parent of the review tree and the root its terminus reclaims under
  (`spawn_scratch_root`), outside the tree, as for the review tiers in the same tree; the recreate
  leaves it alone.
- The re-planner's `rigger emit` runs from a linked worktree under the scratch root, as the
  first-wave planner's does from its own.
- Spec 155 holds the isolation test's assertions; the helper moves them unchanged.
- The doc and comment text the criterion owns, which no test reads.

**Corners:**

- A recreate that errs (the discard or the create): the error returns from the round head
  (`?`), `run_plan_critique_gate` tears down what is there (`remove_or_say` says nothing of a
  tree already gone), and the step ends on it. The reject is on the log, so the next step creates
  its tree at the next attempt's path.
- A process still rooted in the tree: `discard` reaps what is rooted under the dir before it
  removes it (spec 79, under the scratch root `review_only_worktree` hands it). Each spawn of the
  loop returns before the round head goes on, so no spawn of the call is in flight at a recreate.
- A re-plan that parks: the second recreate does not run, and the parked unwind keeps the tree,
  holding the run branch HEAD and what a refused session wrote before the refusal (nothing on an
  operator hold). The reject advanced the gate's attempt, so the next step creates a fresh tree
  at the new attempt's path, and the round it enters re-plans nothing, as now: it critiques in a
  tree holding the run branch HEAD alone.
- A park or a crash after a reject the call recorded keeps the tree at the call's seeded attempt,
  a path no later step recreates. `sweep_terminal` removes it at the next `rigger run` start when
  its branch tip is an ancestor of the run branch and leaves the `rigger/review/` branch; a tree
  whose branch carries a commit, such as one a re-planner live at a crash made, stays. Owed
  (Before launch).
- A `plan/replan#<k>` request an earlier binary recorded and left unanswered is not asked for
  again, since a round a later step enters re-plans nothing, so its empty dir launches nothing.
- `rigger replay` drives the conductor with an empty repo, so it recreates no tree and its
  re-planner's dir stays empty.

**OUT of scope.**

- Landing a re-planner's commits and files. Owed: a spec that lands a re-plan's spec amendment
  through the plan landing from a durable home, so the gate's next round and the fan-out read it.
- Reaping a kept review tree no later step recreates, and its branch. Owed.
- The first-wave planner and the stages with `isolation: none`, which keep their dirs.
- `cmd_replay` and the canary's spawns.

## Landing order

Lands after spec 155, as one item: both recreates, the re-planner's dir, the docs and the table
together, so no interim tree has the re-planner write into a tree a later round reads.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. Record the owed re-plan landing (`rigger emit DecisionMade` carrying `owed {owner, reason,
   closes}`), its reason the first OUT bullet.
3. Record the owed reaper for a kept review tree and its branch the same way, its reason the
   park-or-crash Corner.
