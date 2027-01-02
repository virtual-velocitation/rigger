# 256: Dependencies point at the domain, and the checks that hold them are derived

## Goal

Every source dependency points at the domain. A use case touches files, git, gates and the store only through an
interface the domain declares. An adapter holds no rule of the domain. Eleven places break this today, and the lists
meant to catch them leave them out.

The promise: each of the eleven is turned, and the checks read the tree, so that the next one of a shape they know fails
the build without anyone having remembered to add a row. The shapes are these: an inner crate that reaches outside, an
adapter that names another's adapter or its constructor, an interface declared outside the domain, a dependency between
crates that no list gives, and a core module that is not pure.

What the build does not see: a rule of the domain written as a plain function in an adapter, and called over a
dependency that stands, or by the root alone. Its shape is that of an honest call. It is found by the reading of the
whole tree and by review.

## What exists today

| What is used | From where | Why it is wrong |
|---|---|---|
| `check_emit`, `crates/rigger-graph/src/contextgraph/mod.rs:217` | `crates/rigger-servers/src/mcpserver.rs:1253`, `src/cli/run.rs:1635`, `src/cli/mod.rs:3924`; handed to the conductor as `Deps::check_emit` (`conductor.rs:3002`) | The rule for which records may be written stands in a store adapter |
| `rigger_worktree::worktree::InRepo` | `mcpserver.rs:191` | A server builds the git adapter for its own default |
| `resolve_requirements_on_path` | `crates/rigger-config/src/config_store.rs:402-416` | One adapter calls another to read a gate's `requires` |
| `load_project_workflow`, `parse_workflow` | `crates/rigger-grounder/src/facts.rs:128`, `:869` | One adapter loads the workflow through another |
| `DirTreeSource` | `facts.rs:302`, in `DirectoryHead` | One adapter builds another. Only tests call it |
| `std::fs` | `crates/rigger-conductor/src/canary_store.rs:95`, `:104` | The conductor reads the canary corpus off the disk |
| `std::fs`, `Path::exists`, `Path::is_file` | `conductor.rs:6535`, `:9143`, `:12362`; `conductor/gates.rs:57`; `conductor/prompt_context.rs:603` | The conductor asks the disk about a worktree, a branch's file and a spec |
| `LoginStart`, `crates/rigger-os/src/login_start.rs:31` | `src/cli/relaunch.rs`, `src/cli/run.rs`, `src/cli/setup.rs` | An interface that others call is declared in an adapter |
| `nearest`, `crates/rigger-grounder/src/lookup/mod.rs:90` | `mcpserver.rs:1483`, `src/cli/graph.rs:432` | A rule over the domain's `ContextGraph` stands in an adapter |
| `rigger_persistence::eventstore::*`, `progress_store` | `crates/rigger-servers/src/lib.rs:46`, `:33` | A server names the domain's modules through an adapter, and with them every store it holds |
| `Parts`, `crates/rigger-grounder/src/lookup/parts.rs:18`; `Instance`, `StoreIdentity`, `crates/rigger-persistence/src/registry.rs:46-166` | `crates/rigger-servers/src/dash.rs:107`, `:1103`, `:1107` | A server depends on two adapters for the shapes of values that the root hands it |

Three lists should have caught them:

| List | Kept by hand | What it misses |
|---|---|---|
| `OUTSIDE_MODULES`, `tests/boundary_audit.rs:1525` | Which crates are held off `std::fs` and its like | The conductor, and the questions `Path` asks the disk |
| `ADAPTERS`, `tests/boundary_audit.rs:655` | Which constructors only the root may call | The git adapter, the grounder, the gate runner, the login-start adapter |
| `docs/audit/core-lane-purity.json` | 25 files the core lane compiles | 47 of 72. Two of them, `format.rs` and `sync_dir.rs` of `rigger-code-store`, name `std::fs` |

`deny.toml` names `rigger-servers`, `rigger-config` and `rigger-grounder` as wrappers of crates they reach only for
the reasons above, so the check of dependencies passes.

## Design

**The emit guard is the domain's.** `check_emit`, with what only it calls, moves to `rigger_domain::emit_guard`. The
private payload shapes it reads, and `check_fold_payload`, move to `rigger_domain::contextgraph::payload`, and the
graph's fold names them there, so a payload's shape is written once. Each has the lane condition it has now.
`Deps::check_emit` and its type `EmitGuard` are removed: they exist because the conductor may not name the graph
crate, and every caller binds the one guard. The conductor calls the guard itself. The tests of what moves go with it.
`rigger-servers` keeps `rigger-graph` for its tests alone.

