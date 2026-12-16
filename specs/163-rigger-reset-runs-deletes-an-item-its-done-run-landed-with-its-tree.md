# 163 - `rigger reset --runs` deletes an item its done run landed, with its tree

## Goal

Spec 164, landing after this one, drives each run on its spec's item branch, `rigger/item/<stem>`,
in a linked tree under the scratch root. Nothing at HEAD deletes one: `reap_dead_run_branch` judges
only unit branches, and a squash merge, this project's landing, gives an item no ancestry.

This spec makes exactly these true. (1) `rigger reset --runs`, with no driver alive, its owning root
the main checkout of a repository and every step before the reap succeeding, deletes an item it
lists, with its tree, when the item's last run reads done, git reads the item on the base that run
recorded (a base naming no item), nothing is at the tree's path or a tree registered on the item is
there that git reads clean and no process holds, and git then removes that tree and deletes the
branch; it names why it keeps every other item it lists, in git's words where git refused or failed.
(2) Two sweeps a `rigger run` start makes of the scratch root it resolves from its toplevel change:
`sweep_terminal_logged` skips every entry whose directory name starts with `rigger-item-` or whose
branch is an item, and `reclaim_orphan_scratch` keeps a `rigger-wt-` tree `registered_branch_at`
reads on an item, naming it where it would have removed it. This spec leaves these removers of
scratch as at HEAD: `reclaim_orphan_scratch`'s other arms remove a dead unit's `cargo-target-`,
`review-target-` and `rigger-gate-` caches and a build-cache tombstone, `rigger reset --build-cache`
the dead footprint entries it names and the shared gate cache, and `reclaim_run_scratch` the agent
areas' entries, the shared `cargo-target` and `target`, none of them a `rigger-item-` directory;
`sweep_orphan_scratch_roots`, after reaping the processes under it, removes a default-rung root
whose repository path is gone with everything in it, a moved or renamed repository's old root and
its item trees among them, which this spec accepts (THE SWEEP). Nothing at HEAD or in this spec
makes an item or a `rigger-item-` directory; spec 164 makes the first.

OUT: making an item and its tree, and a start's answer to an existing item (spec 164); unit branches
judged against an item and `close_landed_units` reading the item (spec 166); an item tree no item
names (spec 169).

## Design

**RELIES ON.** Spec 143's episode move in `reset_runs`' closure, between `close_landed_units` and
`std::mem::drop(probe)`, which the reap precedes. `baseline_run_slice` (`src/cli/mod.rs`) as
`item_landed`'s reader of a run's window: this spec lands before spec 114, whose criterion 2 as
written deletes it, and Before launch amends 114 to keep it. Nothing of spec 162. Spec 164's THE
START, as its text stands: its one step before the step lock, (1)
`refuse_while_the_shared_run_branch_exists`, runs "after `refuse_unless_one_root` and before the
lock" and only reads (its Concurrent corner); only its (6), `anchor_run_branch` through
`ensure_item`, cuts or adopts an item and makes or prunes its tree; and its steps run in HEAD's
order, where `acquire_step_lock` (`src/cli/run.rs`) precedes the adoption refusal and the anchor. So
a start cuts, adopts or makes an item or its tree only while it holds the step lock.

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `in_history` (through `finish_git_query`), `object_id`, `branch_tip` | `worktree.rs` | ON THE BASE; the base's resolution; the judged tip |
| `held_refs` (`for-each-ref --format=%(refname) %(objectname)` under `KEPT_REFS` and `ORPHANED_REFS`, stripped, sorted); `unit_branches` (`refs/heads/rigger/u/` by `%(refname:short)`, empty on failure; called by `land_refused`, `residue_advisories`) | `worktree.rs` | both become `branches_under` |
| `registered_branch_at(repo, dir)` (reads `git worktree list --porcelain`, so a registration whose directory is gone still answers) | `worktree.rs` | the branch the item's tree is registered on |
| `repo_admin_lock` (private to `worktree.rs`) | `worktree.rs` | held by THE REMOVAL |
| `processes_holding(dir)` (empty for a directory that does not resolve), `os_process::command` | `crates/rigger-process/src/holders.rs`, `os_process.rs` | a tree a process holds, and the line naming it |
| `baseline_run_slice(events, run_id)` (a run's first `RunStarted` up to the next), `current_run_base`, `ledger::project`, `RunState::done`, `spec_stem`, `fnv1a_64` | `src/cli/mod.rs`, `rigger-domain` | THE JUDGE; the names |
| `reset_runs`' whole-stream read, `LiveWriterFacts::driver_dead` and `joined_reasons` | `src/cli/hygiene.rs` | the reset's events and condition |
| `Site::toplevel`, `Site::main_root`, `canonical_or_spelled`, `marker_root` | `src/cli/mod.rs` | the reset's repository and scratch root |

**CONSIDERED AND NOT USED.** A reap at a `rigger run` start, and a release target read from the
environment (a relaunched driver does not carry it). `merge-tree` alone (ancestry reads a
fast-forward landing). `reclaim_worktree_on_branch`, `remove_worktree_at` and any `--force` removal:
each reaps processes and removes a tree holding changes. `Worktree::delete_branch` (reads a failed
check as no branch) and `git update-ref -d` (does not refuse a branch a tree holds). The stem as the
tree's directory (243 characters at this project's longest tracked path).

