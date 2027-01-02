# Architecture addendum: Mission Control

**Intent.** The console a person keeps open while rigger drives a project: what every agent is
doing right now, what happens next, what needs a human, why a unit was rejected, and the map of
the codebase being changed - for every project the machine is running, at any moment of a run,
not only its head. It is one browser page that rigger serves itself. Everything on it is folded
from the log by the same Rust that drives the loop, compiled to WebAssembly and run in the
page, so the console can never disagree with the conductor or with `rigger status`. It is the page
the dashboard serves: the older page is gone, and the Knowledge tab takes the place of its
knowledge-graph panel.

The visual contract is the Rigger Mission Control mock, artifact
`54f8451e-ca21-45a5-bab7-575e57451b20` (approved 2026-09-06 as the goal). Every mark the mock
shows has a recorded source in this design; where the log did not hold one, this design adds
the recording. The console looks like the mock and shows what the log proves - and the log is
made to hold everything the mock shows.

## Problem

This is what the design found. The dashboard page it speaks of is the older one, since removed.

The loop records a great deal: every spawn, every progress line, every gate verdict, every
finding, stance and ruling, every merge. Two things it does not record, and five surfaces it
lacks, stand between that record and the four questions a person asks while a run is live.

- **No surface answers the operator's questions.** `rigger status` prints the frontier and the
  blocker lines; the dashboard (`crates/rigger-servers/src/dash.rs`, 11,240 lines, and its page, 2,398 lines)
  renders a run tree, gate metrics and a graph panel. Both are snapshots of *state*. Neither
  says what an agent is doing at this second, what the next three steps of the run are, what
  needs a human and with which command, or why round 4 was rejected when round 3 fixed the
  named defect. On this project's own runs the operator ends up polling the event store with
  hand-written scripts to learn that a verdict landed or a sweep finished.
- **No time.** The log is append-only and complete, yet every surface shows only its head. A
  post-mortem of a six-attempt unit is done by re-reading event dumps by position. The
  question "what did the theater look like when round 2 was rejected" has an exact answer in
  the log and no way to see it.
- **The agent's own session is not in the log.** A worker reports progress lines and a
  result; its actual work - the tools it ran, what they printed, the edits it made, the tokens
  it spent per turn - lives only in the editor harness's session files, outside rigger. So no
  surface can show a transcript, a per-agent or per-unit token burn, or what a silent agent is
  doing between reports, and a post-mortem reads harness files by hand.
- **Steps are not recorded.** `rigger step` advances the frontier and returns a wave, but the
  log carries no record of the invocation itself, so "how many steps has this run taken" and
  "when did the frontier last move" are inferred from spawn timestamps.
- **Three folds of one log.** `rigger status` folds the log (`ledger::project`,
  `blocker::from_state`), the dashboard folds it again (`build_state`), and every operator
  script folds it a third time. The dashboard's release-ready line is kept equal to status's by
  a test *because they drifted once*. Every new surface written in another language is another
  fold that can drift.
- **The graph in the browser is a second implementation.** The page reimplements
  neighborhoods, layouts and label placement in JavaScript over payloads the server computes,
  while `contextgraph` already answers the same questions in Rust (neighborhood, card, path,
  communities). Two implementations of one query set drift, and the JavaScript one is the
  slower and the less proven of the two at this repository's real scale (21,394 entities before
  spec 86, about 9,000 after).
- **One machine, many projects, no attention routing.** The dashboard is already a
  fixed-address machine singleton with an instance registry (`/api/instances`), but an
  escalation, a release-ready run or a stalled frontier on any project is discovered by looking
  at it. A person should be able to walk away and be tapped.

## The console

### 1. One page, eight views

```
  +---------------------------------------------------------------------------------------+
  | * Rigger Mission Control   [project v]   run 0f85a1f5 . spec 90 - hermetic ...  [Theme] [^K] |
  +---------------------------------------------------------------------------------------+
  | Fleet  Theater  Agents  Conference room  Messages  Knowledge  Plan  Briefing              |
  |                         o heartbeats 2 of 2   o frontier 5m ago   o churn 0 awaiting audit |
  |                                                        o dash   o store   budget 1284k tok |
  +---------------------------------------------------------------------+-----------------+
  |                                                                     | NEXT            |
  |                              the view                               |  1 Adjudicator  |
  |                                                                     |    rules on C2  |
  |                                                                     |  2 C3 unblocks  |
  |                                                                     | NEEDS YOU       |
  |                                                                     |  (empty: walk   |
  |                                                                     |   away)         |
  |                                                                     | RUN             |
  |                                                                     |  spec 90 . base |
  +---------------------------------------------------------------------+-----------------+
  | (>)  |----+----+----+----o======================================|   LIVE 12:41 . 3146190 |
  |      09:00     10:00     11:00       ^reject  ^approve  |integrate                       |
  +---------------------------------------------------------------------------------------+
  | statusline > U90 . checkin review r1 . 3/3 units . healthy . step#12 4m ago      live |
  +---------------------------------------------------------------------------------------+
```

The shell is a fixed grid: header, tab bar with the health strip, the view beside the dock, the
time scrubber, the statusline. Each view answers one question; the dock answers "what next and
what needs me" on every view.

| View       | The question it answers                                  | Folded from                                    |
|------------|-----------------------------------------------------------|------------------------------------------------|
| Fleet      | What is every project on this machine doing?              | the registry, one small fold per instance      |
| Theater    | Where is each unit in Plan / Build / Review / Integrate?  | units, spawns, transcripts, verdicts, merges   |
| Agents     | What is this agent doing, and what has it done?           | every spawn of the run; one spawn's request, last report, findings, decisions, result |
| Conference room | Who said what, and when, in the meeting on a spec or on a run's piece, and how does it stand? | every such meeting on record, turns, decisions, questions, a piece's changes, checks and rulings, orchestrators' messages about it |
| Messages   | What do agents and orchestrators say to each other?       | every message on record, and what closed each ask |
| Knowledge  | What does the code look like, and what is changing?       | the graph, plus the run's blast radius         |
| Plan       | How far along is the run, and how fast is it going?       | the unit DAG, gates, durations, rounds, tokens |
| Briefing   | Tell me where things stand, in prose, and what ran before. | the whole fold, rendered as sentences; every run's own records |

### 2. Everything is a fold of the log, at a position

The console has exactly one model: **the state of the run after the first N events**. The time
scrubber moves N. The live head is N = the store's head, and new events move it forward; a
replay is N moving forward on a timer; a scrub is any N. Every view renders from the same state
struct, so the theater, the plan and the briefing at position N are three renderings of
one fact, never three folds.

```
   event log (run stream)         progress store                  liveness markers (disk)
   RunStarted .. UnitProposed ..  progress lines (time, text)     per-spawn heartbeat mtime
   SpawnRequested .. StepTaken    transcript turns per spawn      (live head only)
   GateVerdict .. ReviewFinding   (text, tool call, tool result,
   DecisionMade .. UnitIntegrated  edit, usage, time)
          |                              |                                  |
          v                              v                                  v
   +---------------------------------------------------------------------------------+
   |  fold(events[..N], progress[..t(N)], usage[..t(N)], ages)  ->  ConsoleState      |
   |     units (ledger::RunState)   agents (spawn + latest turn + result)             |
   |     reviews (findings, stances, verdicts by unit, round)   steps (StepTaken)     |
   |     plan (DAG, gates, durations, ETA, token burn)   attention (needs-you items)  |
   |     brief (sentences)   health (signals)   next (steps)   statusline             |
   +---------------------------------------------------------------------------------+
          |            |            |            |            |
       Theater      Agents      Reviews        Plan       Briefing  ... Dock, strip, statusline
```

The Conference room stands apart from that fold: a meeting on a spec belongs to no run, and the meetings on
pieces are of every run on record, so the server reads the meetings, and answers them as they stood at the
moment the slider is at. The messages stand
apart from it too, and the server reads them: most are an orchestrator's, which belongs to no run.

Only **console events** count toward N: the run-lifecycle types (`RunStarted`,
`UnitProposed`, `UnitStarted`, `UnitStatus`, `UnitIntegrated`, `UnitFailed`, `UnitEscalated`,
`UnitResumed`, `SpawnRequested`, `SpawnResult`, `StepTaken`, `GateVerdict`, `ReviewFinding`,
`DecisionMade`, `LessonLearned`, `BlastRadiusComputed`, `FileTouched`,
`DefinitionSuperseded`, `RunHeld`, `RunReleased`, `DagRecorded`,
`SpecDefect`, `DeferredGateFailed`, `ManualReview`). The graph-extraction
types that share the stream (`CodeEntityExtracted`, `EdgeInferred`, `DocLinkExtracted`,
`DocConceptExtracted`) are the knowledge graph's and reach the console only as the graph payload; they never appear on the
scrubber. A run of this repository's size has a few thousand console events and two million
graph events, so this filter is what makes "the state at every position" cheap.

Times come from each event's `recorded_at`. At the live head, an agent's age is its heartbeat
marker's age; at a replay position, its age is the time since its last transcript turn or
progress line before that position, so a replay shows the same staleness the operator would
have seen then.

### 3. The agent's session is in the log

