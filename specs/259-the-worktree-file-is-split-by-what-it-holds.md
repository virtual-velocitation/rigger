# 259: The worktree file is split by what it holds

## Goal

The engineering principles ask for one module per responsibility, and for a name that says exactly what the thing
holds. `crates/rigger-worktree/src/worktree.rs` breaks both. It is named for worktrees. It also runs every git
command, reads branches, commits and checkouts, refuses commits, says what of some work is on the main line, and says
where scratch lies. So a reader who wants one of those looks in a file that does not say it is there.

The promise: each part stands in a file named for it, and nothing rigger does changes.

The reason is that the file holds several things, and never that it is long. No limit on a file's size is added.

## What exists today

The file has 20,580 lines: 6,603 of production code, in 247 items, and two test modules with 203 tests. The lines
below are of production code, doc comments with them.

| What the file holds | Items | Lines |
|---|---|---|
| A unit's worktree: made, committed in, merged, landed, swept (`Worktree`, `:19`) | 20 | 1,984 |
| What of some work is on the main line (`InRepo`, `:5360`; `landed_since`, `:5136`) | 49 | 1,397 |
| The worktrees git has registered: read, pruned, mended, removed (`listed`, `:2707`) | 48 | 1,019 |
| Commits: what one holds, and how two differ (`diff_files`, `:4674`) | 32 | 458 |
| What refuses a commit, conflict markers among it (`commit_refusal`, `:4161`) | 15 | 398 |
| What a checkout holds that no commit does (`uncommitted_files`, `:4540`) | 25 | 383 |
| Where scratch lies (`scratch_root`, `:6388`) | 11 | 214 |
| Branches and refs (`branch_exists`, `:1526`) | 21 | 195 |
| The run of a git command (`git`, `:4385`; `start_command`, `:6280`) | 17 | 155 |
| Work set aside under a ref (`set_kept_aside`, `:1752`) | 9 | 120 |

- The parts stand on each other in one direction, so each can be a module with no cycle.
- Other crates name 59 of its items beside `Worktree` and what stays with it, as `rigger_worktree::worktree` or
  `rigger::worktree`, at 237 places in 36 files: 14 of production code, 13 of them in `src/cli/`, and 22 of tests and
  their fixtures.
- Inside the crate, `trees.rs`, `discover.rs` and `tree_source.rs` name it.

## Design

**The modules.** Each row uses rows above it only.

| Module of `rigger-worktree` | Holds | Lands with |
|---|---|---|
| `git` | The run of a git command, and the reading of its output and its failure | 2 |
| `scratch_root` | Where a repository's scratch lies, and the sweep of the roots of repositories that are gone | 1 |
| `history` | What a commit holds, how two commits differ, whether one is in the other's history, a ref's log | 2 |
| `refs` | Branches and refs: whether one is there, where it stands, and its deletion | 2 |
| `tree_status` | What a checkout holds that no commit does: changes, conflicts, an operation under way | 2 |
| `commit_refusal` | Why a commit is refused: conflict markers, the wrong branch, a path out of scope | 3 |
| `registration` | The worktrees git has registered: the list, its pruning and mending, and the removal of one with its scratch | 3 |
| `kept_aside` | Work set aside under a ref: kept, held, and let go | 3 |
| `main_line` | What of some work is on the main line, and since when: `InRepo`, `InTree`, `landed_since`, `item_on_base` | 4 |
| `worktree` | `Worktree` with every method on it, and the sweep of the worktrees and review trees that have ended | stays |

Each is a file of `crates/rigger-worktree/src/` beside `worktree.rs`, and not under it: git, a branch and a scratch
root are no part of a worktree. `discover`, `tree_source` and `trees` keep what they hold. `history` and
`registration` use `discover`, and it uses `git`.

**What stays in `worktree`, and what does not.** `RunBranchSetup`, `sweep_terminal`, `sweep_terminal_logged`,
`remove_review_trees` and `reclaim_worktree_on_branch` stay, since they use `Worktree` or end its tree. So do the
reads that `Worktree` alone asks of a refused landing and a stopped cherry-pick. `staged_tree`, `logged_moves` and
`stdin_object_id` go to `history`, which more than one module asks. `metadata_at`, `is_gone`, `paths_changed_since`
and `files_changed_since` go to `tree_status`. `last_brought_up_to_date` goes to `main_line`. The names `worktree`
hands on from the domain (`rigger_domain::worktree`, `Kept`, and those of `crate::spawn`) stay there: they did not
move.

**The old path is gone.** `worktree` hands on no name that another module now holds. Every caller in the workspace
names the item where it stands, in the piece that moves it: other crates, the root and the tests as
`rigger_worktree::refs::branch_tip`, as they name `trees`, `discover` and `tree_source` today, and the crate itself as
`crate::refs::branch_tip`. So `src/lib.rs` offers no new module, and `rigger::worktree` keeps what stays.

Each new module is public, but for `kept_aside`, which no other crate names. The public names that move:

