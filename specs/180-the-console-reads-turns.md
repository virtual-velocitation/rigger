# 180 - the console reads turns

## Goal

Spec 99 records each line of an agent's session as a `TranscriptTurn` on the run's `turns/<run>`
stream of the progress store. The dash reads none of it. Its snapshot (`console_snapshot_json`)
carries no per-spawn tokens or turn count, and `ConsoleSnapshotView`'s doc says they wait for spec
99. Its stream (`serve_console_stream`) sends no turn. No route answers a spawn's turns.
`CONSOLE_EVENT_TYPES` lists `StepTaken`, which no spec now records. And a spawn's tokens have two
sources that disagree: its turns' usage while it works, short of the result's, and its
`SpawnResult`'s `meta.usage` once it ends (spec 99, USAGE PER LINE). So the Agents, Theater, Plan
and health views (specs 173, 174, 96, 176) have no turns to read and no one token figure to show.

This spec makes exactly these true, and nothing else:

1. `GET /api/console/transcript?spawn=<id>&from=<position>` answers the current run's turns of that
   spawn past `from`, in position order, at most 200, with the position to ask from next.
2. A spawn has one token figure, answered by `progress::SpawnUsage::figure`: its result's
   `meta.usage` once the result is recorded, else its own turns' usage summed once per message id.
3. `GET /api/console/snapshot` carries, for each spawn of the current run with a turn or a result,
   that figure, its turn count and its latest turn, and the highest turn position as `turn_head`.
4. `GET /api/console/stream` takes `turn_since` and `follow`, sends a `turn` frame for each turn of
   the followed spawn past `turn_since`, and sends a `usage` frame with a spawn's figure for each
   spawn that gains a turn past it and each spawn whose result the stream sends.
5. `StepTaken` leaves `CONSOLE_EVENT_TYPES`.

OUT: recording turns (spec 99); reaping them (spec 181); a finished run's turns over the dash,
which reads the current run alone, as its snapshot does; the page's rendering of turns and tokens
(specs 95, 173, 174, 96, 176); the stream client's duties in THE CURSOR, which spec 174 owns and
specs 95, 173, 96 and 176 read, building no cursor of their own; the `liveness` frame, which spec
173 changes; a CLI or MCP read of turns; a sub-agent's tokens, since no surveyed line carried a
parent; a newer turn on the card of a spawn the page does not follow, which only the snapshot's
`latest` carries; tokens and turn age at a scrubbed position below the head, since the turn fields
describe the live head; the readers this spec leaves without `StepTaken`, each its own spec's to
restate: the drive lane and the addendum's (§6.1 :330, :338) by spec 173, the step count by spec
97, and the addendum's health-strip frontier (:468-470) by spec 176.

## Design

**RELIES ON.**

| Spec | What spec 180 relies on | What spec 180 changes in it |
|---|---|---|
| 99, landed on `main` | `TranscriptTurn` and its fields, `progress::turns_stream_of`, `progress::Usage`, `progress_store::record_turn`, and the usage its survey observed (USAGE PER LINE) | `progress.rs` gains `decoded` in place of `decoded_progress`, and `turns_of` (C1), and `SpawnUsage` (C2) |
| 94 | the snapshot route, the stream and its special case in `handle_conn`, `write_sse` and its `id:` rule (`crates/rigger-dash/src/dash.rs`) | the snapshot moves into `handle_conn` beside the stream (C2); `serve_console_stream` gains three parameters, the turn provider, `turn_since` and `follow`, and two frames (C3) |
| 50 | the `?instance=` attach: `dash_resolve_attach`, `dash_attach_inputs`, `dash_read_progress` (`src/cli/dashboard.rs`) | `dash_attach_inputs` takes its progress path from `instance_progress_db`, and `dash_read_progress` opens through `open_existing_progress_db` (C1) |

