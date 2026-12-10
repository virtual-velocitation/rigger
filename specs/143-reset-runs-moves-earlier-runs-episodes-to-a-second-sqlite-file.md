# 143 - reset --runs moves earlier runs' episodes to a second sqlite file

## Goal

At f3eb0b04b, this repository's `.rigger/events.db` is 656.9 MB, and the run stream's episodic rows
(`EPISODIC_TYPES`) hold 390.2 MB in the 174 earlier runs, 63.3 MB before the first `RunStarted` and
2.5 MB in the current run. `rigger reset --runs` (`reset_runs`) deletes none of them.

After this spec, `rigger reset --runs` on the embedded sqlite store with no driver alive moves the
run stream's episodic rows positioned before the current run's first `RunStarted` to
`.rigger/episodes.db`, and the log's file shrinks by their bytes. `rigger replay <run>` and
`rigger stats --all` answer as before, `.rigger/gates/evaluate.sh evidence` refuses an archived run
by name and answers for the current run as before, and `rigger validate` names the archive's size.

OUT: the current run's episodes; non-episodic rows; other streams; `progress.db`; git retention of
the archive; a move on a server-backed store; moving rows back; a log recreated beside an old
archive; a `rigger reset` menu line; archiving at run start; other readers.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | What this spec does with it |
|---|---|
| `EPISODIC_TYPES` (`crates/rigger-domain/src/retention.rs`) | The moved set, unchanged. |
| `derived_rows`, `type_list`, `COLS` (`crates/rigger-store-sqlite/src/eventstore/sqlite.rs`) | `derived_rows` becomes `typed_rows(&DERIVED_TYPES)`, and the move's predicate is `typed_rows(&EPISODIC_TYPES)` plus `AND position < ?2`. |
| `Store::delete_derived`, `bytes_on_disk`, `reclaim_space`, `reclamation_lines` (`src/cli/hygiene.rs`) | `Store::archive_episodes` sits beside `delete_derived`; the reset reclaims through `reclaim_space` as `delete_derived_events` does, and `reclamation_lines` takes the mode's label, so both modes print one set of words. |
| `live_writer_facts`, `LiveWriterFacts::driver_dead`, `LiveWriterFacts::reasons` | The move runs only under `driver_dead()`, inside the probe's step lock, as `close_landed_units` does. |
| The `--derived` server-backend refusal in `cmd_reset` | Its reason, that a delete is a mechanic of the embedded log, is the move's skip line. Its non-zero exit is not. |
| `footprint_report`, `store_and_backup_bytes` (`src/cli/mod.rs`) | The walk gains the archive's total and the report its category. |

**THE CUT, decided here.** `episode_cut(events) -> Option<Position>`, beside `current_run_start`
(`crates/rigger-domain/src/run.rs`), reads positions alone over `reset_runs`' whole-stream read: the
current run is the id of the highest-position `RunStarted`, and the cut is the lowest position among
the `RunStarted` rows with that id, as `run_slice` in `evaluate.sh` takes `lo`, so both agree. No
`RunStarted` answers `None`. A later start appends above the cut, so a stale read moves less. The
append cursor, the newest row by position, stays at or above the cut; if a log already holding
disorder has its highest revision moved, `append`'s order guard lets a later append reuse that
revision, and later moves leave that row in the log, counted in `due`: accepted, as no row is lost.

**THE MOVE, decided here.** `Store::archive_episodes(&self, archive: &str, stream: &str, cut:
Position) -> Result<Archived, Error>`, with `Archived { moved, due }`. `stream` is the log's whole
stream name (`StoreLocation::run_stream`), and `<due>` is the predicate over `stream = ?1` and
`position < ?2`. Rows keep it, so projects sharing one log file (`store_shared_by_three_projects`)
never meet on the archive's `UNIQUE(stream, revision)`, and `cmd_reset` runs `migrate_identity_at`
before either mode, so the archive holds migrated names only.

1. Count `<due>` on the log. At zero it answers `Archived { moved: 0, due: 0 }` and creates no file.
2. `Store::open(archive)` creates the file in write-ahead-log mode with the log's schema and is
   dropped. The log's connection runs `ATTACH DATABASE ?1 AS archive`, holding the `Store`'s
   connection mutex until the detach.
