# 167 - a run reads its configuration from its item's tree

## Goal

After spec 164 a run drives its spec's item in the item's own tree, but `run_cli` (`src/cli/run.rs`)
still loads the configuration from the main checkout (the desk) before the anchor, and its
definition pin hashes the desk's files. So a definition edit a unit lands on the item never reaches
the configuration that drives it; a reused item cut from an older base runs the desk's workflow over
its own scripts; and an uncommitted desk edit drives the run while no commit records it.

This spec makes exactly these true, and nothing else:

1. Each test that writes a definition into a repository's main checkout and then starts `rigger run`
   there commits it before that start, at the main checkout or, for a test THE FIXTURE MIGRATION
   leaves to C2, where C2 decides, save one all of whose starts refuse at or before the base
   refusals of spec 164's THE START step (5); no outcome moves but those C2 re-pins.
2. A start in a repository loads its configuration from the item's tree once the anchor has made or
   reused it, and these readers after the anchor take it: the spawn host's `defaults`, the grounder,
   the dashboard switch, `conductor::run_serving`, the pin and a landing's re-pin; the two start
   sweeps spare the dirty unit trees of the stages the desk's workflow or the tree's workflow
   declares. The start's critic and ceiling (as `rigger critique` reads them), the docs overlay and
   the code store's extractors keep the desk's, as spec 164 has them.
3. A start in a repository whose item's workflow does not load, or holds a `defaults.workdir` other
   than the desk's, compared as text, refuses, naming the item's tree and a commit onto the item
   that ends the refusal.

