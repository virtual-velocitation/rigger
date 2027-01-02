# 254: The graph's SQL file is split by what it holds

## Goal

The engineering principles ask for one module per responsibility, and for a name that says exactly what the thing
holds. `crates/rigger-graph/src/contextgraph/sqlite.rs` breaks both. It is named for the store. It also says what
each event means to the graph, and holds the rebuild, the catch-up and the appender, which keep the file with the log.
So a reader who wants the rebuild looks in a file that does not say it is there.

The promise: each part stands in a file named for it, and nothing rigger does changes.

The reason is that the file holds several things, and never that it is long. No limit on a file's size is added.

## What exists today

Lines are of production code.

| What the file holds | Lines |
|---|---|
| The file itself: its schema, its migrations, its transaction, its reads and prunes | 1,058 |
| The rebuild: its lock, its shadow file, its swap (`Projector::rebuild`, `:690`) | 803 |
| The catch-up, and the seeding of its cursor (`Projector::catch_up`, `:1023`) | 346 |
| The appender: how an append's own events are folded, and what it waits for and answers (`guarded`, `:1161`) | 256 |
| What each event means to the graph (`fold_event`, `:2977`) | 464 |
| Which positions of the log the file has folded, and the one step that folds one (`decide_step`, `:2135`) | 359 |

- The parts stand on each other in one direction: the file under all, then the meaning of an event, then the
  positions, then the catch-up, which the appender uses, and the rebuild, which uses neither and which neither uses.
  So each can be a module with no cycle.
- In production code only the root crate calls in: `src/cli/setup.rs`, `src/cli/hygiene.rs` and `src/cli/mod.rs`. The
  tests of `rigger-conductor`, `rigger-servers` and the root crate call too, most of them `Projector` alone.
- The payload shapes the fold reads are private to `crates/rigger-graph/src/contextgraph/mod.rs`, which a module under
  it may name.

## Design

**The modules.** Each row uses rows above it only.

| Module of `contextgraph` | Holds |
|---|---|
| `sqlite` | The file: schema, migrations, the one transaction frame, `Projector` and what it is opened with, its reads and prunes |
| `sqlite::event_fold` | What each event means to the graph: the nodes and edges it makes, changes and ends |
| `sqlite::log_position` | Which positions the file has folded or passed over, its cursors, and the one step that folds a position once |
| `sqlite::catch_up` | The catch-up, and the seeding of its cursor |
| `sqlite::appender` | The appender: `RecordFold for Projector`, `guarded`, `fold_by_calls`, the waiting its ceiling bounds, and its texts |
| `sqlite::rebuild` | The rebuild: its lock, its source, the shadow file, the check that no record is lost, the swap |

The five stand under `sqlite` because each is SQLite's, and so that they read what is private to it. Nothing private to
`sqlite` is opened to the rest of the crate. What an event means is written as SQL in the caller's transaction, so
taking it to the domain would be a new mechanism and not a move.

**Some of what the catch-up uses stays in `sqlite`**, or the two would need each other. `Inert` stays beside
`FrameError`, which carries it. `CatchUpLog`, `FOLD_LOCK_CEILING`, `with_log`, `with_store_identity` and
`with_lock_ceiling` stay, since they are what a `Projector` is opened with. So do `remove_if_present` and `failed_at`,
which more than one module uses. The cursors of the rebuild and of the catch-up are both in `log_position`, since each
of the two reads the other's.

**The appender is no part of the catch-up.** It folds an append's events by the catch-up's calls where it can, and
directly where it cannot. `older_than` and `on_the_run_stream`, which both use, stand in `catch_up`. `columns_of` and
`sql_text` stand in `rebuild`, with the check that no record is lost, which alone calls them.

**The public names that move:**

| To | Names |
|---|---|
| `sqlite::rebuild` | `RebuildSink`, `RebuildSource`, `RebuildProgress`, `RebuildLock`, `REBUILD_IN_PROGRESS`, `Rebuilt`, `StaleCopy`, `stream_past`, `stream_source`, `pruned_copy` |
| `sqlite::catch_up` | `CatchUp`, `Seeding`, `CATCH_UP_HORIZON`, `PositionSink`, `PositionSource`, `StampLookup`, `stream_positions`, `causes_once_seeded` |
| `sqlite::log_position` | `PassedOver`, `PAYLOAD_REJECTED`, `rejection`, `FOLD_BATCH` |

`Projector` with every method on it, `PruneStats`, `PROJECTION_VERSION` and `Inert` keep their paths. `event_fold` and
`appender` have no public name, so they alone are private modules.

