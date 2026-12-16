# 164 - each run drives its own item branch in a tree of its own

## Goal

Every run drives one branch, `rigger-run` (`RUN_BRANCH`, `src/cli/mod.rs`), in the operator's
checkout (the desk): `anchor_run_branch` (`src/cli/run.rs`) calls `Worktree::ensure_run_branch`, a
`git checkout` there, so a run writes the desk's `HEAD` and files.

This spec makes exactly these true, and nothing else:

1. A start in a repository runs on its spec's item, `rigger/item/<stem>`, in a linked tree under the
   scratch root, never moving the desk's `HEAD` or writing its index or a tracked file. The
   repository gains the item's ref and the tree's registration; the run's state stays under the
   desk's `.rigger/`. It refuses while `refs/heads/rigger-run` exists, while the item is checked out
   anywhere but its tree, and for `--adopt` while that tree is off the item. A start whose item
   exists reuses it, whatever its last run's state, as one reuses `rigger-run` today. It deletes no
   item, and its sweeps skip every item's tree under the scratch root it resolves from its toplevel,
   as spec 163's THE SWEEP lists; the removers of scratch spec 163's Goal (2) leaves as at HEAD act
   as it states.
2. A start with no repository has no item or branch. It runs as today but prints no release-ready
   line.

OUT: deleting an item (spec 163, landed first: `rigger reset --runs` alone deletes a landed item);
refusing an item name git cannot hold apart, a base naming an item, a tree off its item and the
adoption of a run whose recorded spec names another item (spec 165, landing directly after); what
UNTIL SPECS 166 TO 170 leaves; the spec as the item's first commit (spec 170); moving the operator's
own `rigger-run` (After landing).

## Design

**RELIES ON, as of specs 50, 155 to 159, 162, 160 and 163.**