3. A deferred transaction, taking no write lock on the log, runs `INSERT OR IGNORE INTO
   archive.events (COLS) SELECT COLS FROM main.events WHERE <due>`, counts `due` in the same
   snapshot, and commits.
4. An immediate transaction commits `DELETE FROM main.events WHERE <due> AND EXISTS (SELECT 1 FROM
   archive.events a WHERE a.position = events.position AND a.id = events.id)`, counted as `moved`.
5. `DETACH DATABASE archive` runs on every path, the error paths included.

**WHY TWO COMMITS, decided here.** Both files are in write-ahead-log mode, where SQLite commits each
attached file on its own (the ATTACH documentation; `vdbeCommit` in vdbe.c), so one transaction
could commit the delete alone on a crash. Two ordered commits lose no row and keep no other state:

- Stopped before step 3 commits: the log is unchanged, and the archive holds no row of this pass.
- Stopped after step 3, before step 4 commits: each due row is in both files. Readers keep one copy
  (THE READERS). A rerun's insert ignores each row by its position, and its delete removes them.
- Stopped after step 4: done. A rerun finds nothing due.

The delete matches position and id, so an archive holding another row at a due position (a restored
backup, or a log recreated beside an old archive) costs no row: that row stays in the log, and
`moved` falls short of `due`. Step 3's commit is durable before step 4: under `synchronous=FULL` (2)
SQLite syncs the write-ahead log at each commit, and the bundled SQLite 3.46.0 keeps the source
default 2 of `SQLITE_DEFAULT_SYNCHRONOUS` and `SQLITE_DEFAULT_WAL_SYNCHRONOUS` (its build passes
neither) for both schemas, which no connection changes and criterion 1 pins.

