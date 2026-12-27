# 205: A spec is settled in one meeting

## Goal

A spec is settled in one meeting. The agents who would build, test, review and run the work ask and
answer each other until no seat has anything to add, and the author writes down what they settle.
rigger ships the way to hold that meeting as a skill, with the words each seat is started with
fixed in it, so any project's orchestrator holds it the same way without working it out or
remembering it.

A line a critic prints about a spec goes to that meeting. Its author does not answer it alone.

No pedantry. Every agent is told to ask itself, before it raises a point, whether the point is
substantive or pedantic, and to drop it if it is pedantic. A pedantic point never blocks and never
holds a spec, a meeting or a run. The builder settles it and names it in the hand-back.

This serves "A shared mind" (every seat hears the same words) and "A goal becomes finished work" (a
spec that says one thing to its builder and its tester is built once, and nothing unsubstantive
holds it up) (`docs/vision.md`).

It needs no other spec. Spec 204 will carry a meeting through rigger itself. Until then the meeting
is held by hand, and this is how.

## What exists today

- rigger ships its skills from one registry (`crates/rigger-domain/src/docs.rs:1551`). `rigger
  setup` writes them into a project, and the rendered files are committed under `skills/`.
- `spec-preflight` tells the author to close every BLOCKING finding in the text and to run `rigger
  critique` again until none is left (`crates/rigger-domain/src/docs.rs:645`, `:648`), and its
  description says the same. `planning-a-spec` step 7 hands a draft to it
  (`crates/rigger-domain/src/docs.rs:512`), and `rigger-resume-a-run` tells an author whose run
  stopped on a spec defect to amend and critique (`skills/rigger-resume-a-run/SKILL.md:18`).
- The words of `spec-preflight` are held, byte for byte, to a fence in spec 112's Notes
  (`specs/112-the-spec-is-critiqued-before-the-run.md`), by a test in `tests/cli.rs`.
- `rigger critique` reads a spec with one critic, pass after pass (`src/cli/critique.rs:170`). No
  agent in it speaks to another. A run is refused while a BLOCKING line stands that neither a change
  to the text nor a recorded decision naming it has closed (`crates/rigger-domain/src/review.rs:755`).
- Every agent rigger starts is given the working discipline
  (`crates/rigger-domain/src/instructions/working-discipline.md`). It says which finding may block
  a change to code: wrong code, an unmet criterion, or a missing test for behaviour a criterion
  names. It says nothing about a point that is pedantic, and nothing about a spec.
- This project's questioner blocks "always" where two builders could build two different things,
  whether or not the difference matters (`.rigger/agents/questioner.md:41`).
- On this project a spec refined that way did not converge. Spec 202 drew 7 blocking questions, then
  13 after its author answered them alone. After a meeting it drew 2, 2 and none. Each later reading
  found two or three more places, narrower each time, the last of them pedantic.
- Meetings so far were held by hand under rules written for each one. No shipped text says how.

## Constraints

- This adds no check. Nothing looks for a meeting before a run, a critique or a validation.
- `rigger run`, `rigger critique` and `rigger validate` read a critic's lines, and act on them, as
  they did. What changes is what an agent is told.
- Nothing can check that an agent obeys a rule. Each line below promises only that it was told.
- "Pedantic" is not defined anywhere. The word is the rule.
- No command, flag, event type or config key is added.
- The skill names no host. It says "start a session" and "continue the session", which every host
  rigger supports can do.
- The skill names no project, person or path of this one, and tells no story of how it came about.
- A shipped skill's words live in the spec that last set them. "The skill's text" below is the home
  of `spec-meeting`: a builder copies it and does not improve it, and a later spec that changes the
  skill edits that section. The changed sentences of `spec-preflight` are carried into spec 112's
  fence by the builder, in the same change as the code.
- Every sentence a shipped text loses or gains is in "The changed sentences" below, old beside new.
  Nothing else in those texts changes.
