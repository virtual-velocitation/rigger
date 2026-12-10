# 143 - reset --runs moves earlier runs' episodes to a second sqlite file

## Goal

Measured at f3eb0b04b on this repository's `.rigger/events.db`: the file is 656.9 MB. The run
stream's rows of the episodic types (`EPISODIC_TYPES`) are 390.2 MB in the 174 runs before the
current one and 63.3 MB in the prelude before the first `RunStarted`. The current run's are 2.5 MB.
`rigger reset --runs` (`reset_runs`) deletes no event from the log.

This spec moves that to: after `rigger reset --runs` on the embedded sqlite store with no driver
alive, the run stream's episodic rows positioned before the current run's first `RunStarted` are in
`.rigger/episodes.db` and gone from `.rigger/events.db`, and the log's file shrinks by what they
held. Four readers are settled: `rigger replay <run>` and `rigger stats --all` answer as before the
move, `.rigger/gates/evaluate.sh evidence` refuses an archived run by name and answers for the
current run as before, and `rigger validate`'s footprint names the archive's size.

OUT: the current run's episodes, finished or not; rows of non-episodic types; streams other than the
run stream; `progress.db`; git retention of the archive; a server-backed store; moving rows back
into the log; a `rigger reset` menu line; archiving at run start; and other readers.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | What this spec does with it |
|---|---|
| `EPISODIC_TYPES` (`crates/rigger-domain/src/retention.rs`) | The moved set, unchanged. |
| `derived_rows`, `type_list`, `COLS` (`crates/rigger-store-sqlite/src/eventstore/sqlite.rs`) | `derived_rows` becomes `typed_rows(&DERIVED_TYPES)`, and the move's predicate is `typed_rows(&EPISODIC_TYPES)` plus `AND position < ?2`. |
| `Store::delete_derived`, `bytes_on_disk`, `reclaim_space` | `Store::archive_episodes` sits beside `delete_derived`, and the reset reclaims through `reclaim_space` as `delete_derived_events` does. |
| `reclamation_lines` (`src/cli/hygiene.rs`) | Takes the mode's label, so both modes print one set of words. |
| `live_writer_facts`, `LiveWriterFacts::driver_dead`, `LiveWriterFacts::reasons` | The move runs only under `driver_dead()`, inside the probe's step lock, as `close_landed_units` does. |
| The `--derived` server-backend refusal in `cmd_reset` | Its reason, that a delete is a mechanic of the embedded log, is the move's skip line. |
| `footprint_report`, `store_and_backup_bytes` (`src/cli/mod.rs`) | The walk gains the archive's total and the report its category. |

**THE CUT, decided here.** `episode_cut(events) -> Option<Position>`, beside `current_run_start`
(`crates/rigger-domain/src/run.rs`), answers the position of the first `RunStarted` whose run id is
`runscope::current_run_id(events)`, over the whole-stream read `reset_runs` already makes. A
relaunch re-emits a `RunStarted` with the same id, so the first one bounds the whole current run. No
`RunStarted` answers `None`, and nothing is due. A run started after the read appends above the cut,
so a stale read only moves less. The stream's newest row is at or above the cut, so the append
cursor and its order guard are unchanged.

**THE MOVE, decided here.** `Store::archive_episodes(&self, archive: &Path, stream: &str, name:
&str, cut: Position) -> Result<Archived, Error>`, with `Archived { moved, due }`. `stream` is the
log's whole stream name (`StoreLocation::run_stream`) and `name` the one a namespaced read answers
(`conductor::STREAM`). `<due>` is the predicate over `stream = ?1` and `position < ?2`.

1. Count `<due>` on the log. At zero it answers `Archived { moved: 0, due: 0 }` and creates no file.
2. `Store::open(archive)` creates the file in write-ahead-log mode with the log's schema, and the
   handle is dropped. The log's connection then runs `ATTACH DATABASE ?1 AS archive`, holding the
   `Store`'s connection mutex from the attach to the detach.
