# 322 - A run that stopped or finished is a matter, with who has it and when it becomes the owner's

## Goal

The approved design (`docs/design/console-intent.md`, section 4) says that work that has stopped or
gone quiet, and finished work not merged, is a matter: it says who has it, since when, and when it
becomes the owner's, and only a matter that is the owner's breaks "nothing needs you". Today the
console and `rigger status` show none of four such matters: a gate that failed at the run's end, an
agent at work with no sign of life, a run in which nothing moves, and a finished run not on the
main line. A run whose driver died reads as one that needs nobody.

This spec makes each of the four a matter, shown at once by `rigger status` and by the console's
dock, which needs the owner only once its allowed time has run out.

## What exists today

Line numbers are of main at `8a08e08`.

- The dock is `console::dock` (`crates/rigger-console/src/console/mod.rs:135`): held, escalated,
  spec defect, reject recurrence and question. It is folded from the record alone, in the page's
  WebAssembly core too, so it has no clock, no marker file and no git. `rigger status` prints it
  under `needs you:` (`src/cli/observe.rs:540-551`), and the page draws it in `keepNeeds`
  (`crates/rigger-dash/src/console.html:599-617`), recomputed only when an `event` frame arrives
  (`connectStream`, `:1398-1465`). The dock shows now wherever the slider is
  (`tests/console_needs_you_periphery.rs:176`, `:222`, `:257`). A saved copy has no dock.
- Any dock entry but a hold turns the status word into "needs-you" (`console/mod.rs:217-222`).
  `rigger status --line` folds the record alone on purpose, so that an editor polling it stays
  cheap (`src/cli/observe.rs:354-366`).
- A gate failed at the run's end: `RunState::deferred_gate_failed`
  (`crates/rigger-domain/src/ledger.rs:1271`), from `DeferredGateFailed` and the deferred
  `GateVerdict`s. Nothing lists it under needs you.
- An agent's liveness marker is touched when it is launched and at each line its session prints
  (`crates/rigger-driver/src/liveness.rs:181-193`), so its age is how long the agent has been
  quiet, and a healthy agent can be quiet for minutes. `rigger status` reads the ages with the
  run's holds taken out (`src/cli/observe.rs:385-393`) and the dash's provider reads them on wall
  clock, in whole seconds (`DashInputs`, `crates/rigger-dash/src/dash.rs:990`;
  `src/cli/dashboard.rs:1129-1147`); the marker's own time is private (`liveness.rs:231`). The
  agents at work are those `progress::consolidate` (`crates/rigger-domain/src/progress.rs:706`)
  answers, every request with no result.
- A driver's sign of life is its supervisor's beat, a progress event written every 30 s for as
  long as `rigger run` drives, by a thread of its own (`src/cli/run.rs:950-979`). Both
  `rigger status` and the dash's provider read the beats. `liveness::unwatched` says that the
  latest beat is older than `SUPERVISED_BEAT_GAP` (90 s, `liveness.rs:412`).
- Nothing says that a run has stopped moving. `rigger watch` has a dead-driver signal
  (`crates/rigger-domain/src/watch.rs:640-680`) from a free step lock, a quiet hour
  (`DEAD_DRIVER_QUIET_BOUND`, `:137`) and heartbeats stale for 30 minutes
  (`DEAD_DRIVER_HEARTBEAT_BOUND`, `:156`). Asking whether a driver holds the step lock takes the
  lock for a moment (`driver_at_work`, `src/cli/relaunch.rs:1009-1013`), and a `rigger run` that
  starts in that moment is refused. Plain `rigger status` from the main checkout relaunches a
  dead driver whose record is left in the step lock's file, and prints nothing where the file
  holds none (`revive`, `relaunch.rs:853-862`). `what_sets_going` (`relaunch.rs:730-746`) answers
  the sentence that names the command which sets a stopped run going.
- A finished run not on the main line: `RunState::release_ready` (`ledger.rs:1342`) answers
  `ReleaseReady` with its `pr_command`, given the run branch and `to_land`, which read git. What
  git cannot tell is taken there as not landed (`src/cli/merged.rs:107-111`),
  and `Shown` (`crates/rigger-domain/src/run/landing.rs:71`) holds what git shows with the time
  the base was last brought up to date.
  `rigger status` prints it (`ReleaseReady::lines`, `ledger.rs:660`) and `/api/state` carries it
  (`dash.rs:2239`, wired at `src/cli/dashboard.rs:297-320`); the console page draws none of it.
  No code says that the work may have been merged in altered form.