- Whether a spec may launch without `rigger critique`, and whether a meeting replaces it, are not
  decided here.

## Done when

Each piece lands on the ones before it. The lines under a piece are what a tester checks.

- [ ] Every agent is told to drop a pedantic point.
  - The working discipline every agent is given
    (`crates/rigger-domain/src/instructions/working-discipline.md`) reads as S9's new text, in
    every project.
  - This project's questioner (`.rigger/agents/questioner.md`) reads as S10's new text.
- [ ] rigger ships the `spec-meeting` skill.
  - `rigger setup` writes it into a project beside the other skills, and the committed
    `skills/spec-meeting/SKILL.md` is what the binary renders.
  - Its text is "The skill's text" below, word for word, followed by the note every shipped skill
    ends with.
  - It is an entry in the one registry of skills, and the tests that name the shipped skills name
    this one too.
  - It names one `rigger` command, `rigger critique`, and the test that holds the other skills'
    commands to real ones holds this one.
- [ ] The planning, preflight and resume skills send a spec, and every line a critic prints about
  it, to the meeting.
  - Each of S1 to S8 under "The changed sentences" reads as its new text in what `rigger setup`
    writes and in the committed file, and its old text is gone.
  - Spec 112's fence holds the new `spec-preflight` words, and the test that compares them passes.
  - Nothing else in `planning-a-spec`, `spec-preflight` or `rigger-resume-a-run` differs from what
    shipped before.

## The changed sentences

Each is given whole, old then new. Line breaks inside a sentence follow the file it is in.

S1. `spec-preflight`, its description.
- Old: `Use before launching any rigger spec, after planning-a-spec - simulate landing order and
  walk every criterion's corners, then run rigger critique on the spec and close every BLOCKING
  finding before launch.`
- New: `Use before launching any rigger spec, after planning-a-spec - simulate landing order and
  walk every criterion's corners before the spec's meeting, then after it run rigger critique on the
  settled text and take every line it prints to that meeting.`

S2. `spec-preflight`, the first two lines under "When".
- Old: `- After the draft passes planning-a-spec.` and `- Before `rigger validate`.`
- New: `- Steps 1 and 2 after the draft passes planning-a-spec and before its meeting (the
  `spec-meeting` skill), and again over what the meeting changed before it ends. A "no" found once
  the meeting has begun is tabled there, not fixed alone.` and `- Steps 3 and 4 after the meeting,
  before `rigger validate`.`

S3. `spec-preflight`, the heading of Step 4.
- Old: `## Step 4: resolve, record, re-run`
- New: `## Step 4: table, settle, record`

S4. `spec-preflight`, Step 4, item 1.
- Old: `Close every BLOCKING finding in Design or Global constraints. Once a run has built code,
  never edit a criterion. Before any run, a criterion rewrite is allowed, and Steps 1-3 then run
  again from the top.`
- New: `Table every line the critique printed in the spec's meeting (the `spec-meeting` skill), as
  printed. Do not answer one in the text yourself. Once a run has built code, never edit a
  criterion. Before any run the meeting may settle a criterion rewrite, and Steps 1 and 2 are then
  walked again over what changed.`

S5. `spec-preflight`, Step 4, item 2.
- Old: `Run `rigger critique <spec>` on the amended text until it returns no BLOCKING finding. Close
  or record each NON-BLOCKING one.`
- New: `When the meeting has changed the text, run `rigger critique <spec>` on the settled text.
  Never run it on a text the meeting has not settled.`

S6. `spec-preflight`, Step 4, item 3, its sentence before the command.
- Old: `Close a BLOCKING finding you judge wrong, or already decided, with a recorded resolution
  instead of a text change (`<ids>` are the quoted finding ids):`
