# 202: A piece waits for its answer

## Goal

Some questions must be answered before a piece of work can land. Such a question holds the piece: it
waits, whoever looks at it sees the question it waits for, and the answer sets it going. A piece is
built as asked, or it waits. It never lands on a guess, and waiting costs its builder nothing.

rigger reads nothing into an answer. An answer settles its question, and the piece then goes back to
whoever does its work, with the answer in hand, whatever it says.

Waiting has a cost for the run: its closing work starts only when every piece has landed, so one
waiting piece holds the whole run's finish. That is why only three things hold a piece, and each
must be shown.

This serves "A goal becomes finished work" (`docs/vision.md`): a person is brought in only for what
truly needs one, and the work goes on as soon as they answer.

It runs after spec 201, which gives questions and answers their road, and adds no other. Spec 201
says a question holds nothing; this says which ones do.

## What exists today

A piece handed back, "escalated (awaiting a human)", is the state a waiting piece uses. Only it and
what needs it stop, its branch is kept, and the watch reports it
(`crates/rigger-domain/src/watch.rs:574`). Every other way work stops differs. Paths starting with
`conductor` or `hold` are under `crates/rigger-conductor/src/`.

| What stops | Where | Is it a piece waiting for an answer? |
|---|---|---|
| A piece handed back | `crates/rigger-domain/src/blocker.rs:108` | Yes, but for its reason |
| A run held at the terminal | `src/cli/hold.rs:13` | No: the whole run |
| A run held for an outage | `hold_controller.rs:25` | No: the whole run, until a probe passes |
| A run held on a fault of its own | `conductor.rs:2990` | No: the whole run |
| A pause the workflow declares | `conductor.rs:4600` | No: before any work; nothing answers it |
| A plan refused | `conductor/planning.rs:473`, `:310` | No: no piece has started |
| A criterion no piece covers | `conductor.rs:4258` | No: the whole run |
| A definition that changed | `src/cli/run.rs:168` | No: the start is refused |
| A piece that needs another | `crates/rigger-domain/src/wave.rs:538` | No: it waits for work |
| A launch with no result yet | `conductor/faults.rs:6` | No: it waits for an agent |
| A stage set not to merge | `conductor.rs:11253` | No: it never lands |

- Today a piece of work is handed back for using up its attempts (`conductor/attempts.rs:171`), or
  when every lane of a group built in parallel loses (`conductor.rs:6647`), and reads so.
- A piece can be built by a group in parallel (`conductor.rs:6154`). Every lane finishes building
  before any is checked, the lanes are judged one after another, the first to pass its checks and
  review goes to land, and the others are dropped only once it has landed. A group handed back and
  resumed goes in again on fresh trees (`src/cli/run.rs:427`).
- Resuming one is an act of its own (`src/cli/run.rs:429`), and it goes on only when the run next
  reads its log, at a start or after a release (`conductor.rs:3145`). A resume grants at least one
  attempt and sets the limit to those used plus the grant
  (`crates/rigger-domain/src/ledger.rs:955`). That loses nothing today, when only a piece with no
  attempt left is resumed, and would lose extra attempts given earlier to a piece handed back with
  some left. It hands even an approved piece back to its builder
  (`crates/rigger-domain/src/ledger.rs:954`).
- A run that is going does not see a piece resumed meanwhile. A run that ends with nothing left to
  do, pieces handed back included, is started again only by a new `rigger run`
  (`src/cli/relaunch.rs:16`).
- A run that ends on a fault of its own holds itself for the orchestrator. Nothing starts a held run
  but a release (`src/cli/relaunch.rs:653`), and when the same fault holds it again after a release,
  the hold becomes a person's (`crates/rigger-store-sqlite/src/run_store.rs:404`).

## Constraints

- Three things hold a piece, and whoever claims one shows it:
  - **A contradiction**: a criterion's words against the spec's goal, constraints or Out, or against
    a project-wide rule; or words that force the change to leave something broken or false. The
    claim quotes both texts and says where each stands, or quotes the words that force the break.
  - **Harm that cannot be undone**: lost data, or something a user already received. It is judged as
    if the run's work were merged and in its users' hands. That the code could be changed back does
    not matter. The claim names the harm.
  - **Unclear words**: their readings differ in what a person would see, and nothing in the spec or
    what it cites settles which is meant. The claim quotes the words and gives the readings.
- Any agent working on a piece can claim a contradiction or harm on it, and so can the orchestrator,
  naming the piece. Only the piece's builders can claim unclear words. Its builders are the agents
  that write its code and its tests in its attempts, and no other. The agent that resolves a merge
  conflict is not one, even when it is the same agent.
- A claim holds the piece its claimant is working on, or the one the orchestrator names, and no
  other. The check-in's own work is such a piece.
