# 158 - a run refuses an anchor that would change its configuration

## Goal

`run_cli` (`src/cli/run.rs`) reads the project's `.rigger` directory from the checkout as it
stands, before the anchor: the configuration (`load_run_config`: agents, instructions and
the workflow), the store's `store:` block (`store_to_write_with`), the project id (`identity_in`)
and the workflow file's presence (`refuse_outside_a_project`). It then anchors the run branch
(`anchor_run_branch`), which reuses `rigger-run` or creates it from the base, and checks it out.
Every later read is of the tree the anchor left checked out: the helpers (`spawn_host`), the
definition pin (`fresh_run_if_requested`) and, mid-run, the conductor's `checkout_definition`. A
start from a checkout whose committed `.rigger` differs from the commit the anchor checks out
therefore drives the anchored tree with another tree's configuration, store and project id, and
pins a definition other than the one it drives.

This spec changes exactly this: before `anchor_run_branch`, a start whose anchor would check out a
commit holding a `.rigger` tree other than `HEAD`'s refuses, naming the ref and the remedy, with no
branch created and nothing checked out. Where the two trees agree, the checkout changes no
`.rigger` path, so the anchored checkout holds the bytes read before it, uncommitted and untracked
edits included.

OUT: the spec `load_criteria` reads, the files outside `.rigger` (read after the anchor, from the
anchored tree), and `rigger critique` and `rigger gate`, which anchor nothing.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The anchor's plan (`planned`, from `Worktree::planned_run_branch_setup` under the step lock) and `ensure_run_branch`'s checkout per arm | `src/cli/run.rs`, `crates/rigger-worktree-git/src/worktree.rs` | the refusal takes the plan and reads the commit its arm checks out |
| `refuse_when_base_unreachable`, `refuse_when_base_lacks_spec_paths` | `src/cli/mod.rs` | the refusal sits beside them, takes their parameters as spec 156 leaves them, and like them creates no branch |
| `ref_commit`'s fail-closed read (`rev-parse --verify --quiet`, `finish_git_query`) | `crates/rigger-worktree-git/src/worktree.rs` | its body becomes the public `object_id`, which `ref_commit` and the refusal call |
| `RIGGER_DIR` | `crates/rigger-domain/src/config.rs` | spells the tree compared, in each git object name |
| `ALLOW_LIST` | `tests/prompt_surface_sweep.rs` | one entry for the refusal's message |
| `temp_git_project_with_commit`, `write_workflow_fixture`, `stopping_at_the_grounder`, `assert_stopped_at_the_grounder`, `run_rigger` | `tests/common` | the criterion's table |

**MECHANISMS CONSIDERED AND NOT USED.**

- Loading the whole configuration from the anchored commit before the anchor, as
  `materialize_config_at_rev` (`src/cli/mod.rs`) does for `cmd_replay`: a detached worktree per
  start under a scratch root the configuration has not yet named, a reaper for it, a `Config::dir`
  the conductor's mid-run `checkout_definition` re-reads from the checkout, and a rule for the
  uncommitted `.rigger` edits git carries across the checkout, which the materialized tree lacks.
- Loading after the anchor and undoing the anchor on a configuration refusal: every configuration
  refusal then follows the store, the lock, the login registration, the adoption refusal, the
  identity migration and the launch reconciliation; the undo can fail on a checkout conflict; and
  a reused branch is read again on the retry.
- Reading `defaults.workdir` at the anchored commit before the anchor and comparing scratch roots
  after a load moved past it: two reads of one fact and a compare to hold them equal, with every
  other `.rigger` read still the other tree's.
- `uncommitted_rigger_advisory` (`src/cli/validate.rs`): it compares the working tree with
  `HEAD`; the refusal compares `HEAD` with the anchored commit, and git carries the working tree's
  edits across.
- A `RunBranchSetup` method naming the ref each arm checks out: `ensure_run_branch` would not read
  it, and the sibling `refuse_when_base_lacks_spec_paths` reads `base` for `CreatedFromBase` from
  its own match.