**Why.** The mock's Agents view is a transcript: the prompt, the agent's reasoning text, the
tools it called, what they printed, the edits it made as diffs, and its result; the Plan view
burns tokens per unit; the Theater card says what an agent is doing even when it has not
reported. None of that is a rendering choice - it is data the log must hold. Today a worker's
session is written by the editor harness into its own session files, keyed by nothing rigger
knows. The join exists: every spawn's prompt begins with its spawn id, and the harness writes
each sub-agent's session as a line-delimited file whose first message is that prompt. So the
transcript of a spawn is locatable exactly, without guessing.

**Transcript sources.** A transcript source is the one place rigger reads a spawn's session
from; two are shipped. The *editor-session source* scans the harness's project directory for
this repository (its path is derived from the repository root the same way the harness
derives it, overridable by `RIGGER_TRANSCRIPT_ROOT` for tests and unusual homes) for
sub-agent session files whose first message carries the spawn id, newest first. The *driver
source* is the headless driver (`rigger workflow`, `rigger run`), which receives the agent's
message stream directly from the agent SDK and records turns as they arrive, with no file
scanning. A run records which source each spawn's transcript came from.

**What is recorded.** Into the progress store (the separate store `rigger progress` already
appends to, never the run stream), one `TranscriptTurn` record per message of the session:
the turn index, its time, its role, and its blocks - text; a tool call (tool name, its input;
an edit tool's old and new text kept whole so the console renders the diff; a shell tool's
command); a tool result (its output, capped at 32 KB per block with the head and tail kept
and the omitted byte count recorded) - and the usage the harness reports on the message
(input, output, cache-creation and cache-read tokens). At the spawn's completion the totals
are written into the existing `SpawnResult` event's `meta.usage`, so the run stream carries
per-spawn tokens without a new run-stream type, and `rigger stats` and the Plan view read the
same numbers.

**When.** Three moments, all the same code: while a spawn is live, the dash singleton's
transcript tailer follows the growing session file (polling its length every two seconds)
and appends turns as they land; at
`rigger result <id>` the worker's own recording call ingests whatever the file holds and
writes the usage totals; at every `rigger step`, any spawn with a result and an incomplete
transcript is ingested to the end (a courier that died mid-session still leaves a complete
record). Ingestion is idempotent by (spawn, turn index): a turn is recorded once.

