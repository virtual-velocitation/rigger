# 143 - reset --runs moves earlier runs' episodes to a second sqlite file

## Goal

At f3eb0b04b, this repository's `.rigger/events.db` is 656.9 MB, and the run stream's episodic rows
(`EPISODIC_TYPES`) hold 390.2 MB in the 174 earlier runs, 63.3 MB before the first `RunStarted` and
2.5 MB in the current run. `rigger reset --runs` (`reset_runs`) deletes none of them.

After this spec, `rigger reset --runs` on the embedded sqlite store with no driver alive moves the
run stream's episodic rows positioned before the current run's first `RunStarted` to
`.rigger/episodes.db`, and the log's file shrinks by their bytes. `rigger replay <run>` and
`rigger stats --all` answer as before, `.rigger/gates/evaluate.sh` refuses by name a run holding
archived rows and answers for the others as before, and `rigger validate` names the archive's size.

OUT: the current run's episodes; `progress.db`; git retention of the archive; a move on a
server-backed store; moving rows back; a reset menu line; archiving at run start; other readers.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | What this spec does with it |
|---|---|
| `derived_rows`, `type_list`, `COLS` (`crates/rigger-store-sqlite/src/eventstore/sqlite.rs`) | `derived_rows` becomes `typed_rows(&DERIVED_TYPES)`; the move's predicate is `typed_rows(&EPISODIC_TYPES)` (`crates/rigger-domain/src/retention.rs`, unchanged) plus `AND position < ?2`. |
| `Store::delete_derived`, `bytes_on_disk`, `reclaim_space`, `reclamation_lines` (`src/cli/hygiene.rs`) | `Store::archive_episodes` sits beside `delete_derived`; the reset reclaims through `reclaim_space` as `delete_derived_events` does, and `reclamation_lines` takes the mode's label, so both modes print one set of words. |
| `read_run`'s merge (`crates/rigger-domain/src/run/read.rs`) | Becomes `merged_by_position(preferred, other)` there: both in position order, one row per position, the preferred copy kept; `read_run` and THE READERS call it. |
| `store_and_backup_bytes`, `footprint_report` (`src/cli/mod.rs`) | The walk gains a third total, `EPISODE_ARCHIVE`'s files, and the report an `episode archive` category with no dead bytes or hint. |
| `Namespaced::prefix_for`, `Namespaced`'s `strip` (`crates/rigger-store-sqlite/src/eventstore/namespace.rs`) | The move matches the log by the prefix and writes the archive without it; the readers' log rows arrive stripped. |

**THE CUT, decided here.** `episode_cut(events) -> Option<Position>`, beside `current_run_start`
(`crates/rigger-domain/src/run.rs`), reads positions alone in `reset_runs`' whole-stream read: the
current run is the highest-position `RunStarted`'s id, and the cut is the lowest position of that
id's `RunStarted` rows, as `run_slice` in `evaluate.sh` takes `lo`. No `RunStarted` answers `None`.
A later start appends above the cut, so a stale read moves less. The append cursor stays at or above
the cut; a disordered log whose highest revision moves lets a later append reuse it (`append`'s
order guard), a row later moves leave in the log, counted in `due`: accepted.

**THE MOVE, decided here.** `Store::archive_episodes(&self, archive: &str, project: &str, stream:
&str, cut: Position) -> Result<Archived, Error>`, with `Archived { moved, due }`; `<due>` is the
predicate over `stream = ?1` (`Namespaced::prefix_for(project)` then `stream`) and `position < ?2`.
It alone strips the prefix on the way in: archive rows carry `?3`, the bare `stream`, so a mint
(`rename_stream_prefix`, on the log alone) leaves them readable. The archive is per project, even
for a shared log: it sits beside `events.db` in the owning root's `.rigger/`
(`StoreLocation::file`), which fixes every reader's identity (`StoreLocation::identity`), and the
move takes its owner's rows alone, leaving others' in the log (`store_shared_by_three_projects`).

