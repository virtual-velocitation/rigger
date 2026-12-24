# 130: Wrong code stops a change

## Goal

Wrong code stops a change whether or not a criterion names what is wrong. Afterwards:

- a builder is sent back for wrong code its change made while the code is fresh, in place of the
  check-in, the stage that repairs a run's notes on the merged result, finding it later without knowing
  what was meant;
- a reviewer who finds wrong code that no criterion names knows it stops the change, knows what it must
  show, and knows which code and which criterion are this builder's;
- the check-in's notes hold no wrong code the run's own changes were found to have made;
- whoever decides on more attempts for a builder can see when a round was spent on something review had
  missed.

This serves "The declared process is enforced, whatever it is" (`docs/vision.md`): a person can rely on
work they did not watch because wrong code cannot pass as a note.

This runs after spec 200, which corrects the task text that tells a reviewer to judge against the
criterion alone, after spec 201, which gives a doubt about a spec somewhere to go, and after the second
of the later slices spec 201 names in its Out, which says whose a defect is.

## What exists today

- The review rule stops a change for wrong code, an unmet criterion, or a missing test for a behaviour a
  criterion names; every other finding is a note
  (`crates/rigger-domain/src/instructions/working-discipline.md:114-118`). It does not say that wrong
  code needs no criterion, what a reviewer must show, whose unmet criterion counts, or what to do with
  code that was already wrong.
- From the second round, a finding outside what the round changed stops the change only when the verdict
  marks it a correctness defect (`crates/rigger-conductor/src/conductor.rs:9159`,
  `crates/rigger-conductor/src/prompt_surface.rs:315`). Any other becomes a lesson for the operator
  (`crates/rigger-conductor/src/conductor/review.rs:711`).
- This project's final reviewer marks every finding of the three kinds that way, so each stops a change
  in any round (`.rigger/agents/adjudicator.md:31`). That is this project's own file: rigger's texts
  leave it to the reviewer whether an unmet criterion or a missing test is a correctness defect
  (`crates/rigger-conductor/src/prompt_surface.rs:149`).
- A rejection records what must be fixed, in which file, whether it is a correctness defect, and its
  pattern (`crates/rigger-domain/src/ledger.rs:171`). Nothing records in which round the defect was first
  there, and a later round's reviewer is told only the commit the round before it judged
  (`crates/rigger-conductor/src/prompt_surface.rs:295`).
  A builder that runs out of attempts is reported as out of attempts
  (`crates/rigger-domain/src/ledger.rs:490`), whatever the rounds were spent on.

## Constraints

- **Wrong code** breaks something, or makes a stated promise about what the code does false. The promise
  may be the spec's, a project rule's or the change's own. "I would have built it differently" is not
  wrong code.
- Whether a defect is the builder's or a doubt about the spec, a promise not built included, is decided
  by the test that slice gives.
- The reviewer states the round a defect was first there. It is looked up, never a guess about who should
  have noticed.
- Every text rigger ships or this project gives its agents that restates the review rule agrees with it.
- A builder's attempts are counted as today.
- The event log's vocabulary stays closed: no event type is added, and each new fact rides an existing
  type as a status or a meta key (`.rigger/gates/content.sh:27`).
- Nothing assumes a language, a workflow or an operating system. A workflow may have no check-in.
- No command, flag or config key is added unless a criterion cannot be met without one, and then the
  hand-back names it.
- A session continued across a change of binary keeps the turns it already holds; only a text the new
  binary builds carries the new words.

## Done when

- [ ] The review rule tells a reviewer that wrong code stops a change whether or not a criterion names
  what is wrong, and that the reviewer must show what breaks or which stated promise is false.
  A function documented "doubles every element" that silently limits large numbers is stopped. So is a
  retired cache whose old directory stays behind on an upgraded machine. A preference is a note.
- [ ] The review rule says whose unmet criterion stops a change: the unit's own, and where a criterion
  was split between units, only the part that is this unit's.
- [ ] The review rule tells a reviewer that code the change broke is the builder's, in any file, and that
  code already wrong on the tree the change started from does not stop it.
  Code that was already wrong is recorded as a finding against that code and, where the workflow has a
  check-in, reaches it as a note.
- [ ] Wrong code the change made, the unit's own unmet criterion, and a missing test for a behaviour that
  criterion names each stop the change in any review round.
  It does not matter whether the round changed that code, or how many earlier rounds missed it.
- [ ] A later round's reviewer is shown where the change stood when each earlier round ended.
- [ ] When a later round stops a change for something an earlier round's change already held, the record
  names the earliest round that held it, and reads as a miss in review.
  Whoever decides on more attempts for a builder that has run out reads this beside the rejection.

## Out

- Doubts about a spec and who answers them: spec 201. A piece that waits for an answer: spec 202.
- The task text that calls the criterion an agent's "whole contract", and the principle that bounds what
  is built: spec 200.
- How the check-in handles a note, and how many attempts a builder has.
- How a spec or a plan is judged before work starts.
- Judging again the notes and verdicts of runs from before this.
