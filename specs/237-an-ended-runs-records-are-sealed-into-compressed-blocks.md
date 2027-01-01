# 237: An ended run's records are sealed into compressed blocks

## Goal

A record grows with every run and nothing on it gets smaller. Nearly all of the growth is the
prompts agents were started with, and each repeats most of the one before it. On a local file
`rigger reset --runs` moves an ended run's mechanics to a second file, where they take the space
they always took. On a server it moves nothing, so a record many clones share only grows.

- On one record, an agent's start (`SpawnRequested`) was 7,242 of 21,386 episodic events and
  343 MB of their 348 MB (`specs/114-episodes-are-archived.md:8`).
- 1,500 starts of this project in the order they were appended, 124 MB over 261 runs, compress
  with zstd at level 3 and a long window 3.2 times each alone, 12 times as one frame a run and 47
  times as one frame over all the runs: 0.2 s to compress, 0.19 s to read back. The 254 runs of
  fewer than ten starts reach 2.8 to 13.5 times alone, since what a start repeats is mostly in
  another run.

An ended run's mechanics are compressed together, in blocks, on the server as on a local file, and
every command that reads them answers as it does today.

## What exists today

- `reset_runs` (`src/cli/hygiene.rs:1085`) takes the positions of the ended runs' rows
  (`ended_rows`, `crates/rigger-domain/src/run/live.rs:306`): every run but the newest of each
  clone that still stands. `move_episodes` (`hygiene.rs:1223`) hands them to `archive_episodes`
  (`crates/rigger-store-sqlite/src/eventstore/sqlite.rs:491`), which copies those of
  `EPISODIC_TYPES` (`crates/rigger-domain/src/retention.rs:108`) to `episodes.db`, a row each, and
  then deletes them from the log: two commits, the archive's first.
- On a server the move is refused (`episode_move_refusal`, `hygiene.rs:1187`). All of a project's
  run records are in one stream there, and KurrentDB removes only the start of a stream or the
  whole of it, never a record from the middle.
- There is no archive interface. `Archive` (`crates/rigger-domain/src/run/list.rs:42`) is what a
  read says of the archive. The reads go through `joined_with_archive` (`src/cli/mod.rs:2897`),
  which opens the file as a `Store` and answers a server's log unchanged. Its callers are
  `rigger stats`, `rigger replay`, the console's list of runs and a run opened from it, a run's
  start, the reset's look at landed items and the watch's look for landings. `rigger reset --onto`
  reads the archive through `record_of` (`crates/rigger-store-sqlite/src/record_move.rs:47`).
- `is_the_logs_archive` (`sqlite.rs:252`) tells another log's archive by the position and id of
  each row. `.rigger/gates/evaluate.sh:650` reads the archive's rows itself.
- The server adapter (`crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs`) turns a server
  record into an event in one place (`to_event`, `:292`), and already writes streams of its own
  beside a project's (`group_stream`, `:367`; `append_linked`, `:421`). Its client has
  `delete_stream`, which lets a stream be written to again from where it ended.
- `Cargo.lock` names no zstd. `rusqlite` with `bundled` already compiles C on every OS rigger
  builds for.

## Constraints

**A block** is records of the runs one reset seals, whichever run each is of, whole (place, type,
id, stamps, times and data), in the order they were appended, as one zstd frame: level 3,
long-distance matching, a window of 128 MB at most and the frame's checksum. Starts are in blocks of
their own and the other records in others, so a read that wants no start decompresses none. Where a
block's records pass 128 MB before compression the next begins, since that is the largest window a
zstd reader takes without being told to. A block is never one run's alone by rule: a run's starts
repeat another run's more than their own.

**Its index entry** says the block's runs, types, first and last position, number of records, size
before and after, and the number of the format. A read picks blocks by run and type from the
entries alone. A format number a rigger does not know is refused, saying that a newer rigger sealed
it, and so is a block whose checksum or count does not hold. Neither is passed over.

**One interface, two archives.** Sealing and reading sealed records is one interface with an
implementation for each store. Making and opening a block is one piece of code both use. What a
read gets of the archive is the events as first read, each with the position and revision it had in
that log, so the merge with the log (`merged_by_position`) and every reader past it are unchanged.

