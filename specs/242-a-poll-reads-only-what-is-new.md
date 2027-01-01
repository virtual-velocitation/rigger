# 242: A poll reads only what is new

## Goal

A record server with three live clones used 5.7 to 9.1 cores while it was sent about one record
every ten seconds. It was reading its whole log, 987 MB, two to four times a second, and throwing
nearly all of it away.

- A read by record type from revision 0 is a filtered read of everything on the server
  (`read_stream_typed`, `crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs:1150`): one pass over
  the log, over a second long.
- About 2 passes a second looked for a clone's own run. Where another clone started the newest run,
  `read_from_boundary` (`crates/rigger-domain/src/run/read.rs:438`) reads every start from revision 0
  (`:457`). Two drivers made that pass at each look for a hold; the third, whose run was the newest,
  made none. `rigger hook tell`, which runs beside agents' tool calls, makes it too, and most of its
  calls took 1 to 2.5 s.
- About 0.6 passes a second read every decision ever recorded, for two open dashboard pages. A page's
  stream asks again 200 ms after each answer (`crates/rigger-dash/src/dash.rs:5845`).

A clone's own run is found without reading the log, whoever looks for it, and an open dashboard page
reads only what was recorded since it was last answered.

It serves "What is happening now, and does it need me?" in `docs/design/console-intent.md`: a page can
stay open on a live run at no cost to it.

## What exists today

- Every read of a clone's own run goes through `read_from_boundary`. What it reads is then cut to the
  own run by `own_and_carried` (`crates/rigger-domain/src/run/live.rs:76`), which finds the newest own
  start among the records it is given (`own_run`, `:41`). So a read that begins at any earlier own
  start comes to the same records.
- `begin` (`crates/rigger-store-sqlite/src/run_store.rs:311`) records every start, on a store that says
  whose it is (`EventStore::whose`).
- Records stamped with a group (`META_GROUP`) are found without reading the log, on a server by a
  stream of links and on a local file by an index (`latest_in_group`, `read_group`). Messages between
  clones are read so (`newest`, `crates/rigger-store-sqlite/src/message_store.rs:206`).
- A page's stream, its snapshot and its list of agents are all answered from `dash_read_run`
  (`src/cli/dashboard.rs:695`), which opens the store and reads the run and every decision each time.
  The page needs decisions from before its run: a question an earlier run or another clone asked about
  its spec is still open there (`open_about_run`, `crates/rigger-domain/src/questions.rs:943`), and a
  piece may wait on one (`waiting`, `:816`, over `before_the_run`, `:894`).
- `read_on` (`read.rs:391`) adds to a read what landed since. `Heard::hear` (`message_store.rs:250`)
  knows a log that was put back to an earlier copy by the last record it read no longer standing in
  its place. `KeptStore` (`src/cli/mod.rs:2372`) keeps a server's store open from one look to the next.
- `ReadCountingStore` (`tests/common/fixtures/events.rs:1256`) lists each read made of a store, where it
  began and how many records it handed back.

## Design

**A start is found in a group of its clone's own.** `begin` stamps the start with a group that names
the clone by its path and host. `read_from_boundary`, for a store that says whose it is, asks that
group first and reads on from the start it finds. Where the group has none, it searches as today.

- Reading starts newest first and stopping at the clone's own costs what was recorded since that run
  began, at every look, and needs a new read on `EventStore` in every backend and wrapper.
- Keeping the start's place in the clone has no home: the driver's record in the step lock names the
  run and not its place, and is there only while a driver lives; and a place kept beside the log must
  be made to follow the log when that is moved or put back.

**The dash holds what it read.** One held read keeps the run's records and the records of questions
(`concerns_a_question`). Each later request reads from the last record it was handed, that one included,
and no earlier one. Without it, a page that asks again 200 ms after each answer would read its whole run
and every decision again as soon as it was answered, several times a second once an answer no longer
takes three seconds.

- Reading decisions from the run's own start loses the questions asked before it, which the page shows.
- `Kept` (`crates/rigger-domain/src/eventstore.rs:1505`) reads named types, where a page shows every type
  of its run but perception.

## Constraints

**The same answers.** Every reader gets the run and the records it gets today, in the same order. A
held read comes, at each request, to exactly what a first read made then would. The tests that hold this
today stay as they are but for the list of reads they expect:
`each_clone_reads_its_own_run_among_anothers_records` and
`a_run_from_before_the_stamps_is_every_clones_until_a_stamped_one_starts` (`namespace.rs`),
`the_run_live_in_a_clone_and_its_records_are_read_from_its_own_start` and
`the_current_hold_is_the_one_the_current_runs_slice_leaves_open` (`read.rs`),
`a_clones_own_run_is_its_newest_and_a_run_is_live_until_done_or_followed` (`live.rs`).

