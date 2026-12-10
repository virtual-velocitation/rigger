# 158 - a run reads its configuration from the tree it anchors

## Goal

`run_cli` (`src/cli/run.rs`) loads the run's configuration (`load_run_config`) before it anchors
the run branch (`anchor_run_branch`), from the checkout as it stands, and reads the helpers
(`spawn_host`) and the definition pin (`fresh_run_if_requested`) after the anchor, from the tree
the anchor left checked out. A start from a checkout on another branch therefore drives
`rigger-run`'s helpers and pin with the other branch's configuration, and the scratch root it
checks, reconciles and hands the driver comes from that branch's `defaults.workdir`.

This spec changes exactly these: `run_cli` loads the configuration after the anchor block, so the
configuration is the anchored tree's; before the anchor it reads only `defaults.workdir`, from the
workflow the anchor will leave checked out, through a new `anchored_workdir`; `project_scratch_root`
takes that workdir in place of the configuration; and after the load, a start whose loaded
workdir resolves to a scratch root other than the one read before the anchor refuses.

OUT: the reads before the anchor that are not the configuration (`store_to_write_with`'s `store:`
block, `load_criteria`'s spec, `refuse_outside_a_project`'s file check), `rigger critique`,
`rigger gate`, and the further cases the Notes name OUT.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The anchor's plan (`Worktree::planned_run_branch_setup`, `RunBranchSetup`) | `crates/rigger-worktree-git/src/worktree.rs` | `anchored_workdir` takes from it the tree the anchor will leave checked out |
| `blob_at` | `crates/rigger-worktree-git/src/worktree.rs` | reads the workflow file at that tree |
| `config_store::parse_workflow`, `config_store::load_project_workflow` | `crates/rigger-config-files/src/config_store.rs` | parse the bytes read, or the working tree's file when the tree holds none that parse |
| `scratch_root_from_env`, `scratch_root_path_from_env` | `crates/rigger-worktree-git/src/worktree.rs` | the root before the anchor, as now, and the read-only root the compare resolves |
| `load_run_config` | `src/cli/run.rs` | called once, after the anchor block, unchanged |
| `temp_git_project_with_commit`, `write_scaffold`, `stopping_at_the_grounder`, `assert_stopped_at_the_grounder`, `failure_line` | `tests/common` | the new table's rows and the two re-pins |

**MECHANISMS CONSIDERED AND NOT USED.**

- Loading the whole configuration from the anchor's tree before the anchor: `config_store::load`
  reads agents, instructions and the workflow from a directory, and a tree at a ref is no
  directory, so it would need a second loader.
- `config_store::read_scratch_defaults`: it reads the working tree only.
- Moving the root check and the launch reconciliation after the anchor: each precedes the store
  and the anchor so a run whose roots disagree reclaims and anchors nothing.
- Loading twice, the working tree before the anchor and the anchored tree after: the root read
  before the anchor would be the other branch's, the case this spec exists for.

**THE PRE-READ, decided here.** `fn anchored_workdir(repo: &str, project: &Path, run_branch: &str,
base: &str) -> Result<String, Box<dyn std::error::Error>>` in `src/cli/run.rs` classifies the
anchor with its own `Worktree::planned_run_branch_setup(repo, run_branch, base)` call and takes
the tree the anchor leaves checked out: `run_branch` for `Reused`, `base` for `CreatedFromBase`,
`"HEAD"` for `CreatedFromHead`. It reads `<project relative to repo>/.rigger/workflow.yml` there
(`blob_at`, a path relative to the repository root). Bytes that are UTF-8 and parse
(`parse_workflow`) give the workflow; otherwise (no project path under `repo`, a ref that does not
resolve, an unborn `HEAD`, a file absent at that tree, or bytes that do not parse) the workflow is
`load_project_workflow(project)?`, the working tree's, whose parse error refuses. The workdir is
that workflow's `defaults.workdir`, or `""` when there is none. Its one refusal is a working-tree
workflow that does not parse, which `load_run_config` gives at the same point today, so it adds no
refusal ahead of the root check. A tree whose committed workflow does not parse while the working
tree's does (a fix not yet committed) reads the working tree's, as a start does today; the compare
is the backstop for any read that disagrees with the load.

**THE ORDER, decided here.** Where `run_cli` calls `load_run_config` now, it resolves the base
(`resolve_run_base`, moved here from the anchor block, which uses this pair) and calls
`anchored_workdir(&repo, &project, RUN_BRANCH, &base)` when `repo` is non-empty, `""` otherwise.
`project_scratch_root(repo: &str, workdir: &str)` replaces `(repo, &cfg)` and is handed it; the
host check, the root check, the store, the lock, the adoption refusal and the reconciliation keep
their order. The anchor block keeps its own `planned_run_branch_setup` call, made under the step
lock, for its refusals. After the block, for both arms and the repo-less path, `let cfg =
load_run_config(&project.to_string_lossy())?;`, then the compare, then `spawn_host` and the rest
unchanged. `cmd_critique` hands `project_scratch_root` `&cfg.workflow.defaults.workdir`.
`anchored_workdir` names no `RUN_BRANCH`: `run_cli` hands it the branch, so spec 156's naming
audit keeps its site set.

**THE COMPARE, decided here.** When `scratch` is `Some`, `run_cli` refuses unless it equals
`scratch_root_path_from_env(&repo, &cfg.workflow.defaults.workdir)`, which creates nothing. The
refusal is `run_cli`'s error in `refuse_unless_one_root`'s form, `{command}: refusing - ...`, one
line naming both roots and the remedy: commit the workflow edit or revert it. With `RIGGER_TMPDIR` set both resolve to it, so it refuses nothing. After spec 155
the conductor resolves its root from the configuration it is handed (`scratch_root_of`); this
compare keeps the root `run_cli` checked, reconciled and hands the driver that same root.

