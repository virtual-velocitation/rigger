# 255: No caller names the store backend

## Goal

A project's record is kept in a local file or on a server. Which of the two is asked all over the command line: 30
places outside the choice itself ask it and branch on the answer. A third backend, which is agreed for later, would
have to be added at each of them, and the compiler would name only the few that match on every case. The rest would
take the new store for one of the two that exist.

The promise: the backend is named in one place. Everywhere else asks what it needs to know, and a caller that asks
which backend it is does not compile, whether it asks the selection, a flag's kind or the identity the registry holds of
a store. A new backend is then one adapter, one case and one set of answers, and the compiler names each question it has
not answered.

## What exists today

- `StoreSelection` (`src/cli/mod.rs:447`) has a case for each backend, and `is_sqlite` beside them (`:457`). Every file
  under `src/cli/` is a child of that module, so each sees both.
- `StoreKind` (`:234`) is the same pair as a flag or the configuration names it.
- 30 places outside the selection's own methods and `resolve_store` (`:955`) ask one of them, or ask it of the
  registry's `StoreIdentity`. What they want to know:

| They want to know | Places |
|---|---|
| Whether old stream names are to be renamed first | `hygiene.rs:73`, `:109`, `eval.rs:229`, `:308`, `critique.rs:278`, `run.rs:1403` |
| Where the record lives and what it is called | `mod.rs:1008`, `:1789`, `:1826`, `:2053` |
| Whether the record moved, or is one that can be | `onto.rs:143`, `:198` |
| How many derived events there are to delete, or why none can be | `hygiene.rs:92`, `:140`, `:285`, `:332`, `validate.rs:490` |
| Whether a reset moves records out of the log, and the archive they went to | `mod.rs:2950`, `hygiene.rs:1123`, `:1204`, `dashboard.rs:903`, `:926` |
| How to hand the store to another process | `relaunch.rs:455`, `:646` |
| How to open it, and whether it may be kept open | `mod.rs:2445`, `dashboard.rs:948`, `:1099`, `:1480`, `:1500` |
| What a rebuild of the graph reads of it, and what it tidies after | `setup.rs:1260` |

- Five more name the local case and ask nothing: `mod.rs:1345`, `:2140`, `:3899`, `dashboard.rs:1465`, `hygiene.rs:597`.
- Nine calls of `open_sqlite_store` (`mod.rs:503`) outside `resolve_store` open the file itself, for what the
  `EventStore` interface does not have.
- Nothing stops the next one. The adapter audit spec 256 derives lets the root package name any adapter, and
  `tests/store_resolution.rs:62` counts the openings of the log's file alone.

## Design

**One home.** `src/cli/store.rs` holds which store a command is on, where its record lives, and what may be asked of
it. Four files stand under it:

| File | Holds |
|---|---|
| `store/backend.rs` | The cases, which kind a flag, the configuration or `store.conn` names, and the choosing among them |
| `store/log_file.rs` | The answers of a record that is a file, and its upkeep |
| `store/server.rs` | The answers of a record on a server |
| `store/onto.rs` | The move of a record onto a server, which is `src/cli/onto.rs` today |

A move onto a server is the choosing of a store, so it belongs there.

**The questions.** Each is asked as a method of `StoreSelection`, or of `StoreLocation`, which goes there too.

