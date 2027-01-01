# 238: A lost seat says why on the record

## Goal

In a spec's meeting, a seat whose session crashes, or whose start the API refuses, is started again,
and a second loss running ends the call. Why it was lost is said on the terminal of that
`rigger critique` call and nowhere else. The record keeps a request with no result, which reads like
a turn nobody has answered yet, so once the seat is asked again the Conference room shows nothing of
the loss.

It serves "What happened?" in `docs/design/console-intent.md`: a meeting can be read afterwards as it
went.

## What exists today

- Both kinds of meeting are held by one loop (`crates/rigger-conductor/src/room.rs`). `hear` (`:374`)
  finds that a turn was lost and why, writes that on the meeting's log, and ends the meeting where it
  is the seat's second loss running.
- A piece's meeting already records it. `HeldDriver::record_error`
  (`crates/rigger-conductor/src/held.rs:277`) records a session's error as the failed result of the
  turn it was on, and `UnitMeeting::end_the_lost`
  (`crates/rigger-conductor/src/conductor/review.rs:83`) ends any turn left.
- A spec's meeting (`SpecMeeting`, `src/cli/critique.rs:534`) has neither. Its host
  (`crates/rigger-driver/src/driver/claude_code.rs`) records a lost turn in one case: a session stopped for its silence (`close_stopped`, `:1621`), and there only
  in the first turn that session took, since the fault is recorded under the id the session was
  started as. Stopped in a later turn it records nothing.
- The room draws a failed result as a lost session with its reason, where it was recorded
  (`EntryOf::Lost`, `MeetingRecord::without_words`, `crates/rigger-domain/src/review.rs:1890`), given
  that the turn's request stands before it. A failed result is no turn to any reading of a meeting
  (`turns_in`, `:495`).

## Constraints

**What is recorded.** When `hear` finds a turn of a spec's meeting lost and the record holds no result
of it, a failed result (`SpawnResult::failed`) with the reason the call prints is recorded for that
turn's id, on the critique's own stream, before the seat is asked again or the call ends. That holds
for each loss, the one that ends the call included, and in whichever turn of its session. A result
already there stands and nothing is added (`record_result_if_absent`): a silence stop's fault, or a
turn that ended with no words.

**When a loss ends the call,** every session that had failed by itself before the call ended it is
recorded so and its reason printed, the one whose second loss ended the call and any other seat's
alike, those `hold` takes in after the loop included. They are judged by the one rule `hear` has for
what a loss is. A session the meeting itself stopped is none, though it comes back as an error too.

**One reason.** The record and the terminal give the same words, without the mark of its failure class
that a host's error carries inside it, as a piece's meeting tells it (`cause`).

**What is not a loss** stays as it is, with nothing recorded: a session that had ended before it was
asked, and a turn the meeting itself ended by being over. A call that is killed records nothing for the
turns it left, and the room goes on reading them as it does.

**Nobody is asked otherwise.** Who is asked next, what a seat is given, how often it may be asked, the
attempt its next turn runs at, and whether the text is settled or closed are the same with the failed
result on record as without it.

**A record that cannot be written** ends the call with that error, as a request that cannot be does,
after the reason of the loss is printed.

A piece's meeting records what it records today. The room's page and its reading do not change.
Requests already on record with no result stay as they are. No event type, stream, command, flag or
setting is added. Nothing assumes a host, a store or an operating system. Otherwise the mechanism is
the builder's.

## Done when

- [ ] A seat lost in a spec's meeting leaves its turn on the record as failed, with the reason the call
  prints (`hear`, `SpecMeeting`, `record_result_if_absent`). This criterion owns the record of a
  spec's lost turn, the tests that hold today's silence about one, and the sentence on a lost seat in
  `docs/architecture.md:1226`. Proved over the built verb and its stand-in seats in
  `tests/spec_critique_periphery.rs`, in `tests/console_room_periphery.rs`, and, where the order in
  which sessions fail must be fixed, by a test of `room::hold` with a stand-in host and meeting.
  - A session dies in its first turn, one dies in a later turn, one is stopped for silence in a later
    turn, and the API refuses a start: each leaves one failed result, for the turn it was lost in, with
    the reason the call printed. The seat is started again and the meeting goes on with the turns and
    the sessions it has today.
  - A seat lost twice running, the other seats idle, leaves two, and the call ends with its error as
    today.
  - A second seat's session fails by itself before the first seat's second loss ends the call, and a
    third is still at work: each of the two failed turns leaves one failed result with its own reason,
    both reasons are printed, and the third leaves none. So for a seat that fails after that loss is
    heard and before the call ends the sessions.
  - A session stopped for silence in its first turn, and one that ends a turn with no words, each leave
    the one result they leave today.
  - The built dash tells the room of a crashed seat's loss, with its reason, and then of the turn the
    seat had when it was started again.

## Out

- A piece's meeting in the Conference room: a spec of its own.
- The reason on a piece's turn that the API refused: the run's hold says it, and the turn is recorded as
  lost when the run goes on.
- Seats still at work when another seat's second loss ends the call: the call ends their turns, and
  nothing is recorded for them. One whose own session had already failed is recorded, as above.
- Losses of calls made before this: their reasons are on no record.