**THE NAMES, decided here.** `ITEM_BRANCHES = "rigger/item/"` and `item_branch(stem) -> String`
(`crates/rigger-domain/src/ledger.rs`, beside `spec_stem`): `rigger/item/<stem>`, and
`rigger/item/-no-spec` for an empty stem, which no spec's stem names since `spec_stem` keeps
`[A-Za-z0-9._-]` and trims `-` and `.` at both ends. `ITEM_TREE_PREFIX = "rigger-item-"` and
`item_tree_name(repo, item)`, the prefix and, as 16 hex digits, `fnv1a_64` over the bytes of `repo`,
the repository's main checkout path as `discover` answers it (physical, `Repository::main_root`), a
NUL byte and the item (`crates/rigger-domain/src/spawn.rs`, beside `UNIT_WORKTREE_PREFIX`), so two
repositories sharing one scratch root never share an item's directory; an item's tree is `<scratch
root>/<item_tree_name(repo, item)>`. A moved or renamed repository's earlier item trees sit under
names its new path does not compute, in the old root Goal (2) describes, or, where one root serves
both paths, beside its new ones as directories no item names (spec 169). This project's scratch root
(76 characters) and longest tracked path (81) make 187, 73 under Windows' 260. `branches_under(repo,
prefixes) -> Result<Vec<(String, String)>, Error>` (`worktree.rs`) is `held_refs`' body over the
prefixes it is handed: each branch under `refs/heads/<prefix>` (the prefix keeps its trailing `/`,
so every depth matches, as `unit_branches` passes it today) by `%(refname)` with `refs/heads/`
stripped, beside its tip, sorted, so a tag of the same name never respells a branch. `held_refs`
becomes `branches_under(repo, &[KEPT_REFS, ORPHANED_REFS])`; `unit_branches` reads the names under
`UNIT_BRANCHES`, empty on failure, its callers unchanged; `item_branches(repo)` reads the names
under `ITEM_BRANCHES`. `names_an_item(base) -> bool` (`ledger.rs`, beside `item_branch`) answers
whether `base` starts with `ITEM_BRANCHES` or holds `/` followed by it, so `refs/heads/`, `heads/`,
`origin/` and `refs/remotes/origin/` before an item's name all count, by name alone, whether or not
the ref resolves.

**ON THE BASE, decided here.** `on_the_base(repo, tip, base) -> Result<bool, Error>` (`worktree.rs`,
beside `in_history`): `Ok(true)` when `in_history` finds `tip` in `base`'s history (a zero-commit
item, a fast-forward landing), or when `git merge-tree --write-tree <base> <tip>` exits 0 with a
first line equal to `object_id(<base>^{tree})` (a squash landing). A conflict (exit 1) is
`Ok(false)`; any other exit, git older than 2.38's usage error included, is `Err` with git's words.
The base is not fetched, so an item landed on the remote is kept until the base ref moves past the
landing. A squash landing a later base commit rewrote (a conflict) or undid (a clean merge to
another tree) reads as not on the base and is kept, with its line, until an operator deletes it.

**THE JUDGE, decided here.** `item_landed(desk, item, events) -> Result<String, String>`
(`src/cli/mod.rs`, beside `reap_dead_run_branch`) answers the item's judged tip, or why it is kept,
over the whole run stream, in this order:

1. Its run: the last `RunStarted` that decodes and whose spec gives `item` through
   `item_branch(spec_stem(..))`, the start's own mapping; a spec-less run's `spec` decodes as `""`
   (`#[serde(default)]`), so it names `rigger/item/-no-spec`, judged as any item; one that does not
   decode names no item. None: "no run in the log names it".
