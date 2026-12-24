# 201: A doubt about a spec reaches its author

## Goal

An agent that doubts its spec, or cannot tell what it means, asks. The question reaches the
orchestrator without anyone carrying it, is answered on record, and the agents that start afterwards
work by the answer. A later run of the same spec does not ask it again.

This is the one road for what `docs/design/console-intent.md` calls a question about the goal, so no
other piece builds a second. It serves "A shared mind" (`docs/vision.md`): what one agent asked and
was told, every later one knows.

It runs after spec 200, whose built-in section "The whole spec" tells every agent to record a
question about its spec. This gives that instruction its road, and tells agents nothing new about
when to ask.

It is the channel and nothing else. A question here holds no work back; the later slices named in
Out say what it does to the work.

## What exists today

- A builder's task shows how to record a decision
  (`crates/rigger-conductor/src/prompt_surface.rs:13`); only a reviewer's shows how to record a
  finding (`:181`). No text says where a question goes, and nothing marks one answered.
- Nobody is told of a question. The watch reports none (`crates/rigger-domain/src/watch.rs:162`); a
  person finds one by looking through the records (`src/cli/observe.rs:639`).
- The list of what is owed refuses what an agent of a run writes to it
  (`crates/rigger-domain/src/obligations.rs:170`), and what stays in it past the project's age bound
  is marked overdue and raised in the watch (`crates/rigger-domain/src/watch.rs:189`).
- The hand-over of a finished run names no open question
  (`crates/rigger-domain/src/ledger.rs:1027`).

## Constraints

- A question belongs to its **spec**, the file a run is started from, and not to a run. It stays
  under the path of the spec it was raised on, and readable there, when the spec's text is changed.
  A run started with no spec has nothing to ask about, and its agents are shown no way to ask.
- A question is **open** until an answer stands. "I don't know" settles nothing, though
  `docs/design/console-intent.md` lists it among what an owner may say.
- A question holds nothing, and changes nothing a builder, a review or the check-in does. It is not
  a finding: it stops no change and is no note for the check-in. What an agent works by is an
  answer.
- Everyone who answers counts alike here, and so does an answer with no name. A name is what was
  claimed, not proof.
- Where a line says an agent is told or shown something, that is what is checked, not that it obeys.
- The event log's vocabulary stays closed: no event type is added, and each new fact rides an
  existing type as a status or a meta key (`.rigger/gates/content.sh:27`).
- Nothing assumes a language, a workflow or an operating system. No command, flag or config key is
  added unless a criterion cannot be met without one, and then the hand-back names it.

## Done when

Each piece lands on the ones before it. The lines under a piece are what a tester checks.

- [ ] Every agent a run starts on a spec, and the orchestrator, can raise a question about it in
  one way.
  - The same one way is shown to the planner, the plan's critics, builders and test authors,
    reviewers, the agent that gives the final verdict, the agent that resolves a merge conflict, and
    the check-in.
  - The orchestrator raises one the same way at the terminal, whether or not a run is live.
  - A question says which spec it is about, quotes the words it is about, gives the choices and what
    each leads to, and recommends one. One that lacks any of these is refused, and the refusal says
    which. The quoted words are recorded as given and are not checked against any copy of the spec.
  - It reads with who asked, when, and on which piece where there was one.
- [ ] A question shows from the moment it is raised, to whoever can answer it and whoever works on
  its spec.
  - Every open question shows in the list of what is owed, with its spec and its age.
  - It is never marked or raised as overdue, there or in the watch.
  - The watch of a run shows every open question about that run's spec, from any run.
  - Every place that says a run's work is ready to merge, today's dashboard page included, names
    every question still open about that spec, from any run, or says "none". For a run started with
    no spec it says nothing about questions.
  - Every agent started on a spec is shown the questions already asked about it, from any run, and
    told not to repeat one.
  - rigger joins no questions: a second one about the same words shows as a question of its own.
- [ ] A question is answered on record, and whoever starts on that spec afterwards works by the
  answer.
  - The orchestrator, or a person, answers at the terminal, and the answer names its question.
    An answer is one of the choices or the answerer's own words; either settles that question and no
    other.
  - An answer recorded by an agent working in a run is refused, whatever name it gives, and the
    question stays open.
  - An answer given with no name is taken, and reads "no name given".
  - The latest answer stands, and an earlier one shows as replaced.
  - "I don't know" is recorded, and an open question stays open and shows that it was said, by whom
    and when. It never replaces an answer that stands: it shows beside it, and the question stays
    settled.
  - Whoever raised a question, or reads the run, can see whether it is answered, by whom, when and
    how.
  - Every agent started on that spec after an answer, in this run or a later one, is given the
    answer that stands and told to work and judge by it. A new attempt and a session continued both
    count as a start. The critic that reads a spec before a run is given the questions already asked
    about that spec and the answers that stand, and is told not to ask one again; its own questions
    stay in its critique, as today.

## Out

What a question does to the work comes in three later slices, each landing on the one before:

1. A piece waits for its answer: what holds a piece, which piece waits, and how an answer sets it
   going. This is spec 202, which is to be rewritten for it.
2. What the builder, the review rule and the check-in do with a question: when to stop and ask,
   whose a defect is when the spec is at fault, and what the check-in leaves alone.
3. A question becomes the owner's: how the orchestrator hands it over, the allowed times, whose
   question it is after "I don't know", and the owner's answer standing over the orchestrator's.

Also out:

- Telling an answer to an agent already at work: spec 203.
- The new console's own views of questions, and answering one on a page.
- Carrying questions to a spec that is renamed. They stay under the path they were raised on.
- Refusing to merge while a question is open. It is shown; whoever merges decides.
- Changing work that has already landed because of an answer: new work, for the orchestrator.