3. A deferred transaction runs `INSERT OR IGNORE INTO archive.events (COLS) SELECT` the row with
   `?3` in place of `stream` `FROM main.events WHERE <due>`, counts `due` in the same snapshot, and
   commits. Deferred, it takes no write lock on the log while it copies.
4. An immediate transaction commits `DELETE FROM main.events WHERE <due> AND EXISTS (SELECT 1 FROM
   archive.events a WHERE a.position = events.position AND a.id = events.id)`, counted as `moved`.
5. `DETACH DATABASE archive` runs on every path, the error paths included.

The archive holds one project's one stream, so its rows carry the bare name: a raw read of it
answers what a namespaced read of the log answered, and the identity migration
(`migrate_project_identity`) leaves it as it stands.

**WHY TWO COMMITS, decided here.** Both files are in write-ahead-log mode (`open_connection`), and
under WAL SQLite commits each attached file on its own: the ATTACH documentation makes a transaction
atomic across files only outside WAL, and `vdbeCommit` (vdbe.c) uses its super-journal only in
rollback-journal modes. On a crash, one transaction holding the insert and the delete could commit
the delete alone. Two commits in this order lose no row and keep no state beyond the two files:

- Stopped before step 3 commits: the log is unchanged, and the archive holds no row of this pass.
- Stopped after step 3, before step 4 commits: each due row is in both files. Readers keep one copy
  (THE READERS). A rerun's insert ignores each row by its position, and its delete removes them.
- Stopped after step 4: done. A rerun finds nothing due.

The delete matches position and id, so an archive that holds another row at a due position (a
restored backup, or a log recreated beside an old archive) never costs a row: that row stays in
the log, and `moved` falls short of `due` in the printed line.