2. Its window: `baseline_run_slice(events, &run)`. `ensure_started_pinned`
   (`crates/rigger-store-sqlite/src/run_store.rs`) mints a `RunStarted` only for a new run, so an
   adopted run's events stay in its window.
3. Its base: `current_run_base(window)`. None: "run <id> recorded no base". When
   `names_an_item(base)`: "run <id> recorded the item <base> as its base, and a base naming an item
   lands nothing". Then `object_id(desk, "<base>^{commit}")`: `Ok(None)` is "the base <base> run
   <id> recorded does not resolve"; `Err` is git's words (a desk holding no repository).
4. Done: `ledger::project(window)`; its error is named; `!done()`: "run <id> is not done".
5. Its tip: `branch_tip(desk, item)`, whose `Err` (an item with no branch among them) is git's
   words, then `on_the_base(desk, tip, base)`: `Ok(false)` is "not on <base>"; `Err` is git's words.

The judge reads `events.db` alone, never `.rigger/episodes.db`. Spec 143's move, after the reap in
the same closure and never of the current run's rows, takes an earlier run's `EPISODIC_TYPES` rows
(`crates/rigger-domain/src/retention.rs`), `DagRecorded`, `DeferredGateFailed` and `SpecDefect`
among them, and leaves its `RunStarted`, whose `META_BASE` step 3 reads, and the unit lifecycle step
4 folds; spec 114's archive leaves the same rows live. Such a run reads done once every unit it
started is integrated, so its item is judged on its recorded base and its clean tree alone: a base
naming no item then holds the item's content (step 5), and the restore the deleted line names holds
until git prunes the commit. A run halted on a spec defect with every unit integrated reads done and
its landed item goes, as an item a start cut for a run that never minted (a refused critique) goes
on its spec's earlier done run, holding no commit of its own; the next start cuts a fresh item from
the base.