- No number of rigger's is an allowed time, and a project can set neither watch bound. `Defaults`
  (`crates/rigger-domain/src/config.rs:900`) refuses an unknown key. `cmd_dash` reads two keys of
  the workflow and no more (`src/cli/dashboard.rs:114`).
- A project attached from another project's dash is read with no marker at all
  (`dash_attach_inputs`, `src/cli/dashboard.rs:1275-1290`).
- Specs 175, 197 and 192 designed these entries and were never built. This spec replaces the
  parts of them the Notes name.

## Constraints

- Hyphens, never em dashes. No new event type, no new crate, no new dependency.
- One function answers the matters, and `rigger status` and the dash both call it. It reads no
  clock, file, lock or git itself: each is an argument, so a test gives it any moment.
- Asking for the matters never stops a run from starting: nothing that answers them takes the
  step lock.
- The page decides nothing: whether a matter is the owner's is in the answer it is sent.
- The page sends nothing. A command is text to copy.
- No test asserts a sentence. A test compares kinds, times and who has it, and compares a
  sentence or a command with the product's own function or constant.
- `console::dock`, the page's fold and `rigger status --line` are unchanged.
- Where rigger already has a number for the same thing it is used, and no second one is made.

## Done when

- [ ] **1. A project sets the two allowed times, and rigger has its own.** `Defaults` gains
  `allowed_time` and `allowed_time_long`, in seconds, each 0 when left out. An `AllowedTimes`
  answers the short and the long time and, of each, whether it is the project's number or
  rigger's own: a key above 0 is the project's, and otherwise the short time is
  `DEAD_DRIVER_HEARTBEAT_BOUND` and the long one `DEAD_DRIVER_QUIET_BOUND`, rigger's own. The two
  keys stand in the workflow reference where `obligation_age_bound` does. A test proves each of
  the four cases of one time (set, left out, set to 0, both set) and that a workflow with the keys
  loads. This criterion OWNS the two keys and `AllowedTimes`; what reads them is criterion 2's,
  NOT this one's. The watch's own use of its two bounds is unchanged.

- [ ] **2. One function answers a run's matters at a moment.** A new module `matters` in
  `crates/rigger-driver`, beside `liveness`, answers the matters of one run from its events, what
  `questions::waiting` answers, as the dock takes it, the moment, the time each marker was last
  touched, the run's supervisor beats, the run's
  `ReleaseReady` with what git shows of its landing (`Shown`) where it has one, the way on, and
  `AllowedTimes`. It takes the run's holds out itself. Each matter has a kind, what it is about,
  `since`, who has it, the moment it becomes the owner's, which allowed
  time that is and whose number, whether it is the owner's at the moment given, and its commands.
  The Notes table says, of each of the four kinds, when it stands, its `since`, who has it, its
  time and its commands, and the function does as that table and the bullets under it say. A run
  has at most one matter of each kind. A test proves, of each kind, that it stands, that it is
  the owner's exactly from its moment, and that it ends:
  - a gate passing or a piece landing ends the failed gate; with a fresh beat it is rigger's;
  - with an agent at work, an aged last beat is no sign of life and a fresh beat is none, however
    old the agent's marker; a result ends it; a request counts for no agent at work once a later
    one replaced it, once its unit failed, landed or escalated after it, or once the plan no
    longer names its unit;
  - with no agent at work, an aged newest sign record is nothing moving; with a fresh beat it is
    rigger's, the owner's at `since` plus the long time, carries no command, and names the piece
    whose checks-start mark is that record, or, every piece settled, the end gates still to pass;
    with an aged last beat it is nobody's yet, the owner's at `since` plus the short time, and
    `since` is the last beat where that is later; a new sign record, a spec defect, a failed gate
    at the run's end, an escalated unit or one handed back for a question ends it, a question
    asked or answered outside the run included; for both stopped kinds a hold's own records and a
    decision recorded at a terminal leave `since` where it was; a run whose every piece is
    settled with no end gate to pass, one piece ended with its work unmerged, and a run paused
    for a person's review, are not nothing moving; a run whose piece failed after its approval
    and waits for the next start, and a run with a `RunStarted` and no piece yet, are;
  - with an old sign record, a gap in the beats and then fresh beats, nothing moving and a
    failed gate are each rigger's, and the owner's exactly at the long time after the first
    beat that followed the gap, a hold that began and ended inside the gap adding nothing;
  - neither stopped kind stands under a hold that holds the run, both stand under a hold a probe
    ends with no driver there, and after a hold released since the last sign the owner's moment
    is later by the time held, each at its exact moment;
  - a run with no `ReleaseReady`, one git cannot tell of, and one whose base was last brought up
    to date before `since` where its hand-over is a pull request, is not ready to merge.
  A run with no event has no matter. This criterion OWNS `matters`, the marker's last-touch time
  made readable, the lane's checks-start constant moved to `ledger`, and the caution's constant;
  printing is criterion 3's and the page criterion 4's, NOT this one's.

