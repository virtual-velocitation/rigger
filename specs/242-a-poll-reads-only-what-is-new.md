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
- The hook makes a second pass, over every decision (`tell`,
  `crates/rigger-store-sqlite/src/run_store.rs:712`), while an answer recorded since its session began
  was not told to it. An answer about another spec never is, so each later call of that session makes it.
- About 0.6 passes a second read every decision ever recorded, for two open dashboard pages. A page's
  stream asks again 200 ms after each answer (`crates/rigger-dash/src/dash.rs:5845`).

A clone's own run is found without reading the log, whoever looks for it. The hook passes over the log
only when it has something to tell, or an answer to look at for the first time. A page's stream, its
snapshot and its list of agents are answered from what was recorded since they were last answered.

It serves "What is happening now, and does it need me?" in `docs/design/console-intent.md`: what a page
says of a live run keeps up with it, however long the log.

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
- What a session was told is an entry on the run's log (`telling::entry`,
  `crates/rigger-domain/src/telling.rs:361`), and `told_to` (`:182`) reads from it which records not to
  tell again. An answer that `due` (`:226`) leaves out is in no entry, so `holds_an_untold_answer`
  (`:194`) stays true. Every other reader only asks whether a record is such an entry (`is_a_telling`):
  the lists of decisions leave it out, and a run's feed shows its words as rigger's.
- `read_on` (`read.rs:391`) adds to a read what landed since. `Heard::hear` (`message_store.rs:250`)
  knows a log that was put back to an earlier copy by the last record it read no longer standing in
  its place. `KeptStore` (`src/cli/mod.rs:2372`) keeps a server's store open from one look to the next.
- `ReadCountingStore` (`tests/common/fixtures/events.rs:1256`) lists each read made of a store, where it
  began and how many records it handed back.

## Design

**A start is found in a group of its clone's own.** `begin` stamps the start with a group that names
the clone by its path and host. `read_from_boundary`, wherever it is told whose run is wanted, asks that
group first and reads on from the start it finds. Where the group has none, it searches as today.

- Reading starts newest first and stopping at the clone's own costs what was recorded since that run
  began, at every look, and needs a new read on `EventStore` in every backend and wrapper.
- Keeping the start's place in the clone has no home: the driver's record in the step lock names the
  run and not its place, and is there only while a driver lives; and a place kept beside the log must
  be made to follow the log when that is moved or put back.

**The dash holds what it read.** One held read keeps the run's records and the records of questions
(`concerns_a_question`). Each later request goes on from the last record read of any type, that one
included, by the run's own stream (`read_stream` or `read_stream_batched` from a revision), and drops the
types in `PERCEPTION_TYPES` itself. "Reads" here means what the server passes over, not what it hands
back: a read by type, as `read_on` makes, passes over all that anyone recorded on the server since, and a
read of the stream over none of it. Without the held read, a page that asks again 200 ms after each
answer would read its whole run and every decision again as soon as it was answered, several times a
second once an answer no longer takes three seconds.

- Reading decisions from the run's own start loses the questions asked before it, which the page shows.
- `Kept` (`crates/rigger-domain/src/eventstore.rs:1505`) reads named types, where a page shows every type
  of its run but perception.

**An answer looked at and left out is entered as dealt with.** The entry that says what a session was told
names it too, apart in its data from what was told, so the record never says a session was told what it
was not given, and its summary says which. `told_to` leaves out both, and an entry that only leaves answers
out is still one for `is_a_telling`.
Such an answer stays left out for that session: the run's spec does not change, and an answer that was
replaced never stands again. So where nothing is to be told, the entry is appended without a read of the
run. One pass is left, at the first look, because finding the question an answer names, even by its id, is
on a server itself a read by type from the start (`read_by_record_id`, `kurrentdb.rs:1211`).

## Constraints