1. Count `<due>` on the log. At zero it answers `Archived { moved: 0, due: 0 }` and creates no file.
2. `Store::open(archive)` creates the file (write-ahead-log mode, the log's schema) and is dropped;
   the log's connection runs `ATTACH DATABASE ?1 AS archive`, holding its mutex to step 5.
3. A deferred transaction, taking no write lock on the log, runs `INSERT OR IGNORE INTO
   archive.events (COLS) SELECT COLS FROM main.events WHERE <due>`, `?3` in place of `stream` in the
   select list, counts `due` in the same snapshot, and commits.
4. An immediate transaction commits `DELETE FROM main.events WHERE <due> AND EXISTS (SELECT 1 FROM
   archive.events a WHERE a.position = events.position AND a.id = events.id)`, counted as `moved`.
5. `DETACH DATABASE archive` runs on every path, the error paths included.

**WHY TWO COMMITS, decided here.** Both files are in write-ahead-log mode, where SQLite commits each
attached file alone (the ATTACH documentation; `vdbeCommit` in vdbe.c), so one transaction could
commit the delete alone on a crash. Two ordered commits lose no row and keep no other state: stopped
before step 3 commits, no row moves; stopped between the commits, each due row is in both files, the
readers keep one copy, and a rerun's insert ignores them and its delete removes them; stopped after
step 4, a rerun finds nothing due. The delete matches position and id, so an archive holding another
row at a due position or revision (THE ARCHIVE'S OWN LOG) costs no row: the log keeps it and `moved`
falls short of `due`. Step 3's commit is durable before step 4: `synchronous` is FULL (2) on both,
the bundled SQLite 3.46.0's default, which no connection changes (criterion 1 pins it).

**IN RESET --RUNS, decided here.** The move runs in `reset_runs`' closure after `close_landed_units`
and before `std::mem::drop(probe)`, so the step lock is held and no read transaction is open
(`read_stream` collected its rows and `close_landed_units` committed). A pure
`episode_move_refusal(selection, facts: &LiveWriterFacts) -> Option<String>` decides. After either
line (each opening `reset --runs: `) the prune goes on and the reset exits 0.

- Server-backed: `the episode move removes rows of the event log, a mechanic of the embedded
  .rigger/events.db store, so this server-backed log keeps its episodes`.
- Live (`!facts.driver_dead()`): `moved no episode row, since a run is live: {reasons}`,
  `facts.reasons()` joined by `; ` as in `refuse_if_live`. `--force-live` does not apply.
- Otherwise `None`: with no cut the move is skipped silently; else the reset opens the log through
  `open_sqlite_store`, takes `bytes_on_disk`, runs the move with `loc.file(EPISODE_ARCHIVE)`
  (`episodes.db`, a constant beside `EPISODIC_TYPES`, ignored by `RUNTIME_IGNORES`' `.rigger/*.db`),
  `loc.identity()` and `conductor::STREAM`, prints `moved {moved} of {due} episode row(s) of earlier
  runs to .rigger/episodes.db`, then `reclamation_lines("reset --runs", ..)` over `reclaim_space`
  even when nothing was due, so a rerun remedies a failed reclamation.
- Failed: the reset ends on `reset --runs: the episode move stopped: {e}. Each due row is in the
  log, in .rigger/episodes.db or in both, and rerunning the reset once the fault named above is
  cleared completes the move` and a non-zero exit, skipping the prune.

**THE READERS, decided here.** `with_archived_episodes(db, selection, live)` in `src/cli/mod.rs`
answers `live` unchanged when it is empty, the selection is not sqlite, or
`Path::new(db).with_file_name(EPISODE_ARCHIVE)` is no file (checked first: `open_sqlite_store`
creates a missing file). Otherwise it opens the archive with `open_sqlite_store` and reads
`read_stream(conductor::STREAM, 0, Forward)` with no `Namespaced`: its rows carry the bare name, as
the log's do after `strip`. It answers `merged_by_position(live, archived)`. An unreadable archive
fails the command with `the episode archive {path} could not be read: {e}; move it aside with its
-wal and -shm to read the log alone`. `cmd_replay` calls it after `real.read_stream`, `stats_lines`
when `all`. On a disordered log, the merge orders by position, not revision: accepted.

`evaluate.sh` refuses by name: `folded`, after its `slice_events` loop (log, then archive, as in
Rust), opens `Path(os.environ["EVALUATE_DB"]).with_name("episodes.db")` with `open_read_only` if a
file and, when `hi` is set, runs `SELECT 1 FROM events WHERE stream = 'run' AND position >= ? AND
position < ? LIMIT 1` (the bare name); an open range starts at the log's cut, which no move reaches.
A row found calls `refuse(f"run {run} is archived in {archive}; if another log wrote it, move it
aside with its -wal and -shm")` (stdout, exit 1), so `measure`, `evidence` and `run` (each through
`folded`) refuse; `check` and `emit` read a run file only. The header's `[run]` line gains the
refusal, its `EVALUATE_DB` line that a live run's copy includes `episodes.db`, `-wal` and `-shm`,
and `docs/evaluation/README.md`'s `measure` and `evidence` sentence the refusal.

**THE ARCHIVE'S OWN LOG, decided here.** An archive is valid only with the log and identity that
wrote it (a mint keeps both), and this one decision covers every member of the family of an archive
read against another log or identity: a restored or recreated `events.db`, a file copied in, an
unmigrated identity change and another project's stream in a shared file. Each is unsupported and
undetected, its remedy moving `episodes.db`, `-wal` and `-shm` aside. The move then loses no row,
evaluate refuses a bounded run holding a foreign row (a current one relaunched after another), never
an open one, and `replay` and `stats --all` answer wrong, silently merging foreign rows: accepted.

**THE REAPER, decided here.** None in rigger. The operator deletes `episodes.db`, `-wal` and `-shm`
once earlier runs' replay is no longer wanted, and every reader answers from the log: accepted.

**THE WORDS, decided here.** These say the move, not that the log loses nothing: the `reset_runs`
doc and its `the event log is untouched` comment; `cmd_reset`'s doc, whose `--runs` bullet and
composition paragraph gain the move, in two commits, before the prune; the prune line's second
sentence (`Besides the episode move, which prints its own lines, this prune deletes no event ...`,
keeping `identity migration`, `DecisionMade` and `prints its own line`); the test docs and messages
saying `--runs` deletes no event (`tests/reset_derived_compaction_periphery.rs`, `tests/cli.rs`,
`tests/obligation_fold_periphery.rs`); the docs of `reclamation_lines` and `LiveWriterFacts`;
`fold_event`'s `FileTouched` and `GateVerdict` arm comments; the `Class::Kept` doc; the
`RUNTIME_IGNORES` doc bullet; architecture.md 5.1.3's sentence that `--derived` is the one delete
from a live stream; the asides of `logged_site`, `Sidecar::site_of`, `mcpserver.rs` and the
context-management addendum's 2.1, now saying the log keeps every decision, lesson and finding; the
owned-store addendum's 5.7, naming `episodes.db` the embedded store's archive; `USAGE_TEXT`'s
`it deletes no event` clause and a sentence before the entry's last; in `docs.rs`, the reset-store
store list, gaining an `episodes.db` bullet (delete it whole; deleting `events.db` deletes it too,
and restoring `events.db` moves it aside), its opening (four files, two durable), `events.db` and
`--runs` bullets and `render_reset_store_skill`'s doc, and `discipline_body`'s `reset --runs` and
derived paragraphs (`byte-for-byte` speaks of `--derived`). The Anti-move stays word for word.

**UNAFFECTED, accepted as read.** These answer as before: `stats` of the current run and `watch`
(each slices it), `status`, the MCP server, the console, `owed`, peers and `prime`
(`CARRY_OVER_TYPES`), the start sweeps and adoption (`ADOPTION_TYPES`), playbooks and model drift,
`next_critique_attempt` (another stream), the graph fold (an episodic row writes only its `applied`
row) and `progress.db`. Changed, accepted: on a disordered log, validate's whole-log
`order_signatures` advisory shrinks or clears a signature whose flagged or high-water row moved;
`sight_unstable` reads the newest `RunReleased` unbounded, so an unreleased current run counts its
leading unstamped closes, and the api-unstable hold can fire one close sooner.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green. A unit finds code
  by its name. No interim tree carries an uncalled non-test function.
- No new event type, record, config key, verb, flag, cache or step-lock take site. The one new file
  is `.rigger/episodes.db`, and THE REAPER names its reaper. No row at or above the cut moves.
- OS-agnostic: SQLite's ATTACH and file metadata only. `evaluate.sh` stays a POSIX sh gate script.
- `open_sqlite_store` stays the one sqlite constructor in `src/cli` (`tests/store_resolution.rs`).

## Done when

- [ ] a test proves THE MOVE LOSES NO ROW: the table `archive_episodes_moves_each_due_row_once` in
  `crates/rigger-store-sqlite/src/eventstore/sqlite.rs`' tests seeds episodic and kept rows below
  and above a cut, and another project's run stream rows. Rows, each file compared on its rows'
  `COLS` ordered by position, the archive's `stream` the bare name: a fresh move answers `moved`
  equal to `due` and to the due rows seeded, the archive holds them and the log the rest, the other
  project's rows included; a rerun answers zero of zero and changes neither file; a `BEFORE DELETE`
  trigger on the log raising ABORT makes it answer `Err` with each due row in both files (which one
  transaction over both fails) and `PRAGMA database_list` naming no `archive`, and a rerun without
  it answers `moved` equal to `due`, each row once in the archive; an archive row at a due position
  with another id, or at a due row's revision with another position, keeps both rows and `moved` at
  `due` less one; nothing due answers zero of zero and creates no file; a directory at the archive
  path answers `Err` with nothing attached and the log unchanged.
  `a_store_connection_uses_write_ahead_logging_and_waits_on_a_lock`
  (`crates/rigger-store-sqlite/src/sqlite.rs`) asserts `PRAGMA synchronous` reads 2, as does
  `PRAGMA archive.synchronous` with a WAL file attached as `archive`. This criterion OWNS
  `Store::archive_episodes`, `Archived`, `typed_rows`, the order and the pin.
- [ ] a test proves RESET --RUNS MOVES WHEN NO DRIVER IS ALIVE: the table
  `reset_runs_moves_earlier_runs_episodes` in the new `tests/episodes_archived_periphery.rs` seeds,
  through the new `tests/common/episodes.rs`, with no `project.id`, a prelude, two earlier runs and
  the current run, each with episodic and kept rows, an empty registry and criterion 4's
  `progress.db`; each earlier episodic payload exceeds a page (overflow pages to free). Rows, the
  log compared on (position, id, type) in position order: the first reset prints the moved line
  reading `moved {n} of {n}`, n the episodic rows seeded below the cut,
  `compacted the log file and reclaimed {bytes} byte(s) on disk` with bytes above zero and a prune
  line naming the episode move, and the log the rest; a second reset prints `moved 0 of 0`; a lock
  from `hold_step_lock` prints the live line naming it, keeps the log's rows, creates no archive and
  still prints the prune line; `.rigger/episodes.db` made a directory prints the stopped line, exits
  non-zero, keeps the log's rows and prints no prune line. `reset_runs_keeps_a_server_logs_episodes`
  there runs it under `common::fixtures::with_kurrentdb` (skipping with no container runtime),
  expecting the server-backed and prune lines, exit 0 and no `.rigger/episodes.db`. The tables
  `episode_cut_is_the_current_runs_first_start` (`run.rs`: no `RunStarted`, one run, three runs, the
  current id started twice in and out of revision order, and before another) and
  `episode_move_refusal_names_each_reason` (`hygiene.rs`) pin the rest. This criterion OWNS
  `episode_cut`, `EPISODE_ARCHIVE`, `episode_move_refusal`, the move's call and lines, the
  `reclamation_lines` label, the prune line's words, THE WORDS' other sites in `src/cli/hygiene.rs`
  and the tests (accepted as read), `tests/common/episodes.rs` and the Notes' edits.
- [ ] a test proves THE READERS ANSWER THE SAME: `stats_and_replay_answer_the_same` in
  `tests/cli.rs` drives a first run with `drive_baseline_run(root, &["run"])`, reads its id with
  `common::cli::current_run_id_of`, and drives a second with `&["run", "--fresh"]`, as a plain one
  adopts the first (`adopted_run`). It commits the config as the replay tests do, empties the
  registry, and compares `rigger stats --all`'s stdout and the `review approved` and `gate runs`
  pairs `replay_diff_values` reads from `rigger replay <first run> --against HEAD` before the reset,
  after it, after a second reset, and after `pin_identity` and a third reset whose stderr names
  `migrated project identity`, asserting no `project.id` before it and a first moved line above
  zero. The table `merged_by_position_keeps_the_logs_copy` in `run/read.rs`' tests covers
  interleaved inputs, an overlap the log's copy wins and an empty archive, and
  `with_archived_episodes` answers a non-database archive with an error naming it. This criterion
  OWNS `with_archived_episodes`, `merged_by_position`, their calls and the `--fresh` argument.
- [ ] a test proves EVALUATE REFUSES AN ARCHIVED RUN BY NAME: `evaluate_refuses_an_archived_run` in
  the new `tests/evaluate_archived_run_periphery.rs` runs `sh .rigger/gates/evaluate.sh evidence`
  with `EVALUATE_DB`, `EVALUATE_PROGRESS` and `EVALUATE_STREAM` naming `tests/common/episodes.rs`'
  files and run stream. After the fixture's reset, an earlier run exits 1 with stdout holding
  `evaluate: run <earlier run> is archived in` and `move it aside`, as after `pin_identity` and a
  reset migrating the log, `EVALUATE_STREAM` naming the minted stream, and the bytes of the current
  run's stdout are identical to those printed before the reset, as after an `INSERT` into
  `episodes.db` of a `run` row in its range. It is ignored off Linux (`python3`). This criterion
  OWNS the `folded` check and, accepted as read, the header lines and README sentence.
- [ ] a test proves THE OPERATOR IS TOLD: `the_docs_name_the_episode_archive` in
  `tests/episodes_archived_periphery.rs` asserts that `rigger --help`'s `reset --runs` entry and
  `skills/rigger-reset-store/SKILL.md` and `skills/using-rigger/SKILL.md` each name
  `.rigger/episodes.db`, and that the reset-store skill says to delete it, and to move it aside when
  restoring `events.db`. `footprint_report_measures_every_category_on_a_seeded_fixture_tree` expects
  an `episode archive` category at the summed size of seeded `episodes.db` and `episodes.db-wal`,
  and `store_and_backup_bytes_splits_live_store_files_from_dot_bak_backups` expects them outside the
  store total. `a_new_project_ignores_riggers_runtime_files_by_class_and_keeps_its_configuration`
  gains rows ignoring `.rigger/episodes.db`, `-wal` and `-shm`. This criterion OWNS the third total,
  the category, the ignore rows and THE WORDS' other sites (accepted as read where untested).

## Notes

- **Concurrent**: the step lock keeps any `rigger run` from starting. `reset_runs` takes no rebuild
  lock, so a `rigger setup`'s derived delete and reclaim, or a courier's append above the cut, can
  meet step 4 and the reclaim, each holding the write lock as `--derived` does; the side waiting
  past the busy timeout fails with its error for its caller to rerun or resend: accepted.
- **Code risks**: a dead-driver sqlite reset prints the moved and reclamation lines, and one under
  `hold_step_lock` the live line, which whole-stdout tests gain, and `reset_runs_pruned` takes the
  line opening `reset --runs: pruned`. In `tests/reset_runs_closes_landed_run_periphery.rs` a prior
  run's `SpawnRequested` moves, so `assert_prefix_kept` compares kept rows. The words keep each
  pinned needle: the help entry's last line, each whole reset-store line naming
  `rigger reset --derived`, one such line per shipped doc, the liveness substrings and the four of
  `reset_runs_alone_migrates_a_legacy_store_and_its_report_says_what_that_wrote`.

## Landing order

1. THE MOVE LOSES NO ROW with RESET --RUNS MOVES WHEN NO DRIVER IS ALIVE, as one unit with
   `archive_episodes`' caller. Until units 2 and 3 land, `replay` and `stats --all` read the log
   alone and the docs say it loses nothing: accepted, as the binary is refreshed after unit 3.
2. THE READERS ANSWER THE SAME, and EVALUATE REFUSES AN ARCHIVED RUN BY NAME in parallel.
3. THE OPERATOR IS TOLD, after THE READERS, since both edit `src/cli/mod.rs`.

## Before launch (operator)

1. Add this spec and re-pin `spec_lint_self_clean_over_the_committed_corpus`'s totals in one commit.
2. Once landed, rebuild, install and run `rigger setup`. Before the first `reset --runs` here, check
   the disk has twice the moved bytes free (the archive and its write-ahead log).
