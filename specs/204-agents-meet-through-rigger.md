# 204: Agents meet through rigger

## Goal

Agents meet through rigger. Whoever calls a meeting puts a text on the table and seats who matters.
A participant speaks by sending a remark through rigger, the others hear it through rigger, and it
is on record the moment it is said. They ask and answer each other by name until nobody has a
question. The author settles each point and may change the text. Someone new is seated with the text
alone, to test it. A conversation held somewhere else and copied in afterwards is not a meeting.

A person can follow a meeting as it happens because the console page is only a window on this
(`docs/design/console-intent.md`, "A meeting on a spec"). This text delivers the meeting and its
record, and draws nothing. It serves "Understanding" (a person sees how a point was settled, for what
reason, and who still disagreed), "One record" (what was said is the record, not a copy of it), "A
shared mind" (every seat hears the same words) and "A goal becomes finished work" (nobody wakes a
participant or carries its words by hand) (`docs/vision.md`).

This runs after spec 203 and uses what it built: how an agent is told something while it works, what
a host can and cannot be told, the masking of credentials, and what a ruling is.

## What exists today

- rigger has no meeting, seat or remark. This rests on a word search of the code.
- Before a run a spec is judged by one critic, pass after pass (`src/cli/critique.rs:167`). No agent
  in it speaks to another.
- Meetings so far were run by hand: a shared file each participant appended to under written rules, a
  roster in a second file, and an orchestrator that woke each participant for its turn. Remarks
  crossed without the file showing it, a question could go unanswered unnoticed, and none of it is
  on rigger's record.
- A session's raw file is removed when its run is torn down, and no store holds what an agent wrote
  (`specs/99-the-agents-session-is-in-the-log.md:5-12`, `crates/rigger-dash/src/dash.rs:1280`).
- The interface every host sits behind starts an agent and waits for its end
  (`crates/rigger-domain/src/agent.rs:371`).
- Not verified: how a session rigger did not start, such as the orchestrator's own, could be told
  anything.

## Constraints

- Whoever calls a meeting is its **chair**. Nothing requires that to be the orchestrator. The
  **author** is whoever owns the text, named when the meeting starts. They may be the same.
- Which command starts a meeting is the builder's to name in the hand-back.
- A remark is never a decision, and spec 203 does not deliver remarks.
- A remark is a record and never changes, whatever later happens to the session it came from. Nothing
  here reads a session. The one exception is in `docs/design/console-intent.md` and is not built here.
- A name on a remark is what was claimed, not proof. What an agent says from any seat is a view to be
  weighed, never a ruling, as spec 203 defines one. "Every seat has nothing to add" says what was
  recorded for each seat, not that each agreed.
- A meeting held in a run belongs to that run. One held before any run belongs to the goal.
- rigger stays agnostic to which host runs a seat; what a meeting needs from a host sits behind the
  host interface.
- The event log's vocabulary stays closed: no event type is added, and each new fact rides an existing
  type as a status or a meta key (`.rigger/gates/content.sh:27`).
- Nothing assumes a language, a workflow or an operating system. No command, flag or config key is
  added unless a criterion cannot be met without one, and then the hand-back names it.

## Done when

Each piece lands on the ones before it. The lines under a piece are what a tester checks.

- [ ] A meeting is started on a text with named seats, and a project that holds none is unchanged.
  - A meeting is started by naming the text, its author and, for each seat, its name and who sits in
    it; the record shows these from the first remark.
  - The text on the table can be any text, a short ticket that is no spec file included.
  - The record says of each seat whether an agent or a person sits in it.
  - Every participant is told before its first remark that what it says is kept, cannot be withdrawn,
    and is told to every seat at once.
  - A run of a project that holds no meeting gains no record, no prompt text and no step from this
    spec, held against the same run on the version before it.
  - An agent that is in no meeting is offered no way to speak in one.