**IN RESET --RUNS, decided here.** The move runs inside `reset_runs`' closure after
`close_landed_units` and before `std::mem::drop(probe)`, so the step lock is held and no read
transaction is open (`read_stream` collected its rows; `close_landed_units`' appends committed). A
pure `episode_move_refusal(selection, facts) -> Option<String>` decides. After either of its lines,
which open `reset --runs: `, the prune goes on and the reset exits 0: `reset --runs` refuses no
backend and no live run, unlike `--derived`, whose refusal exits non-zero.

- Server-backed: `the episode move removes rows of the event log, a mechanic of the embedded
  .rigger/events.db store, so this server-backed log keeps its episodes`.
- Live (`!facts.driver_dead()`): `moved no episode row, since a run is live: {reasons}`,
  `facts.reasons()` joined by `; ` as in `refuse_if_live`. `--force-live` does not apply.
- Otherwise `None`: with no cut the move is skipped silently; else the reset opens the log through
  `open_sqlite_store`, takes `bytes_on_disk`, runs the move with `loc.file(EPISODE_ARCHIVE)`
  (`episodes.db`, a constant beside `EPISODIC_TYPES`, ignored by `RUNTIME_IGNORES`' `.rigger/*.db`,
  `-wal` and `-shm`), prints `moved {moved} of {due} episode row(s) of earlier runs to
  .rigger/episodes.db`, then `reclamation_lines("reset --runs", ..)` over `reclaim_space`, which
  runs even when nothing was due, so a rerun remedies a failed reclamation, as with `--derived`.
- Failed: the move's error ends the reset before the graph prune with `reset --runs: the episode
  move stopped: {e}. Each due row is in the log, in .rigger/episodes.db or in both, and rerunning
  the reset completes the move`, and a non-zero exit.

**THE READERS, decided here.** `with_archived_episodes(db, selection, identity, live)` in
`src/cli/mod.rs` answers `live` unchanged unless the selection is sqlite and
`Path::new(db).with_file_name(EPISODE_ARCHIVE).is_file()` (checked first, since `open_sqlite_store`
creates a missing file). It then reads the archive's `read_stream(conductor::STREAM, 0, Forward)`
through `open_sqlite_store` and `Namespaced::new(&archive, identity)`, and answers
`merged_by_position(live, archived)`: both in position order, one row per position, the log's copy
kept. `cmd_replay` calls it after its `read_stream`, and `stats_lines` when `all`. On a log already
holding disorder the merge orders by position where the log read ordered by revision: accepted.

`.rigger/gates/evaluate.sh` refuses by name: `run_slice`, after `lo` and `hi`, opens
`Path(os.environ["EVALUATE_DB"]).with_name("episodes.db")` with `open_read_only` when it is a file
and runs `SELECT 1 FROM events WHERE stream = ? AND position >= ? [AND position < ?] LIMIT 1` with
its `stream`. A row found calls `refuse(f"run {run} is archived in {archive}")`, which, as every
refusal there, prints `evaluate: ` and the message to stdout and exits 1. The header's `EVALUATE_DB`
line adds that a copy taken while a run is live includes `episodes.db`, its `-wal` and its `-shm`.

**THE REAPER, decided here.** None by design: rigger deletes no store file itself. The operator
deletes `.rigger/episodes.db`, `-wal` and `-shm` once earlier runs' replay is no longer wanted, and
the readers answer from the log. `store_and_backup_bytes` gains a third total, `EPISODE_ARCHIVE`'s
files, and `footprint_report` a category `episode archive` with no dead bytes or hint.

**THE WORDS, decided here.** These say the move, not that the log loses nothing: the `reset_runs`
doc and its `the event log is untouched` comment; the prune line's second sentence
(`Besides the episode move, which prints its own lines, ...`, keeping `identity migration`,
`DecisionMade` and `prints its own line`); the `Class::Kept` doc; the `RUNTIME_IGNORES` doc bullet;
architecture.md 5.1.3's sentence that `--derived` is the one delete from a live stream;
`USAGE_TEXT`'s `it deletes no event` clause and a sentence before the entry's last; in `docs.rs`,
the reset-store store list, gaining an `episodes.db` bullet (delete it whole; deleting `events.db`
deletes it too), its `--runs` bullet, and `discipline_body`'s `reset --runs` and derived paragraphs
(`byte-for-byte` speaks of `--derived`). The Anti-move stays word for word.

**UNAFFECTED, accepted as read.** These keep their answers: `rigger stats` of the current run and
`watch` (each slices the current run), `status`, the MCP server, the console, `owed`, peers and
`prime` (`CARRY_OVER_TYPES`), the start sweeps and adoption (`ADOPTION_TYPES`), playbooks and model
drift (they fold no episodic type), `next_critique_attempt` (another stream), the graph fold (an
episodic row folds only its `applied` row) and `progress.db`. Changed and accepted: validate's
advisory reads `order_signatures` over the whole log, so on a log already holding disorder a
signature whose flagged or high-water row moved shrinks or clears; `sight_unstable` reads the newest
`RunReleased` unbounded, so a current run with no release of its own now counts its leading
unstamped closes, and the api-unstable hold can fire one close sooner.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green. A unit finds code
  by its name. No interim tree carries an uncalled non-test function.
- No new event type, record, config key, verb, flag, cache or step-lock take site. The one new file
  is `.rigger/episodes.db`, and THE REAPER names its reaper. No row at or above the cut moves.
- OS-agnostic: SQLite's ATTACH and file metadata only. `evaluate.sh` stays a POSIX sh gate script.
- `open_sqlite_store` stays the one sqlite constructor in `src/cli` (`tests/store_resolution.rs`).

## Done when

- [ ] a test proves THE MOVE LOSES NO ROW: the table `archive_episodes_moves_each_due_row_once` in
  `sqlite.rs`'s tests seeds episodic and kept rows below and above a cut and another project's run
  stream rows. Rows, each file compared on its rows' `COLS` ordered by position: a fresh move
  answers `moved` equal to `due` and to the due rows seeded, the archive holds them and the log the
  rest; a rerun answers zero of zero and changes neither file; a `BEFORE DELETE` trigger on the log
  raising ABORT makes it answer `Err` with each due row in both files (which one transaction over
  both fails) and `PRAGMA database_list` naming no `archive`, and a rerun without it answers `moved`
  equal to `due`, each row once in the archive; an archive row at a due position with another id
  keeps both rows and `moved` at `due` less one; nothing due answers zero of zero and creates no
  file; a directory at the archive path answers `Err` with nothing attached and the log unchanged.
  `a_store_connection_uses_write_ahead_logging_and_waits_on_a_lock` asserts `PRAGMA synchronous`
  reads 2, as does `PRAGMA archive.synchronous` with a WAL file attached as `archive`. This
  criterion OWNS `Store::archive_episodes`, `Archived`, `typed_rows`, the order and the pin.
- [ ] a test proves RESET --RUNS MOVES WHEN NO DRIVER IS ALIVE: the table
  `reset_runs_moves_earlier_runs_episodes` in the new `tests/episodes_archived_periphery.rs` seeds,
  through the new `tests/common/episodes.rs`, a prelude, two earlier runs and the current run, each
  with episodic and kept rows, an empty registry, and criterion 4's `progress.db`; each earlier
  episodic payload exceeds a page, so the delete frees overflow pages. Rows, the log compared on its
  rows' (position, id, type) ordered by position: the first reset prints the moved line with `moved`
  and `due` equal to the episodic rows seeded below the cut, a line opening
  `reset --runs: compacted the log file` and a prune line naming the episode move, and the log the
  seeded rows less those; a second reset prints `moved 0 of 0`; a held step lock (`hold_step_lock`)
  prints the live line naming it, keeps the log's rows, creates no archive and still prints the
  prune line; `.rigger/episodes.db` made a directory prints the stopped line, exits non-zero, keeps
  the log's rows and prints no prune line. `reset_runs_keeps_a_server_logs_episodes` there runs it
  with `KURRENTDB_CONN` from `common::fixtures::with_kurrentdb` (skipped with no container runtime)
  and expects the server-backed and prune lines, exit 0 and no `.rigger/episodes.db`. The tables
  `episode_move_refusal_names_each_reason` (`hygiene.rs`) and
  `episode_cut_is_the_current_runs_first_start` (`run.rs`: no `RunStarted`, one run, three runs, the
  current id started twice in and out of revision order, and before another) pin the rest. This
  criterion OWNS `episode_cut`, `EPISODE_ARCHIVE`, `episode_move_refusal`, the move's call and
  lines, the `reclamation_lines` label, the prune line's words, the `reset_runs` doc and comment
  (accepted as read), `tests/common/episodes.rs` and the Notes' edits.
- [ ] a test proves THE READERS ANSWER THE SAME:
  `stats_all_and_replay_answer_the_same_after_the_episode_move` in `tests/cli.rs` drives a first run
  with `drive_baseline_run(root, &["run"])`, reads its id with `common::cli::current_run_id_of`, and
  drives a second with `&["run", "--fresh"]`, as
  `a_fresh_run_launches_each_spawn_only_a_prior_run_ended` does, since a plain second run adopts the
  first (`adopted_run`). It commits the config as
  `replay_re_drives_the_trajectory_and_diffs_stats_without_touching_the_real_stream` does, empties
  the registry, and compares `rigger stats --all`'s stdout and the `review approved` and `gate runs`
  pairs `replay_diff_values` reads from `rigger replay <first run> --against HEAD` before the reset,
  after it and after a second reset, and asserts the first moved line counts above zero. The table
  `merged_by_position_keeps_the_logs_copy` in `src/cli/mod.rs`'s tests covers disjoint interleaved
  inputs, an overlap the log's copy wins, and an empty archive. This criterion OWNS
  `with_archived_episodes`, `merged_by_position`, the two calls and `drive_baseline_run`'s argument.
- [ ] a test proves EVALUATE REFUSES AN ARCHIVED RUN BY NAME:
  `evaluate_refuses_an_archived_run_and_answers_the_current_one` in the new
  `tests/evaluate_archived_run_periphery.rs` runs this repository's
  `sh .rigger/gates/evaluate.sh evidence` with `EVALUATE_DB`, `EVALUATE_PROGRESS` and
  `EVALUATE_STREAM` naming `tests/common/episodes.rs`' files and run stream. After the fixture's
  reset, an earlier run exits 1 with stdout holding `evaluate: run <earlier run> is archived in`,
  and the bytes of the current run's stdout are identical to those printed before the reset. It is
  ignored off Linux (`python3`). This criterion OWNS the `run_slice` check and the header's
  `EVALUATE_DB` line (accepted as read).
- [ ] a test proves THE OPERATOR IS TOLD:
  `footprint_report_measures_every_category_on_a_seeded_fixture_tree` expects an `episode archive`
  category at the summed size of seeded `episodes.db` and `episodes.db-wal`, and
  `store_and_backup_bytes_splits_live_store_files_from_dot_bak_backups` expects them outside the
  store total. `a_new_project_ignores_riggers_runtime_files_by_class_and_keeps_its_configuration`
  gains rows reporting `.rigger/episodes.db`, its `-wal` and its `-shm` ignored.
  `the_docs_name_the_episode_archive` in `tests/episodes_archived_periphery.rs` asserts that
  `rigger --help`'s `reset --runs` entry and the committed `skills/rigger-reset-store/SKILL.md` and
  `skills/using-rigger/SKILL.md` (this tree's `rigger docs` renders, so the docs freshness check
  passes) each name `.rigger/episodes.db`, and that the reset-store skill says the operator deletes
  it. The `RUNTIME_IGNORES` doc bullet, the `Class::Kept` doc and architecture.md 5.1.3 are accepted
  as read. This criterion OWNS the third total, the category, the ignore rows, `USAGE_TEXT`'s and
  `docs.rs`' words, the doc bullet, the `Class::Kept` doc and architecture.md 5.1.3.

## Notes

- **Concurrent**: the step lock keeps any `rigger run` from starting, and a courier appends above
  the cut. Step 4 and the reclaim hold the log's write lock as long as `--derived` does, inside the
  same busy timeout. `reset_runs` takes no rebuild lock, so a `rigger setup` running its derived
  delete and reclaim can meet the move: the side waiting past the busy timeout fails (the reset with
  its stopped or reclamation error line), no row is lost, and a rerun completes. Accepted.
- **Code risks**: a dead-driver sqlite reset now prints the moved and reclamation lines, and one
  under `hold_step_lock` the live line, so a whole-stdout test gains them, and `reset_runs_pruned`
  (`tests/compaction_generations_periphery.rs`) takes the line opening `reset --runs: pruned`, not
  the first `reset --runs: ` line. In `tests/reset_runs_closes_landed_run_periphery.rs` a prior
  run's `SpawnRequested` now moves, so `assert_prefix_kept` compares kept rows. The words keep what
  tests pin: the help entry's last line
  (`a_graph_db_lock_that_cannot_be_opened_is_named_by_setup_and_by_reset_runs_over_a_stale_copy`),
  each whole reset-store line naming `rigger reset --derived`, the Anti-move among them
  (`the_committed_reset_store_skill_describes_the_derived_reset_as_the_delete`), one such line per
  shipped doc (`the_committed_operator_documents_ship_the_derived_prunes_guidance`) and the liveness
  substrings (`the_help_and_the_rendered_skills_state_that_the_guard_reads_liveness`).

## Landing order

1. THE MOVE LOSES NO ROW with RESET --RUNS MOVES WHEN NO DRIVER IS ALIVE, as one unit, so
   `archive_episodes` lands with its caller. Until units 2 and 3 land, `replay` and `stats --all` of
   an earlier run read the kept rows only, and `USAGE_TEXT` and the `docs.rs` words say the log
   loses nothing: accepted, since the operator's binary is refreshed after unit 3.
2. THE READERS ANSWER THE SAME, and EVALUATE REFUSES AN ARCHIVED RUN BY NAME in parallel.
3. THE OPERATOR IS TOLD, after THE READERS, since both edit `src/cli/mod.rs`.

## Before launch (operator)

1. Add this spec and re-pin `spec_lint_self_clean_over_the_committed_corpus`'s totals in one commit.
2. Once landed, rebuild, install and run `rigger setup`. Before the first `reset --runs` here, check
   the disk has twice the moved bytes free (the archive and its write-ahead log).