| Question | A local file | A server |
|---|---|---|
| Bring the identity up to date (`migrate_identity_at`) | renames the old streams | nothing to rename |
| Where the record lives (`found_store_dir_in`, `on_its_record`, `set_to`, `store_identity`) | as today | as today |
| Whether its log is not there yet (`log_absent`, which `log_file` asks) | whether the file is missing | no |
| Where it moved (`moved_from`) | the server its mark names, or nowhere | nowhere |
| What `local_record` asks before a move onto a given server | the record, held and ready to be moved, or why it cannot be | that the clone is on that server already, or that only a local record is moved |
| `derived_held`: how many derived events rigger would delete | the count; 0 for an absent log | why it deletes none there |
| `delete_derived`, and `refuse_derived_delete` before it | deletes, and says what it did | the refusal of today |
| `moves_records`: whether a reset moves records out of this log | yes | no |
| The archive beside it (`joined_with_archive`, `archive_kept_out`) | as today | nothing to join and none kept out |
| `move_episodes`, and `refuse_episode_move` before it | as today | the refusal of today |
| `stays_open`: whether a store once opened may be read again | no: a reset may put another file there | yes |
| `store_to_read_on`: the store a reader goes on with, and whether it still is the record that was read | the file, opened for this asking and asked in that opening of each place given | the store the reader already keeps, with none opened for this, and yes |
| `read_at_once`: one read that does not wait to connect | the read | told to connect at once, its error naming the store as the project gave it |
| `of_instance`: the selection and the record of an instance in the registry | the file at its registered path | what the instance's own `.rigger` says |
| How it is handed on (`handed_env`, `StoreKind::flag`) | nothing; `sqlite` | its connection string; `kurrentdb` |
| `rebuild_reads`, and `tidied_after_rebuild` | the live selection and the file's stamps; then the derived delete and the indexes | its stream, with no stamp; then nothing |

**A missed question does not compile.** Inside the home the questions are one interface, private to it, and no method of
it has a default body. Each backend answers it once. The cases are an enum private to `store/backend.rs`, which has no
child module, and one function there matches them and hands back the answers. So neither `store.rs` nor the other files
under it can match on a case. A new backend builds only once it has an implementation, and that only once it answers each
question.

**Two kinds of place are given to `store_to_read_on`.** The last message, the last record of the meetings and the last
of the runs' meetings must still stand in the log. The last one of a type a reset moves may be gone: then the log has
come past its position and nothing stands there. What holds for the second kind is never taken for the first. On a
server neither is asked here: the reader goes on with the store its `KeptStore` keeps, and `Kept` checks that the last
record it read still stands.

**They are asked of the selection, and not of `EventStore`.** Most are asked before a store is open, and for a server so
that none need be: a count that is not there costs no connection. The domain asks none of them. And each method added to
the interface is written again in its 27 implementations, 22 of them stand-ins of tests.

**Why an answer and not a yes or no.** Where a caller needs a thing (a count, an opened store, a refusal), it is given
the thing. `log_absent`, `moves_records` and `stays_open` alone answer yes or no. Each says the one fact its caller acts
on, and the last two are apart because a later store may have one and not the other.

**The guard is the compiler.** `StoreSelection` and `StoreKind` are types whose one field is private to
`store/backend.rs`. No `is_sqlite` is left. `open_sqlite_store` and `open_server_store` are private to the home. So no
other file can name a case, match on one or open the log its own way. A test outside the home makes a selection by
`StoreSelection::a_file` and `StoreSelection::a_server`, which are `#[cfg(test)]` and so are not in the binary.

**`StoreIdentity` is closed in the same way**, in `rigger_domain::instances`, where spec 256 puts it. It is a type over an
enum private to the file it stands in, with the constructors `local(path)` and `shared(endpoint)`. They are public, since
the tests of several crates make one, and making one asks nothing. `log_identity` and `Instance::id` read the cases
beside it. The label the Fleet's list spells (`crates/rigger-servers/src/dash.rs:1111`) becomes a method there, and
`registered_path` answers the path of a local one. `of_instance` alone calls that.

**What the compiler cannot hide, the boundary audit refuses.** The adapters are public in their crate, since the root and
the tests open them. To the audit spec 256 derives, which reads tokens, one rule is added: inside the root package, an
adapter of `EventStore`, which is a type of a listed crate that implements that interface, is named in
`src/cli/store.rs` and under `src/cli/store/` alone. The same holds for a public free function of a listed crate that
returns `EventStore` as `dyn`, as `open_archive` does. What is refused is the name, wherever it stands: in an import,
whether plain, grouped or renamed, and in a path written in full where it is used, as
`rigger::eventstore::kurrentdb::Store::open(conn)` is today (`src/cli/mod.rs:971`). A glob names no adapter, and a name
reached through one does. So `pub use rigger_persistence::eventstore::*;` in `src/eventstore/mod.rs` passes as it is.
The family is read from the tree, so a new backend's adapter is held with no row, and no exception is listed.

