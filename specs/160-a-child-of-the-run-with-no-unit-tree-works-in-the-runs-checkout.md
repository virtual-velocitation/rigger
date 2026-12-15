# 160 - a child of the run with no unit tree works in the run's checkout

## Goal

`SpawnOpts.dir` (`crates/rigger-domain/src/agent.rs`) carries two meanings: whether a spawn has a
unit tree (empty = none), and the directory its session works in. Every child of a run whose `dir`
is empty works in the driver process's own directory, since `session_dir("")` answers `"."`
(`crates/rigger-process/src/subprocess.rs`):

1. an unisolated stage's spawn and an `isolation: none` re-planner: `Driver::launch_as`
   (`crates/rigger-driver/src/driver/claude_code.rs`) starts the session through
   `self.host.tree_in(&opts.dir, ..)` (`SessionHost::tree_in`, `crates/rigger-driver/src/claude_auth.rs`)
   and roots the session's write guard at `write_roots(&opts.dir, ..)`;
2. the inline gate of a stage with no unit tree: `run_gates_at` (`conductor/gates.rs`) hands
   `run_gate_with_taxonomy` the stage's empty `dir`, and `ExecRunner::run`
   (`crates/rigger-gates-shell/src/gate.rs`) runs the command at `session_dir(dir)`.

Today that directory is the run's checkout, `deps.repo`, since `run_cli` (`src/cli/run.rs`)
refuses to start elsewhere (`refuse_unless_one_root`). A run whose `deps.repo` names another tree
(the item-start spec of this series) would still start these children in the process's directory.
This spec changes exactly these, and every run today starts each child where it starts now:

1. `SpawnOpts` gains `checkout`, the run's checkout, set once by `RunCtx::spawn_opts`, the base
   every conductor spawn site spreads; `SpawnOpts::working_dir` answers `dir` when it is not empty,
   else `checkout`.
2. The hosts start the session in `opts.working_dir()` and root `write_roots` on it.
3. `run_gates_at` hands the runner `deps.repo` where the stage's `dir` is empty, at the one call
   that starts the gate.

OUT: the session host's own reads (`logged_in`, `auth_method`, version and model reads,
`Driver::probe(root)`), which are not children of a run; `rigger canary`, whose spawns start at the
process's directory as now; `gate_once` and the gate channel, which run at the asking tree's top;
`GateStart`, `input_digest` and `GateInputs::resolve`, which keep the stage's empty `dir`; the
item-start spec, which hands `deps.repo` an item tree.

## Design

**RELIES ON, as of specs 155 to 159.**

| Spec | What this spec uses |
|---|---|
| 157 | `run_deferred_gates` hands the runner `deps.repo`, the precedent C2 follows |
| 159 | `re_plan` spawns in a review tree or, for an `isolation: none` planner, an empty `dir` |

**EXISTING MECHANISMS JOINED.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| `session_dir` | `crates/rigger-process/src/subprocess.rs` | unchanged; now read over `working_dir()` |
| `SessionHost::tree_in`, `write_roots` | `claude_auth.rs`, `claude_code.rs` | handed `opts.working_dir()` in place of `opts.dir` |
| `RunCtx::spawn_host`, `SpawnOpts::new` | `conductor.rs`, `agent.rs` | wrapped once, by `RunCtx::spawn_opts` |
| `stage_worktree`, `assert_isolated_cwd` | `conductor.rs` | unchanged; they decide `dir` |
| `run_gate_with_taxonomy` | `conductor.rs` | handed `deps.repo` for an empty `dir` |
| the working-directory audit | `tests/working_directory_audit.rs`, `tests/common/source_audit.rs` | gains one shape |

**CONSIDERED AND NOT USED.** A host or runner constructed with a root, or a `chdir`: a second
home for a per-call fact, or global state two runs would share. A second directory field every
builder sets beside `dir`: a builder that forgets it starts its session at `"."`. Resolving
`GateInputs` from `deps.repo`: from `""` it already answers the shared cache, no gate scratch and
no fence, as it would for `deps.repo`. Recording the working directory in `SpawnLaunched`: no
reader needs it.