**The same answers.** Every reader gets the run and the records it gets today, in the same order. A
held read comes, at each request, to exactly what a first read made then would. The tests that hold this
today stay as they are but for the list of reads they expect:
`each_clone_reads_its_own_run_among_anothers_records` and
`a_run_from_before_the_stamps_is_every_clones_until_a_stamped_one_starts` (`namespace.rs`),
`the_run_live_in_a_clone_and_its_records_are_read_from_its_own_start` and
`the_current_hold_is_the_one_the_current_runs_slice_leaves_open` (`read.rs`),
`a_clones_own_run_is_its_newest_and_a_run_is_live_until_done_or_followed` (`live.rs`). One changes in
what it expects to be recorded too: `a_session_with_nothing_due_reads_the_decisions_since_it_began_alone`
(`run_store.rs`), in its row of an answer about another spec.

**Never a wrong run.** The start found in the group is only where the read begins; which start is the
clone's own is decided as today, over what is read from there.
- A start made after it by an older rigger, or one that names no clone, is in no group and stands later
  on the log, so it is among what is read.
- A session handed a run that is not its clone's newest finds that run's start in the group.
- Where the group holds no start the reader can use, the search is today's: a clone that started no
  run, one whose runs all began under an older rigger, and a handed run that did. A read told nobody's
  run asks no group.

**What a held read must not lose.**
- Another run's start is not handed to the reader, yet whose a later record is, and whether any run
  has started at all, are told by starts. What is held keeps enough to go on answering both.
- When the start that is the clone's own changes, whichever way, what is held is dropped and a first read is
  made. It changes when the clone starts a run, its first or another, and it can go back to an earlier one:
  a start that names no clone is everyone's until another clone's start removes it. Where the held read
  already has everything from the start gone back to, it need not read again.
- It goes on only from a place before which nothing can have been missed. A first read for a clone with no
  run is two reads, the questions and then the starts, and the next request picks up what landed between.
- When the last record read no longer stands in its place, or the clone's record is another by now, a first
  read is made. An absent log holds nothing, and no file is made.
- A request that fails gives its error as today and leaves what was held. The next reads what it missed.

**What is held is in the memory of the dash,** one for all its pages, and nothing is written for it. The
start's group is on the record, so a fresh process finds it.

**The proof on a server** is its own count of records read (`kurrentdb_io_events_total` at its `/metrics`),
read on a live server of the image and tag the fixture `with_kurrentdb` starts. Each test on a server is
first seen to fail with a read by type in place of the new read. Should the container not expose the
counter, or the counter not rise by the records a filtered read passes over, the lists of reads made
through the server's adapter are the proof, by the kind of read: for a clone's own run by group and from its
own start, none by type from the start of the log; for a page by stream, none by type. The builder reports
that, and adds no test of time.

All of it holds on a server and on a local file, through `EventStore` as it is: no read, event type,
stream, command, flag or setting is added, and how often anything asks does not change. Starts already on
a record stay as they are. Otherwise the mechanism is the builder's.

## Done when

None needs another, and they land in this order.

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
  - On a server holding 5,000 records from before the two runs, 50 such reads, each through a store opened
    for it, raise the server's count by fewer than 5,000.
- [ ] A page's stream, its snapshot and its list of agents are answered by reading only what was recorded
  on the project's run stream since the last answer (`dash_read_run`, the provider in `cmd_dash`). This
  criterion owns the held read, what the dash holds and its store kept open (`KeptStore`). Proved by tests
  beside `dash_read_run` with `ReadCountingStore`, in `tests/dash_console_stream_periphery.rs`, and by one
  test on a server.
  - After the first, a request with nothing new hands back one record, the last one read, and one after
    three records landed hands back four, the same with 3 and with 300 records of the run and decisions
    of other runs before them. Perception records after the last one a page keeps are handed back once, by
    the next request, and the count holds from the one after. A server's store is opened once for a hundred
    requests, and again after one that failed. Two pages open at once are served from one held read.
  - At each step of a log that grows a record at a time, records of two clones and of an older rigger
    among them, a question another clone asked before the run and its answer since included, the held
    read equals a first read made then, and the snapshot, the stream and the list of agents give what a
    dash started then gives. So it does after a request that failed, and after the log was replaced by an
    earlier copy of itself.
  - That log holds these three starts in order: clone A's, one that names no clone, clone B's. A's dash is
    asked from the beginning, and another first asked while the unnamed start is the newest, with A's start
    in a group and in none. And for a clone with no run, a question and then another clone's start land
    between the two reads of a first read (`ReadCountingStore::interleaving`): the next answer has the
    question.
  - On a server, one read is made and held. Then 5,000 records land, some on another project's stream and
    some of a perception type on this one, and one request is made and not counted. 50 more requests that
    find nothing new raise the server's count by fewer than 5,000.
  - A page opened before its clone began a run shows the run as it starts, and a page open while one run
    ends and the next begins goes over to the next.
