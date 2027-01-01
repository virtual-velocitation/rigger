# 239: The Conference room shows a piece's meeting

## Goal

The Conference room lists the meetings in which a run's pieces are reviewed beside those on specs, and
shows one the same way: who said what and when, live, with everything before it above, and the
decisions beside it, each leading to the message that made it.

Since spec 234 a piece's reviewers and its builder talk its review through, and the room shows none of
it. What they said can be read only by hand, from the run's records.

It serves "What happened?" in `docs/design/console-intent.md`: the reviews of a piece and their
arguments, the ruling, and the checks it went through.

## What exists today

- A spec's meeting is read by `MeetingRecord` and shown as `MeetingShown`, a list of `Entry`
  (`crates/rigger-domain/src/review.rs:959`, `:2035`, `:1470`). `RoomView` answers it
  (`crates/rigger-dash/src/dash.rs:1830`) and `crates/rigger-dash/src/console/room.html` draws it. All
  of them name a meeting by its spec alone.
- A piece's meeting is one attempt of one piece of one run. `PieceRoom::meeting` (`review.rs:1306`)
  reads a `PieceMeeting` from the run's records, for the conductor. Each turn is a `SpawnRequested`
  and a `SpawnResult` under the id `<piece>/<role>#<attempt>~turn<n>` (`spawn_turn_id`). Both kinds
  of meeting hold their turns as `Turns` and go by one rule of who owes one (`OnText`, `:605`), and
  nothing gives a piece's as entries. `Turn::kind` reads `For the decider:` as a remark: `kind_by`
  (`:434`) reads it right.
- A result recorded ahead of its request is told two ways. `turns_in` (`:495`) says its words at the
  request. `without_words` (`:1890`) passes it over, so an open meeting shows those words and, beside
  them, the seat as asked with no answer, and a session lost so is not shown.
- The run's record also holds the builder's change, as a `UnitStatus` `checks-start` that names the
  attempt and the commit, each gate's `GateVerdict` on it, `review-round-start` once every gate is
  green, the decider's request and result (`<piece>/adjudicator#<attempt>`), and the end: a `reviewed`
  that says who settled it (`settlers`), a lane's `meeting-settled`, or a `UnitFailed` with its cause.
- A lane can end with nobody ruling: its builder's last change left gates red with no ask left, or git
  refused the change. Its one end is the `UnitStatus` `speculation-unjudged`, which names the attempt
  and no cause, and `ends_review` (`questions.rs:687`) reads it as the end of that lane's review. Where
  no lane of a group won, its one `UnitFailed` names the last lane.
- `project` (`crates/rigger-domain/src/metrics.rs:734`) reads how a meeting ended, for `rigger
  stats`. It gives a settlement to the piece's latest meeting (`:869`), so of two lanes that both
  settled it counts one. The mark's replay key names its attempt.
- A decision carries the spawn its session was started as (`META_SPAWN`): in a session kept open, that
  is the first turn the session had, whichever turn the decision was made in.
- `Meetings` (`review.rs:2105`) keeps what it reads (`Kept`, `eventstore.rs:1505`): an asking reads
  what was recorded since the last one. `Kept` is for types no reset removes. `rigger reset --runs`
  moves an ended run's `SpawnRequested` and `GateVerdict` to the archive (`EPISODIC_TYPES`,
  `retention.rs:108`) and no `SpawnResult`, `UnitStatus`, `UnitFailed` or `DecisionMade`.
- On this project's record of 29 Dec 2026 the runs had 9,699 starts of 549 MB, and 9,872 results,
  11,838 statuses and 1,027 failures of 41 MB together. The critique's own stream, which the room
  reads whole at its first asking, held 131 MB.
- `dash_read_opened_run` (`src/cli/dashboard.rs:756`) returns one run whole, the log and the archive
  joined, and no other run's records. It reads the log from the run's start on, the records of other
  runs among them (`RunPlace::read`, `run/opened.rs:123`).

## Constraints

**One reading, one view.** A piece's meeting becomes the same `MeetingShown` and the same `Entry` as
a spec's, is answered in the same `RoomView` and is drawn by the same code of `room.html`. What both
kinds hold (turns, lost sessions, a seat asked and not heard yet, decisions, questions, messages) is
told by one rule that both use. Where they differ, the difference is an input to it, as in `OnText`.
A result recorded ahead of its request is told once in either kind, at the request, as its words or
as the loss of its session, and its seat does not read as asked. A meeting is named by what it is
on: a spec, or a run, a piece and an attempt. Neither the dash nor the page folds a meeting of its
own, and what a seat is given does not change.

