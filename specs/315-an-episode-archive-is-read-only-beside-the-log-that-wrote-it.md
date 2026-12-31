# Spec 315: an episode archive is read only beside the log that wrote it

## Goal

`rigger reset --runs` moves the mechanics of ended runs out of the event log into an archive file
beside it, and every later read joins the two. The archive is valid only beside the log that wrote
it, and today nothing checks that: a new log, or a log put back from an older copy, beside an
archive that has moved on gets rows of another history joined into every read and new rows moved
into it. Where the two files themselves show that the archive is not the log's, rigger says so
and keeps that archive out of what it does.

## What exists today

- The archive is `episodes.db` beside the log (`EPISODE_ARCHIVE`,
  `crates/rigger-domain/src/retention.rs:134`). `rigger reset --runs` moves the ended runs'
  episodic rows into it (`move_episodes`, `src/cli/hygiene.rs:1196`; `archive_episodes`,
  `crates/rigger-store-sqlite/src/eventstore/sqlite.rs:425`), on the embedded sqlite store alone.
- The move is two commits, the archive's first and the log's second (`sqlite.rs:417`). Where it
  stops, the reset's error says each due row is in the log, in the archive or in both, and that
  a rerun completes the move (`hygiene.rs:1212`).
- A read joins the log with whatever archive file stands beside it, the log's copy kept where both
  hold a position (`joined_with_archive`, `src/cli/mod.rs:2869`). An archive that cannot be opened
  fails the read with words that say to move it aside (`mod.rs:2887`). The commands that read
  this way are `rigger stats` (`mod.rs:3209`), `rigger replay` (`mod.rs:3655`), the console's
  list of runs (`src/cli/dashboard.rs:729`, `:751`), the read of where a done run landed
  (`src/cli/merged.rs:217`) and a run's start (`src/cli/run.rs:1539`).
- `rigger reset --onto <server>` copies the log and the archive beside it onto the server as one
  record (`local_record`, `src/cli/onto.rs:248`) and then marks the local file as moved.
- Neither file records which log an archive belongs to. The handbook leaves it to the person:
  whoever deletes `events.db` deletes the archive too, and whoever restores `events.db` from a
  backup first moves the archive aside (`crates/rigger-domain/src/docs.rs:1269`).
- Today an archive that cannot be opened is the one archive rigger will not join: `rigger stats`
  and `rigger replay` end as a failure with the words above as their error, the landing read
  records nothing and the watch says the words at each poll and goes on, a run's start warns on
  stderr, judges no dead run's branch and goes on, the console shows the state and refuses to
  save an earlier run as a file, and `rigger reset --onto` fails. `rigger reset
  --runs` opens the archive only where a row is due (`sqlite.rs:443`): with none due, or with
  the move skipped for a live run, it says nothing of such a file and succeeds, and with a row
  due the move's error ends the reset before the prune (`hygiene.rs:1122`, `:1212`).
- A position is handed out once in a log's life and is never reused, and rigger removes a row
  from the log in two places only: the move, where the archive holds the same event at the same
  position, and `rigger reset --derived`, for derived types alone (`sqlite.rs:399`). A row
  enters the log only through the append, which refuses a derived type (`sqlite.rs:1264`), so no
  row a log records is one `rigger reset --derived` deletes.

## Constraints

- An archive is not the log's where it holds a row at a position past the last position the log
  has handed out, or where the two hold events of different ids at one position. The pair is
  judged over the two whole files, every stream in them, so every command gets one answer for
  one pair. A log that has handed out no position, beside an archive that holds a row, is such
  a pair, and for the console's list so is such an archive with no log file beside it. A path
  that is not a file is no archive, as a read has it today (`archive_of`, `mod.rs:2848`).
  Nothing is written to either file to tell them apart, and a log and an archive from before
  this work are judged the same way.
- These go on as today with nothing said: a move stopped between its two commits, which a rerun
  completes; a log copied and put back after a move with nothing recorded between, which is the
  same two files; and a log whose archive was deleted, whose next move makes a new one.
- No row of an archive that is not the log's is added, changed or removed by rigger, and the
  file is not deleted.
- Beside such an archive, every command that would have joined it does what it does today
  beside an archive that cannot be opened, and nothing of the archive is read into its answer. A
  run's start still warns and goes on. The words are not today's: they say the archive is not
  this log's, name the file and say to move it aside with its `-wal` and `-shm`. They appear
  where today's words for an archive that cannot be opened appear, the console's list included:
  the reason once, and each row and the page of one run marked as today.
- A command says the words only on a run of it that would have joined the archive, as today it
  joins it on some runs and not on others. A command that did not look at the archive says
  nothing. The words are said each time until the file is moved, a `rigger reset --derived`
  between included.
- `rigger reset --runs` judges the pair on every run of it where a log file stands, one that
  skips the move for a live run included. Beside an archive that is not the log's, and beside
  one that cannot be opened, it moves nothing, says the words a read says of which of the two
  it is (`mod.rs:2887` for one that cannot be opened), runs the prune and every other mode
  given on the command as today, and then ends as a failure, the same with a row due and with
  none. A move that stopped partway still ends the command where it stopped, with today's
  error.
- A server-backed record keeps its episodes and is not touched. No new command.

## Done when

- [ ] `rigger reset --runs` beside an archive that is not the log's moves no row into it, says
  the words, also when no row is due and when the move is skipped for a live run, runs the
  prune and every other mode given on the command, and then ends as a failure that names the
  archive. It does so for a new log beside an old archive, before the log's first row, after
  it, and once the log has grown past the archive's newest position with another stream's rows;
  and for a log copied before a run that was then recorded, ended and moved and put back after
  the move: as put back with nothing yet recorded, one row on, and grown past the archive's
  newest position with another stream's rows. Beside an archive that cannot be opened it says
  the words a read says today of such an archive, runs the prune and every other mode given,
  and then ends as a failure, with a row due, with none due and with a run live. The handbook's
  lines on the archive say which of these rigger names, that its rule for a restored log stays, that a quiet `rigger stats` proves
  nothing and that `rigger reset --runs` is the command that always answers where a log stands.
- [ ] Beside an archive that is not the log's, where the log holds this project's runs, each of
  these does what it does today beside an archive that cannot be opened, with the words that say the archive is not this log's: `rigger
  stats --all`, `rigger replay`, a run's start that reaches the read for a dead run's unit
  branch, the read of where a done run landed while a run is awaited, which records the landing
  at the next poll once the file is moved aside, and the console's list of runs and its save of
  a run as a file. The console's list shows the words and no run of the archive beside a log
  with no row and with no log file too.
- [ ] Beside its own archive rigger says none of these words. Where a move stopped between its
  two commits, `rigger stats --all` joins the archive and succeeds, and `rigger reset --runs`
  completes the move and succeeds. Where the archive was deleted after a move, the next `rigger
  reset --runs` with a row due makes a new archive, moves the row and succeeds.
- [ ] `rigger reset --onto <server>` beside an archive that is not the log's copies nothing,
  leaves the local file unmarked, says the words and ends as a failure.

## Out

- Telling a restored log from its own archive where the files show neither sign: the handbook's
  rule covers it.
- An answer from the log alone, beside an archive that is not the log's, from a command that
  fails today beside one that cannot be opened. The console's list stays such an answer.
- What a command does today beside an archive that cannot be opened, the reset's answer apart.
- This repository's own gate script `.rigger/gates/evaluate.sh`, which opens the archive itself
  and is not changed.
- An archive from another project.
- Finding the right archive for a restored log, and deleting or repairing an archive.
- An archive for a server-backed record.