Specs 114, 117 and 125 are not landed; this spec relies on none of them.

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| the run provider, `DashInputs`, `DashAttach`, `dash_resolve_attach` | `src/cli/dashboard.rs`, `dash.rs:864` | the turn provider resolves the attach the same way |
| `dash_read_progress`, `dash_attach_inputs`, `instance_rigger_dir` | `src/cli/dashboard.rs:728`, `:880`, `:806` | `dash_read_turns` sits beside `dash_read_progress`; `instance_progress_db` is lifted out of `dash_attach_inputs` for both |
| `open_progress_backend` | `src/cli/run.rs:299` | the writers' opener, which creates `progress.db`; the readers' `open_existing_progress_db` sits beside it |
| `progress::decoded_progress`, `RunStamped::EVENT_TYPE` | `crates/rigger-domain/src/progress.rs:137`, `:62` | become one `decoded::<R>` |
| `spawn::ended_by` | `crates/rigger-domain/src/spawn.rs:1078` | the result whose `meta.usage` a figure reads |
| `console_snapshot_json`, `ConsoleSnapshotView` | `dash.rs:2892`, `:1284` | gain the turn fields |
| `serve_console_stream`, `write_sse`, `query_param`, `percent_decode` | `dash.rs:4091`, `:4041`, `:3608`, `:3587` | the stream reads turns on its poll; `spawn` and `follow` decode as `instance` does (`:3888`) |
| `run::current_run_id` | `crates/rigger-domain/src/run.rs` | the run whose turns are read |
| `Namespaced`, `EventStore::read_stream` (inclusive revision) | `crates/rigger-store-sqlite/src/eventstore/namespace.rs`, `crates/rigger-domain/src/eventstore.rs` | the read of one run's turns |

**CONSIDERED AND NOT USED.** Widening `DashInputs` with the run's turns: every `/api/*` request and
stream poll, `/api/state` once a second, would read every turn of the run. A stream per spawn
(`turns/<run>/<spawn>`): the snapshot and the live tally would find every spawn's stream by a
`read_all` scan of the whole store. An index or column by spawn in the store: a schema change for
one reader. An SSE `id:` on the new frames: `Last-Event-ID` is the run stream's position, which a
progress-store position would corrupt, as `write_sse`'s doc says of `progress`. `turn_since` as a
turn's `index`: it restarts at 0 each launch; a position never repeats. Opening a follow at the
transcript route's `next`: `next` is the followed spawn's last position, and another spawn's turn at
or before it would be tallied silently, its `usage` frame never sent. `usage` frames for the
followed spawn alone: the Plan and the health strip read every spawn's tokens. `turn` frames for
every spawn, or a `usage` frame carrying `latest`: each tab would receive every turn of the run, a
result up to 32 KB each. The page reading `meta.usage` from the `SpawnResult` it folds
(`console_event_wire` sends `data` whole): the figure's rule would live in two places. Summing every
turn's usage: each line of a message carries the message's usage (spec 99), so a three-line message
would count three times.

**THE TURN PROVIDER, decided here.** `serve_on` and `handle_conn` take a fifth store provider,
`turn_provider: T` with `T: Fn(Option<&str>, &str, Revision) -> Result<Vec<Event>, String> + Send +
Sync + 'static`: for an instance selector, a run id and a revision, the run's turns from that
revision (inclusive) in stream order. `serve_on` holds it in an `Arc` as it holds `provider`.
`cmd_dash` (`src/cli/dashboard.rs`) passes a closure calling
`dash_read_attached_turns(dash_resolve_attach(instance, ..), &progress_db, &identity, run, from)`,
which matches the attach: `Local` reads `dash_read_turns(&progress_db, &identity, run, from)`,
`Instance` reads `dash_read_turns(&instance_progress_db(&inst), &inst.project, run, from)`, `Empty`
answers no turn. `dash_read_turns` answers no turn for an empty run id or a missing file, else
`Namespaced::new(&store, identity).read_stream(&progress::turns_stream_of(run), from,
Direction::Forward)`, an open or read failure as `Err`. `open_existing_progress_db(path) ->
Result<Option<Store>, Box<dyn Error>>` (`src/cli/run.rs`, beside `open_progress_backend`) opens for
a reader: `None` for a missing file, checked before `Store::open`, which would create it.
`dash_read_progress` (an `Err` still read as no progress) and spec 181's reset open through it.

