# 247: What is one host's lives with its adapter, and only the binary reaches it

## Goal

rigger runs its agents through an agent host: today one vendor's command line, tomorrow another's or the
tooling of an open model. What holds for one host alone belongs to that host's adapter, in
`crates/rigger-agent-host`, behind interfaces the domain owns. A second host is then one more adapter in that
crate and the line of the binary that picks it. The build fails when a crate inside the binary reaches for the
adapter.

Nothing holds that today. Three crates besides the binary depend on `rigger-agent-host`: the conductor, the
servers and the worktree crate. So code in any of them can use a host's types, its settings files and its command
line, and compile.

They depend on it for things that are no host's. Four of the crate's modules, 6,136 of its 18,692 lines with
their tests, say nothing of any host: whether a spawn is still alive, what in a run needs somebody, and what the
run's agents decided. So do the names of a spawn's scratch files. The one thing of a host's that a crate inside
the binary reads is the conductor's read of the helper files.

This spec moves what is no host's out of the adapter's crate, hands the conductor that one read, and pins the
binary as the only crate that may depend on the adapter. The compiler then refuses a host's type anywhere else.

It is the first of three. The second takes one host's words and limits out of the crates inside the binary, and
the third puts the command line's own dealings with the host behind interfaces. Each lands alone. The first is
worth having without them: no crate can reach the adapter any more while they are built.

## What exists today

- The interfaces to a host are in the domain already: `AgentDriver` (`crates/rigger-domain/src/agent.rs:424`),
  `HoldProbe` (`hold_probe.rs:168`), `HostPush` (`messages.rs:1033`) and `TypedLines` (`messages.rs:229`). The
  values a host gives each spawn are `SpawnHost` (`agent.rs:92`).
- `rigger-conductor` depends on the adapter's crate against the direction of the rings, by an entry of
  `EDGE_ALLOWLIST` (`tests/boundary_audit.rs:94`). In production it uses three things:
  - `liveness::spawn_is_halted` (`conductor.rs:5436`) and `liveness::marker_filename`
    (`conductor/build_env.rs:45`), which are no host's;
  - `hooks::resolved_helpers` (`conductor.rs:4081`), which reads the helper files from the directory one host
    keeps them in. After a run moves its branch, `checkout_definition` hashes them anew to pin the definition.
- `rigger-worktree` and `rigger-servers` stand in rings that may depend on the adapter's, so no entry names them.
  - The worktree crate uses `hooks::is_absent` (`worktree.rs:5047`), `CACHE_HOME_ENV` and `cache_home_from`
    (`:6746`, `:6936`), and `marker_filename` with `decode_marker_filename` (`:6937`, `:6804`).
  - The servers use `sidecar` (`mcpserver.rs:27`, `dash.rs:80`), `matters` (`dash.rs:78`), `liveness`
    (`dash.rs:1542`) and `spawn_scratch_path` (`mcpserver.rs:592`).
- `matters` and `sidecar` with `sidecar::memory` name only domain types and read a log through `EventStore`. They
  touch no file, process or clock.
- `liveness` is two things. Its readings of records (`silent_time`, `hold_intervals`, `hung_spawns`) are rules,
  given the moment they answer for. Its other half reads and touches the marker files.
- The library facade `src/lib.rs` re-exports each of these modules, so `src/cli` and the suites under `tests/`
  name them `rigger::liveness`, `rigger::matters` and `rigger::sidecar`.

## Constraints

**Nothing a person, an agent or a record can see changes.** No command, output, event type, record, file, path,
setting or variable changes. A spawn's marker and scratch directory keep their names, so a binary from before this
and one from after find each other's. `definition_hash` gives the value it gives today for the same files, so a
run pinned before this is taken up with no drift.

**Each thing goes to the crate whose kind it is,** moved and not copied.

- The domain gets what decides: `matters`, `sidecar` with `sidecar::memory`, and of `liveness` what reads records
  alone: `is_stale`, `past_bound`, `SUPERVISED_BEAT_GAP`, `Span`, `hold_intervals`, `retry_delays`, `beat_times`,
  `silent_time`, `unwatched`, `HungSpawn`, `hung_spawns`, `UnendedSpawns`, `unended_spawns` and `halt_reason`.
  It also gets the rule for when a spawn is live (`live_spawn`, with the `LiveSpawn` it answers): it is given the
  marker times and decides.
