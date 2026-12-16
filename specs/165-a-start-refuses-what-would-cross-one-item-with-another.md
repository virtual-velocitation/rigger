# 165 - a start refuses what would cross one item with another

## Goal

After spec 164 a start drives its spec's item, `rigger/item/<stem>`, in its own tree, and four
starts go wrong without a refusal: a stem git refuses fails at `ensure_item`'s `git branch` in git's
words, an empty stem drives on `rigger/item/-no-spec`, and on a case-insensitive filesystem an item
differing from another only in case reads that item's ref and continues its work; a base naming an
item cuts the new item from that item's tip, so the run builds on its unlanded work, and a mint
records it as the run's base, so while that run is the item's last, spec 163's judge keeps the item
(its THE JUDGE step 3) and `rigger reset --runs` does not delete it; and a start without `--adopt`
adopts an item tree detached or switched to another branch, and halts at its first landing, where
`moving_the_run_branch` refuses to move the item; and a relaunch handed a renamed spec path whose
criteria match adopts its run on the new path's item, which lacks the run's integrated units.

This spec makes exactly these true, and nothing else:

1. A start in a repository handed a spec whose stem is empty, whose item `git check-ref-format`
   refuses, or whose item matches another item ignoring ASCII case is refused, naming it, before any
   item is made.
2. A start in a repository whose base, as `resolve_run_base` answers it, names an item is refused,
   naming the base, whatever the plan, before any item is made.
3. A start without `--adopt` whose item's tree is there, detached or on another branch, while the
   item is checked out nowhere, is refused, naming the tree and what its `HEAD` is on, as spec 164
   refuses an `--adopt` start.
4. A start in a repository refuses, once the store is open, to adopt a run whose recorded spec names
   another item, naming both items.

Each holds for a start no earlier step of spec 164's THE START, nor `ensure_item`'s `create` in step
(6), stops first, in its words; 1's refusal comes before 2's, and both before 3's; 4's comes in THE
START (3) with `--adopt`, before 1's, and otherwise in (7), after 3's. Each refusal only reads: a
start 1 or 2 refuses, or 4 refuses with `--adopt`, has made no item and no item tree, which only THE
START (6), after them, makes; a start 3 refuses leaves the item's tip, its tree's `HEAD` and the
desk's `HEAD` as it found them, but for the one corner Corners names; a start 4 refuses without
`--adopt` keeps the item and tree (6) made or reused, its line naming their removal.

OUT: anything spec 164, spec 163, spec 166, spec 167 or spec 168 decides; a start with no
repository, which has no item (spec 164); a base spelling an item's commit another way (Corners).

## Design

**RELIES ON, as of spec 163 and spec 164.**

| Spec | What spec 165 relies on | What spec 165 changes in it |
|---|---|---|
| 163 | `ITEM_BRANCHES = "rigger/item/"` and `item_branch(stem)` (`rigger/item/-no-spec` for an empty stem) in `crates/rigger-domain/src/ledger.rs`; `item_branches(repo)` (`worktree.rs`), the names under `ITEM_BRANCHES` or git's error; `names_an_item(base)` (`ledger.rs`), whether `base` names an item, by name | nothing |
| 164 | THE ITEM: the item is `item_branch(spec_stem(spec))`, read in `run_cli` from the spec path alone. THE START (5): `base = resolve_run_base(parsed.base, RIGGER_BASE)`, then the plan, then the base refusals gated on it, before (6). THE START (6): `anchor_run_branch(.., cmd, ..)` calls `ensure_item`, which answers the item's tree, its `Worktree::create` adopting a tree registered at its path whatever its `HEAD`. THE ITEM TREE: the adoption refusal's compare, handed the item's tree only when its directory exists and `listed_at` lists a tree there, else `""`, and its line naming the tree, what its `HEAD` is on and `git -C <tree> switch <item>`. THE START (7): `fresh_run_if_requested` and `ensure_started_pinned`, which adopts the latest run whose criteria match whatever spec it recorded, handed `base_tip = branch_tip(desk, item)` from (6); the adoption refusal opens the run store after its compare and refuses a run `ledger::project` reads done. Spec 164 leaves the refusal of a renamed spec's adoption to this spec (its OUT and Landing order) | the compare moves into `refuse_unless_on_branch`, built on `head_off_branch`, which `anchor_run_branch` also calls in (6), after `ensure_item`, and the line's `HEAD` clause becomes git's first status line (C3); two refusals join (5); `RunStart` gains `OnAnotherItem`, `ensure_started_pinned` and the adoption refusal an item check, and `fresh_run_if_requested` and `enforce_definition_pin` the item's tree (C4) |
| 50 | `run_cli` registers the instance (`register_run_instance`) after the anchor and `spawn_host`, and opens the run store (`resolve_store`) behind it, so a start whose store cannot open is still discovered; only `--adopt`'s refusal opens the store earlier | nothing: THE RENAMED SPEC reads the store only where a start opens it now |
| 156 | the naming audit's sites (`tests/boundary_audit.rs`) | nothing: no new site names `RUN_BRANCH` |