**A server with no repository has the domain's answer.** `run::part_accounts::NoRepository` implements `MainLine` and
`FileLine` and answers what `InRepo("")` answers today: nothing to every question, except that it brought no commits
when the run's base names an item, and that a line may be held. `Server` starts with it, and the root still hands over
the git adapter with `with_main_line`. `src/cli/mod.rs:1301` and the tests that build `InRepo("")` use it too. The
empty-path answers of `InRepo` stay, since `GitTrees` of a conductor with no repository gives them.

**The loader is handed what resolves a gate's requirements.** `ResolvedRequirement`, `GateRequirements` and
`RequirementUnavailable` move to `rigger_domain::gate`, beside the function type `ResolveRequirements`, which takes the
declared gates and answers their requirements or the one that is unavailable. `config_store::load` and
`load_with_gate_requirements` take it as an argument that is not optional, so no caller can load a workflow and leave
the check out. The root passes `rigger-gates`' function. The check is still the last of the load, with the same
message. The trait `Validate` is removed, and its callers call `Config::check`.

**The grounder is handed the declared extractors.** `parse_workflow`, which touches no file, moves to
`rigger_domain::config`. `ProjectExtractor::of`, `store_fingerprint`, `open_store` and `read_head` take the declared
extractors. `declared_extractors`, which loads them and says what is wrong with them, moves to `src/code_store.rs`.
The root calls it at each open and holds no answer between two, so a changed declaration is in force when it is now.
`DirectoryHead` and `Symbols::in_directory` leave production code for a fixture under `tests/common/fixtures/`, which
the grounder's tests and the conductor's compile by path, as they do the other fixtures.

**The corpus is read by the config adapter.** `CanaryItem` and `parse_item` move to `rigger_domain::canary`. The
directory is read by the new `rigger_config::canary_corpus`, which `src/cli/eval.rs` calls, and the corpus is handed to
the canary run. Messages and order are unchanged.

**The conductor asks the worktree interface.** `History`, the domain's interface for what a tree holds, gains two
questions, and `GitTrees`, its one implementor, answers them from the disk.

| Question | Answer | Asked by |
|---|---|---|
| `resolved(dir)` | The path with its links resolved, or none where nothing stands | `remove_or_say`, `same_path`, `canonical_dir` |
| `file_in(dir, path)` | The bytes of a regular file as it stands, or none. Nothing that is not a regular file is opened | `land_refused`, `spec_path` |

One answer changes: a spec that stands and cannot be read counts as not there, where today it counts as there.

**The login-start interface is the domain's.** `LoginStart`, with `Entry`, `Program` and `Unlisted` which its methods
name, moves from `crates/rigger-os/src/login_start.rs` to the domain, beside `sleep_hold`. Its implementations and
`sweep` stay.

**What a term is nearest to is the domain's.** `nearest` and `nearest_line` move to `rigger_domain::lookup`. With them
goes what resolves a term against the graph's entity names, `crates/rigger-grounder/src/lookup/names.rs` and
`normalise`, which the combined lookup then names there, so the names are resolved by one rule. It has the lane
condition it has now. It matches by the automata of `fst`, which open nothing, so `fst` leaves `rigger-grounder` for
`rigger-domain`, still left out of a WebAssembly build, and `deny.toml` gives it to `rigger-domain` alone.
`rigger::lookup` gathers both halves.

**A server names the domain's modules in the domain.** `rigger-servers` names `rigger_domain::eventstore`,
`rigger_domain::progress_store` and `rigger_domain::grounder`.

**The values the root hands a server have the domain's shapes.** `Parts`, `WordParts` and `Part` move to
`rigger_domain::lookup`, beside `Lookup`. `Instance`, `StoreIdentity` and `Writer`, with their methods and the
`is_stale` that one of them asks, move to the new `rigger_domain::instances`, under the lane condition they have now.
The grounder still fills the first, and `registry` still reads and writes the file of the second. `rigger::registry`
gathers both halves, as `rigger::lookup` does. `rigger-servers` then keeps `rigger-grounder` and `rigger-persistence` for
its tests alone.