**What a piece's meeting holds.** Each turn with its seat, its time and its words whole. A reviewer's
says nothing to add, a remark, or that it is for the decider. The builder's is an answer. The seats
are the reviewers a turn was asked for, and the builder. A result that only reports a stalled session
(`is_liveness_fault`) ends no turn. A piece reviewed by a panel that is no meeting has no turn and is
not listed, and the room says so where it says what else it does not list.

**A change** stands where its checks began, as the builder's: the commit, and each gate that ran on it
with its verdict, a red one with what the gate said. While they run it says so. A gate answered from
an earlier green verdict counts as run. The record holds the commit and not the lines it changed, so
the room names the commit.

**The decider** reads as asked until its verdict is recorded. Its ruling is a message with its words
whole, says approved or sent back, and is in the list of decisions. A result that `verdict_given`
passes over is no ruling. A decision the decider records itself is drawn and listed as a seat's is,
beside the ruling, and leads to the ruling, or to the decider's request until the ruling is recorded.

**How a meeting stands**, by one rule that `rigger stats` uses too: settled, with nobody called;
approved by the decider; sent back by the decider; failed, naming the cause, where the attempt failed
with no ruling; left, where there is no end and its run can hold no more, because its clone began
another run or is gone (`standing_starts`); else open. An end is its own attempt's, by the attempt its
record or that record's replay key names. Once ended it stays so, whatever becomes of the piece at the
door.

A lane marked `speculation-unjudged` has failed, as `ends_review` has it over. Its cause is the gates
that are red on its last change on record. Where none is, git refused the change, and the room says
that the record gives no cause. The group's `UnitFailed` is not read for it. The list says of such a
lane that it failed, and the meeting shown says why.

**A decision a seat records**, and a question it raises, stands where it was recorded. Its session is
the one its spawn names. The turn that made it is the one that session's seat had under way at that
place in the log, never the first of its session. The entry names that turn and leads to it, and so
does its line in the list of decisions: to the words once they are recorded, and until then to the
request. Recorded with no turn of its seat's under way, it leads to itself. An answer to such a
question given while the meeting is in progress is drawn as in a spec's meeting. An account of the
piece told again (`is_an_account`) is drawn, named as that, and is no decision.

**An orchestrator's message** is drawn under the rules the room has (an orchestrator's own words, none
of a person's, recorded while the meeting was in progress, or the answer to one drawn) where a label
of it is one the piece's agents listen to (`heard_by`). That the seats were not given it is said in a
spec's meeting alone. Progress runs from the first turn asked for to the end.

**The list** is one, in the order the room has (`RoomView::of`): the open entries first, then by the
last word, the newest first. A spec's meeting is an entry. A run is one entry, open while a meeting of
it is, and its last word is the newest of any of its meetings. It is named by its spec, when it
started and the clone it is of. Under it stands each of its pieces once, with how its last meeting
stands, and its earlier attempts are links on that line. A run with an open meeting, and the run of
the meeting shown, stand unfolded. Any other is one line that opens, and what a reader opened or
closed stays so as the room reads again. With no meeting named the room opens the meeting of either
kind last spoken in.

The last word of a piece's meeting, its run standing or not, is the newest turn answered, session lost,
decision, ruling or end. Nothing else moves its place: not a request, a gate's verdict or a message. A
meeting with none of those yet goes by when its first turn was asked. A meeting in which no turn got a
result is listed while its run stands and not once its clone began another run or is gone, by a dash
that was running then as by one started later. Its address still opens it.

**The address** of a piece's meeting is `#/room/piece/<run>/<piece>/<attempt>`, and a message's is that
and its place. The address carries the attempt's number in the spawn ids. A person reads the number
`rigger status` prints while that attempt's builder is at work: one more than the attempts counted
against the piece before it, "attempt 1" for the first. It is the number the piece had when that
meeting began, whatever was counted since: the run's records are folded as they stood before the
meeting's first record, and that piece is asked about the attempt it is at there, not about the
lane's own number, so two lanes of one group read one number. `counted_before` (`ledger.rs:198`) answers only for
the attempt a piece is at or comes to, and stays so. `classify` (`blocker.rs:245`) adds the one inline:
it moves into one function over `counted_before`, which both use. Two meetings that so read one number,
where an attempt was not counted or two lanes raced, are told apart by when each began. A spec's
addresses stay.