| To | Names |
|---|---|
| `git` | `git`, `GitOutput`, `git_output` |
| `scratch_root` | `scratch_root`, `sweep_orphan_scratch_roots`, `scratch_root_path`, `REPOSITORY_SCRATCH_SUBDIR`, `scratch_root_path_with`, `cache_scratch_root_from`, `SCRATCH_ROOT_ENV`, `scratch_root_from_env`, `scratch_root_path_from_env` |
| `history` | `path_in_ref`, `blob_at`, `head_sha_of`, `in_history`, `SHA1_EMPTY_TREE` |
| `refs` | `branch_exists`, `branch_present`, `branch_tip`, `delete_branch_at`, `landed_branch_tip`, `ref_resolves`, `branch_name_is_valid`, `ref_commit`, `object_id`, `holds_text`, `branches_under`, `held_refs`, `review_branches`, `item_branches`, `unit_branches`, `current_branch`, `has_remote` |
| `tree_status` | `tree_status`, `head_off_branch`, `path_is_dirty`, `tracked_changes`, `UncommittedFile`, `uncommitted_files` |
| `commit_refusal` | `checkpoint_refusals`, `own_commits_refusals` |
| `registration` | `reclaim_gate_scratch_sibling`, `listed_at`, `registered_branch_at`, `registered_trees_named`, `checked_out_branches`, `kept_by_git`, `remove_worktree_at`, `remove_clean_worktree_at` |
| `main_line` | `last_brought_up_to_date`, `gained_since`, `Landing`, `landed_since`, `brought`, `InRepo`, `InTree`, `OnBase`, `item_on_base` |

**A move is a move.** An item goes whole, with its doc comment. What changes in it is the path of a name, and whether
others may see it. No signature changes.

**Nothing is more public than a caller needs.** Of the items that move, the 59 above are `pub`. One that only another
module of the crate names, or only its tests, is `pub(crate)`, which opens 59 that are private now and closes 25 that
are `pub`. The rest are private, `TREE_STATUS_LINES`, `places` and `scratch_root_with` among them, which are `pub` now
and which only their own module names. A field is opened the same way, and only those of `Listed` and `StatusRead`
need it. What stays in `worktree` keeps the visibility it has.

**A test goes with the code it tests**, under its own name. Where one calls several modules, it goes to the one whose
behaviour its name states. A helper that the tests of one module use goes with them. One that several use stands once,
in `repository_fixtures`, a module of the crate that only tests compile. Its callers name it by that path: the crate's
`test_support` has an `init_repo` of its own.

## Constraints

- No body of a function changes but in the paths it names. What the log, the graph, git and the terminal are given is
  the same.
- No test is added, removed or renamed. No assertion changes but one path, which the third criterion names.
- The test gate selects by changed crate, and not the crates that depend on it. So in each piece the builder runs
  once, besides the gates, the tests of every crate that compiles this one: `rigger-worktree`, `rigger-conductor`,
  `rigger-servers` and the root `rigger`. The hand-back gives the count of each, and for `rigger-worktree` the 203
  tests of this file before and after.
- No crate, dependency, event type, command, flag, key, gate or audit rule is added. `deny.toml` does not change.
- Each new module carries the lane condition `worktree` has, and `repository_fixtures` that and `test`. Both lanes
  build and pass: the default one, and `sh .rigger/gates/lanes.sh core`. CI runs the second weekly, so the hand-back
  says it ran.
- Comments and doc links name an item where it stands once the piece has landed, and every link resolves under
  `cargo doc --locked --workspace --no-deps --document-private-items` and
  `cargo rustdoc --locked -p rigger --bin rigger`. Specs, evaluations and audits of the past keep what they say.
- Hyphens, not em dashes.

## Done when

The four land in this order, 1 to 4. All four change `worktree.rs`, the crate's `lib.rs`, `trees.rs` and
`src/cli/mod.rs`, so none runs beside another. After each, what has not moved yet is still in `worktree.rs`, names the
new modules, and is named by its callers there, so the workspace compiles.

- [ ] Where scratch lies stands in `scratch_root`, and every caller names it there. This criterion OWNS
  `crates/rigger-worktree/src/scratch_root.rs`, its declaration, `repository_fixtures.rs` with the helpers it shares,
  and every caller of what it moves: 88 places in 23 files outside the crate, and one in `trees.rs`. It lands first.
  Proved by the workspace compiling in both lanes, by the gates, and by the tests the Constraints name, which pass
  with no test changed but for paths. The reviewer reads in the diff that no body changed, and that `worktree` hands
  on no name that moved.

- [ ] What is asked of git about commits, refs and a checkout stands in `git`, `history`, `refs` and `tree_status`,
  each holding what the Design gives it, and every caller names it there. This criterion OWNS
  `crates/rigger-worktree/src/git.rs`, `history.rs`, `refs.rs` and `tree_status.rs`, their declarations, and every
  caller of what they move: 110 places in 17 files outside the crate, and those in `discover.rs`, `tree_source.rs` and
  `trees.rs`. It lands second, as one piece, because each of the last three names the ones before it, and apart they
  would change the same callers' files over again. Proved and read as the first is.