- No new kind of stop: a piece that waits is a piece handed back, and a run with nothing left to do
  but wait is a held run.
- Any answer spec 201 takes settles its question. Nothing here refuses an answer or reads what it
  means. "I don't know" is no answer, as spec 201 says.
- Dropping a piece is a change to the spec, never an answer.
- The event log's vocabulary stays closed: no event type is added, and each new fact rides an
  existing type as a status or a meta key (`.rigger/gates/content.sh:27`).
- Nothing assumes a language, a workflow or an operating system. No command, flag or config key is
  added unless a criterion cannot be met without one, and then the hand-back names it.

## Done when

Each piece lands on the ones before it. The lines under a piece are what a tester checks. A line
that opens **Always** is a promise: it holds in every state, the ones this text names and the ones
nobody thought of, and its only exceptions are the ones beside it.

- [ ] A question can claim to hold a piece, and only a claim that shows its ground holds one.
  - A question raised by an agent working on a piece, or by the orchestrator naming one, can carry a
    claim that it holds that piece, by one of the three grounds the constraints give.
  - A claim can also be made on an open question already asked, without asking it a second time.
  - **Always:** a claim that shows its ground holds its piece from the moment it is made. It holds
    nothing in five cases and no other: it does not quote or name what its ground needs; its
    question already had an answer when the claim was made; the piece has landed; it claims
    unclear words and is not from one of the piece's builders; or it was made in an earlier run and
    has not been made again in this one. It is not yet decided in two cases
    and no other: a reviewer's claim, where the review ends in a final verdict, until that verdict;
    and a claim made during a landing with no agent at work, which the next piece of work covers.
  - A claim that holds nothing leaves its question standing as an ordinary one. Quoted words are
    taken as given, as spec 201 takes a question's.
  - Whoever makes a claim that holds nothing is told so at once, with the reason. Whoever makes one
    that is not yet decided is told at once what decides it.
  - The final verdict decides a reviewer's claim, and says so apart from what it makes of the
    builder's own work, which it approves or rejects as today. The claim holds the piece unless the
    verdict turns it down, so a verdict that does not mention the claim leaves it holding. Turned
    down, it holds nothing and the piece goes on as if nobody had claimed. Afterwards the question
    says which it was: upheld, turned down, or not mentioned.
  - A claim about words another piece is built from does not hold that other piece.
  - A hold lasts for the run it was claimed in. In a new run of the spec the question holds nothing
    until an agent working on a piece there, or the orchestrator, claims it for that piece.
  - Wherever a question shows, it says one of three things for each claim on it: the piece it
    holds, that it holds none, or that the claim is not yet decided and what decides it.
- [ ] A piece that a question holds waits, and reads as waiting for that question.
  - **Always:** once a claim stands on a piece, whatever is already under way on the piece finishes,
    and nothing more is started on it, a landing included, even when a verdict approves the
    builder's work. A run of checks is one thing, every check in it included, and so is a review,
    its final verdict included. No review is started after such checks. Where a group builds the
    piece in parallel, every lane's turn under way finishes and none goes on to its checks. The
    agent that would next write the piece's tests is not started. Its only exception is a landing
    under way with no agent at work, which is not stopped. Such a landing goes on only as far as it
    can with no agent: if it meets a conflict that needs one, none is started, the landing ends, and
    the claim holds the piece.
  - A claim made during such a landing is not yet decided until the landing ends. If the piece
    lands, the claim holds nothing, as on any landed piece. If it does not, the claim holds the
    piece and the piece waits. Whoever claims meanwhile is told at once that the piece is landing,
    and that the claim holds only if it does not land.
  - **Always:** what is under way is never dropped. If the run stops before it finishes, it
    finishes whenever that run goes on, a review through to its final verdict. No exceptions.
  - What needs the piece waits with it, and every other piece goes on.
  - A claim costs no attempt, upheld or not. What finishes after a claim counts, or does not, by
    which attempt it is part of, as the next piece of work says. A verdict that approves the work
    and upholds a claim counts nothing, as an approval counts nothing today.
  - The piece reads as handed back for its question, never as out of attempts, and wherever it is
    shown the question shows with it.
  - A piece waiting on a question is no reason for a start to make a new run. Starting the same
    spec again takes up the same run as it would with no piece waiting, and the piece still waits.
  - While a piece waits on more than one question, whoever looks at it sees which are left.
  - Resuming a waiting piece by hand is refused and grants nothing, and the refusal names the
    questions left.