**THE FIELD, decided here.** `SpawnOpts.checkout: String`, after `dir`, which `SpawnOpts::new`
leaves empty. `SpawnOpts::working_dir(&self) -> &str` answers `dir` when it is not empty, else
`checkout`; it is `checkout`'s one reader. `RunCtx::spawn_opts(&self) -> SpawnOpts` (`conductor.rs`,
beside `spawn_host`) answers `SpawnOpts { checkout: self.deps.repo.clone(),
..SpawnOpts::new(self.spawn_host()) }`. The five sites that spread `SpawnOpts::new(self.spawn_host())`
spread it instead and set `dir` exactly as now: `run_single_stage`, `run_speculation`,
`spawn_conflict_resolution_implementer` (`conductor.rs`), `re_plan` (`conductor/planning.rs`) and
`reviewer_spawn_opts` (`conductor/review.rs`); `spawn_sdet_author`, `resume_missed` and
`continue_prior_session` carry `checkout` through `..opts` or in place. A repo-less run's
`deps.repo` is empty, so a child with no tree answers `""`, which `session_dir` reads as `"."`.
Every other builder sets `dir` alone and is unchanged, since `working_dir` answers its `dir`, or
`""` for an empty one: `canary_opts`, every test fixture, and `cmd_critique`'s pass, whose `dir`
is its root and which refuses unless the process's directory is that root, so it needs no
checkout.

`dir` keeps its meaning and value at every reader: `spawn_scratch_root` (`replay.rs`),
`SpawnLaunched.dir` and `reconcile_open_launches`, `spawn_request`'s `SpawnRequest.dir`,
`install_spawn_hooks` (read only for a `TreeDuty`, which implies a unit tree), `recorded_session`,
`record_session`, `reviewer_carries_build_cache` and the isolation checks.

**THE HOSTS, decided here.** The three reads call the method: `write_roots(opts.working_dir(), ..)`
(`claude_code.rs:364`) and `self.host.tree_in(opts.working_dir(), ..)` (`:409`) in
`Driver::launch_as`, which `launch`, the fallback and the relaunch reach, and
`self.host.tree_in(opts.working_dir(), ..)` in `Driver::run_to_exit` (`cli.rs:81`).
`SpawnLaunched.dir` (`:398`) and `install_spawn_hooks` (`:2319`) keep `opts.dir`. The cli host,
built in production only by `cmd_canary`, reads the method too, so both hosts follow one rule.

**THE AUDIT, decided here.** `tests/working_directory_audit.rs` gains a third shape, A RUN SPAWN
BUILT PAST ITS HELPER: the tokens `SpawnOpts`, `::`, `new`, `(` in the production code of
`crates/rigger-conductor/src/conductor.rs` or a file under `crates/rigger-conductor/src/conductor/`,
anywhere but inside `RunCtx::spawn_opts`. Its scope is the module `RunCtx` lives in, since
`canary_opts` and `cmd_critique` build no child of a run. The suite's `scan_tree` already drops
test-only files (`conductor/tests.rs`) and its `scan_file` the `#[cfg(test)]` ranges; the module
doc names the shape. A literal that spreads no `SpawnOpts` must name `checkout`, since the struct
has no `Default`.

**THE GATE, decided here.** In `run_gates_at`, the call
`run_gate_with_taxonomy(self.deps.gates, &self.taxonomy, &g, dir, &inputs)` hands
`self.deps.repo` when `dir` is empty and `dir` otherwise. `GateInputs::resolve`, `GateStart::read`,
`start.refusal` and the digest keep the stage's `dir`: `head_sha_of("")` is empty, so the digest is
empty, the verdict addresses no commit, and such a gate always runs, as now.
`run_regenerate_command` (always a unit tree), `run_deferred_gates` (already `deps.repo`) and
`gate_once` (refuses an empty `dir`) are unchanged.