- [ ] **3. `rigger status` lists the matters.** Plain `rigger status` and `rigger status --json`
  take the matters of the run they report from criterion 2's function, with the moment, the
  marker times, the beats, the `ReleaseReady` and what git shows (`Landings::shown`, for this
  criterion and criterion 4), the project's `AllowedTimes`,
  and the way on, which one function in `src/cli` answers for this criterion and criterion 4 as
  the Notes say. A matter that is the
  owner's is listed under `needs you:` after the dock's lines, and while one stands the sentence
  that nothing needs a person is not printed. Every other matter is listed in a section of its
  own, which is left out when there is none. Each line says what the matter is, since when, who
  has it, when it becomes the owner's and whose number that is; its
  commands follow it, and the caution where it has one. `--json` stays one array, and each matter
  is appended to it as an object with no `id`, holding its kind, what it is about, `since`, who
  has it, the owner's moment, which time and whose number, whether it is the owner's, its
  commands and its caution. Where `ReleaseReady::lines` is printed today it still is. A test
  runs `rigger status`
  over a run with an agent at work and an aged last beat, once with the last sign younger than
  the time its workflow sets as `allowed_time` and once older, and finds the matter in its own
  section the first time and under `needs you:` the second, each line compared with the function
  that renders it and `--json` carrying the same values. This criterion OWNS the two places in
  `src/cli/observe.rs`, the rendering function and the function that answers the way on;
  `rigger status --line` is NOT changed.

- [ ] **4. The console's dock shows the matters, live.** `serve_console_stream` sends a `matters`
  frame when a page connects and then whenever the answer of criterion 2's function differs from
  the one it last sent, asked no more often than the `liveness` frame is sent. The provider in
  `src/cli/dashboard.rs` gives the stream the marker times, the `ReleaseReady` with what git
  shows, the project's `AllowedTimes` and the way on, as it gives `/api/state` its `to_land`. The
  frame holds the matters of the clone's current run as the values `rigger status --json`
  carries, with the commands and the caution as text, and the dock shows them whichever run is
  open. A stream asked with `?instance=`, another project's, is sent no `matters` frame. The
  page keeps the
  latest frame and draws it in the dock, in `keepNeeds`, in words of its own with times in the
  reader's zone: a matter that is the owner's stands in the needs-you list after the fold's
  entries, and every other matter in a list of its own under it, each with what it is, since
  when, who has it, when it becomes the owner's and whose number that is, and its commands as
  text that can be copied. Each entry drawn carries its kind, `since`, who has it and the owner's
  moment as values a test can read. Until a `matters` frame has been read the page does not say
  that nothing needs the owner: it says that it cannot tell yet, as it does today when it cannot
  tell. After that, "Nothing needs you" stands while the fold has no entry and no matter is the
  owner's, and the page's status word reads as needing a person while one is. The dock shows the
  same matters on every view and wherever the slider is. A frame that cannot be read leaves the
  last one drawn. The passage on matters in `docs/design/console-intent.md` gains one sentence,
  that a gate failed at a run's end is a matter of its run as a piece out of attempts is, and
  `docs/architecture-addendum-mission-control.md` gains the frame in its list of what the stream
  sends. A test in `tests/console_needs_you_periphery.rs` serves a run with an agent at work, an
  aged last beat, a hold released after the last sign and a workflow whose `allowed_time` is not
  rigger's number, and finds the matter on the page with no new record streamed: in its own list
  before its time and in the needs-you list after it, with the `since`, the owner's moment and
  the project's number `rigger status --json` carries. A second case serves a finished run in a
  repository with no remote and finds its ready-to-merge matter, with its command and caution,
  on the page and in `rigger status --json`. The stand-in stream of that file's existing tests
  sends an empty frame. This criterion OWNS the frame, the provider's inputs and
  the page's drawing.

