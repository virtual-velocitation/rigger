# 169 - `rigger reset --runs` names an item tree no item names, removing only an empty unlisted one

## Goal

After spec 164 each item has its tree at `<scratch root>/<item_tree_name(desk, item)>`, `desk` the
main checkout's physical path, and spec 163's reap removes it with its landed item. A `rigger-item-`
directory outlives the items naming it when an operator deletes an item whose tree stays, when a
removal git failed partway leaves a plain directory whose item is later deleted, and when a moved or
renamed repository whose scratch root serves both paths leaves trees under names its new path does
not compute (spec 163's THE NAMES). No command names it: spec 163's sweep skip spares it,
`reclaim_orphan_scratch` (`src/cli/mod.rs`) walks only `rigger-wt-` trees and unit caches, and the
reap judges only a directory an item names.

This spec makes exactly this true, and nothing else: where spec 163's reap judges (no driver alive,
the owning root the main checkout), with or without an item, `rigger reset --runs` judges each
directory directly under the scratch root whose name starts with `rigger-item-` and that none of the
items the reap listed names. (1) It removes one at which this repository's git lists no tree and
that holds no `.git`, no file and no process, saying so. (2) For each other it prints one line
naming the directory and what this repository's git reports there (a tree, a tree marked locked or
prunable, or no tree), and that rigger leaves it for the operator to judge. (3) An OS error is one
line naming the path and the error's words, and the pass goes on; a list git refuses is one line in
git's words and ends the pass.

OUT: unit branches and the close (spec 166); deleting an item and its own tree, and a directory an
existing item names (spec 163); `rigger validate`'s count of item trees, status, dashboard and
watch (spec 168).

## Design

**RELIES ON.** Spec 163: `ITEM_TREE_PREFIX`, `item_tree_name(repo, item)`, and `reap_items(desk,
scratch, events, say)`, whose step 1 lists `item_branches(desk)` (an error is one line; no item is
silent), called only with no driver alive, the probe's step lock held and the owning root the main
checkout (`desk`, physical, as its step 3 hashes it), `say` printing `reset --runs: <line>`. Spec
164: items and their trees exist, and `listed_at` is `pub` (its C2).

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `listed_at(repo, dir)` (worktree.rs:3011-3027: `None` when git lists no tree there, `Some(None)` unmarked, `Some(Some(mark))` its `locked` or `prunable` line, reason included, a marked entry answering first) | `crates/rigger-worktree-git/src/worktree.rs` | the entry's state |
| `processes_holding(dir)` (holders.rs:17) | `crates/rigger-process/src/` | a process in an empty directory keeps it, as `reclaim_dead_footprint` (`src/cli/mod.rs:5235`) keeps a held entry |
| `reap_items`, `item_tree_name` | spec 163 | the caller; the names |