- `rigger-os` gets what touches a spawn's files:
  - the names: `marker_filename`, `decode_marker_filename`, `scratch_subpath`, `marker_path`, `MARKER_SUBDIR`,
    `spawn_scratch_path` and `SPAWN_SCRATCH_SUBDIR`;
  - the markers: `touch_marker`, `MarkerRoots`, `marker_touches`, `marker_ages`, `live_spawns`,
    `any_marker_fresh` and `spawn_is_halted`;
  - `live_spawns` and `spawn_is_halted` keep the arguments they take today. They read the markers and ask the
    domain's rule, so today's calls, the facade's paths and the tests' calls stay as they are, the public contract
    at `tests/cli.rs:36311` included. A malformed request still fails the read, and a malformed result fails the
    rule only when a marker is inside its bound;
  - the reclaims of a spawn's scratch, `cache_home_from`, `CACHE_HOME_ENV` and `is_absent`.
- It is `rigger-os` and not `rigger-persistence`, because the worktree crate needs the names and depends on no
  store.
- `MCP_SERVER_NAME` is rigger's name for its own server, and goes to the domain.
- `ReplayDriver` stays, with the log reads it shares with the headless driver. It implements `AgentDriver`, which
  is what the crate is for.

**The facade keeps its paths.** `rigger::liveness` shows both halves under the one name, and `rigger::hooks` and
`rigger::driver::replay` still show what the suites and `src/cli` name there. The adapter's crate re-exports none
of it, so a crate that wants it takes it from where it lives.

**The conductor is handed its read of the helpers.** `SpawnHost` carries it beside the `helpers` it carries
already, and `resolve_spawn_host`, the adapter's, sets both from one function.

- It answers, for a directory, the helpers a spawn of that checkout carries. Where it fails, as on a copy that
  does not parse, `checkout_definition` answers none and the pin stays, as today.
- It is no field of `Deps`: that is built at over 350 places, nearly all in tests, and `SpawnHost` at under a dozen.
- It is no method of `AgentDriver`: two decorators stand around a driver, and one that did not pass it on would
  answer that there are no helpers, in silence.
- A host with no helper files answers an empty list.

**A test is its own composition root,** so dev-dependencies stay outside the pin as they stay outside the
rings. The conductor's tests go on driving `ReplayDriver` through one. Production code cannot use a
dev-dependency, so the compiler keeps it out of the rest.

**Both lanes stay green.** Each moved module has the `store` gate it has today, so the `core` lane and the
console's WebAssembly build gain and lose nothing.

Tests move with the code they test. One that opens a SQLite store cannot run in the domain's own test build, where
the domain is compiled apart from the one the store implements: it runs from the root's suites, with the same
assertions. No test is dropped or weakened.

Hyphens, not em dashes. Every gate green. Otherwise the mechanism is the builder's.

## Done when

The first lands first. The second and third each build on it and not on each other.

- [ ] The names, markers and scratch of a spawn live in `rigger-os`, the readings of its records and the
  rule for when it is live are in the domain, and `rigger-worktree` no longer depends on `rigger-agent-host`
  (`marker_filename`, `decode_marker_filename`, `scratch_subpath`, `spawn_scratch_path`, `MarkerRoots`,
  `live_spawns`, `spawn_is_halted`, `silent_time`, `unended_spawns`, `cache_home_from`, `is_absent`). This criterion
  OWNS the split of `liveness`, the move of the scratch paths out of `driver::replay`, and the pin: one table in
  `tests/boundary_audit.rs` that names `rigger-agent-host` and every crate that depends on it, compared both ways.
  The pin holds for every spelling of the dependency that Cargo accepts.
  The servers' place in that table is the second's to delete and the conductor's the third's.
  - On this criterion's tree the table holds the binary, the conductor and the servers.
  - A fixture workspace in which the worktree crate depends on the adapter's fails, naming both crates, also
    where the dependency is renamed or under a target's table, and also where `EDGE_ALLOWLIST` lists the edge. A
    dev-dependency does not fail. A crate the table names that no longer depends on it fails.
  - It fails also for each form `read_member` (`tests/boundary_audit.rs:159`) misses today:
    - a rename in a table of its own: `[dependencies.host]` with `package = "rigger-agent-host"`;
    - a target's dependency in a table of its own: `[target.'cfg(unix)'.dependencies.rigger-agent-host]`;
    - a build-dependency in a table of its own: `[build-dependencies.rigger-agent-host]`;
    - a rename inherited from the workspace: `host.workspace = true`, with the rename in the root's
      `[workspace.dependencies]`.
  - A marker and a scratch directory laid down by hand at the paths this tree's parent gives are found and
    reclaimed.

