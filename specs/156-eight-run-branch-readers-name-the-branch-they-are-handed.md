# 156 - eight run-branch readers name the branch they are handed

## Goal

`RUN_BRANCH` (`src/cli/mod.rs`, `"rigger-run"`) names the branch a run integrates onto. Thirteen
functions in `src/cli` read it by name: `cmd_dash` (`dashboard.rs`), `close_landed_units`
(`hygiene.rs`), `run_tip_ci`, `reap_dead_run_branch`, `refuse_when_base_unreachable` and
`refuse_when_base_lacks_spec_paths` (`mod.rs`), `status_over` (`observe.rs`), and
`anchor_run_branch`, `warn_on_run_branch_divergence`, `run_cli`, `sweep_terminal_at_start`,
`refuse_an_adoption_it_cannot_make` and `print_run_state` (`run.rs`). A function that reads the
constant by name cannot be handed another branch, so a run on a branch of its own would need each
one changed where it stands.

This spec changes exactly these: eight of the thirteen are handed the branch and name it where
they now name `RUN_BRANCH`, seven as a parameter (`anchor_run_branch`,
`warn_on_run_branch_divergence`, `refuse_when_base_unreachable`,
`refuse_when_base_lacks_spec_paths`, `sweep_terminal_at_start`, `print_run_state` and
`run_tip_ci`) and `refuse_an_adoption_it_cannot_make` through a new `AdoptionSite.run_branch`
field. `run_cli` hands the six of them it calls `RUN_BRANCH`, `anchor_run_branch` hands
`warn_on_run_branch_divergence` the branch it is handed, and `cmd_watch` hands `run_tip_ci`
`RUN_BRANCH`, so each names the branch it names now.

OUT: `status_over`, `cmd_dash`, `reap_dead_run_branch` and `close_landed_units`, which keep
reading `RUN_BRANCH`; `run_cli`'s own reads of it; where a branch other than `RUN_BRANCH` would come
from; and the further cases the Notes name OUT.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The run-branch operations that already take a branch (`Worktree::ensure_run_branch`, `branch_tip`, `sweep_terminal`, `RunState::release_ready`) | `crates/rigger-worktree-git/src/worktree.rs`, `crates/rigger-domain/src/ledger.rs` | the readers hand them the branch they are handed |
| The adoption refusal's inputs (`AdoptionSite`) | `src/cli/run.rs` | gains the branch the checkout must be on |
| The format-string sweep (`tests/prompt_surface_sweep.rs`) | `tests/` | its entry for the unreachable-base refusal reads the new name |
| The listed-site audits (`production_sources`, `ProductionFile::tokens`, `ProductionFile::site`, `site_set`, `list_drift`) | `tests/boundary_audit.rs`, `tests/common/repo.rs` | the naming audit reads through them, its string tokens included, since `ProductionFile::tokens` reads a name inside a string as no `Ident` and three of the eight readers name `RUN_BRANCH` only inside format strings |

**MECHANISMS CONSIDERED AND NOT USED.**

- Reading the branch from the run's log (`RunStarted`): `RunStarted` records no branch, and
  `anchor_run_branch`, `refuse_when_base_unreachable` and `refuse_when_base_lacks_spec_paths` run
  before a new run's start is recorded.
- A process-wide value set once at the start of `run_cli`: the readers would still read a global
  by name, and `cmd_watch` runs in a process no run started.
- Handing the branch inside `Deps`: `Deps` is the conductor's, and none of the eight is.

**THE PARAMETER, decided here.** Seven of the eight gain `run_branch: &str`, right after `repo`
where they take one, and right before `base` otherwise (`warn_on_run_branch_divergence(cmd, setup,
run_branch, base, base_explicit)`, `print_run_state(rs, run_branch, base)`).
`refuse_an_adoption_it_cannot_make` gains no parameter: `AdoptionSite` gains `run_branch: &'a
str`, the branch it compares the checkout's branch with and names in its refusal, read as
`at.run_branch`. Each of the eight names the branch it is handed where it now names `RUN_BRANCH`,
its format strings included (`{run_branch:?}`, `{run_branch}`). `anchor_run_branch` hands it to
`Worktree::ensure_run_branch` and to `warn_on_run_branch_divergence`; `sweep_terminal_at_start`
hands it to `sweep_terminal`; `print_run_state` hands it to `RunState::release_ready`; and
`run_tip_ci` reads `branch_tip(repo, run_branch)`. Three docs name the branch they are handed
where they now name the run branch: `anchor_run_branch`'s (where it names [`RUN_BRANCH`]),
`AdoptionSite`'s (its fields' sentence gains the branch the checkout must be on) and
`run_tip_ci`'s (the tip of `run_branch`, where it reads "the run branch's tip").