**What it closes.** The Theater card's "what" is the
latest transcript turn when no progress line is newer (a tool call reads as `running cargo
test --test all cli::`, an edit as `editing crates/rigger-servers/src/dash.rs`), so a silent agent is never blank. Token
burn per unit is the cumulative usage of its spawns over time; the budget chip sums what
the run's ended agents reported (6.8); the Fleet's "tokens today" sums instances. The transcript is also the evidence a
review finding can link to (a finding's `about` naming a spawn turn opens it).

### 4. The core runs in the browser as WebAssembly

**Why.** The fold above already exists in Rust and is the conductor's own: `ledger::project`,
`blocker::from_state`, `progress::consolidate`, `spawn::step_result`, `metrics::project`, the
run tree in `dash.rs`, the `contextgraph` queries, the community and concept derivations. None
of those modules touches a file, a socket or a process (each imports no `rusqlite`, `tokio`,
`std::fs`, `std::process` or `std::net`); they are pure functions over `Event` slices and the
`Graph`. Compiling them to WebAssembly and running them in the page makes the console's fold
*the same code* as the conductor's, not a translation of it. That is the only way the fourth
fold cannot drift: it is not a fourth fold.

**What runs in the core.** A `core` build of the library containing the pure modules and one
new module, `console`, that holds the view models (theater lanes, agent transcripts, review
boards, plan instruments, briefing sentences, next steps, needs-you items, health signals, the
statusline, the palette commands, the scrub track) and the map engine spec 84 defines
(districts, degree rank, semantic zoom budget, label placement, hit testing). The same
`console` module serves `rigger status` (the statusline and the needs-you lines are printed by
the CLI from the same functions), so the terminal and the page are one authority too.

**What stays in JavaScript.** Only what a browser must do: the DOM (building the shell and the
view markup from the core's JSON), the canvas draw calls for the map (the core returns a draw
list: circles, labels, edges with screen coordinates), input (scroll, drag, click, keys), the
event stream connection, and the theme. The page holds no model of the run and no graph
algorithm; if a number is on screen, the core produced it.

```
   +---------------------------- the served page ------------------------------+
   |  JavaScript (thin)                     |  console core (.wasm, Rust)        |
   |  - shell, tabs, dock, scrubber DOM     |  fold_reset(events)  fold_push(e)  |
   |  - EventSource /api/console/stream     |  launch_push(l)                    |
   |                                        |  fold_at(N) -> ConsoleState json   |
   |  - canvas: draws the returned list     |  view(name, params) -> json        |
   |  - input -> core calls -> re-render    |  graph_load(payload)               |
   |  - theme, fonts, palette, toasts       |  graph_query(kind, params)         |
   |                                        |  map_build(w,h)  map_frame(cam,sel)|
   |                                        |  map_hit(x,y)    statusline()      |
   +----------------------------------------+------------------------------------+
                   ^ JSON strings across a two-function ABI (alloc/call), no glue crate
```

**The ABI.** Three exported functions - `console_alloc(len)`, `console_free(ptr, len)`,
`console_call(op_ptr, op_len, in_ptr, in_len) -> u64` (packed pointer and length of a JSON
reply) - and one global `Console` state inside the module (WebAssembly in a page is
single-threaded, so the state needs no lock). Every request and reply is JSON through
`serde_json`, which the crate already depends on. No binding-generator crate is added and no
JavaScript is generated: the whole page-side ABI is thirty lines of loader.

**The build.** A workspace member `crates/rigger-console-wasm` is a `cdylib` that depends on the
library with `default-features = false, features = ["core"]`. The library's I/O dependencies
(the SQLite and server event-store backends, the async runtime, process and filesystem
helpers) move behind a `store` feature that stays in `default`, so the default lane builds
exactly what it builds now and a second lane, `--no-default-features --features core`, builds
the pure subset for any target. The main crate's `build.rs` compiles the member for
`wasm32-unknown-unknown` in release mode into `OUT_DIR` (a nested cargo invocation with its
own target directory, so it never contends for the outer build's lock), and the binary embeds
the result with `include_bytes!`; the page loads it from `/console/core.wasm`. The nested
build reruns only when something the core compiles changes: the files its own dep-info names,
the manifests of their crates and of the workspace, and `Cargo.lock`. The target is an
operator install (`rustup target add wasm32-unknown-unknown`, named by the build error when it
is missing) and a workflow-level install in CI - never something a unit installs.

**Budget.** The module stays under 3 MB uncompressed; instantiation under 200 ms on the
operator's machine; a fold of 10,000 console events under 16 ms (one frame), so a scrub is
never perceptibly late. A frame of the map at full extent stays under 8 ms of core time.

### 5. The data plane

```
   browser page                              rigger (the dash singleton, one process)
   -------------                             --------------------------------------
   GET /                                --->  the console page (shell + JS + font links), its
                                               header naming the dash's own project by its folder
   GET /console/core.wasm, /console/fonts/* -> embedded assets from the binary
   GET /api/console/snapshot?instance=  --->  { run_id, spec, base, console events of the
                                               newest run of the clone the dash was started
                                               from, the questions, answers and claims of other
                                               runs, progress lines, of each launch of an
                                               agent of the run its spawn, its number, whether
                                               it closed and when, per-spawn usage
                                               totals and turn counts, liveness ages,
                                               definition (stages, gates, liveness bound),
                                               head position, action token }
   GET /api/console/stream?since=N&follow=<spawn>
                                        --->  text/event-stream, from a 200 ms re-read of
                                               the run's inputs: `event` per new console
                                               event of the run and per new question, answer
                                               or claim of another run, `progress` per new
                                               progress line, `launch` per launch of an agent
                                               that opens or closes, `turn` per new
                                               transcript turn of the followed spawn plus a
                                               `usage` frame per spawn as its totals grow,
                                               `liveness` every 5 s, `matters`, what has
                                               stopped or finished in the run, on connect and
                                               when it changes, asked for every 5 s and never of
                                               another project, `attention` when an
                                               entry first appears, `heartbeat` every 15 s,
                                               `period`, how often that is, as the stream
                                               opens, and `read`, whether the run was read and
                                               why not, on connect and when it changes
   GET /api/console/agents              --->  every agent asked for in the current run, by piece,
                                               newest first: its role, its state (at work, stopped
                                               for silence, failed, done, or with no result), when
                                               it was requested and, of one at work, what
                                               `rigger status --json` prints of it, its sign of life
                                               aged outside the run's holds; which one is the newest
                                               at work, or else the newest; and the moment that is
                                               of, asked for every few seconds while the Agents view
                                               is shown
   GET /api/console/agent?id=           --->  one agent of the current run, or a 404 when no
                                               request of the run has the id: its piece, its role,
                                               its criterion, its task and its instructions whole,
                                               when it was requested, its state, whether a launch of
                                               it continued a session, whether it is a later turn
                                               whose records are on the agent its session was
                                               launched as, each finding and decision it recorded,
                                               in order, a finding with every location it names,
                                               and, of one not at work, its result, how long it
                                               ran, its tokens and its turns; of one at work, what
                                               the list above holds of it
   GET /api/console/runs                --->  every run of the dash's own project, latest first,
                                               and whether the episode archive was read, asked
                                               for only while the Briefing shows its lists
   GET /api/console/owed                --->  each open obligation of the dash's own project,
                                               oldest first, its age and whether it is overdue
                                               as of the read, the line that says the age bound
                                               and how many questions about a spec are open, asked
                                               for only while the Briefing shows its lists
   GET /api/console/run?id=             --->  the run of the dash's own project with that id:
                                               what the list says of it, whether it is its
                                               clone's latest and whether the archive was read, or a 404
                                               when no run has the id, asked for only while the
                                               Briefing shows that run
   GET /api/console/run/account?id=     --->  that run's short account, asked for and missing as
                                               the row above: what was asked, whether its plan is
                                               on record, each piece with where it stood last and
                                               when, and how many of the records it is told from
                                               do not decode
   GET /api/console/run/story?id=       --->  what happened in that run, in order: its plan, each
                                               step of a piece, each failed check, rejecting review,
                                               hold and release, with its time, how many of its
                                               records could not be read and whether its plan is on
                                               record, asked for as the run itself is
   GET /api/console/run/brief?id=       --->  where that run stands, asked for and missing as the
                                               run itself is, and asked for of the clone's current run
                                               while the Briefing shows its lists: its spec's name, the moment of its
                                               newest record, how long it took less its holds, how
                                               many agents it asked for, the tokens their
                                               results report, its pieces landed of
                                               planned, where each piece stands, or each step of a
                                               plan still being made, how many agents are at work,
                                               what is next, in the workflow it last recorded,
                                               whether that is on record, what stands of its plan,
                                               without which neither that the run is done, its
                                               pieces landed of planned nor that it ended with no
                                               closing account is said, whether it is no
                                               clone's current run and not known to be done,
                                               whether it is its clone's latest, whether the
                                               archive was read
                                               and how many of its records could not be read; and
                                               what came of it: its closing account and who
                                               checked it, each piece's account, each piece that
                                               landed, each attempt a review rejected with one
                                               sentence of why and each decision of its planner
                                               and its operator with what replaced it, each of these
                                               parts but the closing account with how many of its
                                               own records could not be read
   GET /api/state                       --->  the dashboard's snapshot of the run, which holds the
                                               lines `rigger status` prints of its hand-over,
                                               asked for beside the clone's current run's brief and
                                               as the run's matters change
   GET /api/console/run/feed?id=&after=&text=
                                        --->  at most 100 lines of that run's feed past the
                                               position `after`, those that hold `text`, whether
                                               more follow, whether the run is its clone's
                                               latest and whether the archive was read
   GET /api/console/run/feed/words?id=&at=
                                        --->  all the words of that run's record at the position
                                               `at`, asked for when a line cut to fit is opened
   GET /api/console/run/file?id=        --->  that run as one HTML file that opens with no server
                                               and no network: the console page with its core, its
                                               fonts and what the rows above answer of the run
                                               inside it, every line of the feed with its whole
                                               words, naming its project by its folder's name and
                                               when it was saved; those answers are compressed in
                                               it, and the page decompresses them with what the
                                               browser itself provides, or says in place of its
                                               views that this browser cannot; its length is the
                                               size of the file; missing as the run itself is, or
                                               why the run could not be read whole. Made on a thread
                                               of its own, so the dash answers other requests
                                               meanwhile;
                                               asked for when the palette's command to save the
                                               open run is chosen
   GET /api/console/understanding/file  --->  the project's understanding as one HTML file of the
                                               same kind: inside it is what the rows of this table
                                               answer of the list of runs, what is owed, the whole
                                               system, the code as groups by code with tests left
                                               out, the memory in force and with its historical
                                               records, each list whole, and every record of it.
                                               It holds each record of the memory once, and the page
                                               makes both lists and each record's page from that. An
                                               archive that could not be read is held as that,
                                               without the reason, and where an answer gives the
                                               path of the project's folder its name stands there,
                                               as a spec elsewhere is told by its file's name, so
                                               a path on this machine is in the words of records
                                               alone; its X-Rigger-Project header names the
                                               project; where any part cannot be read, why, and no
                                               file. Each part is read once, on a
                                               thread of its own
   GET /api/console/workflow            --->  the workflow the dash's own project declares today:
                                               each stage with its needs, its gates and whether it
                                               is the one that fans out, or why it could not be
                                               read. The page draws a run in it only where the run
                                               has none on record; a run that recorded its own is
                                               drawn in that, which reaches the page on the records
                                               that pin it. Asked for as the page opens, when the
                                               Theater is shown, when a run starts and when a closed
                                               stream is recovered
   GET /api/console/words?text=         --->  the parts of the dash's own project's code each word of
                                               the text names, as `rigger graph --lookup` names them,
                                               of its first twelve words, with how many it has:
                                               at most eight a word, each with its kind and where it
                                               is defined, how many fit in all, the nearest names
                                               where none does, how many tests fit, and what is
                                               withheld, or why no part can be named, asked for when
                                               typing in the palette pauses
   GET /api/console/groups?lens=&tests=&group=
                                        --->  the code of the dash's own project as the groups of
                                               one reading, with the links between them, or the one
                                               group named, opened on its parts, each list cut at a
                                               hundred with its total, and how many tests are left
                                               out, or why the graph could not be read, asked for
                                               when the Knowledge tab is shown
   GET /api/console/system              --->  the code files the graph holds in each language,
                                               test files left out, or why that cannot be told, and
                                               what that read says of itself, asked for when the
                                               Knowledge view is shown
   GET /api/console/part?id=            --->  the part of the dash's own project's code with that
                                               id, as its graph describes it now: where it is
                                               defined, its group and concepts, the code's comment,
                                               what it uses, what uses it and the tests that refer
                                               to it, each list at most 50 entries with its total;
                                               that the graph holds no such part or withholds it; or
                                               why it could not be read. Asked for only while the
                                               Knowledge view shows that part
   GET /api/console/part/records?id=&shown=
                                        --->  the decisions, lessons and findings that name that
                                               part, then those that name a place inside it or the
                                               file it is defined in, by its path or by a section or
                                               rationale line of it written with `#`, each group
                                               newest first, each
                                               record as the memory gives it, a HISTORICAL one with
                                               the reason `rigger peers` gives: how many there are
                                               and the first of them, 50 past the `shown` the page
                                               has; or why the records could not be read. Asked for
                                               only while the Knowledge view shows that part
   GET /api/console/memory?historical=&kind=&run=&outside=&unrecorded=&part=&no_part=&shown=
                                        --->  the project's decisions, lessons and findings that
                                               `rigger peers` marks LIVE in the dash's own folder,
                                               and with `historical` those it marks HISTORICAL too,
                                               each of these with its reason, newest first, each
                                               with its kind, id, summary, when it was recorded and
                                               its run; kept to a kind, to a run, to those recorded
                                               outside one or whose run is not recorded, and to
                                               those that name a path or a place inside it, or no
                                               place; a hundred more than the `shown` the page has;
                                               beside how many fit of how many, how many are in
                                               force and how many historical, and the runs they
                                               name; or why they could not be read. Asked for only
                                               while the Knowledge view shows the memory, and again
                                               10 s after each answer
   GET /api/console/memory/record?id=   --->  every record of that memory with that id, newest
                                               first, each whole: who recorded it, why it is
                                               HISTORICAL, the steps to its latest replacement and
                                               the other decisions that replaced it, what it
                                               replaced, and each place it names with where that
                                               stands in the code now: another record, a part the
                                               graph holds, a file or folder it holds none for,
                                               gone, or why it cannot be told; or why the records
                                               could not be read. Asked for only while the
                                               Knowledge view shows that record
   GET /api/console/room                --->  every meeting held on a spec of the dash's own
       ?spec=&run=&piece=&attempt=&at=         project or on a piece of any run of it, in whichever
                                               clone, as one list, the open ones first and then the
                                               last spoken in: a spec's with its spec, how it stands
                                               and when something was last recorded in it; and a run
                                               with its spec, its start, its clone and when a meeting
                                               of it was last spoken in, over each of those in the
                                               order they began, with its piece, its attempt, the
                                               number that reads as, how it stands and when it began;
                                               and one of them whole, on the `spec` named, or on the
                                               `attempt` of the `piece` of the `run` named, or, where
                                               none is, the one last spoken in: each turn, request,
                                               decision, question and answer, and in a piece's each
                                               change with its gates' verdicts and each ruling, in the
                                               order recorded, with who and when, and between them
                                               where the text changed and where the meeting ended; or
                                               why they could not be read, or why the one named could
                                               not, beside the list. With `at`, a place on the log,
                                               all of it is as it stood there, and a meeting begun
                                               later is not listed. The dash keeps what it read, and
                                               an asking reads what was recorded since; a run that has
                                               ended is read whole as a meeting of it is opened. No
                                               log is made by the asking. Asked for while the
                                               Conference room is shown, again 3 seconds after each
                                               answer, and at a moment once
   GET /api/console/messages            --->  what the agents and orchestrators of the dash's own
       ?before=&after=&id=&at=                project said to each other, in whichever clone, and
                                               among it every question asked and each answer: a page
                                               of at most 200 of them, the newest or, by a place on
                                               the log, those before it or after it, or those up to
                                               the one of an `id`, the oldest first, with how
                                               many there are, how many are older than the page and
                                               how many newer. Each message is given as
                                               `rigger say --read --json` gives it, with its place,
                                               whose words it holds, what closed it where it is an
                                               ask that is open no more, and each spec in whose
                                               meeting it stands; each question at the place it was
                                               first asked, with its words and choices as last
                                               stated, who asked, its answers, the one that stands,
                                               those that handed it to the owner, since when it is
                                               his to answer and where it stands in the specs'
                                               meetings; and each answer with who gave it, its
                                               question and what it says, or why it hands that to
                                               the owner. Beside a page after a place stands each of them
                                               at or before it that reads otherwise since; or why
                                               they could not be read. With `at`, a place on the
                                               log, all of it is as it stood there. The dash keeps
                                               what it read, and an asking reads what was recorded
                                               since. No log is made by the asking. Asked for
                                               when the Messages view is opened, again 3 seconds
                                               after each answer while it shows the present, for a
                                               moment the slider is moved to, and for a page more
                                               where the reader asks for one
   GET /api/console/transcript?spawn=   --->  the spawn's recorded turns (paged by index)
   GET /api/graph?payload=map           --->  the whole graph for the map (entities, kinds,
                                               files, typed edges, communities, concepts,
                                               proof counts), cached per index stamp
   GET /api/code?file=&line=            --->  a window of the file at the run branch
   GET /api/code?diff=<unit>&sha=       --->  git diff of the unit's worktree sha vs its base,
                                               resolved through the unit's lineage ref when
                                               the sha is no longer on any live branch
   GET /api/console/fleet               --->  one small fold per registered instance
   GET /api/instances                   --->  each project the registry heard from in the last
                                              fifteen minutes, and whether it is the dash's own,
                                              asked for by the Fleet only while it shows
   POST /api/actions/resume-unit        --->  guarded action (section 7)
   POST /api/actions/ruling             --->  guarded action (section 7)
```

The server does no folding for the console page but its lists of runs and of what is owed and what
it answers about one run opened by its id, which span records the page is never sent, its list of
the run's agents, which takes those at work from the fold `rigger status` prints, one agent's page,
which tells an agent's state and what it last reported as that list does, the parts words
name, which is the lookup `rigger graph --lookup` prints, what it answers about one part of the
code, which it reads from the graph near that part, and the code as groups, which is the fold
`/api/graph` answers its overview from. Its job is
to hand the page the raw materials (events, progress, usage, transcripts on demand, ages, the
graph payload, code windows) and to keep the stream open. Transcripts are large, so the snapshot
carries only per-spawn usage totals and turn counts. The Agents view reads the record and shows no
turn of a session (6.2). The existing `/api/state` and
`/api/graph` routes stay for the transition and for external readers; of `/api/state` the console
reads the hand-over's lines alone, for the Briefing.

Three sources feed the fold: the run stream, the progress store (progress lines, transcript
turns, usage) and the liveness markers. The snapshot carries the first two at once so the page
renders before the stream connects; the stream then carries deltas only. A dropped stream
reconnects with `since=` the last position received and is shown on the health strip (`dash`
turns amber while disconnected); the page never fabricates events while offline.

What needs a person is drawn beside every view, above it in a narrow window, from the fold at the
head that the core answers each snapshot and each new event with, so it says what stands now
whatever position is shown. What has stopped or finished in the run is not in that fold, since it
takes a clock, the agents' markers and git to tell: the stream's `matters` frame says it, as `rigger
status` does, and whose each matter is. A matter that is the reader's stands after the fold's list,
any other in a list under it, and until a first frame was read the page says that it cannot tell yet.
While the stream is down it also says since when the page has not been
updated, and when the snapshot cannot be read or the run cannot be folded it says why, never that
nothing needs anyone. A read that fails under an open stream is tried again and told with its reason,
which the strip's `store` dot shows: the list stands as it was until one succeeds.

### 6. The views

Every view renders every element the mock shows from recorded data. A view's *empty state*
exists only for a store with nothing to show (no run yet, no findings in a round) and names
the command that produces the data; it is never a substitute for a recording this design
provides.

#### 6.1 Theater

```
   UNIT                    PLAN          BUILD                REVIEW                INTEGRATE
   ------------------------------------------------------------------------------------------
   Plan & critique         [Plan  done]                                             [DAG approved]
   u90c1 . runner hermetic               [Implementer done]   [SDET done][Arch done] [merged . 5df3c3d]
                                          [SDET-Author done]   [Adversary done]
                                                               [Adjudicator done]    r1 ok
   u90c2 . line-free guard               [Implementer done]   [Lens:SDET o cargo test --test all cli::]  r1 x  r2 x
                                          [SDET-Author done]   [Lens:Arch  o editing tests/audit.rs  2m]
   u90c3 . lanes green     waiting on u90c2
   Drive                                  step#1 .. step#12  (last step 4m ago)
```

One lane per unit plus the plan lane and the drive lane; four phase cells. An agent card shows
its persona, what it is doing (its latest progress line, or when the transcript has a newer
turn, that turn rendered as an activity: `running <command>`, `editing <file>`, `reading
<file>`, `thinking`), its age since the last heartbeat and a pulsing dot while working (grey
when stale, faint when done). The Review cell carries the round pile (`r1 x`, `r2 ok`). The
active cell is tinted; a landed unit's Integrate cell shows the commit. The frontier at
position N is the set of spawns without a result at N. The drive lane lists every `StepTaken`
as a badge with the current one highlighted and the last step's time. Clicking an agent card
opens it in Agents.

Fold inputs: `UnitStarted`/`UnitProposed` (lanes, needs), `SpawnRequested`/`SpawnResult`
(cards, phases from the stage and the persona), progress lines and transcript turns (the card
text), `GateVerdict` (the gate badges), `UnitFailed` with cause `reject` and the adjudicator's
verdict record (the round pile), `UnitIntegrated` (merged), `UnitEscalated` (the lane turns
critical), `StepTaken` (the drive lane).

Of this section the tab draws the run's pieces alone today, at the moment the slider shows and in
the run's own workflow in force there: the one it recorded as it started, or at the latest later pin
of its definition. Its stages stand in the order their needs give, a piece named for a stage in that
stage and every other piece in the stage that fans out, each with its state in the words
`rigger status` uses and the attempt it is at, a planned piece that has not started among them. The
pieces no stage of it holds stand after the stages. Where the stages in force are not those the
run's start recorded, the tab says that the workflow changed after it started. Only where none is on
record does it draw the one the project declares today, and say that the run's own was not recorded;
where that cannot be read either, it says why and lists the pieces with their states. With no run it
says so.

#### 6.2 Agents

Left: every agent asked for in the clone's current run, grouped by piece under the piece's name and
its criterion, newest first. A row holds the agent's role with its attempt and its state: at work, stopped
for silence, failed, done, or with no result. A row of one at work says how long ago it last
reported and what it said it was doing. Each row leads to its agent's address, and the view opens on
the newest agent at work, or else the newest, where the address names none. With no agent asked for
it says so.

Right: the selected agent's page, from the record alone, in order:

1. **Header** - its role with its id beside it, its state with how long it ran or how long ago it last reported,
   and its tokens where its result reports them.
2. **What it was asked** - when, the piece's criterion, its task open and its instructions behind a
   disclosure, both whole and each scrolling by itself. Where a launch continued a session, it says that what was sent then is not
   on record.
3. **What it last reported** - while it is at work, with its sign of life.
4. **What it found and decided** - each `ReviewFinding` and each decision whose `meta.spawn` is this
   id, in record order, a finding with every location it names. A later turn of a kept-open session
   with none says they are on the agent its session was launched as.
5. **Result** - once it is not at work: its output or its error, or why the host stopped it for
   silence, with its tokens and its turns.

Where the record holds nothing for a part, the page says that nothing was recorded. It shows nothing
of an agent's session: no turn, tool call or terminal block. The view is the present whatever moment
the slider shows, and says so.

#### 6.3 Conference room

```
   Meetings                    specs/236-the-conference-room-....md
   * specs/236-...             Open
     Open
     last word 14:02           critic    remark           13:40   What is drawn of a lost seat? ...
   v specs/234-...             builder   for the author   13:41   For the author: two readings ...
     started 11:02 in rigger   mia       decision d-236   13:55   The error is drawn, then the turn.
     last word 13:58                     Their last words were open then: critic builder
       u234-c1                 --- The text changed here, from ff02... to 91ab... ------- 13:55 ---
       Open                    critic    nothing to add   14:01   Nothing to add.
       attempt 3, began 13:51  docs      orchestrator's message-41c...   14:02   Does it touch the dash?
       Earlier: attempt 1                The seats were not given this.
         attempt 2             builder   asked for a turn, no answer yet   14:02
   > specs/231-...
     started 09:14 in rigger2
     last word 11:17
   Decisions
     decision d-236
     The error is drawn, ...
     mia, 13:55
```

It shows two kinds of meeting by one reading and one view. One is each meeting `rigger critique` held on a
spec, one for each spec whichever clone and call held it, as `MeetingRecord` reads it, the reading
`rigger critique` and `rigger run` go by. The other is each in which the reviewers of a run's piece and its
builder talk its review through, one for each attempt of the piece, in every run on record.

The list stands beside, one for both kinds: the open entries first, and then by the last word, the newest first.
A spec's meeting is an entry. A run is one entry, open while a meeting of it is, its last word the newest of any
of its meetings, and it is named by its spec, when it started and the clone it is of. Under it stands each of its
pieces on one line: its name leads to its last meeting, over how that stands, and after it stands a link to each
earlier attempt's. A run with an open meeting and the run of the meeting shown stand unfolded, and any other is
one line that opens. What a reader opened or closed stays so as the room reads again; going to a meeting in a run
the reader had closed unfolds it. The last word of a piece's meeting is the newest turn answered, session lost,
decision, ruling or end: a request, a gate's verdict and a message move no run. A meeting of a piece in which no
turn was answered is listed only while its run can hold more, and its address opens it after.

Whether a spec's meeting is open, settled or closed by its author is said of the last text a turn was asked on,
with the seats that were asked then, so a workflow changed since changes no past meeting; open says that the
record holds no end, never that a call is running. A piece's meeting is open, settled with nobody called,
approved or sent back by the decider, failed, with the cause where the record gives one, or left without an end,
where its clone began another run or is gone. `rigger stats` counts by the same rule.

An attempt reads as the number `rigger status` prints while it is built, one more than the attempts counted
against the piece before it, the number it had as its meeting began. Two meetings of a piece that read one
number, as the lanes of a group do, are told apart by when each began.

The transcript holds, in the order they were recorded, each turn with its seat, its time and its words whole,
and each request, decision, question and answer the seats are given, with who recorded it or that this is not
recorded. A question that is open says whose it is to answer, the owner's with since when or the
orchestrator's, by all that was recorded by the moment shown, also after the meeting ended; a settled one is
nobody's, and tells its answer where that was given outside the meeting. One handed over to the owner is told where that was recorded, with the reason. An answer of the
owner's is told as his, whether an orchestrator passed on a line he typed or it was recorded under his name.
Between them stand
where the text changed and where the meeting ended. A turn made on an earlier text, or asked for before an end
and recorded after it, says so. A lost session stands as its error, before the turn its seat was asked for
again. A session its call ended, or whose call was killed, was not lost and leaves nothing to draw, and nor
does one lost in a call made before such losses were recorded, of which only that call's terminal said why.
While a meeting is open, a seat whose last request has no result reads as asked for, with no answer yet.

A piece's meeting holds its turns in the same way, a reviewer's and the builder's answer, and two kinds of message
more. A change of the builder's stands where its checks began: its commit, and each gate that ran on it with its
verdict, a red one with what the gate said. The lines it changed are not on record there. The decider reads as
asked until it has ruled, and its ruling, approved or sent back, is among the decisions, in
its words without the line its verdict is read from. What a seat decided or
asked in a turn leads to that turn, and its line among the decisions leads there too. The account its builder
gives is drawn and is no decision.

The decisions stand in a list of their own, to the right of the transcript, under the meetings where the
window is narrower: each decision, request, close and answer that says something, named for what it is, and
each leads to the message that made it. That message names each seat whose last word held the text open when
it was recorded, and leads to those words; it says that they were open then, never that the decision answers
them.

A message one orchestrator sent the others stands in the transcript where its labels name the spec, by its
number or its file, or it answers one that stands there, and it was sent while the meeting was in progress:
from the first turn asked for to the end of the last text a turn had been asked on by then. It says that the
seats were not given it. In a piece's meeting one stands by a label the piece's agents listen to, as a file its
criterion names, and whether they were given it is not said. An agent's message, rigger's own and a word of the
owner's that answers no question are not drawn.

With no meeting named the room opens the one last spoken in and names it in the address, so it does not leave
it when another speaks. `#/room/meeting/<spec>` is the address of a spec's meeting and
`#/room/message/<place>/<spec>` of a message of it; `#/room/piece/<run>/<piece>/<attempt>` is the address of a
piece's, by the attempt's number in the ids of its spawns, and that and a place of a message of it. The room says
that a meeting held before turns were recorded is not listed, nor a piece reviewed by a panel that held no
meeting, and with no meeting it names the command that holds one. Where the archive of a run that has ended
cannot be read, the list stands and the meeting opened says why it cannot be read. It is read only. In a saved
copy it needs the dashboard.

Live, the room asks for itself again 3 seconds after each answer, so what anybody records of a meeting appears
with no reload, and the meeting shown stays the one shown. A reader whose last message is in sight is kept at
the last; one further up is not moved and is told that more was said below. An addressed message is gone to
when its address is opened, never as the room is read again. A read that fails leaves what was drawn and says
since when and why, and the next that succeeds shows all that was recorded meanwhile. With the slider back at a
moment the room shows what was recorded by then and nothing later: the meetings begun by then, how each stood,
its messages and its decisions.

The reviews of a piece by a panel that holds no meeting have no view: the board of findings, stances and
rulings that spec 96 describes is not built.

**The review record's shape.** So that the thread is a join and not a text search, the review
personas record in the shapes such a board would read: a lens records one `ReviewFinding` per
finding with `about` the code location; the adversary records one `ReviewFinding` per stance
with `about` the finding id it weighs, `by` the adversary, and a summary that begins `UPHOLD`
or `REFUTE`; the adjudicator records its ruling as one `DecisionMade` whose id is
`adj-<unit>-r<N>-verdict-<approve|reject>` with the cause as its first clause. These are
persona rules (definition content), verified by a definition test. Rounds are derived, not
recorded: a spawn id's attempt number (`u90c2/lens:sdet#1` is round 2) keys findings, stances
and verdicts to their round.

#### 6.4 Knowledge

The three lenses of the knowledge-graph inspector, unchanged in their taxonomy: Code (the
labelled map of spec 84: districts named by purpose, semantic zoom, always-labelled
entities, typed directed edges, the explore rail, the card with Called by / Calls / File /
Proof / Concepts / Memory chips), Files, Concepts. The console adds exactly one thing: the
**run-activity overlay**, which at the scrubber's position lights every entity inside an
in-flight unit's blast radius (`BlastRadiusComputed` precise and safe file lists, plus
`FileTouched` since the unit started, plus the files the unit's transcript edits) with the
amber ring the legend names, and pulses the files a building unit is editing. The Memory chips
open the record they stand for. The map engine runs in
the core; the page draws.

The tab draws the code as groups today, read by code until the owner chooses files or concepts: a
table of the groups, each with its name and how many parts it holds, and a table of the pairs of
groups with a link between them, each with how many links there are, of any kind. A name the code
uses that no definition of its own answers to is not a part, nor is a citation in a document that the
graph holds nothing for, such as a line of a file, though its links count; the definitions a reading
puts in no group are counted apart. A group opens on its parts, the most linked first, and a part's name leads
to its address, `#/map/<id>`; the way back from there finds the reading and the group as they were
left. The tab says how many tests are left out, and with the tests shown each group says how many it
has beside its parts. A list longer than a hundred says how many of how many it shows. The code is
as it is today wherever the time slider stands. Where the graph is not built or cannot be read the
tab says why, and where the worktree cannot be compared with it, that the code is withheld.

Above the groups the tab leads to the project's memory, at `#/map/memory`: the decisions, lessons and
findings that `rigger peers` marks LIVE in the folder the dashboard was started in, newest first, each
with its kind, its id, its summary, when it was recorded in the reader's own zone, and its run, or that
it was recorded outside a run or that its run is not recorded. The historical records are shown beside
them when they are asked for, each with the reason `rigger peers` gives. The list narrows by kind, by
run (a run, recorded outside a run, or run not recorded) and by part of the code (a path keeps the
records that name it or a place inside it; about no particular part keeps those that name none), and
says how many records fit of how many it would show unnarrowed. It shows a hundred and gives more when
asked, saying how many of how many. The address holds the choices, so a link or a reload shows the same
list: after `#/map/memory`, `historical`; `decision`, `lesson` or `finding`; `run/<id>`, the id escaped
whole, `outside-a-run` or `run-not-recorded`; and last `no-part` or `part/<path>`. A record made while
the list is shown appears by itself: at once where the stream tells the page of it, and within about ten
seconds where it does not, as for one made outside this folder's run.

Every address under `#/map/memory` is the memory's, whatever id a part has, and an id leads to
`#/map/memory/record/<id>`, the record's own. It is the memory as it is today wherever the time slider
stands. With no record it says that nothing is learned yet, with none in force how many are historical,
with none that fits that none does, and it says why where it could not be read. Of this section the tab
draws those groups, that memory and those words alone today.

A saved copy of the project's understanding draws the tab from what the file holds: the groups by code
with tests left out, the memory in force or with its historical records, and each record's page. In the
place of what it cannot answer it says that another reading, the tests, opening a group and narrowing
the memory each need the dashboard. The address of a narrowed list shows the records in force. A part,
a run, a record or a moment the file does not hold is named as not in the copy, and in the place of the
first three stands only the way back. A place that was gone reads as not in the code when the copy was
saved.

#### 6.5 Plan

The tab draws the run's pieces as a graph, with the gates table under it, at the moment the slider
shows and in the workflow the Theater reads the run in (6.1). The core answers all of it; the page
draws the answer and works out nothing.

Each piece is one box that names it, with an arrow from each piece to those that need it; the plan,
the closing stage and any other single stage have none. A box stands in the column the longest chain
of needed pieces before it gives, by id within the column, and a wide graph scrolls in a box of its
own. Under its id a box shows its state's short tag, which colours it, `ready to build` or
`waits for <ids>` where the rail's Next says that of a piece that has not started, how many of its
attempts a review rejected and, once landed, its commit; its name and the words under the pointer
hold all of it whole. The longest chain still to land, by needs and counted in pieces, has its
arrows in the accent colour, and a line over the graph names its pieces and their number, or says
that every piece has landed, that none is still to land, or that pieces still to land need one
another in a circle. A piece that ended with its work unmerged is not still to land; an escalated
one is.

The gates table has a row for each piece and a column for each gate the stage of the pieces
declares, then each other gate that a proposal of a piece names or that a piece has a run of. A cell
says how the latest run of that gate for that piece ended, passed or failed, with its attempt where
that is earlier than the one the piece is at, and that it ran on the merged tree where it did. A
skip, a settle record and a gate an agent asked for are no run. With no run a cell says
`at the run's end`, `not run` (by this run's record) or `not declared`. Where the run's own workflow
was not recorded the columns are those others alone, and the tab says so over the table.

With no run, or before it started, the tab says so; with no piece, that no plan is recorded yet or
that the plan holds none; and it says when the plan is still being made or was not recorded. Where no
workflow is on record and the project's cannot be read, it says why, and that no closing stage is
told apart from the pieces: that stage then has a box and a row as a piece does.

The rest of this section is not built: the instruments (units landed, ETA to done, rounds and
rejects, elapsed, tokens, mean landed-unit duration) and token burn per unit as sparklines. Nor
does the table show a gate as running, its round or time, how often each check ran and failed, or a
row for the check-in or the gates at the run's end. Tokens are the recorded usage of each unit's
spawns, cumulative over the turns' times. ETA is remaining units times the mean landed-unit duration
less the time each in-flight unit has already spent, recomputed at every position; the mean is
this run's when a unit has landed, this project's across its earlier runs before that, and the
fleet's across the machine's projects before that - and the instrument names which of the
three it used.

#### 6.6 Briefing

One page for a person who was away: a run's brief, of its newest record whatever moment the time
scrubber shows. On an opened run it stands between what the run is headed by and its account; with no
run opened it is the brief of the clone's current run, above the two lists, and the page says there when
no run is recorded or why the run could not be read. In order it holds:

- a headline: the name of the spec the run started from and the moment of its newest record, in the
  reader's own zone, and, where the Release block below holds a hand-over, that the run is ready to hand
  over;
- a line of figures: the run's short id, how long it took less its holds, how many agents it asked for,
  the tokens they spent and how many of its pieces landed of those it planned. The tokens are the sum of
  what the latest result of each agent reports. Where some of those results report none, the line says
  the sum is at least that, and from how many of the agents that ended; where none does, that no tokens
  were recorded;
- a summary: each piece with its state and its attempt, or, while the plan is being made, each step that
  makes it, and how many agents are at work by the record. Under it stands the closing account, with who
  checked or refused it, or that none was told, written or can be told of;
- Landed: one line for each piece that landed, with the first sentence of its account, or, of a piece with
  none, of its criterion, said to be what was asked; when it landed; the first 7 characters of its commit;
  how many rejects came before; and that something was not done where its account says so;
- Rejects and why: one line for each attempt a review rejected, of a piece, the plan or any other step, in
  the order recorded, with the first sentence of why, the first finding the review required or else its own
  words, and how many findings more there were. What rigger refused itself, such as a record or a plan's
  commit, and what failed for any other cause stand in the run's story, and a landed piece's count of
  rejects is of these lines;
- Decisions taken: each decision of the planner, in a re-plan too, and of the operator, in the order
  recorded, with which of the two made it, its words whole and what replaced it. Those of the plan's critics,
  of a piece's builder, test author and reviewers and of rigger itself stand in the run's feed;
- What happens next: what the console's rail lists under Next, drawn by the same function, with the run's
  state ahead of it where one holds: done, held and by whom, stopped on a defect of its spec, or, of a run
  not known to be done, that it is no clone's current one, so nothing moves it;
- Release, of the clone's current run alone: the commands and the caution of the "ready to merge"
  matter the stream holds, else the lines `rigger status` prints of its hand-over, as they are; with
  neither, no block, and where the run's state cannot be read and no matter stands, why;
- each piece's account, landed or not, whole in its writer's words, with what it left undone, and how many
  accounts could not be read;
- a footer that says the page is made from the run's records.

A block with nothing to show is left out, but What happens next always stands. The brief is asked for by
itself and again as any record arrives, that of the clone's current run as an agent's launch opens or
closes too. Where it cannot be read it says why in its place, and a part some
of whose records could not be read says how many, while the rest of the page goes on. It says when the
run's workflow or its plan is not on record. Beside an earlier run, or one a reset moved records of
while its clone was gone, whose episode archive is missing or could not be read it says so and tells
neither where a piece stood, how many agents were asked for, how many pieces landed of those planned nor
how long it took; the records the rest is told from are never moved there. A saved copy of the project's understanding holds no brief, and a saved copy of a run no
Release block.

The tab lists the project's runs, latest first: what each set out to do (the spec it started
from, else its criteria with the spec said to be not recorded), when it started in the reader's
own zone, and how many pieces landed of how many were planned, counted as the statusline counts
them. A run whose plan is not in the log reads it from the episode archive; a plan that no record
holds is said to be not recorded, and one in an archive that cannot be read is said to be
unreadable. The list follows the live run and is as of today wherever the time scrubber stands,
which the tab then says. In the list's place it says that there are no runs yet, or why they
could not be read.

Above the runs the tab lists what is still owed across them, oldest first: what is owed, by whom,
why, what closes it, how long it has been open, and whether it is overdue. They are the
obligations `rigger owed` prints, judged by the same fold. Beside the list stands the line that
command ends with, as of when it was judged, in the reader's own zone: the age past which one is
overdue, or that no bound is declared or why it could not be read, and nothing is then marked.
The list follows each decision as it is recorded. In its place it says that nothing is owed; or,
with no obligation open and a question about a spec open, that no obligation is open, how many
questions are and that `rigger owed` lists them; or why what is owed could not be read.

An address that names a run by its id (`#/brief/<run id>`) opens that run in the place of the two
lists, with a link back to them: what it set out to do, when it started and its count, as its row
of the list reads them. It follows the record as the lists do and says, as they do, that the time
scrubber does not move it. Any number of runs are live on one record, and an open run is told from
the records it appended, wherever they stand among another's. Beside a run its clone has started
another after, or a reset moved records of while its clone was gone, it says when the episode archive,
where that run's checks, holds and plan are kept, is missing or could not be read. An address that names no
run of the project says so there, as does a run that could not be read, with why.

Under the brief stands the run's short account, from the facts it recorded: what was asked (the
spec it started from, else its criteria), then each piece the heading counts, with where it stood
last and when. A step the run plans in is named as the run's own. It says that the plan is not
recorded or could not be read where that is so, and how many of the run's records could not be read.
It is asked for by itself, so it shows or says why it cannot be read whatever the heading does.

Below the account an open run tells its story, in order and in words, each line with its time in the
reader's own zone: the plan and each later change of its pieces; a piece starting, landing, each
failed attempt of it, its being handed to a person, waiting for an answer, resumed and going on; a
check that failed; a review that rejected; a hold, with who and the reason given or that none was;
and a release, with who. It says so beside the story when the plan is not recorded and how many
records could not be read, and in its place why it could not be read.

#### 6.7 Fleet

One board for every registered instance on the machine: a strip of totals (projects, live
runs, agents working, needs-you count, tokens today), a card per project (spec, run, a unit
progress bar coloured by status, landed / agents / ETA / tokens, the five health signals, a
spawn-rate sparkline, and `Open console`), the needs-you inbox across projects, and a timeline
of today's runs as bars against the clock with a "now" line. A project's card is the same fold
rendered small: the singleton folds each registered instance's store through the same core
(it runs the core natively for this), so a number on a card equals the number on that
project's console. Opening a card routes the console to that instance (`?instance=<id>`, the
convention the API already uses), where the full console - every view - renders from that
instance's log. Attention entries from every project reach the inbox and, when the person
has allowed it once, a browser notification, so nobody watches a board to be tapped.

