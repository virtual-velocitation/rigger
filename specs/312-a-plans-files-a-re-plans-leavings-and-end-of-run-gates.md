# 312: A plan names its files, a re-plan's leavings are judged, and end-of-run gates judge the whole tree

## Goal

Four things that earlier work found and left owed are closed. A project other than this one is
not told to name each unit's files, so its units start with no files and its plan review is told
they do not overlap. An end-of-run gate runs while a piece is still handed back, and its verdict
answers later for a tree it never saw. What a re-planner writes in its gate's review tree is
thrown away without a word. A review tree kept by a gate that stopped has no one who removes
it once its branch carries a commit, and its branch is never removed.

## What exists today

- The plan protocol every project's planner is handed is built from constants
  (`render_plan_protocol`, `crates/rigger-conductor/src/conductor.rs:9156`). The one that
  speaks of the `criterion` field says "Still copy the criterion text into `criterion`
  (verbatim is safest)" (`PLAN_COPY_TEXT`, `crates/rigger-conductor/src/prompt_surface.rs:46`).
  None asks for files. This project asks for them in its own planner persona
  (`.rigger/agents/planner.md:11`, added by PR 355): the criterion word for word, then one
  sentence that begins `OWNS` and lists each file as a backticked path. The persona a new
  project is given says nothing of files (`SCAFFOLD_AGENTS`, `src/cli/setup.rs:2494`).
- A unit is grounded on its coverage text alone. Text a proposal adds after the criterion is
  kept only where the proposal opens with the criterion's exact words (`part_coverage`,
  `crates/rigger-conductor/src/conductor/planning.rs:1056`).
- The plan review is told "every proposed unit has a DISJOINT blast radius"
  (`DAG_OVERLAP_DISJOINT`, `prompt_surface.rs:670`) whenever no two units share a file
  (`conductor.rs:9425`). A unit with no file grounded shares none, so the line is printed also
  where every unit's row reads "(none grounded)" (`DAG_NO_RADIUS`, `prompt_surface.rs:660`).
- A gate of `kind: deferred` (`crates/rigger-domain/src/gate.rs:56`) runs at the end of a
  run. It runs once no spawn is parked and no piece is paused for manual review
  (`conductor.rs:3641`), which is also true while a piece is escalated or handed back for a
  question: a hand-back records the piece as escalated and sets neither mark
  (`crates/rigger-conductor/src/conductor/wait.rs:764`). Its verdict is recorded under a key
  that names the gate and no commit (`deferred_gate_verdict_key`,
  `crates/rigger-domain/src/ledger.rs:988`; `commit: ""`,
  `crates/rigger-conductor/src/conductor/gates.rs:902`), and every later step acts on that
  record without running the gate (`gates.rs:807`). So a pass recorded with a piece handed back
  answers after that piece lands, and a failure recorded then keeps the run from done for good
  (`deferred_gate_failed`, `ledger.rs:1147`, has no reset). A run is done only with every piece
  landed and no such failure (`done`, `ledger.rs:1210`). This project declares no such gate;
  the workflow a new project is given names the kind (`setup.rs:2149`).
- A plan-critique gate reviews in a throwaway tree, `rigger-review-<stage>-<attempt>` on the
  branch `rigger/review/<stage>-<attempt>` under the scratch root (`review_only_worktree`,
  `conductor.rs:9017`), discarded and created again each time it is asked for
  (`conductor.rs:9032`). An isolated re-planner runs in that tree (`re_plan`,
  `planning.rs:71`), and the tree is created again straight after it (`planning.rs:323`) with
  no look at what it committed or left. A first plan's commits are judged before its tree
  goes (`integrate_plan_commits`, `conductor.rs:8067`, called at `conductor.rs:5991`): commits
  inside the planner's output land on the run branch, work of the output left uncommitted fails
  the stage, and a commit that touches a path outside the output is refused by name.
- The gate removes its tree and branch on every end but a parked one (`planning.rs:210`). The
  start of the next `rigger run` removes a kept tree whose branch tip is an ancestor of the run
  branch and leaves the branch (`sweep_terminal_logged`,
  `crates/rigger-worktree-git/src/worktree.rs:2870`, `:2964`). A tree whose branch carries a
  commit stays. `rigger reset --runs` judges item trees alone (`src/cli/hygiene.rs:1521`).
  Spec 159 left both the landing and the reaping owed (its lines 209 and 211).

## Constraints

