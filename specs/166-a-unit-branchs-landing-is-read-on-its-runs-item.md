# 166 - a unit branch's landing is read on its run's item

## Goal

After spec 164 a run lands its units on its spec's item, `rigger/item/<stem>`, and `rigger-run`
(`RUN_BRANCH`, `src/cli/mod.rs`) is gone. Two readers still judge a unit's landing on it.
`reap_dead_run_branch` (`src/cli/mod.rs`), the run-start orphan sweep's judge, fails its
`in_history` read on the absent branch, so it keeps each earlier run's unit branch it judges,
naming it; and it judges a branch only when `reclaim_orphan_scratch` removes that branch's tree in
the same start, so a branch whose tree went earlier is never judged again. `close_landed_units`
(`src/cli/hygiene.rs`) asks `landed_branch_tip` about `rigger-run`, which answers none, so `rigger
reset --runs` leaves a hand-landed unit open.

This spec makes exactly these true, and nothing else:

1. At each `rigger run` start that reaches the orphan sweep's `read_run` arm, the sweep skips, as
   at HEAD, a branch the workflow declares (the stage branches every item shares) and one the
   current run's units started, saying nothing of either. It judges each other unit branch not
   checked out in a tree git lists against the item its run's spec names: (a) it deletes one whose
   item holds its tip; (b) it keeps one of the current run's item that the item lacks, whatever
   that item's last run reads; (c) it deletes one of another item that the item lacks once that
   item's last run reads done (on the base that run recorded, when the item exists) over the log
   and the episodes `rigger reset --runs` moved beside it, naming the restore; (d) it keeps the
   rest it judges, and one git refuses to delete. Each kept branch's line names why.
2. When `rigger reset --runs` judges the current run's hand-landed units (no driver alive and no
   spawn of the run awaiting its result, as at HEAD), it reads each unit's landing on that run's
   item in place of `rigger-run`, and its closed and left-open lines name the item.

