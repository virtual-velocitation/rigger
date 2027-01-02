# 251: The console holds what it read

## Goal

A person who opens a page of the console waits seconds for it. On a record server holding this project's record, a run
opened in the Briefing takes 4 to 11 seconds, and takes as long each time. What is owed takes 2 to 3 seconds, the
memory 2.4 to 4, the runs 1.0 to 1.5, and the Conference room 1.0 to 1.6 on every asking after its first.

Little of that is work. The dash is busy for 0.1 second of the 1.3 a run's answer takes. The rest is four faults:

- **Each answer opens the server anew.** The client waits half a second before it first connects, and with the
  certificates it reads that is 0.57 second of every answer.
- **A run opened is read five times.** The page asks for its heading, its brief, its account, its story and its feed.
  Each of the five finds the run and reads it whole, and they are answered one after another.
- **The lists are read whole at each asking.** What is owed is told from every decision, lesson and finding of every
  run, 111 MB sent for an answer of 27 KB. The memory reads the same.
- **The room looks for news type by type.** With nothing new it makes 11 short calls to the server, each about 0.04
  second.

The promise, on a server holding a record like this one, as a person sees it:

| Page | Today | First time since the dash started | After that |
|---|---|---|---|
| A run opened in the Briefing, all its parts | 4 to 11 s | under 2.5 s | under 1 s |
| The runs | 1.0 to 1.5 s | under 1.5 s | under 0.5 s |
| What is owed | 2.0 to 3.2 s | under 2.5 s | under 0.5 s |
| The Conference room, the messages | 1.0 to 1.6 s | as Out says | under 0.5 s |
| The memory | 2.4 to 4.0 s | under 3.5 s | under 1 s |

No page waits for another page's read. "The first time" for a run is the first time that run is opened.

It serves "What is happening now, and does it need me?" in `docs/design/console-intent.md`.

## What exists today

What the dash already keeps from one request to the next:

- `KeptStore` (`src/cli/mod.rs:2378`) keeps a server's store open. `HeldRead` (`src/cli/dashboard.rs:755`) alone in
  the dash uses it, for the page's stream, its snapshot and its agents, which answer in 0.05 to 0.13 second. Every
  other read goes through `with_project_store` (`mod.rs:3008`), which opens a store for one read and drops it. The
  room and the messages open their own (`HeldMeetings::store_at`, `dashboard.rs:906`).
- `HeldRun` (`crates/rigger-domain/src/run/read.rs:116`) holds the clone's current run with the questions of others.
  It does not serve an opened run: that is any run, of any clone, by its id.
- `Kept` (`crates/rigger-domain/src/eventstore.rs:1523`) holds the events of some types on a stream and reads what was
  recorded since. The room and the messages use it. Its `read` first looks up the newest event of each of its types
  (`:1574`), up to four calls to a server for each type. `read_on` reads without that look, and `PieceMeetings::read`
  asks the log's head in its place, one call (`crates/rigger-domain/src/review.rs:3085`).
- `WholeMemo` holds the graph's code and is no part of this.

What reads afresh each time:

- `dash_read_opened_run` (`dashboard.rs:867`). `find_run` reads every start, and `RunPlace::read` every record of the
  project from the run's start to the end of the log, since a record names its run wherever it stands
  (`crates/rigger-domain/src/run/opened.rs:60`, `:123`).
- `dash_read_runs` (`dashboard.rs:852`), by the six types of `RUN_LIST_TYPES`.
- `dash_read_owed` (`dashboard.rs:1099`), through `read_owed` (`src/cli/observe.rs:1011`) and so `read_run`. Its fold
  of obligations, `Ledger::read`, takes one record at a time (`crates/rigger-domain/src/obligations.rs:108`).
- `dash_read_memory` (`dashboard.rs:1044`), through `Sidecar::read_beside_live_runs`.

`serve_on` answers one request at a time but for the stream, the liveness and the two files, which `answer_apart` makes
on threads of their own (`crates/rigger-servers/src/dash.rs:5453`, `:5293`).

On a local file the same pages answer in 0.05 to 0.3 second, what is owed in 0.7 and the memory in 1. There is no
connection to wait for.

## Design