The tab lists those projects today: each with its name, its folder, the store it is read from and
when it was last heard from in the reader's own zone, the dash's own marked as the open project, by
its folder and store and not by its name. It says that a project not heard from in the last fifteen
minutes is not listed. It asks again by itself while it shows. In the list's place it says that no
project has a live rigger, or why the list could not be read. Of this section the tab draws that
list and those words alone today.

#### 6.8 The dock, the health strip and the statusline

**Next**, under Needs you, is a numbered list of what comes next in the run at the moment the slider
is at, in the order of the Theater, the one at hand highlighted: at most one line for each unit (the judge
rules on it, or an agent is at work on it; it goes back to build; its merge is next; it is ready to
build; it waits for units that have not landed; the closing stage runs once every piece lands) and then
one for the gates at the run's end, failed or still to pass. The run is read in the workflow the
Theater reads it in (6.1); only where none is on record and the project's cannot be read does the
list say why, and that no closing stage is then told apart from the pieces. Above them it says when the run is done,
held and by whom, or stopped on a defect of its spec; with no line and no such state it says where each
unit that has not landed is. An agent stopped for silence and launched again is at work while that launch
is open, which the run's own records do not say: at the newest of them every launch the page was sent
counts, and at an earlier one those recorded by then. **Needs you** is the attention list: every `AttentionEntry` the
ledger already computes (escalated, halted, reject recurrence, stalled
frontier), plus each open question about the run's spec, whichever run asked it, that no piece
listed as handed back waits on, plus each open question that is the owner's to answer, whatever spec it
is about, with the pieces of the run that wait on it or that none does, plus release-ready and stale heartbeats; each item carries the
exact command chips (copyable) and, for the two actions the console may perform, a guarded button. When the list
is empty it says so:
"Nothing needs a human right now. Walk away - you will be tapped." **Run** is the Run card, the
rail's last section.

