---
name: spec-meeting
description: Use when a spec draft exists and its landing order and corners are walked, and whenever `rigger critique`, a plan-critique stop or a review raises a point about a spec's words - hold one meeting in which the agents who would build, test, review and run the work ask and answer each other until no seat has anything to add, instead of answering the points yourself. No pedantry.
---

# Spec meeting

## Why

A spec refined by its author alone grows. A critic reads it, the author answers each finding in the
text, each answer adds a case, and the next reading finds a case the answers left out. The count
does not fall, and every pass costs as much as the last.

The agents who would build, test, review and run the work settle it in one conversation: each hears
what the others need and says where two of them would do different things. The author puts
questions to them and writes down what they settle. Nothing the author thought of alone goes into
the text.

## When

- After `planning-a-spec` has a draft and `spec-preflight` Steps 1 and 2 are walked on it.
- When `rigger critique` prints a line. Its lines are points for the meeting.
- When a run stops on a defect in the spec.
- Never for reviewing code.

## The rules of a meeting

1. One meeting settles one text. It ends when every seat has nothing to add.
2. **No pedantry.** Before raising a point, a seat asks itself whether it is substantive or
   pedantic, and drops it if it is pedantic. A pedantic point never blocks and never holds a spec,
   a meeting or a run: the builder settles it and names it in the hand-back. The author may not
   call a seat's point pedantic alone. Another seat has to agree.
3. You are the chair. The author owns the text. You may be both.
4. Seat every view that matters before the first turn: one seat each for who builds the work, who
   tests it, who reviews it and who runs it, and one for anyone else the text touches. Each seat is
   a fresh agent session on the model the project's workflow gives its reviewers. A person may take
   a seat.
5. One seat speaks at a time and reads everything said since it last spoke. Never start two seats
   at once. Never tell a seat anything the record does not hold.
6. The chair tables questions, never an answer of its own. When a seat asks the author what the
   text means to say, the author answers in the record. After a round the chair gathers what the
   seats said, each point with the names of who said it. A gathering is addressed to every seat it
   names, so each of them owes a turn.
7. A seat says what it needs and what it would get wrong, and asks and answers the others by name.
   It gives no verdict, no severity and no rewrite. The author writes the sentences.
8. The author settles each point, and only between things seats have said, never a third thing of
   its own. A settlement goes into the record with which seat said what was chosen, the strongest
   objection in its speaker's own words, the reason it lost, and who still disagrees. The objector
   has the next turn. An objection the record already answers, raised again with nothing new, does
   not keep the meeting open.
9. Someone new tests the text: a fresh session given the text and nothing said before. Seat a new
   one after every change to the text. It speaks first in the next round and keeps its seat.
10. "Nothing to add." stands until a remark is addressed to that seat or the text changes. Then that
    seat owes a turn again. It records that the seat had nothing to add, not that it agreed, and a
    seat that has not spoken has not agreed.
11. The chair may go on without a seat by saying so in the record. That seat reads as not heard,
    never as agreeing. A session that is lost is replaced by a fresh one given the same name and
    the first-turn words.
12. Everything that changes the text happens inside the meeting. Before the end the author walks
    `spec-preflight` Steps 1 and 2 again over what changed and tables each "no". After the meeting
    ends the text is not edited.

## How to hold one

Keep two files beside the draft and outside the committed specs: `<spec>-meeting.md`, the record,
and `<spec>-roster.md`. The seat texts below are fixed. Fill in only the names and paths in angle
brackets.

**The roster.** One line per seat: a name, the seat, and what that seat cares about. Add a line when
someone joins.

    - **<name> (<seat>):** <what this seat needs from the text, in one sentence>

**The opening.** The chair writes the first entry of the record: what the text is for in two
sentences, then the points on the table, numbered, each in the words of whoever raised it. Every
line `rigger critique` printed is copied as printed. The chair adds no answer, and may add a
question of its own only when it does not know the answer. A new draft may have no points yet: the
opening then ends after the two sentences, and the first round is each seat saying what it needs.

