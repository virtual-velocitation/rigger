# 237: An ended run's records are sealed into compressed blocks

## Goal

A record grows with every run and nothing on it gets smaller. Nearly all of the growth is the
prompts agents were started with, and each repeats most of the ones near it. On a local file
`rigger reset --runs` moves an ended run's mechanics to a second file, where they take the space
they always took. On a server nothing is moved and every prompt is stored as it was written.

- On one record, an agent's start (`SpawnRequested`) was 7,242 of 21,386 episodic events and
  343 MB of their 348 MB (`specs/114-episodes-are-archived.md:8`).
- 1,500 starts of this project in the order they were appended, 124 MB over 261 runs, compress
  with zstd at level 3 and a long window 3.2 times each alone, 12 times as one frame a run and 47
  times as one frame over all the runs: 0.2 s to compress, 0.19 s to read back. The 254 runs of
  fewer than ten starts reach 2.8 to 13.5 times alone, since what a start repeats is mostly in
  another run.
- Nothing that compresses a start by itself comes near the frame: against a stored sample of
  earlier starts 4.2 to 4.5 times, against its run's first start 6.1, with each distinct paragraph
  stored once 6.8.

On a local file an ended run's mechanics are compressed together, in blocks. On a server, which
cannot remove a record from the middle of a stream, each start is compressed where it is written.
Every command that reads them answers as it does today.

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
- `Archive` (`crates/rigger-domain/src/run/list.rs:42`) is what a
  read says of the archive. The reads go through `joined_with_archive` (`src/cli/mod.rs:2897`),
  which opens the file as a `Store` and answers a server's log unchanged. Its callers are
  `rigger stats`, `rigger replay`, the console's list of runs and a run opened from it, a run's
  start, the reset's look at landed items and the watch's look for landings. `rigger reset --onto`
  reads the archive through `record_of` (`crates/rigger-store-sqlite/src/record_move.rs:47`).
- `is_the_logs_archive` (`sqlite.rs:252`) tells another log's archive by the position and id of
  each row. `.rigger/gates/evaluate.sh:650` reads the archive's rows itself.
- The server adapter (`crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs`) turns a server
  record into an event in one place (`to_event`, `:292`).
- `Cargo.lock` names no zstd. `rusqlite` with `bundled` already compiles C on every OS rigger
  builds for.

## Constraints

**A block** is records of ended runs, whichever run each is of, whole (place, type, id, stamps,
times and data), in the order they were appended, as one zstd frame: level 3, long-distance
matching, a window of 128 MB at most and the frame's checksum. Starts are in blocks of their own
and the other records in others, so a read that wants no start decompresses none. Where a block's
records pass 128 MB before compression the next begins, since that is the largest window a zstd
reader takes without being told to.

**Blocks fill.** A reset that seals takes the newest block of each kind, while it holds under
128 MB before compression, into the block it writes, in the same transaction. So the size on disk
and the number of blocks are the same whether a person resets after every run or once a year, and
a block is one run's alone only while the archive holds one run. A block that has reached the limit
is never written again. The limit is handed to the block's code, which the archive gives 128 MB,
so a test beside that code fills a block with a small one.

**Its index entry** says the block's runs, types, first and last position, number of records, size
before and after, and the number of the format. A read picks blocks by run and type from the
entries alone. A format number a rigger does not know is refused, saying that a newer rigger sealed
it, and so is a block whose checksum or count does not hold. Neither is passed over.

**What a read gets** of the archive is the events as first read, each with the position and
revision it had in the log, so the merge with the log (`merged_by_position`) and every reader past
it are unchanged.

**No record is ever lost.** A block is written, made durable, read back and found equal to all it
replaces, the rows of the log and the records of the block it takes in, before any of those is
removed: that earlier block is the only copy of its records. Stopped anywhere between, each record
is in the log, in a block or in both, the earlier block is whole until the new one stands, a read
shows each record once, and the next reset removes the originals without sealing them again. Where
the block to take in does not open, the reset stops, naming the archive, and that block and the due
rows stay as they were. A record that lands for a run already sealed is sealed by a later reset.
With nothing due, nothing is written and no archive is made.

**When it happens** is as today: `rigger reset --runs`, by the same rule for which rows are due
(`ended_rows`) and the same refusal while a driver is alive.

**On a local file** the blocks, their entries, and the position and id of each sealed record are in
`episodes.db`, so an archive that is not the log's is told as today and with the same words.
- An archive with a row for each record is read as it is, whole, until the next reset that may
  move. That reset seals all of it in one transaction, whether or not a row of the log is due, and
  gives the space back.
- An older rigger must fail on a sealed archive, never read it as empty. `events` is therefore a
  name in that file that cannot be read, and the error it gives says that a newer rigger sealed the
  file. A file under another name would read as no archive at all.
- `evaluate.sh` refuses a sealed run by name, as it does a moved one, from the sealed positions.
- `rigger reset --onto` copies sealed records as the records they were, in their place among the
  others, holding no more in memory than the blocks whose positions overlap.