**THE HELPER, decided here.** `pub fn object_id(repo: &str, object: &str) -> Result<Option<String>,
Error>` in `crates/rigger-worktree-git/src/worktree.rs` is `ref_commit`'s body with `object` in
place of `format!("{r}^{{commit}}")`: `git rev-parse --verify --quiet <object>`, `Ok(Some(id))` on
exit 0, `Ok(None)` on exit 1 (git names no such object), an error naming the arguments otherwise.
`ref_commit(repo, r)` becomes `object_id(repo, &format!("{r}^{{commit}}"))`, its arguments,
answers and error text unchanged.

**THE REFUSAL, decided here.** `fn refuse_when_anchor_changes_configuration(repo: &str, run_branch:
&str, cmd: &str, base: &str, setup: RunBranchSetup) -> Res` in `src/cli/mod.rs`, beside its
siblings. The commit the anchor would check out is `refs/heads/<run_branch>` for `Reused` (the
branch the plan classified, never a tag of that name) and `base` for `CreatedFromBase`;
`CreatedFromHead` checks out `HEAD` itself, so it returns `Ok`. Past `refuse_unless_one_root` the
project is the repository's root, so the project's `.rigger` is the commit's top-level entry: the
refusal reads `object_id` of `HEAD:<RIGGER_DIR>` and of `<that commit>:<RIGGER_DIR>`, each name
built with `format!` from `RIGGER_DIR`, and returns `Ok` when the two answers are equal. `None` is
an answer: no `.rigger` tracked on either side (an untracked `.rigger`, an unborn `HEAD`) is equal,
one side only is not. A git read that fails refuses through `?`. Otherwise it returns one error,
`{cmd}:` and then: the run branch's checkout would change the project's `.rigger`, naming
`run_branch` for `Reused` and `base` for `CreatedFromBase`; no run branch was created and nothing
was checked out; check out that ref, or bring the `.rigger` change onto it (commit it there, or for
a new run branch onto the base, or pass `--base <a ref that holds it>`), then re-run. The message
is one literal spelling the directory through `RIGGER_DIR`, with one `ALLOW_LIST` prefix entry.
`run_cli` calls `refuse_when_anchor_changes_configuration(&repo, RUN_BRANCH, command, &base,
planned)?` after `refuse_when_base_lacks_spec_paths` and before `anchor_run_branch`. The refusal
names no `RUN_BRANCH`, so spec 156's naming audit keeps its site set.

**WHAT THE OPERATOR SEES, decided here.**

- A checkout on `rigger-run`, or on another branch whose committed `.rigger` equals the anchored
  commit's: unchanged. Its uncommitted and untracked `.rigger` edits are read before the anchor
  and carried across it, so the run drives them.
- A checkout whose committed `.rigger` differs from the anchored commit's (`rigger-run`'s tip, or
  the base for a new run branch), which today runs: one refusal before the anchor, naming the ref
  and the remedy. The checkout stays where it was and no branch is created. A retry reads the
  checkout afresh, so a fix committed on the operator's branch or onto the base reaches it.
- Every configuration refusal (agents, instructions, validation, a gate requirement off `PATH`,
  the gating-verdict lint, a workflow that does not parse) stays where it is today, before any
  start effect.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, flag, file, limit or constant.
- No interim tree carries a non-test function that no non-test code calls.
- The refusal hands no `"."`, `".rigger"` or `RIGGER_DIR` whole to a function
  (`tests/working_directory_audit.rs`) and writes no stderr of its own
  (`tests/stderr_whole_line_audit.rs`); spec 156's naming audit (`tests/boundary_audit.rs`) keeps
  its site set.

## Done when