- `Namespaced` implements `EventStore` and is no backend: it scopes whatever store it is handed, and depends on the
  interface alone. So it is the domain's, and moves from `rigger-persistence` to `rigger_domain::eventstore::namespace`,
  outside the family. Its paths stay, since `rigger_persistence::eventstore` offers all of `rigger_domain::eventstore`.
- The clone's progress store is a local file whatever the record is, and nine places open it as one. They go through
  `open_progress_backend`, which goes to the home and answers the interface.

**The corners.**

- *A store with no archive.* `joined_with_archive` answers as today: absent for a file with none beside it, and nothing
  missing for a server.
- *An absent log.* No question makes the file. It holds no derived event, has nothing to rename and moved nowhere.
- *A log a reset moved records out of.* It is still the log that was read: `store_to_read_on` takes a place a
  reset may have moved for one it held, as `HeldMeetings::is_of` does, and no other.
- *A clone on another clone's record.* `StoreLocation` keeps the record it names. The rename, the count, the delete, the
  archive and the registered identity are of that file; the lock, the graph and the progress are the clone's own.
- *A relaunch.* A flag is spelled and read from one table, so what a driver recorded before this is read as before.
  Where no flag was given none is written.
- *A `.rigger/store.conn` of today* means what it means today, in the same order of precedence.

## Constraints

- What a command prints, records, opens and ends with is as today, with one exception: on a server, `rigger setup` no
  longer renames streams in a local file left beside it. `migrate_identity_at` is unguarded there today
  (`src/cli/setup.rs:1239`), and no command reads that file while the server is set. A clone set back to it has them
  renamed by the next command that renames.
- A question that a server answers without being read opens no connection.
- No backend, method of `EventStore`, event type, command, flag, config key, crate or dependency is added.
- The form of the registry's file does not change, nor what `Instance::id` answers, which names that file.
- A test that goes with its code keeps its name, and its expected texts do not change. One that constructed a case
  takes `a_file` or `a_server`, and for `StoreIdentity` its constructors. One that matched on a case of `StoreIdentity`
  compares it with one it makes.
- The core lane and the default one build and pass. Hyphens, not em dashes.

## Done when

Landing order: 1 to 10. Each leaves every question of the later ones asked as it is today.

- [ ] Whether old stream names are to be renamed is asked in one place (`migrate_identity_at`). This criterion OWNS the
  six guards before its calls, in `cmd_reset`, `cmd_canary`, `cmd_playbooks`, `cmd_critique` and `run_cli`, which go,
  and the unguarded call in `rebuild_owed_graph`. It takes the selection. A table beside `migrate_identity_at` holds,
  over a local log with history under its directory's name and a project id: under the file its streams are renamed once
  and the decision recorded; under a server at an address nothing answers it returns at once and the file's streams
  stand; and an absent log is not made. A test through the built binary runs `rigger setup` with the store set to a
  server at an address nothing answers, and beside it a local log filed under the directory's name: the streams of that
  log are unchanged, and setup fails on reaching the server. It needs no container, since setup opens no connection
  before the rename.
- [ ] Which store a command is on and where its record lives stands in `src/cli/store.rs`, with `store/backend.rs`,
  `store/log_file.rs` and `store/onto.rs` under it (`StoreSelection`, `StoreKind`, `StoreLocation`,
  `found_store_dir_in`, `resolve_store`, `store_identity`, `store_conn_file`, `moved_from`, `joined_with_archive`,
  `migrate_identity_at`). This criterion OWNS the move of the selection, its precedence, the location, the resolvers of
  both, the openers, the fence's store, the reading of the archive and the identity migration out of `src/cli/mod.rs`,
  and of `src/cli/onto.rs` whole, with their tests. It is a move: no body changes but in paths, and `store_identity`
  becomes a method. The cases stay visible until the tenth. Proved by every test standing as it is but for paths, with
  the sites `PROJECT_STREAM_APPENDS` and `GRAPH_OPENS` list and the files `production_main_rs` reads named where they
  now are.