**What is read.** No asking reads the run stream whole, nor reads an event twice, but for the one read
that opens an ended run.
- For the list, whichever run: the run's starts, the results, statuses, failures and decisions, kept
  as `Kept` keeps them. No start of an agent is among them.
- For the runs a reset never moves (`standing_starts`), from the first of their starts on:
  `SpawnRequested`, `GateVerdict`, `DagRecorded` and `BlastRadiusComputed`, which a reset moves, and
  `UnitStarted`, without which `heard_by` names no file (`PIECE_TYPES`, `run/live.rs:147`). No progress
  line and no supervisor's beat. No agent's start from before the first of those starts is read for the
  list. One after it may be of another clone's ended run, and lists nothing.
- For any other run, only when a meeting of it is shown: as `dash_read_opened_run` reads it today, once
  per opening. A run shown in one window is not read again because another window shows a different
  one. How the dash lets a held run go is the builder's.
- Whether anything is new is asked of the log's head (`log_head`). A look for the newest event of a
  rare type makes a server send back every record since that event (`kurrentdb.rs:1137`), so `Kept`
  asks that only where it does today.
Where the archive cannot be read the list stands, and the meeting shown says why it cannot be read.

**Live, and stepping back,** are as the room has them. A piece's meeting, its changes, checks and
ruling appear with no reload, and at a moment the room holds what was recorded by then. Which clones
are gone is said of today.

Nothing new is recorded, and no command, flag, config key or event type is added. The room is read
only. Times are in the reader's zone and text from the record is shown as text. Hyphens, not em
dashes.

## Done when

Landing order: each on the one before it. The tests read records made by a run of the built `rigger`
with the stand-in seats of `tests/piece_meeting_periphery.rs`, and records of those shapes where a
corner needs one. They ask the built dash and drive the served page (`tests/common/console_page.rs`),
as `tests/console_room_periphery.rs` does. No test copies a sentence of the product.

- [ ] How a piece's meeting ended is read by one rule, each end going to the meeting of its own attempt
  (`MeetingFold`, `settlers`, `STATUS_MEETING_SETTLED`, `verdict_given`). This criterion OWNS the rule
  and its use by `rigger stats`; the room's use of it is the next criterion's. A table in
  `metrics.rs` folds a meeting settled, approved, sent back, failed on a gate and still open, two lanes
  that both settled, which today count as one and then count as two, and a lane that ended with nobody
  ruling beside a later lane that wins: the first has failed, as `ends_review` has it over
  (`STATUS_SPECULATION_UNJUDGED`), and the second stands as it ended.
- [ ] The room shows a piece's meeting of a clone's newest run as it shows a spec's (`PieceMeeting`,
  `MeetingShown`, `EntryOf`, `Meetings`, `RoomView`, `dash_read_room`). This criterion OWNS the shared
  reading of turns, a meeting's name and address, and its lines in the list; changes and the ruling,
  decisions and messages, ended runs and the folding are later criteria's.
  - A meeting with a remark, the builder's answer, a turn for the decider, a session lost and asked
    again, and a seat asked and not heard yet is told in order, each with who and when, and is drawn
    by the code that draws a spec's.
  - In a meeting of each kind, a turn whose result stands ahead of its request is told once, at the
    request, one with words and one lost, and its seat does not read as asked (`turns_in`,
    `without_words`). Nothing else told of a spec's meeting changes.
  - Two attempts of a piece are two meetings. An attempt rerun after an outage is one. Two runs at
    once, of two clones on one record, whose pieces share a name, are told apart.
  - With the page open, a turn another process records appears with no reload, and a slider moved
    before it shows the meeting without it, open.
  - Each of two attempts, the first failed, reads as the number the built `rigger status` printed
    while that attempt's builder was at work, and the first reads the same again once the second's
    meeting has begun (`classify`, `counted_before`). Two lanes of one group, no attempt of the piece
    failed yet, both read that first number and are told apart by when each began.
  - A turn answered moves its run up the list. A request, a gate's verdict and a message do not.
  - An address names a meeting and a message of it. One the record does not hold says so. A piece
    reviewed by a panel that is no meeting is not listed, and its run is not.