**Which dependencies between adapters stand.** An adapter may use another for a technical facility: a process, a lock
file, a SQLite connection, a store file. It may not go to another for a rule of the domain, or for a decision or a value
that the root could hand it, and the shape of a value is no facility. After this spec these stand, and no other:

| Adapter | Uses | For |
|---|---|---|
| `rigger-agent-host` | `rigger-os` | Child processes and their reaping, a spawn's files, the home directory, whole lines on stderr |
| `rigger-gates` | `rigger-os` | The shell a gate runs in, and the machine's build slots |
| `rigger-graph` | `rigger-persistence` | The SQLite opener and the lock file |
| `rigger-grounder` | `rigger-code-store` | The files of the code store, and the walk of a project |
| `rigger-grounder` | `rigger-os` | The process of a declared extractor, whole lines on stderr |
| `rigger-persistence` | `rigger-os` | The home directory, whether a process or a clone is still there |
| `rigger-servers` | `rigger-os` | The process on a port, a reaped child, a spawn's files, escaped XML, whole lines on stderr |
| `rigger-worktree` | `rigger-os` | The process of git, reaping, a spawn's files, the home directory, who owns a file |

The root depends on every adapter. The wrappers in `deny.toml` are this list.

### The checks

**The inner rings.** `OUTSIDE_MODULES` is removed. One list, `REACHES_OUTSIDE`, names the crates that may reach
outside: the root, `rigger-agent-host`, `rigger-code-store`, `rigger-config`, `rigger-gates`, `rigger-graph`,
`rigger-grounder`, `rigger-os`, `rigger-persistence`, `rigger-servers` and `rigger-worktree`. Every other member the
workspace manifest names is held, so a new crate is held until it is listed, and a forgotten row fails the build and
never passes it. A held crate's production code:

- names none of `std::env`, `std::fs`, `std::net`, `std::os` and `std::process`;
- asks none of the questions of `std::path::Path` that `crates/rigger-domain/clippy.toml` refuses. The audit reads
  their names from that file. A call matches with no argument, and a path such as `Path::exists` matches as written;
- has no normal or build dependency on a listed crate, whatever `deny.toml` allows;
- has no normal or build dependency on a library that `HELD_LIBRARIES` does not give it, so a new one that reads files
  or the network is refused until somebody lists it.

| Held crate | Its libraries |
|---|---|
| `rigger-domain` | `fst`, `regex`, `rustc-hash`, `serde`, `serde_json`, `serde_path_to_error`, `thiserror`, `yaml_serde` |
| `rigger-conductor` | `ring`, `serde`, `serde_json` |
| `rigger-console`, `rigger-console-wasm` | `serde`, `serde_json` |

A listed crate has no normal or build dependency on another listed crate that `deny.toml` does not give it. A
dependency under a target's condition counts as any other. A listed crate that reaches nothing outside fails as a stale
row, and so does a library that its crate does not depend on.

**The adapters.** `ADAPTERS`, with its row type and `COMPOSITION_ROOT`, is removed. The audit reads from the tree:

- An adapter is a type of a listed crate for which that crate implements a public trait of `rigger-domain`.
  Production code of another crate that depends on it may not name it, unless it is the root package's.
- The same holds for a public free function of a listed crate that returns a domain interface as `dyn`, or a type of a
  library that `deny.toml` gives to named crates. A crate that `deny.toml` gives the library to may call the second.
- A public trait that a listed crate declares and implements on a type of its own may not be named by another crate, the
  root among them: such an interface is declared in the domain. A trait that a listed crate implements on a type of the
  domain's adds a method to that type. It passes and stays where it is, as `AcquireSlot` does.

What is refused is found however it is named: through a re-export, and under another name given by `use .. as`.

**The core lane.** The purity audit walks the module declarations from every member's `src/lib.rs`, with the reader of
declarations that the boundary audit has. A file is in the core lane when neither its declaration nor one above it
needs `store` or `test`. Every such file is held, and the audit fails when it finds none. It reads production code, so an
inline test module is left out, and a grouped import, `use std::{fs, io};`, is refused as the plain one is.
`docs/audit/core-lane-purity.json` and `tests/common/audit_record.rs`, which only reads it, are deleted. In
`rigger-code-store`, `format` and `sync_dir` get the lane condition `code` and `published` have, since every user of
them has it.