- [ ] Why a commit is refused stands in `commit_refusal`, the worktrees git has registered in `registration`, and work
  set aside in `kept_aside`, each holding what the Design gives it, and every caller names it there. This criterion
  OWNS `crates/rigger-worktree/src/commit_refusal.rs`, `registration.rs` and `kept_aside.rs`, their declarations,
  every caller of what they move, 17 places in five files outside the crate and those in `trees.rs`, and
  `tests/reap_before_removal_audit.rs`. It lands third, as one piece, because `kept_aside` names `registration`, and
  `commit_refusal` alone would be one more pass over the same file. Proved and read as the first is. One assertion
  changes, in one path: `the_real_trees_claimed_exemptions_are_exactly_the_five_recorded` finds the same two
  exemptions, those of `heal_corrupt_worktree_admin` and `remove_clean_worktree_at`, in
  `crates/rigger-worktree/src/registration.rs`.

- [ ] What of some work is on the main line stands in `main_line`, every caller names it there, and `worktree.rs`
  holds what the Design leaves in it and nothing else. This criterion OWNS `crates/rigger-worktree/src/main_line.rs`,
  its declaration, every caller of what it moves, 22 places in nine files outside the crate and one in `trees.rs`, and
  the heads of `worktree.rs` and of the crate's `lib.rs`, which say what each now holds. It lands last. Proved and
  read as the first is. The audits that read the whole crate pass as they are: `tests/git_wording_audit.rs`,
  `tests/git_command_audit.rs`, `tests/repository_discovery_audit.rs` and `tests/boundary_audit.rs`.

## Notes

- Lines are cited as they stand on the main line at `ff2d6b9ea8`.
- **This is built before specs 256 and 257.** Their anchors in this file fall here:
  - 256: `InRepo`, which a `Server` and `src/cli/mod.rs` build with no repository, is
    `rigger_worktree::main_line::InRepo`. Its two new questions, `History::resolved` and `History::file_in`, are
    answered in `trees.rs`, which keeps its name and place.
  - 257: `scratch_siblings`, with `reclaim_cache_sibling` and `reclaim_gate_scratch_sibling`, is in `registration`.
    What its reader of a code host stands on is in `refs`: `has_remote` and `branch_tip`. `UNIT_CACHE_PREFIX` and
    `unit_scratch_slug` are the domain's, and `worktree` hands them on as now. The tests of a unit's cache that goes
    with its tree, and of `sweep_terminal`, stay in `worktree`. `github.rs` and `retired_names.rs` stand beside these
    modules.
  - 250, 251, 255 and 258 name nothing of this file.
- **Runs in flight and the specs queued behind this one import from this crate**, so their landings merge changed
  import lines. The most-imported names go to `scratch_root` (`SCRATCH_ROOT_ENV`, `scratch_root_from_env`,
  `scratch_root_path_from_env`, `scratch_root`, `cache_scratch_root_from`; 23 files), `refs` (`branch_exists`,
  `branch_tip`, `ref_commit`, `current_branch`, `delete_branch_at`, `item_branches`; 11 files) and `main_line`
  (`InRepo`, `InTree`; 9 files). `Worktree` and the domain's names keep their path.
- **Comments and doc links that name a moved item as `worktree::` change with it**, `docs/architecture.md:496` and
  `:504` among them (`InTree`, `InRepo`). A search for that misses these:
  - With the first: `tests/scratch_workdir_isolation_leak_guard_periphery.rs:60`, and the doc link at
    `src/cli/hygiene.rs:361`, which names `scratch_root_with` and is to name `scratch_root`, the public function that
    runs that sweep.
  - With the second: `docs/architecture-addendum-pit-of-success.md:278`,
    `tests/adoption_keys_on_criterion_periphery.rs:143`,
    `tests/review_round_non_ancestor_residue_names_true_diff_periphery.rs:3`, `tests/hermetic_test_git_audit.rs:4`,
    `tests/hermetic_git_runner_wiring_periphery.rs:11` and `crates/rigger-conductor/src/conductor/tests.rs:32626`.
  - With the third: `tests/reap_before_removal_audit.rs:4`, `:110`, `:498`, `:507`, `:937` and `:1186`, and
    `tests/worktree_create_heal_lock_boundary_periphery.rs:8` and `:70`.
- No list but the one the third criterion changes holds this file's path. `deny.toml` and `tests/git_wording_audit.rs`
  name the crate, and `tests/repository_discovery_audit.rs` names `discover.rs`. `.rigger/` names none of it.
- `src/worktree.rs` in the tests of the console crates and in the fixtures of audits is data, and names no file of
  this tree. It stays.

## Out

- A module of `src/lib.rs` for each new one. It would give each name two public paths.
- The domain's names that `worktree` hands on today. They are of another crate, and did not move.
- The MCP server's file and `src/cli/mod.rs`. Each is work of its own.
- `remove_if_present`, which `rigger-graph` has one of too. Making it one is a change of code.
- A rule or a gate about where an item stands, or how large a file is.
