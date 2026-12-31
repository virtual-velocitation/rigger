# 236: The Conference room shows meetings live

## Goal

The console's Courtroom tab becomes the Conference room, where the owner follows the project's
meetings: who said what and when, with everything said before above it and each new message appearing
as it lands. Beside the transcript stand the decisions made in that meeting, and a click on one goes
to the message that made it.

Today a meeting can be followed only in the terminal of the call that holds it, and afterwards only
by reading the record by hand. The Courtroom tab holds one placeholder sentence.

It serves "What happened?" in `docs/design/console-intent.md`: "I can follow a meeting on a spec as
it happens, and read it afterwards".

## What exists today

- `MeetingRecord` (`crates/rigger-domain/src/review.rs`) reads a spec's meeting. Its turns are each a
  request and a result on the critique's own stream (`critique_store`, `src/cli/critique.rs`), which
  name the seat, the attempt, the text's hash, the spec's path and the seats seated. The project's
  record holds its author's decisions (`terminal_ruling`) and the questions asked about the spec. The
  positions of both are of one log, so they have one order.
- `MeetingRecord::rows` puts all of it in that order, as words for a seat. `Turn::kind` tells the
  three things a turn says. `meeting` says whether a text is settled, closed or open, and does not
  give the moment that decided it. Nothing lists the meetings there are, and a `Turn` has no time.
- A seat records nothing but its turns. So every decision a spec's meeting hears was recorded at a
  terminal, and no record names the turns it answers.
- A message (`Message`, `crates/rigger-domain/src/messages.rs`) is a decision that governs nothing,
  so no meeting hears it. It says whether an agent sent it (`agent`), rigger itself (`Act::Meets`),
  or whether its words are the owner's (`is_the_owners`), and carries labels (`Label`): a spec by its
  number, a file by its path. No label names a meeting or a piece.
- The Courtroom is `crates/rigger-dash/src/console/court.html`, one sentence. The tab, the palette's
  hint (`console.html`), `VIEWS` and an entry for every piece of the run (`palette_commands`,
  `crates/rigger-console/src/console/mod.rs`) name it. The reviews board of spec 96 is not built.
- The page's stream carries one clone's run and never the critique's stream (`serve_console_stream`,
  `crates/rigger-dash/src/dash.rs`). What changes with no event there is asked for again while its
  view is shown (`asker`, `keepAsked`, `console.html`), as the Agents view does 3 seconds after each
  answer. The dash answers all but the stream and the saved files on one thread.

## Constraints

**One reading.** The room draws what `MeetingRecord` reads, the reading `rigger critique` and
`rigger run` go by, extended where it holds a thing and does not give it: the meetings there are, a
turn's time, the moment a text ended. A seat's words and the room's rows come from one place, and
what a seat is given does not change. Neither the dash nor the page folds a meeting of its own.

**A meeting** is all that is recorded of one spec's path: every text, every call, every clone. Two
clones that meet on one spec are one meeting. Whether it is settled, closed by its author or open is
said of the last text a turn was asked on, with the seats that request names, so a workflow changed
since changes no past meeting. Open says that the record holds no end, never that a call is running.

**Its messages** stand in the order they were recorded: each turn, with its seat, its time and its
words whole, a turn for the author and one with nothing to add told apart from a remark; and each
request, other decision, question and answer the meeting hears, with its time and who recorded it, or
that this is not recorded. Between them the room says where the text changed, on which text a late
turn was made, that a seat's session ended in an error and why, and where the meeting ended. While it
is open, a seat whose last request has no result reads as asked then, with no answer yet. A request
that a later one of its seat's replaced is not drawn: a call can leave one so with nothing lost.

**Where a meeting ends.** What the meeting hears that was recorded before its first turn stands
first, since the seats were handed it. Every turn is drawn, whenever it was recorded: one asked for
before the end and recorded after it stands after the end's mark and says so. Any other record made
after the end, such as that the spec landed, is no part of the meeting, unless a turn was asked for
later.

**A decision and its message.** The record of a decision is the message that made it. It stands in
the transcript where it was recorded, and the list beside leads there. With it the room names each
seat whose last word was open at that moment, leading to those words, and says that they were open
then, never that the decision answers them. Nothing new is recorded for this. A request, a close and
an answer to a question about the spec are in the list, each named for what it is. An answer that
says the answer is not known decides nothing and is not listed. A record that is both a decision and
an answer is drawn once.

**An orchestrator's message** is drawn when no agent, rigger or person sent it, its labels name the
spec by its number or its file or it answers one that is drawn, and it was recorded while the meeting
was in progress: after its first turn was asked for and before the end of the last text a turn had
been asked on by then. A changed text carries the meeting on, and a turn asked for after an end
opens it again from that request. It stays once the meeting has ended, and says that the seats were
not given it. No other message is drawn, and
one that passes on a person's words never is. A decision that governs the spec is no message: it is
drawn as a decision, whoever recorded it.

