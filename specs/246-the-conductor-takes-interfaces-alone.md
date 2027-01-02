# 246: The conductor takes interfaces alone

## Goal

The conductor is the use case at the centre of rigger. By the project's engineering principles it depends on
the domain's interfaces, and the binary hands it each adapter. Once spec 247 has landed, which takes its dependency
on `rigger-agent-host` away, it still depends on six adapter crates, and the test that guards the rings excuses each
by name (`EDGE_ALLOWLIST`, `tests/boundary_audit.rs:87`). So a use case that imports one of them builds and passes.

Three specs take those six dependencies away, each landing alone with the build green and fewer excuses than before.

- **This one** removes four of the six: `rigger-gates`, `rigger-os`, `rigger-config` and `rigger-grounder`.
- **The second** removes `rigger-persistence`.
- **The third** removes `rigger-worktree`, and with it the list and the code that reads it, so the boundary
  test has no way to excuse a crate.

A fourth piece of the same work has its own spec, not yet written. The conductor's own reads of files, of the clock and
of random numbers, which come from the standard library and two outside crates, go behind interfaces the binary hands
in, and the rules of `Config::validate` that read no file move to the domain.

After this one the list holds two entries, and the conductor's production code can name two adapter crates. An import
of any other does not compile, and putting one back in its manifest fails the boundary test. Nothing rigger does
changes.

## What exists today

This is the tree spec 247 leaves. Names and uses are counted in production code: each name the crate defines itself,
and the places that name it. Lines are cited as they stand before 247, which moves some of them.

| Adapter crate | Its own names used | Uses | Domain names reached through it |
|---|---|---|---|
| `rigger-worktree` | 59, and 27 methods of `Worktree` | 182, and 68 calls | 9 names, 24 uses |
| `rigger-persistence` | 12 | 14 | 10 names, 172 uses |
| `rigger-config` | 3 | 20 | 11 names, 149 uses |
| `rigger-gates` | 6 | 14 | 7 names, 19 uses |
| `rigger-os` | 8 | 12 | none |
| `rigger-grounder` | 3 | 3 | 5 names, 32 uses |

- `rigger-graph` is no edge of these: it is a dev-dependency (`crates/rigger-conductor/Cargo.toml`), for the
  tests, and the boundary test leaves those out: a test is its own composition root.
- The rings are in `RINGS` (`tests/boundary_audit.rs:64`): the domain, the conductor, the adapters, the two
  servers and the console, the binary. A crate may depend on its own ring and on inner ones.
- The binary hands the conductor its interfaces in `Deps` (`crates/rigger-conductor/src/conductor.rs:2979`),
  built in `src/cli/run.rs:1605` and `src/cli/mod.rs:3910`. Most are traits of the domain. One, `check_emit`, is a
  function, where the adapter has one function to offer.
- `gate::Runner` (`crates/rigger-gates/src/gate.rs:72`) is already the conductor's interface to a gate, but the
  adapter's crate holds it, with the values it names: `ProbeFault`, `BuildEnv`, `SiteEnv`, and `BuildBudget` of
  `rigger-os` (`crates/rigger-os/src/budget.rs:46`).
- Of the 20 names the conductor takes from these four crates' own, six reach a file, the environment, a stream or the
  machine: `definition_hash`, `load_project_workflow`, `spawn_is_halted`, `default_slot_dir`, `default_workers` and
  `whole_line::say`. The other 14 are values and rules.
- Spec 247 puts the names and the marker files of a spawn in `rigger-os`. The conductor then takes two of them from
  there: `spawn_is_halted`, asked before an attempt's work is checkpointed (`conductor.rs:5436`), and
  `marker_filename`, which names a reviewer's own build cache (`conductor/build_env.rs:45`).
- It hands the conductor the read of the helper files on `SpawnHost`, and pins who may depend on `rigger-agent-host`
  by a table compared both ways, over every spelling of a dependency that Cargo accepts.