- [ ] Each question the home asks of its own store is answered by every backend, or the build fails (`local_record`,
  `log_absent`, `on_its_record`, `found_store_dir_in`, `moved_from`). This criterion OWNS the interface private to the
  home, `store/server.rs`, the one implementation for each backend, the one function that picks it, and those five
  places, each of which asks it in place of `is_sqlite` or a match that lets another store fall through. What
  `resolve_store`, `store_identity` and `set_to` answer goes behind it too. Each later criterion adds its own questions
  to it. The compiler is the proof that none is missed. What each answers today is held by the tests that stand, among
  them `tests/record_moves_onto_a_server_periphery.rs`, `tests/named_record_periphery.rs` and
  `tests/store_resolution_cli.rs`.
- [ ] How many derived events there are to delete, or why none can be, is the store's answer (`derived_held`,
  `delete_derived`, `refuse_derived_delete`). This criterion OWNS the five places that ask it, in `cmd_reset`,
  `reset_menu`, `derived_menu_line` and `bloat_advisory_for`, the opening in `reset_derived`, and the move of
  `delete_derived_events` and `reclamation_lines` to `store/log_file.rs`. A table beside `derived_held` holds: a log
  with seven, one with none, an absent one, which answers none and is not made, and a server at an address nothing
  answers, which answers why with no connection tried. The texts are those
  `derived_menu_line_on_a_server_backend_says_the_delete_does_not_run_there` and `tests/reset_derived_compaction.rs`
  hold.
- [ ] Whether a reset moves records out of the log, and the archive they go to, is the store's answer (`moves_records`,
  `joined_with_archive`, `archive_kept_out`, `refuse_episode_move`, `move_episodes`). This criterion OWNS the five
  places that ask it, in `joined_with_archive`, `reset_runs`, `episode_move_refusal`, `run_in_the_log` and
  `HeldMeetings::none_of`, each place spec 251 adds where the dash says whether it is over a server's record, found by
  reading `src/cli/dashboard.rs` at launch, and the move of `move_episodes` and `moved_lines` to `store/log_file.rs`.
  The stores a dash keeps open are the seventh's.
  `with_archived_episodes_reads_only_an_archive_file_beside_a_sqlite_log` and `episode_move_refusal_names_each_reason`
  hold the same rows and texts, and so do `tests/episodes_archived_periphery.rs`, `tests/console_runs_list_periphery.rs`
  and the tests spec 251 adds, as they stand.
- [ ] What a store is handed on by is its own to spell (`StoreKind::flag`, `handed_env`). This criterion OWNS
  `relaunch_args`, `relaunch_if_released` and `revive`, which is given what `handed_env` answers in place of a
  connection string, and the one table from which `eventstore_flag`, `store_backend_kind` and `flag` read a kind's name.
  A test holds that each kind's name is read back as that kind by the flag and by the configuration, and that another is
  refused by each in the words of today. `an_ending_driver_relaunches_itself_on_the_connection_it_drove` holds its rows.
- [ ] How a store is opened, and whether it may be kept open, is the store's answer (`stays_open`, `store_to_read_on`,
  `read_at_once`, `of_instance`). This criterion OWNS the five places that ask it, in `KeptStore::over_backend`,
  `HeldMeetings::store_at`, `dash_read_record` and `dash_attach_read`, and `dash_read_sqlite_stream_readonly`, which
  goes, since `with_project_store` already reads an absent log as empty. Those in `src/cli/dashboard.rs` are owned as
  spec 251 leaves them, found by reading that file at launch. The replay's throwaway log is opened by a function of the
  home. `a_servers_record_is_opened_once_and_again_only_after_a_failed_request` stands, and so do the tests spec 251
  adds beside it, one of which holds that the runs, what is owed, a run, the memory, the room, the messages and the
  state, each asked for twice, open the server once. So do `tests/dash_liveness_periphery.rs` and the attach tests of
  `tests/cli.rs`. A table beside `store_to_read_on` holds: the same log; one a reset moved out of it the last record
  that a reset may move; another put in its place; and one whose head is past the position of a record that must still
  stand, with no event there, which is not the log that was read.
  `a_record_replaced_while_nobody_asks_is_answered_as_a_fresh_dash_answers_it` in `tests/console_messages_periphery.rs`
  stands too, and gains that last row.