The guarantee relied on is that step 3's commit is on disk before step 4 begins. With
`synchronous=FULL` SQLite syncs the write-ahead log at each commit (per its documentation), the
bundled SQLite (rusqlite's `bundled` feature) is built with `SQLITE_DEFAULT_SYNCHRONOUS=2`, WAL
takes that default, no connection lowers it, and criterion 1 pins the value.

**IN RESET --RUNS, decided here.** The move runs inside `reset_runs`' closure after
`close_landed_units` and before `std::mem::drop(probe)`, so the step lock is held. A pure
`episode_move_refusal(selection, facts) -> Option<String>` decides; its lines open `reset --runs: `:

- Server-backed: `the episode move removes rows of the event log, a mechanic of the embedded
  .rigger/events.db store, so this server-backed log keeps its episodes`.
- Live (`!facts.driver_dead()`): `moved no episode row, since a run is live: {reasons}`, with
  `facts.reasons()` joined as `refuse_if_live` joins them. `--force-live` does not apply, the
  prune goes on and the reset exits 0, as `close_landed_units` leaves a live run alone.
- Otherwise `None`. The reset opens the log through `open_sqlite_store`, takes `bytes_on_disk`,
  runs the move with `loc.file(EPISODE_ARCHIVE)` and prints `moved {moved} of {due} episode row(s)
  of earlier runs to .rigger/episodes.db`, then `reclamation_lines("reset --runs", ..)` over
  `reclaim_space`. It reclaims even when nothing was due, so a rerun is the remedy for a failed
  reclamation, as with `--derived`.

A failed move ends the reset before the graph prune with `reset --runs: the episode move stopped:
{e}. Each due row is in the log, in .rigger/episodes.db or in both, and rerunning the reset
completes the move`, and a non-zero exit. `EPISODE_ARCHIVE` (`episodes.db`) is a constant beside
`EPISODIC_TYPES`. `RUNTIME_IGNORES` ignores it through `.rigger/*.db`, `-wal` and `-shm`.

**THE READERS, decided here.** One function in `src/cli/mod.rs`, `with_archived_episodes(db,
selection, live)`, answers `live` unchanged unless the selection is sqlite and
`Path::new(db).with_file_name(EPISODE_ARCHIVE).is_file()`, checked first, since `open_sqlite_store`
creates a missing file. It then opens the archive through `open_sqlite_store`, reads
`read_stream(conductor::STREAM, 0, Forward)` on it raw, and answers `merged_by_position(live,
archived)`: the two in position order, one row per position, the log's copy kept. `cmd_replay` calls
it after its `read_stream`, and `stats_lines` when `all`.

`.rigger/gates/evaluate.sh` refuses by name: in `run_slice`, after `lo` and `hi`, when
`Path(EVALUATE_DB).with_name("episodes.db")` is a file, it opens it with `open_read_only` and runs
`SELECT 1 FROM events WHERE position >= ? [AND position < ?] LIMIT 1`. The archive holds one
stream and positions are unique across the log, so no stream filter is needed. A row found calls
`refuse(f"run {run} is archived in {archive}")`. The header's Environment section names the file.

**THE REAPER, decided here.** None by design: rigger deletes no store file of its own accord. The
operator deletes `.rigger/episodes.db` (with its `-wal` and `-shm`) once replay of earlier runs is
no longer wanted, and the readers then answer from the kept rows. `rigger validate`'s footprint
names it: `store_and_backup_bytes`' walk gains a third total, the `EPISODE_ARCHIVE` files, and
`footprint_report` a category `episode archive` with no dead bytes and no hint.

**THE WORDS, decided here.** These say the move and stop saying the log loses nothing: the
`reset_runs` and `cmd_reset` docs, the prune line's second sentence (`Besides the episode move,
which prints its own lines, ...`, keeping `deletes no event`, `identity migration`, `DecisionMade`,
`prints its own line` and the opening through `compacted the graph file (reclaimed `), the
`Class::Kept` doc, architecture.md 5.1.3, `USAGE_TEXT`'s `reset --runs` entry before its last
sentence, and in `docs.rs` the reset-store skill's store list, `--runs` bullet and Anti-move
(deleting `episodes.db` whole is allowed) and `discipline_body`'s `reset --runs` paragraph.

**UNAFFECTED, accepted as read.** These read no moved row: `rigger stats` of the current run,
`status`, the MCP server, the console, `watch`, `owed`, peers and `prime` (`CARRY_OVER_TYPES`),
the start sweeps and adoption (`ADOPTION_TYPES`), `sight_unstable` (its closes are above the cut),
playbooks, model drift, `next_critique_attempt` (another stream), the graph fold (an episodic row
folds only its `applied` row), validate's `order_signatures` (a hole is not disorder) and
`progress.db`.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green. A unit finds code
  by its name. No interim tree carries an uncalled non-test function.
- No new event type, record, config key, verb, flag, cache or step-lock take site. The one new file
  is `.rigger/episodes.db`, and THE REAPER names its reaper.
- OS-agnostic: SQLite's ATTACH and file metadata only. `evaluate.sh` stays a POSIX sh gate script.
- `open_sqlite_store` stays the one sqlite constructor in `src/cli` (`tests/store_resolution.rs`).
- The move never deletes a row at or above the cut.

## Done when

- [ ] a test proves THE MOVE LOSES NO ROW: the table test
  `archive_episodes_moves_each_due_row_once_from_any_stopping_point` in `sqlite.rs`'s tests seeds a
  log with episodic and kept rows below and above a cut and a row of another stream. Rows, each file
  compared on its rows' (position, type, id, data, meta, valid_from, recorded_at, revision) ordered
  by position: a fresh move answers `moved` equal to `due` and to the count of due rows seeded, the
  archive holds those rows with the bare stream name, and the log holds the seeded rows less those;
  a rerun answers zero of zero and leaves both files' rows as they were; a temporary `BEFORE DELETE`
  trigger on the log raising ABORT makes the move answer `Err` with each due row in both files,
  which one transaction over both files fails, and `PRAGMA database_list` naming no `archive`, and
  with the trigger dropped a rerun answers `moved` equal to `due` with each row once in the archive;
  an archive row at a due position with another id stays, its log row stays, and `moved` is `due`
  less one; nothing due answers zero of zero and creates no file; an archive path that is a
  directory answers `Err` with nothing attached and the log's rows as they were.
  `a_store_connection_uses_write_ahead_logging_and_waits_on_a_lock` gains the assertion that
  `PRAGMA synchronous` is 2 on the connection and on a schema it attaches. This criterion OWNS
  `Store::archive_episodes`, `Archived`, `typed_rows`, the order and the synchronous assertion.
- [ ] a test proves RESET --RUNS MOVES WHEN NO DRIVER IS ALIVE: the table test
  `reset_runs_moves_earlier_runs_episodes_once_and_leaves_a_live_run_alone` in the new
  `tests/episodes_archived_periphery.rs` seeds, through `tests/common/episodes.rs`, a prelude, two
  earlier runs and the current run, each holding episodic and kept rows, with an empty registry.
  Each earlier episodic row's payload is larger than the log's `PRAGMA page_size`, so the delete
  frees its overflow pages. Rows, the log compared on its rows' (position, id, type) ordered by
  position: the first reset prints the moved line with `moved` and `due` equal to the count of
  episodic rows seeded below the cut, a line opening `reset --runs: compacted the log file` and a
  prune line naming the episode move, and the log holds the seeded rows less those; a second reset
  prints `moved 0 of 0`; a held step lock (`hold_step_lock`) prints the live line naming the step
  lock, leaves the log's rows as they were, creates no archive and still prints the prune line;
  `.rigger/episodes.db` made a directory prints the stopped line, exits non-zero, leaves the log's
  rows as they were and prints no prune line. The pure table
  `episode_move_refusal_names_a_server_backend_and_each_live_reason` in `hygiene.rs`'s tests and the
  table `episode_cut_is_the_current_runs_first_start` in `run.rs`'s tests (no `RunStarted`, one run,
  three runs, the current run relaunched, the current id also earlier) pin the rest. The
  `reset_runs` and `cmd_reset` doc words are accepted as read. This criterion OWNS `episode_cut`,
  `EPISODE_ARCHIVE`, `episode_move_refusal`, the move's call and lines in `reset_runs`, the
  `reclamation_lines` label, the prune line's words, the two docs and the Notes' test edits.
- [ ] a test proves THE READERS ANSWER THE SAME:
  `stats_all_and_replay_answer_the_same_after_the_episode_move` in `tests/cli.rs` drives two runs
  (`drive_baseline_run`), empties the registry, and compares `rigger stats --all` and `rigger replay
  <first run> --against HEAD` (`replay_diff_values`) before the reset, after it and after a second
  reset, and asserts the first reset's moved line names a count above zero. The table
  `merged_by_position_keeps_one_row_per_position_the_logs_first` in `src/cli/mod.rs`'s tests has
  rows for disjoint interleaved inputs, an overlap where the log's copy wins, and an empty archive.
  This criterion OWNS `with_archived_episodes`, `merged_by_position` and the two calls.
- [ ] a test proves EVALUATE REFUSES AN ARCHIVED RUN BY NAME:
  `evaluate_refuses_an_archived_run_and_answers_the_current_one` in the new
  `tests/evaluate_archived_run_periphery.rs` runs `sh .rigger/gates/evaluate.sh evidence` from this
  repository's root with `EVALUATE_DB`, `EVALUATE_PROGRESS` and `EVALUATE_STREAM` naming the
  `tests/common/episodes.rs` fixture's files and run stream. After the fixture's reset, an earlier
  run exits non-zero with stderr holding `run <earlier run> is archived in`, and the bytes of the
  current run's stdout are identical to the bytes it printed before the reset. It runs on Linux,
  where `python3` is present, and is ignored elsewhere. The header's Environment line is accepted as
  read. This criterion OWNS the `run_slice` check and the header line.
- [ ] a test proves THE OPERATOR IS TOLD:
  `footprint_report_measures_every_category_on_a_seeded_fixture_tree` seeds `episodes.db` and
  `episodes.db-wal` and expects the `episode archive` category at their summed size, and
  `store_and_backup_bytes_splits_live_store_files_from_dot_bak_backups` expects them outside the
  store total. `a_new_project_ignores_riggers_runtime_files_by_class_and_keeps_its_configuration`
  gains rows reporting `.rigger/episodes.db`, its `-wal` and its `-shm` ignored.
  `the_help_and_the_reset_store_skill_name_the_episode_archive` in
  `tests/episodes_archived_periphery.rs` reads `rigger --help`'s `reset --runs` entry, the committed
  `skills/rigger-reset-store/SKILL.md` and `skills/using-rigger/SKILL.md`, and asserts each names
  `.rigger/episodes.db` and that the reset-store skill says the operator deletes it. The renders are
  this tree's (`rigger docs`), and the docs freshness check passes. The `RUNTIME_IGNORES` doc
  bullet, the `Class::Kept` doc and architecture.md 5.1.3 are accepted as read. This criterion OWNS
  the third total, the category, the ignore rows, `USAGE_TEXT`'s sentence, the `docs.rs` words, the
  doc bullet, the `Class::Kept` doc and architecture.md 5.1.3.

## Notes

- **Concurrent**: the probe's step lock is held, so no `rigger run` starts. A courier appends above
  the cut. Step 3 holds no write lock on the log. Step 4 and the reclaim hold it as long as
  `--derived` does, inside the same busy timeout.
- **Disk**: the peak is about the log plus twice the moved bytes (the archive and its write-ahead
  log) until the detach. The reclaim's rewrite then passes through memory and `events.db-wal`.
- **Code risks**: a dead-driver sqlite `reset --runs` now prints the moved and reclamation lines,
  and one under `hold_step_lock` the live line, so a test fixing its whole stdout gains them.
  `reset_runs_pruned` (`tests/compaction_generations_periphery.rs`) must match
  `reset --runs: pruned`. The prior run's `SpawnRequested` in
  `reset_runs_closes_a_dead_landed_run_whatever_a_prior_run_left_unanswered` now moves, so its
  `assert_prefix_kept` compares kept rows. `reset_runs_over_a_stale_copy` pins the help entry's last
  line, and `the_committed_reset_store_skill_describes_the_derived_reset_as_the_delete`,
  `the_help_and_the_rendered_skills_state_that_the_guard_reads_liveness` and
  `the_committed_operator_documents_ship_the_derived_prunes_guidance` pin substrings the words keep.
  `each_reset_mode_sheds_only_its_own_accumulation_and_composing_them_does_exactly_both` seeds no
  due row and no free page, and `tests/boundary_audit.rs` gains no graph open and no stream append.

## Landing order

1. THE MOVE LOSES NO ROW with RESET --RUNS MOVES WHEN NO DRIVER IS ALIVE, as one unit, so
   `archive_episodes` lands with its caller. Until unit 2 lands, `replay` and `stats --all` of an
   earlier run read the kept rows only, so the operator's binary is refreshed only after unit 3.
2. THE READERS ANSWER THE SAME, and EVALUATE REFUSES AN ARCHIVED RUN BY NAME in parallel.
3. THE OPERATOR IS TOLD, after THE READERS, since both edit `src/cli/mod.rs`.

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`).
2. After landing, rebuild and install the binary and run `rigger setup` here. Before its first
   `reset --runs` here, check that `.rigger/`'s disk has twice the Goal's moved bytes free.