**Never a wrong run.** The start found in the group is only where the read begins; which start is the
clone's own is decided as today, over what is read from there.
- A start made after it by an older rigger, or one that names no clone, is in no group and stands later
  on the log, so it is among what is read.
- A session handed a run that is not its clone's newest finds that run's start in the group.
- Where the group holds no start the reader can use, the search is today's: a clone that started no
  run, one whose runs all began under an older rigger, a handed run that did, and a store that says
  nobody's.

**What a held read must not lose.**
- Another run's start is not handed to the reader, yet whose a later record is, and whether any run
  has started at all, are told by starts. What is held keeps enough to go on answering both.
- When the clone starts another run, the held read goes over to it. Where the clone had started none,
  its first is picked up as it lands.
- When the last record read no longer stands in its place, or the clone's record is another by now,
  everything is read afresh. An absent log holds nothing, and no file is made.
- A request that fails gives its error as today and leaves what was held. The next reads what it missed.

**What is held is in the memory of the dash,** one for all its pages, and nothing is written for it. The
start's group is on the record, so a fresh process finds it.

Both hold on a server and on a local file, through `EventStore` as it is: no read, event type, stream,
command, flag or setting is added, and how often anything asks does not change. Starts already on a
record stay as they are. Otherwise the mechanism is the builder's.

## Done when

Neither needs the other.

- [ ] A clone's own run is found without a read from the start of the log, whichever clone started the
  newest (`begin`, `read_from_boundary`). This criterion owns the start's group and every expected list
  of reads that the lookup changes. Proved by tests beside `read_from_boundary` and `begin` with
  `ReadCountingStore`, and by one test on a server.
  - With runs begun by two clones, the other's the newest, and then with 3 and with 300 records before
    them, the clone's hold, its current run and its run's id are each read by the same list of reads,
    none of them from before its own start.
  - The same answers as before the change, for: a clone that started no run; a clone whose run carries
    no group; one whose later run carries none after one that does; an old start that names no clone,
    as the newest and with another clone's after it; and a session handed the earlier of its clone's
    two runs.
  - On a server (`with_kurrentdb`) holding 5,000 records from before the two runs, 50 such reads, each
    through a store opened for it, raise the server's own count of records read
    (`kurrentdb_io_events_total` at its `/metrics`) by fewer than 5,000. The list of reads alone cannot
    show this: a read by type from revision 0 hands back few records and passes over all. The counter was
    read on a live server of the image and tag the fixture starts. Should the container not expose it,
    the lists of reads, made through the server's adapter, are the proof, and the builder reports that
    and adds no test of time.
- [ ] An open dashboard page reads only what was recorded since it was last answered (`dash_read_run`,
  the provider in `cmd_dash`). This criterion owns the held read, what the dash holds and its store
  kept open (`KeptStore`). Proved by tests beside `dash_read_run` with `ReadCountingStore`, and in
  `tests/dash_console_stream_periphery.rs`.
  - After the first, a request with nothing new hands back one record, the last one read, and one after
    three records landed hands back four, the same with 3 and with 300 records of the run and decisions
    of other runs before them. A server's store is opened once for a hundred requests, and again after
    one that failed. Two pages open at once are served from one held read.
  - At each step of a log that grows a record at a time, records of two clones and of an older rigger
    among them, a question another clone asked before the run and its answer since included, the held
    read equals a first read made then, and the snapshot, the stream and the list of agents give what a
    dash started then gives. So it does after a request that failed, and after the log was replaced by an
    earlier copy of itself.
  - A page opened before its clone began a run shows the run as it starts, and a page open while one run
    ends and the next begins goes over to the next.

## Out

Measured beside three live runs, and each still read as today after this:

- The look for the run's hold, each second by every driver (`control_holds`, `probe_an_owed_hold`,
  `read_owed_probe`) and by each launch waiting for a hold to end (`wait_out_the_hold`). It reads three
  types from the run's own start, so it grows with how long ago the run began. The record grew by 0.6 KB
  a second in the sample taken: two hours are 4 to 5 MB, about 5 ms at the speed of a pass. The driver
  that made no pass was busy with its looks 16 % of the time.
- The same read from the run's own start by a command that starts afresh, `rigger hook tell` among them,
  at the same cost.
- `rigger critique`, which reads its meeting's whole record whenever that grows: busy 21 to 66 % of the
  time. It is the largest reader left, and a spec of its own.
- `rigger watch`: one poll in 180 s, several passes each.
- `rigger status`, `rigger prime` and the MCP tools: a pass or more at each call for the knowledge of
  every run, which they show. Seldom enough that no rate was measured.
- The looks that read newest first to the last record of a type, by a driver waiting for an answer and
  by a critique: about 2 ms each. They stop at the first match.
- A clone whose live run began under an older rigger, until its next run: its driver's looks and its
  commands search as today, a pass each while another clone's run is the newest.
- A dashboard read of another project's run, which the console page never asks for.
- How often a page asks.
