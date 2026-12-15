# 162 - the scratch key and the run's branch reach the gates

## Goal

Two places reach the run's checkout or branch through a fact true of `rigger-run` at the main
checkout rather than through what the run hands them:

1. `scratch_root_of(cfg, repo)` (`conductor/build_env.rs`, spec 155's one home) keys the default
   scratch root on `repo`'s own path (`scratch_root_from_env`, which encodes `repo` with
   `marker_filename` on the cache-home rung), so a run handed a linked worktree as `deps.repo`, or
   a checkout spelled through a symlink, would key a root apart from the one `run_cli` resolves at
   the main checkout (`project_scratch_root`).
2. `.rigger/gates/red-before-green.sh` (`run_branch=${1:-rigger-run}`) and
   `.rigger/gates/content.sh` (`git rev-parse --verify -q rigger-run`, then `origin/main`, then
   `HEAD`) name the run branch by its literal. The build environment carries the run's base
   (`RUN_BASE_ENV`, `crates/rigger-domain/src/spawn.rs`, through `build_env_of`) and not its branch.

This spec keys `scratch_root_of` on the physical main checkout of a `repo` that is a worktree's
top, and has `RUN_BRANCH_ENV` (`RIGGER_RUN_BRANCH`) carry `deps.run_branch` beside the base for both
scripts to read; each answers what it answers today, since every production caller hands the main
checkout or `""` and every run is on `rigger-run`.

OUT: where `deps.repo` and `deps.run_branch` come from (spec 164); where a child with no unit tree
works (spec 160); every other empty-`dir` reader; the scripts' `rigger-run` fallback and
consumers' copies of them (spec 168).

## Design

**EXISTING MECHANISMS JOINED.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| `discover`, `Repository::main_root`, `Repository::answer(Location::Prefix)` | `crates/rigger-worktree-git/src/discover.rs` | `scratch_key` reads `repo`'s physical main checkout through them |
| `rigger_process::whole_line::say` | `crates/rigger-process/src/whole_line.rs` | says the line for a repository git refuses |
| `build_env_of`, `BuildEnv::with_var` (injects nothing for an empty value) | `conductor/build_env.rs`, `crates/rigger-gates-shell/src/gate.rs` | carries the branch as it carries the base |
| `RESERVED_ENV` and its table `REFUSED_DECLARATIONS` | `gate.rs`, `tests/common/fixtures/build_env.rs` | the branch's name joins the base's |
| `run_sh`, the content test's `Command` | `tests/common/repo.rs`, `tests/cli.rs` | remove the variable from what they inherit |

**CONSIDERED AND NOT USED.** `canonical_or_spelled` as `main_worktree_or_refuse` uses it: it lives
in the root crate, above the conductor, and `discover`'s paths are already physical. Keying inside
`scratch_root_from_env` so every reader keys alike: its other callers are handed `run_cli`'s
checkout or the store's owning root, never an item tree. Reading the branch for `rigger gate` with
no driver serving from the run's log: the branch a spec's run drives is spec 164's to name.

**THE SCRATCH KEY, decided here.** The key has one home, `scratch_key(repo) -> Result<String,
String>` in `conductor/build_env.rs`, which joins `DISCOVERY_CALLS`
(`tests/repository_discovery_audit.rs`). `scratch_root_of(cfg, repo)` hands `scratch_root_from_env`
its `Ok`, or matches its `Err` by pattern, the reason beside it (a repository that broke keys on the
caller's spelling, as no repository does), and hands `repo` after saying the `Err` as one whole line
(`whole_line::say`) on every call that meets one; no row observes the line. `scratch_key` answers
`Ok(r.main_root())` whenever `discover(repo)` answers `Ok(Some(r))` with
`r.answer(Location::Prefix)` empty (`repo` is the top of its worktree), the main checkout and a
linked worktree alike; `discover` takes every path through `std::fs::canonicalize`
(`repository_asked`), so the key is the main checkout's physical path whichever worktree or spelling
the caller hands. It answers `Ok(repo)`, the caller's spelling, for `Ok(None)` (no repository; an
empty `repo` names none, since `walk` meets nothing for an empty start) and for a non-empty prefix
(a directory below a worktree's top, such as a test's temporary directory inside a checkout). An
`Err` from `discover` answers `Err(<line naming repo and git's words>)`: the start's own `discover`
answered, so this is a repository that broke after the start. Where git records no main checkout (a
git directory kept apart, a bare repository), `main_root()` is the worktree's own top; `rigger run`
refuses to start there (`resolve_run_checkout_or_refuse`).