**A TURN ON THE WIRE, decided here.** `progress::decoded::<R: RunStamped + DeserializeOwned>(events)
-> impl Iterator<Item = (&Event, R)>` decodes the events of type `R::EVENT_TYPE` in their order, a
body that does not decode left out; `decoded_progress` gives way to `decoded::<AgentProgress>` at
its callers (Notes). `progress::turns_of(events, spawn) -> Vec<(&Event, TranscriptTurn)>` is the
spawn's, sorted by position. `ConsoleTurnView` (`dash.rs`) is a turn as the dash sends it: the
record's fields with `run`, `position` and `recorded_at` beside them; `console_turn_wire(run, e,
turn)` builds it. The page keys a turn by (`run`, `spawn`, `launch`, `index`): a spawn id carries no
run (`spawn::spawn_id`, `spawn.rs:294`) and recurs across runs.

**THE TRANSCRIPT ROUTE, decided here.** `handle_conn` serves `GET /api/console/transcript` and `GET
/api/console/snapshot` through one function, `console_turn_route`, before `route`: it reads
`provider(instance)` (an `Err` answers 500 as every `/api/*` route does), takes the run id from
`run::current_run_id` of its events (with no run, `""` and no turn), and reads that run's turns from
revision 0 through the turn provider. For the transcript, `spawn` goes through `percent_decode`, as
`instance` and `follow` do, since a page sends a spawn id's `/` and `#` encoded; a missing or empty
decoded `spawn` and a `from` that is not a position answer 400, an absent `from` is 0, and a
turn-provider `Err` answers 500. `console_transcript_json(run_id, spawn, from, turns)` answers
`{run_id, spawn, turns, next}`: the spawn's turns past `from` in position order, at most
`TRANSCRIPT_PAGE` (200), and `next`, the last one's position, or `from` when none. An unknown spawn
answers an empty list. A page shorter than 200 is the last one as read.

**THE FIGURE, decided here.** `progress::SpawnUsage` holds a running sum and the message ids it has
counted. `SpawnUsage::add(&mut self, turn: &TranscriptTurn)`, called in position order, adds a
turn's `usage` when its `parent` is empty, its `message` is not, and no earlier turn of that message
was added. A turn with no usage, a sub-agent's turn and a turn with an empty `message` add nothing:
no surveyed assistant line lacked an id, and lines of one message cannot be told apart without one.
`SpawnUsage::figure(&self, events: &[Event], spawn: &str) -> Usage` is the one answer to a spawn's
token figure: the `meta.usage` of the result `spawn::ended_by(events, spawn)` answers, when it reads
as a `Usage` with a count above 0, else the running sum. A result with no `meta.usage`, one whose
line carried no usage (`spawn_result_from` writes zeros for it), a liveness fault (`ended_by`
answers none) or a result that does not decode keeps the sum. The running sum is a lower bound
within one process and is never asserted to meet the result's: spec 99's survey found the lines'
output 0.7 to 15% of the result's, and the advisor tool's input and cache counts on the result
alone. The server computes the figure from the run slice it already holds; the page reads no `meta`.

**THE SNAPSHOT, decided here.** The `/api/console/snapshot` arm leaves `route_hiding`
(`dash.rs:3339`) for `console_turn_route`, where a turn-provider `Err` gives no turns, as a progress
read failure gives no progress lines. `console_snapshot_json` gains `turns: &[Event]`, the run's
turns. `TurnTally` (`dash.rs`) folds turns per spawn: `add(run, e, turn)` adds through
`SpawnUsage::add`, counts the turn and keeps it as the spawn's latest; `views(events)` answers a
`ConsoleSpawnTurnsView { spawn, usage, turns, latest }` for each spawn with a turn or a result
`spawn::ended_by` answers (a liveness fault is none, so a spawn whose only result is one has an
entry through its turns alone), sorted by spawn: `usage` its `SpawnUsage::figure`, `turns` its
recorded turn count, never the result's `meta.turns`, `latest` its last by position on the wire,
else null. `ConsoleSnapshotView` gains `spawn_turns`, those views, and `turn_head`, the highest turn
position (0 with none). Its doc (`dash.rs:1278-1283`) names them where it defers them to spec 99.

**THE STREAM, decided here.** `handle_conn` reads `turn_since` (a position, 0 when absent; one that
is not a position answers 400, as `from` does) and `follow` (a spawn id, percent-decoded, none when
empty), clones the turn provider's `Arc` onto the stream's thread, and hands all three to
`serve_console_stream`. The stream holds a run id, a revision (0 at connect) and a `TurnTally`. Each
poll takes the run id from the polled events: a poll with no run leaves all three as they are; a run
other than the stream's empties the tally and reads from revision 0, since a spawn id recurs across
runs. It reads the run's turns from the revision through the turn provider (an `Err` is retried at
the next poll) and sets the revision past the last one read. Each decoded turn, in position order,
goes into the tally and, when it is the followed spawn's and past `turn_since`, out as a `turn`
frame, the turn on the wire. Then one `usage` frame, `{run, spawn, position, usage, turns}`, goes
out for each spawn that gained a turn past `turn_since` in the poll and each spawn whose
`SpawnResult` is among the poll's `event` frames: `run` the stream's run id, as `ConsoleTurnView`
carries it, `usage` its figure, `position` its last turn's (0 with none), at most one per spawn, in
ascending `position`. A poll writes its `turn` and `usage` frames before its `event` frames. Neither
new frame carries an `id:`. So the first poll tallies the run's turns at or before `turn_since`
silently and sends the rest; frames in ascending position never raise a client's cursor past a spawn
whose frame it has not applied; and a client holding a result's `event` frame holds that spawn's
figure from it. `write_sse`'s doc and `serve_console_stream`'s name both frames.

**THE CURSOR, the client's half, owned by spec 174.** The page's stream client opens the stream with
`turn_since` at its own turn cursor: the snapshot's `turn_head`, then the highest `position` of any
`usage` frame it has applied or holds, never the transcript route's `next`. To follow a spawn it
fixes the cursor, opens the stream with it, then walks the transcript route to a short page, so
every turn of the spawn at or before the cursor is in the walk. It drops a turn delivered twice by
its key and takes a `usage` frame as a whole figure. A `turn` or `usage` frame whose `run` is not
the run it shows is held under that run. A `RunStarted` event frame for another run makes that run
the one shown: the page drops every figure, turn and held frame of any other run, then applies the
frames held under it. Spec 174 owns these duties: its stream criterion must test each, the hold and
the drop among them, against THE STREAM's frames, and its THE PAGE'S STREAM sets `turn_since` and
`follow` through its existing reopen, `connectStream` (`crates/rigger-dash/src/console.html:555`).

**THE CONSOLE FEED, decided here.** `StepTaken` leaves `CONSOLE_EVENT_TYPES` (`dash.rs:2742`), its
doc's sentence (`:2720-2723`) and `docs/architecture-addendum-mission-control.md` §2: the diagram
(:112), its `steps (StepTaken)` entry (:120) and the console-event list (:130). C4 owns it, ordered
after no other criterion.

**COST, decided here.** The snapshot and each transcript page are served on the accept loop, one
connection at a time (`dash.rs:3668-3672`), and decode the run's turns whole while every other
request waits, the `/api/state` poll among them: a run of N turns costs N decodes a request, and a
walk of a spawn's T turns reads the run once a page, T/200 rounded up and at least once. `latest`
carries one whole turn per spawn: a result capped at 32 KB (spec 99), a `tool_call`'s input whole;
each open stream's `TurnTally` holds one such turn per spawn while it lasts. Each stream connect (a
tab, a follow switch, a native reconnect) reads the run's turns whole once on its own thread, then
only turns past its revision, and each poll opens `progress.db` twice, for progress lines and for
turns. A native reconnect reopens the URL's `turn_since`, so it resends the followed spawn's turns
past it and a `usage` frame per spawn with a turn past it, more the longer the tab is open; a stream
opened at the client's cursor resends only turns past the cursor. Each read names the current run's
stream, found by the store's `(stream, revision)` index, so earlier runs' turns, kept or deleted
(spec 181), cost it nothing.

**THE DOCS, decided here.** `docs/architecture-addendum-mission-control.md`: §3's token-burn
sentence (:185-187) sums a unit's spawns' figures (C2); §5's diagram gives the snapshot
`spawn_turns` and `turn_head` (:260-264, C2), the stream `turn_since=`, the two frames without `id:`
and a `usage` frame on a recorded result (:265-273, C3), and the transcript route `from=`, `next`
and 200 a page in place of "paged by index" (:274, C1); §5's prose (:288-291) says the server folds
each spawn's figure, turn count and latest turn, which the snapshot carries (C2), and (:296-300)
that a reconnect also carries `turn_since`, never compared with `since`, and resends what COST
states (C3); the Delivery table gains a row for 180 (C1). In
`tests/dash_console_stream_periphery.rs`, the module doc (:4-5, :20-23) and the snapshot test's doc
(:735-740), which say the snapshot body is proven through the pure `route`, say
`console_snapshot_json` (C2).

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- New names: those the four criteria OWN. No event type, config key, verb or flag; one route and
  two stream frames.
- No interim tree carries a non-test function no non-test code calls.
- The dash stays read-only and loopback-bound: the new route is a GET behind `handle_conn`'s Host
  check, and `open_existing_progress_db` never creates a file.
- An operator line or string a criterion adds to a file `tests/prompt_surface_sweep.rs` qualifies
  takes its `ALLOW_LIST` entry in that criterion.

## Done when

- [ ] a test proves THE TRANSCRIPT ROUTE. A `console_transcript_json` table in `dash.rs` over the
  turns of two spawns across two launches: a spawn's page holds its turns past `from` in position
  order with `next` its last position; 450 turns walk in pages of 200, 200 and 50 by `next`; a
  `from` past every turn and an unknown spawn answer an empty list whose `next` is `from`. A
  `progress::decoded` table in `progress.rs` over `AgentProgress` and `TranscriptTurn` slices: each
  reads its own type in order, another type and a body that does not decode left out; a `turns_of`
  table: a slice out of position order comes back sorted, another spawn's turns left out. A
  `dash_read_attached_turns` table in `src/cli/dashboard.rs`: a missing `progress.db` reads none and
  is left uncreated; an empty run id reads none; a seeded store reads the run's turns from the given
  revision and never another run's or another project's; `Instance` reads the instance's store
  through `instance_progress_db` under its project; `Empty` reads none. In
  `tests/dash_console_stream_periphery.rs`, over `serve_on` with a turn provider on a real progress
  store seeded through `progress_store::record_turn`: `spawn=u1%2Fimplementer%230` answers the
  current run's turns of `u1/implementer#0` and none of an earlier run's; no `spawn`, an empty
  `spawn` and a `from` of `x` answer 400; a failing turn provider answers 500; `?instance=` reaches
  the turn provider. This criterion OWNS THE TURN PROVIDER at `serve_on`, `handle_conn` and every
  call of them (Notes), `dash_read_turns`, `dash_read_attached_turns`, `instance_progress_db`,
  `open_existing_progress_db` and `dash_read_progress`'s use of it, `decoded` and its callers
  (Notes), `turns_of`, `ConsoleTurnView`, `console_turn_wire`, `console_turn_route` with its
  transcript arm, `console_transcript_json`, `TRANSCRIPT_PAGE`, the C1 docs and these rows; the
  snapshot is criterion 2's and the stream criterion 3's, NOT this one's.
- [ ] a test proves ONE FIGURE PER SPAWN. A `SpawnUsage` table in `progress.rs`: one message across
  three lines counts once; two messages sum; a turn with no usage, one with a `parent` and one with
  an empty `message` add nothing; with no result the figure is the sum; a result whose `meta.usage`
  is above the sum and one whose `meta.usage` is below it each give the result's figure; a result
  with no `meta.usage`, an all-zero one and a liveness fault keep the sum. In `dash.rs`,
  `console_snapshot_json` over two spawns' turns, one spawn ended, and a third spawn's result with
  no turn carries each one's figure, `turns` and `latest` and the run's `turn_head`, and over no
  turns an empty `spawn_turns` and a `turn_head` of 0;
  `console_snapshot_endpoint_filters_events_carries_progress_liveness_and_definitions` calls it
  directly with no turns and keeps its body assertions. In `tests/dash_console_stream_periphery.rs`,
  the served snapshot over a seeded store carries the fields, a failing turn provider answers 200
  with no turns, and the existing rows pass. This criterion OWNS `SpawnUsage`, `TurnTally`,
  `spawn_turns`, `ConsoleSpawnTurnsView`, `turn_head`, the snapshot's move into
  `console_turn_route`, its doc, the C2 docs and these rows.
- [ ] a test proves THE STREAM. In `tests/dash_console_stream_periphery.rs`, over `serve_on` with a
  turn provider on a real progress store: a stream opened with `turn_since` at the snapshot's
  `turn_head` and `follow=u1%2Fimplementer%230`, while turns of `u1/implementer#0` (A) and
  `u1/reviewer#0` (B) are appended, sends a `turn` frame for each new turn of A in position order
  and none of B, and a `usage` frame for each of A and B carrying its figure and its count over all
  its turns, a poll's `usage` frames in ascending `position`; no new frame carries an `id:`; turns
  at or before `turn_since` send no frame; a `turn_since` of `x` answers 400; with no `follow` no
  `turn` frame goes out. A turn of B appended after the snapshot and before the A turn a transcript
  page's `next` names yields B's `usage` frame on a stream opened at the snapshot's `turn_head`. A's
  `SpawnResult` carrying `meta.usage` sends A's `usage` frame again with the result's figure, ahead
  of the result's `event` frame. A new `RunStarted` whose run also carries A empties the tally, so
  the new run's first `usage` frame for A carries the new run's id as `run`, ahead of that
  `RunStarted`'s `event` frame, and counts its turns alone, while A's frames before it carry the
  earlier run's id; a poll whose provider answers no run keeps the tally, so A's next `usage` frame
  still counts its earlier turns. A turn appended while the turn provider fails reaches the client
  at a later poll. This criterion OWNS the turn provider's parameter of `serve_console_stream` and
  its clone in `handle_conn`, `turn_since`, `follow`, both frames, the stream's and `write_sse`'s
  docs, the C3 docs and these rows.
- [ ] a test proves THE CONSOLE FEED. In `dash.rs`,
  `console_event_filter_admits_only_the_named_run_lifecycle_types` holds `StepTaken` in its excluded
  list and every other type where it stood. This criterion OWNS `StepTaken`'s removal from
  `CONSOLE_EVENT_TYPES`, its doc sentence, the addendum's §2 lines (:112, :120, :130) and this row.

## Notes

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| each `serve_on` call: `tests/dash_run_tree_spine.rs:209`, `tests/dash_release_ready.rs:87`, `tests/common/served.rs:74` and `:141`, `tests/dash_calls_route_periphery.rs:181`, `tests/dash_kg_graph_route.rs:1378`, `tests/dash_console_stream_periphery.rs:135`, `dash.rs:4880` | | passes a turn provider answering no turn (C1) |
| each test call of `handle_conn` in `dash.rs` (10, from `:10699` to `:11537`) | | passes the same (C1) |
| `decoded_progress`'s callers: `crates/rigger-domain/src/hold_probe.rs:118`, `crates/rigger-domain/src/metrics.rs:1158` (its doc `:1154`), `progress.rs:643`, the test at `crates/rigger-conductor/src/hold_controller.rs:137` | `decoded_progress(..)` | `decoded::<AgentProgress>(..)` (C1) |
| `a_graph_request_reads_the_polled_run_inputs_only_to_re_point_a_unit_seed` (`dash.rs`) | row `("/api/console/snapshot", 1, 0)` | unchanged: the snapshot reads the run provider once (C2) |
| `console_snapshot_endpoint_filters_events_carries_progress_liveness_and_definitions` (`dash.rs`) | through `route` | calls `console_snapshot_json` with no turns; body assertions unchanged (C2) |
| `console_event_filter_admits_only_the_named_run_lifecycle_types` (`dash.rs`) | `StepTaken` admitted | `StepTaken` excluded (C4) |
| the snapshot and stream rows of `tests/dash_console_stream_periphery.rs` | | unchanged: the new fields and parameters are additive, and no existing stream row appends a `SpawnResult`; over a store with no turns, the only new frame is the `usage` frame of a result among a poll's `event` frames |

**Corners.**

- Concurrent: two tabs following one spawn each get every `turn` frame; a stream's tally is its own.
- Repeated: a turn in a transcript page and again in a `turn` frame is dropped by its key; a `usage`
  frame is a whole figure; a native reconnect's resend is bounded in COST.
- Lower bound: a working spawn's figure is its running sum, at most the result's within one process
  (THE FIGURE); no row asserts a direction between the two.
- Relaunch: a relaunch's turns carry the next launch ordinal from index 0 and later positions, so no
  cursor skips them; its result's `meta.usage` would cover its last process alone (inferred from a
  resumed session in spec 99's survey; no relaunch observed), so its figure can be below the sum.
- Resume: an adopted resume appends no `RunStarted` (`run_store::ensure_started_pinned`), so one
  slice holds every result of the run id and one `turns/<run>` stream both processes' turns; a
  resumed spawn's figure is its sum until its result is recorded, as Relaunch decides.
- Run change: a stream open across a new run empties its tally (`plan/implementer#0` recurs in every
  run); the new run's turns are past any earlier `turn_since`, since a position is the store's
  `AUTOINCREMENT` key, never reused after a delete
  (`crates/rigger-store-sqlite/src/eventstore/sqlite.rs:25`). A stream dropped before the new run's
  `RunStarted` reopens at a `since` below the run's first event, answered 410 (`dash.rs:4128`); the
  client takes the snapshot, which carries the run's figures, and reopens as THE CURSOR states.
- No run: a poll whose events carry no run (an aged-out instance, an attach read error, an empty
  provider) keeps the tally, so the run's return resends nothing.
- Positions: `turn_head`, `turn_since` and a `usage` frame's `position` are progress-store
  positions, never compared with `since` or `head`.
- Lost: a turn whose write failed (spec 99) is a gap in its launch's indexes and in the running sum;
  the result's figure still counts it.
- Empty: a run with no turn and no result has an empty `spawn_turns`, a 0 `turn_head`, empty pages.
- Reaped: a run start under the other store selection deletes the current run's turns (spec 181's
  Two selections); its later turns restart at revision 0, and an open stream skips those below its
  revision until it reopens.
- Existing data: a run recorded before spec 99 has no turns; each spawn it ended has an entry with 0
  turns and its result's figure.

## Landing order

The precondition is spec 99 landed on `main`, its implementation merged, so the base holds the
`TranscriptTurn`, `TYPE_TRANSCRIPT_TURN`, `progress::turns_stream_of`, `progress::Usage` and
`progress_store::record_turn` that C1 to C3 build on. C1, then C2, then C3: C2's snapshot and C3's
stream read through C1's turn provider, and C3's frames carry C2's figure through C2's `TurnTally`.
C4 is ordered after none: it touches no line C1 to C3 touch. Spec 181 lands after this spec: its
reset opens `progress.db` through C1's `open_existing_progress_db`.

## Before launch (operator)

1. Land spec 99 on `main`: its run's PR merged, the names Landing order lists at the base.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