- [ ] An answer a session's look leaves out is entered as dealt with for that session, and no later look
  reads the log for it (`tell`, `telling::entry`, `told_to`). This criterion owns what an entry holds.
  Proved by tests beside `tell` with `ReadCountingStore`.
  - An agent is at work, and an answer about another spec is recorded after its launch. Of two looks, the
    first reads from the start of the log once, and the second reads nothing from before its session began.
    Nor does the look after one that told the answer now standing for a question of the run's spec, where
    an earlier answer to it, recorded after the launch too, was replaced.
  - What the session is told is unchanged: an answer about its own spec recorded after that is told once, a
    left-out one never, and another session is told its own whatever this one dealt with. The entry is
    listed among the decisions no more than today, one that only leaves answers out included, and neither
    its data nor its summary says of a left-out answer that it was told.

## Out

The orchestrator ruled that this spec ends the two reads measured to carry the load, the search for a
clone's own run and the page's read of every decision, and the hook's read of every decision, found in
the code on the same path and not measured apart. Every reader below that passes over the log does so for
one cause: on a server, a read by type from the start passes over everything. That is mended once, where
the server is read, in a spec of its own recorded as owed
(`owed-242-a-read-by-type-does-not-pass-over-the-log`), not reader by reader with a held read each.

An open page's other reads, each as today:

- The memory list (`dash_read_memory`): every decision, lesson and finding from the start, 10 s after each
  answer while it is shown, and on each such record.
- The Briefing's two lists, from the start: what is owed (`read_owed`) on each decision, and the runs
  (`read_runs`) on each start, plan or piece record.
- A run opened in the Briefing (`find_run`): every start from the start of the log, for its feed on every
  record the stream sends, and for its heading, account and story on many of them.
- The Conference room (`dash_read_room`), 3 s after each answer while it is shown: it holds what it read and,
  once its types have grown, reads on by type from there, over all that anyone recorded since.
- The run's progress lines (`dash_read_progress`), at each answer: the clone's own file, read whole, and not
  the shared log.

The other readers, measured beside three live runs, each as today:

- The look for the run's hold, each second by every driver (`control_holds`, `probe_an_owed_hold`,
  `read_owed_probe`) and by each launch waiting for a hold to end (`wait_out_the_hold`). It reads three
  types from the run's own start, so it grows with how long ago the run began. The record grew by 0.6 KB
  a second in the sample taken: two hours are 4 to 5 MB, about 5 ms at the speed of a pass. The driver
  that made no pass was busy with its looks 16 % of the time.
- The same read from the run's own start by a command that starts afresh, `rigger hook tell` among them,
  at the same cost.
- A look of the hook that has something to tell: it reads every decision to tell it once.
- `rigger critique`, which reads its meeting's whole record whenever that grows: busy 21 to 66 % of the
  time. It is the largest reader left.
- `rigger watch`: one poll in 180 s, several passes each.
- `rigger status`, `rigger prime` and the MCP tools: a pass or more at each call for the knowledge of
  every run, which they show. Seldom enough that no rate was measured.
- The looks that read newest first to the last record of a type, by a driver waiting for an answer and
  by a critique: about 2 ms each. They stop at the first match.
- A clone whose live run began under an older rigger, until its next run: its driver's looks and its
  commands search as today, a pass each while another clone's run is the newest.
- A dashboard read of another project's run, which the console page never asks for.
- How often a page asks.