- [ ] A piece's meeting shows each change its builder made, the checks that ran on it and the decider's
  ruling (`EntryOf`, `TYPE_GATE_VERDICT`, `STATUS_CHECKS_START`, `STATUS_REVIEW_ROUND_START`). This
  criterion OWNS those two kinds of entry.
  - A change that turns a gate red and the next that turns it green are two entries between the turns
    they came between, each with its commit and its gates' verdicts, the red one with its evidence.
    The gates of the attempt before its meeting, at the door and on the merged tree are not drawn.
  - A decider asked reads as asked, then as its ruling, which the decisions list and lead to. One that
    blamed the infrastructure and was asked again leaves one ruling.
  - A lane that ended with nobody ruling names the gates red on its last change as its cause. One whose
    change git refused, with no gate red on record, says that the record gives none.
- [ ] A piece's meeting shows what its seats decided and asked, each leading to the turn that made it,
  and the orchestrators' messages to it (`META_SPAWN`, `may_be_heard`, `heard_by`, `is_of_the_room`).
  This criterion OWNS those entries.
  - A seat decides in the second turn of a session kept open since its first: the decision, and its
    line in the list, lead to the second turn. Made while that turn has no words yet, they lead to its
    request, and to its words once those are recorded.
  - A decision the decider records itself is drawn and listed beside its ruling, and leads to the
    decider's request until the ruling is recorded and to the ruling from then on.
  - A question a seat raises leads to its turn the same way, and the answer given in mid meeting is
    listed. An account told again is drawn and not listed.
  - A message labelled with a file the piece's criterion names, sent in mid meeting, is drawn with the
    answer to it. Not drawn: one before the first turn or after the end, one on another file, and an
    agent's, rigger's own and a person's word.
- [ ] The room lists and shows the meetings of every run on record, and reads no more than it needs for
  that (`Kept`, `standing_starts`, `dash_read_opened_run`). This criterion OWNS the runs that are no
  clone's newest, and the bound.
  - A meeting in a run since followed reads the same before `rigger reset --runs`, after it, and from
    a dash started after it. One that never ended, in such a run, with at least one recorded turn,
    reads as left.
  - A meeting whose turns were all asked and none recorded is listed while its run stands. Once its
    clone began another run, neither a dash that was running nor one started later lists it, and its
    address opens it from both, as left.
  - Over a store that counts, on a record with an old standing run of one clone and ended runs of
    another before and after its start, the first asking reads no agent's start from before that start.
    A second with nothing recorded between reads no event, and one after a record of another kind, as a
    progress line, reads no event of a meeting.
  - Over that store, a run is read once as its meeting is opened and by no later asking. Two pages that
    show meetings of two ended runs and ask in turn read each run once.
  - With the archive damaged the list is whole, a spec's meeting opens, and that of a sealed run says
    why it cannot be read.
- [ ] The list stays short with many runs and attempts (`room.html`). This criterion OWNS the folding
  and the one order of its entries (`RoomView`). Driven with three runs, one of a piece with twelve
  attempts: that piece is one line whose links lead to each attempt; the run with an open meeting and
  the run shown are unfolded and the third is one line; a run a reader opened stays open when the room
  reads again. A run whose open meeting spoke last stands above a spec's older open one, and an ended
  run stands among the ended specs' meetings by its newest word.
  `docs/design/console-intent.md` and `docs/architecture-addendum-mission-control.md` (6.3 and the
  route) describe a piece's meeting, which is read in review.

## Out

- The lines a change changed: the record holds its commit alone.
- Which of a message's seats was given it: each clone keeps that for itself, outside the record.
- Which of the points a ruling or an answer settles: no record ties them.
- The reviews of a panel that is no meeting, and those from before spec 234.
- A link from the Messages view of spec 321, a run's feed, a goal or a part of the code to a piece's
  meeting. Which pieces' meetings a message stands in would need every run's records read.
- Answering or speaking from the page, and meetings in a saved copy.

## Notes

- Specs 234 and 236 are on main. This run starts once spec 321 is built and landed too: 321 edits
  `dash_read_room`, `HeldMeetings` and `RoomView`'s neighbours.
- Two attempts at once are the lanes of a group: each is a meeting under its own attempt.
- Nobody outside the room speaks in a piece's meeting, so a decision recorded at a terminal is no part
  of one, but for the answer to a question of it.