**One store for the dash.** Every read the dash makes of its own project's record on a server goes through one
`KeptStore`, opened at the first request that needs it and again only after a request that failed or where the
project's record is another by now. Two requests at once share it, and neither waits for the other's read: what is
waited for is the opening alone. The liveness goes on opening its own, since it says whether the record can be reached.

**What is held follows the log.** Four things are held beside what is held today: each run opened, the runs' records,
what is owed and the memory's records. Each is read whole at the first asking. At each later one the dash asks the
log's head. Where that has not moved nothing more is read, and where it has, what was recorded since the last asking
is. The head is asked before the read, so what lands between the two is met at the next asking.

**It goes on only from its own record.** What is held, the room's and the messages' too, is read on from the last
record it read, that one included, and checks that this record still stands in its place, as `HeldRun::go_on` does
(`crates/rigger-domain/src/run/read.rs:193`). Where it does not, that thing is read anew. So a server put back to an
earlier copy is answered as it stands, whether or not a request failed meanwhile. A request that fails opens the store
once more and lets go of nothing. For whatever a `Kept` holds the check is made once, in `Kept`, and what is folded
above it begins again where it was read anew. It is for a server's record alone, and the caller of `Kept` says which it
is. Over a local file, where a reset moves records, what was moved is still kept, and the room and the messages tell
another copy as today (`HeldMeetings::is_of`).

- **An opened run** keeps its records and the place on the log up to which they were read. Where the head has moved it
  is found again, for its starts and whether it is its clone's latest, and read on from that place. So the five parts
  of a page cost one read of the run.
  Whether its clone is gone is asked afresh at each asking and never held.
- **The runs and the memory** are each a `Kept` of the types they fold, made into the answer at each asking. The memory
  holds the records that tell a live run from a done one with the rest (`DONE_TYPES`,
  `crates/rigger-domain/src/run/landing.rs:40`), and whether a run is done is told from records held, by the one rule
  `live_runs` and `is_done` have (`crates/rigger-domain/src/run/live.rs:115`, `:399`). Only whether a clone is gone and
  what git says of a correction are asked afresh at each asking.
- **What is owed** keeps the `Ledger` as read so far and the records of questions, and no other decision. The `Ledger` is
  begun again wherever the records are read anew.

**The room's look is one call.** `Kept::read` asks the log's head in place of the newest event of each type, as
`PieceMeetings::read` does.

**What is held, where and for how long.** It is in the memory of the dash, one for all its pages, and nothing is
written for it. An opened run and the memory's records are let go once nobody has asked for them for ten minutes
(`HELD_FOR`), at the next request to the dash, whatever it asks for. The letting go is handed the time, and no timer
does it. When each was last asked for is kept apart from the thing itself, so the letting go waits for no read under way.
There is no limit on how many runs are held.

**Only of a server.** Over a local file the four are read at each asking, as today. A reset moves records out of that
file, its archive is one more file to follow, and its reads are quick.

**Every answer is made apart.** Each answer of the dash is made through `answer_apart`, the state, the snapshot, the
agents, the Fleet's list and the graph routes included. What waits is only a second request for the same held thing,
until the first has read it. The room and the messages both read the specs' meetings, so the messages wait at most for
those, and never for the read of the runs' meetings, which the room alone makes.

Why not otherwise:

- *Only answering on several threads.* The five parts would come together and still each open the server and read the
  whole run.
- *One request for the whole of an opened run.* It changes every part of the page, the feed is read in parts, and two
  pages open on one run would still read it twice.
- *Connecting without the client's first wait* (`connected_at_once`). The same setting is its wait between two
  tries, so a server that is restarting would be given up on at once, and each answer would still connect.
- *A kept answer.* It must be thrown away with each record, and then the whole read is made again.
- *One read of the log that feeds all of them.* It would hold 111 MB for a person who only opens the runs.

## Constraints

- **The same answers.** Each route answers what it answers today, in the same order, with the newest records in it.
- No event type, route, command, flag, config key or method of `EventStore` is added, and no page changes.
- The dash is still read-only. `rigger owed`, `rigger peers` and the MCP tools read as today.
- An attached instance's store is read as today.
- An absent log holds nothing and no file is made. A store that cannot be read gives its error as today.
- A test counts opens, calls or records read, and never time.
- Nothing assumes a host, a language or an operating system. Hyphens, not em dashes. Both feature lanes green.

## Done when