**On a server** nothing is sealed and nothing removed: the reset's refusal there stands
(`episode_move_refusal`). The adapter instead stores the data of every start, whichever stream it
is appended to, a meeting's included, as one zstd frame of that start alone, level 3, with the
frame's checksum.
- No caller can tell. Every read of `EventStore` and both subscriptions give the start's data as
  it was appended, and a frame whose checksum does not hold is an error that names the record,
  never a start passed over.
- A start recorded with its data as it was, by an older rigger, reads as today and stays as it is.
- An older rigger never reads other data in such a start's place: the bytes stored do not decode
  as a start. Its adapter hands them on as they are, so its strict readers fail and its lenient
  ones act as if the start were not there, and nothing in a stored record can make it refuse. The
  one protection is that every clone of a server's record is updated before one records with this
  rigger. The reset-store skill says so, and what a clone left behind gets wrong: times missing
  from `rigger stats`, a meeting read as if its seats had not spoken, a run that finds no request
  for a session, and a piece taken for one no agent was started on when its worktree is judged.
- A local file's log stores a start as today: its own SQL reads inside the data
  (`crates/rigger-store-sqlite/src/eventstore/sqlite.rs:119`), and a reset takes an ended run's
  starts into blocks.

`zstd` is a dependency of `rigger-store-sqlite`, in the table that `wasm32` and the `core` lane
never build. No command, flag, setting or event type is added. Tests get a server from
`with_kurrentdb` (`tests/common/fixtures/kurrentdb.rs`), which starts a container of its own, and
never from a connection string the environment or a clone names; a hand-back says they ran and were
not skipped. `cross-os-check` is run by hand on the pull request that adds `zstd`. Otherwise the
mechanism is the builder's.

## Done when

The second is small and adds the dependency, so it lands first.

- [ ] On a local file, `rigger reset --runs` seals the ended runs' mechanics, and every reader of
  them answers as before. This criterion owns the block, its entry and the local archive
  (`move_episodes`, `archive_episodes`, `joined_with_archive`, `is_the_logs_archive`, `record_of`),
  `evaluate.sh`, and what the handbook, the skills and the addendum say of the file.
  - Thirty ended runs of two starts of 80 KB, each start sharing all but 4 KB with a start of
    another run and little with its own run's other start, with gate verdicts and a plan, are
    sealed by a reset after each run: `episodes.db` ends under a tenth of the moved bytes and holds
    one block of starts. `rigger stats --all`, `rigger replay`, the console's list of runs, an
    ended run opened from it and the landing of a done run read the same before and after. A reset
    with nothing ended makes no file, and one run again changes nothing.
  - With a block of starts damaged, the list of runs answers as before, and `rigger stats --all`
    fails naming the archive.
  - Stopped between the block and the delete, each record reads once, and the next reset deletes the
    originals and seals none again. A record recorded late for a sealed run is sealed by the next.
  - Stopped while a reset rewrites the newest block, the archive holds the earlier block whole and
    each record reads once. With the newest block damaged, the next reset stops naming the archive,
    and that block and the due rows are as they were.
  - With a small limit handed in, a reset that fills the newest block begins the next, a later
    reset leaves the full block byte for byte, and a run with starts in both reads whole and in
    order. Proved by a test beside the block's code.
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
- [ ] On a server, a start's data is stored compressed, and nothing that reads the record can tell.
  This criterion owns the adapter's append and every read and subscription of it (`append_at`,
  `to_event`, `delivered`) and what the skills say of a server.
  - `assert_contract` (`crates/rigger-store-sqlite/src/eventstore/contract.rs`) gains starts of
    80 KB of prose, in a run's stream and in a meeting's, and each store gives them as appended by
    every read and both subscriptions, with other types between them.
  - On a server, such a start takes under half its bytes in the stream, and one written with its
    data as it was reads the same beside it. A stored frame with one byte changed fails the read,
    naming the record.
  - The bytes stored for a start are refused by the decode of a start (`SpawnRequest::from_event`)
    when handed to it as they are stored, as an older rigger hands them.
  - Proved by `passes_the_contract` for both stores and by tests beside it in `kurrentdb.rs`.

## Out

- Sealing on a server, and a start's prompt stored apart from it there. The server removes only the
  start of a stream or the whole of it, so blocks there need each start written in two parts, an
  index read by every read, and a scavenge its administrator starts. A store that compresses
  neighbours by itself is the answer at that scale.
- Starts already on a server: they stay as they were written.
- A meeting's records on a local file, which the reset does not move today and the Conference room
  reads whole: 131 to 144 MB of this project's record. On a server they are compressed as any start.
- Sealing a live run, or a clone's newest.
- Telling a person that the record has grown and a reset is due.
- Storing each part of a prompt once, and a columnar server for the archive.
- Deleting sealed runs, and repairing a damaged block.
- Looking up an archived record by its id: `rigger graph --show` reads decisions, lessons and
  findings, which are never sealed.