- [ ] In a run that is going, an answer sets a waiting piece going, with no second act.
  - **Always:** every claim that holds a piece leads to one new attempt at the piece with the
    answers in hand, whichever came first, the answer or the claim being decided, whatever the
    answers say, and whether or not the work had been approved. The piece never lands without that
    attempt. It starts when every question that holds the piece has an answer and what was under way
    has finished, without the run being started again. A question whose claim holds nothing keeps
    no piece waiting. No exceptions.
  - The attempt is made by whoever does the piece's work, the check-in itself for the check-in's
    own work.
  - **Always:** a group that builds a piece in parallel comes back as it stood. Every lane still in
    the running goes on from its own work with the answers in hand, and they are judged in the same
    order as before. A lane is out of the running once its checks fail, its review rejects it, its
    builder crashes or it fails to land. Making a claim does not put it out, and nor does a landing
    that a claim stopped. All of them together
    are the one attempt that follows the answer. Its only exception: when no lane is left in the
    running, the whole group goes.
  - **Always:** waiting loses nothing. Each lane goes on from the work it still had when the piece
    began to wait, and from a fresh tree only if that work was gone before then. Its agents are
    shown each question and its answer, whether the work had been approved, and
    whatever was still to repair when the piece began to wait, whoever or whatever found it, a
    failed check included, each lane its own. No exceptions.
  - **Always:** the attempt that follows an answer costs the piece nothing from its start to its
    end, whatever happens in it: a failed check, a rejection, a crash, a new claim. Afterwards the
    piece has the attempts it had before it waited, extra ones given earlier included. It is given
    even to a piece that had no attempt left, one handed back before the claim included, and such a
    piece reads as out of attempts if the attempt fails. If it ends in a new claim, the attempt
    after that answer costs nothing too. Every other attempt counts as it does today: it counts
    when something in it fails, whether or not a claim was made in it, and an attempt in which
    nothing failed is not counted. No exceptions.
  - An attempt that changes nothing goes on to its checks and review like any other, and the same
    work may land once they pass.
  - The piece reads as answered and by whom, not as granted attempts.
  - A question that holds a piece says, wherever it shows, that any answer sends the piece back to
    be worked on, and that dropping the piece means changing the spec and starting a new run.
  - "I don't know" is recorded as spec 201 says, and the piece keeps waiting.
  - A later answer to the same question does not make the piece wait again.
  - Whoever answers a question that holds a piece is told one of two things, never nothing: that
    the piece is going, or what it still waits for, another question or what is under way.
  - Whoever answers a question while a claim on it is not yet decided is told that the answer is
    taken, and the same words the question shows for that claim. If the claim then holds, the new
    attempt follows with nothing more from the answerer.
- [ ] A run with nothing left but waiting holds itself, and an answer brings back a run that is not
  going.
  - When a piece waits on a question and nothing else is left that the run can do, the run holds
    itself for the orchestrator, naming the questions and any piece handed back for another reason.
    Nothing starts it but a release or an answer.
  - It reads as waiting for answers, not as a fault. Holding itself again for the same questions
    after a release is never taken as a fix that failed, and never passes the hold to a person.
  - **Always:** whoever answers the last open question that holds a piece, or still may, has
    nothing more to do, whether or not a claim on it is decided yet, and whatever state the run is
    in. A run that is not
    going comes back as a release by hand would bring it, what was cut off finishes, and the piece
    goes on from there. Its only exceptions are five: a person stopped the run; the run had ended
    before the claim was made, and then it stays ended and the claim holds the piece all the same;
    the run is also held for another reason, and then the answer releases the question's hold
    alone; the start is refused, with the refusal a release by hand would give; or another run has
    started since. In each the answer is taken and starts nothing, and the answerer is told which it
    is and what will set the piece going, a release or a start. Where another run has started since,
    nothing will, and the answerer is told exactly that.
  - An answer that leaves every piece it bears on with another open question, one that holds the
    piece or still may, starts nothing and says which are left.
  - Resuming by hand a piece whose answers have come and that has not yet gone on is refused and
    grants nothing, and the refusal names what will set the piece going.
  - The orchestrator can release the hold by hand, to set a resumed piece going, and the run holds
    itself again when only waiting is left.

## Out

- What agents are told to do with a question, the next slice: when a builder stops and what it
  builds first, that changing nothing after an answer is a proper ending, ordinary questions, and
  what the check-in leaves alone. Here an agent can make a claim; nothing tells it when.
- A question becomes the owner's, the slice after that: how the orchestrator hands it over, the
  allowed times, whose question it is after "I don't know", and the owner's answer standing over the
  orchestrator's.
- How a question is raised, shown and answered when it holds nothing: spec 201.
- Changing work that has already landed because of an answer: new work, for the orchestrator.
- How a new run is forced when a change to the spec leaves its criteria as they were.
- An existing defect, owed separately: the checks a workflow leaves to the end of a run can run
  while a piece is still handed back, and that result is kept once it lands (`conductor.rs:3505`,
  `conductor/gates.rs:673`).
- How resuming a piece that is out of attempts works.