- [ ] A participant speaks by sending a remark through rigger, and every other seat is told it.
  - A remark can be read on the record, with its seat's name and when, before any other seat is told
    of it.
  - Each seat is told every remark made since it last spoke, in order, with who made it, without a
    shared file and without anyone waking it.
  - A seat that is at work is told a remark before its next action.
  - A seat at work on a piece is told a remark marked as a remark of that meeting, so it cannot be
    taken for a decision.
  - A remark addressed to a seat by name reaches that seat marked as addressed to it.
  - Several seats may speak at once: a remark goes on record as sent, and is never held back or
    refused because others spoke meanwhile.
  - Each remark shows which earlier remarks its speaker had not yet been told when it was sent.
  - A remark on record reads the same after the session that made it is compacted, continued or
    removed.
  - Each credential on rigger's own list (spec 203) is masked in a remark before it is recorded and before it is told.
  - What an agent says from an owner's seat is never listed, told or counted as the owner's ruling.
- [ ] Questions stay open until answered, and the author's settlements and changes to the text are on
  record with their reasons.
  - A remark is a question when its speaker marks it one, and stays open until its asker says it is
    answered or a settlement of the chair closes it.
  - The open questions of a meeting can be listed at any time, each with who asked whom.
  - A settlement says what is being agreed to, the author's reason, and who still disagrees.
  - A settlement may cite a ruling; the ruling stays a record of its own, and no remark is one.
  - The author may change the text more than once; each change is on record and points to its
    settlement.
  - After a change to the text, each seat is given what changed and where the text is, with its
    turn.
  - An objection that was turned down stays readable with the settlement that turned it down.
- [ ] A meeting ends when every seat has nothing to add or its chair closes it, and a silent seat
  never reads as agreement.
  - "Nothing to add" is a turn on record, and it stands until a remark addresses that seat or the
    text changes; after either, that seat owes a turn again.
  - The meeting ends when every seat's "nothing to add" stands, and the record shows that point.
  - The chair can close a meeting at any time; it then reads as closed by the chair, with each
    question still open listed.
  - A seat the meeting waits for shows as waited for, and since when.
  - No seat is ever passed over without the chair's act on record, whether going on without it or
    seating another; rigger never takes a slow seat for a dead one.
  - A seat passed over reads as not heard, never as having agreed.
- [ ] Anyone can join a meeting under way, whoever they are and whatever host they sit on.
  - Anyone can be seated at any time, a second of a role already seated included; the chair says
    whether they are given what was said before, and the record shows which.
  - Someone seated to test the text is given the text as it stands and nothing said before.
  - Whoever called the meeting is told each remark as any seat is, without asking, when rigger did
    not start their session too.
  - rigger never starts a session to speak for a caller that was already running; if that caller
    cannot be reached, its seat shows as waited for since then, and nobody speaks in its name.
  - A seat need not stay alive: on any host, a host that only starts an agent and waits for its end
    included, rigger starts or continues it for its turn, and it takes every turn.
  - The seats of one meeting can sit on different hosts.
- [ ] A finished meeting can be read whole at the terminal.
  - It reads in the order things were said, with seats, questions, settlements and changes to the
    text as recorded.
- [ ] AWAITING THE OWNER'S RULING, remove if refused: a person following a meeting can speak in it.
  - That remark is marked as a person's.
  - It is a remark like any other and not a ruling.

## Out

- The console page that shows a meeting, and striking text from the record: the console's work.
- Following a meeting live at the terminal. The page is the window, and the caller is told anyway.
- Whether a meeting replaces the critique that `rigger run` asks for before it starts. Not decided
  here; nothing changes what a run refuses.
- Who should be seated for a given text, and what each seat should ask. The chair says.
- Holding a remark back until its speaker has heard what was said meanwhile.
- Meetings already held by hand. They are not brought onto the record.
- Keeping a session after its run is torn down: `docs/design/console-intent.md`, "An agent's session
  and the record are two things".