**A move is a move.** An item goes whole, with its doc comment. What changes in it is the path of a name, and
whether others may see it. No signature changes. An item that only its own file named is opened to the modules that
name it and no further: `pub(super)`, and never `pub`.

**The old path is gone.** No module hands on a name that another now holds. Every caller names the new path in the
same piece. `src/lib.rs` does not change, since the new modules are reached through `sqlite`.

**A test goes with the code it tests**, under its own name. Where one calls several modules, it goes to the one whose
behaviour its name states. A helper that the tests of one module use goes with them. One that several use stands once,
in a module of the crate that only tests compile.

## Constraints

- No body of a function changes but in the paths it names. What the log, the graph, git and the terminal are given
  is the same.
- No test is added, removed or renamed, and no assertion changes.
- The gates' selection does not run the tests of `rigger-conductor` or `rigger-servers`, which compile a fixture this
  changes. So the builder runs once, besides the gates, the tests of `rigger-graph`, `rigger-conductor` and
  `rigger-servers`, and the root crate's test files this changes. The hand-back gives their counts.
- No crate, dependency, event type, command, flag, key, gate or audit rule is added.
- The new modules are under `sqlite` and so under its lane condition. Both lanes build and pass: the default one, and
  `sh .rigger/gates/lanes.sh core`. CI runs the second weekly, so the hand-back says it ran.
- Comments, doc links and `docs/architecture.md` name an item where it now is. Specs, evaluations and audits of the
  past keep what they say.
- Hyphens, not em dashes.

## Done when

- [ ] The graph's SQL file is split into `sqlite`, `sqlite::event_fold`, `sqlite::log_position`, `sqlite::catch_up`,
  `sqlite::appender` and `sqlite::rebuild`, each holding what the Design gives it. This criterion OWNS
  `crates/rigger-graph/src/contextgraph/sqlite.rs`, the files `event_fold.rs`, `log_position.rs`, `catch_up.rs`,
  `appender.rs` and `rebuild.rs` in the directory beside it, and every caller of what moved. It is one piece, because
  a part that had moved alone would leave its callers naming two homes that the next part changes again. Proved by the
  workspace compiling in both lanes, by the gates, and by the tests of `rigger-graph`, `rigger-conductor` and
  `rigger-servers` and the root crate's test files this changes, which the builder runs once and counts in the
  hand-back. All pass with no test changed but for paths. The reviewer reads in the diff that no name is handed on
  from its old path, and that no body changed.

## Notes

- Lines are cited as they stand on the main line at `8ca5bc38d4`.
- **Specs in flight.** Neither live branch changes `sqlite.rs` or its tests, so this can start at once.
  - 244 (`rigger/item/244-the-knowledge-view-draws-the-map`) changes nothing in `crates/rigger-graph`. It changes two
    test helpers this changes too, `tests/common/cli.rs` and `tests/common/fixtures/fold.rs`, each in other functions.
  - 249 (`rigger/item/249-the-owner-corrects-an-account`) changes `crates/rigger-graph/src/contextgraph/mod.rs` beside
    it (`check_fold_payload`, `check_emit` and tests). This changes one doc link there, `:132`. It changes
    `src/cli/mod.rs` too, in other lines.
  - 250 changes `contextgraph/mod.rs` at most, and 251 `src/cli/mod.rs` and `src/cli/dashboard.rs`. Neither names
    `sqlite.rs`. 249's text cites `sqlite.rs:3015`, which will be in `event_fold.rs`.
- **The callers that change** are ten files: `src/cli/setup.rs`, `src/cli/hygiene.rs`, `src/cli/mod.rs`,
  `tests/compaction_generations_periphery.rs`, `tests/record_refold_periphery.rs`, `tests/common/cli.rs`, and
  `cursor.rs`, `fold.rs`, `ledger.rs` and `passed_over.rs` of `tests/common/fixtures/`. Every other file that names
  the module names `Projector` or another name that stays.
- No audit names `sqlite.rs` by its path. `ADAPTERS` of `tests/boundary_audit.rs` names the crate's directory, and
  `deny.toml` the crate. `docs/audit/core-lane-purity.json` lists `contextgraph/mod.rs`, which stays.
- `tests/cli.rs:163` uses the path of `sqlite.rs` as a name in a record. It opens no such file, and stays.
- Texts that change: the heads of `sqlite.rs` and of `contextgraph/mod.rs`.

## Out

- The worktree file and the MCP server's file, which hold several things too. Each is a spec of its own.
- `src/cli/mod.rs`, which is a work item of its own.
- `remove_if_present`, which `rigger-worktree` has one of too. Making it one is a change of code.
- A rule or a gate about where an item stands, or how large a file is.