- An end-of-run gate judges the tree every piece has landed on, and no other. A run with a
  piece that never lands runs none: such a run is never done and releases nothing. The test
  that holds the older choice, `an_escalated_dep_still_runs_the_whole_tree_deferred_gate`
  (`crates/rigger-conductor/src/conductor/tests.rs:50150`), is rewritten to this rule.
- Whether a recorded verdict of an end-of-run gate still answers is read from the log: where
  the verdict stands against the run's last landing. A mark held in the driver's memory is not
  this.
- A re-planner's output is judged by the first plan's rule and by no second one. A re-plan
  that parked launched no session and has nothing to judge. A re-plan whose output is refused
  is refused as one the emit guard refuses is today (`rerun_once_on_refusal`,
  `planning.rs:92`): it runs once more, told what and why, and a second refusal is the gate's
  error.
- A unit carries one sentence of ownership: a split part's names its part and its files
  together.
- No review is in flight at the start of `rigger run`, nor while no driver is alive, and every
  step that needs a review tree creates it again. A review tree found then is a leftover.
- A project's own planner persona is not rewritten. This project's keeps its sentence.
- No new kind of record is added.
- Hyphens, not em dashes. Every gate green.

## Done when

- [ ] The plan protocol every project's planner is handed (`render_plan_protocol`,
  `PLAN_COPY_TEXT`) tells it to copy the criterion word for word into the unit's criterion field
  and then add one sentence that begins with the word OWNS and lists each file the unit changes
  as a backticked path, and says that a unit which names no file starts with none. This is
  wording, made and read by the reviewer.
- [ ] Where one or more proposed units have no file grounded, the plan review is told which
  units those are and that nothing is known of what they share, and is not told that every
  unit's blast radius is disjoint (`DagOverlap`, `DAG_OVERLAP_DISJOINT`). Pairs that share a
  file are listed as today, and where every unit has files and no two share one the line reads
  as today. This criterion owns what the plan review is told of overlap, and the planner's
  protocol is the first one's. A test proves each of the three.
- [ ] An end-of-run gate runs only once every piece the run owes or has started has landed
  (`run_deferred_gates`, `unit_tally`). While a piece is escalated, handed back for a question,
  parked or paused, none runs and no verdict of one is recorded. This criterion owns when the
  gate runs, and what an earlier verdict answers is the next one's. A test proves it with a
  piece handed back for a question: no verdict before the piece lands, one run of the gate
  after.
- [ ] A verdict of an end-of-run gate recorded before the run's last piece landed answers for
  nothing: the gate runs again once every piece has landed, a pass recorded before then does not
  count toward release-ready (`release_ready`), and a failure recorded before then keeps the run
  neither from done (`done`) nor from release-ready once the gate has passed on the whole tree.
  This criterion owns what a verdict recorded earlier answers, and lands after the criterion
  before it, whose rule decides when the gate runs again. A test proves it on a log that holds
  such a pass and on one that holds such a failure.
- [ ] When an isolated re-planner's session ends, what it committed in the gate's review tree
  and what it left there is judged as a first plan's is (`integrate_plan_commits`), before the
  tree is created again: commits inside the planner's output are on the run branch when the next
  round reads the plan, work of the output left uncommitted is refused, and a commit that
  touches a path outside the output is refused by name. A re-plan that wrote nothing goes on as
  today. This criterion owns the judging of a re-planner's output, and the removal of a kept
  tree is the next one's. A test proves each of the three.
- [ ] At the start of `rigger run`, and in `rigger reset --runs` while no driver is alive, every
  review tree git lists for this repository under the scratch root is removed together with its
  `rigger/review/` branch, whether or not the branch carries a commit, and a `rigger/review/`
  branch with no tree is deleted (`sweep_terminal_logged`, `reap_items`). Each removal is said
  in one line, and one that fails is said and does not stop the command. With a driver alive
  `rigger reset --runs` removes none. This criterion owns the removal of kept review trees and
  their branches. A test proves a tree whose branch carries a commit goes.

## Out

- The persona a new project is given, and this project's own, which keeps its sentence beside
  the protocol's.
- A planner with `isolation: none`, which re-plans in the run's checkout.
- Counting review trees in the footprint `rigger validate` prints.
- An end-of-run gate keyed by the commit it judged.
- A crash between a re-planner's hand-back and the judging of its tree: what it wrote there is
  lost, as the discard at the gate's next start loses it today.
- A `rigger-review-` folder that git no longer lists.