**The wrappers.** With its last reason gone, each entry is removed in the piece that removes the reason, which the
check demands. `deny.toml` then gives `rigger-graph`, `rigger-worktree`, `rigger-gates` and `rigger-config` to the root
alone, and the other adapters as the table of what stands says. No exception is added to any check.

## Constraints

- No event type, command, flag, key or gate is added, and no library is new to the workspace. What the log, the graph,
  git, the terminal and an agent are given is unchanged, save the one answer stated in the Design.
- Nothing is handed on from an old path inside the workspace. The root's facade keeps the public paths it has, except
  `Validate`, `Deps::check_emit` and `EmitGuard`, which are removed, and the corpus loader, which is reached as
  `rigger::canary_corpus`.
- A test that builds an adapter directly stays as it is: the audits read production code, and the check of
  dependencies leaves dev-dependencies out.
- A fixture that several crates compile by path names only what each of them can name, by its dev-dependencies and the
  aliases its build declares.
- Each derived audit has a test over written source that fails for each thing it refuses, and a test that the walk of
  the real tree is not empty.
- Both lanes build and pass: the default one, and `sh .rigger/gates/lanes.sh core`. CI runs the second weekly, so the
  hand-back says it ran.
- The gates select tests by changed file. Where a piece changes what another crate's tests compile, the builder runs
  that crate's tests once, and the hand-back gives the counts.
- Comments, doc links, `docs/architecture.md` and the messages of the audits name an item where it now is.
- Hyphens, not em dashes.

## Done when

- [ ] The emit guard stands in `rigger_domain::emit_guard`, its payload shapes in `rigger_domain::contextgraph::payload`,
  and the conductor, the servers and the root call it there. `Deps::check_emit` and `EmitGuard` are removed, and
  `rigger-servers` is no wrapper of `rigger-graph`. This criterion OWNS `crates/rigger-graph/src/contextgraph/mod.rs`,
  the two new modules, and every binding of `check_emit`. Proved by the guard's own tests, which move with it and
  change no assertion, by the tests of `rigger-conductor` and `rigger-servers`, and by the `dependencies`
  gate.

- [ ] A `Server` with no repository starts with `NoRepository`, and `rigger-servers` names nothing of `rigger-worktree`,
  in its code, its `Cargo.toml` or `deny.toml`. This criterion OWNS `NoRepository` and the default of `Server`. Proved by
  a table-driven test of each answer of `NoRepository`, a run whose base names an item among them, and by the tests of
  `rigger-servers`.

- [ ] `config_store::load` and `load_with_gate_requirements` are handed what resolves a gate's requirements, and
  `rigger-config` names nothing of `rigger-gates`. This criterion OWNS the two loads, every caller
  of them, and the three types and the function type in `rigger_domain::gate`. Proved by a test that a
  resolver which refuses stops the load with today's message and after every other refusal, and by `tests/cli.rs`.

- [ ] The grounder is handed the declared extractors and names nothing of `rigger-config`, and no production code of it
  builds `DirTreeSource`. This criterion OWNS `facts.rs`, the move of `parse_workflow` out of `config_store.rs` into
  `rigger_domain::config`, `src/code_store.rs` and the fixture for `DirectoryHead`. Proved by a test that a declaration
  changed between two opens of the store is in force at the second, by a test that a malformed one is said as today, and
  by the tests of `rigger-grounder` and `rigger-conductor`.

- [ ] The canary corpus is read by `rigger_config::canary_corpus`, and `crates/rigger-conductor/src/canary_store.rs`
  names no file. This criterion OWNS that reading, and `CanaryItem` and `parse_item` in `rigger_domain::canary`. Proved
  by three tests written against today's loader before it moves, which then pass with nothing changed but the paths they
  name: a missing directory is refused with the message that names it, an item that does not parse with the message that
  names its file, and items whose files sort otherwise come in the order of their ids. The test of `parse_item` moves
  with it.

- [ ] The conductor asks `History::resolved` and `History::file_in` and nothing of the disk. This criterion OWNS the two
  questions, their answers in `GitTrees`, and the five places that ask. Proved by a test of `GitTrees` over a real
  directory, with a link, a missing path, a directory and a FIFO that is never opened, by
  `tests/land_refused_names_its_paths_periphery.rs`, and by a row added to
  `the_spec_line_names_the_recorded_path_only_where_the_agents_tree_holds_a_file_there`
  (`crates/rigger-conductor/src/conductor/tests.rs:29490`): a spec that stands in the tree and that nobody may read counts
  as not there.

