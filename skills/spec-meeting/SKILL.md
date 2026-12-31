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
before the first round, at a terminal, as a decision that governs the spec and holds it in `request`:

    rigger emit DecisionMade '{"id":"<short-id>","summary":"The request","governs":["<spec>"],"request":"<the words of who asked>"}'

Give the requester's own words where they are on the record, with the id of that record, else the
request as it was given to you; never your retelling, which is the Goal. Every request stands beside
the others until a later request names it in `supersedes`; an answer never replaces one. With none on
record the call says so in one line, tells the seats that the Goal is your reading and untested, and
holds the meeting.

## Hold a round

    rigger critique <spec>

The seats are the workflow's own: the critic (the plan-critique gate's adversary, else an adversary
step in `defaults.review`), the agent of the fan-out stage, `defaults.test_author` and each lens of
`defaults.review`, each persona once. Under a workflow with no critic `rigger critique` refuses and
`rigger run` asks for no meeting.

One call is one round. It walks the seats once in order and starts each one that owes a turn when
its place comes, so a remark by one seat makes a later seat in the same call speak, and no seat
speaks twice. Each turn is a new session with the seat's own persona and model and the critic's
read-only tools: it can build, edit and record nothing. A seat is handed the text, the requests that
stand, set apart from the rest, the seats' names, every turn of this spec's meeting so far with who
made it and on which text, every other decision recorded at a terminal that governs the spec, and the
questions asked about it with the answers that stand. The critic's first turn on each text is a cold
read: it is handed the text, the requests, those decisions and the questions and answers, and nothing
a seat said.

A seat says first whether the text, as written, delivers the request, and names anything asked for
that it leaves out or lists under Out; then what it needs to build, test or review the work.
`Nothing to add.` says both are so.

A turn is a seat's words, not a verdict: no severity, no finding line, no approval. Words that are
exactly `Nothing to add.`, blank space around them aside, are that. Anything else is a remark.

## What a round prints

Each turn as it is recorded, `<seat>: <its words>`, then where the meeting stands:

- `settled, no seat has anything to add`: the text may run.
- `closed by its author, while these seats still owed a turn: <seats>`: the text may run.
- `these seats owe a turn on its text: <seats>`, then how to answer and, once every seat has had a
  turn on the text, the `rigger emit DecisionMade` line that closes the meeting on it. Where a
  close was recorded too early to count, it also names the seats that had not spoken by then.

It exits 0 whichever it says. On a settled or closed text it starts no seat. A seat whose session
ends in an error or with no words has no turn recorded: the call stops with that error, and the next
call starts that seat again.

## Answer

Read the round before you call again. You answer in two ways: by changing the text, or by a decision
that governs the spec, recorded at a terminal:

    rigger emit DecisionMade '{"id":"<short-id>","summary":"<the answer>","governs":["<spec>"]}'

Then run `rigger critique <spec>` again. Each decision is handed to the seats as it was recorded;
but for a request, the meeting does not read whether one supersedes another. A changed text is a new
one to settle, and the turns made on the earlier text are still handed to the seats. A spec moved to
a new path starts a meeting with nothing said.

Write into the text only what answers something a seat said, and change nothing for a pedantic
remark. After a change, walk `spec-preflight` Steps 1 and 2 again over what changed before the next
round.

## When a text is settled

A seat owes a turn on a text when it has none, when its last one was a remark, or when something
that changes what it is handed was recorded after that turn started: another seat's remark on the
text, a decision governing the spec, a question asked about the spec or stated again, or an answer
that stands. An "I don't know" changes nothing. The critic's cold read was handed no remark, so any
remark on the text calls the critic back.

A text is settled at the first moment no seat owes a turn on it, and stays settled whatever is
recorded after that: only a change to the text opens a new one. The seats are those the workflow
names now: a seat added since owes its turn, so a text settled or closed before it joined is
neither, and a seat removed is not waited for.

## Close

You may close the meeting over the seats that still have something: run the close line a round
printed, a decision that governs the spec and names the text's critique, `critique-<hash>`, in
`resolves`. It counts only when every seat had had a turn on that text as it was recorded; one
recorded earlier never takes effect later. A closed text may run, reads as closed by its author and
never as settled, and stays closed whatever is recorded afterwards, a decision that supersedes the
close included: changing the text is the only way back.

## The run

`rigger run` begins a new run only on a text that is settled or closed. Its refusal names the seats
that owe a turn and `rigger critique <spec>`, and once every seat has had a turn it prints the close
line too; it names the seats a close was recorded too early for, as a round does. A run already
begun is resumed with no such check.

## Anti-move

Do not answer a remark with a case no seat raised, and do not close the meeting to get a run started
while a remark that is not pedantry stands unanswered.

## Operator binary boundary

An agent never installs, replaces, or modifies the operator's installed `rigger` binary - that binary is operator-only. A tree checkout's own `rigger` build is invoked only by explicit path, and only to render (spec/docs output) - never to overwrite what is on PATH.