Landing order: 1 to 7. The fourth to the sixth use the first's `Kept`, and the third to the sixth the second's store.
The seventh lands last, when what it lets run side by side is held once.

- [ ] A reader that holds the events of some types asks a log that has not grown one thing, its head, and on a server
  goes on only from a record that still stands (`Kept`, `HeldMessages`, `Meetings`, `PieceMeetings`). This criterion
  OWNS `Kept`, the one check that the last record read still stands in its place, telling what is folded above `Kept`
  that it was read anew, and every expected list of calls that changes with it. `HeldMessages::read`, `Meetings::read`
  and `PieceMeetings::read` each go on from a count of events already folded, and begin again where `Kept` was read
  anew. The check is for a server's record alone, and the caller of `Kept` says which it is; `Watch` stays for its other
  readers. `each_asking_reads_what_was_recorded_since_and_a_failed_one_loses_nothing` in
  `crates/rigger-domain/src/eventstore.rs` holds the list of calls: the head alone where nothing was recorded; the head
  and one read by type from the revision of the last record read, which is handed back again, where something was,
  whatever its type; a read anew from the start where, on a server, that record no longer stands in its place; and a
  record that lands between the head and the read is in the next answer. The room's tests in
  `crates/rigger-domain/src/review.rs` that hold its looks hold two heads for the meetings on specs in place of three
  lookups, and the same meetings. A test beside `Kept` holds that over a local file what was kept is still there after
  a reset moved the last record read. Tests beside `dash_read_room` and `dash_read_messages` put an earlier copy of a
  server's record back, once after a request that failed and once with none, and hold that the next asking of the room
  and of the messages each answers what a dash started then does, in two shapes: a copy that holds fewer events than
  were already read, and one that has since grown by other records to the same counts with the same runs.
- [ ] The dash opens its project's server once for all its pages, and again only after a request that failed
  (`KeptStore`, `HeldRead`, `HeldMeetings`, `with_project_store`, `cmd_dash`). This criterion OWNS the one store, who
  shares it, what a failed request costs and the parts the room and the messages hold. What else is held is the later
  criteria's. Tests beside `a_servers_record_is_opened_once_and_again_only_after_a_failed_request` in
  `src/cli/dashboard.rs` hold, with the stand-ins of `kept_over_stand_ins`: one asking each for the runs, what is owed,
  a run, the memory, the room, the messages and the state, twice over, open it once; after one that failed on an
  unchanged record the store is opened once more, and the next asking of the room, the messages and the state each reads
  only what is new; of two askings at once, where the first is in the middle of its read, the second is answered. A case
  of its own holds that, with an earlier copy of the record put back, once after a request that failed and once with
  none, the next asking of the state answers what a dash started then does; the room's and the messages' are the first
  criterion's. A test beside `dash_read_room`, over the real held things and a store that stops inside a read, holds
  that the messages are answered while the room's read is stopped in the runs' records.
- [ ] A run opened in the console is read once from a server, whichever of its parts are asked for and however often
  (`dash_read_opened_run`, `find_run`, `RunPlace`, `OpenedRun`). This criterion OWNS the held runs, how one is read on
  and when it is let go. `a_run_opened_on_a_server_is_read_once_for_all_its_parts` in
  `tests/console_run_opens_periphery.rs` holds, through the built binary on a server (`with_kurrentdb`) with a run of
  3,000 records, another clone's and not the dash's own current one, beside a run of the dash's own clone: its five
  parts are asked for one after another, twice, with nothing recorded between, and the second round alone raises the
  server's own count (`records_the_server_read`) by fewer than 300, where reading the run again would pass over at least
  3,000. Each part is what a dash started then answers. Tests beside the held run with `ReadCountingStore` hold: with
  nothing recorded since, an asking is one look at the head; at each step of a log that grows a record at a time, with
  two clones' runs side by side, one run started twice, records from before the stamps and a clone that is gone, a held
  run equals one read then; once its clone goes away with nothing recorded, the next asking says so; after an asking
  that failed, the next reads only what is new; an earlier copy of the record is read anew; an id no run has is found
  once its run starts; and, with the clock set by the test, a run not asked for within `HELD_FOR` is let go as another
  page is asked for.