**THE NAME REFUSALS, decided here.** `refuse_an_item_git_cannot_hold(desk, spec, item, command)`
(`src/cli/run.rs`) refuses, naming what it refuses, in three cases. A start handed a spec (`spec:
Option<&str>` is `Some`) whose `spec_stem` is empty (`specs/---.md`, which would share `-no-spec`; a
start with no spec keeps `-no-spec`), its line naming the path. An item for which
`branch_name_is_valid(desk, item)` answers `false` (a stem holding `..` or ending `.lock`;
`spec_stem` already keeps `[A-Za-z0-9._-]` and trims `-` and `.` at both ends), its line naming the
item. Each of these two lines, as fixed text reading no store, says to rename the spec and, if a run
recorded this path, to start the renamed spec with `--fresh`, since THE RENAMED SPEC (C4) sends a
relaunch of a renamed spec back to the recorded path. `branch_name_is_valid(repo, name) ->
Result<bool, Error>` (`worktree.rs`, beside `ref_resolves`, so git's ref grammar stays in the
adapter) is `finish_git_query(start_git(repo, &["check-ref-format",
&format!("refs/heads/{name}")]))`, built through `git_in(repo)` as `object_id(repo, ..)` is, so it
spells no `"git"` and no `"."`: exit 0 is `true`, exit 1 `false`, anything else `Err` with git's
words, which refuses in those words. Its one caller, `refuse_an_item_git_cannot_hold`, hands it
`desk`, the repository `run_cli` anchors in, never empty there since THE START (5) runs only in a
repository. An item differing from one of `item_branches(desk)` but matching it under
`eq_ignore_ascii_case` (a case-insensitive filesystem stores both loose refs as one file), its line
naming both and saying the start stays refused while the other item exists: `rigger reset --runs`
deletes it once it has landed, and `git worktree remove` of its tree, then `git branch -D`, delete
it once its work is held elsewhere. A failed `item_branches` read refuses in git's words. It runs in
spec 164's THE START (5), right after `base` is resolved and before the plan, so it reads only.

**A BASE NAMING AN ITEM, decided here.** `refuse_a_base_naming_an_item(base, command)`
(`src/cli/run.rs`) refuses when spec 163's `names_an_item(base)` holds, naming the base and saying
to start again with `--base` and `RIGGER_BASE` naming no item, such as the branch that item lands on
once it has landed. It judges the base `resolve_run_base` answers, by name, whether or not that ref
resolves, on every plan, `--adopt` included: `fresh_run_if_requested` records that base as a minted
run's base whatever the plan, so while that run is its item's last, spec 163's judge keeps the item
(its THE JUDGE step 3) and `rigger reset --runs` does not delete it; and an `--adopt` start, which
mints nothing, cuts an absent item from that base at THE START (6), building on the other item's
unlanded work. It runs in THE START (5) right after C1's refusal, before the plan, so it reads only.
`refuse_when_base_lacks_spec_paths` stays gated on `CreatedFromBase`, since it looks the spec's
paths up in the base's tree, which only that plan cuts from; this refusal reads the base's name
alone.