OUT: the refusal of an uncommitted desk definition edit, and its re-pin of C2's rows (4) to (6)
(spec 171); `rigger status`, the dashboard, `rigger watch` and the release-ready lines (spec 168);
the spec as the item's first commit (spec 170); `rigger gate` by hand (`cmd_gate`,
`src/cli/gate_verb.rs`) and `rigger critique` (`cmd_critique`), which read the desk as the
operator's session does; `rigger prime`, which reads the desk, so a spawn's prime line names the
desk's instruction layer while its prompt carries the item's; the docs overlay
(`declared_specs_location`, `src/cli/mod.rs:5533`) and the code store's declared extractors
(`run_code_store`, `run.rs:1189`; `ProjectExtractor::of` reads them from the workflow file at the
code store's root, `crates/rigger-grounder/src/facts.rs:95` and `:124`), which stay desk reads as
spec 164 keeps them.

## Design

**RELIES ON.**

| Spec | What spec 167 relies on | What spec 167 changes in it |
|---|---|---|
| 148 | a relaunch's output is in `.rigger/driver.out` (`DRIVER_OUTPUT_FILE`, `src/cli/relaunch.rs`), which `rigger status` (`stopped_relaunch_line`) and `rigger watch` name; a relaunch refused after the step lock empties its kept record, since `KeptRecord` (`src/cli/run.rs`) is emptied however the driver ends short of a death | nothing |
| 158 | `refuse_when_anchor_changes_configuration` (`src/cli/mod.rs`) as spec 164 leaves it: for `CreatedFromBase` alone, `HEAD:.rigger` against the base's by `object_id` | C2 deletes it, its call and its `ALLOW_LIST` entry |
| 160 | a child with no unit tree works in the run's checkout (`SpawnOpts::working_dir`) | nothing |
| 164 | THE START: (5) the plan and the base refusals, (6) `anchor_run_branch` making or reusing the item and its tree, after which `deps.repo` is the tree, (7) `spawn_host(defaults, desk, tree)`, which hands `declared_specs_location` the desk; `resolved_helpers(deps.repo)` reads the tree's helper copies; a reused item takes no base; its UNTIL paragraph hands this spec the configuration; WHAT STAYS AT THE DESK keeps `reclaim_orphans_at_start` on the desk's repository and scratch root, the docs overlay and the code store; `sweep_terminal_at_start` and `reclaim_orphans_at_start` are handed the desk's load's workflow (`&cfg.workflow`, `run.rs:1132`, `:1157`) | C2 ends that UNTIL clause and hands the two sweeps both loads' declared stages |
| 165 | `refuse_a_base_naming_an_item` in (5), before the plan; a start with no spec drives `rigger/item/-no-spec` | nothing |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `load_run_config(dir)` (`config_store::load` and `lint_gating_verdict_lines`) | `src/cli/run.rs` | both loads |
| `project_scratch_root(repo, cfg)` (`scratch_root_from_env` over `workflow.defaults.workdir`, a `String` an absent key leaves empty, `crates/rigger-domain/src/config.rs`) | `run.rs` | the scratch root, resolved from the desk's load alone; its input `defaults.workdir`, read as text from both loads, is THE KEY's two values |
| `RunStartCritique` (`workflow` read by `critic_of`, `project` by `definition_hash`), `fresh_run_if_requested`, `enforce_definition_pin` | `run.rs` | the pin's project |
| `checkout_definition` (`definition_hash(&self.cfg.dir, &resolved_helpers(deps.repo))`), called by `moving_the_run_branch` | `crates/rigger-conductor/src/conductor.rs` | the re-pin, through the tree's `cfg` |
| `declared_unit_branches(workflow)` (`run.rs:1340`), read by `sweep_terminal_at_start` and `reclaim_orphans_at_start` | `run.rs` | takes both loads' workflows and returns the union of their stages' unit branches (C2) |
| `git_ok_with_identity`, `temp_git_project_with_commit` | `tests/common/fixtures/git.rs` | `commit_definitions` |

**CONSIDERED AND NOT USED.** Keeping 158's compare: a run drives its item's configuration, not the
one read before the anchor, and the compare refuses committed `.rigger` differences no run reads
(gates, the seat). A compare of the `store:` block: `store_selection_in` (`src/cli/mod.rs`) reads
the desk's `.rigger` (`config_rigger_dir`) from any tree, and `.rigger/project.id` is read at the
store's root, so a tree's copies are read by nothing. A pre-lock read of `defaults.workdir` alone:
the desk's load also gives the critic. Comparing the roots `project_scratch_root` resolves from each
workflow: a second call of the one resolver, where the text compare refuses every value that could
move the root. The fixtures' `commit_tree`: it stages every path, moving a test's other files.

**THE FIXTURE MIGRATION, decided here.** `commit_definitions(root)` (new,
`tests/common/fixtures/git.rs`) stages with `git add -f -A --` each of `.rigger/workflow.yml`,
`.rigger/agents` and `.rigger/instructions` that exists under `root` or that the index tracks (`git
ls-files` lists), so a deleted definition's removal is staged as an added one is, and, when `git
diff --cached --quiet` over them reports a change, commits them alone (`git commit -- <paths>`,
through `git_ok_with_identity`), the pathspec holding only the paths that, after staging, `git
ls-files` lists or `HEAD` holds; a second call commits nothing. It stages no `.claude` path: a copy
`rigger setup` writes holds the embedded text a tree with no copy resolves to (`resolved_helpers`),
and spec 164's helper rows commit their own. A test that writes one of those paths into a
repository's main checkout calls it immediately before each `rigger run` that follows a write and
before any ref or commit id it takes after that write; one that took, before the write, a ref or
commit id its start's base resolves to (named by `--base` or `RIGGER_BASE`, or the default
`origin/main`) takes it again after the call, so every base its starts resolve carries its
definitions. Its assertions are unchanged. A test all of whose starts refuse at or before the base
refusals of spec 164's step (5) (its arguments, the desk's load, the step lock, spec 165's name
refusals, a base refusal) takes no call, since none reaches the anchor or C2's load, and an unborn
repository stays unborn. A test whose assertion moves under the commit (a commit count, a status it
reads) is left out to C2, which commits and re-pins it, naming it; so is spec 158's table, and so is
a test whose later start reuses an item after a desk definition write, which C2 commits onto the
item in its tree. On the spec 164 binary nothing moves: the desk's files load as before, a
`CreatedFromHead` item holds the definitions, and 158's compare reads one `.rigger` on both sides.

**THE CONFIGURATION, decided here.** The desk's `load_run_config(project)` stays before the lock and
serves the scratch root, the store's resolution, the critic and, beside the tree's load, the two
start sweeps; a desk that fails to load refuses first, as now.
`refuse_when_anchor_changes_configuration` and its call go; `object_id` keeps `ref_commit`'s call.
After (6), `run_cli`:

1. Loads `load_run_config(tree)` once, `tree` the item's tree; its failure refuses with `{cmd}: the
   item {item}'s configuration in {tree} does not load: {e}`, then `commit the fix onto {item} in
   {tree} and relaunch, with --rebase-definition if the run was already started`. The item and tree
   stay.
2. THE KEY: `workflow.defaults.workdir` of the desk's load and of the tree's, compared byte for byte
   before the critique and the pin; `project_scratch_root` stays the one resolver, called once, on
   the desk's, as now. Two values that differ refuse with `{cmd}: the item {item}'s defaults.workdir
   is "{b}" and the main checkout's is "{a}", whose scratch root holds {tree}; commit the main
   checkout's defaults.workdir onto {item} in {tree} and relaunch, with --rebase-definition if the
   run was already started`, an absent value reading `""`. The item and tree stay. That remedy
   converges: the next start reads {a} on both sides and passes, and its one root, the desk's, still
   holds {tree}. Two values that resolve one root (any two under `RIGGER_TMPDIR`, a blank and an
   empty one, two spellings of one path) refuse too, and the same remedy converges. Committing {b}
   at the main checkout instead moves the desk's root to the one {b} resolves, where spec 164's
   `ensure_item` refuses in (6) an item checked out at {tree}, outside that root
   (`registration_on`), so the refusal names no such remedy.
3. The binding: after step 1 `run_cli` rebinds `cfg` to the tree's load and keeps the desk's load
   under one other name, read only by the scratch root, the store's resolution,
   `RunStartCritique.workflow` and the sweeps' slice; every other reader takes `cfg` by its one
   name. So these later readers take the tree's configuration: `spawn_host` (its `defaults`,
   `:1102`), `select_grounder` (`:1184`), `start_run_dashboard` (`dash_enabled`, `:1214`) and
   `conductor::run_serving` (`:1260`). Rows (3) and (7) and the landing test
   (`a_run_that_lands_its_own_definition_edit_relaunches_without_drift`) prove that binding, so the
   dashboard switch and the spawn host's `defaults` owe no row of their own. A start with no
   repository makes no tree load: `cfg` stays the desk's load, which every reader, the pin
   (`RunStartCritique.project` the project) and the sweeps' slice (the desk's workflow alone) keep,
   as now. In a repository `RunStartCritique.project` is the tree, so a minted `RunStarted` records
   the tree's `definition_hash` and a relaunch checks its pin against it; `cfg.dir` is the tree, so
   `checkout_definition` re-pins a landing against the item's files. `RunStartCritique.workflow`
   stays the desk's, so the start's critic and ceiling keep the desk's, as `rigger critique` reads
   them. `declared_unit_branches` takes `&[&config::Workflow]` and returns the union of their
   stages' unit branches; `sweep_terminal_at_start` and `reclaim_orphans_at_start` take that slice
   in place of one workflow, and `run_cli` hands both the desk's load's workflow and the tree's, so
   a dirty unit tree of a stage one of them declares is spared: sparing more keeps a tree.
   `reclaim_orphans_at_start` hands that union to `reap_dead_run_branch` (`:1418`) too, which keeps
   unsaid a dead run's branch of such a stage. Row (9)'s fixture holds two dirty unit trees under
   the scratch root, one of a stage only the item's workflow declares and one of a stage only the
   main checkout's declares, and the `--fresh` start keeps both and their uncommitted files: sweeps
   handed one workflow, or a `declared_unit_branches` reading one element of its slice, discard one
   of the two. The tree's load runs before both sweeps: step 1 runs after (6) (`anchor_run_branch`,
   `run.rs:1094`) and before (7)'s `spawn_host`, and the sweeps run after both (`:1132`, `:1157`),
   an order spec 164 keeps.

**THE DOCS, decided here.** C2: the drift message (`enforce_definition_pin`, `run.rs`), the
`--rebase-definition` help (`src/main.rs`), the model-not-found remedy
(`crates/rigger-domain/src/agent.rs`) with its pins in `tests/claude_code_stream_periphery.rs` and
the test `MODEL` text of `crates/rigger-store-sqlite/src/run_store.rs`, the coverage-gap remedy of
`check_coverage_or_flag` (`crates/rigger-conductor/src/conductor.rs`) with its doc and its pin in
`crates/rigger-conductor/src/conductor/tests.rs`, `docs/handbook/authoring-agents.md` (the model
paragraph and "The definition pin."), `docs/architecture.md` section 3.1,
`SCAFFOLD_INSTRUCTIONS_README` (`setup.rs`) with this repository's committed
`.rigger/instructions/README.md`, and `cmd_instructions`' doc (`src/cli/validate.rs`) say a run
reads its definition from its item's tree, an edit reaches it once committed onto the item there,
and a live run takes it with `--rebase-definition`; `rigger instructions` prints the main checkout's
layer. C2 also: `print_orientation` (`setup.rs`), the README quick start and step 4 of the
new-project checklist in `docs/handbook/authoring-loops.md` say to commit what `rigger setup` writes
under `.rigger/`, then push it to the base a start resolves (`origin/main` by default) or start with
`--base` naming that commit. `reclaim_orphan_scratch`'s doc (`src/cli/mod.rs:4163`) and
`declared_unit_branches`' doc (`run.rs:1337`) say the declared set is the union of the main
checkout's and the item's workflows' stages, as do `sweep_terminal`'s doc
(`crates/rigger-worktree-git/src/worktree.rs:2619`) and `reap_dead_run_branch`'s
(`src/cli/mod.rs:4317`); `RunStartCritique.project`'s doc (`run.rs:1628`) names the item's tree,
whose definition the run drives and pins. `skills/rigger-resume-a-run/SKILL.md` stays, saying a
refusal names its own remedy; `docs/handbook/tools-and-context.md`'s helper paragraph is spec 164's.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- New names: those the two criteria OWN. No new event type, config key, verb or flag.
- No interim tree carries a non-test function no non-test code calls.
- An operator line a criterion adds, rewrites or removes that `tests/prompt_surface_sweep.rs`
  qualifies takes its `ALLOW_LIST` change in that criterion.

## Done when

- [ ] a test proves THE FIXTURES COMMIT THEIR DEFINITIONS AND NOTHING MOVES. A `commit_definitions`
  table in `tests/cli.rs` over `temp_git_project_with_commit`: a workflow, an agent and an
  instruction, with `.rigger/agents/` listed in `.git/info/exclude`, are committed, an untracked
  `notes.txt` is left untracked; a path the test staged before the call stays staged and
  uncommitted; a committed workflow deleted from the tree is committed as deleted; a second call
  makes no commit; a root holding none of the paths makes no commit. Every test THE FIXTURE
  MIGRATION names calls it as decided there, its assertions unchanged, and every existing test
  passes on this tree. This criterion OWNS `commit_definitions`, its calls and its table; the tests
  left out are criterion 2's, NOT this one's.
- [ ] a test proves A START DRIVES ITS ITEM'S CONFIGURATION. In `tests/cli.rs`,
  `a_start_drives_its_items_configuration_and_keeps_one_scratch_root` (spec 158's table, as spec 164
  re-pins it, renamed) runs each workflow (but `X`'s in row (7)) through `stopping_at_the_grounder`
  with an absolute `defaults.workdir` (but `X`'s in row (8)), the desk on `X`: (1) `X` committing
  workdir `A` and the item committing `B` refuses on THE KEY naming both values and the item's tree,
  which stays; then the tree commits `A` and the same start stops at the grounder with `A` existing;
  (2) no item, `X` committing `A`, `Y` committing `E`, `--base Y`: refuses on THE KEY, the item made
  from `Y`; then the tree commits `A` and the start stops at the grounder; (3) `X` and the item
  committing `B`, the item also committing `.rigger/instructions/extra.md`: stops at the grounder,
  its `RunStarted` recording the hash `definition_hash` gives the item's tree, which folds
  `extra.md`; (4) the desk's `.rigger` untracked naming `C` against an item committing `B`, (5) `X`
  and `Y` committing `C` with `X`'s workflow edited to `D`, `--base Y`, and (6) a reused item and
  `X` committing `B` with the desk's edit naming `D`: each refuses on THE KEY, (5)'s item made from
  `Y`; (7) `X` committing the workflow with the `nop` grounder and `Y` committing it through
  `stopping_at_the_grounder`, one workdir on both, `--base Y`: the start stops at the grounder,
  which only the item's workflow names; (8) `X` committing no `defaults.workdir` and the item
  committing `A`: refuses on THE KEY, naming the main checkout's value `""`; (9) the item committing
  a stage `S` the desk's workflow does not declare and `X` committing a stage `R` the item's does
  not, with a dirty unit tree of each that a halted run left under the scratch root: the next
  `--fresh` start stops at the grounder with both trees and their uncommitted files kept. A row
  whose item commits a workflow that does not parse refuses naming the tree, the remedy and the
  loader's error, and the tree stays. The callers of `edit_worker_prompt` and `a_pinned_run_changed`
  but `a_run_halts_on_a_helper_copy_changed_mid_run` (whose helper-copy steps spec 164 commits on
  the item in its tree), and
  `every_ending_of_a_run_reclaims_its_run_scratch_and_a_run_awaiting_review_keeps_it`'s
  `a_pinned_run_then_a_prompt_edit`, commit their edit onto the item in its tree, outcomes
  unchanged; `a_run_that_lands_its_own_definition_edit_relaunches_without_drift`'s unit edits
  `.rigger/agents/worker.md` again, its landing re-pins, and its last edit, committed onto the item
  in its tree, halts on drift. The pins of the rewritten lines follow them. This criterion OWNS the
  tree's load and its refusal, THE KEY, the readers' configuration, the sweeps' union of declared
  stages, the pin's project, the deletion of `refuse_when_anchor_changes_configuration` with its
  call and `ALLOW_LIST` entry, the C2 docs and their `ALLOW_LIST` entries, the tests C1 left out,
  and these rows, rows (4) to (6) until spec 171 re-pins them on its landing.

## Notes

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| the tests calling `write_workflow_fixture` (`tests/common/cli.rs`, 107 callers), `stopping_at_the_grounder` or `rigger init`/`rigger setup` in a repository before `rigger run`, spec 156's to 166's and 169's binary-start rows among them | start over uncommitted definitions | commit them first (C1), outcomes unchanged, or are left out to C2 |
| `the_start_refuses_an_anchor_that_would_change_its_configuration` (158, as 164 re-pins it) | rows 1, 3, 4 and 6 drive the desk's workflow; row 2 refuses naming `Y` | C2's rows (spec 171 re-pins (4) to (6) when it lands) |
| `run_halts_on_definition_drift_and_rebase_definition_continues` and the other tests calling `edit_worker_prompt`, `a_pinned_run_changed` or `a_pinned_run_whose_definition_drifted`; `every_ending_of_a_run_reclaims_its_run_scratch_and_a_run_awaiting_review_keeps_it`'s `a_pinned_run_then_a_prompt_edit` (`tests/cli.rs`) | edit the desk | commit on the item in its tree (C2) |
| `a_run_that_lands_its_own_definition_edit_relaunches_without_drift` | as 164 leaves it, its unit edits the helper copy `lookup.md` | its unit also edits `.rigger/agents/worker.md`, which the landing re-pins (C2) |
| the model-not-found pin (`tests/claude_code_stream_periphery.rs`), `run_store.rs`'s `MODEL` text, the coverage-gap remedy's pin (`crates/rigger-conductor/src/conductor/tests.rs`) | the old remedy | the rewritten one (C2) |
| `the_scaffolded_instructions_readme_names_every_built_in_and_the_override_rules` (`setup.rs`); `setup_output_names_the_run_driver_and_dashboard_url` (`tests/cli.rs`) | the README and its committed copy; the orientation, by `contains` | unchanged: the README's rules stay and C2 edits both copies; the orientation's checks hold beside C2's added line |
| `a_run_halts_on_a_helper_copy_changed_mid_run`, `a_run_reads_its_helpers_from_the_run_branch_it_checks_out`, `every_launch_of_a_run_defines_the_helpers_from_the_items_copies` (as 164 names and re-pins them); the `run_store.rs` drift tests, the `definition_hash` and `load_instructions` tests, the `cmd_gate` and `rigger critique` tests | | unchanged |
| the tests calling `sweep_terminal_at_start` or `reclaim_orphans_at_start` with a workflow (`run.rs`); `reclaim_orphan_scratch_spares_only_a_declared_dirty_worktree` (`src/cli/mod.rs`) | one workflow's declared stages | the first hand `&[&workflow]`; outcomes unchanged (C2) |
| `run_missing_files_refusal_recovery_anchors_on_the_corrected_base` (`tests/cli.rs`) | cuts `wrong` and `right` from a commit taken after its workflow write | takes that commit after the call, so both bases carry the definitions; outcomes unchanged (C1) |
| `a_run_start_beside_a_held_step_lock_refuses_before_it_reconciles_or_anchors`, `a_run_start_closes_every_open_launch_interrupted_and_reaps_its_dir_under_the_scratch_root` and the other callers of `an_unborn_run_project` and `assert_no_reachable_base_is_refused` (`tests/cli.rs`, the first pinning its whole output, the second its stderr's line count); `an_agent_id_holding_the_separator_stops_validate_and_each_run_entry` (`tests/review_steps_periphery.rs`, its whole stderr); `every_spec_taking_verb_refuses_a_second_spec_and_an_unknown_flag_through_the_one_rule` (`tests/spec_critique_periphery.rs`, its whole stderr) | an unborn repository refused at the step lock or at `refuse_when_base_unreachable` (`src/cli/run.rs`); a commit-less one refused at the desk's load; arguments refused at parsing | unchanged, no call (C1): each refuses at or before the base refusals of (5), so its output is what it pins and its repository stays as made |
| `a_run_that_fails_leaves_with_its_error_and_no_interval_to_wait_out` (its empty stdout); `a_live_runs_launch_is_left_alone_beside_it_and_reconciled_by_the_next_start_once_it_dies` (its second start's whole output, the busy refusal) (`tests/cli.rs`) | | commit as C1 decides; outputs unchanged: C2 adds only refusals after the anchor, none reached on these fixtures |
| `tests/prompt_surface_sweep.rs`'s `ALLOW_LIST` | 158's refusal; the coverage-gap remedy | its entry goes and the new lines' come (C2) |

**Corners.**

- Cold start: a project whose definitions were never committed makes its item from a base without
  them and refuses at the tree's load, and step 1's remedy, the definitions committed onto {item}
  in {tree}, ends it, where a push or a later `--base` alone does not, since the next start reuses
  the item and spec 164 hands a reused item no base.
- Existing data: a run started before this spec pinned the desk's files; After landing decides it.
- A reused tree's own uncommitted definition edit (an operator's, or spec 160's child with no unit
  tree) is the tree's working file: the start loads and pins it, and a mid-run edit there halts as
  drift.
- A desk definition the item lacks, committed or not, reaches a run of that item only once
  committed onto it, as spec 164 decides.
- A unit that lands a `defaults.workdir` change, or a workflow the driving binary refuses, on its
  item makes the next start refuse on THE KEY or at the tree's load, whose remedy reverts it on the
  item: an item's scratch root cannot move while its tree lives under the desk's, so such a change
  reaches the project through the desk once the item is done.
- A tree load refused by a gate's `requires` absent from `PATH` (`Config::validate`,
  `crates/rigger-config-files/src/config_store.rs:90`) names the executable in its error, and
  installing it ends the refusal as committing the requirement's removal onto {item} does.
- A reused item whose workflow names a grounder the binary refuses stops in `grounder_for`'s words
  (`crates/rigger-grounder/src/grounder/mod.rs:140`), which name the key and not the tree, and the
  fix committed onto {item} in {tree} ends it; those lines stay as they are, since
  `assert_stopped_at_the_grounder` (`tests/common/cli.rs:2765`) pins the unknown-grounder line's
  start.
- A relaunch by adoption (`rigger status`, `rigger prime`, `rigger release`, the login entry)
  refused at the tree's load or on THE KEY empties its kept record and leaves its refusal in
  `.rigger/driver.out`, which `rigger status` and `rigger watch` name (spec 148); the operator
  commits the remedy and relaunches by hand.
- Concurrent: an adoption that relaunches while the operator commits in the item's tree halts as a
  git step or on drift, and a relaunch with `--rebase-definition` recovers it.
- Crash: a start that dies after (6) leaves the item and tree, which the next start reuses and
  judges afresh.

## Landing order

C1, then C2, after specs 163, 164 and 165. After C1 alone nothing moves. After C2 an uncommitted
desk definition does not reach the run, and nothing refuses it until spec 171 lands.

## Before launch (operator)

1. Specs 163, 164 and 165 are landed and installed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned, and push.

## After landing (operator)

1. `git pull --ff-only`, `cargo install`, then `rigger setup`, and commit or delete what it wrote
   under `.rigger/`.
2. A live run whose item's files differ from the desk's halts on drift at its next relaunch;
   relaunch it with `--rebase-definition`.
