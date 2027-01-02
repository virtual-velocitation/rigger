---
name: spec-meeting
description: Use when a spec draft exists and its landing order and corners are walked, and whenever `rigger run` refuses a spec's text or a plan-critique stop or a review raises a point about a spec's words - hold the spec's meeting with `rigger critique`, in which the agents who will build, test and review the work talk its text through until no seat has anything to add, instead of answering the points yourself. No pedantry.
---

# Spec meeting

## Why

A spec refined by its author alone grows: one reader raises a point, the author answers it in the
text, the answer adds a case, and the next reading finds the case the answer left out. The agents
who will build, test and review the work settle it in one conversation instead. Each hears what the
others need and says where two of them would do different things.

## When

- After `planning-a-spec` has a draft and `spec-preflight` Steps 1 and 2 are walked on it.
- When `rigger run` refuses the spec's text.
- When a run stops on a defect in the spec.
- Never for reviewing code.

## Record the request

The meeting asks first whether the text delivers what was asked for, so put the request on record
before the meeting, at a terminal, as a decision that governs the spec and holds it in `request`:

    rigger emit DecisionMade '{"id":"<short-id>","summary":"The request","governs":["<spec>"],"request":"<the words of who asked>"}'

Give the requester's own words where they are on the record, with the id of that record, else the
request as it was given to you; never your retelling, which is the Goal. Every request stands beside
the others until a later request names it in `supersedes`; an answer never replaces one. With none on
record the call says so in one line, tells the seats that the Goal is your reading and untested, and
holds the meeting.

## Hold the meeting

    rigger critique <spec>

The seats are the workflow's own: the critic (the plan-critique gate's adversary, else an adversary
step in `defaults.review`), the agent of the fan-out stage, `defaults.test_author` and each lens of
`defaults.review`, each persona once. Under a workflow with no critic `rigger critique` refuses and
`rigger run` asks for no meeting.

One call holds the whole meeting. The seats that owe a turn are started together, each in a session
of its own with the seat's persona and model and the critic's read-only tools: it can build, edit
and record nothing. A session stays open until the meeting ends. What a seat says is recorded as its
turn, printed, and given to every other seat in its open session once that seat's own turn under way
has ended, and it answers there. Your decisions reach the seats the same way. A seat whose session
has ended, or was lost in mid turn, is started again in a new one, handed the record, and the call says
so; under a host that keeps no session open every turn is held so.

A seat is started with the text, the requests that stand, set apart from the rest, the seats' names,
every turn of this spec's meeting so far with who made it and on which text, every other decision
recorded at a terminal that governs the spec, and the questions asked about it with the answers that
stand. The critic's first turn on each text is a cold read: it is handed the text, the requests,
those decisions and the questions and answers, and nothing a seat said. The others do not wait for
it, and what they said is given to it right after.

A seat says first whether the text, as written, delivers the request, and names anything asked for
that it leaves out or lists under Out; then what it needs to build, test or review the work.

A turn is a seat's words, not a verdict: no severity, no finding line, no approval. It is one of
three things, told apart by its words alone:

- Exactly `Nothing to add.`, blank space around it aside: the text delivers the request and nothing
  of that seat's is open, whatever it had open before.
- Words that begin `For the author:`: what follows waits for you. It holds the text open and wakes
  no seat.
- Anything else is a remark: it holds the text open and is given to every other seat.

A seat is asked when there is something it was not given. When the room is quiet, no seat speaking
and none with anything left to be given, each seat whose last word is a remark is asked whether
anything in it still waits for you, and answers `Nothing to add.` or `For the author:` with the
question said again. A seat is asked at most 8 times between two of your decisions; past that
its last word waits for you.

## What the call prints

Each turn as it is recorded, `<seat>: <its words>`. When the room is quiet and no seat is left to
ask, it prints what waits for you: the last word of each seat the text waits on, how you answer,
and, once every seat has had a turn on the text, the `rigger emit DecisionMade` line that closes the
meeting on it. Where a close was recorded too early to count, it also names the seats that had not
spoken by then. Then it waits for you, in the same call.

The call ends by saying where the meeting stands:

- `settled, no seat has anything to add`: the text may run.
- `closed by its author, while these seats still owed a turn: <seats>`: the text may run.
- `these seats owe a turn on its text: <seats>`: the wait for you ended with no word of yours. It
  ends after the critic's `max_wall_clock`; where that is unbounded, only when you act or end the
  call.

It exits 0 whichever it says, and every session is ended then: a seat still speaking has no turn
recorded. Where the spec's file holds another text by then, one more line says so, and whether no seat
has spoken on it: that text needs a meeting of its own before a run. On a settled or closed text the
call starts no seat. A seat whose session dies in mid turn, goes silent past its bound, or ends its turn
with no words has no turn recorded: the call says why and starts that seat again. Where the seat is lost
so once more, with no turn between, the call stops with that error. A call that ended, however it
ended, holds nobody: the next goes on from what is recorded and asks only the seats that owe a turn.
While a call holds a spec's meeting, a second on that spec in the same clone is refused and starts
nothing: answer in the first, or end it. Two clones that share a record may each hold the meeting, and a
seat may then speak twice.

## Answer

Read what waits for you where the call printed it. You answer by a decision that governs the spec,
recorded at another terminal while the call waits:

    rigger emit DecisionMade '{"id":"<short-id>","summary":"<the answer>","governs":["<spec>"]}'

Every seat is given it in its open session and asked again, in that call. Each decision is given to
the seats as it was recorded; but for a request, the meeting does not read whether one supersedes
another.

Where the answer changes the text, edit the file first and record the decision once the edit is
finished: the waiting call reads the file when you next record a decision that governs the spec, and
never on the edit alone. A text saved after your last decision waits for the next one: the call says so
and goes on on the text it has. A changed text is a new one to settle, and the same call settles it. Every
seat is given the new text whole in its open session and owes a turn on it, but for the critic, which
reads it cold in a new session. A seat still at work finishes its turn on the text it was asked on and
is given the new one after. The turns made on the earlier text stay on the record, and a question held
open on it is asked again only if its seat asks it of the new one. A text with no Done-when criteria is
not taken: the call says why and goes on on the one it has, until you mend the file and record a
decision again. A spec moved to a new path starts a meeting with nothing said.

Write into the text only what answers something a seat said, and change nothing for a pedantic
remark. After a change, walk `spec-preflight` Steps 1 and 2 again over what changed before you record
the decision that brings it into the meeting.

## When a text is settled

A seat owes a turn on a text when it has none, when its last one holds the text open (a remark, or
words for the author), or when something it was not given was recorded after that turn was asked
for: another seat's remark on the text, a decision governing the spec, a question asked about the
spec or stated again, or an answer that says something. An "I don't know" changes nothing, and another
seat's words for the author put no seat in debt. The critic's cold read was handed no remark, so any
remark on the text calls the critic back.

A text is settled at the first moment no seat owes a turn on it, and stays settled whatever is
recorded after that: only a change to the text opens a new one. The seats are those the workflow
names now: a seat added since owes its turn, so a text settled or closed before it joined is
neither, and a seat removed is not waited for.

## Close

You may close the meeting over the seats that still have something: run the close line the call
printed, a decision that governs the spec and names the text's critique, `critique-<hash>`, in
`resolves`. It closes the text it names and no other. A close of the text the call holds the meeting on
ends the call, an edit you have made since included, and the call then says that the file holds another
text. It counts only when every seat had had
a turn on that text as it was recorded; one recorded earlier never takes effect later. A closed text may run, reads as closed by its author and
never as settled, and stays closed whatever is recorded afterwards, a decision that supersedes the
close included: changing the text is the only way back.

## The run

`rigger run` begins a new run only on a text that is settled or closed. Its refusal names the seats
that owe a turn and `rigger critique <spec>`, and once every seat has had a turn it prints the close
line too; it names the seats a close was recorded too early for, as the call does. A run already
begun is resumed with no such check.

## Anti-move

Do not answer a remark with a case no seat raised, and do not close the meeting to get a run started
while a remark that is not pedantry stands unanswered.

## Operator binary boundary

An agent never installs, replaces, or modifies the operator's installed `rigger` binary - that binary is operator-only. A tree checkout's own `rigger` build is invoked only by explicit path, and only to render (spec/docs output) - never to overwrite what is on PATH.