**ON ITS ITEM, decided here.** `refuse_unless_on_branch(dir, branch, command, changed)`
(`src/cli/run.rs`) is the adoption refusal's compare, moved onto `head_off_branch(dir, branch)`
(`worktree.rs`, `pub`), the one rule for whether a tree is on its branch, which a unit's commit
refusal (`off_branch_refusal`) reads too. Its `Err`, from the `current_branch` read or the `git
status` read after it, refuses, naming `dir`; its `Some(on)` refuses with spec 164's line (the
tree's path, what its `HEAD` is on, `git -C <tree> switch <item>`), whose `HEAD` clause reads
`whose git status reads "<on>"`, `<on>` git's own first status line (`On branch <b>`, `HEAD
detached at <commit>`, `interactive rebase in progress; onto <commit>`), in place of spec 164's
`is on branch "<b>"` or `is on a detached HEAD`, its other words as spec 164's. It has two
callers. The adoption refusal calls it when handed a tree, as spec 164 decides, passing `<command>:
--adopt <run>` as its command, so its line reads as spec 164's but for that clause.
`anchor_run_branch` calls it on the tree `ensure_item` answers, before it sets `base_tip`, since
`create` adopts a tree registered at its path off the item, as an operator's detach or switch leaves
one, and a start without `--adopt` never reaches the adoption refusal. Its caller hands it
`changed`, the clause saying what the start changed: the adoption caller's says nothing changed, as
spec 164's line does, and `anchor_run_branch`'s says the start changed no item or item tree on a
`Reused` plan, since THE START (4) has already reconciled open launches, and otherwise names the
item `ensure_item` cut again. Criterion 3's rows are a second `rigger run <spec>` without `--adopt`,
which reaches THE START (6), planning `Reused` while the item is present.

**THE RENAMED SPEC, decided here.** A start handed a renamed spec path whose criteria match would
adopt its run on the new path's item, which lacks the run's integrated units. So, once the store is
open, a start refuses to adopt a run whose recorded spec gives another item through
`item_branch(spec_stem(..))`, naming both items; spec 50's order is untouched.
`ensure_started_pinned` checks it first in its adopting arm, before the pin, when `base_tip` is not
empty, which in production only a start that anchored an item hands, and each does save a failed
`branch_tip` read (`ensure_started` and a start with no repository hand `""`), answering
`RunStart::OnAnotherItem { run, recorded, current }`, which `RunStart::run` covers.
`enforce_definition_pin`, handed the item's tree by `fresh_run_if_requested`, refuses it: its line
names both items, says to start the run with its spec at the path the run recorded, and names the
new item's tip and tree with the two commands removing what the anchor cut, `git worktree remove
<tree>` then `git branch -D <item>`, and the restore, `git branch <item> <tip>`; it removes nothing.
The adoption refusal, handed a non-empty `run_branch` (`""` with no repository), compares the item
of `ledger::project`'s `spec_path` after its done check, before any item is made, naming both items.

The four refusals' lines are in `src/cli/run.rs`, which is not prompt-bearing
(`tests/prompt_surface_sweep.rs`), so none takes an `ALLOW_LIST` entry.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green. No interim tree carries a non-test function no
  non-test code calls. New names: those the four criteria OWN; no new event type, key, verb or
  flag.

## Done when

- [ ] a test proves A START REFUSES AN ITEM NAME GIT CANNOT HOLD APART: rows added to spec 164's
  criterion-2 table (`tests/cli.rs`): a start of `specs/a..b.md`, one of `specs/x.lock.md`, one of
  `specs/Foo.md` beside an item `rigger/item/foo` made by git, and one of `specs/---.md` are each
  refused with its whole line asserted, and `item_branches` answers after the start what it answered
  before; the first two lines name `rigger/item/a..b` and `rigger/item/x.lock`, the third both items
  and `git branch -D`, the fourth the path. Reverted, the first two fail in git's words and the
  other two make an item, so each row fails. This criterion OWNS `refuse_an_item_git_cannot_hold`,
  `branch_name_is_valid`, the call in THE START (5) and these rows.
- [ ] a test proves A START REFUSES A BASE NAMING AN ITEM: rows added to spec 164's criterion-2
  table, `rigger/item/other` being another spec's item made by git with a commit: a first start of
  `specs/foo.md` handed `--base rigger/item/foo`, its own item absent (the plan reads
  `CreatedFromHead`); one handed `--base rigger/item/other`, its own item absent (the plan reads
  `CreatedFromBase`); a `--fresh` start of a spec whose item exists, handed `--base
  rigger/item/other` (the plan reads `Reused`); and an `--adopt` relaunch of a run, handed `--base
  rigger/item/other`. Each is refused with its whole line asserted, naming the base and saying to
  start again with a base naming no item, and `item_branches`, and the recorded base of a run the
  start found, read after the start what they read before; reverted, each start proceeds, so each
  row fails. This criterion OWNS `refuse_a_base_naming_an_item`, its call in THE START (5) and these
  rows.
- [ ] a test proves A START REFUSES AN ITEM TREE OFF ITS ITEM: rows added to spec 164's criterion-2
  table, each a second start of the spec without `--adopt`, the item checked out nowhere: with the
  item's tree switched to another branch, and with it detached (`git -C <tree> switch --detach`),
  each is refused with its whole line asserted, naming the tree and its `HEAD` clause (`whose git
  status reads "On branch <b>"`; `whose git status reads "HEAD detached at <commit>"`, the commit
  as `git -C <tree> rev-parse --short HEAD` reads it), and the item's tip, the tree's `HEAD` and
  the desk's `HEAD` read after the start what they read before; with the tree detached and the item
  then deleted (`git branch -D`), it is refused with the line naming the item cut again. Reverted,
  each start adopts the tree, so each row fails. Spec 164's row (9) and
  `the_readers_name_the_branch_they_are_handed`'s adoption row are re-pinned to that `HEAD` clause,
  their other words unchanged. This criterion OWNS
  `refuse_unless_on_branch`, its use of `head_off_branch`, the adoption refusal's call to it in
  place of its compare, `anchor_run_branch`'s call to it, the re-pins of spec 164's row (9) and the
  adoption row, the docs Notes lists and these rows.
- [ ] a test proves A START REFUSES TO ADOPT A RUN OF ANOTHER ITEM: rows added to spec 164's
  criterion-2 table: a relaunch handed its spec moved to a new path, whose item is no case twin of
  the recorded one, is refused with the line asserted whole, its run not adopted, and an `--adopt`
  relaunch so handed is refused, naming both items, with no new item. Reverted, each relaunch adopts
  its run on the new item, so each row fails. This criterion OWNS `RunStart::OnAnotherItem`, the two
  item checks and their lines, the tree handed to `fresh_run_if_requested` and
  `enforce_definition_pin`, and these rows.

## Notes

**What HEAD does, with sources** (HEAD as of spec 163 and spec 164).

| Claim | Source |
|---|---|
| `spec_stem` takes the path's file stem, turns each run of characters outside `[A-Za-z0-9._-]` into one `-`, trims `-` and `.` at both ends and keeps case, so `specs/---.md` stems to `""`; `item_branch("")` is `rigger/item/-no-spec`; `ITEM_BRANCHES` keeps its trailing `/` | `crates/rigger-domain/src/ledger.rs` |
| `item_branches(repo)` answers the branch names under `ITEM_BRANCHES` through `branches_under`, or git's error; no function runs `git check-ref-format` | `worktree.rs` |
| `run_cli` reads the item from the spec path before the adoption refusal, resolves `base` before the plan, gates `refuse_when_base_lacks_spec_paths` on `CreatedFromBase`, and runs the base refusals after `reconcile_open_launches`, so a start they refuse has already reconciled; `anchor_run_branch(repo, run_branch, cmd, base, base_explicit)` calls `ensure_item`, whose `git branch` fails in git's words on a name git refuses | `src/cli/run.rs` (spec 164) |
| `Worktree::create` reads where the branch is checked out (`registration_on`) before it adopts a tree registered at its path off the branch: the main checkout is an error naming it (`checked_out_elsewhere`), a tree under the work root is answered (`OnBranch::Under`), and only with the branch checked out nowhere is the tree at its path adopted, whatever its `HEAD` | `worktree.rs` |
| `fresh_run_if_requested` records `resolve_run_base`'s answer as a minted run's base, on `--fresh` and through `enforce_definition_pin`, whatever the plan | `src/cli/run.rs` |
| `head_off_branch(dir, branch)` answers `None` when `current_branch(dir)` is `Some(branch)`, else the first line of `git status --long` read with hints and colour off (`On branch <b>`, `HEAD detached at <commit>`, `interactive rebase in progress; onto <commit>`), and `Err` when either read fails; `off_branch_refusal` is its one production caller | `worktree.rs` |
| `refuse_an_adoption_it_cannot_make` compares `current_branch(at.repo)` with `at.run_branch` when `at.repo` is not empty, refusing a failed read, a detached `HEAD` and another branch; spec 164 hands it the item's tree when its directory exists and `listed_at` lists a tree there, a detached tree included; after the compare it opens the run store, calls `refuse_unless_adopting` and refuses a run `ledger::project` reads done | `src/cli/run.rs`; `worktree.rs` |
| `adopted_run` compares criteria only and answers the latest `RunStarted` when they match, none when fresh; `ensure_started_pinned` asks it after `resolve_store`, then checks the pin, writing only a rebase; `ensure_started` hands it an empty `base_tip`, and of the run-store tests only `assert_stamped_once_at_mint`'s base-tip row hands a tip, with an empty spec at both starts; `RunStart::run` and `enforce_definition_pin` match `RunStart` whole; `relaunch_args` carries the spec path and `--adopt <run>` | `crates/rigger-domain/src/run.rs`; `crates/rigger-store-sqlite/src/run_store.rs`; `src/cli/run.rs`; `src/cli/relaunch.rs` |
| `moving_the_run_branch` refuses, as a git step's halt, unless the checkout at `deps.repo` holds `deps.run_branch` | `conductor.rs` |
| `resolve_run_base` answers the flag's base, then `RIGGER_BASE`'s, then `origin/main`; `relaunch_args` carries an explicit base | `src/cli/mod.rs`; `src/cli/relaunch.rs` |
| `src/cli/run.rs` holds no token `tests/prompt_surface_sweep.rs` reads as prompt-bearing | `tests/prompt_surface_sweep.rs` |

**Docs the criteria rewrite.** C2 makes no doc false: the Base anchoring paragraph
(`docs/handbook/using-rigger.md`, `skills/using-rigger/SKILL.md`) names no refusal. C3:
`refuse_an_adoption_it_cannot_make`'s doc (its compare is `refuse_unless_on_branch`'s);
`anchor_run_branch`'s doc and `run_cli`'s comment at the anchor (a tree off the item refuses);
`ensure_item`'s doc (the caller checks the tree's branch).

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| spec 164's criterion-2 table, rows (1) to (9) (`tests/cli.rs`) | their spec paths stem to names git holds, none empty, none differing from another item only in case; row (8)'s base names no item; row (9)'s line is the adoption compare's | rows (1) to (8) unchanged, row (9)'s line `refuse_unless_on_branch`'s, handed `<command>: --adopt <run>`, its `HEAD` clause re-pinned to git's words (C3) |
| `assert_stamped_once_at_mint`'s rows (`crates/rigger-store-sqlite/src/run_store.rs`) | its spec-path row adopts across two paths with an empty `base_tip`, its base-tip row with an empty spec at both starts | unchanged: C4's check runs only on a non-empty `base_tip`, and one spec gives one item |
| `the_readers_name_the_branch_they_are_handed` (`src/cli/run.rs`, spec 156) | the adoption row hands a tree on `rigger-run` for the run branch `item-x` | its line's `HEAD` clause re-pinned to `whose git status reads "On branch rigger-run"`, its other words unchanged (C3) |
| `run_reuses_the_run_branch_and_warns_when_explicit_base_is_ignored` | an explicit base on a reused item | unchanged: its base names no item |
| `run_refuses_a_base_lacking_every_spec_path_and_proceeds_when_present`, `run_missing_files_refusal_recovery_anchors_on_the_corrected_base`, `the_start_refuses_an_anchor_that_would_change_its_configuration`, `refuse_when_base_lacks_spec_paths_refuses_on_total_absence_and_names_a_path` | bases naming no item | unchanged |
| `an_agent_id_holding_the_separator_stops_validate_and_each_run_entry` (`tests/review_steps_periphery.rs`); `a_run_start_beside_a_held_step_lock_refuses_before_it_reconciles_or_anchors`, `a_live_runs_launch_is_left_alone_beside_it_and_reconciled_by_the_next_start_once_it_dies`, `a_run_start_closes_every_open_launch_interrupted_and_reaps_its_dir_under_the_scratch_root` and `a_run_that_fails_leaves_with_its_error_and_no_interval_to_wait_out` (`tests/cli.rs`); `every_spec_taking_verb_refuses_a_second_spec_and_an_unknown_flag_through_the_one_rule` (`tests/spec_critique_periphery.rs`) | pin a start's whole output, or its stderr's line count | unchanged: the first, the second and the third's second start refuse at the desk's load or the step lock, and the last at its arguments, before every refusal here; the fourth and fifth name no spec and no base naming an item, so no refusal here speaks |
| every run test in `tests/cli.rs` and the periphery suites | spec paths whose stems git holds, or no spec | unchanged |
| `only_the_callers_and_the_kept_readers_name_run_branch`, `each_run_branch_naming_is_reported_by_file_and_item` (`tests/boundary_audit.rs`); `tests/prompt_surface_sweep.rs` | | unchanged: no new `RUN_BRANCH` site, and the new lines are in `src/cli/run.rs` |
| spec 163's `item_branches` and `branches_under` rows; the `spec_stem` and `item_branch` tests (`ledger.rs`) | | unchanged, as is spec 163's `names_an_item` table |

**Corners.**
- Concurrent: each refusal runs under the step lock and only reads.
- Crash and resume: nothing to resume; a refused start wrote nothing these refusals own.
- The one corner: an item deleted while its tree was switched off it plans `CreatedFromBase` or
  `CreatedFromHead`, so `ensure_item` cuts the item again and `create` adopts the tree, which C3
  then refuses, its line naming the item cut again; the item stays, and the next start, once the
  tree is switched back, reuses it. An `--adopt` start in that state is refused first by spec 164's
  adoption line, whose `git -C <tree> switch <item>` git refuses while the item is absent; a start
  without `--adopt` then cuts it again as above.
- A detached or off-item registration whose directory is gone is no tree C3 compares: `create`'s
  `registered_at` reads nothing at the path as no tree, and its `git worktree add` fails in git's
  words, which name `git worktree prune`, a deleted item staying cut again; this spec accepts that.
- An item tree git marks locked, or prunable with its directory there, is refused by `ensure_item`'s
  `create` in `marked_entry`'s words before C3's compare, since `create` reads its path
  (`registered_at`) first.
- The renamed spec's removals delete whatever the new item holds, though the start may have reused
  it (an earlier refused start's, or a run's of a spec once at that path); its line names the tip
  and the restore.
- A tree stopped mid-rebase is refused naming git's `interactive rebase in progress; onto <commit>`
  as what its `HEAD` is on, and git refuses the line's `switch` until the operator continues or
  aborts that rebase, which those words name; this spec accepts that.
- A tree off its item while the item is checked out outside that tree is refused first, in spec
  164's words, naming where the item is checked out: `create` reads where the item is checked out
  before it looks at the tree's `HEAD`, so the desk errors as `checked_out_elsewhere` and another
  tree under the scratch root is refused by `ensure_item`; spec 164's rows (5) and (6) pin both.
- Order: a start without `--adopt` off its item is refused at the anchor, after
  `reconcile_open_launches`, as the base refusals are at HEAD. C4's refusal comes after what
  precedes it in its own step: with `--adopt`, the adoption refusal's compare (C3),
  `refuse_unless_adopting` and the done check refuse first, in their words; without it, (7)'s steps
  before `ensure_started_pinned` do.
- Another spec's item: C1's case read lists every item and refuses only a case match; no refusal
  reads or changes another item's tree. A case-only rename of a spec meets C1's case line naming its
  own run's item; renaming the spec back resumes that run.
- A base spelling an item's commit another way (`HEAD`, or a base that does not resolve, with the
  desk on an item; a hash; a tag; a case spelling such as `Rigger/Item/x`), or naming a unit, kept
  or orphaned branch, is not refused, and the new item builds on that commit, as a base naming any
  branch does at HEAD. A name holding `/rigger/item/` after another prefix (`team/rigger/item/x`) is
  refused as an item, which this spec accepts, since rigger makes no such branch. A base naming this
  start's own item (`origin/rigger/item/foo` with the local item gone) gets the same line; `git
  branch <item> <base>` restores the item, and a start without `--base` reuses it.
- A name `check-ref-format` passes that git still cannot write (a Windows device name such as `con`,
  a component over 255 bytes, `rigger/item/foo/x` blocking `rigger/item/foo`) is not refused, and
  fails at `ensure_item`'s `git branch` in git's words, as at spec 164. On a case-insensitive
  filesystem an item ending `.LOCK` beside the item without that suffix is no case twin and passes
  `check-ref-format`, and its ref file is that item's lockfile, so git refuses each update of that
  item and its run halts in git's words; this spec accepts that.
- Existing data: a stem git refuses could not have made an item; a run spec 164 started on an empty
  stem is refused at every start, and its spec renamed and started with `--fresh` drives on a new
  item, and its `-no-spec` item, holding that run's work, is reused by the next start with no spec,
  which mints a run there, unless the operator lands or deletes it first, which this spec accepts;
  two items made before this lands differing only in case refuse each other's start, `--adopt`
  included, until one is deleted. A run whose recorded base names an item is refused at each
  relaunch carrying that base, naming it, and its spec started again with `--fresh --base <release
  target>` records that base; a start naming no such base adopts it with its recorded base kept,
  which this spec accepts, since only a start between spec 164's landing and this one's can record
  one. A run whose recorded spec is empty (a legacy run) gives `rigger/item/-no-spec`, so a start
  handed a spec refuses to adopt it, naming both items.

## Landing order

C1, C2, C3, C4, landing directly after spec 164. This spec's own units run on the installed spec 164
binary in this spec's item tree; no interim tree is installed. Until C1, the name gaps stand as Goal
states; until C2, a base naming an item cuts from that item's tip; until C3, a start without
`--adopt` adopts a tree off its item and halts at its first landing, where `moving_the_run_branch`
refuses to move the item, so nothing lands off it; until C4, a relaunch handed a renamed spec path
adopts its run on the new item.

## Before launch (operator)

1. Spec 164 is landed and installed, and spec 164's After landing is done (the desk on `main`,
   `rigger-run` deleted). 2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned and push
   it, so `origin/main`, the item's base, holds both.

## After landing (operator)

1. PR the item the run's last line names into `main` and merge it. 2. Fast-forward the desk's `main`
   to `origin/main` (`git pull --ff-only`), which also fetches the landing into the base ref.
3. Refresh the binary (`cargo install`, then `rigger setup`). 4. `rigger reset --runs` deletes the
   landed item and its tree.