**THE CALLERS, decided here.** `run_cli` hands `RUN_BRANCH` to the six it calls:
`anchor_run_branch`, `refuse_when_base_unreachable`, `refuse_when_base_lacks_spec_paths`,
`refuse_an_adoption_it_cannot_make` (through `AdoptionSite`), `sweep_terminal_at_start` and
`print_run_state`. It keeps its own reads of the constant (`branch_tip`,
`Worktree::planned_run_branch_setup` and `Deps.run_branch`). `cmd_watch` hands `run_tip_ci`
`RUN_BRANCH`. `refuse_an_adoption_it_cannot_make` compares the checkout's branch with
`at.run_branch` before it opens the run store, and the branch it is handed is the adopted run's,
which its caller decides. What each reader prints and which branch each touches are unchanged.

**THE SCOPE LINE, decided here.** Which readers change is a scope line, not a property of the
readers: this spec takes the name out of every function `rigger run` reaches below `run_cli` but
one, and out of `run_tip_ci`. After it, `cmd_watch` (`rigger watch`), `status_over` (`rigger
status`, through `cmd_status`), `cmd_dash` (`rigger dash`) and `close_landed_units` (`rigger reset
--runs`, through `reset_runs`) are each the one function of their command that names the
constant, and `rigger run` names it in `run_cli` and in that one exception,
`reap_dead_run_branch` (through `reclaim_orphans_at_start`). That function deletes, as abandoned,
an earlier run's unit branch that holds commits the branch it reads lacks, when that run's spec is
known to differ from this run's; handed a branch other than the one that earlier run integrated
onto, it would delete unit branches of runs that integrated elsewhere, so it keeps the constant.
`sweep_terminal_at_start` also judges trees earlier runs left, and takes the
parameter: `sweep_terminal` removes a tree only when the branch it is handed holds that tree's
tip, and deletes no branch. A tree an earlier run integrated onto another branch has a tip the
handed branch does not hold, so this sweep keeps it, and it is the orphan sweep's
(`reclaim_orphan_scratch`), which reclaims a unit tree whose slug no live unit of the current run
owns.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new production event type, config key, verb, flag, file, limit or constant; a test's
  expected-site list may be a `const`.
- Each reader's output bytes and the branch each touches are unchanged for a run on `RUN_BRANCH`.
- No interim tree carries a non-test function that no non-test code calls.

## Done when

- [ ] a test proves THE READERS NAME THE BRANCH THEY ARE HANDED: a table in `src/cli/run.rs`'s
  tests, each row handing its reader the branch `item-x` over
  `crate::test_support::temp_git_project_with_commit`, expects `anchor_run_branch` to leave the
  checkout on `item-x` with no `rigger-run` branch made, and `refuse_an_adoption_it_cannot_make`,
  with the checkout on a `rigger-run` branch, to refuse naming `"item-x"` as the run branch. In
  `src/cli/mod.rs`'s tests,
  `the_run_tip_ci_needs_a_run_branch_and_reads_unknown_when_gh_cannot_read_it` runs its
  assertions over each of `RUN_BRANCH` and `item-x`, creating the branch it hands where it now
  creates `RUN_BRANCH`, and `refuse_when_base_unreachable_fails_loudly_only_when_no_reachable_base`
  runs its cases over each of the two and also expects its refusal to name the branch it hands.
  The `tests/prompt_surface_sweep.rs` entry for the unreachable-base refusal reads
  `{run_branch:?}` in place of `{RUN_BRANCH:?}`. Against the run's base tip (`$RIGGER_RUN_BASE`),
  no existing assertion is removed or expects a different value, the sweep entry aside; the only
  edit to `refuse_when_base_lacks_spec_paths_refuses_on_total_absence_and_names_a_path`, to
  `assert_base_path_check_proceeds` (behind the three `refuse_when_base_lacks_spec_paths_*`
  entries of its `rigger::test_cases!` block) and to
  `the_run_start_sweeps_keep_a_tree_git_marks_prunable_with_its_dir_there` is its reader call,
  handed `RUN_BRANCH`; no other existing test is edited, save the `run_tip_ci` and
  unreachable-base tests above and the sweep entry; and every existing test passes, those in
  `tests/cli.rs` that read `rigger run`'s refusals and advisories end to end included. This
  criterion OWNS the `run_branch` parameter of the seven and its uses inside each,
  `AdoptionSite.run_branch` and its use in `refuse_an_adoption_it_cannot_make`, the docs of
  `anchor_run_branch`, `AdoptionSite` and `run_tip_ci`, the calls in `run_cli`,
  `anchor_run_branch` and `cmd_watch`, every edit to an existing test named above, the sweep
  entry, and this table; the naming audit is criterion ONLY THE CALLERS AND THE KEPT READERS NAME
  RUN_BRANCH's, NOT this one's.