**THE DOCS, decided here.** C1 rewrites each doc, comment and message that calls `dir` the
session's directory or says an empty `dir` runs in the current, driver's or project directory; at
HEAD: `agent.rs` (`dir`, `isolation`), `config.rs` (`AgentDef::isolated`), `progress.rs`
(`SpawnLaunched.dir`), `conductor.rs` (`assert_isolated_cwd`'s doc and message,
`run_single_stage`'s isolation comment, `recorded_session`), `planning.rs` (`re_plan`'s doc and
comment), `claude_code.rs` (the relaunch doc), `docs/architecture.md` (`SpawnOpts`),
`conductor/tests.rs` (the Stub's `dirs_by_agent` and three test comments) and `replay.rs` (one test
comment). C2 rewrites the `Runner` doc in `gate.rs` (`"" = current dir`).

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- One new field (`SpawnOpts.checkout`), one method (`SpawnOpts::working_dir`) and one helper
  (`RunCtx::spawn_opts`); no new type, event, config key, verb, flag or file.
- No interim tree carries a non-test function that no non-test code calls.
- `session_dir`, `write_roots`' body and every reader of `dir` named in THE FIELD are unchanged.

## Done when

- [ ] a test proves THE SESSION WORKS IN THE CHECKOUT WHEN IT HAS NO UNIT TREE: a new table
  `working_dir_is_the_dir_else_the_checkout` (`agent.rs`) answers `"/t"` for `dir` `"/t"` with
  `checkout` `"/r"`, `"/r"` for an empty `dir` with `checkout` `"/r"`, and `""` for both empty; a
  new table `a_child_with_no_unit_tree_works_in_the_runs_checkout` (`conductor/tests.rs`) drives a
  conductor whose `deps.repo` is a temporary repository that is not the test process's directory,
  the Stub gaining `working_dirs_for` (each spawn's `opts.working_dir()`) beside `dirs_for`, with
  the row "unisolated stage spawn" (an `isolation: none` worker: `working_dirs_for("worker") ==
  [deps.repo]` and `dirs_for("worker") == [""]`) and the row "`isolation: none` re-planner" (the
  re-plan fixture of `a_re_plan_runs_in_a_fresh_review_tree`: the planner's second working
  directory is `deps.repo` and its `dir` is empty); a new test
  `a_launch_with_no_unit_tree_starts_in_the_checkout` (`claude_code.rs`) launches the fixture host
  with an empty `dir` and `checkout` a temporary directory and expects the child's directory
  (canonical) and the first root of the write guard in the launch's `--settings` to be that
  directory and the recorded `SpawnLaunched.dir` to be empty; a `#[cfg(unix)]` `cli.rs` row whose
  fake agent prints its directory, under the same options, expects that directory; and
  `tests/working_directory_audit.rs` gains the row `a_run_spawn_built_past_its_helper_is_caught`
  (a fixture `crates/rigger-conductor/src/conductor/planning.rs` whose method spreads
  `SpawnOpts::new(self.spawn_host())`), after which its real-tree row proves the conductor module
  spells `SpawnOpts::new(` only inside `RunCtx::spawn_opts`. This criterion OWNS
  `SpawnOpts.checkout`, `SpawnOpts::working_dir`, `RunCtx::spawn_opts` and the five sites, the
  three host reads, the audit shape, THE DOCS but `gate.rs`'s, and these rows; the gate is
  criterion 2's, NOT this one's.
- [ ] a test proves THE GATE OF A STAGE WITH NO UNIT TREE RUNS IN THE CHECKOUT: the table of
  criterion 1 gains the row "unisolated stage gate", an `isolation: none` stage gated by one gate,
  which expects `RecordingRunner::dirs() == [deps.repo]`, the runner's `targets` as
  `a_worktree_less_stage_gate_inherits_the_shared_target` expects them, and the recorded
  `GateVerdict`'s digest empty; and the row "isolated stage gate", which expects the runner handed
  the unit tree. This criterion OWNS the argument at `run_gates_at`'s gate call, the `Runner` doc in
  `gate.rs` and these rows.

## Notes

**What HEAD does, with sources** (HEAD as of specs 155 to 159).

| Claim | Source |
|---|---|
| `session_dir("")` answers `"."`; `SessionHost::tree_in` starts a session there | `crates/rigger-process/src/subprocess.rs`, `crates/rigger-driver/src/claude_auth.rs` |
| `Driver::launch_as` calls `write_roots(&opts.dir, ..)` and `tree_in(&opts.dir, ..)`, records `SpawnLaunched.dir = opts.dir`; `build_args` hands `install_spawn_hooks` `&opts.dir` | `claude_code.rs` |
| `Driver::run_to_exit` calls `tree_in(&opts.dir, ..)`; `cmd_canary` is the cli host's one production construction | `cli.rs`, `src/cli/eval.rs` |
| `SpawnOpts` has no `Default`; seven production builders spread `SpawnOpts::new`: the five conductor sites with `self.spawn_host()`, `canary_opts` with an empty `dir`, `cmd_critique`'s pass with its root; `spawn_sdet_author` builds on `reviewer_spawn_opts` through `..opts` | `conductor.rs`, `planning.rs`, `review.rs`, `canary_store.rs`, `src/cli/critique.rs` |
| `stage_worktree` answers no tree for a repo-less run, an agentless stage or an unisolated agent, so its stage's `dir` is empty | `conductor.rs` |
| `run_gates_at` hands `run_gate_with_taxonomy` the stage's `dir`; `ExecRunner::run` runs at `session_dir(dir)` | `conductor/gates.rs`, `gate.rs` |
| `input_digest` answers empty for an empty commit; `head_sha_of("")` is empty | `conductor.rs` |
| `run_deferred_gates` hands the runner `deps.repo` | `conductor/gates.rs` |
| `run_cli` takes `deps.repo` from `resolve_run_checkout_or_refuse` and `refuse_unless_one_root` refuses a process directory that is not it; `cmd_critique` refuses one that is not its root | `src/cli/run.rs`, `src/cli/critique.rs` |

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| `isolation_none_agent_gets_no_worktree_even_with_a_repo`, `spawn_opts_isolation_is_set_for_a_worktree_agent`, `a_re_plan_runs_in_a_fresh_review_tree` | `dir` empty or a tree | unchanged: `dir` keeps its value |
| `a_worktree_less_stage_gate_inherits_the_shared_target`, `the_deferred_gates_run_in_the_runs_checkout` | targets `[""]`; runner dirs `[deps.repo]` | unchanged |
| `launch_starts_the_child_in_the_spawns_dir_with_a_minted_session_id`, `launch_records_before_the_child_starts_even_when_spawn_fails`, `write_roots_are_the_sessions_cwd_then_the_container_each_absolute` | the child, the record and the guard follow `dir` | unchanged: they set `dir` alone |
| every other fixture that builds `SpawnOpts` with `dir` alone (`cli.rs`, the periphery suites, `cmd_critique`'s pass) | the session works in `dir`, or the process's directory for `""` | unchanged: `working_dir` answers its `dir` |
| `the_real_tree_reads_the_working_directory_only_in_the_resolver` | two shapes | also holds the new shape (C1) |
| the `GateSideEffect::DeleteWorktree` rows (`judged_unit_cfg` and inline isolated configs) | delete the unit tree they are handed | unchanged: none gates a stage with no tree |

**Corners.**

- Concurrent: `working_dir` is per call and the gate argument per gate; two runs hold their own
  `deps.repo`.
- Crash and resume: a session recorded before this lands ran in the process's directory, the
  checkout; a child's own directory reads physical either way, so `continue_prior_session` resumes
  it in the same directory.
- Existing data: no row gains or loses a field; `SpawnLaunched.dir` and `SpawnRequest.dir` keep
  their values, so `reconcile_open_launches` and `spawn_scratch_root` read as before.
- Deleted checkout: removed mid-run, it fails the next launch at the child's start with the OS
  error alone and the gate with a red verdict whose evidence is that OS error, as a removed process
  directory fails today.
- `GateStart::read("")` reads the process's status as now, unused: the empty head names no commit.

## Landing order

1. THE SESSION WORKS IN THE CHECKOUT WHEN IT HAS NO UNIT TREE. 2. THE GATE OF A STAGE WITH NO UNIT
TREE RUNS IN THE CHECKOUT, which needs C1, since its rows join C1's table. Either order is neutral
in production; this spec needs none of the per-item series landed first.

## Before launch (operator)

1. Commit this spec on `main` and re-pin `tests/spec_lint.rs`'s corpus totals in that commit.
