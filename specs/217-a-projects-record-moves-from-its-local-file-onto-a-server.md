# 217: A project's record moves from its local file onto a server

## Goal

A project records on a local file until someone points it at a server. Pointing a clone at a
server today starts an empty record: the project's decisions, lessons, obligations and runs stay
behind in the file, and nothing copies them. A plain copy would give every record the time of the
copy. A project moves its whole record onto a server and loses nothing, so that every clone and
every machine pointed at that server reads one history.

## What exists today

- A clone's record is chosen by a flag, then `KURRENTDB_CONN`, then `.rigger/store.conn`, then the
  committed `store:` setting, else the local file (`src/cli/mod.rs:749-756`).
- The server adapter sends a record's id, type, data, meta and valid-from time. The time a record
  was recorded is the server's own clock at the append
  (`crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs:62-67`, `:265`, `:735-747`). About 100
  places read that time, the stats, overdue obligations and liveness among them.
- Nothing copies a record from one store to another. `rigger reset --runs` moves old runs' rows
  from the local file to `.rigger/episodes.db` beside it, keeping each row's id, position and time
  (`crates/rigger-store-sqlite/src/eventstore/sqlite.rs:695-734`). A read of a server record never
  looks at that archive (`src/cli/mod.rs:2512`).
- An append that holds a derived type is refused whole
  (`crates/rigger-store-sqlite/src/eventstore/mod.rs:60`). The server adapter replaces an id that
  is not a UUID (`kurrentdb.rs:349`) and does not recognise a record it already holds (`:754`).
- This project's local record is 70,682 records in a 0.34 GB file, with 39,528 more in a
  0.54 GB archive.
- The clone's own `progress.db` holds revisions of the record it was written beside
  (`crates/rigger-domain/src/progress.rs:115-119`). The graph notices that the record under it
  changed, and `rigger setup` rebuilds it
  (`crates/rigger-graph-sqlite/src/contextgraph/sqlite.rs:2373`).

## Constraints

- The move copies. It never changes or removes a record in the local file or its archive.
- Every record keeps its type, data, meta, valid-from time and the time it was recorded, and
  records land in the order the local record and its archive held them, read as one. A record
  appended to the server after the move gets the server's time, as today.
- Records of a derived type are not copied: the tree derives them again.
- A position that an old record cites in its own text is the local file's. The move does not
  rewrite it, and nothing reads one for a finished run.
- A run left unfinished is copied as it stands. Resuming it on the server is not promised.
- What the clone kept beside the local file about a run in progress (`progress.db`) starts fresh.
- One flag is added, to `rigger reset`. No event type and no command is added.
- The mechanism is the builder's.

## Done when

- [ ] `rigger reset --onto <connection string>`, run in a clone that records on its local file,
  copies the project's whole record, the archive beside it included, onto that server and leaves
  the clone recording there. From that clone, `rigger owed`, `rigger peers`, `rigger stats` and
  the console's list of runs then answer what they answered before it, every time among them.
  - Run again after it was stopped partway, it finishes the move, and no record is on the server
    twice.
  - It refuses, changing nothing, while a driver is alive on the local record, and where the
    server holds records of this project that are not the start of this local record. Each
    refusal names its cause.
  - Once the move is done, a command from any clone that would record on that local file is
    refused, saying the record has moved.
  - A second clone of the project, pointed at that server by `.rigger/store.conn` and then
    `rigger setup`, gets the same answers from the same four reads.

## Out

- Moving a record from a server back to a file.
- Joining two records of one project into one.
- Moving while a driver is alive.
- Deleting the local file once the move is done.