- [ ] The runs are read whole once and then only what was recorded since, over a server (`dash_read_runs`, `read_runs`,
  `RunsView`). This criterion OWNS the held records of the runs' list. A test beside `dash_read_runs` with
  `ReadCountingStore` holds: after the first asking, one with nothing new is one look at the head; one after a piece
  landed hands back that record and the last one read before it, the same with 3 and with 300 runs before it; and at
  each step of a growing log the list equals a first read's. Over a local file it reads as today, and the tests of
  `tests/console_runs_list_periphery.rs` stand as they are.
- [ ] What is owed is read whole once and then only what was recorded since, over a server (`dash_read_owed`,
  `read_owed`, `OwedRead`, `Ledger`). This criterion OWNS what the dash holds of it. The fold of obligations and of
  questions is the one `rigger owed` has, and no second one is written. A test beside `dash_read_owed` with
  `ReadCountingStore` holds: the first asking reads decisions and no other type; one with nothing new is one look at the
  head; and at each step of a log in which an obligation is opened, stated again, closed by its own id, closed by
  another's and opened again, and a question is asked and answered, the list, its count of open questions and its ages
  equal those of `read_owed`. So do the list and the count after an earlier copy of the record was put back, where the
  `Ledger` is begun again with the records, since it only adds. The age bound is read at each asking, so a changed one
  shows.
- [ ] The memory is read whole once and then only what was recorded since, over a server (`dash_read_memory`,
  `Sidecar`). This criterion OWNS the held records of the memory and when they are let go; which record is LIVE is
  `Sidecar`'s rule and which run is live is that of `live_runs` and `is_done`, and neither is written again. A test
  beside `dash_read_memory` with `ReadCountingStore` holds: one asking with nothing new hands back no record; at each
  step of a log with decisions, lessons and findings of two clones, one superseded, one restated and a run started, each
  record and its label equal those of `read_beside_live_runs`; so they do where another clone's run recorded a finding
  before this run began and then ends with no later start, which changes that finding's label; the same once a clone is
  gone with nothing recorded; and, with the clock set by the test, the records are let go after `HELD_FOR` as another
  page is asked for.
- [ ] No page waits for another page's read (`handle_conn`, `serve_on`, `answer_apart`). This criterion OWNS that every
  answer leaves the serving thread. The messages beside the room are the second criterion's. It has two tests.
  `a_page_answers_while_another_is_read`, at `serve_on` with stand-in providers, is a table over every route that asks a
  provider: each one's read is held until a second page has been answered, and then its answer is seen whole. The other,
  beside `HeldRead` over the real held things, holds the current run's first read open, and then the first read of the
  memory, while another page is asked for and answered. No time is measured.

## Notes

- This lands after specs 249 and 250, which change what the peers' listing and `Sidecar` read, and after specs 244,
  324 and 325, which change the console's pages and their routes in `dash.rs`. It changes no page's HTML. Where one of
  them has added a route that asks a provider, criterion 7's table gains it.
- A correction of spec 249 can end with no record, once git has an account on the main line. So the memory holds
  records and not labels.
- `PieceMeetings::open` reads a run it does not keep through `dash_read_opened_run`, and a saved copy of a run or of the
  project's understanding reads through the same providers. All of them are then answered from what is held.
- The memory of a dash whose memory page is open holds about 110 MB of decisions, lessons and findings, and beside them
  the records of `DONE_TYPES`. Today it allocates the first for each answer.
- The time of an opened run's first read grows with how long ago it began: 0.3 second for one begun that hour, 1.6
  for one of three days before.

## Out

- **The first look at the Conference room or the messages** after the dash starts: 6 to 7 seconds and about 2.5. The
  room reads every turn of every meeting, 318 MB, once. No failed request brings that read back, and no other page
  waits for it. Reading less needs a list of meetings that is told without their words, which is work item G51b.
- The 0.04 second of each call to a server: two small writes of the client wait for each other, and it gives no setting
  for that. This spec makes fewer calls.
- Every command and hook of rigger opens a server once and pays the same half second. It is no part of the console.
- The Fleet's list, which opens a file for each of 34,190 projects ever registered to show 29: 0.3 second, and 4 to 6
  the first time. Only a dash started with `--reap-on-idle` removes old ones, and nothing starts one so. That is the
  registry's fault and an item of its own.
- Reading an opened run only as far as its last record: no record says which one is.