| Spec | What spec 164 relies on | What spec 164 changes in it |
|---|---|---|
| 50 | `run_cli` registers the instance (`register_run_instance`) after the anchor and `spawn_host`, and opens the run store (`resolve_store`) behind it, so a start whose store cannot open is still discovered; only `--adopt`'s refusal opens the store earlier | nothing: the item comes from the spec path |
| 155 | `scratch_root_of(cfg, repo)`, the scratch root's one home | nothing |
| 162 | `scratch_root_of` keys a linked tree on its main checkout; `RIGGER_RUN_BRANCH` carries `deps.run_branch`. A verdict verifies only under the key of the drive that made it (`VerdictKey::generate` per pass of `run_cli`'s drive loop), and a driver drives one item, so no verdict answers for two branches | nothing |
| 160 | a child with no unit tree (an unisolated stage's spawn and its write guard's root, an `isolation: none` re-planner, a tree-less stage's inline gate) works in `deps.repo` | nothing: it works in the item's tree |
| 163 | `ITEM_BRANCHES`, `item_branch` (`rigger/item/-no-spec` for an empty stem), `ITEM_TREE_PREFIX`, `item_tree_name`; THE SWEEP: under the scratch root a start resolves from its toplevel, `sweep_terminal_logged` skips every tree whose directory name starts with `ITEM_TREE_PREFIX` or whose branch is an item, and `reclaim_orphan_scratch` keeps a `rigger-wt-` tree registered on an item, so a start's two sweeps remove no item's tree there; the removers of scratch its Goal (2) leaves as at HEAD act as it states; only `rigger reset --runs` deletes an item | nothing |
| 156 | eight readers take the branch they are handed: `anchor_run_branch` (handing `warn_on_run_branch_divergence`), `refuse_when_base_unreachable`, `refuse_when_base_lacks_spec_paths`, `sweep_terminal_at_start`, `print_run_state`, `run_tip_ci`, and `refuse_an_adoption_it_cannot_make`'s branch compare through `AdoptionSite.repo` and `AdoptionSite.run_branch`; the naming audit's seven sites (`tests/boundary_audit.rs`) | `run_cli` hands those it calls the item, and `print_run_state` an `Option`; the compare is handed the item's tree and the item; `cmd_watch` hands `run_tip_ci` `RUN_BRANCH` until spec 168; the audit's `src/cli/run.rs:run_cli` site becomes `src/cli/mod.rs:refuse_while_the_shared_run_branch_exists` |
| 157, 159 | `run_deferred_gates` hands `deps.repo` as the gates' dir; the re-plan's review tree is cut from `deps.repo`'s `HEAD` | nothing: both work from the item's tree |
| 158 | `refuse_when_anchor_changes_configuration(repo, run_branch, cmd, base, setup)`: a would-be `Reused` or `CreatedFromBase` anchor whose `.rigger` object differs from `HEAD`'s refuses; `CreatedFromHead` never does | handed the item; its compare runs only for `CreatedFromBase` |

**THE BUILD OUTPUT, decided here.** `spawn_site` names a build cache only for a unit's tree, so a
spawn in the item's tree builds into its tool's default output there, a cold full build per live
item (a planner's `verify` running cargo), which this spec accepts and spec 163's removal takes with
the tree. A gate there resolves `{build_cache}` to the shared cache, as a tree-less gate does.

**THE ITEM, decided here.** A start's item is `item_branch(spec_stem(spec))` of the spec path it is
handed (`parsed.spec`, or `""` with none), computed in `run_cli` from the path alone before the
adoption refusal, so no store opens for it; with no spec it is `rigger/item/-no-spec`, as most run
tests start. Two spec paths with one stem share one item, as they share a run's stem today. Every
shape:

| Start | Its item comes from | A run-store open before the anchor |
|---|---|---|
| `rigger run <spec>` | the path's stem; `ensure_started_pinned` adopts the latest run when its criteria match | none |
| `rigger run --fresh [<spec>]` | the path's stem, or `-no-spec` | none |
| `rigger run --adopt <run> [<spec>]` | the path's stem, or `-no-spec` | the adoption refusal's, as now; `refuse_unless_adopting` refuses a spec-less `--adopt` of a run that has criteria |
| `rigger run`, no spec, continuing the current run | `-no-spec`; `load_criteria` refuses a spec with no criteria and `adopted_run` compares criteria, so it adopts only a spec-less run | none |
| a relaunch by adoption | the spec path `relaunch_args` carries, with `--adopt <run>` | as `--adopt` |

**THE ITEM TREE, decided here.** `ensure_item(desk, item, base, scratch)` (`run.rs`) replaces
`anchor_run_branch`'s `ensure_run_branch` call. On `planned_run_branch_setup(desk, item, base)`,
`Reused` makes no branch, and `CreatedFromBase` and `CreatedFromHead` run `git branch --no-track
<item>` from the base or `HEAD` (no upstream, so a push never follows `origin/main`). Then
`Worktree::create(desk, <scratch>/<item_tree_name(main, item)>, item, scratch)`, `main` the desk's
main checkout as `discover` answers it (`Site::main_root`), answers the tree: a deleted tree is
added again, a deleted item cut again from the base, and an item checked out outside the scratch
root refuses in `create`'s words. `create` adopts the item's tree at another path under the scratch
root, so `ensure_item` refuses, naming that directory and changing nothing, when the tree it answers
is not `<scratch>/<item_tree_name(main, item)>`.

The adoption refusal's compare is handed `AdoptionSite.run_branch` = the item and
`AdoptionSite.repo` = the item's tree when that directory exists and git lists a tree there
(`listed_at(desk, tree)`, made `pub`, answers `Some`; a listing git refuses refuses in its words),
else `""`; never the desk, whose branch no longer bounds a run. Its line names the tree's path and
what its `HEAD` is on (a branch or a detached `HEAD`, as now), then says to switch that tree back to
the item (`git -C <tree> switch <item>`) and start it again; a failed read names the item's tree.
Three states go to `ensure_item` instead: a tree not yet there, which `create` adds; a registration
whose directory is gone, which `create` prunes (`OnBranch::Gone`) and adds again; and a directory
git does not list, which it clears (`clear_leftover_at`). A start without `--adopt` reaches
`ensure_item` with any tree, and `create` adopts its item's tree detached or off the item.

**THE START, decided here.** In a repository every start, `--adopt` included, takes one path, in
HEAD's order. (1) `refuse_while_the_shared_run_branch_exists(repo, command)` (`mod.rs`), after
`refuse_unless_one_root` and before the lock, refuses while `refs/heads/rigger-run` exists, saying
to finish its run with the binary that started it or merge it into the base keeping its commits
(never a squash, so its integrated work and `base_tip` stay in the new item's history), then put the
desk on the base and `git branch -D rigger-run`. (2) The item (THE ITEM). (3) With `--adopt`, the
adoption refusal opens the run store as now. (4) `migrate_identity_at`, the progress store and
`reconcile_open_launches` run as now. (5) The plan, the two base refusals and 158's, with `base =
resolve_run_base(parsed.base, RIGGER_BASE)`, each handed the item and gated on the plan as now;
158's compare runs for `CreatedFromBase` alone, since a reused item's committed definitions differ
from the desk's `HEAD` by any landed definition edit, and an item from `HEAD` holds the desk's. (6)
`anchor_run_branch` calls `ensure_item`, sets `base_tip = branch_tip(desk, item)` and hands
`warn_on_run_branch_divergence` the item and that tip: `Reused` speaks only for an explicit base, as
now (an `--adopt` relaunch's included), naming the item and its tip, keeping "already exists and was
reused" and "NOT applied", and saying `rigger reset --runs` deletes the item once its work has
landed; `CreatedFromHead`'s line says "the item". (7) `spawn_host`, `register_run_instance`,
`resolve_store` and the rest run as now. A start refused at any step, `fresh_run_if_requested`'s
critique and definition pin included, leaves every item and item tree as it found them but this
one's, which only (6) makes and the next start of that spec reuses.

Then `deps.repo` is the tree and `deps.run_branch` `Some(item)`. `spawn_host(defaults, desk, tree)`
hands `declared_specs_location` the desk and `resolve_spawn_host` the tree, so the start's pin and a
landing's compare (`resolved_helpers(deps.repo)`) read one set of helper copies; `cmd_critique`,
`cmd_canary` and `materialize_config_at_rev` hand their one root twice. The grounder and `ReadGraph`
take `Site::of(tree)`, split from the `Site::of(repo)` they share with `run_code_store` today.
`sweep_terminal_at_start` is handed the item and `print_run_state` `Some(item)`. A landing's
`moving_the_run_branch` finds the tree holding the item, as it finds the desk on `rigger-run` today.
With no repository none of this runs, and `print_run_state(rs, run_branch: Option<&str>, base)`,
handed `None`, asks `release_ready` nothing and prints no release-ready line.

**WHAT STAYS AT THE DESK, decided here.** The store and its location, the step lock, the run
registry and the registration's root, the scratch root, `load_criteria`, `review::spec_root`, the
docs overlay (`declared_specs_location`), the hold probe's root, the gate socket's path,
`reclaim_orphans_at_start`, `RunTeardown` and the session host's own reads. `rigger status` and the
dashboard read the run from that store, as from any linked tree (`walk_stores_in`). The code store
(`CodeStore::in_repository`) is rooted at `main_root()` and stays at the desk's `HEAD`,
`advance_code_store` advancing it only when that `HEAD` moves; a reader in the item's or a unit's
tree overlays that tree's whole difference from the desk's `HEAD`, the item's diff only when that
`HEAD` is the item's base. `repo_admin_lock` is keyed on the spelling handed it; its doc gains that
every desk-spelled mutation of a start ends before `conductor::run`, whose mutations spell the tree.

**UNTIL SPECS 166 TO 170, decided here.** Until spec 167 the configuration and the pin's and
critique's project are the desk's, loaded before the anchor, so a unit's landed definition edit
reaches the item, not the configuration, an uncommitted desk edit reaches the run, and a reused item
cut from an older base runs the desk's workflow over the scripts and helpers it committed;
`checkout_definition` hashes the desk's `.rigger` with the helper copies the item's tree commits,
and a desk copy uncommitted or ignored no longer reaches the run. Until spec 170, the criteria, the
critique and `review::spec_root` read the desk's copy of the spec, and an amendment reaches the
units only once committed on the item. Until spec 166, `reap_dead_run_branch`'s `in_history` fails
on the absent `rigger-run`, so an earlier run's unit branch is kept, named, at each start; `rigger
reset --runs` leaves a landed unit open. Until spec 169, `reclaim_orphan_scratch` spares an item
tree no item names. Until spec 168, `rigger validate` counts no item trees, `rigger status` and the
dashboard print `git push origin rigger-run:pr/<stem>-<id>` (`release_ready_lines`), while the run's
own last line names the item and is the one to use; `rigger watch` reads `rigger-run`'s CI
(`run_tip_ci`); `rigger gate` with no driver hands an empty branch, so `red-before-green.sh` falls
back to the absent `rigger-run` and `content.sh` to `origin/main`; and a project's
`red-before-green.sh` copied before spec 162, never reading `RIGGER_RUN_BRANCH`, falls back under a
driver too, to `origin/main`'s merge base or, with none, to "nothing to check". This spec accepts
that `.rigger/gates/mutation.sh`'s one `mutation-anchor`, owned by `RIGGER_RUN_BASE` alone, is
shared by items cut from one base tip: one item's check-in re-runs the other's recorded misses and
replaces its record, so the other's next check-in sweeps its whole diff from the base.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green. No interim tree carries a non-test function no
  non-test code calls. New names: those the two criteria OWN; no new event type, key, verb or flag.
- A changed operator line in `src/cli/mod.rs` (prompt-bearing; `src/cli/run.rs` is not) takes its
  `ALLOW_LIST` entry (`tests/prompt_surface_sweep.rs`) in the criterion that owns the line.

## Done when

- [ ] a test proves A START WITH NO REPOSITORY PRINTS NO RELEASE-READY LINE: in
  `a_run_outside_a_rigger_project_refuses_and_a_project_with_no_repository_serves_no_gate_socket`
  (`tests/cli.rs`) the row "a rigger project with no repository" drives a run to done and expects no
  `release-ready:` line, while every release-ready test in a repository prints as before. This
  criterion OWNS `print_run_state`'s `Option` parameter, `run_cli` handing it `Some(RUN_BRANCH)` in
  a repository and `None` without, and that row; handing it the item is criterion 2's, NOT this
  one's.
- [ ] a test proves A START DRIVES ITS RUN IN THE ITEM'S TREE: a table in `tests/cli.rs` over
  `temp_git_project_with_commit` with an `origin/main`. Rows: (1) a `--fresh` run lands its units on
  `rigger/item/<stem>`, cut from `origin/main` with no upstream, in its `item_tree_name` tree, and
  the desk's `HEAD`, branch and index are as before, `git diff --quiet HEAD` passing there; (2) with
  `rigger-run` present the start is refused, naming the migration, with no item and no record; (3) a
  relaunch, and an `--adopt` relaunch, after the item's tree was removed (`git worktree remove`),
  and again after its directory alone was deleted, adopt the run in a tree added again; (4) a
  relaunch after the item and its tree were removed adopts its run on the item cut again from the
  base; (5) the item checked out at the desk, and (6) the item checked out in a tree of another name
  under the scratch root, are refused, naming that checkout, changing nothing; (7) a start with no
  spec drives on `rigger/item/-no-spec`; (8) a second start handed `--base` naming another ref, of a
  spec whose item holds an unlanded commit, reuses the item at that tip and prints the reuse line,
  asserted whole, naming the item and that tip; (9) an `--adopt` relaunch with the item's tree
  switched to another branch, and again with it detached, is refused with the adoption line asserted
  whole, naming the tree and what its `HEAD` is on, changing nothing. This criterion OWNS
  `ensure_item`, `refuse_while_the_shared_run_branch_exists` and its `ALLOW_LIST` entry, the item
  read in THE ITEM, the adoption refusal's handed tree and item, `listed_at` made `pub`, its
  rewritten line, `warn_on_run_branch_divergence`'s tip
  parameter and rewritten lines, the wiring in THE START, `spawn_host`'s second root, 158's
  narrowing, deleting `ensure_run_branch`, the docs Notes lists, these rows and the re-pins Notes
  assigns it.

## Notes

**What HEAD does, with sources** (HEAD as of 155 to 159, 162, 160 and 163).

| Claim | Source |
|---|---|
| a start without `--adopt` plans, runs the base refusals and 158's, and anchors (a deleted `rigger-run` is cut again from the base); an `--adopt` start anchors nothing and reads `branch_tip(repo, RUN_BRANCH)`; a project with no repository anchors nothing; `spawn_host`, `register_run_instance`, `resolve_store` and then `fresh_run_if_requested` (`refuse_unless_clean`, `enforce_definition_pin`) run after the anchor, in that order; `VerdictKey::generate` runs once per pass of the drive loop | `run.rs` `run_cli` |
| `refuse_when_base_unreachable` refuses only `CreatedFromHead` with no `HEAD`; `refuse_when_base_lacks_spec_paths` runs only for `CreatedFromBase` | `mod.rs` |
| `refuse_an_adoption_it_cannot_make` runs after the lock and before `migrate_identity_at`, compares `current_branch(at.repo)` with `at.run_branch` when `at.repo` is not empty, its line naming no path and saying to check the run branch out, then opens the run store, calls `refuse_unless_adopting` and refuses a run `ledger::project` reads done; `warn_on_run_branch_divergence` speaks for `CreatedFromHead`, and for `Reused` only when the base is explicit, saying to delete the run branch to re-anchor | `run.rs` |
| `adopted_run` compares criteria only and answers the latest `RunStarted` when they match, none when fresh; `ensure_started_pinned` asks it after `resolve_store`, then checks the pin, writing only a rebase; `load_criteria` refuses a spec with no criteria; `relaunch_args` carries the spec path and `--adopt <run>` | `crates/rigger-domain/src/run.rs`; `crates/rigger-store-sqlite/src/run_store.rs`; `run.rs`; `src/cli/relaunch.rs` |
| `Worktree::create` holds `repo_admin_lock`; adopts a tree at its path on the branch, the branch's tree at another path under `authorized_root` (`OnBranch::Under`), or a tree registered at its path while the branch is checked out nowhere whatever its `HEAD`; prunes the branch's own registration when its directory is gone, refuses a prunable or locked entry at its path and clears an unregistered leftover there (`clear_leftover_at`); errors naming another checkout holding the branch | `worktree.rs` |
| `listed_at` (private) answers whether `git worktree list --porcelain` lists a tree at a directory, matching its spellings, a registration whose directory is gone and a detached tree included, while `current_branch` of a missing directory errors and `registered_branch_at` answers `None` for a detached tree | `worktree.rs` |
| `spawn_host(defaults, root)` hands `root` to `declared_specs_location` and `resolve_spawn_host`; its callers are `run_cli`, `cmd_critique`, `cmd_canary` and `materialize_config_at_rev` | `mod.rs`; `critique.rs`; `eval.rs` |
| `spawn_site` names a site cache only for a unit's tree (`unit_sibling`); `CodeStore::in_repository` roots the store at `main_root()` and reads that root's `HEAD`, and `differing` reads a tree against the stamp's tree | `conductor/build_env.rs`; `src/code_store.rs` |
| `moving_the_run_branch` refuses, as a git step's halt, unless the checkout at `deps.repo` holds `deps.run_branch`, and re-pins when a move changes `checkout_definition` (`definition_hash(cfg.dir, resolved_helpers(deps.repo))`) | `conductor.rs` |
| `status_over` and the dashboard hand `RUN_BRANCH` to the release-ready lines; `spec_stem` keeps `[A-Za-z0-9._-]`, trims `-` and `.` at the ends, keeps case | `src/cli/observe.rs`; `src/cli/dashboard.rs`; `ledger.rs` |
| `mutation.sh` keeps one `mutation-anchor` beside `$MUTANTS`, owned when its `base` matches `RIGGER_RUN_BASE`, re-runs its `missed.txt` by name, and replaces it whole | `.rigger/gates/mutation.sh` |

**Docs criterion 2 rewrites.** `RUN_BRANCH` (naming what still reads it until spec 168),
`DEFAULT_BASE_REF`, `refuse_when_base_unreachable`, `RunBranchSetup`, `planned_run_branch_setup`,
`ref_resolves`; the docs and lines of `anchor_run_branch` (advising on the item, its tree and where
the item is checked out, not a dirty tree), `warn_on_run_branch_divergence` and
`refuse_an_adoption_it_cannot_make`; `run_cli`'s comments on the anchor, the adopting start,
`spawn_host`, the operator checkout and the store's open behind the registration;
`checkout_definition`, `moving_the_run_branch`, `advance_code_store`, `Deps::code_store` and
`Deps::context` (the store follows the desk's `HEAD`; a landing on the item reaches readers through
the tree overlay); the helper docs in `hooks.rs`, `crates/rigger-driver/src/driver/mod.rs`,
`crates/rigger-domain/src/agent.rs` and `docs/handbook/tools-and-context.md`; the `rigger-run`
sentences and sections 5.2, 5.3 and 7.2 of `docs/architecture-addendum-the-code-store.md` and the
ensure-run-branch sentences of `docs/architecture-addendum-pit-of-success.md`.

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| `tests/cli.rs`: `a_session_held_by_its_stop_hook_fixes_its_tree_and_the_unit_lands`, `a_conflict_resolver_is_held_until_its_merge_is_concluded_and_the_unit_lands`, `a_producer_held_by_its_stop_hook_settles_its_tree_and_the_plan_lands`, `a_producers_work_left_outside_a_commit_fails_the_attempt_and_the_retry_lands_it`, `the_real_spec_argument_persists_on_a_real_run_and_reaches_the_status_pr_head`'s landing read; `a_run_over_a_fan_out`; `a_resumed_reviewed_units_real_crash_frozen_merge_conflict_reaches_the_idempotent_path`; `run_refuses_a_base_lacking_every_spec_path_and_proceeds_when_present`, `run_missing_files_refusal_recovery_anchors_on_the_corrected_base`, `run_reuses_the_run_branch_and_warns_when_explicit_base_is_ignored`; `cut_a_run_branch_tracking` and its callers; `rigger_run_reclaims_an_earlier_runs_leftover_worktree_and_cache_at_start`; `a_run_reclaims_an_integrated_units_worktree_only_under_its_scratch_root_logging_its_evidence`; `a_run_branch_holding_another_copy_of_the_spec_cannot_change_the_critiqued_bytes`; `assert_no_reachable_base_is_refused` (`NO_REACHABLE_BASE`) and its callers, `a_run_start_closes_every_open_launch_interrupted_and_reaps_its_dir_under_the_scratch_root`, `run_given_a_spec_path_names_the_spec_lint_as_a_next_step`, `run_surfaces_the_same_spec_lint_advisory_as_validate_the_in_run_call_site`; `tests/spec_lint.rs` `a_run_prints_the_preflight_tells_before_the_launch`; `tests/run_root_resolution_periphery.rs` `assert_a_diverging_run_refuses_before_anchoring`, `assert_a_run_with_no_main_checkout_refuses` | read, make, reuse, name or lack `rigger-run` | the same of the item (C2) |
| `a_relaunch_into_a_checkout_on_another_branch_refuses_and_changes_nothing` | refuses, naming the desk's branch | renamed `a_relaunch_from_a_desk_on_another_branch_drives_and_leaves_the_desk_unchanged`: the relaunch drives; the desk's `HEAD`, index and file unchanged (C2) |
| relaunch rows from `only_a_flagged_launch_holding_the_lock_registers_a_login_entry_and_its_return_removes_it` to `a_relaunched_driver_adopts_its_run_and_drives_it_to_its_end` | adopt on the desk's `rigger-run` | adopt in the item's tree (C2) |
| `a_run_reads_its_helpers_from_the_run_branch_it_checks_out`; `a_run_halts_on_a_helper_copy_changed_mid_run`; `every_launch_of_a_run_defines_the_helpers_from_the_operators_copies` | the desk's or `rigger-run`'s copies | the item's: the mid-run rows commit their change on the item in its tree; the unparseable copy's path is the tree's; the launch test commits its copies and is renamed `every_launch_of_a_run_defines_the_helpers_from_the_items_copies` (C2) |
| `a_run_that_lands_its_own_definition_edit_relaunches_without_drift` | its unit edits `.rigger/agents/worker.md`, which the landing re-pins | its unit edits the committed helper copy `lookup.md` under `HELPER_AGENTS_DIR` (`hooks.rs`), which `resolved_helpers(deps.repo)` reads in the item's tree, so the landing still re-pins; the `.rigger` edit and the doc naming it move to spec 167 (C2) |
| `the_start_refuses_an_anchor_that_would_change_its_configuration` (spec 158) | rows 1, 3, 4 and 6 make `rigger-run`; each start that anchors checks out `rigger-run` | the rows make `rigger/item/-no-spec` and the desk stays on `X` (row 6: on `X`, its edit uncommitted); rows 1, 3, 4 and 6 (a reused item committing `B`) proceed on the desk's workflow; row 2's first start still refuses naming `Y`; row 5's `y.txt` is in the item's tree (C2) |
| `the_readers_name_the_branch_they_are_handed` (`run.rs`, spec 156) | the anchor row checks out `item-x`; the adoption row refuses a checkout on `rigger-run` | the anchor row makes `item-x` in its `item_tree_name` tree, the desk's branch unchanged; the adoption row expects the rewritten line, naming the directory it hands, `rigger-run` and `item-x` (C2) |
| `only_the_callers_and_the_kept_readers_name_run_branch` (`tests/boundary_audit.rs`, spec 156) | seven sites, `src/cli/run.rs:run_cli` among them | seven: `src/cli/run.rs:run_cli` names it nowhere, and `src/cli/mod.rs:refuse_while_the_shared_run_branch_exists` is added (C2) |
| `a_run_outside_a_rigger_project_refuses_and_a_project_with_no_repository_serves_no_gate_socket` | the no-repository row's done run prints `rigger-run`'s release-ready lines, unasserted | that row expects no `release-ready:` line (C1) |
| `ensure_run_branch_creates_off_base_and_checks_it_out`, `ensure_run_branch_reuses_and_never_resets_an_existing_run_branch`, `ensure_run_branch_creates_off_head_when_base_unresolvable`, `run_branch_based_on_release_target_contains_exactly_the_runs_work` (`worktree.rs`) | the shared branch | deleted with it, and `refuse_when_base_unreachable`'s doc stops naming the third (C2) |
| `run_registers_a_credential_free_shared_instance`, `refuse_when_base_unreachable_fails_loudly_only_when_no_reachable_base`, `refuse_when_base_lacks_spec_paths_refuses_on_total_absence_and_names_a_path`'s table, `the_run_tip_ci_needs_a_run_branch_and_reads_unknown_when_gh_cannot_read_it`, `the_run_start_sweeps_keep_a_tree_git_marks_prunable_with_its_dir_there`, `each_run_branch_naming_is_reported_by_file_and_item`, `the_deferred_gates_run_in_the_runs_checkout` (157), `a_re_plan_runs_in_a_fresh_review_tree` (159), spec 160's and spec 163's rows, the `refuse_unless_adopting` rows and the critique-refusal tests, the other repoless runs, `isolation_none_agent_gets_no_worktree_even_with_a_repo`, `every_spawn_runs_in_a_worktree_never_the_main_repo_checkout`, `assert_probe_cases`, `reclaim_run_scratch_removes_the_run_level_areas_and_spares_per_unit_scratch`, the release-ready tests in a repository, the login-entry names, `the_content_script_checks_the_whole_spec_from_a_base_and_only_the_branch_without_one` | each hands its own branch, `deps.repo` or no repository, or opens the store behind the registration | unchanged |
| the orphan sweep's unit-branch table (`run.rs`), `reclaim_orphan_scratch_removes_non_live_owned_scratch_and_spares_live_and_shared_areas`, `tests/reset_runs_closes_landed_run_periphery.rs`, `reset_runs_folds_the_integration_it_records_for_a_landed_unit_behind_a_held_lock_too`, the `scan_residue` and `scratch_footprint` tests, the drift tests, `tests/run_branch_move_repin_periphery.rs` (its checkout holds its branch) | | unchanged here; the drift tests are spec 167's, the rest but the last spec 166's |

**Corners.**
- Concurrent: a start holds the step lock from `acquire_step_lock` to its end, so two starts never
  overlap; `refuse_while_the_shared_run_branch_exists`, before it, only reads. Two repositories
  sharing one scratch root (`RIGGER_TMPDIR`, an absolute `defaults.workdir`, a relative one such as
  `../scratch` shared by sibling clones) hold their own step locks, and their trees of one item name
  differ, since `item_tree_name` keys on each one's main checkout, so `create`'s
  `clear_leftover_at`, which reaps a directory's processes before asking git, can no longer reach
  another repository's item tree.
- Crash and resume: an item left with no tree reads `Reused` and gets its tree; a crash inside
  `create` leaves a locked or prunable entry, refused in git's words. A crash in the run is adopted
  in the same tree while no other spec's run has started since; after one has, `adopted_run` (latest
  `RunStarted`) makes a plain relaunch begin a new run on the reused item and refuses an `--adopt`
  relaunch, as across specs at HEAD, which this spec accepts.
- Another spec's item: a start of spec A leaves spec B's item and its item tree, uncommitted files
  included, as it found them (spec 163's skip). This spec accepts, as across specs at HEAD, that B's
  unit trees are swept by the start's terminal sweep (by ancestry against A's item) and the orphan
  sweep, and that plan, plan-critique and checkin units share `rigger/u/<stage>` across items.
- Existing data: a desk on any branch drives a relaunch of the item its spec path names
  (`relaunch_args`); a new item's start refuses under 158 unless the desk's committed `.rigger`
  matches the base's, until spec 167.
- Unborn `HEAD`: refused on the unreachable base before any item is made.

## Landing order

C1, C2, then spec 165 directly after. Spec 164's own units run on the installed spec 163 binary, on
`rigger-run`, at the desk; no interim tree is installed. Until spec 165 lands: a stem git refuses
fails at `ensure_item`'s `git branch` in git's words with no item made, an empty stem drives on
`rigger/item/-no-spec`, and on a case-insensitive filesystem an item differing from another only in
case can read that item's ref and continue its work; a base naming an item cuts the new item from
that item's tip, so the run builds on its unlanded work; and a start without `--adopt` adopts an
item tree that is detached or switched to another branch, and halts at its first landing, where
`moving_the_run_branch` refuses to move the item, so nothing lands off it. On a tree without spec
165's C4, a relaunch handed a renamed spec path adopts its run on the new item.

## Before launch (operator)

1. Spec 162, spec 160 and spec 163 are landed and installed. 2. Commit this spec on `main` with
`tests/spec_lint.rs` re-pinned.

## After landing (operator, one sitting)

1. Let the live run finish; PR `rigger-run` into `main` and merge it. 2. Put the desk on `main`, up
to date with `origin/main`. 3. Remove any `rigger-wt-*` tree left (`git worktree remove`), then
delete `rigger-run` and every `rigger/u/*` branch (`git branch -D` refuses one a tree holds). 4.
Drop `rigger-run` from `go-gitsemver.yml`'s mainline regex on `main`. 5. Refresh the binary (`cargo
install`, then `rigger setup`). Spec 165 is the first run driven in an item tree.