- `EDGE_ALLOWLIST` is compared both ways too, by two tests, but it is read through `read_member`
  (`tests/boundary_audit.rs:159`), which misses a dependency renamed in a table of its own, one under a target in a
  table of its own, and others. An edge so written has no excuse today and passes.

## Constraints

**Each name goes one of two ways.** What reaches nothing outside moves inward, to the domain, or to the conductor
where nothing else uses it. What reaches the machine stays in its adapter, and the conductor is handed it through
an interface, or as a value. No interface is made for a function that reaches nothing, and none has a method the conductor does
not call. `marker_filename` is the one function that reaches nothing and is handed in: spec 247 settles that the names of
a spawn's files live beside the files, in `rigger-os`.

**A method that reaches the OS does not move with its value.** `BuildBudget::acquire`, `SiteEnv::apply` and
`Config::validate` stay in the crates they are in, each as a trait of that crate on the domain's value, so each
call reads as it does today. The domain gains no file, process or environment read.

**Nothing rigger does changes.** Each message, event, hash, file name, exit status and order stays. Every name
`src/lib.rs` offers keeps its path there, and the crate that lost an item to the domain offers it still where
other code names it by that crate.

**Tests stay as they are.** No assertion changes and no test is removed. A test changes only where it

- builds `Deps`, or an input of a function whose parameters a criterion names, or
- calls one of the three methods above from another crate, which takes a `use`.

**Each edge is held shut, and by one way of pinning.** The boundary test reads every manifest through one reader, the
one spec 247 makes for its pin, and compares what it finds with a table both ways: an edge the table lacks fails, and so
does one it names that is gone. 247's table says who depends on one crate. `EDGE_ALLOWLIST` says which crate depends
outward, and no crate gets a table of its own here, since other adapters may go on using these four.

- The criterion that removes an edge removes its entry, and moves the crate from the conductor's `[dependencies]` to
  its `[dev-dependencies]`, where the tests go on using it as they use `rigger-graph`. First the entry goes alone, and
  `every_workspace_crate_depends_only_inward` is seen to fail.
- No list of `tests/boundary_audit.rs` that excuses an offender (`EDGE_ALLOWLIST`, `DEFERRED_DOMAIN_ITEMS`,
  `DOMAIN_VIOLATIONS`, `ADAPTER_VIOLATIONS`) gains an entry, while a table that forbids, as `OUTSIDE_MODULES` does, may,
  and the first criterion's does. An entry of `DEFERRED_DOMAIN_ITEMS` whose item has moved goes too, but for the one the
  third criterion keeps.

Besides:

- Both lanes build and pass: the default one, and `sh .rigger/gates/lanes.sh core`. So does the page's core for
  `wasm32`. CI runs the last two weekly, so each hand-back says they ran.
- No event type, command, flag or key is added.
- No OS and no agent host is named by the domain or the conductor.
- Hyphens, not em dashes. Every gate green. Otherwise the mechanism is the builder's.

## Done when

This is built after spec 247 has landed. The first lands first: the others are held shut by its reader, and the second
would else still take `BuildBudget` from `rigger-os`. The other three land in any order.

- [ ] The conductor does not depend on `rigger-gates`. `Runner`, `ProbeFault`, `BuildEnv`, `SiteEnv`,
  `STORE_FENCE_ENV` and `GATE_SCRATCH_ENV` are in the domain's `gate` module, and with them `BuildBudget`, which
  `Runner` names. This criterion OWNS that edge, what holds it shut, where `BuildBudget` is declared, and that the
  rings are read through the one reader (`direction_violations`, `workspace`); where a budget's slots lie is the
  second's. Proved by `every_workspace_crate_depends_only_inward` and
  `every_allowlisted_outward_edge_still_exists`.
  - `ExecRunner`, the taking of a slot, the locking of a guard and the lookup of a gate's `requires` stay where
    they are. `acquire` still polls, waits and degrades as it does, which its tests hold.
  - `Runner`'s entry in `DEFERRED_DOMAIN_ITEMS` goes.
  - A fixture workspace in which the conductor depends on an adapter fails the rule of the rings, naming both, in each
    spelling the fixtures of 247's pin cover. A dev-dependency does not fail. No second reader of manifests is left.
  - What fails if `acquire` or `apply` moves with its type is on main, and the whole domain is green under it.
    `crates/rigger-domain/clippy.toml` bans `std::process::Command`, which `apply` takes, and the reads of the
    environment, tests included; `disallowed_types` and `disallowed_methods` are denied in every crate.
    `no_inner_ring_names_what_an_adapter_holds` (`tests/boundary_audit.rs`) keeps `std::fs`, which `acquire` uses, out
    of the domain's production code, and `each_reach_outside_an_inner_ring_is_reported_by_file_and_item` is its red case.
  - Two uses pass both: `Path::exists`, which the list lacks, and what `std::os` offers, as
    `std::os::unix::fs::symlink`. The list gains the first, seen red on a line of `gate.rs` that is then taken out.
    `OUTSIDE_MODULES` gains `os` for the domain, with a case in the test last named. The domain uses neither.