The **Run card** says which run it is and how big it is, at the moment the slider is at. Its rows,
in this order: `spec`, the spec's number where its file name begins with one, else its short name,
with its whole path under the pointer; `base`, the one on the run's start record, never the server's
own; `agents asked for` and `agents at work`, the Briefing's two figures, none at work in a done
run; `decisions`, how many the run took, whoever made them, by the Briefing's rule for what is a
decision, which leaves out messages, receipts and accounts; and `findings`. Under the rows, `Latest
decision <id>` and its time on the 24-hour clock name the newest of them, where there is one, with its
date, that time and the short name of the reader's zone under the pointer.

The **health strip**, at the right end of the tab row, shows five signals as coloured dots and a
pill, in this order:

- `heartbeats <N> of <M>`: M the agents at work, N those of them that no "No sign of life" matter
  names. Red exactly while such a matter stands, else grey with no number while the run is held,
  else green. Green says only that no agent at work is reported without a sign of life.
- `frontier <age> ago`: the time since the newest record that says the run moved, by the same list of
  signs the matters go by. Amber exactly while a "Nothing moving" matter stands, else grey with no
  count on a done run, which nothing moves, else green.
- `churn <N> awaiting audit`: the pieces that await a finding audit. Amber at one or more.
- `dash`: grey before the stream first opens. Amber if that opening fails, until the page is loaded
  again. Once a stream has opened, green while the page is being updated and amber once it has
  stopped: the stream is not open, or no frame has come by the time a second heartbeat is due, by the
  period the server tells.