- New: `Close a finding with a recorded resolution instead of a text change in three cases only:
  the seats of the meeting call it pedantic; the meeting settles that the text stands as it is; or
  a decision recorded before it already answers it and the seats agree that it does (`<ids>` are
  the quoted finding ids):`

S7. `spec-preflight`, "Mid-run amendment", item 1.
- Old: `Amend Design and Global constraints only; a criterion edit orphans the live run, and a
  plan-critique stop is closed by critiquing the amended spec (`rigger critique <spec>`), then
  relaunching on it, which begins a new run.`
- New: `Take the defect to the spec's meeting (the `spec-meeting` skill) and amend Design and
  Global constraints only, to what it settles; a criterion edit orphans the live run, and a
  plan-critique stop is closed by critiquing the amended spec (`rigger critique <spec>`), then
  relaunching on it, which begins a new run.`

S8. `planning-a-spec`, step 7, its first sentence; and `rigger-resume-a-run`, one clause.
- Old: `**7. Preflight, then launch.** Run the `spec-preflight` skill and, under a workflow with a
  critic, `rigger critique <spec>` before launch.`
- New: `**7. Preflight, the meeting, then launch.** Walk `spec-preflight` Steps 1 and 2, hold the
  spec's meeting with the `spec-meeting` skill, then finish `spec-preflight`: under a workflow with
  a critic, `rigger critique <spec>` on the settled text before launch.`
- Old: `amend the spec, critique it with `rigger critique <spec>`, then relaunch on it`
- New: `take the defect to the spec's meeting (the `spec-meeting` skill), amend the spec to what it
  settles, critique it with `rigger critique <spec>`, then relaunch on it`

S9. The working discipline (`crates/rigger-domain/src/instructions/working-discipline.md`): a new
paragraph of its own, directly before the paragraph that opens "A finding blocks the change only
when it is a real flaw of that kind and is one of three classes".
- New: `No pedantry. Before you raise a point, in a review, a critique or a meeting, ask yourself
  whether it is substantive or pedantic: is it a real flaw that prevents the implementation of the
  intent, or a point without substance that has no real effect on what will be built? If it is
  pedantic, drop it.`

S10. This project's questioner (`.rigger/agents/questioner.md:41`).
- Old: `A question is BLOCKING only when the builders could not start without its answer, or would
  start and build the wrong thing: the first and third cases above always, the second and fourth
  when the situation is one a person will meet in ordinary use. Every other question is
  NON-BLOCKING.`
- New: `A question is BLOCKING only when the builders could not start without its answer, or would
  start and build the wrong thing. Every other question is NON-BLOCKING.`

## The skill's text

````markdown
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
   pedantic: a real flaw that prevents the implementation of the intent, or a point without
   substance that has no real effect on what will be built. It drops the point if it is pedantic. A
   pedantic point never blocks and never holds a spec, a meeting or a run: the builder settles it
   and names it in the hand-back. The author may not call a seat's point pedantic alone. Another
   seat has to agree.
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
| You are about to write into the text an answer no seat gave | Table it as a question |
| You are about to tell one seat something the others have not read | Put it in the record |
| A seat answers only the chair, round after round | Ask it who it is answering |
| Each new reader finds less, and narrower | Ask the seats whether what is left is pedantry |

## Anti-move

Do not answer a critic's findings in the text and run the critic again. That is the loop this skill
replaces: it reads as progress and each pass finds a new case.
````

## Out

- A meeting carried by rigger, with seats, remarks and a record of its own: spec 204.
- Any check that a meeting was held, and any change to what `rigger run` or `rigger critique`
  requires or does with a line.
- Whether `rigger critique` is kept, changed or replaced for specs.
- The critic `rigger setup` writes into a new project, and any other persona: the working
  discipline reaches them all.
- The other places that tell an author to amend a spec during a run (`planning-a-spec`'s "Amending
  mid-run", `rigger-diagnose-churn`, the planning field guide): left as they are.
- The rule for which finding blocks a change to code, which stays as it is.