- [ ] The conductor does not depend on `rigger-os`. This criterion OWNS that edge and what holds it shut. Proved by
  the same two tests, by `tests/halted_spawn_wip_recovery_periphery.rs`, and by the cases below.
  - The domain has an interface, `SpawnMarkers`, of the two things the conductor asks about a spawn's files: whether a
    spawn is halted, and the name its id gives a file. `rigger-os` implements it over `spawn_is_halted` and
    `marker_filename`, with the arguments they take, and `Deps` carries it. `halted_spawn_checkpoint_permitted` asks the
    first, and its failure fails the unit's step as today. `reviewer_cache` is handed the interface and asks the second,
    and a reviewer's cache keeps its path.
  - `map_ordered` moves to the conductor's crate, with its tests: of production code, only `canary_store.rs` uses it.
    `default_workers` stays in `rigger-os`, with its own test. `default_jobs` (`canary_store.rs:325`) takes the width as a
    number, and `src/cli/eval.rs:54` passes it `default_workers()`. Each test that calls `default_jobs` gains that
    argument, and no expected value changes. `rigger::parallel` goes on showing both functions.
  - The conductor names no slot directory. It hands on a `BuildBudget` whose directory is empty, and `acquire` takes
    that as `default_slot_dir`. `tests/build_budget_slots_periphery.rs` holds that a run's gate still takes its slot
    in the temporary directory of the machine, which it redirects. An unlimited budget still touches no file, as the
    unit test of `acquire` holds.
  - What the conductor says on stderr by itself it says through `Deps::log`, which the binary has on stderr:
    the lines of `gc_integrated_branches`, and that of `scratch_root_of` where git refuses a repository.
    `scratch_root_of`, `shared_build_cache_paths_of`, `GateInputs::resolve`, `gate_once` and
    `run_gate_for_information` are handed the log. A test holds, at each of the two, that what it says reaches the
    log handed in.

- [ ] The conductor does not depend on `rigger-config`. This criterion OWNS that edge, what holds it shut, and how
  the conductor learns the definition its checkout holds. Proved by the same two tests, and by
  `tests/run_branch_move_repin_periphery.rs`.
  - `Config`, `lint_gating_verdict_lines` and `unbounded_wall_clock_advisory` are in the domain's `config` module.
    Reading the project's files stays in `config_store`. Of their three entries in `DEFERRED_DOMAIN_ITEMS`, those of the
    two functions go. `Config`'s stays, with its lesson, and names what is left of it in `config_store.rs`, `validate`: the
    test refuses an entry whose item has moved, and the rules in `validate` are the fourth piece's.
  - The domain has an interface, `RunDefinition`, of the two reads `checkout_definition` and `checkout_workflow`
    make: the hash of the definition a project directory and given helpers make, and the workflow in that directory.
    Each answers none where it cannot be read. With no hash, the move re-pins nothing. With no workflow, the re-pin is
    made and records none. Both are as today. `Deps` carries it.
  - Its one production implementation is in `rigger-config`, over `definition_hash` and `load_project_workflow`. The conductor
    gives it the helpers it reads through `SpawnHost`, as spec 247 has it, so `rigger-config` learns nothing of a host.
    No second one is made for the tests. A test may use a double that records what it is asked.
  - Both reads happen when they do today: the hash before the move and after it, the workflow only where both
    hashes were read, which a test with such a double holds.