**No record is ever lost.** A block is written, made durable, read back and found equal before one
original is removed. Stopped anywhere between, each record is in the log, in a block or in both, a
read shows it once, and the next reset removes the originals without sealing them again. A record
that lands for a run already sealed is sealed by a later reset as a block more. A record that lands
while its run is being sealed stays for the next reset. With nothing due, nothing is written and no
archive is made.

**When it happens** is as today: `rigger reset --runs`, by the same rule for which runs have ended
and the same refusal while a driver is alive. A live run on another machine is never touched, since
it is the newest of its clone and no clone on another machine is taken as gone.

**On a local file** the blocks, their entries, and the position and id of each sealed record are in
`episodes.db`, so an archive that is not the log's is told as today and with the same words.
- An archive with a row for each record is read as it is, whole, until the next reset that may
  move. That reset seals all of it in one transaction, whether or not a row of the log is due, and
  gives the space back.
- An older rigger must fail on a sealed archive, never read it as empty. `events` is therefore a
  name in that file that cannot be read, and the error it gives says that a newer rigger sealed the
  file. A file under another name would read as no archive at all.
- `evaluate.sh` refuses a sealed run by name, as it does a moved one, from the sealed positions.

**On a server** an original can be removed only if it was not written into the middle of the
project's stream. So the adapter writes the data of a start that names its run to a stream of that
run's prompts first, and then the start to the project's stream as today, with its id, type and
stamps, and in place of its data where the data is.
- Only starts are written so. The other mechanics are 1.4% of the bytes, and they stay in the log
  there, sealed or not.
- No caller can tell. Every read of `EventStore` and both subscriptions give the start whole, at
  the one position and revision it has in the project's stream. The prompts' own records are never
  given to anyone. One read of a run's starts costs one read of its prompt stream, not one a start.
- A prompt whose start was never written, after a crash or a conflict, is not a record, and goes
  with its stream.
- Once the prompt is gone, the start is absent from every read and subscription of the log alike,
  `read_stream_positions` and `read_group` included, as a moved row is on a local file.
- A start recorded in the project's stream with its data, by an older rigger or with no run named,
  reads as today and stays there. The reset says how many of the ended runs' are such.

**Sealing on a server.** The block is written to a stream of its own, in parts of `BATCH_BYTES`
(`record_move.rs`), then its entry is appended to the project's index stream, and only then is the
run's prompt stream deleted. No stream written for this has a name that begins with the project's
prefix.
- An entry is appended expecting the index the sealer read. Where another clone appended first, the
  sealer reads the index again, removes its own block where any of its records is in another by
  now, and seals what is still due. Two clones that reset at once leave each record in exactly one
  block.
- A block with no entry is not there for a reader. Its stream is named by its first position and
  the clone that writes it, so the same clone's next reset removes what a stop left and no clone
  removes another's.
- Each sealed run's prompt stream is deleted expecting the last record the sealer read. The server keeps one
  record of a deleted stream, so a small one is appended before the delete.
- A reader reads the log first and the archive after, as today, so a start that is sealed in
  between is in one or in both.
- The server gives the disk back at its next scavenge, which the person who runs the server starts.
  rigger does not start one: it needs an administrator's credentials and works the whole server.
  The reset says how much was sealed and that the space returns then.
- Everything a reader needs is on the server. Nothing is read from a clone's disk.
- A rigger from before this cannot read a start written so. `rigger run` and `rigger status` fail on
  it there, and `rigger stats` passes it over. The reset-store skill says that every clone of a
  server's record is updated before one records with this rigger.

**Moved onto a server.** `rigger reset --onto` copies sealed records as the records they were, in
their place among the others, holding no more in memory than the blocks whose positions overlap. The
next reset there seals them again. Blocks are not copied as they are: their positions are the local
file's. What a server holds sealed counts as held, so a move run again, or from a second clone on
the old file, finds nothing to copy.

`zstd` is a dependency of `rigger-store-sqlite`, in the table that `wasm32` and the `core` lane
never build. No command, flag, setting or event type of the project's record is added. Tests get a
server from `with_kurrentdb` (`tests/common/fixtures/kurrentdb.rs`), which starts a container of its
own, and never from a connection string the environment or a clone names; a hand-back says they ran
and were not skipped. `cross-os-check` is run by hand on the pull request that adds `zstd`.
Otherwise the mechanism is the builder's.

## Done when

The first two can be built side by side. The third builds on both.