- [ ] What needs somebody in a run and what its agents decided are read by the domain, and `rigger-servers` no
  longer depends on `rigger-agent-host` (`matters`, `Matter`, `Sidecar`, `RankedPeer`, `Narrowing`,
  `MCP_SERVER_NAME`). This criterion OWNS the move of `crates/rigger-agent-host/src/matters.rs`, `sidecar.rs` and
  `sidecar/memory.rs`, and deletes the servers from the pin's table. What `liveness` is made of is the first's,
  NOT this one's.
  - The pin is red first, on the table with the servers struck.
  - The moved modules' tests, `tests/matters_periphery.rs`, `tests/console_memory_periphery.rs` and the tests of
    `peers_json` pass with the assertions they have.

- [ ] The conductor reads the helper files through what the host hands it, and no longer depends on
  `rigger-agent-host` outside its tests (`checkout_definition`, `SpawnHost`, `resolve_spawn_host`,
  `resolved_helpers`). This criterion OWNS that handed-in read. It deletes the conductor from the pin's table,
  which then holds the binary alone, and its entry from `EDGE_ALLOWLIST`.
  - A run whose host is a double, its helpers in a directory of the double's own naming: a landing that changes a
    file there re-pins the run, and one that changes a file under `.claude/agents` does not.
  - The same double with a copy it cannot read: the run goes on and its pin stays.
  - `tests/run_branch_move_repin_periphery.rs` and the test that a run landing its own change to a helper copy is
    taken up with no drift pass as they are.

## Notes

- The pin is beside Rule 1, which lets an adapter's crate be used from its own ring and every outer one. That is
  why two of the three edges have no entry today. `workspace`, through `read_member`, does not read the four forms
  the first criterion lists, and the pin's reader has to. `list_drift` already compares a list both ways.
- The ban wanted of the per-crate lints is a path through `rigger_agent_host` in any crate but the binary. With the
  dependency gone the compiler refuses one, so this spec needs no lint. The second of the three needs one more, for
  one host's words, which no dependency shows.
- The literal check of `SpawnHost` (`spawn_host_literals`, `src/cli/setup.rs:6163`) holds that production builds
  the value only in `resolve_spawn_host`. It stays true.
- Fixtures that fill every field of `SpawnHost`: `test_spawn_host` (`tests/common/fixtures/spawn.rs:45`) and the
  few literals beside it in the conductor's, the canary's and the plan-landing tests.
- `test_spawn_host` answers its helper read with none. That gives the same `definition_hash` in repositories holding
  no helper copies, so `tests/run_branch_move_repin_periphery.rs` passes as it is.
- Texts that say where these live and change with it: the crate docs and manifests of `rigger-agent-host`,
  `rigger-os`, `rigger-worktree` and `rigger-domain`; `docs/architecture.md:1527` to `:1535`;
  `docs/architecture-addendum-pit-of-success.md:550`; the module docs of `tests/matters_periphery.rs`,
  `tests/console_status_periphery.rs` and `tests/reap_before_removal_audit.rs`; and the two comments in
  `tests/cli.rs` that name `liveness.rs`.

## Out

- One host's words and limits inside the domain, the grounder, the gates, `rigger-os` and the servers. The second
  spec takes them.
- The command line's own dealings with the host: reading a hook's payload, writing its settings, its login and its
  version. The third takes them.
- A second host, a way to choose one, and any setting for it.
- The conductor's other entries in `EDGE_ALLOWLIST`, and a crate for each host.