**CONSIDERED AND NOT USED.** Removing, detaching or unlocking a tree git lists: each acts on a tree
that may hold work only its operator can judge. Printing commands that remove a directory by hand:
each can act on trees of another repository or on registrations rigger keeps. A bare `git worktree
prune` drops every registration git marks prunable, including that of a tree rigger keeps whose
directory is still there, so `prune_gone` (`worktree.rs:3079-3114`) runs none while one exists,
since that tree's files would then read to every sweep as a leftover to take off disk; `git worktree
repair <dir>` repairs every linked tree the repository lists, so in a copy sharing the scratch root
it points the original's live trees at the copy (the Notes). `marked_entry`'s text: it says rigger
may later clear what is left. Any `git -C <dir>` command: in a directory git does not list it climbs
to whatever repository encloses it. `std::fs::remove_dir_all`: it removes a file that appears after
the walk. A pass at a `rigger run` start: a start's sweeps skip every `rigger-item-` directory (spec
163's THE SWEEP), and the reset judges an item's tree.

**THE UNNAMED DIRECTORIES, decided here.** `name_unnamed_item_dirs(desk, scratch, items, say)`
(`src/cli/hygiene.rs`, beside `reap_items`) runs as `reap_items`' last step over the items its step
1 listed, an empty listing included; when that listing fails it does not run, so it runs only where
the reap judges. `std::fs::read_dir(scratch)`: a root that does not exist is silent; any other error
is one line `{scratch}: {OS words}`, and an entry its iteration cannot read is that line, the pass
going on to the next entry. Each entry whose name starts with `ITEM_TREE_PREFIX`, whose
`DirEntry::file_type` (a link not followed) is a directory, and which no listed item's
`item_tree_name(desk, item)` names is judged, in name order; a `file_type` error is one line
`{entry}: {OS words}`. Each judged directory gets one line from `listed_at(desk, dir)`; on the
first `Err` it answers, the pass makes one `say` call, `{desk}: ` and the error's last line, git's
own words, and judges no further directory. A kept directory's line is `{dir}: no item names it;
{state}; rigger leaves it for the operator to judge`.

1. `Some(None)`: {state} is "git lists a tree of this repository there".
2. `Some(Some(mark))`: "git lists a tree of this repository there, {mark}".
3. `None`: "git lists no tree of this repository there", unless 4 removes it or 5 meets an error.
4. `None`, `<dir>/.git` does not exist, a walk of `dir` (links not followed, each directory's
   entries in name order, stopping at the first entry that is not a directory or that it cannot
   read) finds only directories, and `processes_holding(dir)` is empty: the directories are removed
   deepest first with `std::fs::remove_dir`, which refuses one that gained an entry, and the line
   is `{dir}: no item names it; git lists no tree of this repository there and it held no .git and
   no file; it is removed`. A `NotFound` reading or removing `dir` itself counts as removed, another
   reset's pass having got there first.
5. A walk or removal error in 4: the one line `{path}: {OS words}`, `{path}` the path the walk or
   removal failed on; nothing more is removed.

The pass deletes no branch, removes nothing this repository's git lists, prints no command, runs no
git command in `dir`, reaps no process and writes no event. Each line is one call of `say`.

**THE DOCS, decided here.** Spec 163's reap clause (the private `docs.rs` const interpolated into
the reset-store skill's `--runs` paragraph and the Graph-hygiene paragraph), the docs on
`reset_runs`, `close_landed_units` and `reap_items` (`hygiene.rs`), `cmd_reset`'s `--runs` bullet
(`hygiene.rs:9`) and the `--runs` help (`src/main.rs`), before its last sentence, gain: it also
judges each `rigger-item-` directory under the scratch root that no item names, removing one at
which git lists no tree of this repository and that holds no `.git`, no file and no process, and
naming each other with what this repository's git reports there, leaving it for the operator.
`cmd_reset`'s list of what `--runs` removes besides its graph (`hygiene.rs:35-37`) adds such an
empty directory. `reap_items`' doc sentence that every line after step 1's names the item and why
says each names an item, a `rigger-item-` directory no item names, the scratch root a walk failed
on, an entry whose type could not be read, or the desk whose worktree list git refused, and why, and
that with no item the reap names only the unnamed directories. C1's commit re-renders the committed
skills and handbook with the tree's own binary.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- New names: those the criterion OWNS. No new event type, config key, verb or flag.
- No interim tree carries a non-test function no non-test code calls.
- An operator line `tests/prompt_surface_sweep.rs` qualifies takes its `ALLOW_LIST` entry in the
  criterion.
- Each arm of THE UNNAMED DIRECTORIES has its own row but the reads no fixture can fail, which have
  none: an entry the iteration or `file_type` cannot read, and a walk or removal answering
  `NotFound`.
- The `reset_runs_over` rows read stdout by `contains`, one assertion per expected line.

## Done when

- [ ] a test proves RESET --RUNS NAMES AN ITEM TREE NO ITEM NAMES. A `name_unnamed_item_dirs` table
  in `hygiene.rs`, each row one or two `rigger-item-` directories under a scratch root beside the
  item `rigger/item/a` and its tree, made after any rename the row makes (the rows of an empty item
  listing, a desk holding no repository, a scratch root that does not exist and a file at its path
  make no `a` and no tree), each line asserted whole: a clean tree on a branch, a tree of a
  repository renamed after git made it (the desk handed at its new path), a tree git marks locked
  and one whose `.git` file was removed (git marks it prunable) stay, each named with what git lists
  there; a plain directory holding a file, and one holding an empty `.git` directory, stay, named; a
  plain directory holding only empty directories is removed, named; (on Unix) an empty directory a
  child process has as its working directory stays, named, and the child still runs, and, unless the
  effective uid is 0, one holding a directory that cannot be read and one whose empty directory
  cannot be removed stay, each line naming the failing path; a link with the prefix to a tree, a
  file with the prefix, `a`'s own tree, a `rigger-wt-` tree and a directory without the prefix are
  untouched and unnamed; sixteen plain directories made in shuffled order print their lines in name
  order; an empty item listing removes an empty prefixed directory, named; a desk holding no
  repository beside two prefixed directories prints one line in git's words; a scratch root that
  does not exist prints nothing, and a file at its path prints one line starting with that path. A
  `reap_items` row: a desk holding a repository with no item and an empty prefixed directory removes
  it, named; one holding no repository prints step 1's line alone and the directory stays. In
  `tests/reset_runs_closes_landed_run_periphery.rs`, over `reset_runs_over`: with no driver and no
  item naming either directory, an empty prefixed directory is gone and a detached unnamed tree
  stays, each line printed; with the step lock held, and with the store in a linked worktree of the
  repository, both stay and no line names either.
  `the_help_and_the_rendered_skills_state_that_the_guard_reads_liveness` expects the clause in the
  help and the reset-store skill. Spec 163's `reap_items` row of two repositories sharing one
  scratch root keeps its one reap, in the first repository, which also prints the second
  repository's directory line ("git lists no tree of this repository there; rigger leaves it for the
  operator to judge"), and that directory stays. This criterion OWNS `name_unnamed_item_dirs` and
  `reap_items`' call of it, the doc clauses and re-rendered docs, their `ALLOW_LIST` entries, these
  rows and that row's re-pin; the validate count is spec 168's, NOT this one's.

## Notes

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| spec 163's `reap_items` row of two repositories sharing one scratch root | the reap in one removes its own directory and leaves the other's | re-pinned by C1: the row's one reap, in the first repository, also prints the second repository's directory line ("git lists no tree of this repository there; rigger leaves it for the operator to judge"), and that directory stays |
| spec 163's other `reap_items` rows and its `reset_runs_over` item rows | each prefixed directory they make is one an item names | unchanged: the pass judges none of them |
| spec 163's `sweep_terminal_logged` rows; `reclaim_orphan_scratch_*` (`mod.rs`); the `listed_at`, `registered_branch_at`, `git_mark_at` and marked-entry tests (`worktree.rs`) | | unchanged: no code they reach changes |
| `the_help_and_the_rendered_skills_state_that_the_guard_reads_liveness`; `validate_fails_when_the_committed_using_rigger_docs_drift_and_passes_when_in_sync` | spec 163's clause; docs in sync | gains this clause; in sync after C1's re-render |
| `a_graph_db_lock_that_cannot_be_opened_is_named_by_setup_and_by_reset_runs_over_a_stale_copy` (`tests/compaction_generations_periphery.rs`) | the `--runs` entry's last line, by `split_last` | unchanged: the clause goes before the entry's last sentence |
| the `reset --runs` rows of `tests/reset_runs_closes_landed_run_periphery.rs` and `tests/compaction_generations_periphery.rs`; the composed `--runs --derived` refusal (`tests/reset_derived_compaction.rs`) | compare the run log whole, and the printed output by `contains` | unchanged: the pass writes no event, and no fixture there makes a `rigger-item-` directory no item names |

**What git lists, checked live** with git 2.43.0: after the main checkout was renamed, `git worktree
list` from its new path listed both linked trees unmarked; a locked tree whose `.git` was deleted is
listed `locked` alone; an unlocked one, `prunable gitdir file points to non-existent location`. A
`cp -r` copy lists the original's linked trees unmarked, and `git -C <copy> worktree repair <one of
them>` printed ".git file incorrect" for each and pointed every one at the copy's admin directory.

**Corners.**

- Concurrent: the pass runs inside the reap, so no start, driver or second reset of this store runs
  beside it (spec 163's Concurrent corner); a start sharing the scratch root, of another repository
  or of this one from a linked worktree's store, whose `git worktree add` has made its tree's
  directory and not yet written its `.git`, can lose that directory to this pass and fail in git's
  words before any work is in it, which this spec accepts; a file added after the walk meets
  `remove_dir`'s refusal, and a process entering the directory after the holder read finds it
  removed.
- Crash: a crash mid-removal leaves fewer empty directories, which the next reset judges again.
- Existing data: a scratch root shared with another repository (`RIGGER_TMPDIR`,
  `defaults.workdir`) gets, at every reset, a line for each of that repository's `rigger-item-`
  directories naming what this repository's git reports there, and each is left alone.
- Existing data: a `cp -r` copy of a repository sharing its scratch root lists the original's
  linked trees, so the copy's reset names each of the original's item trees as a tree git lists
  there and leaves it alone.

## Landing order

C1 alone, after specs 163 and 164; independent of specs 165 to 168, its periphery rows reading
stdout by `contains`, so spec 166's keep line for the periphery desk's item adds a line no row
reads.

## Before launch (operator)

1. Specs 163 and 164 are landed and installed, and spec 164's After landing is done (the desk on
   `main`, `rigger-run` deleted).
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned and push it, so `origin/main`,
   the item's base, holds it.
