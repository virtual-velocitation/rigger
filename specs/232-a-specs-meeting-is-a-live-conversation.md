# 232: A spec's meeting is a live conversation

## Goal

One `rigger critique <spec>` holds the whole meeting, and the meeting answers two things in this
order: does the text deliver what was asked for, and can it be built. The request is in the room, in
the requester's words. Every seat's session is open at once. What a seat says reaches every other
seat while it is still there, and that seat can answer at once. The author's decisions reach the
seats the same way. The meeting ends when every seat has nothing to add to what stands, or when its
author closes it. Nobody calls the command again to hold a second round.

Today the seats do not talk to each other. Each speaks once a call, in a new session that reads the
whole record again, and can answer another only in the next call, so a meeting with one question
takes at least two rounds. Specs 310 and 313 each took two rounds of 5 to 7 minutes, with a gap
while the author answered. And a seat knows the request only as the author retold it in the Goal, so
nobody tests the retelling.

This serves "A shared mind" (a seat hears an answer while it still holds the question) and "A goal
becomes finished work" (what is settled is what was asked for) (`docs/vision.md`).

## What exists today

- `cmd_critique` (`src/cli/critique.rs`) walks `meeting_seats` (`crates/rigger-domain/src/wave.rs`)
  once and starts each seat that owes a turn (`SeatHost::turn`), each in a session of its own.
- `meeting` (`crates/rigger-domain/src/review.rs`) reads from the turns, the author's decisions and
  the questions whether a text is settled, closed or owed turns. What was recorded before a turn's
  request counts as handed. `rigger run` asks the same reading (`RunStartCritique`).
- Every seat's prompt, the critic's cold read included, holds each decision that governs the spec
  and was recorded at a terminal, with all its fields (`seat_prompt`). `SEAT_CONTRACT`
  (`crates/rigger-domain/src/prompt_surface.rs`) asks a seat only for what it needs from the text.
- The host writes a session one message and closes its input at the first result
  (`Driver::read_stream`, `crates/rigger-driver/src/driver/claude_code.rs`), though the program it
  starts takes more messages on that input, at work or idle (tried on 2.1.358: one sent during a
  tool call was answered in the same response, one sent after a result began a new turn, and closing
  the input ended the session). `AgentDriver` starts an agent and waits
  for its end. A session silent past its agent's `max_wall_clock` is stopped.
- The hook of spec 225 hands an agent what concerns its piece, and a seat has no piece. The push of
  spec 226 reaches no headless session.

## Constraints

**What stays.** The seats, their personas, models and read-only tools, a turn and its record, when a
text is settled, closed or owed turns, the launch check in `rigger run`, and that no seat raises a
pedantic point: all as spec 229 has them, but for what follows.

**The request.** The author records it as a decision that governs the spec and carries the request
in a field named `request`: the requester's own words where they are on the record, with the id of
that record, else as they were given. The field tells it from later answers. Several requests all
stand.

**A seat's first duty** is to say whether the text, as written, delivers the request, and to name
anything asked for that the text leaves out or lists under Out. Only then does it say what it needs
to build, test or review the work. `Nothing to add.` says both are so. With no request on record the
call says that in one line, the seats are told the Goal is the author's reading and untested, and
the meeting is held.

**The room.** The seats that owe a turn are started together. A seat's session stays open until the
meeting ends. Its words are recorded as its turn, printed, and given to the others as they come.

**Given.** What is given is what spec 229 hands a seat. A working seat gets it no later than after
the tool calls it has under way. An idle one is woken with all it was not given yet, in one message.
The record says what each turn was given, when it was asked or while it worked, and the turn counts
as having been given that and no more. Another seat's `Nothing to add.` wakes nobody.

**Asked again.** An idle seat is asked as soon as it owes a turn because of something it was not
given. One that owes a turn only because its own last word was a remark is asked when the room is
quiet: no seat is speaking and none has anything left to be given. It is told what the others said
since. If it answers with another remark, the others are given that, and it is not asked about its
own words again until someone else says something new.

**The cold read.** The critic reads each text cold, as today: until its first turn on the text is
recorded it is given nothing a seat said, for it stands for the builder. The others do not wait for
it, and what they said is given to it right after.

**The author.** When the room is quiet and no seat is left to ask, the call prints which seats owe a
turn, how the author answers and the line that closes the meeting, and waits. The author reads the
questions there, and answers as today, by a decision governing the spec recorded at a terminal,
which calls the seats back at once. The wait ends after the critic's `max_wall_clock`; where that is
unbounded, when the author acts or ends the call. An idle seat is not a silent one: its own bound
counts from when it was last given something.