- [ ] On a local file, `rigger reset --runs` seals the ended runs' mechanics, and every reader of
  them answers as before. This criterion owns the block, its entry, the interface and the local
  archive (`move_episodes`, `archive_episodes`, `joined_with_archive`, `is_the_logs_archive`,
  `record_of`), `evaluate.sh`, and what the handbook, the skills and the addendum say of the file.
  - Two ended runs of 40 starts of 80 KB that share all but 4 KB, with gate verdicts and a plan, are
    sealed: `episodes.db` is under a tenth of the moved bytes. `rigger stats --all`,
    `rigger replay`, the console's list of runs, an ended run opened from it and the landing of a
    done run read the same before and after. A reset with nothing ended makes no file, and one run
    again changes nothing.
  - With a block of starts damaged, the list of runs answers as before, and
    `rigger stats --all` fails naming the archive.
  - Stopped between the block and the delete, each record reads once, and the next reset deletes the
    originals and adds no block. A record recorded late for a sealed run is sealed beside it.
  - An archive with a row for each record reads the same before the next reset and after it, and is
    sealed by it with no row due. On the sealed file, the statement an older rigger reads the
    archive with (`SELECT MAX(position) FROM events`) fails with the words that a newer rigger
    sealed it. A block of an unknown format is refused in the same sense.
  - Another log's archive is refused as today. `rigger reset --onto` from a sealed archive leaves
    the records on the server that the log and its archive held before sealing, in their order.
  - Proved by `tests/episodes_sealed_periphery.rs`, by the suites that read the archive today
    (`episodes_archived_periphery`, `archive_not_the_logs_periphery`,
    `evaluate_archived_run_periphery`, `record_moves_onto_a_server_periphery`) and by
    `archive_episodes_moves_each_due_row_once` with its stops and its foreign rows.
- [ ] On a server, a start's prompt is stored in its run's prompt stream, and nothing that reads the
  record can tell. This criterion owns the adapter's append and every read and subscription of it
  (`append_at`, `to_event`, `delivered`).
  - `assert_contract` (`crates/rigger-store-sqlite/src/eventstore/contract.rs`) gains starts that
    name a run, and each store gives them whole, at one position and revision by every read, with
    other types and another run's starts between them.
  - On a server, the project's stream holds no byte of the prompt. A prompt written with no start
    after it is in no read. A start written with its data in the project's stream reads the same. A
    start whose prompt stream was deleted is absent from every read, its position too, and one
    appended to that run afterwards is there.
  - Proved by `passes_the_contract` for both stores and by tests beside it in `kurrentdb.rs`.
- [ ] On a server, `rigger reset --runs` seals the ended runs' starts from any clone, and every
  clone reads them as before. This criterion owns the server's archive, the reset's refusal and lines
  there (`episode_move_refusal`), what `--onto` counts as held, and what the skills say of a server.
  - After a reset, `rigger stats --all`, `rigger replay` and an ended run opened in the console read
    the same in that clone and in a second one with no file of the first. The ended runs' prompt
    streams are gone, and the newest run of a clone on another machine keeps its own. The reset says
    what it sealed, which starts stay, and when the space returns.
  - Stopped after the parts, after the entry, and after the delete, each start reads once at every
    step, and the next reset finishes, leaving one block and no stream without an entry.
  - Two clones sealing one run, each stopped in turn between its read of the index and its append,
    leave one block. A reader in a third clone, held between its read of the log and its read of the
    archive while the run is sealed, gets every start once. A start recorded during the sealing
    keeps the prompt stream, and is read.
  - `rigger reset --onto` from a second clone still on the old file, after the server sealed the
    record it moved, copies nothing and succeeds.
  - Proved by `tests/server_episodes_sealed_periphery.rs` under `with_kurrentdb`, which takes the
    place of `reset_runs_keeps_a_server_logs_episodes`.

## Out

- Starts already on a server with their data in the project's stream: the server cannot remove them.
- Sealing a live run, or a clone's newest.
- A critique's own stream, which the reset does not move today.
- Storing each part of a prompt once, and a columnar server for the archive.
- Deleting sealed runs, and repairing a damaged block.
- Starting or scheduling a server's scavenge.
- Looking up an archived record by its id: `rigger graph --show` reads decisions, lessons and
  findings, which are never sealed.