- `store`: red with the reason while the latest word of any read of the record is that it failed
  (`/liveness`, the stream's read of the run or the page's opening read); else grey before the
  stream first opens, while the page is not being updated, or, with the reason, where `/liveness`
  could not be asked; else green.
- `budget <tokens> tok`: the tokens the run's ended agents reported, as the sum, as "at least" the sum with
  how many of the ended agents reported, or as no tokens recorded. It has no state, and says under
  the pointer that no cap is set.

Every chip says its state and what its word means under the pointer and to assistive technology.
The card, churn, the pill and the frontier's age are read at the slider's position. At an earlier
one the frontier's age is that of the position's record, in grey, and heartbeats is grey and says
it is not recorded for a past moment; `dash` and `store` tell the present at every position. Grey
means not known or not told for the moment shown, and the chip says which: heartbeats and the frontier
are grey also before the matters arrive; while the page has stopped updating or `store` is red,
heartbeats is grey and the frontier's age stands still. With no run, or before the run started, the card says so in place
of its rows and the chips of the run are grey with no number. Card and strip print figures the core
answers; the page works out only the frontier's age and which agents at work a matter names. A saved
copy shows neither the rail nor the strip.

The **statusline** is one line: unit focus, review round, units landed of the units the run
owes (its recorded DAG's units and every unit it started), health word, step age - produced by the core's `statusline` function. It says done only once every owed unit
has landed. `rigger status --line` prints
the same line, and `rigger setup` registers that command as the editor's status line, so the
line the editor shows under the conversation and the line the console shows are one text, but for
one word: while a matter of the run is the reader's, the console's health word says that a person is
needed, and the command, which reads the record alone, does not count a matter. At its right end the console's
says which moment it is of: `live`, `replay` with the time at the slider's position in the reader's zone, which it
names, or `stopped updating`.

The page's **header** names the run that line describes: its id as `rigger status` prints it and
the spec it was started from, or "spec not recorded". A spec recorded by its whole path is told by
its place in the project or, outside it, by its file's name, so no path on this machine stands there.
It says that no run is recorded only where a read answered so and the page is still updating;
otherwise it says that the run could not be read.

#### 6.9 The scrubber, replay and the palette

The scrubber's range is the run's console events; its marks are verdicts (red reject, green
approve), integrations (accent, taller) and the plan critique (violet approve, red reject), each saying its piece, its time and, of a verdict, its round under the
pointer and, with the slider at its event, in the readout's full words and to assistive technology; its ticks
are wall-clock hours, each labelled with its time in the reader's zone where the label does not overlap the one
before it. Dragging scrubs; the play button replays from the cursor at five events
per second, its sign a pause while it does; space toggles play, but on a focused button, which it presses; the arrow keys step one
event, on the focused slider too, where `Home` goes to the first event and `End` to live; `LIVE` shows at the head with the head time and position, and a replay position shows its own time and how far before
live it is, each time in the reader's zone, which it names; where no time is recorded, `LIVE` or `replay` stands with the position alone. A dot pulses before `LIVE`, standing still under
`prefers-reduced-motion`; at the head of a page that stopped updating that stands in the place of `LIVE`. The URL
carries the view, the selection and the position (`#/agents/u90c2/implementer#0?at=3146150`), so a moment
is shareable; a part of the code opens at `#/map/` and its id. The command palette
(`Ctrl/Cmd-K`) jumps to a view or an agent, to live, or to a
replay from the start; the digits 0-7 switch views.

After the commands that match, the palette lists the parts of the code the typed words name, under
each word in the order `rigger graph --lookup` lists them, each with its kind and where it is defined;
choosing one goes to its address in the Knowledge view, at the moment the slider shows. Enter still
runs the first command that matches, and with none the first part. The parts are those of the code as
it stands today whatever moment the slider shows, and the palette says so while it is back. A list cut
short says how many of how many, and a word nothing fits says so, with the nearest names.

The palette's last two commands save the run the Briefing has open, and the project's understanding,
each as one file. Choosing one asks the dash for that file and tells the owner how large it is, what it
holds, that nobody has checked it for secrets, and that the words of every record are in it as
recorded, paths on this machine included. Accepting hands over that same file, named for the run, or
for the project by its folder's name, and the day; cancelling, by its button or `Escape`, hands over
nothing, and so does opening another run while a run's file is asked about. Saving a run needs one
open and says so with none; the understanding is saved with or without. In a saved copy the palette
says that saving needs the dashboard, and a run's copy offers to save the run alone.

#### 6.10 Messages

Its tab stands after the Conference room's.

```
   200 of 450 messages are shown: 250 are older and 0 newer.
                               ( Show more of the 250 older )
   docs         orchestrator    tag:dash   14:02
                May I take dash.rs for the next hour?
                Asks. Answered by message-41c...
   implementer  agent of run 0f85a1f5, working on u90c2   file:src/cli/dashboard.rs   14:03
                The provider there has a new name.
 > 3 messages of rigger's own
   engine       orchestrator    14:05
                Yes, until the landing.
                In reply to message-7b0...
                Said in the meeting on specs/236-the-conference-room-....md
   the owner    typed 14:04, passed on by the orchestrator docs   14:06
                Show my own word too.
```

Every message on the project's record, in whichever clone it was sent, in the order recorded and the newest
last, each one row: who sent it, its labels, when, and its words whole. An orchestrator's says its name; an
agent's its role, its run and its piece, or that it works on none; rigger's own that it is; and the owner's
word that it is his, when he typed it and which orchestrator passed it on. Rigger's own that follow one
another are one row, which says how many they are and opens to each.

An ask leads to the message that answered it or by which its asker withdrew it, names the decision that
closed it where that is no message, and otherwise says that it has no answer yet: the first record that
closed it counts, as for `rigger owed`. An answer leads to its ask. A message that stands in the meeting on a
spec leads to its place in the Conference room, in each meeting it stands in.

Every question asked and each answer to one is a row among them. A question that is open says so, and whose it
is to answer, the owner's with since when or the orchestrator's; it leads to its answers, the one that stands
first, and to each record that handed it over to the owner. Such a record is a row of its own, which says that it
hands the question over and why, and leads to it. A word of the owner's that answers a question is one row, drawn
as his word is, which says that it is an answer and leads to its question, and to the meeting that answer is told
in.

`#/messages/<id>` is a message's address and opens the view with the reader on it, a fold it stands in
opened; where no message on record has that id, the view says so and names it. With none named the reader is
at the newest. The view draws a page of at most 200 messages; while the record holds more it says how many of
how many it shows, how many are older and how many newer, and a page more of either is drawn at that end when
asked for. With no message on record it says so and names the command that sends one.

Live, the view asks again 3 seconds after each answer for what came after the last message it shows. While it
shows the newest, what is said next appears with no reload, all of it where that is more than a page: a reader
whose last message is in sight is kept at the last, and one further up is not moved and is told that more was
said below. Opened at an older message's address it appends nothing and leaves the reader there, while its count
of the newer follows the record; once the reader has gone on to the newest it is live as above. An ask it shows
changes its row when it is closed, also where no message was recorded. Rigger's own join the row of those before
them, which stays open or closed as it stood, and one that stood alone in sight stays in sight. A read that
fails leaves what is shown and says since when and why, below the last message and not over it for a reader who
is there, and the next that succeeds shows all that was recorded meanwhile.

With the slider back at a moment the view shows what was recorded by then and nothing later, each ask as it
stood: the newest page of then where it showed the newest, and otherwise the page of its address. What lands
meanwhile changes nothing shown. An address whose message was not recorded by that moment says so, over what had
been said by then. It is read only. In a saved copy it needs the dashboard.

### 7. Guarded actions

The console is a reader that may perform two writes, both of which the CLI performs today
with the same library calls, both recorded on the log by the same code path:

- **Resume a unit** - `POST /api/actions/resume-unit` with the unit and an attempt count,
  equal to `rigger resume-unit <unit> --attempts N`; the log gains `UnitResumed` with
  `by: console`.
- **Record a ruling** - `POST /api/actions/ruling` with id, summary, governs and supersedes,
  equal to `rigger emit DecisionMade`; the log gains the `DecisionMade`.

Each action is bound to the loopback address, carries a per-serve token the page received in
its snapshot (a cross-site page cannot forge it), shows the exact command it is about to
perform in a confirmation, and reports the position of the event it wrote; the stream then
shows the effect like any other event. Every other item in the needs-you list is a copyable
command, never a button: the console does not push branches, open pull requests, start or
stop runs, or touch a process (there is no stop-agent action anywhere, by the no-OS-kills
rule). Launching runs belongs to the world authority described in its own addendum.

### 8. Look and feel

The mock's tokens are the console's tokens, verbatim, in both themes:

```
   ground     --bg #F2F5F7      surface #FFFFFF   surface2 #E9EEF2   line #D3DCE3 / #BFCAD3
   ink        --ink #17232C     ink2 #4A5A66      muted #7C8B97      faint #A9B6C0
   accent     --accent #B86F2E  (copper)          accent-soft rgba(184,111,46,.14)
   status     good #2E8B57  warn #B7791F  crit #C7423B  review #6D5DD3  stale #9AA7B1
   terminal   term-bg #0F171E   term-ink #D6E0E8
   dark       bg #0C141B  surface #131D26  ink #E4ECF1  accent #D08A48  (the mock's dark set)
```

Three faces: Sora for the interface (tabs, labels, headings), Source Sans 3 for reading text,
JetBrains Mono for identifiers, times and terminals, with `tabular-nums` wherever digits
align. The faces are embedded in the binary as Latin-subset woff2 files (all three are
published under the SIL Open Font License, whose text ships beside them) and served from
`/console/fonts/`, so the page loads nothing from the network; the fallback stacks are the
mock's. Themes follow the system, with a toggle that persists in the browser; the dark theme
is designed, not inverted. Motion is limited to the heartbeat pulse, the dot before `LIVE`, the card hover lift and the
scrubber fill, and all of it stops under `prefers-reduced-motion`. Every interactive element
has a visible focus ring in the accent colour.

### 9. The dashboard charter, amended

The dashboard's charter was: no external assets, inline JavaScript in the served page, zero
new dependencies, read-only over existing projections. For the console it becomes:

- **No external assets** - unchanged; the page, its script, the core module and the fonts are
  all served from the binary.
- **Served from the binary** replaces "inline JavaScript": the page may load its own script,
  the core module and font files from the same origin, never from anywhere else.
- **One new crate dependency** replaces "zero": a compression library written in Rust alone
  (`miniz_oxide`), which the dash compresses what a saved copy holds with. Still no binding
  generator, no framework, no chart library, and no script library in the page. A build *target*
  (`wasm32-unknown-unknown`) is added; it is an operator and CI install, never a crate.
- **Reads projections; writes only through the guarded action set** replaces "read-only": the
  two actions in section 7, each a CLI-equivalent library call recorded on the log. Transcript
  ingestion writes the progress store, as `rigger progress` already does.

### 10. Constraints walk

- **Empty store, no run** - every view shows its empty sentence ("no run recorded; start one
  with `rigger run <spec>`"), the scrubber is disabled, the chips of the run in the health
  strip are grey and say so, beside `dash` and `store`.
- **A spawn whose session file is not found** - the ingester records that the source found no
  session for the id and where it looked; the transcript shows the prompt, progress lines,
  gates and result, with that record as its first turn, and the needs-you list carries the
  item (a missing session is a harness fault to fix, not a quiet absence).
- **A session file still being written** - turns are appended as they land; a partial last
  line is skipped until complete; ingestion is idempotent by turn index.
- **A run recorded before this design** - spawns without usage show the usage of the turns
  the ingester can still find at step time; earlier spawns with no session on disk carry the
  not-found record above.
- **The graph payload is large** - it is fetched once per index stamp, cached in the page, and
  the map draws only what the rank budget admits (spec 84); the core never returns the whole
  entity list to the page.
- **Two tabs, two positions** - each tab's URL carries its own position and selection; the
  server holds no per-viewer state.
- **The stream drops** - reconnect with `since=`, amber `dash` signal meanwhile, no
  fabricated events; a snapshot re-fetch reconciles if the gap exceeds the server's retained
  window.
- **An instance goes away** - its Fleet card shows its last fold with an "unreachable since"
  badge; opening it says why.
- **The singleton restarts** - the page reloads its snapshot; the position it was showing is
  in its URL, so a replay survives the restart; the tailer resumes from the recorded turn
  counts.
- **A store anomaly** - a projection error is surfaced as a critical `store` signal with the
  error text, never swallowed into an empty view.
- **The core fails to load** - the page shows one sentence naming the module and the build
  step; it never falls back to a JavaScript fold (there is none to fall back to).

## Delivery

Seven specs and one amendment. Spec 84 (the labelled map) is amended to build its layout,
ranking and label placement in the core rather than in page script, so it lands on the core
once and moves into the Knowledge tab unchanged; it therefore follows spec 93.

| Spec | Scope |
|------|-------|
| 93 | The console core compiles to WebAssembly: the `store`/`core` feature split of the library, the `crates/rigger-console-wasm` member, the build-time embedding, the three-function ABI, the fold exports proven equal to `rigger status`, the graph query exports |
| 84 (amended) | The labelled map, built on the core: districts, semantic zoom, label placement and hit testing as core functions returning draw lists; the page draws |
| 94 | The console shell and the live data plane: the served page (shell, tabs, dock frame, health strip, statusline, scrubber, palette, theme, embedded fonts), the snapshot and stream endpoints, the position-addressed fold in the page, replay and the shareable URL, the statusline command and its editor registration |
| 99 | The agent's session is in the log: transcript sources, the turn records and usage in the progress store, the live tailer, ingestion at result and step time, usage on `SpawnResult`, `StepTaken` recorded by every step |
| 95 | Theater, Agents and the dock: lanes and phase cells, agent cards with transcript-derived activity, the drive lane, the transcript view with prompt, turns, gate evidence, diff and result, Next and Needs-you and Run |
| 96 | The review of a piece by a panel that holds no meeting, which has no view yet, and Plan: the review record's shape, the findings board with adversary threads and verdict cards, the code pane, governing decisions, the finding audit; the graph of the pieces with their needs, state and longest chain still to land, and the gates table (built, by spec 326); the instruments with provenance-named ETA and token burn (not built) |
| 97 | Briefing, Fleet and attention: the generated brief, the fleet board over the registry with per-instance folds, the cross-project inbox, notifications, the guarded action set |
| 98 | The Knowledge tab absorbs the inspector: the three lenses in the console with the run-activity overlay and the Memory hand-off. The old dashboard page went with spec 307, and `rigger dash` serves the console |

Operator prerequisites, named in spec 93: `rustup target add wasm32-unknown-unknown`; CI
installs the same target at workflow level.

## Invariants

1. **One fold.** The console's state is computed by the library's own projection code
   running in the page; no view derives a number from another view or from the DOM.
2. **Position-addressed.** Every view is a function of (events up to N, progress and
   transcript turns up to the time of N, ages); the live head is only the largest N.
3. **The page never computes what the core can.** JavaScript builds markup and draws lists;
   it holds no run model and no graph algorithm.
4. **Reads projections, writes through the guarded set only.** Two actions, each a CLI
   equivalent recorded on the log; no process control, no git writes, no run launches.
5. **No external assets.** Page, script, core and fonts come from the binary.
6. **Every visible mark is named.** Legends and labels for every class of mark; no unlabelled
   node on the map (spec 84).
7. **Nothing on the mock is a blank.** Every element the mock shows has a recorded source;
   where the log did not hold one, the design records it (the session transcript, usage,
   steps). An empty state exists only for data that does not exist yet, never for data the
   design chose not to record.
8. **The mock is the contract.** Appearance, layout, interaction and wording follow the
   approved mock; data rules follow this addendum.
