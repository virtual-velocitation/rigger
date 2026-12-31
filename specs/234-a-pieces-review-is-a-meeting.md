# 234: A piece's review is a meeting

## Goal

When a piece's gates are green, its reviewers and its builder talk about it in one live conversation
that goes on until no reviewer has anything to add. It answers two things in this order: does the
code as built deliver the piece's criterion, and is it right. What a reviewer finds, the builder
answers in the room, by changing the code or by saying why it stands. One decider is called only for
what the room cannot settle.

Today each reviewer writes its findings alone, an adjudicator rules on them, and a reject ends the
attempt: the builder is called back for a new one, then the test author, the gates and another round
of review. Across the project's record 905 of 2,182 review verdicts were rejects. In the three runs
live on 31 Dec 2026 a builder's session took 15 to 29 minutes on average, a test author's 5, an
adversary's 1 to 11, a lens's 1 to 5 and an adjudicator's under 1. Of the 4,930 findings the
adversary raised, 2,008 were not upheld, and the builder was in no room to answer any of them.

This serves "A shared mind" (a point is answered while both sides hold it) and "A goal becomes
finished work" (a flaw is mended where it is found) (`docs/vision.md`).

## What exists today

- `run_single_stage` (`crates/rigger-conductor/src/conductor.rs`) takes one attempt in order: the
  builder, the test author, a commit, the gates, the review, every gate at the door, the landing.
- `review_unit` (`conductor/review.rs`) runs the steps of the stage's `ReviewPanel`
  (`crates/rigger-domain/src/config.rs`): lenses side by side, the adversary after them, the
  adjudicator last. Findings are `ReviewFinding` records and the adjudicator's verdict line decides.
- A reject is charged (`charge_failed_attempt`, `conductor/attempts.rs`) up to `max_retries`, then
  escalates. The next attempt continues the builder's own session and those of the reviewers it asks
  again (`continue_prior_session`), each in a new process.
- After a review `guard_review_round_tree` puts the piece's tree back to the commit the review
  started on. A gate's verdict is kept under its piece, attempt and gate, and a recorded red answers
  for every later commit of that attempt (`recorded_verdict`, `conductor/gates.rs`).
- Spec 232 holds a spec's meeting in open sessions: `AgentDriver::converse` and `Room`
  (`crates/rigger-domain/src/agent.rs`), the reading of who is asked next (`MeetingRecord::asks`,
  `crates/rigger-domain/src/review.rs`), and the loop that runs it (`SeatHost`,
  `src/cli/critique.rs`), which the conductor cannot reach from its crate.
- A run's sessions start behind `HeldDriver` and `AskedDriver`. A decorator that does not carry
  `converse` turns every conversation into single turns, silently.
- A reviewer who finds the criterion itself wrong raises a question about the spec, with a claim
  that holds the piece (specs 201 and 202). The review's final verdict decides that claim.

## Constraints

**What stays.** How a piece is built, tested and gated before its review, how an approved piece
lands, the bound on attempts, the escalation, and every review a project declares today. What
follows applies to a piece whose panel is declared a meeting.

**Declared.** A review panel says it is a meeting by one key, `meeting: true`, beside the reviewers
it already names. Absent, the panel runs as today. The seats are the agent of every lens step and
adversary step, each once, and the piece's builder. The adjudicator is the decider. A light panel
reads its own key. `rigger validate` refuses a meeting that names no lens and no adversary, one with
no adjudicator, one that sets `later_rounds: finders`, and one on a stage with no builder.

**One room.** The room is spec 232's: the same open sessions, the same reading of what a seat said
and of what it was not given, the same handling of a lost seat. The loop that holds the sessions and
the rule of who is asked each exist once and serve both meetings, so the loop moves to where the
conductor can reach it. Where the two meetings differ (who reads cold, what calls every seat back,
where the count of asks starts, which seat waits for the others) the difference is an input to that
one rule. What a spec's meeting does stays as spec 232 has it.

**What is in the room first.** Every seat is given the piece's criterion, the requests on record that
the spec answers (`standing_requests`), the change, the gates' verdicts on it and the builder's
account. With no request on record it is told so and judges by the criterion. What the request asks
of another piece is no point about this one.

**A reviewer's first duty** is to say whether the code as built delivers the criterion. Only then
does it say what is wrong in it. Before it raises any point it asks itself whether that is a real
flaw, or a point without substance that changes nothing in what is built. A breach of the project's
engineering principles is a real flaw, and so is a behaviour the criterion names that no test
proves. A point without substance is not raised, so a meeting leaves no notes for the check-in: what
is worth saying is mended in the room. `Nothing to add.` says the criterion is delivered and nothing
is wrong. Reviewers keep their personas, models and tools.