- [ ] The conductor does not depend on `rigger-grounder`. This criterion OWNS that edge and what holds it shut.
  Proved by the same two tests, and by the tests of `FoldingStore` and of `content_hash`.
  - `FoldingStore`, `folding_into` and `AppendedAndFolded` are in the domain's `ingest` module, whose vocabulary
    the grounder's own `ingest` already re-exports. That module of the grounder goes, and `rigger::ingest` is the
    domain's.
  - `content_hash` is in the domain's `hash` module, beside the `fnv1a_64` it is made of, and a corpus hashes to
    what it does today.

## Notes

- Outside the crates that hold them, the callers of `acquire` are `gate.rs` and
  `tests/build_budget_slots_periphery.rs`, and those of `validate` are `tests/handbook_grounder_accuracy.rs` and the
  conductor's own tests. `SiteEnv::apply` has none.
- The tests that call `default_jobs` are those in `canary_store.rs` and `src/cli/eval.rs`, and seven suites under
  `tests/`: `canary_false_positives_periphery`, `canary_findings_volume_periphery`,
  `canary_item_sharding_jobs_cap_periphery`, `canary_lens_fanout_periphery`, `canary_tolerant_attribution_periphery`,
  `canary_unattributed_rejects_periphery` and `store_content_identity_periphery`.
  `default_jobs_equals_default_workers_floored_at_two` keeps its expected value.
- The second and the third each add a field to `Deps`. 120 places write it out in full, 55 of them in the
  conductor's tests and 63 in others. A test that names only what it needs and takes the rest from `bare_deps`
  (`tests/common/fixtures/conductor.rs:649`) or `stub_deps` (`conductor/tests.rs:98`) is not touched again when the
  specs after this one add theirs.
- In the conductor's crate the modules `gate`, `config`, `ingest` and the like stay as names, over the domain's, with
  the adapter's items beside them for tests only. `mod contextgraph` in its `lib.rs` is that shape.
- Texts that say what is no longer so, and change: the head of `crates/rigger-conductor/src/lib.rs`, the comment on
  the dependencies in its `Cargo.toml`, the heads of `gate.rs`, `budget.rs` and `ingest.rs`, and the list of
  ring 3 in `docs/architecture.md:1531`, which gives the source ingest to the grounder. Spec 247 changes some of these
  first.
- The lessons the removed entries name describe older code in part: nothing in the conductor walks the project or
  resolves a build cache layer any more.

## Out

- `rigger-agent-host`, which is spec 247's: its pin, its table and the conductor's entry for it.
- `rigger-persistence` and `rigger-worktree`, which are the next two specs, and the removal of `EDGE_ALLOWLIST` and
  of the parameter that reads it, which is the last one's. Two entries still need it.
- Adapters that depend on adapters: `rigger-config` on `rigger-gates`, `rigger-grounder` on `rigger-config` and
  `rigger-code-store`, `rigger-graph` and `rigger-agent-host` on `rigger-persistence`, and five of them on
  `rigger-os`. They are of one ring, which the boundary test allows, no
  principle forbids one, and none goes in a circle.
- `rigger-servers` on the conductor and on adapters. It is of an outer ring, so each points inward.
- The conductor's own reads of files, of the clock and of random numbers, which are the fourth piece's. Its production
  code reaches a file in 9 places and the clock in 4. The boundary test holds it off the environment, the network and a
  process today, but until that spec lands a new read of a file, the clock or a random number in the conductor still
  builds and passes.
- The rules of `Config::validate` that read no file, which the fourth piece moves to the domain. The conductor does not
  call `validate`, and the order of its checks stays.
- The other lists of `tests/boundary_audit.rs` that excuse an offender. `OUTSIDE_MODULES`, which forbids, is not one.
