# 202: A piece waits for its answer

## Goal

Some questions must be answered before a piece of work can land. Afterwards that piece and
what needs it wait, whoever looks at it sees the question it waits for, and the answer sets it going.

- A builder who cannot tell what to build stops and asks, and does not guess.
- Work that would do harm no one can undo does not land until someone outside the run has answered.
- The orchestrator answers once. There is no second act to forget, and the builder loses no attempt.

Waiting has a cost: a run's closing work starts only when every piece has landed, so one waiting piece
holds the whole run's finish. That is why only two reasons make a piece wait.

This serves "A goal becomes finished work" (`docs/vision.md`): a person is brought in only for what truly
needs one, and the work goes on as soon as they answer. It runs after spec 201, which gives questions
their road, and adds no other.

## What exists today

A piece handed back, "escalated (awaiting a human)", is the state a waiting piece uses. Only it and what
needs it stop, its branch is kept, and the watch reports it (`crates/rigger-domain/src/watch.rs:565`).
Every other way work stops differs. Paths starting with `conductor` are under
`crates/rigger-conductor/src/`.

| What stops | Where | Is it a piece waiting for an answer? |
|---|---|---|
| A piece handed back | `crates/rigger-domain/src/blocker.rs:108` | Yes, but for its reason |
| A run held at the terminal | `src/cli/hold.rs:13` | No: the whole run |
| A run held for an outage | `crates/rigger-conductor/src/hold_controller.rs:25` | No: the whole run, until a probe passes |
| A run held on a fault of its own | `conductor.rs:2990` | No: the whole run |
| A pause the workflow declares | `conductor.rs:4600` | No: before any work, and nothing answers it |
| A plan refused | `conductor/planning.rs:485`, `:319` | No: no piece has started |
| A criterion no piece covers | `conductor.rs:4240` | No: the whole run |
| A definition that changed | `src/cli/run.rs:167` | No: the start is refused |
| A piece that needs another | `crates/rigger-domain/src/wave.rs:538` | No: it waits for work |
| A launch with no result yet | `conductor/faults.rs:6` | No: it waits for an agent |
| A stage set not to merge | `conductor.rs:11262` | No: it never lands |

- Today a piece of work is handed back only for using up its attempts
  (`crates/rigger-conductor/src/conductor/attempts.rs:171`), and reads so.
- Resuming one is an act of its own (`src/cli/run.rs:428`), and it goes on only at the run's next start
  (`crates/rigger-conductor/src/conductor.rs:3220`). A resume grants at least one attempt and sets the
  limit to those used plus the grant (`crates/rigger-domain/src/ledger.rs:940`), so extra attempts given
  earlier can be lost. It hands even an approved piece back to its builder
  (`crates/rigger-domain/src/ledger.rs:939`).

## Constraints

- A piece that waits is a piece handed back: no new kind of stop.
- **Harm that cannot be undone** is harm to whoever the work has already reached: lost data, or something
  a user already received. That the code could be changed back does not matter.
- Whoever raises the question says which of the two reasons it gives. A claim of harm on work that a final
  verdict judges stands only if that verdict upholds it. Otherwise it stands as raised, and so does one
  from a builder who stops before building.
- The allowed time and the taking of a matter are the ones every other matter has, as
  `docs/design/console-intent.md` says. If no other piece has brought them yet, this one brings them for
  questions, with rigger's own number for the time.
- Where a criterion says an agent is told something, that is what is checked, not that it obeys.
- The event log's vocabulary stays closed: no event type is added, and each new fact rides an existing
  type as a status or a meta key (`.rigger/gates/content.sh:27`).
- Nothing assumes a language, a workflow or an operating system. No command, flag or config key is added
  unless a criterion cannot be met without one, and then the hand-back names it.
- A session continued across a change of binary keeps the turns it already holds.

## Done when

- [ ] A piece does not land before the answer when its builder says it cannot tell what to build, or when
  a claim stands that what was asked for does harm that cannot be undone.
- [ ] A question that gives neither reason never holds a piece, a reviewer's who cannot tell what a person
  should observe included.
- [ ] A builder who cannot tell what to build is told to build the clear part first, then ask.
- [ ] A builder asked for harm that cannot be undone is told to ask before building it.
- [ ] A builder is told that asking for one of these two reasons and then stopping is a proper ending.
- [ ] Work a builder stops on in order to ask is not reviewed as finished.
- [ ] A waiting piece reads as handed back for its question, never as out of attempts, and wherever it is
  shown the question shows with it.
- [ ] Wherever a question shows, it says whether work waits on it.
- [ ] A question that work waits on and nobody has taken up reads as the owner's when its allowed time is
  up.
- [ ] An answer to a question that holds a piece says whether the piece may go on: as asked, without the
  part in doubt, or with something else instead. One that does not say so leaves the piece waiting.
- [ ] When the owner answers "I don't know" and a piece waits, the owner is shown that "leave that out"
  would let it go on.
- [ ] An answer that lets a piece go on sets it going, with no second act, once no other question holds it.
- [ ] While a piece waits on more than one question, whoever looks at it sees which are left.
- [ ] When the run has stopped by the time such an answer comes, the answer starts it, or says plainly
  that it did not and what will.
- [ ] A piece that goes on after an answer has as many attempts left as before it waited, extra ones
  given earlier included, and reads as answered and by whom, not as granted attempts.
- [ ] The builder and the reviewers of a piece that goes on are given the answer to work under.
- [ ] A piece already approved that waited on harm lands without another round when answered "as asked".

## Out

- How a question is raised, who it goes to, and where it shows when no work waits on it: spec 201.
- Showing or answering a question on the page. Here both are done at the terminal.
- An existing defect, owed separately: the checks a workflow leaves to the end of a run can run while a
  piece is still handed back, and that result is kept once it lands
  (`crates/rigger-conductor/src/conductor.rs:3505`, `crates/rigger-conductor/src/conductor/gates.rs:673`).
- How resuming a piece that is out of attempts works.