## Notes

**The four matters.** `short` and `long` are criterion 1's times. "At work" means a request
`progress::consolidate` answers, less each of these: one that a later request of the same unit
and role replaced; one made before the latest `UnitFailed`, `UnitIntegrated` or `UnitEscalated`
of its unit; and one of a unit the run's latest plan no longer names. "A driver is there" means
that the run's latest supervisor beat is not `liveness::unwatched` at the moment; a run with no
beat has none. The beats are not given to `liveness::silent_time`, which would take a dead
driver's silence out. "A hold holds the run" means any open hold but one: a hold a probe ends
(`hold_probe::is_probed`) that needs no person does not hold it while no driver is there, since
nobody is probing, and that hold's time is counted. "The driver came back" at the first beat
after the latest gap between beats longer than `SUPERVISED_BEAT_GAP`, or at the first beat of
all. "A run is over" where it has pieces, every one is settled (`accounts::is_settled`) and no
end gate is still to pass: a piece that ended with its work unmerged by design never makes a
run done. `is_settled` already tells such a piece from one that failed after its approval and
waits for the next start, whose run is not over.

| Kind | Stands while | `since` | Who has it | Time | Commands |
|---|---|---|---|---|---|
| a gate failed at the run's end | `RunState::deferred_gate_failed` holds | the earliest record of the failures that stand: a `DeferredGateFailed` or a failing deferred `GateVerdict` after the run's latest `UnitIntegrated` and after the latest pass of its gate | rigger while a driver is there, else nobody yet | long while a driver is there, else short | none; it names each failed gate |
| no sign of life | no driver is there, no hold holds the run, and an agent is at work | the latest sign: the newest of the run's last beat, its newest sign record and the last touch of those agents' markers | nobody yet | short | the way on |
| nothing moving | no hold holds the run, the run is neither done nor over, has no spec defect, no failed gate at its end, no unit escalated, handed back for a question or paused for a person's review, no agent at work, and both its newest sign record and, where no driver is there, its last beat are older than `SUPERVISED_BEAT_GAP` | while a driver is there its newest sign record, else the newer of that and the last beat | rigger while a driver is there, else nobody yet | long while a driver is there, else short | none while a driver is there, else the way on |
| ready to merge | the run has a `ReleaseReady`, git shows it is not on its base (`Shown::NotThere`), and, where its hand-over is a pull request, the base was brought up to date at or after `since` | the newest of its `UnitIntegrated` records and its deferred gates' passes | nobody yet | long | the lines of `pr_command`, with the caution that the work may have been merged in altered form |

- One stopped run is one matter, as the design says. A run whose agents show no sign of life is
  one matter that names them, and nothing moving does not stand where a failed gate, an
  escalated unit or a question already says why the run stopped.
- While a driver is there no sign of life does not stand: a quiet agent is rigger's to stop at
  its own bound, and is under Out. Nothing moving does stand, and rigger has it. It says that
  nothing has been recorded since `since` and that the driver shows signs of life, and never that
  the run is stuck. It names what may be running, from the record: the piece whose checks
  started, where the newest sign record is a checks-start mark (`STATUS_DOOR_CHECKS_START`,
  `STATUS_FIRST_CHECKS_START`, or the lane's own at `conductor.rs:326`, which moves to `ledger`
  beside them), and the run's end gates still to pass (`RunState::gates_to_pass`), where every
  piece is settled (`accounts::is_settled`). An end-of-run gate writes no start mark, so "may be
  running" is all that is said of it.
- rigger has two matters, and only while a driver is there: nothing moving, and a gate failed
  at the run's end, which every start of the run runs again. Of each, the owner's moment is the
  long time after the later of `since` and the moment the driver came back, so the time nobody
  drove the run never counts against a driver that has just returned. Every other matter is
  nobody's yet: rigger merges nothing, and a run with no driver is relaunched by a person's
  `rigger status`.