- [ ] a test proves ONLY THE CALLERS AND THE KEPT READERS NAME RUN_BRANCH: a test in
  `tests/boundary_audit.rs` reads, over `production_sources` under `src`, each token of
  `ProductionFile::tokens` that names `RUN_BRANCH`, an `Ident` token spelled `RUN_BRANCH` or a
  string `Lit` token holding `{RUN_BRANCH`, as a `file:item` site (`ProductionFile::site`), and
  expects exactly `src/cli/mod.rs:<top level>`, `src/cli/run.rs:run_cli`,
  `src/cli/observe.rs:cmd_watch`, `src/cli/mod.rs:reap_dead_run_branch`,
  `src/cli/observe.rs:status_over`, `src/cli/dashboard.rs:cmd_dash` and
  `src/cli/hygiene.rs:close_landed_units`. Fixture rows expect a function in another file that
  names `RUN_BRANCH` as a value, and one that names it only inside a format string, each to be
  reported by file and item, and one that names it only in a comment to be reported as none. This
  criterion OWNS the audit and its fixture rows; the readers' parameters, the callers' calls and
  every edit to an existing test are criterion THE READERS NAME THE BRANCH THEY ARE HANDED's, NOT
  this one's.

## Notes

**Accepted as read.** For each item below the naming audit proves the reader no longer names the
constant, and a `run_branch` parameter left unread fails the build's warnings gate.

- `warn_on_run_branch_divergence`'s and `refuse_when_base_lacks_spec_paths`'s branch name: each
  is written to stderr through `rigger::whole_line::say`, which no unit test reads, and its words
  change only in the name `{run_branch:?}` or `{run_branch}` in place of the constant's.
- `anchor_run_branch`'s failure message, which no test reads.
- `print_run_state`'s release lines: the change only hands `RunState::release_ready` the branch it
  is handed, whose render `rigger status`'s tests read.
- `sweep_terminal_at_start`: it hands the branch to `sweep_terminal` and reads it nowhere else.
- The three docs THE PARAMETER names, which no test reads.
- A message that spelled `"rigger-run"` in a literal where it named the constant would pass the
  audit, and the warnings gate catches it only where that leaves the branch it is handed unread;
  the messages above that no test reads carry that residual.

**Corners:**

- A repository with no `rigger-run` branch and the checkout elsewhere: `run_cli` behaves as now,
  since it hands each reader `RUN_BRANCH`.
- `cmd_watch` over a project with no run branch: `run_tip_ci` answers `CiProbe::NoRunTip` as now.
- `run_tip_ci` handed `item-x` reads `CiProbe::Unknown` with a reason once `item-x` exists,
  because `gh` cannot read the temporary repository's checks, as the existing test relies on for
  `RUN_BRANCH`.
- The source-text pin `run_start_sweeps_run_under_the_lock_and_complete_before_any_worktree_add`
  (`tests/cli.rs`) still finds `sweep_terminal_at_start(` once in `run_cli`, in its order.

**OUT of scope.** The kept readers, by THE SCOPE LINE:

- `status_over` and `cmd_dash` show the current run and hand the constant to callees that already
  take a branch (`release_ready_lines`, `dash::render_export`, `dash::serve_on`).
- `close_landed_units` closes the current run's hand-landed units, judged against the branch that
  run integrates onto.
- `reap_dead_run_branch`, for the reason THE SCOPE LINE gives, and the format-string sweep's
  entries for its messages, which keep `{RUN_BRANCH}`.
- `run_cli`'s own reads of `RUN_BRANCH` and the branch `Deps.run_branch` carries.
- Where a branch other than `RUN_BRANCH` comes from (a flag, the run's spec or its log).

## Landing order

1. THE READERS NAME THE BRANCH THEY ARE HANDED: each reader's parameter lands with its callers'
   calls and the existing tests' calls, so no interim tree holds an uncalled function or a broken
   call, and every existing test passes in it.
2. ONLY THE CALLERS AND THE KEPT READERS NAME RUN_BRANCH, after 1: the audit passes once the eight
   readers no longer name the constant.

## Before launch (operator)

1. In one commit, write this text over
   `specs/156-eight-run-branch-readers-name-the-branch-they-are-handed.md` and re-pin
   `tests/spec_lint.rs`'s corpus totals.