**Who speaks when.** A meeting goes in exchanges. Every reviewer is started at once, whatever the
width of a lens step, and speaks once. A reviewer that has spoken is asked nothing more until the
builder has answered, so no reviewer spends an ask on another reviewer's words alone. When no
reviewer is at work and any reviewer's last word is a remark, the builder is asked, with all that
was said since it last spoke. Its seat is started then, continuing the session that built the piece,
and no reviewer works while it does. So the tree stands still under everyone who reads it, and one
answer costs one run of the gates. Every reviewer is then given the other reviewers' words and the
builder's answer together, and owes a turn, one that had nothing to add included. With no remark the
builder is not asked.

**The builder answers** each point by changing the code, with the test that shows the change, or by
saying why the code stands. A turn in the room owes no hand-over line. One that makes the piece's
account untrue records the account again. No test author runs in the room.

**A change** is committed as an attempt's work is today, and the piece's gates run on it at once. A
red gate goes back to the builder in its open session, and no reviewer is asked until every gate is
green. An outage of a gate is rerun uncharged, as today. A verdict recorded on an earlier commit of
the attempt, a red one included, never answers for a later one. Every reviewer is then given what
changed, the builder's words and the gates' verdicts, and owes a turn, one that had nothing to add
included.

**The tree.** What the builder leaves at the end of its turn is the piece's work. What a reviewer
leaves there is put back to the builder's last commit and named in a lesson, as today.

**Settled.** The piece is approved when every reviewer's last word is `Nothing to add.`, said when
it had been given everything on record, the builder's last answer and the last change included. A
remark always reaches the builder before its reviewer is asked again, so no piece settles over a
point the builder was not given. The commit the gates last judged green is the one approved, and it
goes on to the door as today.

**What the room cannot settle.** A reviewer that has heard the builder's answer and still holds its
point says it again as a remark, which the builder answers in the next exchange, or begins its turn
`For the decider:` and says the point whole, which the builder is not asked about again. One that
finds the fault in a piece already landed begins so too, since only the decider's verdict sends that
piece back. A seat is asked at most eight times in an attempt, a red gate handed to the builder
counting as one. A reviewer whose eighth turn is a remark is answered by the builder once more, and
the remark then waits for the decider. Where the builder has no asks left, a remark waits for the
decider unanswered. The room is quiet when no seat is at work and no remark waits for the builder.

**The decider** is called once in an attempt, when the room is quiet with a point held for it, with
a reviewer that has no asks left and has not settled, or with a claim that waits for a verdict. It
is given the whole conversation and the tree, and rules on what is open and on nothing else. It
rules on the commit the gates last judged green, the builder's last change included, whether or not
a reviewer spoke on that change. It ends with the verdict line it writes today, which decides the
claims too. An approve lands the piece. A
reject names what the builder must change and is charged as today: the next attempt starts with the
builder and that list, and its review is a new meeting whose reviewers continue their sessions. A
person is reached as today, by the escalation. Where the builder's asks run out on a red gate, no
decider is called and the attempt fails on that gate.

**A wrong criterion.** A reviewer raises it as a question with its claim, as today, and never asks
the builder to depart from the criterion. The meeting goes on to its end as a review under way does.
Where the claim holds, the piece waits for the answer and does not land.

**A lost seat.** A seat whose session dies is started again when it is next asked, continuing its
recorded session where the host can and handed the conversation where it cannot. A host that keeps
no session open holds the same meeting so, as in spec 232. A second failure of a seat with no turn
between is an outage of the attempt, uncharged, as that agent's is today. Its rerun goes on with the
same meeting from the record, as a relaunch does: no turn on record is asked again, and the count of
asks stands. What a builder cut short
had changed is kept as a halted builder's work is today.

**A dead driver, and a hold.** The relaunch goes on from the record: a turn on record is not asked
again, a gate with a verdict on that commit is not run again, and each seat that is asked is started
as a lost seat is. Nothing the meeting needs to go on lives only in a process, its count of asks
included. While the run is held no seat is asked and no decider is started, a turn under way ends
and is recorded, and the meeting goes on at the release.

**Lanes.** Each lane of a speculation group holds its own meeting, with its own builder in its own
tree, where it holds its review today. The first lane approved lands. Units fanned out from a
template each hold their own. A review stage that builds nothing keeps its review.

**The check-in** keeps the review its stage declares: one adjudicator over the whole run and its
closing account, as spec 310 left it. Its pieces have been talked through, its one question is
whether the account is true, and it has no second reviewer to talk to. A check-in with no panel of
its own inherits the default, a meeting included.

**The record.** Each turn is its own request and result on the run's record, under its piece, its
attempt and the role that spoke, so the time of every seat is counted where it is today. An approved
piece is recorded as one a review approved. What the builder settles in the room that another piece
must know, it records as a decision, as today. No event type is added.