- A run paused for a person's review is not nothing moving: its driver ends on purpose, and a
  start only pauses it again. It shows no matter until the manual review entry, which has a row
  of its own, is built.
- A sign record is one a driver leaves as it moves a run: `RunStarted`, `UnitStarted`,
  `UnitStatus`, `SpawnRequested`, `SpawnResult`, `GateVerdict`, `UnitFailed`, `UnitIntegrated`
  or `UnitEscalated`. No other record moves a stopped kind's `since`: not a hold or its release,
  and not a decision made at a terminal.
- The way on of a stopped kind with no driver there is `rigger status` where the step lock's
  file holds a driver's record, which plain `rigger status` from the main checkout relaunches,
  and otherwise the sentence `what_sets_going` answers. One function in `src/cli` answers it,
  reading the file and taking no lock, and gives it to criterion 2's function as an argument.
  No second builder of a resume command is written.
- The matters are of the clone's current run, the one `rigger status` reports. A replaced run is
  not a matter, and a run that is done has none but ready to merge.
- The moment a matter becomes the owner's is `since` plus its time, but for rigger's two as the
  bullet on them says. For the two stopped kinds the time under the run's holds is added, from
  the moment the time runs from and no earlier, so held time never counts against the owner's
  time and a hold that ended before the driver came back adds nothing.
  Nothing restarts the time but the matter ending, and a matter whose time ran out before anyone
  looked is the owner's at once.
- Finished work that git cannot tell of, or whose base has not been brought up to date since it
  finished, is not a matter of its run, as the design says of work that reads "cannot tell yet".
  So in a project with a remote, finished work is a matter once somebody has brought the base up
  to date since it finished; `rigger status` prints its hand-over meanwhile, as today.
- The design runs the time of finished work from when it could first be told that it is not on
  the main line. rigger keeps only the latest time the base was brought up to date, so the time
  runs from when the work finished, and the matter can be the owner's when it first appears.

**Landing order.** 1, then 2, then 3, then 4, which needs 3's function for the way on. On a tree
without 4, criterion 3's matters appear in `rigger status` and not on the page; the tests that
compare the page's needs-you list with `rigger status` (`tests/console_needs_you_periphery.rs`)
seed no run older than the short time, so they hold. Criterion 4's test is the one that compares
the two over a matter.

**What this replaces of specs 175, 197 and 192, and what it leaves with them.**

- 175: replaced are its deferred gate, heartbeat, idle and release-ready entries and the resume
  command (lines 84-99, 115-117, 121-131, 223-231). Left with 175: Next (G7), the Run section
  (G8), buttons and remedies (G3, G5), and the manual review entry and the tone colours, which
  have no row.
- 197: replaced are the idle entry, the rule for which agents are at work and the rule that a
  run held by an outage whose driver died is open. Left with it: `RunHeld.probed`, which has a
  row of its own.
- 192: replaced are the `since` rows of these four kinds (lines 94, 97-99). Left with 192: the
  frame across projects and the inbox (G25, cards G24) and notifications (G27).

## Out

- The orchestrator as the one who has a matter: taking it with what it waits for and by when,
  renewing it and handing it over. rigger makes no such record today; it has a row of its own on
  the plan, and until it is built a matter reads rigger or nobody yet.
- The one matter for a main line nobody brought up to date, and bringing it up to date. It has a
  row of its own on the plan.
- The matters of a project attached from another project's dash. Its markers and its workflow
  are not read there, and the page does not ask for its stream.
- Telling a driver that hangs while its beat goes on from a long gate. rigger records nothing
  that tells them apart: both read as nothing moving that rigger has, with no command.
- "Not now", "I don't want this" and "this is already merged". They need records the page sends.
- A quiet agent whose driver is there. rigger stops a silent session at its own bound, where it
  has one; it has a row of its own, and until it is built a hung agent with no bound is no
  matter.
- The count "from before this was recorded". Nothing on record marks a run as from before, so a
  matter of a run that was over before this lands is listed like any other.
- A quota that will return, with when. No return time is recorded.
- Matters across projects.
- Buttons that act. A command is text to copy.
- `rigger status --line`. It folds the record alone so that polling it stays cheap, and so it
  does not count a matter.
- The watch's own bounds. A project's allowed time does not move them.
- The Agents view's list of agents at work, which keeps a replaced request.