- [ ] What a rebuild of the graph reads of the record, and what setup tidies after, is the store's answer
  (`rebuild_owed_graph`, `rebuild_reads`, `tidied_after_rebuild`). This criterion OWNS the match in
  `rebuild_owed_graph`, whose two arms become one path, and the move of `delete_derived_once_rebuilt` and
  `index_records_once_rebuilt` to `store/log_file.rs`. Nothing is tidied of a record that moved. Proved by the rebuild
  tests of `tests/compaction_generations_periphery.rs` and `tests/record_refold_periphery.rs`, over a file and over a
  server, as they stand.
- [ ] The clone's progress store is opened in one place (`open_progress_backend`). This criterion OWNS the nine openings
  of `progress.db` in `cmd_progress`, `status_over`, `dash_read_progress`, `cmd_mcp`, `known_host`,
  `open_progress_backend` itself and the three of `src/cli/guard.rs`, and its move to `src/cli/store.rs`, where it
  answers a boxed `EventStore`. Where no such store is made today none is. Proved by the tests that stand, among them
  those of `tests/projections_stay_local.rs`.
- [ ] No file but the home can name a backend (`StoreSelection`, `StoreKind`, `StoreIdentity`, `Namespaced`). This
  criterion OWNS the cases made private to `store/backend.rs`, the removal of `is_sqlite`, the two constructors for
  tests, the openers made private, the closing of `StoreIdentity` with its constructors and methods, the move of
  `Namespaced`, and the rule added to the adapter audit. It is one piece, because the cases are private only once
  nothing outside names them. The compiler is the proof for the three types. A test reads back a registry file in
  today's form, with an entry on a local file and one on a server, and holds that each has the id it has today. The
  audit's tests over written source gain, in a file of `src/cli/` outside the home: a store adapter imported plainly, in
  a group spread over lines, under another name, by its module under another name, and by its whole path where it is
  called, with no import; `use rigger::eventstore::*;` with `sqlite::Store::open(..)` on a later line, reported at that
  line; and a call of `open_archive`, each reported; and `Projector` in the same kind of group, `Namespaced`, and an
  import for tests alone, none reported. `src/eventstore/mod.rs`, which re-exports the store adapters' modules by a
  glob, is not reported. In `src/cli/store.rs` and under `src/cli/store/` none is. One expectation changes: where
  `src/main.rs` opens the event store and passes, it is now reported. The root names every other adapter as before, and
  the tree passes.

## Notes

- Lines are cited as they stand on the main line at `e9a26832da`. Runs in flight change `src/cli/`, so they may have
  moved by a few lines at launch.
- **This lands after spec 256**, which derives the adapter audit this adds a rule to, and moves `StoreIdentity` and
  `Instance` to `rigger_domain::instances`. The audit's parts are named here as that spec names them.
- **This lands after spec 251**, which has the caller of `Kept` say whether it is over a server's record, and holds four
  things of a server alone. Spec 251 does not wait for this one, so the console's speed is not held behind it, and this
  spec changes the places that one adds: each that says so asks `moves_records`.
- The inline tests of `Namespaced` open the file store, so they stay in `rigger-persistence`, in a module only tests
  compile.
- `HeldMeetings::is_of` asks two methods of the file store that the interface does not have. The seventh criterion takes
  it into the home as the file's answer to `store_to_read_on`.
- The variable `KURRENTDB_CONN` is still named in `src/cli/relaunch.rs`, `src/cli/critique.rs` and the domain. It names
  a credential a driver was given and not which store it is on.
- `Projector` is the graph's own file, which is local whatever the record is, and is no store backend.
- An answer can still be misused: a caller could take an empty `handed_env` for a file, or ask an identity for its
  `registered_path`. No type refuses that, and the reviewer reads for it.
- Texts that change: the heads of the files that move, `docs/architecture.md:819`, and the comments that name
  `is_sqlite` in `tests/store_resolution_cli.rs`, `tests/reset_menu.rs` and
  `tests/reset_menu_identity_migration_periphery.rs`.

## Out

- Adding any backend.
- What the documents, the skills and the help text say of the two stores.
- Where the constant of `KURRENTDB_CONN` stands.
- The rest of `src/cli/mod.rs`, which is a work item of its own.