OUT: an item tree no item names (spec 169); `rigger validate`'s count of item trees, `rigger
status`, the dashboard and `rigger watch` (spec 168); where the configuration is read (spec 167);
deleting an item (spec 163).

## Design

**RELIES ON.**

| Spec | What spec 166 relies on | What spec 166 changes in it |
|---|---|---|
| 156 | the naming audit `only_the_callers_and_the_kept_readers_name_run_branch` (`tests/boundary_audit.rs`) lists `src/cli/mod.rs:reap_dead_run_branch` and `src/cli/hygiene.rs:close_landed_units` as kept readers | C1 and C2 each delete their site |
| 163 | `item_branch`, `branches_under`, `delete_branch_at` (tip-checked `git branch -D`), `item_landed` (THE JUDGE's five steps); `registered_branch_at`, which `reap_items` and `reclaim_orphan_scratch`'s keep of a tree registered on an item branch read; `reset_runs` calls `reap_items` after `close_landed_units`, over the stream re-read after the close | THE JUDGE's steps 1 and 2 become `item_last_run` and its step 4 `run_done`, which `item_landed` calls in its own order, so its answers are unchanged |
| 164 | a start's item is `item_branch(spec_stem(spec))` of the spec path it is handed, made or reused before the orphan sweep; no start runs while `refs/heads/rigger-run` exists | nothing |
| 165 | a start handed a spec whose stem is empty is refused; a start with no spec drives `rigger/item/-no-spec`; a start refuses to adopt a run whose recorded spec gives another item (THE RENAMED SPEC, C4), so a run's item is `item_branch(spec_stem(spec))` of its `RunStarted` | nothing |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `reclaim_orphans_at_start` (its `read_run` arm and summary line); `reclaim_orphan_scratch` (removes `rigger-wt-` trees and unit caches no live unit owns) | `src/cli/run.rs`, `src/cli/mod.rs` | THE PASS's home; the removal unchanged |
| `reap_dead_run_branch`'s first five arms: `owner_names` against `declared_unit_branches`, `conductor::branch_start` (run and stemmed spec of the last unit start recording the branch), `runscope::current_run_id` | `src/cli/mod.rs`, `crates/rigger-conductor/src/conductor.rs` | unchanged, lines included, but the first arm's `UNIT_BRANCHES` test (mod.rs:4313) |
| `conductor::current_run_spec` (the last `RunStarted`'s spec, stemmed) | `conductor.rs` | the current run's item |
| `branch_present` (fail closed), `in_history` (fail closed), `landed_branch_tip` (a tip moved from its reflog's oldest entry and an ancestor of the ref handed; none on any failure), `listed` (the `git worktree list --porcelain` entries) | `crates/rigger-worktree-git/src/worktree.rs` | the item's presence; held; THE CLOSE's oracle; `checked_out_branches` |
| `ADOPTION_TYPES` (run and unit lifecycle), `PERCEPTION_TYPES`, `EventStore::read_stream_typed` | `crates/rigger-domain/src/run/read.rs`, `crates/rigger-domain/src/retention.rs`, the event store | THE PASS's two reads |
| `with_archived_episodes(db, selection, live)` (spec 143): `live` merged by position with the run stream of `episodes.db` (`EPISODE_ARCHIVE`) beside the log at `db`; `live` unchanged when the store is not sqlite or no archive file stands there; `Err` naming the archive when it cannot be opened or read | `src/cli/mod.rs` | THE PASS's done read |
| `ledger::project`, `RunState.spec_path`, `ledger::spec_stem` | `crates/rigger-domain/src/ledger.rs` | THE CLOSE's item |

**CONSIDERED AND NOT USED.** `on_the_base` alone as the test for an abandoned branch: a crashed
run's item holding no commit of its own is on its base, so the unit branches its relaunch adopts
would go; `item_landed` adds the done read. `ADOPTION_TYPES` as the done read: it lacks
`DagRecorded` and `DeferredGateFailed`, which `RunState::done` folds. The log alone as the done
read: spec 143's move takes an earlier run's rows of those types to `episodes.db`, after which a
run that owed a unit it never started reads done. `Worktree::delete_branch`: it reads a failed
presence check as no branch and checks no tip. Judging a branch a registered tree holds: git
refuses its deletion, and `reclaim_orphan_scratch` already names a tree it keeps. Judging only the
branch of a tree removed in the same start, as now. A `history` narrowed to the types
`RunState::done` reads (`owed`, unit statuses, `deferred_gate_failed`, ledger.rs:949-978):
`ledger::project` keeps no table of the types it folds, so a hand list beside it drifts when the
fold changes, and `with_archived_episodes` (mod.rs:2450) reads the archive whole for `stats_lines`
and `read_model_drift`, so a narrowed archive read would be a second reader of that file.

**THE PASS, decided here.** `reclaim_orphan_scratch(repo, root, run_units, declared_units) -> usize`
loses its `reaped` parameter at every call, and the line naming a branch its `registered_branch_at`
read failed on: that tree goes as any other, and the pass judges its branch once the tree is gone.
The read stays for spec 163's keep of a tree registered on an item branch. Trees and caches go as
now. `reclaim_orphans_at_start` gains the log's path and its `StoreSelection`, which `run_cli` holds
(`loc.file("events.db")`, `selection`). In its `read_run` arm, after the removal and its summary
line:

1. `checked_out_branches(repo) -> Result<HashSet<String>, Error>` (new, `worktree.rs`, beside
   `registered_branch_at`) answers the branch of every entry `listed` reads, the main checkout's
   and a marked entry's included; then `branches_under(repo, &[UNIT_BRANCHES])`. Either's `Err` is
   one line, `rigger run: orphan sweep: unit branches not judged: {e}`, and judges nothing.
2. Each unit branch no registered tree has checked out, in name order, goes to
   `reap_dead_run_branch(repo, branch, tip, lifecycle, history, declared)` with the tip
   `branches_under` read; its line, when it has one, is said.
3. Each read is made once, at its first use. `lifecycle` is HEAD's `read_stream_typed(STREAM, 0,
   TypeSelection::Only(&ADOPTION_TYPES))`, made before the first branch step 2 judges; it serves
   the first five arms and arms 1 to 3, and no type of it is in `EPISODIC_TYPES`, so the log holds
   it whole. `history` is made when a branch first reaches arm 4: `with_archived_episodes(db,
   selection, ..)` over `read_stream_typed(STREAM, 0, TypeSelection::Except(&PERCEPTION_TYPES))`,
   every run's events but perception with the episodes `rigger reset --runs` moved to
   `.rigger/episodes.db` merged back by position, so `RunState::done` over an earlier run's window
   answers what it answered before the move. A start with no unheld unit branch makes no read
   beyond `read_run`'s.

`history` costs, at each start where a branch reaches arm 4, a read of the log's run stream but
perception and a read of the archive's whole run stream, spawn prompts included; a branch arm 4
keeps (its run not done) makes every start pay it until the branch goes, and a start whose
branches all stop before arm 4 pays neither read.

No unit branch pins an item (spec 163 judges an item alone), and a unit finding its name held by a
branch another spec's unit started sets it aside (`adopt_prior_criterion_branch`,
`crates/rigger-conductor/src/conductor/adoption.rs`), so the pass serves tidiness alone: without it
a branch whose tree went in an earlier start, or whose item spec 163 deleted, stays until an
operator deletes it. A branch a registered tree holds is judged in the start that removes its tree.

**THE ARMS, decided here.** `reap_dead_run_branch(repo, branch, tip, lifecycle, history,
declared_units)` takes the tip THE PASS read, so its own `branch_tip` read and that arm go, and so
does its first arm's `UNIT_BRANCHES` test, since THE PASS hands it only branches under
`UNIT_BRANCHES`. Its first five arms and their lines stay, over `lifecycle`: a declared branch and
the current run's say nothing; a failed read, no unit start recording the branch
and no run before that start keep it, named. With `item = item_branch(spec)` of the spec
`branch_start` answers and `this = item_branch(&current_run_spec(lifecycle))`, each later arm keeps
the branch with the line `rigger run: orphan sweep: kept branch {branch} - {why}`, or deletes it:

1. `branch_present(repo, item)` fails: kept, "whether its item {item} exists could not be read:
   {e}".
2. The item exists and `in_history(repo, tip, "refs/heads/{item}")`: `Err` keeps, "whether its
   item {item} holds its tip {tip} could not be read: {e}"; `Ok(true)` deletes, "deleted branch
   {branch} of earlier run {run}, whose tip {tip} its item {item} holds".
3. `item == this`: kept, "its item {item} is this run's and lacks its tip {tip}".
4. Otherwise the verdict over `history`, whose `Err` keeps, "the last run of its item {item} could
   not be read: {e}": spec 163's `item_landed(repo, item, history)` (its last run done, then
   `on_the_base` against the base that run recorded) when the item exists, `item_run_done(item,
   history)` when it does not. `Ok` deletes, "deleted branch {branch} of abandoned run {run}: its
   item {item} lacks its tip and its last run reads done on its base", or, for a gone item,
   "deleted branch {branch} of earlier run {run}: its item {item} is gone and its last run reads
   done"; each ends "; its tip was {tip}: `git branch <name> {tip}` restores it, and a name outside
   `rigger/u/` keeps the next start from deleting it again". `Err(why)` keeps, "its item {item}
   lacks its tip {tip}" (or "is gone"), then ", and {why}; `git branch -D {branch}` deletes it".

Every deletion is `delete_branch_at(repo, branch, tip)`; its `Err` keeps, "deleting it failed: {e}".
Spec 163's THE JUDGE steps 1 and 2 (the item's last run and its window) become `item_last_run(item,
events) -> Result<(String, &[Event]), String>` and its step 4 (done) becomes `run_done(run, window)
-> Result<(), String>`, both beside `item_landed` in `src/cli/mod.rs`, which calls them in its own
order, so its answers are unchanged. `item_run_done(item, events) -> Result<(), String>` is
steps 1, 2 and 4 alone, `item_last_run` then `run_done`; it reads no base,
so a gone item's last run that recorded no base, or whose base is gone, is still judged. An item
that exists is judged by `item_landed` because spec 163 deletes an item only once it reads done on
its base; a gone item has no tip to read, so its last run's done read stands alone. A done run
integrated every unit it owed and every unit it started (`RunState::done`), so the item carries
that run's landed work, and a branch holding commits it lacks is an attempt that run did not take.
A branch of a run that is not done (an escalated unit's, a crashed run's, one owing a unit it never
started) is kept, named, at every start, until its run reads done or an operator deletes it. Spec
163's reap still hands `item_landed` the log alone; the pass hands it `history`, so a unit branch
is judged on its run's whole record.

**THE CLOSE, decided here.** `close_landed_units` hands `landed_branch_tip` the current run's item
as `refs/heads/{item}`, with `item = item_branch(&spec_stem(&run.spec_path))` over the `RunState` it
already projects, in place of `RUN_BRANCH`; an item that does not exist answers none, so its run
closes nothing. Its closed and left-open lines say `landed on {item}`. Spec 163's reap then reads
the stream re-read after the close, so one reset closes a hand-landed run and deletes its item once
that item is on its base. A unit landed by a squash merge is no ancestor of the item and stays
open, as a squash onto `rigger-run` does now.

The close records a unit only when that unit is not integrated and its branch's tip moved off its
reflog's oldest entry and is an ancestor of the current run's item, so each of spec 163's
`reset_runs_over` rows keeps its outcome: the step-lock row's live driver stops the close; the
subdirectory, linked-worktree and no-repository rows judge no item, whatever the close records;
the row whose recorded base is its own item is kept at THE JUDGE's step 3, before the done read the
close can change; and C2 pins in the landed row that its run is done before the reset, so it has no
open unit, and in the not-done row that its open unit's branch carries no commit of its own, so it
never reads as landed.

**THE DOCS, decided here.** The `--runs` help (`src/main.rs`), the reset-store skill's `--runs`
paragraph (`crates/rigger-domain/src/docs.rs`, re-rendered into `skills/rigger-reset-store/SKILL.md`
with the tree's own binary) and `close_landed_units`' doc say "landed on its run's item" in place of
"landed on rigger-run", and the help and the paragraph add that the item is checked out in its tree
under the scratch root, which `git worktree list` names, where a hand-landing merges the unit
without squashing (`git -C <item tree> merge rigger/u/<unit-id>`) (C2). `current_run_spec`'s doc
says the orphan sweep maps it to the current run's item; `reclaim_orphans_at_start`'s,
`reclaim_orphan_scratch`'s and `reap_dead_run_branch`'s docs state THE PASS and THE ARMS, and
`item_landed`'s says it judges the events it is handed: the log alone from spec 163's reap,
`history` from THE PASS (C1). `RUN_BRANCH`'s doc, as spec 164 rewrites it, stops naming
`reap_dead_run_branch` (C1) and `close_landed_units` (C2) among its readers.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- New names: those the two criteria OWN. No new event type, config key, verb or flag.
- No interim tree carries a non-test function no non-test code calls.
- An operator line C1 adds or rewrites that `tests/prompt_surface_sweep.rs` qualifies takes its
  `ALLOW_LIST` entry in C1, and the entry of each line C1 removes, or rewrites under a new
  60-character prefix, goes in C1.
- Each arm of THE ARMS a fixture repository can reach has its own row. A failed `branch_present` or
  `in_history` read has none: git cannot be made to fail it on a repository whose listing it has
  just answered, and each keeps the branch in git's words, as at HEAD. A failed `lifecycle` read has
  none either: it reads the store `read_run` has just read. Arm 4's `Err(why)` is one arm, whose "is
  not done" row stands for each `why`: the base keeps `item_landed` passes on are spec 163's
  `item_landed` rows.

## Done when

- [ ] a test proves THE ORPHAN SWEEP JUDGES EVERY UNHELD UNIT BRANCH ON ITS RUN'S ITEM. A
  `checked_out_branches` table in `worktree.rs`: the main checkout's branch, a linked tree's, and
  the branch of an entry git marks prunable and of one it marks locked are listed; a detached tree
  adds none; a directory holding no repository is `Err`. In
  `the_orphan_sweep_reaps_a_dead_runs_unit_branch_with_its_stranded_tree` (`src/cli/run.rs`), whose
  fixture checks out `rigger/item/1-old` in place of `RUN_BRANCH`, hands the sweep a log path, and
  stamps `META_BASE` on every `RunStarted` but those of the rows whose corner is a missing base: an
  earlier run's branch its item holds, under another spec and under this run's, is deleted naming
  the item; the bare directory's branch, at the item's tip, is deleted the same way; the unlanded
  branch of this run's item is kept, "is this run's"; another spec's unlanded branch whose item's
  last run is not done is kept, naming "is not done" and `git branch -D`; the same with a later done
  run of that spec, on whose base its item sits, is deleted as abandoned with the restore; a branch
  whose item is gone and whose last run is done is deleted, "is gone", and so is one whose gone
  item's last run is done and recorded no base; one whose item is gone and whose last run is not
  done is kept, "is gone"; a branch whose existing item's last run recorded no base is kept,
  "recorded no base"; a branch of an earlier run owing a unit it never started, whose `DagRecorded`
  `Store::archive_episodes` moved to `episodes.db` beside the log, is kept, "is not done"; an
  `episodes.db` that is not a database keeps a branch reaching arm 4, naming the archive; the rows
  of a branch no start records, one started before any run, the current run's escalated unit's and
  a declared one's are unchanged; a branch another tree still has checked out
  (`Tree::AlsoElsewhere`) gets no line and stays; a landed branch beside a
  `refs/heads/rigger/u/u1.lock` file is kept, "deleting it failed"; a repository with no unit branch
  makes no read beyond `read_run`'s. A row over a directory holding no repository says the one "not
  judged" line. Every `reclaim_orphan_scratch` call loses its last argument. This criterion OWNS
  `checked_out_branches`, THE PASS, THE ARMS, `item_last_run`, `run_done` and `item_run_done` with
  `item_landed`'s calls of the first two, the deletion of the `src/cli/mod.rs:reap_dead_run_branch`
  audit site, the C1 docs, the `ALLOW_LIST` entries and these rows; THE CLOSE is criterion 2's, NOT
  this one's.
- [ ] a test proves RESET --RUNS CLOSES A UNIT LANDED ON ITS RUN'S ITEM. In
  `tests/reset_runs_closes_landed_run_periphery.rs`, whose `project` checks out
  `rigger/item/-no-spec` (its `RunStarted` names no spec) in place of `rigger-run`: every existing
  row, spec 163's included, keeps its outcome, the close's lines naming the current run's item; spec
  163's landed row seeds its run done before the reset, and its not-done row's open unit's branch
  carries no commit of its own; a unit landed on another branch and not on the item stays open, and
  no line names it; a run whose item does not exist closes nothing.
  `reset_runs_closes_a_dead_run_whose_checkin_is_landed_on_the_run_branch` is renamed
  `reset_runs_closes_a_dead_run_whose_checkin_is_landed_on_its_item`.
  `reset_runs_folds_the_integration_it_records_for_a_landed_unit_behind_a_held_lock_too`'s
  `land_on_the_run_branch` and `closed_unit_line` land on and name the item.
  `the_help_and_the_rendered_skills_state_that_the_guard_reads_liveness` expects "landed on its
  run's item" in the help and the reset-store skill. This criterion OWNS THE CLOSE, the C2 docs and
  re-rendered skill, the deletion of the `src/cli/hygiene.rs:close_landed_units` audit site, spec
  163's landed and not-done rows as pinned here, and these rows.

## Notes

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| `the_orphan_sweep_reaps_a_dead_runs_unit_branch_with_its_stranded_tree` (`run.rs`), 12 rows | judged on `rigger-run`, and only a removed tree's branch | C1's rows above; its doc states THE ARMS (C1) |
| `the_run_start_sweeps_keep_a_tree_git_marks_prunable_with_its_dir_there` (`run.rs`) | the swept tree's branch is never judged | it hands the sweep a log path; it asserts the trees alone; the prunable entry's branch is held, so not judged (C1) |
| `reclaim_orphan_scratch_removes_non_live_owned_scratch_and_spares_live_and_shared_areas`, `..._spares_a_non_live_worktree_that_is_still_dirty`, `..._spares_only_a_declared_dirty_worktree`, `..._keeps_a_tree_git_marks_locked_and_reclaims_the_rest`, `..._keeps_the_siblings_of_a_tree_git_marks`, `..._reaps_a_stray_build_cache_tombstone_unconditionally`, `the_orphan_sweep_and_the_residue_scan_read_a_speculation_lane_as_its_unit` (`mod.rs`) | pass a `reaped` callback | drop it; outcomes unchanged (C1) |
| `rigger_run_reclaims_an_earlier_runs_leftover_worktree_and_cache_at_start` (`tests/cli.rs`, as spec 164 re-pins it) | its branch is never judged | unchanged: its branch has no unit start, so it is kept, named, in a line it does not assert |
| `a_run_reclaims_an_integrated_units_worktree_only_under_its_scratch_root_logging_its_evidence` (`tests/worktree_liveness_fence_periphery.rs`, as spec 164 re-pins it) | asserts `gc_integrated_branches`' removed and kept lines for `rigger/u/settled` by `contains` | unchanged: a registered tree holds `rigger/u/settled` when the sweep runs, so THE PASS skips it, and the sweep walks no tree without the `rigger-wt-` prefix |
| `an_agent_id_holding_the_separator_stops_validate_and_each_run_entry` (`tests/review_steps_periphery.rs`); `a_run_start_beside_a_held_step_lock_refuses_before_it_reconciles_or_anchors`, `a_live_runs_launch_is_left_alone_beside_it_and_reconciled_by_the_next_start_once_it_dies`'s second start and `a_run_start_closes_every_open_launch_interrupted_and_reaps_its_dir_under_the_scratch_root` (`tests/cli.rs`); `every_spec_taking_verb_refuses_a_second_spec_and_an_unknown_flag_through_the_one_rule` (`tests/spec_critique_periphery.rs`) | pin a start's whole stderr, or its line count | unchanged: each start refuses at its arguments, the desk's load, the step lock or a base refusal, before the sweep |
| `a_run_that_fails_leaves_with_its_error_and_no_interval_to_wait_out` (`tests/cli.rs`) | pins an empty stdout | unchanged: the sweep writes to stderr, and its repository holds no unit branch |
| `tests/event_classes_are_one_table.rs` | chains `ADOPTION_TYPES` | unchanged: `ADOPTION_TYPES` stays for `adoption.rs` and the pass's `lifecycle` |
| `with_archived_episodes_reads_only_an_archive_file_beside_a_sqlite_log` (`mod.rs`) | `stats_lines`' and `read_model_drift`'s reader | unchanged: the pass calls it as they do |
| `only_the_callers_and_the_kept_readers_name_run_branch` (`tests/boundary_audit.rs`) | seven sites as spec 164 leaves them | five: C1 and C2 each delete one |
| `tests/prompt_surface_sweep.rs`'s `ALLOW_LIST` for `src/cli/mod.rs` | the nine orphan sweep entries | the removed line's entry and the two naming `{RUN_BRANCH}` go; the new lines' come; the two `deleted branch` prefixes stay (C1) |
| `tests/reset_runs_closes_landed_run_periphery.rs` (module doc, `project` doc), `reset_runs_folds_the_integration_it_records_for_a_landed_unit_behind_a_held_lock_too` (`tests/compaction_generations_periphery.rs`) | land on `rigger-run` | land on the item (C2); each row that reaches spec 163's judging also prints its line keeping `rigger/item/-no-spec`, whose run recorded no base or which no run names, and every row reads stdout by `contains` or by its first line, so none changes |
| `the_help_and_the_rendered_skills_state_that_the_guard_reads_liveness` (`tests/reset_derived_live_writer_guard_periphery.rs`); `validate_fails_when_the_committed_using_rigger_docs_drift_and_passes_when_in_sync` | "landed on rigger-run"; docs in sync | "landed on its run's item"; in sync after C2's re-render |
| spec 163's `item_landed` table and `reap_items` rows | | unchanged: `item_last_run` and `run_done` keep every answer |
| spec 163's `reclaim_orphan_scratch` item-branch row | asserts `reaped` is not called | drops that assertion with the parameter and keeps the rest: the `registered_branch_at` read and the keep stay (C1) |
| spec 163's `reset_runs_over` item rows | the close reads `rigger-run` | each keeps its outcome, for the reason THE CLOSE gives it; the landed and not-done rows pinned in C2 |
| `the_readers_name_the_branch_they_are_handed` (spec 156, as spec 164 re-pins it); spec 160's, 162's and 165's rows; `the_deferred_gates_run_in_the_runs_checkout` (157); `a_re_plan_runs_in_a_fresh_review_tree` (159) | | unchanged: none reads the sweep's branch arms or the close |
| `scan_residue_*`, `scratch_footprint_totals_*`, the validate footprint test | | unchanged here; spec 168's |

**Corners.**

- Concurrent: a start holds the step lock, so no driver of an earlier run lives while the sweep
  judges its branches, and the current run's are never judged; a start from a linked worktree is
  refused (`resolve_run_checkout_or_refuse`, `src/cli/mod.rs`), so no other store's run starts a
  unit branch in the repository; an operator's own `git branch` between `branches_under` and
  `delete_branch_at` is caught by the tip check. A unit branch a tree is rebasing or bisecting is
  listed as detached, so it is judged, and git's refusal of its deletion keeps it, "deleting it
  failed".
- Crash: a start that dies between deletions leaves the rest for the next start, which judges them
  by the same arms.
- Existing data: a stage branch the workflow declares (`rigger/u/plan`, `rigger/u/plan-critique`,
  `rigger/u/checkin`, which every item shares) is never judged and stays, as at HEAD. A unit branch
  of a run before spec 164 is judged on its spec's item: by arm 2 or `item_landed` when a later run
  made that item, and by `item_run_done` while none has; spec 164's After landing deletes every
  `rigger/u/*` branch of this repository.
- Archived: an item spec 163's reap deleted on the log alone, whose run reads not done over
  `history` (a unit it owed and never started), leaves that run's unit branches kept, "is gone" and
  "is not done", until an operator deletes them.
- Archived: an archive an operator moves aside, as arm 4's keep line for an unreadable one says,
  leaves `history` the log alone, so a run whose archived rows kept it not done may read done and
  its branches its item lacks go as abandoned, each line carrying its restore, which this spec
  accepts.
- Hand-landed: THE CLOSE closes a unit only while its run is the current one; once another run has
  started, an earlier run with an open unit reads not done, and its unit branches arm 2 does not
  delete are kept, "is not done", until a later run of its spec reads done or an operator deletes
  them.
- Noise: a kept branch is named in one line at every start until it goes; HEAD names it once, at
  the start that removes its tree, and never judges it again.

## Landing order

C1, then C2, after specs 163, 164 and 165. Each touches one reader, and each interim tree judges
the other reader as at HEAD: after C1 alone `rigger reset --runs` still leaves a landed unit open.

## Before launch (operator)

1. Specs 163, 164 and 165 are landed and installed. 2. Spec 164's UNTIL paragraph and its Notes row
handing these tests on name spec 166 for the unit branches and the close, and spec 169 for the item
tree no item names. 3. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