`run_cli` hands `project_scratch_root` its checkout, `main_worktree_or_refuse`'s `toplevel`, which
is `discover`'s physical top of a main checkout and so its `main_root()`: the driver's root and the
conductor's are one string, as they stay once spec 164 hands `deps.repo` an item tree. The
production builders of `Deps` are `run_cli` (`discover`'s top, refusing a linked worktree) and
`cmd_replay` (`""`); `cmd_gate` hands `scratch_root_of` `loc.repo_root()`, the store's owning root;
`cmd_critique` builds no `Deps` and takes its root from `project_scratch_root` at `discover`'s top,
and `cmd_replay`'s own `scratch_root_from_env(&repo, &workdir)` call stays as it is, its `repo`
being `discover`'s physical top. Each keys as now wherever its spelling is already physical.
Existing data: a caller that spells its checkout through a symlink, or on Windows (where
`canonicalize` answers a verbatim `\\?\` path) any caller not handed `discover`'s spelling, such as
`cmd_gate`, keys the physical spelling from now on, the one `run_cli` keys; on the workdir and
`RIGGER_TMPDIR` rungs both spellings name one directory, and on the cache-home rung it keys a new
root once. No reaper reclaims the old cache-home root while its spelling still resolves:
`sweep_orphan_scratch_roots` reclaims a root only once the path it is keyed on is gone, and `rigger
reset --build-cache` reclaims only under the current key.

**THE BRANCH VARIABLE, decided here.** `pub const RUN_BRANCH_ENV: &str = "RIGGER_RUN_BRANCH"` beside
`RUN_BASE_ENV`. `build_env_of(cfg, run_base, run_branch)` adds `.with_var(RUN_BRANCH_ENV,
run_branch)`. `RunCtx::run_branch_env(&self) -> &str`, beside `run_base_env`, answers
`self.deps.run_branch.as_deref().unwrap_or("")`. `with_var` exports the pair after the declared
variables, and an empty value sets nothing, so a gate or spawn handed `""` keeps a
`RIGGER_RUN_BRANCH` it inherits from rigger's own environment, as it keeps an inherited base.
`RESERVED_ENV` gains `RUN_BRANCH_ENV`, so a `build.env` declaration may not take the name in any
letter case. `build_env_of`'s three callers: `RunCtx::build_env` hands `run_branch_env()`, and
through it `run_deferred_gates` carries the branch; `reviewer_has_build_cache` hands `""`;
`GateInputs::resolve` gains `run_branch` beside `run_base`. `run_gates_at` hands `resolve`
`run_branch_env()`; `gate_once` gains `run_branch` beside `run_base`; `gate_request` hands it
`run_branch_env()` and `run_gate_for_information` (`rigger gate <id>` with no driver serving) hands
`""`, a departure from the base, which it reads from the run's log: such a gate carries the branch
only from its caller's environment, and the `GateInputs` doc says so.

Every test that hands `run_branch` a branch and compares a gate's or a spawn's whole environment is
re-pinned by C2, each expected environment gaining (`RIGGER_RUN_BRANCH`, that branch) after the
declared pairs: `one_build_environment_authority_reaches_both_a_gate_build_and_an_agent_spawn` and
`each_spawn_builds_into_the_cache_its_tree_carries_and_a_tree_with_no_unit_sibling_none`. Notes
gives the sweep that finds them and every other test or doc of the exported names.

A script reads `RIGGER_RUN_BRANCH` only when the variable is set and non-empty and the script is
handed no branch or base of its own (`red-before-green.sh`'s first argument empty or absent,
`content.sh` handed no second argument), and then reads it alone, with no fallback.
`red-before-green.sh` takes `base=$(git merge-base HEAD "$RIGGER_RUN_BRANCH")`, and with no merge
base (the value names no commit, or one sharing no history with HEAD) exits 1 with a line naming
`RIGGER_RUN_BRANCH` and its value, never "nothing to check". `content.sh` takes
`base=$RIGGER_RUN_BRANCH` in place of its `rev-parse` chain, so its existing refusals (a base naming
no commit, a base sharing no history with HEAD) exit 1 naming that value. With the variable unset or
empty, or a branch or base handed, each script runs as today. `run_sh` and the content test's
`Command` remove the variable, named through `RUN_BRANCH_ENV`, from what they inherit unless the row
sets it, so a gate's own `cargo test` cannot hand its run's branch to a fixture repository.

Each C3 row builds `build_unit_branch`'s repository (`tests/common/git.rs`) whose first unit commit
is a source commit with no test (`red-before-green.sh`) or adds a line the `style` check refuses
(`content.sh`), then a test commit and a source commit, and adds a branch other than `rigger-run` at
that first unit commit. Naming that branch, the range starts after the offending commit and the
script passes; reverted, the script reads `rigger-run` and fails on it. The refusal rows name a
branch the repository lacks and an orphan branch, and expect exit 1 with the value in the output: a
reverted script fails with a line that does not name the value, and one that kept a fallback passes.

The real-gate rows: `run_real_gate_and_agent` (`tests/common/real_gate_run.rs`) takes the run branch
into the `Deps` it builds; the inline and the deferred row hand a literal other than `rigger-run`
and remove `RIGGER_RUN_BRANCH` from their own process under `env_test_lock`, as the inline row
removes the base; the file's `GATE_CMD` echoes `RIGGER_RUN_BRANCH` beside `RIGGER_RUN_BASE`. Their
`Deps` keep `repo: ""` beside a branch, a pairing only a test builds, and the `Deps.run_branch` doc
says so.

The variable is not part of a verdict's address (`input_digest`, `conductor.rs`, is the command's
hash and the commit). With every run on `rigger-run` that changes nothing; whether a verdict at one
commit may answer for two branches is spec 164's.

Docs this rewrites. C1: the `RunCtx::shared_build_cache_paths` doc (`build_env.rs`), which calls its
pair the one `main.rs`'s `reset_build_cache` resolves: it names `src/cli/hygiene.rs` and says the
two agree only where the owning root is spelled physically, as every production caller spells it.
C2: the `RESERVED_ENV` doc (its list of names gains the run branch) and its length (`[&str; 8]`
becomes 9); the `build_env_of` and `RunCtx::build_env` docs, which name the base alone;
`gate_once`'s and `GateInputs::resolve`'s parameter docs; the `GateInputs` doc's claim that `rigger
gate` builds under what the driver's run would; `RunCtx::spawn_env`'s and `run_base_env`'s, which
say the build environment carries the base; the `Deps.run_branch` doc; `input_digest`'s, which says
a verdict replays only when every input the gate reads is unchanged (the variable is one its address
does not cover, sound while every run drives `rigger-run`); and in
`tests/rigger_run_base_gate_env_periphery.rs` its module doc and its `env_test_lock` comment. C3:
`red-before-green.sh`'s usage line and `content.sh`'s no-base paragraph. `red-before-green.sh` is
also the Rust set's shipped script (`scaffold/rust/files`), so a project initialised after this
lands gains the rule; a consumer's earlier copy is spec 168's.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- One new constant (`RUN_BRANCH_ENV`); no new event type, config key, verb, flag, file or limit.
- No interim tree carries a non-test function that no non-test code calls.
- `the_conductor_resolves_the_scratch_root_only_at_its_home` (`tests/boundary_audit.rs`) keeps its
  site set: `scratch_root_of` still calls `scratch_root_from_env` once.

## Done when

- [ ] a test proves THE SCRATCH ROOT IS KEYED ON THE MAIN CHECKOUT: `the_scratch_root_has_one_home`
  (`conductor/tests.rs`) takes rows of `(case, workdir, repo, keyed)` and first asserts
  `scratch_key(repo) == Ok(keyed)`, which reads no scratch-root variable (the rows assume no git
  ceiling hides their temporary directories); `own`, the expected root and the expected pair read
  `keyed`, while `scratch_root_of`, `shared_build_cache_paths_of` and `RunCtx::scratch_root` read
  `repo`; its three rows hand their `repo` as `keyed` and are otherwise unchanged; a new row has a
  main checkout with one commit made in a child of one temporary directory, `repo` a linked worktree
  of it (`git worktree add`) made in a child of a second, workdir `../scratch`, and `keyed` the main
  checkout's `discover` `toplevel`, so with the key reverted its first assertion fails whatever
  scratch-root variable is set, while the call's reversion fails the root comparison only where
  `RIGGER_TMPDIR` is unset, as spec 155's rows do; a last row, workdir `../scratch`, has a `repo`
  holding a `.git` file naming a git directory that does not exist and asserts that `scratch_key`
  answers an `Err` naming `repo` and git's words and that `scratch_root_of` answers
  `scratch_root_from_env(repo, workdir)`; every test Notes lists as deriving its expected root over
  the top of a temporary repository reads it over that path's physical spelling. This criterion
  OWNS `scratch_key`, its call in `scratch_root_of`, its line, the C1 doc, this table and those
  re-pins.
- [ ] a test proves THE GATES AND SPAWNS ARE HANDED THE RUN'S BRANCH: in `conductor/tests.rs`, a row
  of `every_spawn_and_every_gate_carries_the_run_base_from_the_one_build_environment` run in a
  temporary repository with `run_branch: branch_of(..)` finds `RIGGER_RUN_BRANCH` set to that branch
  in an inline gate's and a spawn's environment, its repo-less rows find it absent, and two rows
  call `gate_once` with a branch and with `""`, expecting it present and absent; in
  `tests/rigger_run_base_gate_env_periphery.rs` the inline and the deferred test, handing
  `run_real_gate_and_agent` a branch other than `rigger-run` with the variable removed from their
  own process, find it in the real gate subprocess beside `RIGGER_RUN_BASE`;
  `REFUSED_DECLARATIONS` gains a `RIGGER_RUN_BRANCH` row; the two whole-environment tests THE BRANCH
  VARIABLE names expect the branch pair. This criterion OWNS `RUN_BRANCH_ENV`, its `RESERVED_ENV`
  entry, `run_branch_env`, the parameter on `build_env_of`, `GateInputs::resolve`, `gate_once` and
  `run_real_gate_and_agent`, their callers, the C2 docs and these rows; the scripts are criterion
  3's, NOT this one's.
- [ ] a test proves THE SCRIPTS READ THE RUN'S BRANCH: a row in `tests/principle_gates_wiring.rs`
  runs `red-before-green.sh`, and a `tests/cli.rs` row runs `content.sh style`, over the fixture THE
  BRANCH VARIABLE states, with `RIGGER_RUN_BRANCH` naming the branch at the offending commit, and
  expects a pass, so each fails with its script reverted; two rows for each script set the variable
  to a name the repository does not hold and to an orphan branch sharing no history with HEAD, and
  expect exit 1 with the value in the output, never "nothing to check"; every row names the variable
  through `RUN_BRANCH_ENV`; `run_sh` and the content test's `Command` remove it from what they
  inherit, and every existing row that sets none is unchanged. This criterion OWNS the two scripts'
  rule and refusal, their usage text, the two helpers' removal and these rows.

## Notes

**What HEAD does, with sources** (HEAD as of specs 155 to 159).

| Claim | Source |
|---|---|
| `scratch_root_of` makes the one `scratch_root_from_env(repo, workdir)` call, keyed on `repo`; `run_cli` resolves the root at the checkout (`project_scratch_root`) | `conductor/build_env.rs`, `worktree.rs`, `src/cli/run.rs` |
| `Deps` is built by `run_cli` (repo from `resolve_run_checkout_or_refuse`, refusing a linked worktree) and `cmd_replay` (`""`, beside its own `scratch_root_from_env` call); `cmd_critique` builds none (`project_scratch_root`); `cmd_gate` hands `loc.repo_root()` | `src/cli/run.rs`, `src/cli/mod.rs`, `src/cli/critique.rs`, `src/cli/gate_verb.rs` |
| `discover` answers each path through `std::fs::canonicalize`; `answer(Location::Prefix)` is the path below its worktree's top; an empty start meets nothing; a `.git` git refuses answers `Err` in git's words; `main_root()` is the recorded main checkout, else the worktree's own top | `discover.rs` (`repository_asked`, `Location`, `walk`, `asked`) |
| `sweep_orphan_scratch_roots` reclaims a cache-home root only when its decoded path is gone; `reset_build_cache` reclaims under the current root | `worktree.rs`; `src/cli/hygiene.rs` |
| `build_env_of(cfg, run_base)` has three callers: `RunCtx::build_env`, `reviewer_has_build_cache` (`""`) and `GateInputs::resolve`; `gate_once` has two: `gate_request` and `run_gate_for_information` (`run_base_of`) | `conductor/build_env.rs`, `conductor.rs`, `conductor/gates.rs` |
| `RESERVED_ENV` holds eight names, which `BuildEnv::declared` refuses in any letter case; `REFUSED_DECLARATIONS` holds a row for each, read by seven tests | `gate.rs`; `tests/common/fixtures/build_env.rs` |
| `red-before-green.sh` defaults its branch to `rigger-run`, falls back to `origin/main`, and with no merge base says "nothing to check" and exits 0; `content.sh` with no base tries `rigger-run`, `origin/main`, `HEAD` | `.rigger/gates/red-before-green.sh:17-22`, `.rigger/gates/content.sh:51-68` |

**The sweep of the exported environment.** Method: the graph's referrers of `build_env_of`,
`RunCtx::build_env` and `RunCtx::spawn_env`; every test double that records a spawn's `opts.env` or
a gate's environment (`targets_by_agent`, both `envs` fields, `RecordingRunner.build_envs`) and each
reader of what it records; every `assert_eq!` on an environment value and every `.len()` of one;
every gate or agent in a test that writes its whole environment (`env >`, `printenv`); every line
naming `RIGGER_RUN_BASE` or `RUN_BASE_ENV`; every `RIGGER_*` name in `docs/`, `skills/`,
`scaffold/`, `docs.rs` and the help; the readers of `RESERVED_ENV` and `REFUSED_DECLARATIONS`. Each
hit:

| Test or doc | Before | After |
|---|---|---|
| `one_build_environment_authority_reaches_both_a_gate_build_and_an_agent_spawn` | `run_branch: branch_of(..)`; each gate's and spawn's whole environment, the declared pairs | re-pinned by C2: each expected environment gains the branch pair after them |
| `each_spawn_builds_into_the_cache_its_tree_carries_and_a_tree_with_no_unit_sibling_none` | `run_branch: branch_of(..)`; each spawn's whole environment through `targets_for` | re-pinned by C2: each expected spawn environment gains the branch pair after the declared ones |
| `a_verb_request_during_the_spawn_is_run_signed_recorded_and_reused_by_the_driver` | the verb's and the driver's gate environments compared to each other | unchanged: both hand `run_branch_env()` |
| `every_spawn_and_every_gate_carries_the_run_base_from_the_one_build_environment` | reads the base by name | gains C2's rows; repo-less rows find the branch absent |
| `every_spawn_of_a_serving_run_carries_the_channel_address_as_the_gate_socket_variable`, `the_run_base_is_read_once_at_context_build_never_per_build_environment`, `the_verdict_key_appears_in_no_store_row_no_file_under_rigger_and_no_child_env`, `a_gate_run_through_the_binary_sees_exactly_the_declared_build_environment` | one name, a watched list, or a leak | unchanged |
| `spawn_env_answers_the_declared_variables_over_the_spawns_unit_sibling`, `build_env_at_exports_each_variable_whose_placeholders_resolve` (`gate.rs`), `this_repositorys_workflow_builds_each_site_over_its_own_cache` | a `BuildEnv` the test declares, never `build_env_of` | unchanged |
| `rigger_run_base_reaches_a_real_inline_gate_subprocess_and_a_real_agent_subprocess`, `rigger_run_base_reaches_a_real_deferred_gate_subprocess_too` | the base, through `run_once` | gain the branch (C2) as THE BRANCH VARIABLE states |
| `no_persisted_base_tip_leaves_rigger_run_base_unset_in_the_real_gate_subprocess`, `one_run_hands_its_real_gate_and_its_real_agent_the_declaration_resolved_at_each_site`, the `rigger gate` tests | `run_branch: None` or no driver | unchanged: `""` sets nothing |
| the seven `REFUSED_DECLARATIONS` readers; the `RESERVED_ENV` doc and length | eight names | gain C2's row and name |
| `RUN_MARKERS` (`tests/common/product_binary.rs`), `.rigger/workflow.yml`, `.rigger/gates/mutation.sh`, `docs/handbook/authoring-loops.md` (`RIGGER_GATE_SCRATCH` alone) | the run markers; the base alone; one gate variable | unchanged: none lists the build environment's names |

**Other existing tests.**

| Test | Before | After |
|---|---|---|
| `the_scratch_root_has_one_home` | three rows over the row's `repo` | re-pinned by C1 to the four-column shape |
| the 38 sites in `conductor/tests.rs` outside that table, and one each in `adoption_keys_on_criterion_periphery.rs`, `postmerge_gate_error_cleanup_periphery.rs` and `postmerge_gate_modified_file_periphery.rs`, that derive the expected root by `scratch_root_from_env` over a temporary repository's spelled path | the spelled path, physical on Linux | re-pinned by C1: each over the top of a repository hands `std::fs::canonicalize` of that path, so `/var` behind `/private/var` and a verbatim Windows path key as `scratch_key` keys; a path that is no repository's top keeps its spelling |
| `the_conductor_resolves_the_scratch_root_only_at_its_home`; `tests/repository_discovery_audit.rs` | one call; its wrappers | unchanged; `scratch_key` joins `DISCOVERY_CALLS` (C1) |
| `tests/principle_gates_wiring.rs`'s red-before-green rows, `init_writes_each_file_the_rust_set_lists`, the content-script tests, `tests/no_os_kill_audit.rs`'s `gate_judges` | `rigger-run` fixtures; the shipped bytes | unchanged: no variable reaches them; the shipped bytes follow C3 |

**Corners.**

- `discover` is one read of git's files per `scratch_root_of` call; `scratch_root_from_env` already
  creates the root on each call.
- C1's two checkouts are children of two temporary directories, so `<repo>/../scratch` and
  `<keyed>/../scratch` differ in every environment.
- A concurrent run and a crash change nothing here: both mechanisms are pure reads of their inputs.

## Landing order

1. THE SCRATCH ROOT IS KEYED ON THE MAIN CHECKOUT. 2. THE GATES AND SPAWNS ARE HANDED THE RUN'S
BRANCH. 3. THE SCRIPTS READ THE RUN'S BRANCH, after 2, since its rows name the variable through
`RUN_BRANCH_ENV`. 1 lands in any place. Each interim tree is driven by the installed binary on
`rigger-run` as now (C2 alone exports a variable no script reads).

## Before launch (operator)

1. Commit this spec on `main` and re-pin `tests/spec_lint.rs`'s corpus totals in that commit.