**A changed text.** The author may answer by changing the text. The call takes the new text when the
author next records a decision governing the spec, and not before, for only the author knows when an
edit is done. Every open seat is then given the new text whole and owes a turn on it, the critic
reads it cold in a new session, and the meeting goes on in the same call. Its turns are recorded on
the new text, as spec 229 reads a changed text.

**The end.** The meeting ends when the text is settled or closed, when the wait for the author ends,
or when a seat that has taken eight turns in the call owes another. Every session is then ended as
the host ends one today, and the call says which it was and where the text stands, and exits 0. A
seat still speaking has no turn recorded.

**A lost seat.** A seat whose session fails, is stopped for silence or is gone is started again when
it owes a turn, in a new session handed the record. A second failure of that seat with no turn
between ends the call with that error.

**A host that keeps no session open** holds the same meeting, in one call, with a new session handed
the record for every turn, and the call says so. What a host can do sits behind the host interface.

**Two calls.** A second call in one clone on a spec whose meeting is open is refused and starts
nothing. A call that died, however it died, holds nobody: the next goes on from the record. Two
clones on one record may each hold the meeting, and a seat may then speak twice, as today.

**One record.** Nothing the meeting needs to go on lives only in a process, and nothing reaps what
an open session uses between its turns. No event type, command, flag or config key is added. The
eight turns are the one new bound: nothing that exists counts turns.

**What goes.** The walk that asks each seat once a call, the order it kept, and every text that
tells the author to call again for a round. Each piece brings the skills and pages it makes wrong up
to date (`crates/rigger-domain/src/docs.rs`). The mechanism is the builder's.

## Done when

Each piece lands on the ones before it. The tests' seats are stand-in sessions that stay open, work,
wait and answer what they are given. No test reads the words of a prompt or a page.

- [ ] The request is in the room (`cmd_critique`, `seat_prompt`, `SEAT_CONTRACT`). With a request
  recorded, every seat has it before its first turn, the critic on its cold read included, and can
  tell it from the author's other decisions. With none, the call says so and holds the meeting.
- [ ] One call of `rigger critique` holds a conversation in which every seat is open, hears the
  others and answers until the text is settled. Landed as one piece, because the reading, the open
  sessions and who is asked next can only be proven together: `cmd_critique`, `SeatHost`, `meeting`,
  `turns`, `AgentDriver` and the headless host.
  - One seat asks another by name, the other answers and the first says `Nothing to add.`, in one
    call, with no seat's session started twice. `rigger run` then begins on that text.
  - A seat at work when another speaks is given the remark before it finishes, and is not asked
    again for it. An idle one is woken by it. The critic's first turn was given no seat's words.
  - Two seats that keep answering each other are stopped at the eighth turn: the call says who owes
    a turn and exits 0. A seat left with only its own remark is asked once more, not on and on.
  - With a stand-in that ends after every turn, the same conversation settles in one call.
- [ ] The author is in the room (`cmd_critique`, `turns_owed`).
  - A seat asks the author something. The call prints it, waits and stays open; a decision recorded
    at a terminal reaches the seats, and the text is settled in that call by the same sessions.
  - A decision recorded while seats work reaches each before it finishes, the critic's cold read
    too.
  - A close recorded while a seat speaks ends the call, and the text reads as closed.
  - The author edits the file and records a decision governing the spec. The open seats are given
    the new text, the critic reads it cold in a new session, and the new text is settled in that
    call. An edit with no decision after it changes nothing in the room.
  - With nobody answering, the call ends at the critic's `max_wall_clock` and exits 0. A seat idle
    past its own bound while the meeting goes on is not stopped.
- [ ] A meeting outlives a lost session and a lost call (`cmd_critique`, `SeatHost`,
  `LiveCritiques`).
  - A seat whose session dies in mid turn is started again, handed what was said, and the text
    settles in the same call. One that dies twice running ends the call with its error.
  - After a call ended from outside, the next keeps every recorded turn and asks only who owes one.
  - A second call while the first is open is refused and starts no session, and the first goes on to
    its end. A `rigger reset` meanwhile leaves what the idle seats use.

## Out

- A piece's review as a meeting: the next spec, built on this one.
- The console's Conference room.
- A meeting on anything but a spec, a person in a seat, and a seat added while a meeting is open.
