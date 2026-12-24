# 201: A doubt about a spec reaches its author

## Goal

A question about the goal is raised by the agent that meets it, reaches whoever can answer, and comes
back answered. A **doubt about a spec** is such a question: it faults what the spec asks for, or leaves
out, and not how the work met it.

- A builder or a reviewer can say a spec looks wrong without a builder being sent back for it.
- The check-in, the stage that repairs a run's notes on the merged result, does not undo what is in question.
- The orchestrator is told while the run goes on; the owner, only for what needs them.

This is the one road for what `docs/design/console-intent.md` calls a question about the goal, so no
other piece builds a second. A later console piece shows these on the page and lets the owner answer
there. It serves "A goal becomes finished work" (`docs/vision.md`): a person is brought in only for what
truly needs one.

Nothing here makes a piece of work wait. Spec 202, which runs after this one, does that.

## What exists today

- A finding stops a change or is a note
  (`crates/rigger-domain/src/instructions/working-discipline.md:114-118`). The check-in is given every
  upheld finding of a piece that landed, as an id, places and text
  (`crates/rigger-domain/src/review.rs:798`), and told to fix each one still true
  (`crates/rigger-conductor/src/prompt_surface.rs:114`), on its first attempt only
  (`crates/rigger-conductor/src/conductor.rs:5474`).
- A builder's task shows how to record a decision (`crates/rigger-conductor/src/prompt_surface.rs:13`);
  only a reviewer's shows how to record a finding (`crates/rigger-conductor/src/prompt_surface.rs:181`).
  This project tells them to record a question when a spec is unclear
  (`.rigger/instructions/30-the-whole-spec.md:14`); no text says where it goes.
- Nobody is told of a question. The watch reports no finding (`crates/rigger-domain/src/watch.rs:162`);
  a person finds one by looking (`src/cli/observe.rs:639`). None is marked answered. The list of what is
  owed takes nothing from an agent of a run (`crates/rigger-domain/src/obligations.rs:170`).
- The hand-over of a finished run names no open question (`crates/rigger-domain/src/ledger.rs:1027`).

## Constraints

- **What the spec asks for** is the whole spec: criterion, the design it points to, goal, constraints.
- Who a question goes to, when it becomes the owner's, and what an answer can be are as
  `docs/design/console-intent.md` says under "A question about the goal". No agent working in the run
  answers one. A name on an answer is what was claimed, not proof.
- In a review with a final verdict, that verdict decides whether a reviewer's doubt stands, as for any
  finding. Any other doubt stands as raised.
- Where a criterion says an agent is told or shown something, that is what is checked, not that it obeys.
- The event log's vocabulary stays closed: no event type is added, and each new fact rides an existing
  type as a status or a meta key (`.rigger/gates/content.sh:27`).
- Nothing assumes a language, a workflow or an operating system. No command, flag or config key is added
  unless a criterion cannot be met without one, and then the hand-back names it.
- A session continued across a change of binary keeps the turns it already holds.

## Done when

- [ ] The review rule gives one test of whose defect a finding is: what is true once the change lands,
  and could the builder repair it and still do what the spec asks for, in its words?
  It is the builder's when the change does what a constraint forbids, or leaves something broken or
  false, and no words of the spec forbid the repair. A dashboard that breaks when a criterion removes a
  field, but could work without the field, is the builder's. It is a doubt when the reviewer can quote
  words that forbid the repair, or when the spec promises something that is simply not built, no
  criterion carries it, and nothing is worse than before.
- [ ] The review rule says a criterion that asks for what a project-wide rule forbids is a doubt.
- [ ] A doubt never sends a builder back and never appears among the check-in's notes.
- [ ] The task of every builder and every reviewer shows the same one way to raise a question.
- [ ] A builder told to build something clear that looks wrong is told to raise a doubt and build it as
  asked.
- [ ] A builder or reviewer who sees a promise in the goal that no criterion carries is told to raise a
  doubt; no piece is stopped for leaving it out, and none builds it unasked.
- [ ] An agent that cannot tell from the spec what a person should observe is told to ask, and told that
  choosing how to build something is not a question.
  A reviewer who cannot tell, where the builder could and built it, is told to judge the code on what
  the spec does say.
- [ ] From the moment a question is raised, it shows in the list of what is owed and in the watch of the
  run.
  It says who asks, on which piece, the words of the spec it concerns, the harm if any, the choices and
  what each leads to, and a recommendation.
- [ ] The question reads as the owner's at once when the orchestrator says only the owner can know, or
  answers "I don't know".
- [ ] A question that no work waits on never becomes the owner's by time.
- [ ] The orchestrator's own question about the goal reads as the owner's from the start.
- [ ] An answer names the question it answers.
- [ ] Whoever raised a question, or reads the run, can see whether it is answered, by whom, when and how.
- [ ] On every attempt the check-in is shown each open doubt, marked as not its to fix, and each answered
  one with its answer, and is told to leave behaviour under an open doubt as it is.
- [ ] The check-in is told to raise a doubt, and leave the code as it is, when repairing code that was
  already wrong would change what a spec asked for.
- [ ] Whoever reads that a run's work is ready to merge sees there every question still open, or "none".

## Out

- A piece that waits for an answer, and going on after one: spec 202.
- Which findings stop a change, and in which round: spec 130.
- Showing or answering a question on the page. Here both are done at the terminal.
- Refusing to merge while a question is open. It is shown; whoever merges decides.
- Changing a piece that has landed because an answer changed the spec: new work, for the orchestrator.
- How a spec or a plan is judged before work starts, and questions from runs before this.