**THE REMOVAL, decided here.** `remove_clean_worktree_at(repo, dir) -> Result<Vec<u32>, Error>`
(`worktree.rs`, beside `remove_worktree_at`) holds `repo_admin_lock(repo)` across both steps:
`processes_holding(dir)`, where any pid answers those pids and removes nothing; else `git -c
status.showUntrackedFiles=normal worktree remove <dir>` with no `--force`, answering no pid (the
`-c` reaches git's own status check, so a configured `no` cannot hide an untracked file). git
refuses a tree holding a modified or untracked file, a locked tree and one holding a submodule, as
`Err` in its words, removing nothing; a registration whose directory is gone loses the registration
alone; a file git ignores goes with the tree. A process that enters a clean tree after the check
loses its directory and is not stopped. A removal git fails partway (a holder Windows' Restart
Manager does not report) answers `Err`; the next reset finds a plain directory and keeps the item,
naming it.

`delete_branch_at(repo, branch, tip) -> Result<(), Error>` (`worktree.rs`, beside `delete_branch`)
runs `git branch -D <branch>` only when the tip `object_id(repo, "refs/heads/<branch>")` reads is
`tip`, else answers `Err` naming both tips, or `tip` and "no branch" where it reads `Ok(None)`; its
`Err` is git's words, and `branch_tip` stays THE JUDGE's reader; git's refusal, a branch a tree
elsewhere holds among them, is `Err` with git's words.

**THE REAP, decided here.** `reap_items(desk, scratch, events, say)` (`src/cli/hygiene.rs`, beside
`close_landed_units`) takes the main checkout, the scratch root, the whole stream `reset_runs`
re-reads after `close_landed_units` returns (so a unit that close just recorded counts) and `say`,
which takes each line; every line after step 1's names the item and why.

1. `item_branches(desk)`: an error is one line in git's words and judges nothing; no item is silent.
2. For each item in name order, `item_landed(desk, item, events)`: an `Err` keeps the item.
3. With `tree = <scratch>/<item_tree_name(desk, item)>`: a `registered_branch_at(desk, tree)` error
   keeps the item; a tree registered on the item, its directory there or gone, goes to
   `remove_clean_worktree_at(desk, tree)`, where pids keep the item, each named with
   `os_process::command`, and an `Err` keeps it in git's words; a directory there not registered on
   the item (detached, on another branch, plain) keeps it, naming the directory; otherwise nothing
   is removed. A registration there on another branch or detached whose directory is gone is left:
   every start's sweep drops it (`prune_gone`). The line keeping an item for a directory not
   registered on it says `git -C <desk> worktree remove <dir>` removes it, refusing in git's words
   one holding uncommitted work, and that where git answers `'<dir>' is not a working tree`, `rm -r
   <dir>` removes it once nothing in it is wanted, naming both because `registered_branch_at`
   answers `None` alike for a detached tree and a plain directory.
4. `delete_branch_at(desk, item, tip)` with the judged tip; an `Err` keeps the item in its words. A
   deleted item's line names its tip, says files git ignores went with its tree, names the restore,
   `git branch <item> <tip>`, which holds until git prunes the commit, and says the next reset
   deletes a restored item again while its run reads done on that base.

The reap deletes no unit branch, makes no tree, reaps no process, forces nothing and writes no
event. An item's tree has no cache sibling (`unit_sibling`, `spawn.rs`, names one only for a
unit's).

**IN RESET --RUNS, decided here.** `reset_runs`' closure calls the reap after `close_landed_units`
and before the episode move, under the probe's step lock, so no `rigger run` of this store starts
meanwhile. When `!probe.facts.driver_dead()` it judges nothing and, when an item exists, says one
line naming `joined_reasons()`. Its repository is `Site::of(loc.repo_root())`'s `toplevel`, taken
only when it is not empty and `canonical_or_spelled` of the owning root, the toplevel and
`Site::main_root` are one path. With no repository it does nothing, since no item can exist; when
the paths differ it judges nothing and, when an item exists, says one line naming the owning root
and the toplevel, so a store below its repository's top or in a linked worktree never judges its
items. git's refusal of the read is one line. The scratch root is `marker_root(&toplevel,
&env.workdir)`, keyed on the toplevel as the start's `project_scratch_root` is. `say` prints `reset
--runs: <line>`. A step of `reset_runs` before the reap that fails ends the reset with its error, as
at HEAD, and judges no item.

The `--runs` help (`src/main.rs`), the reset-store skill's `--runs` paragraph and the Graph-hygiene
paragraph (`crates/rigger-domain/src/docs.rs`), and the docs on `reset_runs` and
`close_landed_units` (`hygiene.rs`) gain the reap's clause, one private `docs.rs` const interpolated
into both rendered paragraphs as `EPISODE_MOVE` is (the help keeps its own spelling): with no driver
alive, it deletes an item whose last run is done on the base that run recorded, with its clean,
unheld tree and any file git ignores in it, and names each item it keeps and why. C2's commit
re-renders the committed skills and handbook with the tree's own binary.

**THE SWEEP, decided here.** The skip and the keep cover the scratch root a start resolves from its
current toplevel, the root both walkers are handed. `sweep_terminal_logged` skips, as it skips the
run branch, every entry whose directory's file name starts with `ITEM_TREE_PREFIX`, whatever branch
it is on, and every entry whose branch starts with `ITEM_BRANCHES`; it already skips a detached
entry, and its `prune_gone` drops only registrations whose directory is gone.
`reclaim_orphan_scratch` already reads `registered_branch_at(repo, path)` for a dead `rigger-wt-`
tree, before `kept_by_git` and the removal; when it answers a branch starting with `ITEM_BRANCHES`,
the sweep reaps and removes nothing there, calls no `reaped`, and says `say_orphan_kept(path, "git
has the item <branch> checked out there")`; a failed read goes on as at HEAD. These walkers stay as
at HEAD, and none takes a `rigger-item-` directory: `reclaim_orphan_scratch`'s cache and tombstone
arms, `rigger reset --build-cache` (`reclaim_dead_footprint`'s classes and the shared gate cache)
and `reclaim_run_scratch` (the agent areas' entries, the shared `cargo-target`, `target`).
`sweep_orphan_scratch_roots`, as at HEAD and accepted unchanged, removes a default-rung root whose
decoded repository path is gone, with everything in it, item trees and their uncommitted files
included, after reaping the processes rooted under it, whenever any command of any repository
creates a default-rung root and at `rigger reset --scratch-orphans`; a moved or renamed repository's
old root is such a root, and so is the root of one on a volume that is not mounted.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- New names: those the two criteria OWN. No new event type, config key, verb or flag.
- No interim tree carries a non-test function no non-test code calls.
- A new operator line in a prompt-bearing file takes its `ALLOW_LIST` entry
  (`tests/prompt_surface_sweep.rs`) in the criterion that owns the line.
- Each arm of THE JUDGE, `delete_branch_at`, THE REAP and the orphan sweep's keep has its own row,
  and so does each of THE REMOVAL's three answers (pids, removed, git's `Err`); of the trees git
  refuses or removes, git's refusal of a modified tracked file or a submodule, a file git ignores
  going with the tree and a removal git fails partway have no row, each git's own behavior behind an
  answer a row covers.

## Done when

- [ ] a test proves NO ITEM'S TREE IS SWEPT. In `worktree.rs`'s `sweep_terminal_logged` rows, each
  tree's branch in the run branch's history: a tree at `<root>/rigger-item-0123456789abcdef` on
  another branch, holding an uncommitted file and a child process whose working directory is inside
  it, survives with its file and the child still runs; a tree on `rigger/item/x` under another name
  survives; a unit tree beside them is removed as now. A `reclaim_orphan_scratch` row in
  `src/cli/mod.rs`: a `rigger-wt-` tree of an undeclared, dead slug, registered on `rigger/item/x`
  and holding an uncommitted file and a child process whose working directory is inside it, survives
  with its file, the child still runs, `reaped` is not called and the kept line is asserted whole; a
  dead unit's tree beside it is removed as now. This criterion OWNS `ITEM_BRANCHES`,
  `ITEM_TREE_PREFIX`, the sweep's skip, the orphan sweep's keep and its line, and these rows; the
  reap is criterion 2's, NOT this one's.
- [ ] a test proves RESET --RUNS DELETES AN ITEM ITS DONE RUN LANDED. An `on_the_base` table in
  `worktree.rs`: a zero-commit item, a fast-forward landing and a squash landing are `Ok(true)`; an
  unlanded commit, a squash landing whose lines the base then rewrote and one whose added file the
  base then deleted are `Ok(false)`; an object the repository lacks is `Err`. A
  `remove_clean_worktree_at` table: a clean tree goes; one holding an untracked file, the same with
  `status.showUntrackedFiles=no` in the fixture repository's config, and a locked one stay, in git's
  words; one a child process holds stays, answering its pid, and the child still runs; one whose
  directory is gone loses its registration alone. A `delete_branch_at` table: the judged tip
  deletes; another tip, no branch (`object_id`'s `Ok(None)`) and a branch a tree holds stay, named,
  and a directory holding no repository stays in git's words. An `item_landed` table in
  `src/cli/mod.rs` over seeded events and a repository made with git: no run naming the item, a
  `RunStarted` that does not decode, a run recording no base, a done run whose recorded base is its
  own item, a base that does not resolve, a desk holding no repository, a lifecycle payload
  `ledger::project` refuses, an item whose earlier run is done but whose last is not, an item with
  no branch, an orphan item `on_the_base` refuses, and a done run whose item is off its base each
  answer their `Err`; a done run whose item is on its base, and a done spec-less run with
  `rigger/item/-no-spec` on its base, answer the tip. A `names_an_item` table in `ledger.rs` answers
  `true` for `rigger/item/x`, `refs/heads/rigger/item/x`, `heads/rigger/item/x`,
  `origin/rigger/item/x` and `refs/remotes/origin/rigger/item/x`, and `false` for `origin/main`,
  `myrigger/item/x` and `rigger/items/x`. A `reap_items` table in `hygiene.rs`, each row an arm of
  THE REAP, a landed item going with its tree and its line naming the tip, the restore and the next
  reset, two repositories sharing one scratch root, each with a landed item of one name, holding two
  directories, the reap in one removing its own and leaving the other's, and a plain directory at a
  landed item's tree name keeping the item with its line asserted
  whole, naming the directory, `git -C <desk> worktree remove <dir>` and `rm -r <dir>`. In
  `tests/reset_runs_closes_landed_run_periphery.rs`, over `reset_runs_over`, whose `Around` gains an
  item, its tree and a run recording its spec and base: with no driver, a landed item and its tree
  are gone and the line prints; a not-done run's item stays, named; a done run whose recorded base
  is its own item is kept, named, and the item and its tree stay; with the step lock held, the item
  stays and one line names the live reason; a store in a subdirectory of the repository, and one in
  a linked worktree of it, leave every item, each with one line naming both paths, and a project
  with no repository prints nothing.
  `the_help_and_the_rendered_skills_state_that_the_guard_reads_liveness` expects the reap clause in
  the help and the reset-store skill. This criterion OWNS `item_branch`, `item_tree_name`,
  `branches_under` with `held_refs`' and `unit_branches`' calls of it, `item_branches`,
  `on_the_base`, `remove_clean_worktree_at`, `delete_branch_at`, `item_landed`, `names_an_item`,
  `reap_items`, the reset's call, repository read and scratch root, the doc clauses and re-rendered
  docs, their `ALLOW_LIST` entries and these rows.

## Notes

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| `unit_branches_lists_only_rigger_u_branches_sorted`; the `held_refs`, `land_refused` and `residue_advisories` tests | `%(refname:short)`; `held_refs`' own listing | unchanged (C2) |
| `sweep_logged`'s rows; `sweep_terminal_reads_a_speculation_lanes_tree_as_its_units` | | unchanged; C1 adds its rows |
| `reclaim_orphan_scratch_removes_non_live_owned_scratch_and_spares_live_and_shared_areas` and the other `reclaim_orphan_scratch` tests (`mod.rs`); the orphan sweep's unit-branch table (`run.rs`) | | unchanged: no fixture names a branch under `rigger/item/`; C1 adds its row |
| `baseline_run_slice_selects_a_run_by_id_including_a_middle_run` | `cmd_replay`'s reader | unchanged (C2), and kept by spec 114 as amended |
| `tests/reset_runs_closes_landed_run_periphery.rs`; `reset_runs_folds_the_integration_it_records_for_a_landed_unit_behind_a_held_lock_too` | no reap | existing rows unchanged: no item, no line (C2) |
| `the_help_and_the_rendered_skills_state_that_the_guard_reads_liveness`; `validate_fails_when_the_committed_using_rigger_docs_drift_and_passes_when_in_sync` | `contains`; docs in sync | gains the reap clause; in sync after C2's re-render |
| spec 143's reset rows | | unchanged: no item |

**Corners.**

- Concurrent: the reap runs only with no driver of this store alive and under its step lock, so no
  start, driver or second reset of this store runs beside it, and a start touches an item or its
  tree only under that lock (RELIES ON). Every driver of the repository is this store's: `rigger
  run` refuses a linked worktree (`resolve_run_checkout_or_refuse`) and any directory but the
  toplevel (`refuse_unless_one_root`), and the reap runs only from the main checkout. An operator's
  own git command is not held off: THE REMOVAL's check and git's refusals read the tree at its
  removal, and a ref written to the item between `delete_branch_at`'s tip check and its `git branch
  -D` goes with the branch, beyond the printed restore.
- Crash: a crash between a tree's removal and its branch's deletion leaves an item with no tree,
  which the next reset deletes; a crash inside git's removal is THE REMOVAL's partial case.
- Existing data: a branch an operator made under `rigger/item/` with no run naming it is kept,
  named. Two items whose names hash alike share a directory; the one it is not registered on is
  kept, naming it (a 64-bit hash over a handful of items).

## Landing order

C1, then C2. C1's skip and keep run in the existing sweeps; C2's tree calls each function it adds
from `reset_runs`. This repository holds no branch under `rigger/item/`, so each interim tree's
sweeps and reset keep and print nothing for an item. This spec lands before spec 164, whose start
makes the first item, and before spec 114.

## Before launch (operator)

1. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
2. In the commit that queues spec 114, amend `specs/114-episodes-are-archived.md` so the reader
   `item_landed` uses survives it. Its `rigger replay` paragraph gains: "Only `cmd_replay` moves
   onto `read_history`; `baseline_run_slice` stays in `src/cli/mod.rs` as `item_landed`'s reader of
   a run's window over `events.db`'s live rows, which keep every `RunStarted` with its `META_BASE`
   and every unit lifecycle row `ledger::project` folds, none of them in `EPISODIC_TYPES`, and it
   calls `run::run_started_id` in place of the binary's `run_started_id`, which is deleted."
   Criterion 2's OWNS reads "`baseline_run_slice`'s call of `run::run_started_id` and the deletion
   of the binary's `run_started_id`" in place of "the deletion of the binary's `run_started_id` and
   `baseline_run_slice`", and the Notes row for
   `baseline_run_slice_selects_a_run_by_id_including_a_middle_run` reads "unchanged:
   `baseline_run_slice` stays as `item_landed`'s window reader". `tests/spec_lint.rs` is re-pinned
   in that commit.