**Live.** The room asks for itself again while it is shown, as soon after an answer as the Agents
view does, by the frame's own `asker`. Nothing is added to the stream, and there is no other
transport. An asking reads what was recorded since the one before it and no more (`Watch`,
`crates/rigger-domain/src/eventstore.rs`): with nothing recorded, or with only records the room does
not draw, it reads no meeting again, so a run that records often does not make the page slower. A
message the room draws is new to show, like a turn. A
reader at the last message is kept at the last. One further up stays there and sees that there is
more. A read that fails leaves what was drawn, and says since when and why, and the next that
succeeds shows all that was recorded meanwhile.

**Stepping back.** At a moment the slider is at, the room shows what was recorded by then and nothing
later: the meetings there were, where each stood, its messages and its decisions.

**The place.** The list of meetings stands beside, the open ones first, then the last spoken in. With
no meeting named the room opens the one last spoken in and names it in the address, so it does not
leave it when another speaks. Each meeting and each message has an address. The view's id is `room`,
and the old id goes with the placeholder.

**From before.** Turns of any age read alike, whether a call held one round of them or the whole
meeting. The room says that a meeting held before turns were recorded is not listed. With no meeting
it says so and names the command that holds one.

Everything drawn has a record. Text from the record is shown as text, times in the reader's own zone.
The room is read only. No command, flag, config key or event type is added. Nothing assumes a host, a
store or an operating system. Exact words and the mechanism are the builder's.

## Done when

Each piece lands on the one before it. The tests read a recorded fixture: meetings held by the built
`rigger critique` over the stand-in seats of `tests/spec_critique_periphery.rs`, and records of those
shapes where a corner needs one. They ask the built dash and drive the served page
(`tests/common/console_page.rs`). No test reads the words of a prompt, a persona or a document.

- [ ] The Conference room stands in the Courtroom's place and shows every spec's meeting whole
  (`MeetingRecord`, `VIEWS`, `palette_commands`, `CONSOLE_VIEWS`, `src/cli/dashboard.rs`).
  - A meeting with remarks, a turn for the author, a decision, a question and its answer, a changed
    text and a settlement is drawn in order, each message with who and when.
  - A seat lost in mid turn and started again shows the error, then its turn. A request a later one
    replaced shows nothing. A closed meeting reads as closed, and one a dead call left as open.
  - Two specs met at once in two clones on one record are two meetings, and one spec met in both is
    one. A seat added to the workflow later leaves a settled meeting settled.
  - A meeting whose every turn had a session of its own is drawn the same. With no log and with no
    meeting the room says so, and no file is made.
  - The palette opens the room and offers no piece's courtroom. `docs/design/console-intent.md` and
    `docs/architecture-addendum-mission-control.md` describe the room, which is read in review.
- [ ] The decisions stand beside the transcript, and the orchestrators' messages in it
  (`MeetingRecord`, `Message`, `Label`).
  - Two seats address the author, a third has nothing to add, and the author decides. A click on the
    decision goes to its message, which names those two seats and leads to their words. One made when
    no word was open names none. A request made before the first turn stands first, and a decision
    that the spec landed, recorded after the end, is not drawn. A turn asked for before a close and
    recorded after it is drawn after the close. An answer to a question about the spec is listed
    as an answer, and one record that is a decision and an answer is drawn once.
  - A message about the spec, by number or by file, sent in mid meeting is drawn, and the answer to
    it. Not drawn: one sent before or after, one sent after the settlement of a meeting whose text
    had changed, one about another spec, one with no label, an agent's, rigger's own, and the
    owner's word.
- [ ] The room is live, and steps back with the slider (`asker`, `Watch`).
  - With the page open, a turn, a decision, a new meeting and an orchestrator's message about the
    spec, the last with nothing recorded after it, each recorded by another process, appear with no
    reload. The meeting shown stays the one shown, and a reader further up is not moved.
  - Asked twice with nothing recorded between, and again after a decision about something else, the
    server reads no meeting's events the second and third time.
  - A turn is recorded, then a read fails: the transcript is kept and says why, and the next read
    that succeeds clears that and shows the turn.
  - At a moment between two turns the room holds the first and not the second, as open a meeting that
    settled later, and no meeting that began later. A turn landing then changes nothing shown.

## Out

- What agents and orchestrators say to each other otherwise: the Messages view.
- Answering, closing or speaking from the page.
- A piece's meeting inside a run. Spec 234, which makes one, is not built, so what its record holds
  cannot be said here: it is a spec of its own once 234 is on main, shown by this reading and view.
- The review of a piece by a panel that is no meeting, and the board spec 96 describes.
- Which place in the text a decision changed, what a seat says before its turn is recorded, and
  whether a call is running now: nothing records them.
- Meetings in a saved copy, where the room says that it needs the dashboard, as other views do.
- Links from a goal, a run's feed or a part of the code to a meeting.
