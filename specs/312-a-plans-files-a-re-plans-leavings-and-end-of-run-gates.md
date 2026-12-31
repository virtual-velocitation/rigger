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

- Every unit of a plan names its files. A criterion the planner would leave as its baseline
  unit is proposed all the same, so that it carries the sentence.
- What makes a named path a unit's file is decided in the conductor, over any grounder, in the
  one function every reader of a unit's blast radius uses (`grounded_blast_radius_at`). Only
  what the planner added after the criterion's own words counts (`criterion_remainder`). A
  path elsewhere in a unit's text grounds as today, and the test
  `blast_radius_a_path_the_tree_does_not_hold_grounds_nothing` stands.
- An end-of-run gate judges the tree every piece has settled on, and no other. A piece is
  settled when it has landed; when it ended unmerged because its stage never merges
  (`is_done_unmerged`, `crates/rigger-domain/src/run/accounts.rs`); or when it never started,
  at least one piece it needs has not landed, and every such piece is itself settled. A piece
  escalated for good is not settled, nor is one that waits behind it, so a run with one runs
  no end-of-run gate: such a run is never done and releases nothing. The rule stands once,
  beside `has_ended`, and the driver asks it there. The test that holds the older choice,
  `an_escalated_dep_still_runs_the_whole_tree_deferred_gate`
  (`crates/rigger-conductor/src/conductor/tests.rs:50150`), is rewritten to this rule.
- The fold of a run's record (`RunState`) answers one question for each end-of-run gate: has
  it a pass recorded after the run's last landing. Where it has none the gate runs, also after
  a failure on the whole tree, at every later start. The driver asks the fold. A mark held in
  the driver's memory is not this.
- A run whose plan recorded no end-of-run gate reads as done, and replays a recorded verdict,
  as it does today.
- None of a re-planner's file changes lands. They are refused: named, and gone with the tree.
  A refusal starts no further session and holds no gate.
- No review is in flight at the start of `rigger run`, nor while no driver is alive, and every
  step that needs a review tree creates it again. A review tree found then is a leftover.
- Toward a process still running in a leftover review tree each command keeps its own rule:
  the start of a run ends it, as it does in a unit's tree, and `rigger reset --runs` keeps the
  tree and names the process, as it does for an item's tree.
- A project's own planner persona is not rewritten. This project's keeps its sentence.
- No new kind of record is added.
- Hyphens, not em dashes. Every gate green.

## Done when

- [ ] The plan protocol every project's planner is handed (`render_plan_protocol`,
  `PLAN_COPY_TEXT`) tells it to propose a unit for every criterion, to copy the criterion word
  for word into the unit's criterion field and then to add one sentence that begins with the
  word OWNS and lists each file the unit changes as a backticked path, and says that a unit
  which names no file starts with none. This is wording, made and read by the reviewer.
- [ ] A backticked path in what the planner added after the criterion is among the unit's
  files whether or not the tree holds it yet, under any grounder (`grounded_blast_radius_at`).
  A directory, an absolute path and a path that holds `..` are not. Every file a unit names
  counts toward its review tier and is matched against the high-risk paths, held or not, and a
  unit none of whose files the run branch's tree holds is sent to review as a unit with no
  files is today (`route_review_tier`). This criterion owns what a named path grounds, and
  what the plan review is told is the next one's. A test proves that two units which name the
  same new file are listed as sharing it and are not run side by side where the workflow
  partitions by blast radius. Tests prove the tier of a unit that names only new files, of one
  that names a held file and a new one, and of one whose new files pass the threshold.
- [ ] Where one or more proposed units have no file grounded, the plan review is told which
  units those are and that nothing is known of what they share, and is not told that every
  unit's blast radius is disjoint (`DagOverlap`, `DAG_OVERLAP_DISJOINT`). Pairs that share a
  file are listed as today, and where every unit has files and no two share one the line reads
  as today. This criterion owns what the plan review is told of overlap. A test proves each of
  the three.
- [ ] An end-of-run gate runs only once every piece the run owes or has started is settled
  (`run_deferred_gates`). While a piece is escalated, handed back for a question, parked or
  paused, none runs and no verdict of one is recorded. This criterion owns when the gate runs,
  and what a run needs to be done is the next one's. A test proves it with a piece handed back
  for a question: no verdict before the piece lands, one run of the gate after. Tests prove
  that the gate runs where a stage never merges and where a piece waits behind one that ended
  unmerged, and does not run where a piece waits behind an escalated one or behind both.
- [ ] A run is done only when every end-of-run gate its plan defers has a pass recorded after
  the run's last landing (`done`, `release_ready`, `DONE_TYPES`). A verdict recorded before
  that landing answers for nothing, a gate with no such pass runs again at the next start, and
  a failure on the whole tree is recorded and told also where an earlier failure of the same
  gate is on the log. This criterion owns what a run needs to be done, and lands after the
  criterion before it. A test proves each: an early pass and then the last landing is not done
  until the gate passes again; an early failure and then a pass is done; a failure on the
  whole tree is not done, is told beside an earlier one, and the next start runs the gate
  again; a crash between a failed verdict and its failure record leaves the run not done; and
  `rigger reset --runs` keeps the item of a run whose last piece was landed by hand and whose
  gate has not passed, and says why.
- [ ] After every session of an isolated re-planner that ran, however it ended, and before the
  gate's review tree is created again or an error or a park leaves `re_plan`, each file the
  session changed in that tree, committed or not, is named in a lesson on the gate and in the
  driver's output, which say that a re-planner's file changes do not land. The next round's
  reviewers are handed that lesson, and the re-planner's own task says the same
  (`re_plan_lead`). A re-plan that changed no file goes on as today and writes no lesson. A
  session whose end no driver saw gets no lesson. So the reviewers of a round in which an
  isolated re-planner proposed are told, by the log alone (`re_plan_proposed`), that a
  re-planner's file changes do not land. This criterion owns what becomes of a re-planner's
  file changes, and the removal of a kept tree is the next one's. A test proves it for a
  commit, for uncommitted work, for a session that failed after it wrote, for one that wrote
  nothing, and for a driver that died after a proposal was recorded. A test proves the
  reviewers are not told so where no re-plan proposed, nor where the planner is not isolated.
- [ ] At the start of `rigger run`, and in `rigger reset --runs` while no driver is alive, every
  review tree git lists for this repository under the scratch root is removed together with its
  `rigger/review/` branch, whether or not the branch carries a commit, and a `rigger/review/`
  branch with no tree is deleted (`sweep_terminal_logged`, `reap_items`). A tree git marks
  locked stays with its branch. Each removal is said in one line, which names the files that
  differ in the tree and not who changed them, and a tree that stays or a
  removal that fails is said with its reason and does not stop the command. With a driver alive
  `rigger reset --runs` removes none. This criterion owns the removal of kept review trees and
  their branches. A test proves a tree whose branch carries a commit goes, and a locked one
  stays.

## Out

- The persona a new project is given, and this project's own, which keeps its sentence beside
  the protocol's.
- A file at the root of a project whose name is not read as a path: one with no slash, no
  leading dot and no extension the grounder knows.
- Landing a re-planner's commits, and a planner with `isolation: none`, which re-plans in the
  run's checkout.
- A re-plan that is passed over after a hold that landed before its request was written, as
  it is today.
- Counting review trees in the footprint `rigger validate` prints.
- An end-of-run gate keyed by the commit it judged.
- A `rigger-review-` folder that git no longer lists.