- [ ] `rigger-servers` names nothing of `rigger-grounder` or `rigger-persistence` outside its tests, and is a wrapper of
  neither in `deny.toml`. This criterion OWNS `nearest`, `nearest_line`, the resolving of names and the three shapes of
  `Parts` in `rigger_domain::lookup`, the move of `fst`, `rigger_domain::instances`, and the imports of
  `crates/rigger-servers/src/lib.rs`. Proved by the tests of `rigger-grounder`'s lookup and of `registry`, which change
  no assertion, and move where they test what moved, by the tests of `rigger-servers`, and by the `dependencies` gate.

- [ ] The boundary audit holds every workspace member off the outside unless `REACHES_OUTSIDE` lists it, and to the
  dependencies the lists give it. This criterion OWNS `REACHES_OUTSIDE`, `HELD_LIBRARIES` and the removal of
  `OUTSIDE_MODULES`. Proved by tests over written source: a member that no list names and that reads a file, one that
  asks `Path::exists`, one that depends on a listed crate, one that depends on a library not listed for it, a listed
  crate that depends on another which `deny.toml` does not give it, a listed crate that reaches nothing and a listed
  library that its crate does not depend on each fail, and the tree passes.

- [ ] The boundary audit derives the adapters, their constructors and the interfaces declared outside the domain, and
  `LoginStart` is the domain's. This criterion OWNS the removal of `ADAPTERS` and the move of `LoginStart`. Proved by
  tests over written source: a second adapter that names a first, a server that calls a constructor and a caller of an
  interface that an adapter declares each fail. So do a root file that names an adapter's own trait, an adapter named
  through a re-export, and one renamed with `use .. as`. The root passes under the first two rules, a test under all
  three, and a caller of `AcquireSlot` passes. The tree passes.

- [ ] The purity audit derives the files of the core lane, and `docs/audit/core-lane-purity.json` is gone. This
  criterion OWNS `tests/core_lane_purity_audit.rs`, the deletion of `tests/common/audit_record.rs`, and the lane
  condition of `format` and `sync_dir`. Proved by tests over written source: a new module with no lane condition that
  names `std::fs` fails, one that imports it in a group, `use std::{fs, io};`, fails, and the same module under `store`,
  under a gated parent or for tests passes, as does one that names it in an inline test module alone; and by the core
  lane.

## Notes

- **Landing order.** The first seven stand on nothing but this: the third lands before the fourth, which edits the same
  file. The eighth needs the fifth, the sixth and the seventh, whose libraries it lists as they then are. The ninth needs
  the second, the fourth and the eighth, whose list it reads. The tenth needs nothing. Each list is tightened only after
  what it would catch is turned.
- **Cut point.** After the seventh criterion. If this is built as two specs, the first is the turning of the
  dependencies, and the second is the checks.
- `rigger-agent-host`'s re-export of `rigger_persistence::eventstore`, with its dependence on that crate, is mended before
  this spec is built, so the table of what stands does not have it.
- Lines are cited as they stand on the main line at `e9a26832da`. Runs in flight change `conductor.rs`, `mcpserver.rs`
  and the tests, so an anchor may have moved by a few lines; the named item decides.
- The check of dependencies is run with `-D unused-wrapper`, so an entry left standing after its edge is gone fails it.
- Three lists are kept by hand: `REACHES_OUTSIDE`, `HELD_LIBRARIES` and the wrappers of `deny.toml`. Which crate is an
  adapter, which library is pure and which adapter may use another are decisions, and can be read nowhere in the tree.
  They are safe because a missing row refuses, and a stale row is refused too.
- A Clippy rule cannot hold the conductor as it holds the domain. Its tests read files, a Clippy list has no scope for
  tests, and no `allow` is permitted.
- The spec lint's totals in `tests/spec_lint.rs` are pinned again in the commit that adds this spec.

## Out

- The conductor's clock and its sleeps. The rule here is files, git, gates and the store.
- The external crates the core lane may not reach. The weekly WebAssembly build checks those.
- An implementation of a domain trait that a macro writes. The audits read source as it is written.