**What a meeting does without.** Finding lines, the adversary's place after the lenses, a verdict on
every review, the choice of who reviews again, and a new attempt for a point the builder can mend.
Their code stays, because a panel that is no meeting still runs on it.

## Done when

Each piece lands on the one before it. This spec lands on the whole of spec 232. The tests drive the
conductor over a real repository, with stand-in sessions that stay open, wait and answer what they
are given. No test reads the words of a prompt, a persona or a workflow.

- [ ] A piece's reviewers and its builder settle its review by talking (`ReviewPanel`,
  `validate_steps`, `review_unit`, `converse`, `HeldDriver`, `AskedDriver`, `SeatHost`, `Turn`). This
  lands as one piece, because the key has its only reader in the room, and a room is proven only by
  how it ends: settled, and given to the decider.
  - Two reviewers and an adversary are at work together. One raises a point, the builder's session
    continues the one that built the piece and says why the code stands, every reviewer says
    `Nothing to add.`, and the piece lands. No session is started twice and no decider is called.
  - Every reviewer has nothing to add at once: the piece lands and the builder is not called.
  - A reviewer holds its point for the decider. The decider is called once, given the conversation.
    Its approve lands the piece. Its reject is charged, the next attempt's builder is given its list,
    and a second meeting is held. At the bound the piece escalates.
  - Two reviewers each raise a point of their own before the builder speaks. Neither is asked again
    until the builder is, the builder is given both in one message, each reviewer is then given the
    builder's answer and the other's point together, and the piece lands with no decider called.
  - A reviewer keeps its point as a remark through every answer of the builder's. It is asked eight
    times and no more, the builder answers its eighth, and the decider is called with that answer in
    the conversation. A reviewer's claim calls it too, with every reviewer having nothing to add.
  - A panel without the key runs its lenses, its adversary and its adjudicator as before. Each
    meeting `rigger validate` refuses is refused.
- [ ] The builder changes the code in the room (`review_unit`, `run_gates_at`, `recorded_verdict`,
  `guard_review_round_tree`).
  - The builder changes a file. The change is committed and the gates run on it before any reviewer
    is asked. Each reviewer is then given the change in its open session, one that had nothing to add
    included, and the commit that lands is the one they last spoke on.
  - A change turns a gate red: the builder is given the evidence in the same session, no reviewer is
    asked, the next change turns it green, and the meeting goes on with no attempt charged. A builder
    that never turns it green fails the attempt on that gate.
  - A file a reviewer writes in the tree is not in what lands, and the builder's change is.
  - No reviewer is at work while the builder is, and the builder is given every point in one message.
  - In a group of two lanes, each lane's builder answers in its own tree, and one lane lands.
- [ ] A piece's meeting outlives a lost session, a dead driver and a hold (`review_unit`,
  `converse`, `HeldDriver`, `continue_prior_session`).
  - A reviewer's session dies in mid turn: it is started again and the piece lands with no attempt
    charged. One that dies twice running is an outage of the attempt, whose rerun asks no turn on
    record again and lands the piece.
  - A driver stopped with a reviewer at work, with the builder's change uncommitted, with a gate at
    work, and with the decider still to be called, is relaunched each time and ends as an unbroken
    run does, asking no turn and running no gate that has its record.
  - A run held in mid meeting asks no seat until its release, then goes on to land the piece.
  - With a stand-in that ends after every turn, the same conversation lands the piece.
- [ ] `rigger stats` says what the meetings did (`Metrics`): how many pieces' meetings settled, how
  many of those the builder changed the code in, how many went to the decider, and the turns a
  meeting took. A test folds a record holding meetings of each kind beside reviews of today's kind,
  and proves each number, that a settled piece counts as approved, and that a record with no meeting
  prints what it prints today.
- [ ] A new project's pieces are reviewed in meetings. The key is set in `defaults.review` of
  `SCAFFOLD_WORKFLOW` (`src/cli/setup.rs`). The personas of the builder, the reviewers and the
  adjudicator, here and in the scaffold, the built-in review rules (`working-discipline.md`), the
  handbook and `docs/architecture.md` are brought true for both kinds of review. A test runs
  `rigger setup` in a new project, then a run in it with stand-in sessions, and proves that a point
  raised on its piece is answered in the room and the piece lands with no decider called. The rest
  is read in review. This project's own `.rigger/workflow.yml` is not changed by this run: a rigger
  that does not know the key refuses a workflow that sets it, so the operator sets it there, and
  drops `later_rounds`, once the rigger that knows it is installed.

## Out

- The console's Conference room and Messages views.
- The review of the check-in, and of a stage that builds nothing.
- The plan's critique, and a spec's own meeting.
- The test author, a person, or a builder of another piece in a seat.
- Starting the meeting while the gates still run.
- Removing the review of lenses, adversary and adjudicator from rigger.