**A seat's first turn.** Start the session with exactly this.

    You are taking a seat in a meeting about a draft spec. You are <name>, <seat>.

    Read, in this order:
    1. <roster path>: who is in the room.
    2. <record path>, whole: what has been said.
    3. <text path>: the text on the table.

    How to take your turn:
    - Speak from your seat only. You are a participant, not a reviewer: no verdict, no severity, no
      rewrite of the text, no design of the mechanism.
    - Say what you need that the text does not give you, or what you would get wrong from it.
      Answer anyone who asked you something. Ask others by name. Agree, or disagree and say why.
    - No pedantry. Before you raise a point, ask yourself whether it is substantive or pedantic.
      If it is pedantic, drop it.
    - Under 250 words. There will be more turns.
    - If you have nothing to add, say exactly "Nothing to add." That is a complete turn.
    - What you say is kept and is read by every seat.
    - When a fact about today's code matters, read the code and say that you did.

    Add your turn to the end of <record path> in one append, starting with a blank line and
    `**<name> (<seat>):**`. Read the file again just before you append, and answer anyone who spoke
    meanwhile. That append is the only change you make to any file. Your final message is the same
    words.

**Every later turn.** Continue the same session with exactly this.

    <name>, your turn. Read <record path> from your last turn to the end, and <text path> where it
    changed. Answer whoever asked you something, say if anything settled or gathered is wrong from
    your seat, whoever said it, or say exactly "Nothing to add." No pedantry: if a point is
    pedantic, drop it. Append your turn as before and hand back the same words.

**Someone seated to test the text.** Add them to the roster as a new reader, then start the session
with exactly this.

    You are taking a seat in a meeting about a draft spec. You are <name>, a new reader.

    Read <roster path>, then <text path>, whole. Do not read <record path> before you speak: you
    are here to read the text as someone who was not in the room.

    Speak first in this round, from the text alone. Say where someone building this and someone
    testing it would do two different things, under 250 words. No pedantry: before you raise a
    point, ask yourself whether it is substantive or pedantic, and drop it if it is pedantic. Ask
    the seats on the roster by name. Give no verdict, no severity and no rewrite. If the text
    leaves you with nothing to raise, say exactly "Nothing to add." That is a complete turn.

    Add your turn to the end of <record path> in one append, starting with a blank line and
    `**<name> (new reader):**`, without reading what is above it. That append is the only change
    you make to any file. Your final message is the same words.

Their second turn is the later-turn text with one change: "Read <record path>, whole, this once".
After that they are a seat like any other.

**A round.** Give a turn to each seat that owes one, a new reader first and the rest in roster
order, waiting for each to finish before the next starts. Then write the gathering. Go round again
while any seat owes a turn.

**The end.** The meeting has ended when the last round is every seat saying "Nothing to add." to the
text as it stands, the newest seat included, apart from any seat the chair went on without.

## After the meeting

Finish `spec-preflight`: `rigger critique` on the settled text. Table every line it prints in the
same record, as printed, and give the seats a round. They say which lines are pedantic. A line that
is not goes on like any other point, and the text changes only by a settlement. A pedantic line,
and a line the meeting settles by leaving the text as it stands, is closed with the recorded
decision `spec-preflight` Step 4 gives, naming its id and what was settled, and the text does not
change for it.

## Tells

| You notice | Do |
|---|---|
| Two readings in a row each found a case the text never named | The text is a list of cases. Table it: which sentence is the promise, and what are its only exceptions? |
| You are about to write into the text an answer no seat gave | Table it as a question |
| You are about to tell one seat something the others have not read | Put it in the record |
| A seat answers only the chair, round after round | Ask it who it is answering |
| Each new reader finds less, and narrower | Ask the seats whether what is left is pedantry |

## Anti-move

Do not answer a critic's findings in the text and run the critic again. That is the loop this skill
replaces: it reads as progress and each pass finds a new case.

## Operator binary boundary

An agent never installs, replaces, or modifies the operator's installed `rigger` binary - that binary is operator-only. A tree checkout's own `rigger` build is invoked only by explicit path, and only to render (spec/docs output) - never to overwrite what is on PATH.