- [ ] a test proves THE START REFUSES AN ANCHOR THAT WOULD CHANGE ITS CONFIGURATION: a table in
  `tests/cli.rs`, each row a `rigger run` over `temp_git_project_with_commit` with no
  `RIGGER_TMPDIR`, branches and commits made with git, and each workflow written through
  `stopping_at_the_grounder` with its `defaults.workdir` an absolute path under a temporary
  directory. Rows: (1) the checkout on a branch `X` committing workdir `A`, and `rigger-run`
  committing workdir `B`: fails, its last stderr line the refusal naming `rigger-run`, the checkout
  still on `X` and `B` absent; then `X` commits `rigger-run`'s `.rigger`, and the same start stops
  at the grounder (`assert_stopped_at_the_grounder`) with the checkout on `rigger-run` and `B`
  existing; (2) no `rigger-run`, the checkout on `X` committing `A`, a branch `Y` committing
  workdir `E`, started with `--base Y`: fails, its last stderr line the refusal naming `Y`, the
  checkout still on `X`, no `rigger-run` branch and `E` absent; then `Y` commits `X`'s `.rigger`,
  and the same start stops at the grounder with the checkout on `rigger-run` and `A` existing; (3)
  row 1's first start with `X` committing `B`, `rigger-run` also committing
  `.rigger/instructions/extra.md`: fails on the refusal naming `rigger-run`; (4) the checkout on
  `X` with its `.rigger` untracked, naming `C`, and `rigger-run` committing `B`: fails on the
  refusal naming `rigger-run`; (5) no `rigger-run`, `X` and `Y` committing the same `.rigger`
  naming `C`, `Y` also committing a file outside `.rigger`, and `X`'s workflow carrying an
  uncommitted edit naming `D`, started with `--base Y`: stops at the grounder with the checkout on
  `rigger-run`, `Y`'s file present, the working tree's workflow still naming `D`, `D` existing and
  `C` absent; (6) the checkout on `rigger-run` committing `B`, with an uncommitted edit naming `D`:
  stops at the grounder, `D` existing. No other existing test is edited, and every existing test
  passes. This criterion OWNS `object_id` and `ref_commit`'s call of it, the refusal and its call
  in `run_cli`, its `ALLOW_LIST` entry, and this table.

## Notes

**Accepted as read.**

- The refusal's words past the ref it names, which the rows read only for the ref.
- `ref_commit`'s answers, unchanged, which its callers' existing tests read.
- The arm where neither side tracks `.rigger`, which every existing run test over an untracked
  `.rigger` takes, and a failed git read, which no row can make git give.
- `refs/heads/<run_branch>` in place of the bare branch name, which differs only when a tag
  shares the branch's name, which no row makes.

**Corners:**

- An unborn `HEAD`: with `CreatedFromBase`, `HEAD`'s answer is `None`, so a base that tracks
  `.rigger` refuses and one that does not proceeds as today; with `CreatedFromHead`,
  `refuse_when_base_unreachable` refuses first.
- A detached `HEAD` is compared as the commit it names.
- The plan is the anchor block's own, read under the step lock, so no other start moves the run
  branch between the compare and the checkout.
- The repo-less path and an adopting start anchor nothing, so nothing is compared.
- A start refused here has opened the store, taken the lock, registered for login, migrated the
  identity and reconciled open launches (reaping what runs under them), as a base refusal has
  today; today the same start runs all of these and then anchors.
- The compare is of the whole `.rigger` tree, so a difference in a path no read before the anchor
  touches (a gate script, a file no configuration names) refuses too.
- Paths under `.rigger` that git ignores (the stores) are in neither tree, so they never refuse.
- Files outside `.rigger` that differ (the helpers under `HELPER_AGENTS_DIR`, the source): the
  checkout switches them and they are read after the anchor, as today.
- A unit that lands a `.rigger` edit moves `rigger-run` with the checkout on it, so the relaunch
  compares equal.

**OUT of scope.**

- The spec `load_criteria` reads before the anchor.
- `rigger critique` and `rigger gate`, which anchor nothing.
- A run tree apart from the operator's checkout, and what the adoption check checks.

## Landing order

1. THE START REFUSES AN ANCHOR THAT WOULD CHANGE ITS CONFIGURATION, after spec 156, whose
   `run_branch` parameter the refusal takes beside its siblings: `object_id`, `ref_commit`'s call
   of it, the refusal, its call in `run_cli`, the `ALLOW_LIST` entry and the table land together.

## Before launch (operator)

1. In one commit, replace `specs/158-a-run-reads-its-configuration-from-the-tree-it-anchors.md`
   with this spec at `specs/158-a-run-refuses-an-anchor-that-would-change-its-configuration.md`
   and re-pin `tests/spec_lint.rs`'s corpus totals.