**WHAT THE OPERATOR SEES, decided here.**

- The configuration a run drives is the tree the anchor leaves checked out: `rigger-run`'s tip,
  else the base, else `HEAD`, with any uncommitted edit the checkout carries. A checkout already
  on `rigger-run` reads what it reads today.
- A configuration refusal (agents, instructions, validation, a gate requirement off `PATH`, the
  gating-verdict lint, a workflow that does not parse) now comes after the store is opened, the
  lock taken, launches reconciled and the run branch made or checked out, so a repository with no
  commit, whose anchor refuses for want of a base, reports the base. One stays before any start
  effect: the pre-read's, a working-tree workflow that does not parse when the anchored tree holds
  no copy that parses. An uncommitted edit that breaks a committed workflow that parses refuses
  after the anchor.
- A new refusal: an uncommitted `defaults.workdir` edit, at a start or a resume, that resolves to
  another scratch root than the anchored tree's.
- The scratch root checked, reconciled and handed the driver is the anchored tree's.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new production event type, config key, verb, flag, file, limit or constant.
- No interim tree carries a non-test function that no non-test code calls.
- `anchored_workdir` reads no working directory and hands no `"."`, `".rigger"` or `RIGGER_DIR`
  whole to a function (`tests/working_directory_audit.rs`); the compare writes no stderr of its
  own (`tests/stderr_whole_line_audit.rs`).

## Done when

- [ ] a test proves THE RUN READS ITS CONFIGURATION FROM THE TREE IT ANCHORS: a table in
  `tests/cli.rs`, each row a `rigger run` over `temp_git_project_with_commit`, each workflow that
  parses written through `stopping_at_the_grounder`, each `defaults.workdir` an absolute path
  under a temporary directory, and no `RIGGER_TMPDIR` unless the row sets it. Rows: (1) the
  checkout on another branch committing workdir `A`, and `rigger-run` committing workdir `B`:
  stops at the grounder (`assert_stopped_at_the_grounder`), on `rigger-run`, `B` exists and `A`
  does not; (2) the workflow untracked, naming `C`: stops at the grounder and `C` exists; (3) the
  checkout on `rigger-run` committing `B`, an uncommitted edit naming `D`: fails, its last stderr
  line the refusal naming `B` and `D`, and `D` does not exist; (4) row 3 with `RIGGER_TMPDIR` set:
  stops at the grounder; (5) a committed workflow no load parses at `HEAD` and no `rigger-run`:
  fails on the `config: parse workflow` refusal, with no `rigger-run` branch and no store; (6) the
  checkout on `rigger-run` committing a workflow no load parses, an uncommitted fix naming `B`:
  stops at the grounder. Two existing tests are re-pinned, each because a repository with no
  commit now refuses on its base before the configuration loads:
  `a_run_refuses_to_start_on_an_emit_only_gating_persona_and_starts_on_the_compliant_one` puts
  both arms on `temp_git_project_with_commit`, the emit-only arm expecting the fix message it
  expects now and the compliant arm, its workflow rewritten through `stopping_at_the_grounder`,
  stopping at the grounder in place of its `--base origin/does-not-exist` start, and its doc
  saying the refusal follows the anchor; `an_agent_id_holding_the_separator_stops_validate_and_each_run_entry`
  (`tests/review_steps_periphery.rs`) runs its `run` arm over `temp_git_project_with_commit`
  expecting the separator line as its `failure_line`, its `validate` arm unchanged. No other
  existing test is edited, and every existing test passes. This criterion OWNS `anchored_workdir`,
  `run_cli`'s order and compare, `project_scratch_root`'s parameter and its call in
  `cmd_critique`, this table and the two re-pins.

## Notes

**Accepted as read.**

- The compare's refusal words past the two roots and the remedy, which row 3 reads only for the
  roots.
- The comments above `run_cli`'s load (spec 18's seam) and above `spawn_host` (the helpers read
  after the checkout), each brought to the new order.

**Corners:**

- A project below the repository root: the pre-read reads the workflow at the project's path
  relative to the root; a project outside `repo` reads the working tree's, and the root check
  refuses it as now.
- A workflow tracked on the checkout but absent at the anchor's tree: the pre-read reads the
  working tree's; the anchor's checkout either removes the file, and the load refuses reading it,
  or refuses itself, so the compare is never reached.
- The plan read before the lock goes stale before the anchor (another start moved the branch):
  the anchor block's own plan, read under the lock, gates its refusals, and the compare catches a
  workdir the stale read got wrong.
- The repo-less path: no pre-read and no compare; the configuration loads where the anchor block
  ends, as the only read.
- An adopting start: the checkout is on `rigger-run` and nothing is anchored, so the pre-read
  reads `rigger-run` and the load reads the same checkout.
- A committed `defaults.workdir` change on `rigger-run` mid-run: read before and after the anchor
  alike, so the compare refuses nothing.

**OUT of scope.**

- What the adoption check checks, and a run tree apart from the operator's checkout: a later spec.
- `cmd_critique` and `cmd_gate` (`load_run_config`'s other caller), which anchor nothing.
- The reads before the anchor the Goal names OUT, which stay the working tree's.

## Landing order

1. THE RUN READS ITS CONFIGURATION FROM THE TREE IT ANCHORS: `anchored_workdir`, the new order,
   `project_scratch_root`'s parameter with both its calls, the compare and the two re-pins land
   together, since `run_cli`'s root and the conductor's agree only once the compare holds them to
   one, and every existing test passes in that tree.

## Before launch (operator)

1. In one commit, write this text over
   `specs/158-a-run-reads-its-configuration-from-the-tree-it-anchors.md` and re-pin
   `tests/spec_lint.rs`'s corpus totals.
